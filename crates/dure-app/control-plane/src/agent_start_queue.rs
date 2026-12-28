//! Control-plane host adapter for the durable new-agent start queue (#4858).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use std::time::Duration;

use dure_app as da;
pub(crate) use dure_app::{
    AGENT_START_QUEUE_START_NOW_OPERATION as START_NOW_OPERATION,
    takes_agent_start_queue_operation as takes,
};
use dure_app::{ProviderRecoveryStore, QueueAutoCache, QueueFuture, QueuedStartHost};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use hmux_local_platform::processor_load::{
    ComputerLoad, MemoryPressure, ProcessorLoad, physical_memory_bytes,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Notify, broadcast::error::RecvError};
use tokio::time::{Instant, MissedTickBehavior};

use crate::agent_conversation::AgentConversationNotificationKindV1 as ConvKind;
use crate::agent_conversation_outcome::{ConversationOutcome, read_tail};
use crate::agent_spawn_parent_claim::AgentSpawnParentClaimV1;
use crate::agent_spawn_preview::{AccountChoice, AutoSettings};
use crate::agent_spawn_worktree::AgentSpawnPreviewWorktree;
use crate::agent_start::place::{self, Place};
use crate::host_pass::{HostReader, HostReading};
use crate::{
    BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_api,
    agent_spawn_preview, agent_start, now_ms,
};

const EVENT_WAKE_MIN_GAP: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct StartQueue {
    wake: Notify,
    tracker: Arc<da::StartQueueTracker>,
    #[cfg(test)]
    overrides: Mutex<(Option<ProcessorLoad>, Option<MemoryPressure>)>,
}

impl StartQueue {
    fn read_computer_load(&self) -> ComputerLoad {
        #[cfg(test)]
        {
            let (l, m) = *self.overrides.lock().unwrap_or_else(|e| e.into_inner());
            return ComputerLoad {
                processor: l.unwrap_or_else(ProcessorLoad::read),
                memory: m.unwrap_or_else(MemoryPressure::read),
            };
        }
        #[cfg(not(test))]
        ComputerLoad::read()
    }

    #[cfg(test)]
    pub(crate) fn set_load_override(&self, load: Option<ProcessorLoad>) {
        self.overrides.lock().unwrap_or_else(|e| e.into_inner()).0 = load;
    }

    #[cfg(test)]
    pub(crate) fn set_memory_override(&self, memory: Option<MemoryPressure>) {
        self.overrides.lock().unwrap_or_else(|e| e.into_inner()).1 = memory;
    }

    #[cfg(test)]
    pub(crate) fn set_working_terminals_for_test(&self, agents: BTreeSet<da::AgentIdV1>) {
        if self.tracker.replace_working_terminals(agents) {
            self.wake.notify_one();
        }
    }

    pub(crate) fn reader(self: &Arc<Self>) -> QueueTerminalReader {
        QueueTerminalReader {
            queue: Arc::clone(self),
            seen: BTreeSet::new(),
        }
    }
}

pub(crate) struct QueueTerminalReader {
    queue: Arc<StartQueue>,
    seen: BTreeSet<da::AgentIdV1>,
}

#[cfg(test)]
impl QueueTerminalReader {
    pub(crate) fn record_working_for_test(&mut self, agent_id: da::AgentIdV1) {
        self.seen.insert(agent_id);
    }
}

impl HostReader for QueueTerminalReader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&da::AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && authority.is_some()
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        if reading.working() {
            self.seen.insert(reading.agent_id.clone());
        }
    }

    fn finish(&mut self, complete: bool) {
        let seen = std::mem::take(&mut self.seen);
        if complete && self.queue.tracker.replace_working_terminals(seen) {
            self.queue.wake.notify_one();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extras {
    place: Place,
    #[serde(default)]
    account_choice: Option<AccountChoice>,
    #[serde(default)]
    worktree: Option<AgentSpawnPreviewWorktree>,
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
}

struct QueueHost<'a> {
    state: &'a ServiceState,
    authority: &'a BackendRequestAuthority,
    auto_cache: QueueAutoCache<AutoSettings>,
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut events = state.agent_conversations.state_notifications();
    let mut open = true;
    let mut last_event_wake = Instant::now()
        .checked_sub(EVENT_WAKE_MIN_GAP)
        .unwrap_or_else(Instant::now);
    let mut pending_wake: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = interval.tick() => { pending_wake = None; }
            () = state.start_queue.wake.notified() => { pending_wake = None; }
            () = async { tokio::time::sleep_until(pending_wake.unwrap()).await }, if pending_wake.is_some() => {
                pending_wake = None;
                last_event_wake = Instant::now();
            }
            msg = events.recv(), if open && state.start_queue.tracker.has_waiting() => match msg {
                Ok(n) if n.kinds.iter().any(|k| matches!(k, ConvKind::Runtime | ConvKind::PendingRequests | ConvKind::Timeline)) => {
                    if last_event_wake.elapsed() < EVENT_WAKE_MIN_GAP {
                        pending_wake.get_or_insert(last_event_wake + EVENT_WAKE_MIN_GAP);
                        continue;
                    }
                    last_event_wake = Instant::now();
                }
                Err(RecvError::Lagged(_)) => {
                    if last_event_wake.elapsed() < EVENT_WAKE_MIN_GAP {
                        pending_wake.get_or_insert(last_event_wake + EVENT_WAKE_MIN_GAP);
                        continue;
                    }
                    last_event_wake = Instant::now();
                }
                Err(RecvError::Closed) => { open = false; continue; }
                _ => continue,
            }
        }
        if state.is_mutation_authority()
            && let Ok(now) = now_ms()
        {
            let _ = tick(&state, now).await;
        }
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    operation: &str,
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let host = QueueHost {
        state,
        authority,
        auto_cache: QueueAutoCache::default(),
    };
    da::invoke_agent_start_queue(&host, operation, required_capabilities, body).await
}

pub(crate) async fn tick(
    state: &ServiceState,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let host = QueueHost {
        state,
        authority: &authority,
        auto_cache: QueueAutoCache::default(),
    };
    da::tick_agent_start_queue(&host, observed_at_ms).await
}

impl QueuedStartHost for QueueHost<'_> {
    type Store = SqliteDomainStore;
    type Error = BackendDispatchError;

    fn store(&self) -> &Self::Store {
        self.state.store.as_ref()
    }
    fn tracker(&self) -> &Arc<da::StartQueueTracker> {
        &self.state.start_queue.tracker
    }
    fn wake(&self) {
        self.state.start_queue.wake.notify_one();
    }
    fn config(&self) -> da::QueueHostStaticConfig<'_> {
        da::QueueHostStaticConfig {
            backend_id: &self.authority.backend_id,
            mutation_authority: self.state.is_mutation_authority(),
            folder_waiting_code: crate::folder_questions::WAITING,
            folder_declined_code: crate::folder_questions::DECLINED,
        }
    }
    fn valid_token(&self, token: &str) -> bool {
        crate::valid_token(token)
    }
    fn now_ms(&self) -> Result<i64, Self::Error> {
        now_ms().map_err(|_| self.map_error(da::QueueError::ClockUnavailable))
    }

    fn map_error(&self, error: da::QueueError) -> Self::Error {
        let s = error.wire_spec();
        let mut out = if s.retry_same {
            BackendDispatchError::retry_same(s.code, s.message.as_deref().unwrap_or(""))
        } else if s.terminal {
            BackendDispatchError::terminal(s.code)
        } else {
            BackendDispatchError::from(s.code)
        };
        if !s.retry_same
            && let Some(m) = s.message
        {
            out = out.with_message(&m);
        }
        if let Some(d) = s.details {
            out = out.with_details(d);
        }
        out
    }

    fn prompt_matches_receipt(
        &self,
        note: &str,
        attachments: &[String],
        digest: Option<&da::AgentSpawnPromptDigestV1>,
    ) -> bool {
        agent_start::prompt_matches_receipt(note, attachments, digest)
    }

    fn is_login_failure_code(&self, code: &str) -> bool {
        crate::runtime_login_failures::wire_reason_code(code)
    }

    fn computer_room(&self) -> QueueFuture<'_, da::ComputerRoomV1> {
        Box::pin(async move {
            let load = self.state.start_queue.read_computer_load();
            let running = self.state.agent_conversation_runtimes.running_bindings();
            da::build_computer_room(
                self.state.store.as_ref(),
                &self.state.start_queue.tracker,
                load.processor.logical_cores,
                physical_memory_bytes(),
                load.processor.level(),
                load.memory.level(),
                &running,
                |binding| async move {
                    read_tail(&self.state.store, &binding, 2)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|t| {
                            ConversationOutcome::read(&t, &self.state.agent_conversation_runtimes)
                                .is_working()
                        })
                },
            )
            .await
        })
    }

    fn prepare_enqueue<'a>(
        &'a self,
        incoming: &'a da::QueueEnqueueBodyV1,
    ) -> QueueFuture<'a, Result<da::PreparedQueuedStart, Self::Error>> {
        Box::pin(async move {
            let (core, extras) = parse_body(&incoming.start)?;
            let known_provider = self
                .state
                .agent_providers
                .provider_ids()
                .any(|id| id == &core.provider_id);
            core.validate_for_enqueue(da::QueuedStartEnqueueFlags {
                source: incoming.source,
                has_cloud_worktree: matches!(
                    extras.worktree,
                    Some(AgentSpawnPreviewWorktree::Cloud { .. })
                ),
                has_existing_workspace: matches!(
                    extras.worktree,
                    Some(AgentSpawnPreviewWorktree::ExistingWorkspace { .. })
                ),
                has_account_choice: extras.account_choice.is_some(),
                has_parent_claim: extras.parent_claim.is_some(),
                known_provider,
            })
            .map_err(|msg| self.map_error(da::QueueError::Invalid(msg.map(str::to_owned))))?;
            agent_start::validate_prompt(&core.note, &core.attachments)?;
            if let Some(claim) = &extras.parent_claim {
                claim.validate()?;
            }
            let project = place::lookup(self.state, &extras.place)
                .await?
                .map(|r| r.project.projection().display_name.clone());
            let account = match core.execution_profile.as_ref() {
                Some(da::AgentExecutionProfileV1::CredentialReference {
                    reference_id,
                    credential_generation,
                }) => {
                    let names = self
                        .state
                        .store
                        .provider_account_names(&core.provider_id)
                        .await
                        .unwrap_or_default();
                    Some(
                        agent_start::account_label(
                            &names,
                            reference_id,
                            credential_generation.as_deref(),
                        )
                        .to_owned(),
                    )
                }
                _ => None,
            };
            let title = agent_start::preview_title(core.name.as_deref(), &core.note);
            da::build_prepared_queued_start(
                self.state.store.as_ref(),
                incoming,
                core,
                title,
                project,
                account,
            )
            .await
            .map_err(|err| self.map_error(err))
        })
    }

    fn check_item_eligibility<'a>(
        &'a self,
        item: &'a da::QueuedStartRecordV1,
        now_ms: i64,
        reuse_auto_cache: bool,
    ) -> QueueFuture<'a, Result<(), da::QueuedStartWaitReasonV1>> {
        Box::pin(check_eligibility(
            self.state,
            item,
            now_ms,
            reuse_auto_cache.then_some(&self.auto_cache),
        ))
    }

    fn clear_auto_cache(&self) {
        self.auto_cache.clear();
    }

    fn start_agent(
        &self,
        source: da::QueuedStartSourceV1,
        body: Value,
    ) -> QueueFuture<'_, Result<Value, (String, Option<Value>)>> {
        Box::pin(async move {
            let src = match source {
                da::QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
                da::QueuedStartSourceV1::Phone => agent_start::Source::Phone,
            };
            agent_start::start(self.state, self.authority, src, &body)
                .await
                .map_err(|e| (e.code, e.details))
        })
    }
}

fn parse_body(value: &Value) -> Result<(da::QueuedStartCoreV1, Extras), BackendDispatchError> {
    let bad = || BackendDispatchError::terminal("agent_spawn_request_invalid");
    let core = da::QueuedStartCoreV1::parse(value).map_err(|err| match err.refusal_message() {
        Some(msg) => bad().with_message(&msg),
        None => bad(),
    })?;
    let extras = serde_json::from_value(value.clone()).map_err(|_| bad())?;
    Ok((core, extras))
}

fn auto_settings(core: &da::QueuedStartCoreV1) -> AutoSettings {
    AutoSettings {
        schema_version: 1,
        model: core.model.clone(),
        effort: core.effort.clone(),
        interaction_preference: core.interaction_preference,
        send_delivery: core.send_delivery,
        permission_override: core.permission_override,
        has_setup_command: core.setup_command.is_some(),
    }
}

async fn check_eligibility(
    state: &ServiceState,
    item: &da::QueuedStartRecordV1,
    now_ms: i64,
    auto_cache: Option<&QueueAutoCache<AutoSettings>>,
) -> Result<(), da::QueuedStartWaitReasonV1> {
    let (core, extras) = parse_body(&item.request.start_body).map_err(|_| {
        da::QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_request_invalid".into(),
            from_launch: false,
        }
    })?;
    let place = place::lookup(state, &extras.place).await.map_err(|_| {
        da::QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
            from_launch: false,
        }
    })?;
    let settings = auto_settings(&core);
    if core.provider_id.as_str() == "auto" {
        if let Some(cached) = auto_cache.and_then(|c| c.get(&settings)) {
            return cached;
        }
        let model = settings.model.as_ref().map(|m| m.as_str().to_owned());
        let outcome = agent_spawn_preview::check_auto_provider_room(state, settings.clone())
            .await
            .map_err(|e| da::parse_auto_room_error(e.code, e.details.as_ref(), model));
        if let Some(cache) = auto_cache {
            cache.insert(settings, outcome.clone());
        }
        return outcome;
    }
    let profile = core
        .execution_profile
        .clone()
        .unwrap_or(da::AgentExecutionProfileV1::ProviderDefault);
    da::check_queued_stored_prerequisites(
        state.store.as_ref(),
        &core.provider_id,
        &profile,
        item.request.permission_inherited,
        core.permission_override,
        item.request.account_name.as_deref(),
    )
    .await?;
    if state.credential_profiles.program_missing(&core.provider_id) {
        return Err(da::QueuedStartWaitReasonV1::StartBlocked {
            code: "not_installed".into(),
            from_launch: false,
        });
    }
    if !agent_spawn_preview::provider_plan_supported(
        state,
        &core.provider_id,
        &profile,
        settings.clone(),
    ) {
        let perm = matches!(
            core.permission_override,
            Some(
                da::ProviderLaunchPermissionOverrideV1::BypassApprovals
                    | da::ProviderLaunchPermissionOverrideV1::AutoEdit
            )
        ) && agent_spawn_preview::provider_plan_supported(
            state,
            &core.provider_id,
            &profile,
            AutoSettings {
                permission_override: Some(da::ProviderLaunchPermissionOverrideV1::RequireApprovals),
                ..settings
            },
        );
        return Err(da::unsupported_plan_wait_reason(&core, perm));
    }
    let project_id = place
        .as_ref()
        .and_then(|r| da::ProjectIdV1::new(r.project.projection().id.clone()).ok())
        .unwrap_or_else(|| da::ProjectIdV1::new("no-project").unwrap());
    let root = place
        .as_ref()
        .map_or_else(|| Path::new("."), |r| r.project.root());
    let intent = core.preview_intent(project_id, core.provider_id.clone(), profile);
    let phone_auto =
        item.request.source == da::QueuedStartSourceV1::Phone && core.execution_profile.is_none();
    let fixed = !phone_auto
        && !matches!(
            extras.account_choice,
            Some(AccountChoice::Automatic | AccountChoice::AppSelected)
        );
    check_login_room(
        state,
        &intent,
        root,
        fixed,
        item.request.account_name.clone(),
        now_ms,
    )
    .await
}

async fn check_login_room(
    state: &ServiceState,
    intent: &da::AgentSpawnPreviewIntentV1,
    root: &Path,
    fixed: bool,
    account_name: Option<String>,
    now_ms: i64,
) -> Result<(), da::QueuedStartWaitReasonV1> {
    let model = intent.model.as_ref().map(|m| m.as_str());
    let Some(login) = state
        .credential_profiles
        .observe_profile_login(&intent.provider_id, &intent.execution_profile, now_ms)
        .await
    else {
        return Ok(());
    };
    if login.signed_in == Some(false) {
        return Err(da::sign_in_wait_reason(&intent.provider_id, account_name));
    }
    let Some(limit) = login.launch_limit(model, now_ms) else {
        return Ok(());
    };
    if !fixed && login.allows_alternative(&intent.execution_profile) {
        if agent_spawn_preview::observe_alternative(state, intent, model, now_ms, root)
            .await
            .is_some()
        {
            return Ok(());
        }
        let mut earliest = limit.resets_at_ms;
        if let Ok(Some(policy)) = state
            .store
            .provider_recovery_policy(&intent.provider_id)
            .await
            && policy.enabled
            && policy.shares(&intent.execution_profile)
            && let Ok(pool) = state
                .credential_profiles
                .observe_recovery_pool(
                    &intent.execution_profile,
                    model,
                    None,
                    &policy,
                    now_ms,
                    !agent_spawn_api::starts_as_chat(&state.agent_providers, intent),
                )
                .await
        {
            for account in &policy.accounts {
                let p = account.execution_profile();
                if p != intent.execution_profile
                    && !pool.own.contains(&account.profile)
                    && !pool.set_aside.other_organization.contains(&account.profile)
                    && let Some(reset) = state
                        .credential_profiles
                        .observe_launch_limit_reset(&intent.provider_id, &p, model, now_ms)
                        .await
                {
                    earliest = earliest.min(reset);
                }
            }
        }
        return Err(da::usage_limit_wait_reason(
            &intent.provider_id,
            None,
            earliest,
        ));
    }
    Err(da::usage_limit_wait_reason(
        &intent.provider_id,
        account_name,
        limit.resets_at_ms,
    ))
}
