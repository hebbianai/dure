mod deliver_input;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentIdV1, AgentInputOriginV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1,
    AgentProviderRuntimeFenceV1, AgentQueuedInputRouteV1, AgentStartTurnIntentV1,
    AgentTimelineFailureV1, AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore,
    AgentTurnEffectReceiptV1, DomainStoreErrorV1, OperationIdV1,
};
use dure_backend_client::local_stream::{LocalStream, LocalWriteHalf};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, broadcast};
use tokio::time::timeout;

use crate::agent_conversation::{
    AgentConversationErrorV1, AgentConversationNotificationV1, AgentConversationService,
    AgentProviderCommandErrorV1, AgentProviderCommands,
};
use crate::agent_runtime_projection::{self, AgentRuntimeObservedV1};
use crate::runtime_login_failures::{ReattachFailure, ReattachFailures, WaitsFor};
use crate::{
    BACKEND_ERROR_KIND, BACKEND_PROTOCOL_API, BACKEND_RESPONSE_KIND, BackendDispatchError,
    BackendRequest, MAX_RESPONSE_BYTES, REQUEST_DEADLINE, REQUEST_IO_TIMEOUT, ServiceState,
    agent_conversation_api_error, backend_error_body, backend_observation,
    requests_persistent_connection, validate_request,
};

pub const INSPECT_OPERATION: &str = "agent_conversation.inspect";
pub const INSPECT_INPUT_OPERATION: &str = "agent_conversation.inspect_input";
pub const INPUT_WAIT_CAPABILITY: &str = "agent_conversation.inspect_input.wait.v1";
pub const READ_QUEUE_OPERATION: &str = "agent_conversation.read_queue";
pub const READ_OPERATION: &str = "agent_conversation.read";
pub const RECOVER_OPERATION: &str = "agent_conversation.recover";
pub const SUBSCRIBE_OPERATION: &str = "agent_conversation.subscribe";
pub const START_TURN_OPERATION: &str = "agent_conversation.start_turn";
pub const CONTINUE_TURN_OPERATION: &str = "agent_conversation.continue_turn";
pub const STEER_TURN_OPERATION: &str = "agent_conversation.steer_turn";
pub const ENQUEUE_TURN_OPERATION: &str = "agent_conversation.enqueue_turn";
pub const DELIVER_INPUT_OPERATION: &str = "agent_conversation.deliver_input";
pub const CANCEL_QUEUED_TURN_OPERATION: &str = "agent_conversation.cancel_queued_turn";
pub const ANSWER_PENDING_OPERATION: &str = "agent_conversation.answer_pending";
pub const INTERRUPT_TURN_OPERATION: &str = "agent_conversation.interrupt_turn";
/// Reads and subscriptions that show Dure's notices typed (#1795).
pub const READ_V8_CAPABILITY: &str = "agent_conversation.read.v8";
pub const SUBSCRIBE_V8_CAPABILITY: &str = "agent_conversation.subscribe.v8";
/// Reads and subscriptions that also show a message from an agent on
/// another backend as Dure's notice (#1799).
pub const READ_V9_CAPABILITY: &str = "agent_conversation.read.v9";
pub const SUBSCRIBE_V9_CAPABILITY: &str = "agent_conversation.subscribe.v9";
/// Reads and subscriptions that show every notice typed, with its summary,
/// which is what they show of a kind they don't know (#2790).
pub const READ_V10_CAPABILITY: &str = "agent_conversation.read.v10";
pub const SUBSCRIBE_V10_CAPABILITY: &str = "agent_conversation.subscribe.v10";

/// Whether a request for `operation` that requires `required_capabilities`
/// may carry the person's mark (`inputOrigin`): turn input the conversation
/// admits, from a client that knows this backend reads the mark. Any other
/// request with it is refused, an agent's route among them (the
/// orchestration tools, a linked computer's relay).
pub fn takes_input_origin(operation: &str, required_capabilities: &[String]) -> bool {
    matches!(
        operation,
        START_TURN_OPERATION
            | STEER_TURN_OPERATION
            | ENQUEUE_TURN_OPERATION
            | DELIVER_INPUT_OPERATION
    ) && required_capabilities
        .iter()
        .any(|capability| capability == dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1)
}

/// The form of a conversation read a client asked for: its page, its
/// subscription, queue and input. A client sees typed the notices of
/// each kind its form carries (`AgentNoticeKindV1::first_read_version`), and
/// every other one exactly as an older form answered, a notice being the
/// user message it was before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadForm {
    version: u16,
    input_wait: bool,
    pub(crate) selection: bool,
}

impl ReadForm {
    pub const V7: Self = Self {
        version: 7,
        input_wait: false,
        selection: false,
    };
    pub const V8: Self = Self {
        version: 8,
        ..Self::V7
    };
    pub const V9: Self = Self {
        version: 9,
        ..Self::V7
    };
    pub const V10: Self = Self {
        version: 10,
        ..Self::V7
    };

    pub fn of(required_capabilities: &[String]) -> Self {
        let names = |read: &str, subscribe: &str| {
            required_capabilities
                .iter()
                .any(|capability| capability == read || capability == subscribe)
        };
        let page = if names(READ_V10_CAPABILITY, SUBSCRIBE_V10_CAPABILITY) {
            Self::V10
        } else if names(READ_V9_CAPABILITY, SUBSCRIBE_V9_CAPABILITY) {
            Self::V9
        } else if names(READ_V8_CAPABILITY, SUBSCRIBE_V8_CAPABILITY) {
            Self::V8
        } else {
            Self::V7
        };
        Self {
            selection: required_capabilities
                .iter()
                .any(|name| name == dure_phone_hub::agent_chat::SELECTION_CAPABILITY),
            input_wait: required_capabilities
                .iter()
                .any(|name| name == INPUT_WAIT_CAPABILITY),
            ..page
        }
    }

    /// Its version of `agent_conversation.read`.
    pub const fn version(self) -> u16 {
        self.version
    }

    pub fn shape(self, read: AgentTimelineReadV1) -> AgentTimelineReadV1 {
        read.for_read(self.version())
    }
}

#[derive(Clone, Debug)]
pub enum AgentConversationApiErrorV1 {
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
    queue_wait: Arc<crate::session_chat_runtime::QueueWait>,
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
    pub(crate) fn running_bindings(&self) -> Vec<AgentInteractionBindingV1> {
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
    /// can observe them. Pi tracks start replies even though it cannot steer.
    pub(crate) async fn register_attached<S: AgentTimelineStore + 'static>(
        &self,
        service: &AgentConversationService<S>,
        binding: &AgentInteractionBindingV1,
        commands: Arc<dyn AgentProviderCommands>,
    ) -> Result<(), AgentConversationApiErrorV1> {
        if commands.turn_replies().is_some() || commands.steers() {
            service
                .recover_turn_effects(binding, commands.queues_steers())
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
    pub(crate) fn keep_login_failure(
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
    pub(crate) fn keep_park(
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
    pub(crate) fn reattach_failure(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<ReattachFailure> {
        self.reattach_failures.of(binding)
    }

    /// What a reading of the Agent's conversation found: whether it stands
    /// still on a turn a usage limit stopped (`chat_limits`).
    pub(crate) fn note_limit_stop(&self, agent_id: &AgentIdV1, stopped: bool) {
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
    pub(crate) fn stopped_at_limit(&self) -> Vec<AgentIdV1> {
        let agents = self.stopped_at_limit.lock();
        let agents = agents.unwrap_or_else(PoisonError::into_inner);
        agents.iter().cloned().collect()
    }

    /// The Agents whose login failure or park a registration cleared since the last
    /// call, so their readers read them again: a registration that doesn't
    /// start their queued input changes nothing else they read.
    pub(crate) fn take_cleared_waits(&self) -> Vec<AgentIdV1> {
        self.reattach_failures.take_cleared()
    }

    /// The conversation was stopped: nothing of it waits on its login or a
    /// Resume.
    pub(crate) fn forget_reattach_failure(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) {
        self.reattach_failures.forget(interaction_session_id);
    }

    /// Resolves once a runtime has been registered. A registration while
    /// nobody waits is kept for the next wait, so none is missed.
    pub(crate) async fn registered(&self) {
        self.registered.notified().await;
    }

    /// The conversations registered since the last call, each once.
    pub(crate) fn take_registered(&self) -> Vec<AgentInteractionSessionIdV1> {
        self.registered_since
            .lock()
            .map(|mut since| std::mem::take(&mut *since).into_iter().collect())
            .unwrap_or_default()
    }

    /// Keeps `interaction_session_ids`, taken and not yet followed up, for
    /// the next [`Self::take_registered`].
    pub(crate) fn keep_registered(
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

    pub(crate) fn resolve(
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

    pub(crate) fn queue_wait(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<Arc<crate::session_chat_runtime::QueueWait>> {
        let runtimes = self.runtimes.read().ok()?;
        let bound = runtimes.get(&binding.interaction_session_id)?;
        bound
            .binding
            .same_runtime_authority(binding)
            .then(|| Arc::clone(&bound.queue_wait))
    }

    /// A close blocks new input before asking the exact runtime to stop.
    pub(crate) fn for_stop(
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

pub struct AgentConversationSubscriptionV1 {
    pub initial: AgentTimelineReadV1,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub notifications: broadcast::Receiver<AgentConversationNotificationV1>,
}

/// What a subscriber is told next about its conversation.
pub(crate) enum AgentConversationChangeV1 {
    Changed(AgentConversationNotificationV1),
    /// Announcements were dropped: read the conversation again.
    ResetRequired,
}

impl AgentConversationSubscriptionV1 {
    /// The next change to the subscribed conversation, or `None` once the
    /// conversation service is gone. Dropping the future loses nothing.
    pub(crate) async fn next(&mut self) -> Option<AgentConversationChangeV1> {
        loop {
            match self.notifications.recv().await {
                Ok(notification)
                    if notification.interaction_session_id == self.interaction_session_id =>
                {
                    return Some(AgentConversationChangeV1::Changed(notification));
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return Some(AgentConversationChangeV1::ResetRequired);
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

pub struct AgentConversationApi<S> {
    runtime_registry: Arc<AgentConversationRuntimeRegistry>,
    service: Arc<AgentConversationService<S>>,
}

/// Where input for an agent stands ([`AgentConversationApi::steer_input`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InputState {
    /// A direct steer whose original reply is still outstanding.
    Awaiting,
    Undelivered,
    /// Waiting in the queue for the next turn.
    Queued,
    /// Taken into a turn: steered into a running one, or started one from
    /// the queue.
    Taken,
    /// Withdrawn from the queue before a turn took it.
    Canceled,
    /// Recorded as a steer that its provider refused.
    SteerRefused,
}

impl InputState {
    fn of_queued(state: dure_app::AgentQueuedTurnStateV1) -> Self {
        match state {
            dure_app::AgentQueuedTurnStateV1::Queued => Self::Queued,
            dure_app::AgentQueuedTurnStateV1::Dispatched => Self::Taken,
            dure_app::AgentQueuedTurnStateV1::Canceled => Self::Canceled,
        }
    }
}

/// Where input [`AgentConversationApi::queue_unsteered`] queued is now:
/// under its own ID, or under the second one it was queued under after its
/// provider refused the steer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HeldInput {
    pub(crate) client_message_id: dure_app::AgentClientMessageIdV1,
    pub(crate) state: InputState,
}

fn held(intent: &AgentStartTurnIntentV1, state: InputState) -> HeldInput {
    HeldInput {
        client_message_id: intent.client_message_id.clone(),
        state,
    }
}

/// The second ID input takes into the queue after its steer was refused.
fn refused_steer_requeue(
    intent: &AgentStartTurnIntentV1,
) -> Result<AgentStartTurnIntentV1, AgentConversationApiErrorV1> {
    let id = refused_steer_requeue_id(&intent.client_message_id)?;
    let invalid = |_| AgentConversationApiErrorV1::RequestInvalid;
    Ok(AgentStartTurnIntentV1 {
        turn_id: dure_app::AgentTurnIdV1::new(id.as_str()).map_err(invalid)?,
        client_message_id: id,
        ..intent.clone()
    })
}

/// The ID input is queued under after its provider refused it as a steer.
pub(crate) fn refused_steer_requeue_id(
    id: &dure_app::AgentClientMessageIdV1,
) -> Result<dure_app::AgentClientMessageIdV1, AgentConversationApiErrorV1> {
    dure_app::AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(id.as_str()))
        .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)
}

impl<S> AgentConversationApi<S>
where
    S: AgentTimelineStore + 'static,
{
    pub fn new(
        service: Arc<AgentConversationService<S>>,
        runtime_registry: Arc<AgentConversationRuntimeRegistry>,
    ) -> Self {
        Self {
            runtime_registry,
            service,
        }
    }

    /// Answers one operation, a read in the form v7 answers it, and turn
    /// input as no route's in particular.
    pub async fn dispatch(
        &self,
        operation: &str,
        body: &Value,
    ) -> Option<Result<Value, AgentConversationApiErrorV1>>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        self.dispatch_as(operation, body, ReadForm::V7, None).await
    }

    /// Answers one operation, a read in the form the client asked for, and
    /// turn input as coming on the route `origin` names.
    pub async fn dispatch_as(
        &self,
        operation: &str,
        body: &Value,
        form: ReadForm,
        origin: Option<AgentInputOriginV1>,
    ) -> Option<Result<Value, AgentConversationApiErrorV1>>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        match operation {
            INSPECT_OPERATION => Some(self.inspect(body).await),
            READ_OPERATION => Some(self.read(body, form).await),
            READ_QUEUE_OPERATION => Some(self.read_queue(body, form).await),
            INSPECT_INPUT_OPERATION => Some(self.inspect_input(body, form).await),
            START_TURN_OPERATION => Some(self.start_turn(body, origin).await),
            CONTINUE_TURN_OPERATION => Some(self.continue_turn(body).await),
            STEER_TURN_OPERATION => Some(self.steer_turn(body, origin).await),
            ENQUEUE_TURN_OPERATION => Some(self.enqueue_turn(body, origin).await),
            DELIVER_INPUT_OPERATION => Some(self.deliver_client_input(body, origin).await),
            CANCEL_QUEUED_TURN_OPERATION => Some(self.cancel_queued_turn(body).await),
            ANSWER_PENDING_OPERATION => Some(self.answer_pending(body).await),
            INTERRUPT_TURN_OPERATION => Some(self.interrupt_turn(body).await),
            _ => None,
        }
    }

    pub async fn subscribe(
        &self,
        body: &Value,
    ) -> Result<AgentConversationSubscriptionV1, AgentConversationApiErrorV1> {
        let request: AgentTimelineReadRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        request
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let notifications = self.service.subscribe();
        let initial = self.service.read_shown(&request).await?;
        Ok(AgentConversationSubscriptionV1 {
            interaction_session_id: request.interaction_session_id,
            initial,
            notifications,
        })
    }

    pub(crate) async fn publish_goal_change(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        self.service
            .publish_goal_change(agent_id)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn publish_recovery_change(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        self.service
            .publish_projection_change(
                agent_id,
                crate::agent_conversation::AgentConversationNotificationKindV1::Recovery,
            )
            .await
            .map_err(Into::into)
    }

    /// Announces that the Agent's runtime was stopped or changed, so readers
    /// of its conversation (the app's chat runtime tier among them) read its
    /// state again. A no-op for an Agent without a chat conversation.
    pub(crate) async fn publish_runtime_change(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<(), AgentConversationApiErrorV1> {
        self.service
            .publish_projection_change(
                agent_id,
                crate::agent_conversation::AgentConversationNotificationKindV1::Runtime,
            )
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn binding(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Option<AgentInteractionBindingV1>, AgentConversationApiErrorV1> {
        self.service
            .binding(interaction_session_id)
            .await
            .map_err(Into::into)
    }

    #[cfg(test)]
    pub(crate) fn notifications(&self) -> broadcast::Receiver<AgentConversationNotificationV1> {
        self.service.subscribe()
    }

    /// Notifications excluding `LiveText`-only streaming token deltas, so state
    /// followers do not lag and trigger full snapshots during heavy streaming.
    pub(crate) fn state_notifications(
        &self,
    ) -> broadcast::Receiver<AgentConversationNotificationV1> {
        self.service.subscribe_state()
    }

    /// The service that commits provider events and announces each change,
    /// including a session the backend ends in a stopped provider's place.
    pub(crate) fn service(&self) -> &Arc<AgentConversationService<S>> {
        &self.service
    }

    pub(crate) async fn start_goal_turn(
        &self,
        request: &dure_app::AgentGoalTurnRequestV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentGoalStore,
    {
        let commands = self
            .commands(&request.intent.interaction_session_id)
            .await?;
        self.service
            .start_goal_turn(commands.as_ref(), request)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn start_recovery_turn(
        &self,
        record: &dure_app::AgentRecoveryRecordV1,
        policy_override: Option<&dure_app::ProviderRecoveryPolicyV1>,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentRecoveryStore,
    {
        let commands = self.commands(&record.source.interaction_session_id).await?;
        self.service
            .start_recovery_turn(commands.as_ref(), &record.attempt_id, policy_override)
            .await
            .map_err(Into::into)
    }

    async fn inspect(&self, body: &Value) -> Result<Value, AgentConversationApiErrorV1> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct InspectBody {
            schema_version: u16,
            agent_id: AgentIdV1,
        }

        let body: InspectBody = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if body.schema_version != AGENT_TIMELINE_SCHEMA_VERSION_V1 {
            return Err(AgentConversationApiErrorV1::RequestInvalid);
        }
        let binding = self.service.binding_for_agent(&body.agent_id).await?;
        Ok(json!({ "schemaVersion": 1, "binding": binding }))
    }

    async fn read(
        &self,
        body: &Value,
        form: ReadForm,
    ) -> Result<Value, AgentConversationApiErrorV1> {
        let request: AgentTimelineReadRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        request
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let read = form.shape(self.service.read_shown(&request).await?);
        Ok(json!({ "schemaVersion": 1, "read": read }))
    }

    async fn start_turn(
        &self,
        body: &Value,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, AgentConversationApiErrorV1> {
        let intent: AgentStartTurnIntentV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let receipt = self.start_turn_intent(&intent, origin).await?;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    async fn continue_turn(&self, body: &Value) -> Result<Value, AgentConversationApiErrorV1> {
        let request: dure_app::AgentContinueTurnRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        request
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let commands = self
            .commands(&request.intent.interaction_session_id)
            .await?;
        let receipt = self
            .service
            .continue_turn(commands.as_ref(), &request)
            .await?;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    async fn enqueue_turn(
        &self,
        body: &Value,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let intent: AgentStartTurnIntentV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let receipt = self
            .service
            .enqueue_turn(&intent, origin, AgentQueuedInputRouteV1::Sent)
            .await?;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    /// Queues input no running turn took. Its input ID is the idempotency key:
    /// input already queued, or taken into a turn, is not queued again.
    /// `route` says how it came, and `origin` marks what the person wrote
    /// themselves.
    pub(crate) async fn queue_input(
        &self,
        intent: &AgentStartTurnIntentV1,
        route: AgentQueuedInputRouteV1<'_>,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<(), AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if self.intent_state(intent).await? != InputState::Undelivered {
            return Ok(());
        }
        match self.service.enqueue_turn(intent, origin, route).await {
            Ok(_) => Ok(()),
            // Queued meanwhile under the same ID.
            Err(AgentConversationErrorV1::Store(DomainStoreErrorV1::IdempotencyConflict {
                ..
            })) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Withdraws input queued and not yet started.
    pub(crate) async fn cancel_queued(
        &self,
        request: &dure_app::AgentCancelQueuedTurnV1,
    ) -> Result<(), AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        self.withdraw(request).await.map(|_| ())
    }

    async fn withdraw(
        &self,
        request: &dure_app::AgentCancelQueuedTurnV1,
    ) -> Result<dure_app::AgentQueuedTurnRecordV1, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        // A replacement backend cannot inherit a live admission guard.
        // Even while closing, the old provider can still be awaiting a reply.
        Ok(self
            .service
            .cancel_queued_turn(request, &|binding| {
                self.runtime_registry
                    .for_stop(binding)
                    .is_ok_and(|provider| {
                        provider
                            .admission(None)
                            .is_some_and(crate::agent_conversation::Admission::awaiting_answer)
                    })
            })
            .await?)
    }

    /// Delivers input this backend gives the agent itself (such as an inbox
    /// message, one relayed from another computer, or a warning): into a
    /// running non-person turn at its next step, or into the queue when no
    /// turn runs, the running turn carries a person input, or the provider
    /// can't take it. An agent's `dure send` goes through
    /// `deliver_client_input`, which joins a person's turn too (#4189).
    /// `intent` is the turn it would start. Its input ID is the idempotency
    /// key: input already delivered is not delivered again. Input that is
    /// Dure's `notice` is kept as it, in the turn that takes it or while it
    /// waits.
    pub(crate) async fn deliver_input(
        &self,
        intent: &AgentStartTurnIntentV1,
        notice: Option<&dure_app::AgentNoticeV1>,
    ) -> Result<HeldInput, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let steered = self.steer_background_input_from(intent, notice).await?;
        let route = AgentQueuedInputRouteV1::Backend(notice);
        self.queue_unsteered(intent, steered, None, route).await
    }

    /// Steers background/non-person input into a running turn unless that turn
    /// carries a person input, returning where the input stands.
    pub(crate) async fn steer_background_input(
        &self,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        self.steer_background_input_from(intent, None).await
    }

    async fn steer_background_input_from(
        &self,
        intent: &AgentStartTurnIntentV1,
        notice: Option<&dure_app::AgentNoticeV1>,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if self.intent_state(intent).await? == InputState::Undelivered
            && let Some(turn_id) = self.running_turn(intent).await?
        {
            let steer = AgentStartTurnIntentV1 {
                turn_id,
                ..intent.clone()
            };
            if let Ok(commands) = self.commands(&intent.interaction_session_id).await {
                let _ = self
                    .service
                    .steer_background_turn_from(commands.as_ref(), &steer, notice)
                    .await;
            }
        }
        self.intent_state(intent).await
    }

    /// Steers input into the turn the conversation runs now, if any, and
    /// returns where the input stands: taken when the provider took
    /// it. What the steer left in the store decides: a steer refused before
    /// it was recorded (the turn just ended, no runtime, a provider that
    /// takes nothing mid-turn) leaves the input undelivered.
    pub(crate) async fn steer_input(
        &self,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        self.steer_input_from(
            intent,
            origin,
            crate::agent_conversation::SteerPolicy::Direct,
        )
        .await
    }

    pub(crate) async fn steer_input_from(
        &self,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        policy: crate::agent_conversation::SteerPolicy,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if self.intent_state(intent).await? == InputState::Undelivered
            && let Some(turn_id) = self.running_turn(intent).await?
        {
            let steer = AgentStartTurnIntentV1 {
                turn_id,
                ..intent.clone()
            };
            if let Ok(commands) = self.commands(&intent.interaction_session_id).await {
                let _ = self
                    .service
                    .steer_turn_from(commands.as_ref(), &steer, origin, policy)
                    .await;
            }
        }
        self.intent_state(intent).await
    }

    /// Queues input that no running turn took ([`Self::steer_input`]
    /// says where it stands): under its own ID, or, after its provider
    /// refused the steer, which stays in the timeline without reaching the
    /// agent, under a second one. It waits as input that came by `route`.
    pub(crate) async fn queue_unsteered(
        &self,
        intent: &AgentStartTurnIntentV1,
        steered: InputState,
        origin: Option<AgentInputOriginV1>,
        route: AgentQueuedInputRouteV1<'_>,
    ) -> Result<HeldInput, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let intent = match steered {
            InputState::Undelivered => intent.clone(),
            InputState::SteerRefused => {
                let queued = refused_steer_requeue(intent)?;
                match self.intent_state(&queued).await? {
                    InputState::Undelivered => queued,
                    state => return Ok(held(&queued, state)),
                }
            }
            state => return Ok(held(intent, state)),
        };
        self.queue_input(&intent, route, origin).await?;
        Ok(held(&intent, self.intent_state(&intent).await?))
    }

    /// Tells the conversation's readers that Dure's notice that waits in its
    /// queue says something new.
    pub(crate) async fn announce_queue_change(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) {
        self.service
            .announce_queue_change(interaction_session_id)
            .await;
    }

    async fn intent_state(
        &self,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        self.input_state(&intent.interaction_session_id, &intent.client_message_id)
            .await
    }

    /// What the conversation keeps of the input with this ID.
    pub(crate) async fn kept(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        client_message_id: &dure_app::AgentClientMessageIdV1,
    ) -> Result<Option<dure_app::AgentInputReceiptV1>, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        Ok(self
            .service
            .inspect_input(
                &dure_app::AgentInputReadRequestV1 {
                    schema_version: 1,
                    interaction_session_id: interaction_session_id.clone(),
                    client_message_id: client_message_id.clone(),
                },
                None,
            )
            .await?
            .input)
    }

    /// Where the conversation's input with this ID stands.
    pub(crate) async fn input_state(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        client_message_id: &dure_app::AgentClientMessageIdV1,
    ) -> Result<InputState, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let receipt = self.kept(interaction_session_id, client_message_id).await?;
        Ok(match receipt {
            None => InputState::Undelivered,
            Some(dure_app::AgentInputReceiptV1::Turn { receipt })
                if receipt.state == dure_app::AgentTurnEffectStateV1::Failed
                    && !deliver_input::unconfirmed(&receipt) =>
            {
                InputState::SteerRefused
            }
            Some(dure_app::AgentInputReceiptV1::Turn { receipt })
                if receipt.state == dure_app::AgentTurnEffectStateV1::Prepared =>
            {
                InputState::Awaiting
            }
            Some(dure_app::AgentInputReceiptV1::Turn { .. }) => InputState::Taken,
            Some(dure_app::AgentInputReceiptV1::Queued { receipt }) => {
                InputState::of_queued(receipt.state)
            }
        })
    }

    /// The turn the conversation runs now on `intent`'s runtime, if any.
    pub(crate) async fn running_turn(
        &self,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Option<dure_app::AgentTurnIdV1>, AgentConversationApiErrorV1> {
        let read = self
            .service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: intent.interaction_session_id.clone(),
                direction: dure_app::AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await?;
        Ok(match read {
            AgentTimelineReadV1::Page { page } if page.binding.runtime == intent.runtime => {
                page.active_turn.map(|turn| turn.turn_id)
            }
            _ => None,
        })
    }

    async fn inspect_input(
        &self,
        body: &Value,
        form: ReadForm,
    ) -> Result<Value, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let request: dure_app::AgentInputReadRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if request.schema_version != 1 {
            return Err(AgentConversationApiErrorV1::RequestInvalid);
        }
        let runtime = |binding: &AgentInteractionBindingV1| {
            self.runtime_registry
                .resolve(binding)
                .ok()
                .map(|provider| crate::agent_conversation::queue_runtime(provider.as_ref()))
        };
        let mut inspected = self
            .service
            .inspect_input(&request, form.input_wait.then_some(&runtime))
            .await?;
        // Only the original form echoes the message for idempotency checks.
        // Status readers need why the provider refused it, never the rest of
        // a provider's reply.
        if form.input_wait
            && let Some(input) = &mut inspected.input
        {
            match input {
                dure_app::AgentInputReceiptV1::Queued { receipt } => receipt.intent.input.clear(),
                dure_app::AgentInputReceiptV1::Turn { receipt } => {
                    receipt.intent.input.clear();
                    receipt.provider_receipt = receipt
                        .provider_receipt
                        .take()
                        .filter(|reply| reply["errorCode"].is_string())
                        .map(|mut reply| {
                            if let Some(reply) = reply.as_object_mut() {
                                reply.retain(|key, _| key == "errorCode" || key == "errorDetail");
                            }
                            reply
                        });
                }
            }
        }
        let mut answer = json!({ "schemaVersion": 1, "input": inspected.input });
        if let Some(wait) = inspected.wait {
            answer["wait"] = json!(wait);
        }
        Ok(answer)
    }

    async fn read_queue(
        &self,
        body: &Value,
        form: ReadForm,
    ) -> Result<Value, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let request: dure_app::AgentQueueReadRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        if request.schema_version != 1 {
            return Err(AgentConversationApiErrorV1::RequestInvalid);
        }
        let page = self.service.read_queue(&request).await?;
        let page = page.for_read(form.version());
        Ok(json!({"schemaVersion": 1, "page": page}))
    }

    async fn cancel_queued_turn(&self, body: &Value) -> Result<Value, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let request: dure_app::AgentCancelQueuedTurnV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let receipt = self.withdraw(&request).await?;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    pub(crate) async fn start_queued_turn(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationApiErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let commands = self.commands(&binding.interaction_session_id).await?;
        self.service
            .start_queued_turn(commands.as_ref(), binding)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn start_turn_intent(
        &self,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationApiErrorV1> {
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let commands = self.commands(&intent.interaction_session_id).await?;
        self.service
            .start_turn(commands.as_ref(), intent, origin)
            .await
            .map_err(Into::into)
    }

    async fn steer_turn(
        &self,
        body: &Value,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, AgentConversationApiErrorV1> {
        let intent: AgentStartTurnIntentV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let commands = self.commands(&intent.interaction_session_id).await?;
        let receipt = self
            .service
            .steer_turn(commands.as_ref(), &intent, origin)
            .await?;
        // A provider without a mid-turn channel is refused before anything
        // is recorded now; an older backend recorded the refusal, and a
        // client replaying that steer still learns to queue instead.
        if receipt.state == dure_app::AgentTurnEffectStateV1::Failed
            && receipt
                .provider_receipt
                .as_ref()
                .and_then(|value| value.get("errorCode"))
                .and_then(Value::as_str)
                == Some("steer_unsupported")
        {
            return Err(AgentConversationApiErrorV1::SteerUnsupported);
        }
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    async fn answer_pending(&self, body: &Value) -> Result<Value, AgentConversationApiErrorV1> {
        let intent: AgentPendingAnswerIntentV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        intent
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let commands = self.commands(&intent.interaction_session_id).await?;
        let receipt = self
            .service
            .answer_pending(commands.as_ref(), &intent)
            .await?;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    async fn interrupt_turn(&self, body: &Value) -> Result<Value, AgentConversationApiErrorV1> {
        let request: AgentInterruptTurnRequestV1 = serde_json::from_value(body.clone())
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        request
            .validate()
            .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
        let commands = self.commands(&request.interaction_session_id).await;
        if matches!(
            commands,
            Err(AgentConversationApiErrorV1::RuntimeUnavailable)
        ) {
            // No provider is there to ask. The Stop is the person's word for
            // the turn all the same (#3633), where it can happen at all.
            // A store that can't say keeps it.
            let stops = match self.service.binding(&request.interaction_session_id).await {
                Ok(Some(binding)) => {
                    let in_cloud = self.service.runs_in_cloud(&binding.agent_id).await;
                    self.stops(&binding, in_cloud.unwrap_or(false))
                }
                _ => true,
            };
            if stops {
                self.service.keep_stop_asked(&request).await;
            }
        }
        // A phone can stop listening before the provider's deadline.
        let service = self.service.clone();
        let commands = commands?;
        let receipt =
            tokio::spawn(async move { service.interrupt_turn(commands.as_ref(), &request).await })
                .await
                .map_err(|_| AgentConversationApiErrorV1::RuntimeUnavailable)??;
        Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
    }

    /// Whether a turn of `binding`'s agent can be stopped: its provider's own
    /// answer ([`AgentProviderCommands::stops`]), or, while none is registered
    /// (the backend just started, or attaching fails), what `in_cloud`,
    /// where the conversation runs, says.
    pub(crate) fn stops(&self, binding: &AgentInteractionBindingV1, in_cloud: bool) -> bool {
        match self.runtime_registry.for_stop(binding) {
            Ok(provider) => provider.stops(),
            Err(_) => {
                !in_cloud || crate::managed_structured_runtime::cloud::stops(&binding.provider_id)
            }
        }
    }

    async fn commands(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Arc<dyn AgentProviderCommands>, AgentConversationApiErrorV1> {
        let binding = self
            .service
            .binding(interaction_session_id)
            .await?
            .ok_or(AgentConversationApiErrorV1::NotFound)?;
        self.runtime_registry.resolve(&binding)
    }
}

async fn write_persistent_frame(stream: &mut LocalStream, value: &Value) -> io::Result<()> {
    let mut source = serde_json::to_vec(value)?;
    if source.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backend subscription frame is too large",
        ));
    }
    source.push(b'\n');
    timeout(REQUEST_IO_TIMEOUT, async {
        stream.write_all(&source).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend response timed out"))?
}

/// Writes one subscription event in the backend's event envelope.
pub(crate) async fn write_subscription_event(
    writer: &mut LocalWriteHalf,
    state: &ServiceState,
    event: Value,
) -> io::Result<()> {
    let event = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": "dure.backend.event",
        "backend": backend_observation(&state.descriptor),
        "event": event,
    });
    let mut source = serde_json::to_vec(&event)?;
    if source.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backend subscription frame is too large",
        ));
    }
    source.push(b'\n');
    timeout(REQUEST_IO_TIMEOUT, async {
        writer.write_all(&source).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend event timed out"))?
}

async fn stream_subscription(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    mut subscription: AgentConversationSubscriptionV1,
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let change = tokio::select! {
            read = reader.read_u8() => {
                let _ = read;
                return Ok(());
            }
            change = subscription.next() => change,
        };
        let event = match change {
            Some(AgentConversationChangeV1::Changed(notification)) => json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.changed",
                "subscriptionRequestId": request_id,
                "notification": notification,
            }),
            Some(AgentConversationChangeV1::ResetRequired) => json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.reset_required",
                "subscriptionRequestId": request_id,
                "interactionSessionId": subscription.interaction_session_id,
            }),
            None => return Ok(()),
        };
        write_subscription_event(&mut writer, &state, event).await?;
    }
}

// The page and binding have strict schemas shared by older clients. Keep
// these optional hints beside the read, outside both contracts: where the
// conversation runs, that its turn can't be stopped
// ([`AgentConversationApi::stops`]), and the login the latest failure is
// about when moving to another account answers it. A client offers Stop
// without the hint, and takes a failure for the login it first saw it on.
// A selection lets the phone hub check a reading after a between-turn pick.
pub(crate) async fn project_hints(
    state: &ServiceState,
    result: &mut Value,
    selection: bool,
) -> Result<(), AgentConversationApiErrorV1> {
    let Some(binding) = result
        .pointer("/read/page/binding")
        .and_then(|binding| AgentInteractionBindingV1::deserialize(binding).ok())
    else {
        return Ok(());
    };
    let in_cloud = state
        .store
        .agent_runs_in_cloud(&binding.agent_id)
        .await
        .map_err(|_| AgentConversationApiErrorV1::StoreFailed)?;
    if in_cloud {
        result["place"] = json!({"kind":"cloud"});
    }
    if !state.agent_conversations.stops(&binding, in_cloud) {
        result["stops"] = json!(false);
    }
    let failure = result
        .pointer("/read/page/latestFailure")
        .and_then(|failure| AgentTimelineFailureV1::deserialize(failure).ok())
        .filter(|failure| failure.reason.account_recovery_cause().is_some());
    if let Some(failure) = failure {
        match state
            .store
            .agent_login_at(&binding.agent_id, failure.created_at_ms)
            .await
        {
            Ok(Some((provider_id, login))) => {
                result["failedOn"] = json!({
                    "providerId": provider_id,
                    "credentialReferenceId": login.reference_id(),
                });
            }
            Ok(None) => {}
            // The conversation reads without it.
            Err(error) => {
                tracing::warn!(%error, "Could not read the login a failed turn ran on");
            }
        }
    }
    if !selection {
        return Ok(());
    }
    // A turn or a pick can hold the operation lock for minutes. Read the
    // committed selection directly, including the next launch while at rest.
    let selection = match agent_runtime_projection::read_from(&state.store, &binding.agent_id).await
    {
        Ok(AgentRuntimeObservedV1::Stable {
            authority,
            selection,
        }) => Some((*authority, selection.model)),
        Ok(AgentRuntimeObservedV1::Transitioning { transition, .. }) => {
            let model = transition.intent.effective_launch_selection().model;
            Some((transition.intent.source_authority, model))
        }
        _ => None,
    };
    // Only repeat the authority of this very page. Never expose a terminal
    // binding or another conversation's selection.
    if let Some((authority, model)) = selection
        && let dure_app::AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current } =
            &authority
        && current.same_history_authority(&binding)
    {
        result["selection"] = json!({"authority": authority, "model": model});
    }
    Ok(())
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    let form = ReadForm::of(&request.expected.required_capabilities);
    serve_subscription(
        state,
        reader,
        request,
        move |state, body| async move {
            let mut subscription = state
                .agent_conversations
                .subscribe(&body)
                .await
                .map_err(agent_conversation_api_error)?;
            subscription.initial = form.shape(subscription.initial);
            let mut result = json!({ "schemaVersion": 1, "read": subscription.initial });
            project_hints(&state, &mut result, false)
                .await
                .map_err(agent_conversation_api_error)?;
            Ok((result, subscription))
        },
        stream_subscription,
    )
    .await
}

/// Admits and serves one backend subscription on a persistent connection.
/// Opening holds a request slot and the request deadline; streaming holds a
/// subscription slot until the client closes. `open` answers the request with
/// its result and the state `stream` serves events from.
pub(super) async fn serve_subscription<T, Open, Opened, Stream, Streamed>(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
    open: Open,
    stream: Stream,
) -> io::Result<()>
where
    Open: FnOnce(Arc<ServiceState>, Value) -> Opened,
    Opened: Future<Output = Result<(Value, T), BackendDispatchError>>,
    Stream: FnOnce(Arc<ServiceState>, LocalStream, String, T, OwnedSemaphorePermit) -> Streamed,
    Streamed: Future<Output = io::Result<()>>,
{
    let slots = Arc::clone(&state.subscription_slots);
    serve_persistent_with_slots(
        state,
        reader,
        request,
        slots,
        |state, body| async move {
            open(state, body)
                .await
                .map(|(result, opened)| (result, Some(opened)))
        },
        stream,
    )
    .await
}

/// [`serve_subscription`] using a caller-selected pool of long-lived slots
/// (for example, heavy-command turns keep their own pool so they never compete
/// with conversation or Work subscriptions). When `open` returns `None`, the
/// response frame is sent and the connection closes immediately without taking
/// a long-lived slot.
pub(crate) async fn serve_persistent_with_slots<T, Open, Opened, Stream, Streamed>(
    state: Arc<ServiceState>,
    mut reader: BufReader<LocalStream>,
    request: BackendRequest,
    slots: Arc<Semaphore>,
    open: Open,
    stream: Stream,
) -> io::Result<()>
where
    Open: FnOnce(Arc<ServiceState>, Value) -> Opened,
    Opened: Future<Output = Result<(Value, Option<T>), BackendDispatchError>>,
    Stream: FnOnce(Arc<ServiceState>, LocalStream, String, T, OwnedSemaphorePermit) -> Streamed,
    Streamed: Future<Output = io::Result<()>>,
{
    let request_id = request.request_id.clone();
    let error = |error: Value| {
        json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_ERROR_KIND,
            "requestId": request_id,
            "backend": backend_observation(&state.descriptor),
            "error": error,
        })
    };
    let ok = |result: Value| {
        json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_RESPONSE_KIND,
            "requestId": request_id,
            "backend": backend_observation(&state.descriptor),
            "result": result,
        })
    };
    let response = match validate_request(&request, &state) {
        Ok(_) if !requests_persistent_connection(&request) => {
            error(backend_error_body(BackendDispatchError::terminal(
                "agent_conversation_subscription_requires_persistent_connection",
            )))
        }
        Ok(_) => match Arc::clone(&state.request_slots).try_acquire_owned() {
            Err(_) => error(json!({
                "code": "backend_busy",
                "message": "backend request capacity is exhausted",
                "details": { "disposition": "retry_same" }
            })),
            Ok(permit) => {
                let started = std::time::Instant::now();
                let opened =
                    timeout(REQUEST_DEADLINE, open(Arc::clone(&state), request.body)).await;
                drop(permit);
                match opened {
                    Err(_) => {
                        crate::log_request_deadline_exceeded(&request.operation, started.elapsed());
                        error(json!({
                            "code": "backend_request_deadline_exceeded",
                            "message": "backend request deadline exceeded",
                            "details": { "disposition": "retry_same" }
                        }))
                    }
                    Ok(Err(failure)) => error(backend_error_body(failure)),
                    Ok(Ok((result, None))) => ok(result),
                    Ok(Ok((result, Some(opened)))) => match slots.try_acquire_owned() {
                        Err(_) => error(json!({
                            "code": "backend_subscription_capacity",
                            "message": "backend subscription capacity is exhausted",
                            "details": { "disposition": "retry_same" }
                        })),
                        Ok(subscription_permit) => {
                            let response = ok(result);
                            write_persistent_frame(reader.get_mut(), &response).await?;
                            if !reader.buffer().is_empty() {
                                return Ok(());
                            }
                            return stream(
                                state,
                                reader.into_inner(),
                                request_id,
                                opened,
                                subscription_permit,
                            )
                            .await;
                        }
                    },
                }
            }
        },
        Err(code) => error(json!({ "code": code, "message": "backend request rejected" })),
    };
    write_persistent_frame(reader.get_mut(), &response).await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use dure_app::{
        AgentExecutionProfileV1, AgentProviderRuntimeFenceV1, AgentRecordV1,
        AgentRuntimeTransitionStore, AgentTimelineEpochV1, AgentTimelineStore, DomainStore,
        ProjectIdV1, ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
    };
    use dure_app_sqlite::SqliteDomainStore;
    use tempfile::TempDir;
    use tokio::io::AsyncBufReadExt;

    #[tokio::test]
    async fn subscription_initial_snapshot_can_exceed_the_request_frame_limit() {
        let (writer, reader) = crate::fixture_stream::pair().await;
        let response = json!({
            "schemaVersion": 1,
            "kind": BACKEND_RESPONSE_KIND,
            "result": { "read": "x".repeat(crate::MAX_REQUEST_BYTES as usize) },
        });
        let expected = serde_json::to_vec(&response).unwrap();
        assert!(expected.len() as u64 > crate::MAX_REQUEST_BYTES);
        assert!(expected.len() as u64 <= MAX_RESPONSE_BYTES);
        let mut reader = BufReader::new(reader);
        let mut received = Vec::new();

        let write = async move {
            let mut writer = writer;
            write_persistent_frame(&mut writer, &response).await
        };
        let (written, read) = tokio::join!(write, reader.read_until(b'\n', &mut received));

        written.expect("a valid backend response must retain its frame");
        assert_eq!(read.unwrap(), expected.len() + 1);
        assert_eq!(received.last(), Some(&b'\n'));
        received.pop();
        assert_eq!(received, expected);
    }

    struct FakeCommands;

    impl AgentProviderCommands for FakeCommands {
        fn start_turn<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _intent: &'a AgentStartTurnIntentV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({})) })
        }

        fn answer_pending<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _intent: &'a AgentPendingAnswerIntentV1,
            _request: &'a dure_app::AgentPendingRequestV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({})) })
        }

        fn interrupt_turn<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _request: &'a AgentInterruptTurnRequestV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({})) })
        }
    }

    fn binding() -> AgentInteractionBindingV1 {
        AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("thread-1".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-1".into(),
                provider_epoch: "provider-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn durable_close_projection_blocks_commands_even_if_stop_recovery_registers_again() {
        let registry = AgentConversationRuntimeRegistry::default();
        let binding = binding();
        registry
            .register(binding.clone(), Arc::new(FakeCommands))
            .unwrap();
        assert!(registry.resolve(&binding).is_ok());

        registry
            .block_commands_for_close(&binding, &OperationIdV1::new("runtime-close-1").unwrap())
            .unwrap();
        registry
            .block_commands_for_close(&binding, &OperationIdV1::new("runtime-close-2").unwrap())
            .unwrap();
        registry
            .register(binding.clone(), Arc::new(FakeCommands))
            .unwrap();

        assert!(matches!(
            registry.resolve(&binding),
            Err(AgentConversationApiErrorV1::NotFound)
        ));

        registry
            .unblock_commands_after_retained_close(
                &binding.interaction_session_id,
                &OperationIdV1::new("runtime-close-1").unwrap(),
            )
            .unwrap();
        assert!(matches!(
            registry.resolve(&binding),
            Err(AgentConversationApiErrorV1::NotFound)
        ));
        registry
            .unblock_commands_after_retained_close(
                &binding.interaction_session_id,
                &OperationIdV1::new("runtime-close-2").unwrap(),
            )
            .unwrap();
        assert!(registry.resolve(&binding).is_ok());
    }

    /// The conversation loop learns which conversations a registration
    /// took over, each once however often it registered, and only once
    /// (#3099).
    #[test]
    fn the_conversations_registered_since_they_were_last_taken_are_taken_once() {
        let registry = AgentConversationRuntimeRegistry::default();
        assert!(registry.take_registered().is_empty());
        let binding = binding();
        for _ in 0..2 {
            registry
                .register(binding.clone(), Arc::new(FakeCommands))
                .unwrap();
        }

        assert_eq!(
            registry.take_registered(),
            std::slice::from_ref(&binding.interaction_session_id)
        );
        assert!(registry.take_registered().is_empty());

        // One taken and not followed up is taken again.
        registry.keep_registered([binding.interaction_session_id.clone()]);
        assert_eq!(
            registry.take_registered(),
            std::slice::from_ref(&binding.interaction_session_id)
        );
        assert!(registry.take_registered().is_empty());
    }

    /// What recovery keeps of a runtime's own login lasts until a runtime
    /// registers for its conversation, and a runtime that took it already
    /// keeps none (#2662).
    #[test]
    fn a_registration_clears_the_login_recovery_could_not_reattach_on() {
        let registry = AgentConversationRuntimeRegistry::default();
        let binding = binding();
        assert!(registry.keep_login_failure(&binding, "codex_app_server_credential_stale", None));
        assert_eq!(
            registry
                .reattach_failure(&binding)
                .map(|login| login.reason_code),
            Some("codex_app_server_credential_stale".into())
        );

        registry
            .register(binding.clone(), Arc::new(FakeCommands))
            .unwrap();
        assert_eq!(registry.reattach_failure(&binding), None);
        assert_eq!(
            registry.take_cleared_waits(),
            std::slice::from_ref(&binding.agent_id)
        );
        assert!(!registry.keep_login_failure(&binding, "codex_app_server_credential_stale", None));
        assert_eq!(registry.reattach_failure(&binding), None);
        // Registering again clears nothing more.
        registry
            .register(binding.clone(), Arc::new(FakeCommands))
            .unwrap();
        assert!(registry.take_cleared_waits().is_empty());
    }

    /// A kept Agent resumed after its stop gets a new runtime in the same
    /// conversation: commands resolve for it, while the closed runtime stays
    /// refused (#2558). Before, the stop's block named the conversation, so
    /// every message to the resumed Agent was refused until the backend
    /// restarted.
    #[test]
    fn a_close_blocks_only_the_runtime_it_closes() {
        let registry = AgentConversationRuntimeRegistry::default();
        let closed = binding();
        registry
            .register(closed.clone(), Arc::new(FakeCommands))
            .unwrap();
        registry
            .block_commands_for_close(&closed, &OperationIdV1::new("runtime-close-1").unwrap())
            .unwrap();
        assert!(matches!(
            registry.resolve(&closed),
            Err(AgentConversationApiErrorV1::NotFound)
        ));
        // The stop retires the closed runtime; `runs resume` binds the next.
        registry
            .retire(&closed.interaction_session_id, &closed.runtime)
            .unwrap();

        let resumed = AgentInteractionBindingV1 {
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-2".into(),
                provider_epoch: "provider-2".into(),
            },
            binding_revision: 2,
            ..binding()
        };
        registry
            .register(resumed.clone(), Arc::new(FakeCommands))
            .unwrap();

        assert!(registry.resolve(&resumed).is_ok());
        assert!(matches!(
            registry.resolve(&closed),
            Err(AgentConversationApiErrorV1::NotFound)
        ));
    }

    /// A store holding one Agent and its conversation, [`binding`].
    async fn store_with_conversation(root: &TempDir) -> Arc<SqliteDomainStore> {
        let store = Arc::new(
            SqliteDomainStore::open(root.path().join("domain.sqlite"))
                .await
                .unwrap(),
        );
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: root.path().to_string_lossy().into_owned(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: root.path().to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: "Codex".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store.create_agent_interaction(&binding()).await.unwrap();
        store
    }

    #[tokio::test]
    async fn subscribe_keeps_durable_history_available_without_a_live_runtime() {
        let root = TempDir::new().unwrap();
        let store = store_with_conversation(&root).await;
        let service = Arc::new(AgentConversationService::new(store));
        let registry = Arc::new(AgentConversationRuntimeRegistry::default());
        let api = AgentConversationApi::new(Arc::clone(&service), Arc::clone(&registry));
        let request = json!({
            "schemaVersion": 1,
            "interactionSessionId": "interaction-1",
            "direction": "tail",
            "cursor": null,
            "limit": 100,
        });
        let mut subscription = api.subscribe(&request).await.unwrap();

        registry
            .register(binding(), Arc::new(FakeCommands))
            .unwrap();
        registry
            .retire(&binding().interaction_session_id, &binding().runtime)
            .unwrap();
        service.invalidate_runtime(&binding()).await.unwrap();
        let notification =
            tokio::time::timeout(Duration::from_secs(1), subscription.notifications.recv())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            notification.kinds,
            vec![crate::agent_conversation::AgentConversationNotificationKindV1::Runtime]
        );
    }

    /// A sender that still holds the conversation of an Agent now in a
    /// terminal is told it cannot take input, not that it was queued (#1349).
    #[tokio::test]
    async fn input_queued_for_an_agent_in_a_terminal_is_refused_as_runtime_unavailable() {
        let root = TempDir::new().unwrap();
        let store = store_with_conversation(&root).await;
        store
            .initialize_agent_runtime_selection(&dure_app::AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                interaction_profile: dure_app::AgentInteractionProfileV1::NativeCli,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: dure_app::ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let api = AgentConversationApi::new(
            Arc::new(AgentConversationService::new(store)),
            Arc::new(AgentConversationRuntimeRegistry::default()),
        );

        let refused = api
            .enqueue_turn(
                &json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1",
                    "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
                    "turnId": "turn-1",
                    "clientMessageId": "message-1",
                    "input": "are you still there?",
                    "requestedAtMs": 2,
                }),
                None,
            )
            .await
            .unwrap_err();

        assert_eq!(refused.code(), "agent_conversation_runtime_unavailable");
    }
}
