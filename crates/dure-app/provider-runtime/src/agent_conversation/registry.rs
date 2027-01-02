//! Provider command lookup and the observations that live for one registration.
//! Registering a replacement drops the previous runtime's queue observations.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentTimelineStore, DomainStoreErrorV1, OperationIdV1,
    WorkflowSessionGenerationV1,
};
use tokio::sync::Notify;

use super::{
    AgentConversationErrorV1, AgentConversationService, AgentProviderCommandErrorV1,
    AgentProviderCommands,
};
use crate::runtime_login_failures::{ReattachFailure, ReattachFailures, WaitsFor};

#[derive(Clone, Debug)]
pub enum AgentConversationApiErrorV1 {
    PrivateMessage(crate::backend_dispatch_error::BackendDispatchError),
    RequestInvalid,
    /// Resume could not find the original directory on this host.
    WorkspaceUnavailable,
    NotFound,
    Conflict,
    RuntimeUnavailable,
    SteerUnsupported,
    ProviderFailed(AgentProviderCommandErrorV1),
    StoreFailed,
    /// The provider history the read named could not be read: its
    /// transcript, or the credential profile holding it, is gone or changed.
    HistoryUnavailable,
    /// The runtime's own login failed (#2662). It answers as its failure
    /// always did and names the runtime's code beside it for the clients'
    /// words.
    OwnLogin {
        failure: OwnLoginFailureV1,
        reason_code: String,
        /// The check of the account's folder that failed, if one did: one
        /// of a closed list, named beside the code as `reasonCheck`.
        reason_check: Option<&'static str>,
    },
}

/// How the runtime's own login failed (#2662).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnLoginFailureV1 {
    /// The session no longer runs on the login its account names.
    Stale,
    /// The login can't be used.
    Unavailable,
}

impl OwnLoginFailureV1 {
    /// The error this failure answered as before it named its reason, whose
    /// code and disposition it keeps.
    pub fn answers_as(self) -> AgentConversationApiErrorV1 {
        match self {
            Self::Stale => AgentConversationApiErrorV1::Conflict,
            Self::Unavailable => AgentConversationApiErrorV1::RuntimeUnavailable,
        }
    }
}

impl AgentConversationApiErrorV1 {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RequestInvalid | Self::WorkspaceUnavailable => {
                "agent_conversation_request_invalid"
            }
            Self::PrivateMessage(refusal)
                if refusal.code == dure_app::PROJECT_REDACTION_UNREADABLE_CODE_V1 =>
            {
                dure_app::PROJECT_REDACTION_UNREADABLE_CODE_V1
            }
            Self::PrivateMessage(_) => "cloud_task_private",
            Self::NotFound => "agent_conversation_not_found",
            Self::Conflict => "agent_conversation_conflict",
            Self::RuntimeUnavailable => "agent_conversation_runtime_unavailable",
            Self::SteerUnsupported => "agent_conversation_steer_unsupported",
            Self::ProviderFailed(_) => "agent_conversation_provider_failed",
            Self::StoreFailed => "agent_conversation_store_failed",
            Self::HistoryUnavailable => "agent_conversation_history_unavailable",
            Self::OwnLogin { failure, .. } => failure.answers_as().code(),
        }
    }
}

impl From<AgentConversationErrorV1> for AgentConversationApiErrorV1 {
    fn from(error: AgentConversationErrorV1) -> Self {
        match error {
            AgentConversationErrorV1::Store(DomainStoreErrorV1::InvalidRecord { .. }) => {
                Self::RequestInvalid
            }
            AgentConversationErrorV1::Store(DomainStoreErrorV1::NotFound { .. }) => Self::NotFound,
            AgentConversationErrorV1::Store(
                DomainStoreErrorV1::IdentityConflict { .. }
                | DomainStoreErrorV1::IdempotencyConflict { .. },
            ) => Self::Conflict,
            // The conversation takes no input now: senders already present
            // this code as "cannot take input now".
            AgentConversationErrorV1::Store(DomainStoreErrorV1::Unavailable { .. }) => {
                Self::RuntimeUnavailable
            }
            AgentConversationErrorV1::Store(_) | AgentConversationErrorV1::Clock => {
                Self::StoreFailed
            }
            AgentConversationErrorV1::Provider(error) if error.code == "steer_unsupported" => {
                Self::SteerUnsupported
            }
            AgentConversationErrorV1::Provider(error) => Self::ProviderFailed(error),
        }
    }
}

struct BoundRuntime {
    binding: AgentInteractionBindingV1,
    commands: Arc<dyn AgentProviderCommands>,
    /// One observation per attached conversation. Retiring or reattaching
    /// the provider drops it, even if the binding itself did not change.
    queue_wait: Arc<QueueWait>,
}

/// Provider-neutral command lookup. Provider adapters register only a complete,
/// exact binding after their private runtime has reached readiness.
#[derive(Default)]
pub struct AgentConversationRuntimeRegistry {
    runtimes: RwLock<BTreeMap<AgentInteractionSessionIdV1, BoundRuntime>>,
    /// Per conversation, each admitted close and the runtime it closes.
    command_blocks: RwLock<
        BTreeMap<AgentInteractionSessionIdV1, BTreeMap<OperationIdV1, AgentProviderRuntimeFenceV1>>,
    >,
    /// Signalled by each registration: input that waits for a runtime can
    /// start, whoever launched it (runtime recovery, a client's recover,
    /// startup restore).
    registered: Notify,
    /// The conversations registered since the conversation loop last took
    /// them, each once, so it holds one entry per conversation at most: a
    /// turn a relaunch cut off is told on the step their registration wakes
    /// (#3099).
    registered_since: Mutex<BTreeSet<AgentInteractionSessionIdV1>>,
    /// Each conversation whose exact runtime recovery or a Resume could not
    /// reattach on its own login, or that only a person can start again,
    /// until a runtime registers for it (#2662).
    reattach_failures: ReattachFailures,
    /// The Agents a usage limit stopped, as the activity feed last read each,
    /// so that only their conversations are read for when it resets (#4588).
    stopped_at_limit: Mutex<BTreeSet<AgentIdV1>>,
}

impl AgentConversationRuntimeRegistry {
    /// Bindings of Chat conversations with a registered runtime.
    pub fn running_bindings(&self) -> Vec<AgentInteractionBindingV1> {
        self.runtimes
            .read()
            .map(|r| r.values().map(|b| b.binding.clone()).collect())
            .unwrap_or_default()
    }

    pub fn preflight(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        let runtimes = self
            .runtimes
            .read()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?;
        if runtimes
            .get(&binding.interaction_session_id)
            .is_some_and(|current| !current.binding.same_runtime_authority(binding))
        {
            return Err(AgentConversationApiErrorV1::Conflict);
        }
        Ok(())
    }

    /// Settle inputs left open by an earlier backend before a new command
    /// can observe them. Idle providers (including Pi and ACP) can also
    /// disprove queued starts left open before the prompt was sent.
    pub async fn register_attached<S: AgentTimelineStore + 'static>(
        &self,
        service: &AgentConversationService<S>,
        binding: &AgentInteractionBindingV1,
        commands: Arc<dyn AgentProviderCommands>,
    ) -> Result<(), AgentConversationApiErrorV1> {
        let idle = commands.attached_idle();
        if commands.turn_replies().is_some() || commands.steers() || idle {
            service
                .recover_turn_effects(binding, commands.queues_steers(), idle)
                .await?;
        }
        self.register(binding.clone(), commands)
    }

    pub fn register(
        &self,
        binding: AgentInteractionBindingV1,
        commands: Arc<dyn AgentProviderCommands>,
    ) -> Result<(), AgentConversationApiErrorV1> {
        let mut runtimes = self
            .runtimes
            .write()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?;
        if let Some(current) = runtimes.get(&binding.interaction_session_id)
            && !current.binding.same_runtime_authority(&binding)
        {
            return Err(AgentConversationApiErrorV1::Conflict);
        }
        let interaction_session_id = binding.interaction_session_id.clone();
        runtimes.insert(
            interaction_session_id.clone(),
            BoundRuntime {
                binding,
                commands,
                queue_wait: Arc::default(),
            },
        );
        drop(runtimes);
        self.reattach_failures.registered(&interaction_session_id);
        if let Ok(mut since) = self.registered_since.lock() {
            since.insert(interaction_session_id);
        }
        self.registered.notify_one();
        Ok(())
    }

    /// Keeps that recovery or a Resume could not reattach `binding`'s runtime
    /// on its own login, with the runtime's code and the check of its
    /// account's folder that failed, if one did, until a runtime registers
    /// for its conversation (#2662). A runtime that took the conversation
    /// meanwhile keeps none. True when readers of the conversation read
    /// something new.
    pub fn keep_login_failure(
        &self,
        binding: &AgentInteractionBindingV1,
        reason_code: &str,
        check: Option<&'static str>,
    ) -> bool {
        self.keep_reattach_failure(binding, reason_code, check, WaitsFor::Login)
    }

    /// Keeps that only a person can start `binding`'s runtime again after
    /// its refusal, with the refusal's code and `waits_for`, which is not a
    /// login's, as a login failure is kept and cleared (#2662).
    pub fn keep_park(
        &self,
        binding: &AgentInteractionBindingV1,
        reason_code: &str,
        waits_for: WaitsFor,
    ) -> bool {
        debug_assert_ne!(waits_for, WaitsFor::Login);
        self.keep_reattach_failure(binding, reason_code, None, waits_for)
    }

    fn keep_reattach_failure(
        &self,
        binding: &AgentInteractionBindingV1,
        reason_code: &str,
        check: Option<&'static str>,
        waits_for: WaitsFor,
    ) -> bool {
        self.reattach_failures
            .keep(binding, reason_code, check, waits_for, || {
                self.runtimes.read().is_ok_and(|runtimes| {
                    runtimes
                        .get(&binding.interaction_session_id)
                        .is_some_and(|bound| bound.binding.same_runtime_authority(binding))
                })
            })
    }

    /// Why recovery or a Resume could not reattach `binding`'s runtime, on
    /// its own login or at all until a person resumes it, while that holds
    /// for this binding.
    pub fn reattach_failure(&self, binding: &AgentInteractionBindingV1) -> Option<ReattachFailure> {
        self.reattach_failures.of(binding)
    }

    /// What a reading of the Agent's conversation found: whether it stands
    /// still on a turn a usage limit stopped (`chat_limits`).
    pub fn note_limit_stop(&self, agent_id: &AgentIdV1, stopped: bool) {
        let mut agents = self
            .stopped_at_limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !stopped {
            agents.remove(agent_id);
        } else if !agents.contains(agent_id) {
            agents.insert(agent_id.clone());
        }
    }

    /// The Agents whose last reading stood still on such a turn.
    pub fn stopped_at_limit(&self) -> Vec<AgentIdV1> {
        let agents = self.stopped_at_limit.lock();
        let agents = agents.unwrap_or_else(PoisonError::into_inner);
        agents.iter().cloned().collect()
    }

    /// The Agents whose login failure or park a registration cleared since the last
    /// call, so their readers read them again: a registration that doesn't
    /// start their queued input changes nothing else they read.
    pub fn take_cleared_waits(&self) -> Vec<AgentIdV1> {
        self.reattach_failures.take_cleared()
    }

    /// The conversation was stopped: nothing of it waits on its login or a
    /// Resume.
    pub fn forget_reattach_failure(&self, interaction_session_id: &AgentInteractionSessionIdV1) {
        self.reattach_failures.forget(interaction_session_id);
    }

    /// Resolves once a runtime has been registered. A registration while
    /// nobody waits is kept for the next wait, so none is missed.
    pub async fn registered(&self) {
        self.registered.notified().await;
    }

    /// The conversations registered since the last call, each once.
    pub fn take_registered(&self) -> Vec<AgentInteractionSessionIdV1> {
        self.registered_since
            .lock()
            .map(|mut since| std::mem::take(&mut *since).into_iter().collect())
            .unwrap_or_default()
    }

    /// Keeps `interaction_session_ids`, taken and not yet followed up, for
    /// the next [`Self::take_registered`].
    pub fn keep_registered(
        &self,
        interaction_session_ids: impl IntoIterator<Item = AgentInteractionSessionIdV1>,
    ) {
        if let Ok(mut since) = self.registered_since.lock() {
            since.extend(interaction_session_ids);
        }
    }

    pub fn retire(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        runtime: &AgentProviderRuntimeFenceV1,
    ) -> Result<bool, AgentConversationApiErrorV1> {
        let mut runtimes = self
            .runtimes
            .write()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?;
        if runtimes
            .get(interaction_session_id)
            .is_some_and(|bound| bound.binding.runtime == *runtime)
        {
            runtimes.remove(interaction_session_id);
            return Ok(true);
        }
        Ok(false)
    }

    /// Projects a durable runtime-close admission into the command hot path.
    /// Registration remains allowed so a recovered provider process can be
    /// attached solely for exact stop, but no further user command resolves
    /// for the runtime `binding` names. A runtime bound later in the same
    /// conversation, as when a kept Agent is resumed, is not the one closed,
    /// and resolves (#2558).
    ///
    /// Keying the block by runtime relies on three store rules: while a close
    /// is in effect the conversation's runtime fence can't change; a close
    /// names the conversation's current binding when it is admitted; and a
    /// runtime generation is never used twice in one conversation. So while
    /// the close holds, the current binding is the closed one, and a new
    /// runtime appears only after the close has stopped and a successor
    /// commits.
    pub fn block_commands_for_close(
        &self,
        binding: &AgentInteractionBindingV1,
        operation_id: &OperationIdV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        self.command_blocks
            .write()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?
            .entry(binding.interaction_session_id.clone())
            .or_default()
            .insert(operation_id.clone(), binding.runtime.clone());
        Ok(())
    }

    /// Releases only the hot-path projection of a close attempt whose durable
    /// journal retained the source. The caller owns the per-Agent operation
    /// lock and advances the journal before removing this block.
    pub fn unblock_commands_after_retained_close(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        operation_id: &OperationIdV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        let mut blocks = self
            .command_blocks
            .write()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?;
        let remove_session = blocks
            .get_mut(interaction_session_id)
            .is_some_and(|owners| {
                owners.remove(operation_id);
                owners.is_empty()
            });
        if remove_session {
            blocks.remove(interaction_session_id);
        }
        Ok(())
    }

    pub fn resolve(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Arc<dyn AgentProviderCommands>, AgentConversationApiErrorV1> {
        if self
            .command_blocks
            .read()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?
            .get(&binding.interaction_session_id)
            .is_some_and(|closes| closes.values().any(|closed| *closed == binding.runtime))
        {
            return Err(AgentConversationApiErrorV1::NotFound);
        }
        self.for_stop(binding)
    }

    pub fn queue_wait(&self, binding: &AgentInteractionBindingV1) -> Option<Arc<QueueWait>> {
        let runtimes = self.runtimes.read().ok()?;
        let bound = runtimes.get(&binding.interaction_session_id)?;
        bound
            .binding
            .same_runtime_authority(binding)
            .then(|| Arc::clone(&bound.queue_wait))
    }

    /// A close blocks new input before asking the exact runtime to stop.
    pub fn for_stop(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Arc<dyn AgentProviderCommands>, AgentConversationApiErrorV1> {
        let runtimes = self
            .runtimes
            .read()
            .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)?;
        let bound = runtimes
            .get(&binding.interaction_session_id)
            .ok_or(AgentConversationApiErrorV1::RuntimeUnavailable)?;
        if !bound.binding.same_runtime_authority(binding) {
            return Err(AgentConversationApiErrorV1::Conflict);
        }
        Ok(Arc::clone(&bound.commands))
    }
}

/// Private to one runtime registration. The queue position and request
/// time can both be reused, so compare the actual first eligible input.
#[derive(Default)]
pub struct QueueWait(Mutex<Option<(QueueObservation, bool)>>);

pub struct QueueObservation {
    pub session: WorkflowSessionGenerationV1,
    pub first: AgentClientMessageIdV1,
    pub since_ms: i64,
    pub through: i64,
    pub completed: i64,
}

impl QueueWait {
    pub fn update(&self, current: Option<QueueObservation>, now: i64) -> bool {
        let Ok(mut last) = self.0.lock() else {
            return false;
        };
        let Some(current) = current.filter(|o| {
            o.since_ms > 0 && o.since_ms <= now && (0..=o.through).contains(&o.completed)
        }) else {
            *last = None;
            return false;
        };
        let mut finished = false;
        if let Some((previous, already_finished)) = last.as_ref() {
            // Concurrent listings can finish out of order.
            if current.through < previous.through || current.completed < previous.completed {
                return false;
            }
            if current.session == previous.session
                && current.first == previous.first
                && current.since_ms == previous.since_ms
            {
                // A later completion must also be beyond the earlier queue snapshot.
                finished = *already_finished || current.completed > previous.through;
            }
        }
        let show = finished && now - current.since_ms >= 15 * 60_000;
        *last = Some((current, finished));
        show
    }
}
