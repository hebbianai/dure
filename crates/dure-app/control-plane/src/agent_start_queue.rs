//! Control-plane host adapter for the durable new-agent start queue (#4858).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[cfg(test)]
pub(crate) use dure_app::{
    AGENT_START_QUEUE_CAPABILITY as CAPABILITY,
    AGENT_START_QUEUE_ENQUEUE_OPERATION as ENQUEUE_OPERATION,
    AGENT_START_QUEUE_GET_OPERATION as GET_OPERATION,
    AGENT_START_QUEUE_LIMIT_SET_OPERATION as LIMIT_SET_OPERATION,
    AGENT_START_QUEUE_LIST_OPERATION as LIST_OPERATION,
    AGENT_START_QUEUE_REMOVE_OPERATION as REMOVE_OPERATION,
    AGENT_START_QUEUE_REORDER_OPERATION as REORDER_OPERATION,
};
pub(crate) use dure_app::{
    AGENT_START_QUEUE_START_NOW_OPERATION as START_NOW_OPERATION,
    takes_agent_start_queue_operation as takes,
};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
    AgentSpawnPreviewIntentV1, AgentSpawnPromptDigestV1, ComputerRoomV1, PreparedQueuedStart,
    ProjectIdV1, ProviderCredentialProfileStore, ProviderIdV1, ProviderRecoveryStore,
    QueueEnqueueBodyV1, QueueError, QueueFuture, QueuedStartCoreV1, QueuedStartEnqueueFlags,
    QueuedStartHost, QueuedStartRecordV1, QueuedStartSourceV1, QueuedStartWaitReasonV1,
    StartQueueTracker, build_prepared_queued_start, check_queued_stored_prerequisites,
    count_working_queued_agents, default_max_working_agents, invoke_agent_start_queue,
    parse_auto_room_error, tick_agent_start_queue, unsupported_plan_wait_reason,
};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use hmux_local_platform::processor_load::{MemoryPressure, ProcessorLoad, physical_memory_bytes};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Notify;

use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationAttention, ConversationOutcome, chat_runtime, read_tail,
};
use crate::agent_spawn_parent_claim::AgentSpawnParentClaimV1;
use crate::agent_spawn_preview::{AccountChoice, AutoSettings};
use crate::agent_spawn_worktree::AgentSpawnPreviewWorktree;
use crate::agent_start::place::{self, Place};
use crate::host_pass::{HostReader, HostReading};
use crate::{
    BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_api,
    agent_spawn_preview, agent_start, now_ms,
};

#[derive(Default)]
pub(crate) struct StartQueue {
    wake: Notify,
    tracker: Arc<StartQueueTracker>,
    #[cfg(test)]
    overrides: Mutex<(Option<ProcessorLoad>, Option<MemoryPressure>)>,
}

impl StartQueue {
    pub(crate) async fn notified(&self) {
        self.wake.notified().await;
    }

    pub(crate) fn has_waiting(&self) -> bool {
        self.tracker.has_waiting()
    }

    fn read_room_signals(&self) -> (ProcessorLoad, MemoryPressure) {
        #[cfg(test)]
        {
            let (load, mem) = *self.overrides.lock().unwrap_or_else(|e| e.into_inner());
            return (
                load.unwrap_or_else(ProcessorLoad::read),
                mem.unwrap_or_else(MemoryPressure::read),
            );
        }
        #[cfg(not(test))]
        (ProcessorLoad::read(), MemoryPressure::read())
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
    pub(crate) fn set_working_terminals_for_test(&self, agents: BTreeSet<AgentIdV1>) {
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
    seen: BTreeSet<AgentIdV1>,
}

impl HostReader for QueueTerminalReader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && authority.is_some()
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        if reading.working() {
            self.seen.insert(reading.agent_id.clone());
        }
    }

    fn finish(&mut self, complete: bool) {
        if complete
            && self
                .queue
                .tracker
                .replace_working_terminals(std::mem::take(&mut self.seen))
        {
            self.queue.wake.notify_one();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuedStartExtras {
    place: Place,
    #[serde(default)]
    account_choice: Option<AccountChoice>,
    #[serde(default)]
    worktree: Option<AgentSpawnPreviewWorktree>,
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
}

type AutoCache = Vec<(AutoSettings, Result<(), QueuedStartWaitReasonV1>)>;

struct QueueHost<'a> {
    state: &'a ServiceState,
    authority: &'a BackendRequestAuthority,
    auto_cache: Mutex<AutoCache>,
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
        auto_cache: Mutex::new(Vec::new()),
    };
    invoke_agent_start_queue(&host, operation, required_capabilities, body).await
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
        auto_cache: Mutex::new(Vec::new()),
    };
    tick_agent_start_queue(&host, observed_at_ms).await
}

impl QueuedStartHost for QueueHost<'_> {
    type Store = SqliteDomainStore;
    type Error = BackendDispatchError;

    fn store(&self) -> &Self::Store {
        &self.state.store
    }
    fn tracker(&self) -> &Arc<StartQueueTracker> {
        &self.state.start_queue.tracker
    }
    fn wake(&self) {
        self.state.start_queue.wake.notify_one();
    }
    fn backend_id(&self) -> &str {
        &self.authority.backend_id
    }
    fn is_mutation_authority(&self) -> bool {
        self.state.is_mutation_authority()
    }
    fn valid_token(&self, token: &str) -> bool {
        crate::valid_token(token)
    }
    fn now_ms(&self) -> Result<i64, Self::Error> {
        now_ms().map_err(|_| self.map_error(QueueError::ClockUnavailable))
    }

    fn map_error(&self, error: QueueError) -> Self::Error {
        let spec = error.wire_spec();
        let mut out = if spec.retry_same {
            BackendDispatchError::retry_same(spec.code, spec.message.as_deref().unwrap_or(""))
        } else if spec.terminal {
            BackendDispatchError::terminal(spec.code)
        } else {
            BackendDispatchError::from(spec.code)
        };
        if !spec.retry_same
            && let Some(msg) = spec.message
        {
            out = out.with_message(&msg);
        }
        if let Some(details) = spec.details {
            out = out.with_details(details);
        }
        out
    }

    fn prompt_matches_receipt(
        &self,
        note: &str,
        attachments: &[String],
        digest: Option<&AgentSpawnPromptDigestV1>,
    ) -> bool {
        agent_start::prompt_matches_receipt(note, attachments, digest)
    }

    fn is_login_failure_code(&self, code: &str) -> bool {
        crate::runtime_login_failures::wire_reason_code(code)
    }
    fn folder_waiting_code(&self) -> &'static str {
        crate::folder_questions::WAITING
    }
    fn folder_declined_code(&self) -> &'static str {
        crate::folder_questions::DECLINED
    }

    fn computer_room(&self) -> QueueFuture<'_, ComputerRoomV1> {
        Box::pin(computer_room(self.state))
    }

    fn prepare_enqueue<'a>(
        &'a self,
        incoming: &'a QueueEnqueueBodyV1,
    ) -> QueueFuture<'a, Result<PreparedQueuedStart, Self::Error>> {
        Box::pin(async move {
            let (core, extras) = parse_start_body(&incoming.start)?;
            let known = self
                .state
                .agent_providers
                .provider_ids()
                .any(|id| id == &core.provider_id);
            core.validate_for_enqueue(QueuedStartEnqueueFlags {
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
                known_provider: known,
            })
            .map_err(|msg| self.map_error(QueueError::Invalid(msg.map(str::to_owned))))?;
            agent_start::validate_prompt(&core.note, &core.attachments)?;
            if let Some(claim) = &extras.parent_claim {
                claim.validate()?;
            }
            let project_name = place::lookup(self.state, &extras.place)
                .await?
                .map(|r| r.project.projection().display_name.clone());
            let account_name = resolve_account_name(
                self.state,
                &core.provider_id,
                core.execution_profile.as_ref(),
            )
            .await;
            let title = agent_start::preview_title(core.name.as_deref(), &core.note);
            build_prepared_queued_start(
                &self.state.store,
                incoming,
                core,
                title,
                project_name,
                account_name,
            )
            .await
            .map_err(|err| self.map_error(err))
        })
    }

    fn check_item_eligibility<'a>(
        &'a self,
        item: &'a QueuedStartRecordV1,
        now_ms: i64,
        reuse_auto_cache: bool,
    ) -> QueueFuture<'a, Result<(), QueuedStartWaitReasonV1>> {
        Box::pin(check_item_eligibility(
            self.state,
            item,
            now_ms,
            reuse_auto_cache.then_some(&self.auto_cache),
        ))
    }

    fn start_agent(
        &self,
        source: QueuedStartSourceV1,
        body: Value,
    ) -> QueueFuture<'_, Result<Value, (String, Option<Value>)>> {
        Box::pin(async move {
            let src = match source {
                QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
                QueuedStartSourceV1::Phone => agent_start::Source::Phone,
            };
            agent_start::start(self.state, self.authority, src, &body)
                .await
                .map_err(|err| (err.code, err.details))
        })
    }
}

fn parse_start_body(
    value: &Value,
) -> Result<(QueuedStartCoreV1, QueuedStartExtras), BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
    Ok((
        QueuedStartCoreV1::parse(value).map_err(|_| invalid())?,
        serde_json::from_value(value.clone()).map_err(|_| invalid())?,
    ))
}

fn auto_settings(core: &QueuedStartCoreV1) -> AutoSettings {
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

async fn resolve_account_name(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    profile: Option<&AgentExecutionProfileV1>,
) -> Option<String> {
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = profile?
    else {
        return None;
    };
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .unwrap_or_default();
    Some(
        agent_start::account_label(&names, reference_id, credential_generation.as_deref())
            .to_owned(),
    )
}

async fn computer_room(state: &ServiceState) -> ComputerRoomV1 {
    let (load, memory) = state.start_queue.read_room_signals();
    let auto_max = default_max_working_agents(load.logical_cores, physical_memory_bytes());
    let configured = state
        .store
        .agent_start_queue_limit()
        .await
        .ok()
        .flatten()
        .and_then(|s| s.max_working);
    let working_agents =
        count_working_queued_agents(&state.store, &state.start_queue.tracker, |id| async move {
            let Ok(Some(ChatRuntime::Running(live))) = chat_runtime(&state.store, &id).await else {
                return false;
            };
            let Ok(Some(tail)) = read_tail(&state.store, &live, 2).await else {
                return false;
            };
            let activity =
                ConversationOutcome::read(&tail, &state.agent_conversation_runtimes).activity;
            activity.working && activity.attention == ConversationAttention::None
        })
        .await;
    ComputerRoomV1 {
        working_agents,
        max_working: configured.unwrap_or(auto_max),
        configured_max_working: configured,
        auto_max_working: auto_max,
        load_level: load.level(),
        memory_level: memory.level(),
    }
}

async fn check_item_eligibility(
    state: &ServiceState,
    item: &QueuedStartRecordV1,
    now_ms: i64,
    auto_cache: Option<&Mutex<AutoCache>>,
) -> Result<(), QueuedStartWaitReasonV1> {
    let (core, extras) = parse_start_body(&item.request.start_body).map_err(|_| {
        QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_request_invalid".into(),
        }
    })?;
    let resolved_place = place::lookup(state, &extras.place).await.map_err(|_| {
        QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
        }
    })?;
    let settings = auto_settings(&core);
    if core.provider_id.as_str() == "auto" {
        if let Some(cached) = auto_cache.and_then(|cache| {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|(k, _)| *k == settings)
                .map(|(_, outcome)| outcome.clone())
        }) {
            return cached;
        }
        let model = settings.model.as_ref().map(|m| m.as_str().to_owned());
        let outcome = agent_spawn_preview::check_auto_provider_room(state, settings.clone())
            .await
            .map_err(|err| parse_auto_room_error(err.code, err.details.as_ref(), model));
        if let Some(cache) = auto_cache {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((settings, outcome.clone()));
        }
        return outcome;
    }
    let profile = core
        .execution_profile
        .clone()
        .unwrap_or(AgentExecutionProfileV1::ProviderDefault);
    check_queued_stored_prerequisites(
        &state.store,
        &core.provider_id,
        &profile,
        item.request.permission_inherited,
        core.permission_override,
        item.request.account_name.as_deref(),
    )
    .await?;
    if state.credential_profiles.program_missing(&core.provider_id) {
        return Err(QueuedStartWaitReasonV1::StartBlocked {
            code: "not_installed".into(),
        });
    }
    if !agent_spawn_preview::provider_plan_supported(state, &core.provider_id, &profile, settings) {
        return Err(unsupported_plan_wait_reason(&core));
    }
    let project_id = resolved_place
        .as_ref()
        .and_then(|r| ProjectIdV1::new(r.project.projection().id.clone()).ok())
        .unwrap_or_else(|| ProjectIdV1::new("no-project").unwrap());
    let root = resolved_place
        .as_ref()
        .map_or_else(|| Path::new("."), |r| r.project.root());
    let intent = core.preview_intent(project_id, core.provider_id.clone(), profile);
    let fixed = !matches!(
        extras.account_choice,
        Some(AccountChoice::Automatic | AccountChoice::AppSelected)
    );
    check_concrete_login_room(
        state,
        &intent,
        root,
        fixed,
        item.request.account_name.clone(),
        now_ms,
    )
    .await
}

async fn check_concrete_login_room(
    state: &ServiceState,
    intent: &AgentSpawnPreviewIntentV1,
    root: &Path,
    fixed_account: bool,
    account_name: Option<String>,
    now_ms: i64,
) -> Result<(), QueuedStartWaitReasonV1> {
    let model = intent.model.as_ref().map(|m| m.as_str());
    let Some(login) = state
        .credential_profiles
        .observe_profile_login(&intent.provider_id, &intent.execution_profile, now_ms)
        .await
    else {
        return Ok(());
    };
    if login.signed_in == Some(false) {
        return Err(QueuedStartWaitReasonV1::SignInRequired {
            provider_id: Some(intent.provider_id.as_str().to_owned()),
            account_name,
        });
    }
    let Some(limit) = login.launch_limit(model, now_ms) else {
        return Ok(());
    };
    if !fixed_account && login.allows_alternative(&intent.execution_profile) {
        if agent_spawn_preview::observe_alternative(state, intent, model, now_ms, root)
            .await
            .is_some()
        {
            return Ok(());
        }
        let earliest =
            earliest_shared_reset(state, intent, model, now_ms, limit.resets_at_ms).await;
        return Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some(intent.provider_id.as_str().to_owned()),
            account_name: None,
            resets_at_ms: Some(earliest),
        });
    }
    Err(QueuedStartWaitReasonV1::UsageLimit {
        provider_id: Some(intent.provider_id.as_str().to_owned()),
        account_name,
        resets_at_ms: Some(limit.resets_at_ms),
    })
}

async fn earliest_shared_reset(
    state: &ServiceState,
    intent: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now_ms: i64,
    source_reset_ms: i64,
) -> i64 {
    let Ok(Some(policy)) = state
        .store
        .provider_recovery_policy(&intent.provider_id)
        .await
    else {
        return source_reset_ms;
    };
    if !policy.enabled || !policy.shares(&intent.execution_profile) {
        return source_reset_ms;
    }
    let terminal = !agent_spawn_api::starts_as_chat(&state.agent_providers, intent);
    let Ok(pool) = state
        .credential_profiles
        .observe_recovery_pool(
            &intent.execution_profile,
            model,
            None,
            &policy,
            now_ms,
            terminal,
        )
        .await
    else {
        return source_reset_ms;
    };
    let mut earliest = source_reset_ms;
    for account in &policy.accounts {
        let profile = account.execution_profile();
        if profile == intent.execution_profile
            || pool.own.contains(&account.profile)
            || pool.set_aside.other_organization.contains(&account.profile)
        {
            continue;
        }
        if let Some(reset) = state
            .credential_profiles
            .observe_launch_limit_reset(&intent.provider_id, &profile, model, now_ms)
            .await
        {
            earliest = earliest.min(reset);
        }
    }
    earliest
}
