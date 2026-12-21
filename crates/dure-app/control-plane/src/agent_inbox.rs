//! Where a Message the backend writes reaches the Agent or Session that
//! started a Run. A terminal Session receives one durable Message through the
//! same path as `dure send --track` and is woken to read it. A Chat Agent
//! receives the text as input in its conversation. What Dure writes itself
//! reaches a running turn at the provider's next step, and otherwise starts
//! the next turn; text Dure didn't write, such as a remote backend's message
//! (#1799), only starts a turn of its own once no turn runs and no question
//! or approval waits. A running turn is never interrupted.
//!
//! Each Message carries IDs its sender derives from what it reports, which
//! are also its idempotency keys: a restarted control plane that sends the
//! same Message again finds it already delivered. The low disk warning
//! ([`crate::storage_warning`]) is sent this way, and child results
//! ([`crate::child_result_delivery`]) to a terminal parent. A Chat parent
//! hears its children in one notice ([`crate::child_result_notices`]), which
//! is given as input the way [`input_intent`] writes it.

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1,
    AgentSpawnParentV1, AgentStartTurnIntentV1, AgentTurnIdV1, ProviderIdV1,
    WorkflowSessionGenerationV1,
};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
use crate::child_result_delivery::ChildParent;
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::{
    BackendDispatchError, ExactSessionMessageOpenBody, ServiceState, exact_orchestration_context,
    now_ms, open_session_message, query_hmux_sessions,
};
use agent_orchestration::domain::InteractionSender;

/// The recipient can't receive now: it is stopped, changing runtime, or its
/// Session exited while the Agent lives on. It may receive again once its
/// runtime changes, so the sender keeps what it has.
const RECIPIENT_UNAVAILABLE: &str = "agent_inbox_unavailable";

/// The recipient's Host didn't answer in time. A busy Host or machine misses
/// that too, so it says nothing of the Session: the sender tries again soon,
/// and less often the longer it lasts, as it does after a reboot.
const RECIPIENT_SILENT: &str = "agent_inbox_silent";

/// Why a recipient that may receive again can't now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Away {
    /// Until its runtime changes.
    Unavailable,
    /// Its Host didn't answer.
    Silent,
}

impl Away {
    /// What [`AgentInbox::of`]'s refusal says; `None` for a failed lookup.
    pub(crate) fn of(error: &BackendDispatchError) -> Option<Self> {
        match error.code.as_str() {
            RECIPIENT_UNAVAILABLE => Some(Self::Unavailable),
            RECIPIENT_SILENT => Some(Self::Silent),
            _ => None,
        }
    }
}

/// One Message the backend sends to an inbox.
pub(crate) struct InboxMessage {
    pub(crate) ids: InboxMessageIds,
    pub(crate) title: String,
    pub(crate) markdown: String,
    /// Who it is from when not Dure itself, as this backend records it: an
    /// agent on another backend as its link there read it, or a relay's
    /// claimed sender (#1799). Never a request's claim.
    pub(crate) from: Option<InteractionSender>,
    pub(crate) hearing: Hearing,
    /// Whether a Chat shows it as Dure's notice of who it is from: a
    /// Message from an agent on another backend (#1799). A child Run's
    /// result from there is not one yet, since that notice would say what
    /// became of the Run; it reads as its framed text.
    pub(crate) chat_notice: bool,
}

/// When a conversation's agent hears a Message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hearing {
    /// At its next step: in the running turn, which the provider takes up at
    /// its next tool step, or in the next turn. For what Dure writes itself.
    NextStep,
    /// Only in a turn of its own, once no turn runs and no question or
    /// approval waits for an answer. For text Dure didn't write, which must
    /// never answer one.
    OwnTurn,
    /// The person's own input: text the person wrote for this agent
    /// elsewhere, such as a Work or channel message that mentions it
    /// (#2651). As their typing in the agent's own box does, it reaches the
    /// running turn at its next step, and only what no running turn takes
    /// waits for a turn of its own (#3132). It lifts a pause of theirs.
    PersonsTurn,
}

/// The IDs one Message takes in each kind of inbox.
pub(crate) struct InboxMessageIds {
    pub(crate) interaction_id: String,
    pub(crate) input_id: String,
}

/// Where the recipient receives Messages now.
pub(crate) enum AgentInbox {
    /// A terminal Session's durable inbox; the Session is woken to read it.
    Session(WorkflowSessionGenerationV1),
    /// A Chat conversation, which takes the Message as its agent's input.
    Conversation(AgentInteractionBindingV1),
}

impl AgentInbox {
    /// Where the recipient receives Messages now, or `None` once it never can
    /// again. A Session that exited is gone. An Agent is reached on the
    /// runtime it runs on now; while it is stopped or changing runtime it
    /// can't receive yet, except a Chat Agent that hibernated, whose
    /// conversation takes it and wakes. An Agent this backend doesn't manage
    /// is reached in the Session the Run recorded beside it, as a Session
    /// recipient is. One that launches, or whose removal isn't finished, can't
    /// receive yet.
    pub(crate) async fn of(
        state: &ServiceState,
        recipient: &ChildParent,
    ) -> Result<Option<Self>, BackendDispatchError> {
        let (agent_id, recorded_session) = match recipient {
            ChildParent::Session(session) => return session_inbox(state, session).await,
            ChildParent::Agent { agent_id, session } => (agent_id, session),
        };
        let (observed, busy) = read_unwaited(state, agent_id).await?;
        match observed {
            removed if removed.is_removed() => Ok(None),
            AgentRuntimeObservedV1::Stable { authority, .. } => match *authority {
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                    Ok(Some(Self::Conversation(binding)))
                }
                // Moved into its Terminal, the Agent reads its Session's inbox.
                // The Agent outlives that Session, so an exit is not the end.
                AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                    let session = AgentSpawnParentV1 {
                        session_id: authority.binding.session_id,
                        workspace_id: authority.runtime_workspace_id,
                    };
                    match current_session(state, &session).await? {
                        Some(session) => Ok(Some(Self::Session(session))),
                        None => Err(RECIPIENT_UNAVAILABLE.into()),
                    }
                }
            },
            AgentRuntimeObservedV1::Unmanaged => match recorded_session {
                Some(session) => session_inbox(state, session).await,
                // It may be launching.
                None if busy => Err(RECIPIENT_UNAVAILABLE.into()),
                // An Agent this backend never ran has no inbox.
                None => Ok(None),
            },
            // A Chat Agent that hibernated takes it in its conversation's
            // queue, which wakes it (#2071).
            AgentRuntimeObservedV1::Transitioning { transition, .. } => transition
                .dormant_conversation()
                .map(|binding| Some(Self::Conversation(binding.clone())))
                .ok_or_else(|| RECIPIENT_UNAVAILABLE.into()),
            AgentRuntimeObservedV1::Closed { .. } => Err(RECIPIENT_UNAVAILABLE.into()),
        }
    }

    /// Sends one Message: its title, body and sender to a Session's inbox,
    /// or its body alone as a conversation's input, heard as it says. A
    /// Session's Message is only ever in its inbox: the Session is woken
    /// with Dure's own words, which its Host holds back while a question,
    /// approval, dialog or unsent text is open.
    pub(crate) async fn deliver(
        self,
        state: &ServiceState,
        message: InboxMessage,
    ) -> Result<(), BackendDispatchError> {
        match self {
            Self::Session(session) => open_message(state, session, message).await,
            Self::Conversation(binding) => {
                give_input(
                    state,
                    &binding,
                    message.ids.input_id,
                    message.markdown,
                    message.hearing,
                    message
                        .from
                        .as_ref()
                        .filter(|_| message.chat_notice)
                        .and_then(notice_sender)
                        .as_ref(),
                )
                .await
            }
        }
    }
}

/// A terminal Session's inbox, or `None` once the Session exited.
async fn session_inbox(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<Option<AgentInbox>, BackendDispatchError> {
    Ok(current_session(state, session)
        .await?
        .map(AgentInbox::Session))
}

/// The Session's current generation, or `None` once it has exited.
async fn current_session(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<Option<WorkflowSessionGenerationV1>, BackendDispatchError> {
    let value = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "session".into(),
            "show".into(),
            session.session_id.clone(),
            "--workspace".into(),
            session.workspace_id.clone(),
        ],
    )
    .await?;
    let inspection: HmuxSessionInspection = serde_json::from_value(value)
        .map_err(|_| BackendDispatchError::from("hmux_session_payload_invalid"))?;
    if inspection.session_id != session.session_id
        || inspection.workspace_id != session.workspace_id
    {
        return Err("hmux_descriptor_mismatch".into());
    }
    if inspection.lifecycle == "exited" {
        return Ok(None);
    }
    // The message path writes only to a Host that answers.
    if inspection.health != "healthy" {
        return Err(RECIPIENT_SILENT.into());
    }
    // The message path verifies this exact generation again before writing.
    Ok(Some(WorkflowSessionGenerationV1 {
        session_id: inspection.session_id,
        workspace_id: inspection.workspace_id,
        provider_id: ProviderIdV1::new(inspection.provider_id)
            .map_err(|_| BackendDispatchError::from("hmux_session_payload_invalid"))?,
        runner_principal: inspection.runner_principal,
        runner_instance: inspection.runner_instance,
        channel_epoch: inspection.channel_epoch,
        host_instance_id: inspection.host_instance_id,
        terminal_epoch: inspection.terminal_epoch,
    }))
}

/// Opens one Message in the Session's inbox, which wakes the Session to read
/// it.
async fn open_message(
    state: &ServiceState,
    session: WorkflowSessionGenerationV1,
    message: InboxMessage,
) -> Result<(), BackendDispatchError> {
    let InboxMessage {
        ids,
        title,
        markdown,
        from,
        ..
    } = message;
    let interaction_id = ids.interaction_id;
    let context = exact_orchestration_context(state, &session).await?;
    let opened = open_session_message(
        state,
        ExactSessionMessageOpenBody {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            session,
            expected_endpoint_ref: context.endpoint_fence.endpoint_ref.as_str().to_owned(),
            idempotency_key: interaction_id.clone(),
            interaction_id,
            title,
            description_markdown: markdown,
            opened_at_ms: now_ms()
                .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
            sender: None,
        },
        from,
    )
    .await;
    match opened {
        Ok(_) => Ok(()),
        // The stable ID already opened this Message, before a restart.
        Err(error) if already_opened(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Gives the conversation's agent one Message, heard at its next step
/// ([`crate::agent_conversation_api::AgentConversationApi::deliver_input`])
/// or only in a turn of its own
/// ([`crate::agent_conversation_api::AgentConversationApi::queue_input`]).
/// One `from` someone waits as Dure's notice of who it is from (#1799);
/// the agent's input is `input`, as this backend framed it.
async fn give_input(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    id: String,
    input: String,
    hearing: Hearing,
    from: Option<&dure_app::AgentNoticeSenderV1>,
) -> Result<(), BackendDispatchError> {
    let intent = input_intent(binding, id, input)?;
    let given = match hearing {
        Hearing::NextStep => state.agent_conversations.deliver_input(&intent).await,
        Hearing::OwnTurn => {
            let queued = state.agent_conversations.queue_input(&intent, from, None);
            queued.await
        }
        // The person's words reach the running turn as their typing does;
        // only what no turn takes waits for one of its own (#3132).
        Hearing::PersonsTurn => {
            let person = Some(dure_app::AgentInputOriginV1::Person);
            let conversations = &state.agent_conversations;
            match conversations.steer_input(&intent, person).await {
                Ok(steered) => conversations
                    .queue_unsteered(&intent, steered, person)
                    .await
                    .map(|_| ()),
                Err(error) => Err(error),
            }
        }
    };
    given.map_err(|error| error.code().into())
}

/// Who a Message is from, as a Chat shows Dure's notice of it: the label, and
/// the agent on another backend a link read, when it read one.
fn notice_sender(sender: &InteractionSender) -> Option<dure_app::AgentNoticeSenderV1> {
    Some(dure_app::AgentNoticeSenderV1 {
        label: sender.label.clone()?,
        remote: sender
            .remote
            .as_ref()
            .map(|remote| dure_app::AgentNoticeRemoteSenderV1 {
                profile_id: remote.profile_id.clone(),
                agent_id: remote.agent_id.clone(),
                name: remote.name.clone(),
            }),
    })
}

/// The turn one piece of Dure's input starts in the conversation, or joins
/// as a steer. Its ID is the turn's and the input's.
pub(crate) fn input_intent(
    binding: &AgentInteractionBindingV1,
    id: String,
    input: String,
) -> Result<AgentStartTurnIntentV1, BackendDispatchError> {
    let invalid = |_| BackendDispatchError::from("agent_inbox_input_invalid");
    Ok(AgentStartTurnIntentV1 {
        schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(id.clone()).map_err(invalid)?,
        client_message_id: AgentClientMessageIdV1::new(id).map_err(invalid)?,
        input,
        requested_at_ms: now_ms()
            .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
    })
}

/// A replay carries a new open time, so the same key is a conflict rather
/// than an idempotent receipt. After the recipient's Dispatch rolled over, the
/// same interaction ID already exists under its authority.
fn already_opened(error: &BackendDispatchError) -> bool {
    error.code == "orchestration_idempotency_conflict"
        || (error.code == "orchestration_state_conflict"
            && error
                .details
                .as_ref()
                .and_then(|details| details.get("reasonCode"))
                .is_some_and(|code| code == "interaction_id_exists"))
}
