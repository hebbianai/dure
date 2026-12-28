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
use dure_app::{QueueFuture, QueuedStartHost};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use hmux_local_platform::processor_load::ComputerLoad;
#[cfg(test)]
use hmux_local_platform::processor_load::{MemoryPressure, ProcessorLoad};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Notify, broadcast::error::RecvError};
use tokio::time::MissedTickBehavior;

use crate::agent_conversation::AgentConversationNotificationKindV1 as ConvKind;
use crate::agent_conversation_outcome::{ConversationOutcome, read_tail};
use crate::agent_spawn_parent_claim::AgentSpawnParentClaimV1;
use crate::agent_spawn_preview::{AccountChoice, AutoSettings};
use crate::agent_spawn_worktree::AgentSpawnPreviewWorktree as Worktree;
use crate::agent_start::place::{self, Place};
use crate::host_pass::{HostReader, HostReading};
use crate::{
    BackendDispatchError, BackendRequestAuthority, ServiceState, agent_spawn_api,
    agent_spawn_preview, agent_start, now_ms,
};

#[derive(Default)]
pub(crate) struct StartQueue {
    pub(crate) wake: Notify,
    pub(crate) tracker: Arc<da::StartQueueTracker>,
    #[cfg(test)]
    pub(crate) overrides: Mutex<(Option<ProcessorLoad>, Option<MemoryPressure>)>,
}

impl StartQueue {
    fn read_load(&self) -> ComputerLoad {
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

    pub(crate) fn reader(self: &Arc<Self>) -> QueueTerminalReader {
        QueueTerminalReader {
            queue: Arc::clone(self),
            seen: BTreeSet::new(),
        }
    }
}

pub(crate) struct QueueTerminalReader {
    queue: Arc<StartQueue>,
    pub(crate) seen: BTreeSet<da::AgentIdV1>,
}

impl HostReader for QueueTerminalReader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        auth: Option<&da::AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && auth.is_some()
    }

    fn read(&mut self, _: &ServiceState, r: &HostReading) {
        if r.working() {
            self.seen.insert(r.agent_id.clone());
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
    worktree: Option<Worktree>,
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
}

struct QueueHost<'a> {
    state: &'a ServiceState,
    authority: &'a BackendRequestAuthority,
}

fn auto_settings(
    c: &da::QueuedStartCoreV1,
    permission_override: Option<da::ProviderLaunchPermissionOverrideV1>,
) -> AutoSettings {
    AutoSettings {
        schema_version: 1,
        model: c.model.clone(),
        effort: c.effort.clone(),
        interaction_preference: c.interaction_preference,
        send_delivery: c.send_delivery,
        permission_override,
        has_setup_command: c.setup_command.is_some(),
    }
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut events = state.agent_conversations.state_notifications();
    let mut open = true;
    let mut gate = da::QueueEventWakeGate::new(Duration::from_secs(2));
    loop {
        let deadline = gate.pending_deadline();
        tokio::select! {
            _ = interval.tick() => gate.clear_pending(),
            () = state.start_queue.wake.notified() => gate.clear_pending(),
            () = async { tokio::time::sleep_until(deadline.unwrap().into()).await }, if deadline.is_some() => gate.complete_pending(),
            msg = events.recv(), if open && state.start_queue.tracker.has_waiting() => match msg {
                Ok(n) if n.kinds.iter().any(|k| matches!(k, ConvKind::Runtime | ConvKind::PendingRequests | ConvKind::Timeline)) => {
                    if !gate.on_event() { continue; }
                }
                Err(RecvError::Lagged(_)) => if !gate.on_event() { continue; },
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
    op: &str,
    caps: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    da::invoke_agent_start_queue(&QueueHost { state, authority }, op, caps, body).await
}

pub(crate) async fn tick(state: &ServiceState, now: i64) -> Result<(), BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let host = QueueHost {
        state,
        authority: &authority,
    };
    da::tick_agent_start_queue(&host, now).await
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

    fn read_computer_load(&self) -> da::ObservedComputerLoad {
        let l = self.state.start_queue.read_load();
        da::ObservedComputerLoad {
            logical_cores: l.processor.logical_cores,
            physical_memory_bytes: l.memory.physical_memory_bytes,
            load_level: l.processor.level(),
            memory_level: l.memory.level(),
            is_busy: l.is_busy(),
        }
    }

    fn running_chat_bindings(&self) -> Vec<da::AgentInteractionBindingV1> {
        self.state.agent_conversation_runtimes.running_bindings()
    }

    fn is_chat_working<'a>(&'a self, b: da::AgentInteractionBindingV1) -> QueueFuture<'a, bool> {
        Box::pin(async move {
            read_tail(&self.state.store, &b, 2)
                .await
                .ok()
                .flatten()
                .is_some_and(|t| {
                    ConversationOutcome::read(&t, &self.state.agent_conversation_runtimes)
                        .is_working()
                })
        })
    }

    fn resolve_enqueue<'a>(
        &'a self,
        incoming: &'a da::QueueEnqueueBodyV1,
        core: &'a da::QueuedStartCoreV1,
    ) -> QueueFuture<'a, Result<(String, Option<String>), Self::Error>> {
        Box::pin(async move {
            let ex: Extras = serde_json::from_value(incoming.start.clone())
                .map_err(|_| self.map_error(da::QueueError::Invalid(None)))?;
            core.validate_for_enqueue(da::QueuedStartEnqueueFlags {
                source: incoming.source,
                has_cloud_worktree: matches!(ex.worktree, Some(Worktree::Cloud { .. })),
                has_existing_workspace: matches!(
                    ex.worktree,
                    Some(Worktree::ExistingWorkspace { .. })
                ),
                has_account_choice: ex.account_choice.is_some(),
                has_parent_claim: ex.parent_claim.is_some(),
                known_provider: self
                    .state
                    .agent_providers
                    .provider_ids()
                    .any(|id| id == &core.provider_id),
            })
            .map_err(|m| self.map_error(da::QueueError::Invalid(m.map(str::to_owned))))?;
            agent_start::validate_prompt(&core.note, &core.attachments)?;
            if let Some(c) = &ex.parent_claim {
                c.validate()?;
            }
            let project = place::lookup(self.state, &ex.place)
                .await?
                .map(|r| r.project.projection().display_name.clone());
            Ok((
                agent_start::preview_title(core.name.as_deref(), &core.note),
                project,
            ))
        })
    }

    fn lookup_place<'a>(
        &'a self,
        body: &'a Value,
    ) -> QueueFuture<'a, Result<Option<da::ObservedPlace>, da::PlaceLookupError>> {
        Box::pin(async move {
            let ex: Extras = serde_json::from_value(body.clone())
                .map_err(|_| da::PlaceLookupError::InvalidBody)?;
            place::lookup(self.state, &ex.place)
                .await
                .map_err(|_| da::PlaceLookupError::Unavailable)
                .map(|o| {
                    o.map(|r| da::ObservedPlace {
                        project_id: r.project.projection().id.clone(),
                        root: r.project.root().to_path_buf(),
                    })
                })
        })
    }

    fn check_auto_room<'a>(
        &'a self,
        c: &'a da::QueuedStartCoreV1,
    ) -> QueueFuture<'a, Result<(), (String, Option<Value>)>> {
        Box::pin(async move {
            let s = auto_settings(c, c.permission_override);
            agent_spawn_preview::check_auto_provider_room(self.state, s)
                .await
                .map_err(|e| (e.code, e.details))
        })
    }

    fn program_missing(&self, id: &da::ProviderIdV1) -> bool {
        self.state.credential_profiles.program_missing(id)
    }

    fn plan_supported(
        &self,
        id: &da::ProviderIdV1,
        p: &da::AgentExecutionProfileV1,
        c: &da::QueuedStartCoreV1,
        perm: Option<da::ProviderLaunchPermissionOverrideV1>,
    ) -> bool {
        agent_spawn_preview::provider_plan_supported(self.state, id, p, auto_settings(c, perm))
    }

    fn observe_login<'a>(
        &'a self,
        i: &'a da::AgentSpawnPreviewIntentV1,
        m: Option<&'a str>,
        now: i64,
    ) -> QueueFuture<'a, Option<da::ObservedLogin>> {
        Box::pin(async move {
            let l = self
                .state
                .credential_profiles
                .observe_profile_login(&i.provider_id, &i.execution_profile, now)
                .await?;
            Some(da::ObservedLogin {
                signed_in: l.signed_in,
                launch_limit_reset_ms: l.launch_limit(m, now).map(|x| x.resets_at_ms),
                allows_alternative: l.allows_alternative(&i.execution_profile),
            })
        })
    }

    fn has_alternative<'a>(
        &'a self,
        i: &'a da::AgentSpawnPreviewIntentV1,
        m: Option<&'a str>,
        now: i64,
        root: &'a Path,
    ) -> QueueFuture<'a, bool> {
        Box::pin(async move {
            agent_spawn_preview::observe_alternative(self.state, i, m, now, root)
                .await
                .is_some()
        })
    }

    fn observe_recovery_candidates<'a>(
        &'a self,
        i: &'a da::AgentSpawnPreviewIntentV1,
        m: Option<&'a str>,
        pol: da::ProviderRecoveryPolicyV1,
        now: i64,
    ) -> QueueFuture<'a, Option<Vec<da::ProviderRecoveryAccountV1>>> {
        Box::pin(async move {
            let term = !agent_spawn_api::starts_as_chat(&self.state.agent_providers, i);
            let pool = self
                .state
                .credential_profiles
                .observe_recovery_pool(&i.execution_profile, m, None, &pol, now, term)
                .await
                .ok()?;
            Some(
                pol.accounts
                    .into_iter()
                    .filter(|a| {
                        !pool.own.contains(&a.profile)
                            && !pool.set_aside.other_organization.contains(&a.profile)
                    })
                    .collect(),
            )
        })
    }

    fn observe_limit_reset<'a>(
        &'a self,
        id: &'a da::ProviderIdV1,
        p: da::AgentExecutionProfileV1,
        m: Option<&'a str>,
        now: i64,
    ) -> QueueFuture<'a, Option<i64>> {
        Box::pin(async move {
            self.state
                .credential_profiles
                .observe_launch_limit_reset(id, &p, m, now)
                .await
        })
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
