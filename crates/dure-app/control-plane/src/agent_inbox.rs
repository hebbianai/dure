//! Where a Message the backend writes reaches the Agent or Session that
//! started a Run. A terminal Session receives one durable Message through the
//! same path as `dure send --track` and is woken to read it. A terminal
//! Session that no Dispatch binds has no inbox, as an Antigravity Session
//! whose plugin was not installed (#2222): its agent is given the Message as
//! text typed into its terminal, the way a wake is written (#1925). One from
//! another computer waits for an inbox, whose bounds count what waits there
//! ([`crate::client_link`]). A Chat Agent receives the text as input in its
//! conversation. What Dure writes itself reaches a running turn at the
//! provider's next step, as messages from people and other agents do. What
//! no running turn takes waits for the next turn. A message never answers an open request or interrupts a turn.
//! A schedule's prompt takes a turn of its own ([`Hearing::NextTurn`]): it
//! never joins a running one, and its sender keeps it until the agent is at
//! rest ([`own_turn`]).
//!
//! Each Message carries IDs its sender derives from what it reports, which
//! are also its idempotency keys: a restarted control plane that sends the
//! same Message again finds it already delivered. The low disk warning
//! ([`crate::storage_warning`]) is sent this way, and child results
//! ([`crate::child_result_delivery`]) to a terminal parent. A Chat parent
//! hears its children in one notice ([`crate::child_result_notices`]), which
//! is given as input the way [`input_intent`] writes it.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::BoxFuture;

use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInputReceiptV1, AgentInteractionBindingV1,
    AgentQueuedTurnStateV1, AgentRuntimeBindingAuthorityV1, AgentSpawnParentV1, AgentStartCauseV1,
    AgentStartTurnIntentV1, AgentTurnIdV1, ProviderIdV1, RuntimeKindIdV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};

use crate::agent_conversation::SteerPolicy;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
use crate::agent_runtime_transition_apply::deferred;
use crate::backend_log::{
    self,
    event::{HeldText, first_prompt_not_given},
};
use crate::child_result_delivery::ChildParent;
use crate::first_prompt::{FirstPrompt, HeldFor};
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::phone_hub::personal_route::{Typing as WorkTyping, TypingAttempt};
use crate::pull_requests::follow::Delivery;
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;
use crate::{
    BackendDispatchError, ExactSessionMessageOpenBody, ServiceState, SessionDispatch,
    dispatch_of_session, interaction_wake, now_ms, open_session_message, query_hmux_sessions,
};
use agent_orchestration::domain::InteractionSender;
use hmux_session_protocol::FreshPromptLetGoReason;

mod own_turn;

/// The recipient can't receive now: it is stopped, changing runtime, or its
/// Session exited while the Agent lives on. It may receive again once its
/// runtime changes, so the sender keeps what it has.
pub(crate) const RECIPIENT_UNAVAILABLE: &str = "agent_inbox_unavailable";

/// The recipient's Host didn't answer in time. A busy Host or machine misses
/// that too, so it says nothing of the Session: the sender tries again soon,
/// and less often the longer it lasts, as it does after a reboot.
const RECIPIENT_SILENT: &str = "agent_inbox_silent";

/// The agent can't start a turn of its own now: it works, waits on its
/// person, or is stopped at its account, a usage limit or a sign-in. What
/// must not reach a running turn ([`Hearing::NextTurn`]) is kept by its
/// sender until then.
const RECIPIENT_BUSY: &str = "agent_inbox_busy";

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
#[derive(Clone)]
pub(crate) struct InboxMessage {
    pub(crate) ids: InboxMessageIds,
    pub(crate) title: String,
    pub(crate) markdown: String,
    /// Who it is from when not Dure itself, as this backend records it: an
    /// agent on another backend as its link there read it, or a relay's
    /// claimed sender (#1799). Never a request's claim.
    pub(crate) from: Option<InteractionSender>,
    pub(crate) hearing: Hearing,
    /// The notice a Chat shows it as: who a Message from an agent on another
    /// backend is from ([`remote_notice`], #1799), or the move to another
    /// account a switch's continuation is (#2790). A child Run's result from
    /// another backend is not one yet, since that notice would say what
    /// became of the Run; it reads as its framed text.
    pub(crate) chat_notice: Option<dure_app::AgentNoticeV1>,
}

impl InboxMessage {
    /// The Message as it is typed into a terminal without an inbox.
    pub(crate) fn typed(&self) -> String {
        typed_text(&format!("{}\n\n{}", self.title, self.markdown))
    }
}

/// When a conversation's agent hears a Message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hearing {
    /// At its next step: in the running turn, which the provider takes up at
    /// its next tool step, or in the next turn. For what Dure writes itself.
    NextStep,
    /// Other agents' words this backend hands on: an inbox message, or one
    /// relayed from another computer, with a verified sender where available.
    /// They reach the next step of a running turn, or wait for the next turn
    /// while the running one carries the person's message (#3568). They never
    /// answer or close an open request. A Chat agent's `dure send` doesn't
    /// come this way: its conversation takes it (`deliver_client_input`).
    OwnTurn,
    /// The person's own input: text the person wrote for this agent
    /// elsewhere, such as a Work or channel message that mentions it
    /// (#2651). As their typing in the agent's own box does, it reaches the
    /// running turn at its next step, and only what no running turn takes
    /// waits for a turn of its own (#3132). It lifts a pause of theirs.
    PersonsTurn,
    /// In a turn of its own, never on top of a running one: what a schedule
    /// sends to its agent (#3508). The agent is given it only while it
    /// neither works, waits on its person nor is stopped at its account, and
    /// its sender keeps it until then. A hibernated Chat Agent wakes for it.
    NextTurn,
}

/// Where a Message handed to an inbox stands ([`AgentInbox::hand`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Handed {
    /// It waits in the queue of a conversation whose runtime has to start
    /// first, as after hibernation.
    Waits,
    /// A turn took it, a Session's inbox holds it, or it was typed.
    Taken,
    /// It was withdrawn from the queue before a turn took it: by the person,
    /// or when a change of the agent's runtime emptied the queue.
    Withdrawn,
}

impl Handed {
    /// A dispatch starts the scheduled turn even if the provider never
    /// confirms it. Only a withdrawal makes that uncertainty the result
    /// of the handoff itself.
    async fn kept(
        state: &ServiceState,
        agent: &AgentIdV1,
        kept: &AgentInputReceiptV1,
    ) -> Result<Self, BackendDispatchError> {
        Ok(match kept {
            AgentInputReceiptV1::Queued { receipt } => match receipt.state {
                AgentQueuedTurnStateV1::Queued => Self::Waits,
                AgentQueuedTurnStateV1::Dispatched => Self::Taken,
                AgentQueuedTurnStateV1::Canceled => Self::Withdrawn,
            },
            AgentInputReceiptV1::Turn { receipt } => {
                let uncertain = receipt.state == dure_app::AgentTurnEffectStateV1::Uncertain
                    || dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref());
                if uncertain
                    && state
                        .store
                        .agent_input_withdrawn(agent, &receipt.intent.client_message_id)
                        .await
                        .map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?
                {
                    return Err(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into());
                }
                Self::Taken
            }
        })
    }
}

async fn kept_input(
    state: &ServiceState,
    session: &dure_app::AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Option<AgentInputReceiptV1>, BackendDispatchError> {
    let failed = |error: crate::agent_conversation_api::AgentConversationApiErrorV1| {
        BackendDispatchError::from(error.code())
    };
    let kept = state
        .agent_conversations
        .kept(session, input)
        .await
        .map_err(failed)?;
    if matches!(&kept, Some(AgentInputReceiptV1::Turn {receipt})
        if receipt.state == dure_app::AgentTurnEffectStateV1::Failed
            && !dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref()))
        && let Ok(id) = crate::agent_conversation_api::refused_steer_requeue_id(input)
        && let Some(copy) = state
            .agent_conversations
            .kept(session, &id)
            .await
            .map_err(failed)?
    {
        return Ok(Some(copy));
    }
    Ok(kept)
}

/// The IDs one Message takes in each kind of inbox.
#[derive(Clone)]
pub(crate) struct InboxMessageIds {
    pub(crate) interaction_id: String,
    pub(crate) input_id: String,
}

impl InboxMessageIds {
    pub(crate) fn typing_key(&self) -> String {
        format!("typed:{}", self.input_id)
    }
}

/// Where the recipient receives Messages now.
pub(crate) enum AgentInbox {
    /// A terminal Session's durable inbox; the Session is woken to read it.
    Session(WorkflowSessionGenerationV1),
    /// A live terminal Session that no Dispatch binds, so it has no inbox:
    /// its agent is given the Message as typed text (#1925).
    Terminal(WorkflowSessionGenerationV1),
    /// A Chat conversation, which takes the Message as its agent's input.
    Conversation(AgentInteractionBindingV1),
    /// An Agent that rests in its terminal. [`AgentInbox::deliver`] starts it
    /// for the Message, so its sender first settles whether to send at all.
    Resting(Resting),
}

/// An Agent that a Message wakes in its terminal (#3928).
pub(crate) struct Resting {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) provider_id: ProviderIdV1,
    /// Whether its Session had an inbox, which its next one takes over. One
    /// without is typed to ([`AgentInbox::Terminal`]).
    pub(crate) has_inbox: bool,
    pub(crate) session: WorkflowSessionGenerationV1,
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
                        Some(session) => Ok(Some(terminal_inbox(state, session).await)),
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

    /// [`Self::of`], for a sender that keeps its Message until it can hand it
    /// on, and whose Message is worth starting its agent for: an agent that
    /// rests in its terminal takes it too ([`Self::Resting`]). Nothing is
    /// started before the Message is delivered.
    pub(crate) async fn waking(
        state: &ServiceState,
        recipient: &ChildParent,
    ) -> Result<Option<Self>, BackendDispatchError> {
        let inbox = Self::of(state, recipient).await;
        if let (Err(error), ChildParent::Agent { agent_id, .. }) = (&inbox, recipient)
            && Away::of(error) == Some(Away::Unavailable)
            && let Some(resting) = deferred::rests_for_a_message(state, agent_id).await
        {
            return Ok(Some(Self::Resting(resting)));
        }
        inbox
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
        self.deliver_with(state, message, false, None, None).await
    }

    /// An advisory notice is never a reason to start a turn. Use the
    /// NextStep steer alone: when no turn can take it the sender keeps it
    /// for the next turn, rather than putting work in the dispatch queue.
    pub(crate) async fn advise(
        self,
        state: &ServiceState,
        message: InboxMessage,
        refused: Option<&AgentTurnIdV1>,
    ) -> Advice {
        match &self {
            Self::Conversation(binding) => {
                let Ok(intent) = input_intent(binding, message.ids.input_id, message.markdown)
                else {
                    return Advice::Wait;
                };
                let api = &state.agent_conversations;
                if refused.is_some()
                    && !matches!(api.running_turn(&intent).await,Ok(Some(turn)) if refused!=Some(&turn))
                {
                    return Advice::Wait;
                }
                let _ = api.steer_background_input(&intent).await;
                match api
                    .kept(&intent.interaction_session_id, &intent.client_message_id)
                    .await
                {
                    Ok(Some(AgentInputReceiptV1::Turn { receipt })) => {
                        Advice::from_receipt(&receipt)
                    }
                    Ok(None) => Advice::Wait,
                    _ => Advice::Unknown,
                }
            }
            Self::Terminal(session) | Self::Session(session) => {
                let target = AgentSpawnParentV1 {
                    workspace_id: session.workspace_id.clone(),
                    session_id: session.session_id.clone(),
                };
                if !inspect(state, &target)
                    .await
                    .is_ok_and(|now| now.agent_runtime_state.as_ref().is_some_and(accepts_advice))
                {
                    return Advice::WaitForChange;
                }
                let typed = matches!(self, Self::Terminal(_)).then(|| message.ids.input_id.clone());
                if self.deliver(state, message).await.is_err() {
                    return Advice::RetryTerminal;
                }
                if typed.is_some_and(|key| state.typed_messages.attempt(&key) != Attempt::Accepted)
                {
                    return Advice::Unknown;
                }
                Advice::Accepted
            }
            Self::Resting(_) => Advice::Wait,
        }
    }

    /// Only a terminal without an inbox needs a typing receipt for Work
    /// or a first prompt answer for a sender following a wake.
    pub(crate) async fn deliver_with(
        self,
        state: &ServiceState,
        message: InboxMessage,
        at_start: bool,
        typing: Option<Typing<'_>>,
        prompt: Option<&mut FirstPrompt>,
    ) -> Result<(), BackendDispatchError> {
        match self {
            Self::Session(session) => {
                if message.hearing == Hearing::NextTurn {
                    own_turn::admits(state, &session).await?;
                }
                open_message(state, session, message, None).await
            }
            Self::Terminal(session) => {
                if !at_start && message.hearing == Hearing::NextTurn {
                    own_turn::admits(state, &session).await?;
                }
                type_message(state, session, message, at_start, typing, prompt).await
            }
            Self::Conversation(binding) => {
                give_input(
                    state,
                    &binding,
                    message.ids.input_id,
                    message.markdown,
                    message.hearing,
                    message.chat_notice.as_ref(),
                )
                .await
            }
            Self::Resting(resting) => wake_and_deliver(state, resting, message, typing).await,
        }
    }

    /// [`Self::deliver`], then where the Message stands. Only a
    /// conversation's queue keeps one waiting: a Session's inbox and a
    /// terminal have it once it is delivered. The Message's IDs are its
    /// idempotency keys, so handing it again asks where it stands now.
    pub(crate) async fn hand(
        self,
        state: &ServiceState,
        message: InboxMessage,
    ) -> Result<Handed, BackendDispatchError> {
        let queued_in = match &self {
            Self::Conversation(binding) => Some((
                binding.agent_id.clone(),
                binding.interaction_session_id.clone(),
                AgentClientMessageIdV1::new(message.ids.input_id.clone())
                    .map_err(|_| BackendDispatchError::from("agent_inbox_input_invalid"))?,
            )),
            Self::Session(_) | Self::Terminal(_) | Self::Resting(_) => None,
        };
        self.deliver(state, message).await?;
        let Some((agent, conversation, input)) = queued_in else {
            return Ok(Handed::Taken);
        };
        // The conversation kept nothing of it: its sender hands it on again.
        let kept = kept_input(state, &conversation, &input)
            .await?
            .ok_or(RECIPIENT_UNAVAILABLE)?;
        Handed::kept(state, &agent, &kept).await
    }
}

/// Starts `resting` for a Message its sender keeps, and gives it the Message.
/// One its inbox has had before starts nothing: a sender may ask again after a
/// restart of this backend. A start that failed leaves the reason in its
/// journal and the Message with its sender.
///
/// Boxed: starting an agent delivers Messages of its own through this inbox.
fn wake_and_deliver<'a>(
    state: &'a ServiceState,
    resting: Resting,
    message: InboxMessage,
    typing: Option<Typing<'a>>,
) -> BoxFuture<'a, Result<(), BackendDispatchError>> {
    Box::pin(async move {
        let given = state
            .store
            .orchestration_message_progress(&message.ids.interaction_id)
            .await
            .map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?;
        if !given.is_empty() {
            return Ok(());
        }
        if resting.has_inbox
            && crate::inbox_wake_policy::message_wake(
                state,
                Some(&resting.agent_id),
                message.from.as_ref(),
                None,
            )
            .await?
            .hold
            .is_some()
        {
            return open_message(state, resting.session, message, Some(resting.agent_id)).await;
        }
        let agent_id = resting.agent_id;
        let cause = AgentStartCauseV1::Message;
        let Ok(true) = deferred::wake_for_kept_message(state, &agent_id, cause).await else {
            return Err(RECIPIENT_UNAVAILABLE.into());
        };
        let recipient = ChildParent::Agent {
            agent_id,
            session: None,
        };
        AgentInbox::of(state, &recipient)
            .await?
            .ok_or(RECIPIENT_UNAVAILABLE)?
            .deliver_with(state, message, true, typing, None)
            .await
    })
}

/// What a Message says in a Session's inbox once its sender deleted it: its
/// title and its words.
const TAKEN_BACK: (&str, &str) = ("Message taken back", "Its sender took this message back.");

/// Takes back a Message its sender has given up, where it still waits in the
/// queue of the agent's conversation, so that no later turn starts with it.
/// Answers `None` if we withdrew it or nothing was queued. An input
/// already cancelled or taken returns that outcome instead. A Message
/// already typed or in a Session's inbox is past taking back, but its
/// pending digest wake can still be cancelled.
pub(crate) async fn withdraw(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
    ids: &InboxMessageIds,
) -> Result<Option<Handed>, BackendDispatchError> {
    withdraw_hold(state, agent_id, ids).await?;
    queued_input(state, agent_id, ids, true).await
}

async fn withdraw_hold(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
    ids: &InboxMessageIds,
) -> Result<(), BackendDispatchError> {
    if state
        .store
        .withdraw_inbox_hold(agent_id, &ids.interaction_id)
        .await
        .map_err(|_| RECIPIENT_UNAVAILABLE)?
    {
        state.agent_runtime_changes.announce(agent_id);
    }
    Ok(())
}

/// Takes back all that still waits of one Message in the queue of the
/// agent's conversation, so that no later turn starts with any of it: the
/// input itself, its copy under a second ID (a steer was refused, or its
/// turn ended without reading it), and what its person sent again as an
/// edit. For a Message that is gone: [`withdraw`] asks what became of one
/// input, and leaves such a copy. Typed text is past taking back, and so is
/// what a Session read in its inbox, though a pending digest no longer counts
/// a withdrawn delivery. The notice of a cut turn that gives several messages
/// again is one input, which the others' words stay with: the store takes this
/// message out of it (#5005), in the write below.
///
/// What a turn took is past taking back too, but a turn that ends without
/// reading it, or whose provider refuses it, gives it back. It is left
/// withdrawn where it would wait then (#4937): before the queue is read, so
/// that nothing given back meanwhile is missed, and once more after, for
/// what a turn took from the queue meanwhile.
///
/// `deleted`: its sender deleted the Message, where an edit replaced its
/// words. Then the agent's conversation says so too, and a person reads
/// what a turn took of it as a deleted message (#5097). In a Session's
/// inbox it stays, and says only that it was taken back from then on
/// (#3633): what the Session read of it before is past taking back.
pub(crate) async fn withdraw_all(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
    ids: &InboxMessageIds,
    deleted: bool,
) -> Result<(), BackendDispatchError> {
    use dure_app::AgentQueuedTurnStore as _;
    // A Session's inbox and any pending digest first. The rest goes on
    // whatever became of it.
    let hold = withdraw_hold(state, agent_id, ids).await;
    let inbox = if deleted {
        let (title, words) = TAKEN_BACK;
        let said = state
            .store
            .withdraw_message(&ids.interaction_id, title, words);
        let failed = |_| BackendDispatchError::from("agent_queue_store_failed");
        said.await.map(drop).map_err(failed)
    } else {
        Ok(())
    };
    let inbox = hold.and(inbox);
    let conversations = &state.agent_conversations;
    let binding = conversations.service().binding_for_agent(agent_id).await;
    let binding = binding.map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?;
    let Some(binding) = binding else {
        return inbox;
    };
    let (store, session) = (&state.store, binding.interaction_session_id);
    let (original, mut after) = (ids.input_id.as_str(), Some(0));
    let held = async || {
        let Ok(held) = AgentClientMessageIdV1::new(original) else {
            return Ok(());
        };
        let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
        let reworded = store.withdraw_held_agent_input(&session, &held, now);
        let reworded = reworded.await.map_err(|_| "agent_queue_store_failed")?;
        let said = if deleted {
            let said = store.say_agent_input_deleted(&session, &held, now);
            said.await.map_err(|_| "agent_queue_store_failed")?
        } else {
            false
        };
        // A notice that waits says less now, where it is the same input
        // without a row that says so, or a row says that the message was
        // deleted.
        if reworded || said {
            conversations.announce_queue_change(&session).await;
        }
        Ok::<(), BackendDispatchError>(())
    };
    let mut done = held().await;
    while let Some(sequence) = after {
        let page = store.read_queued_agent_turns(&session, sequence);
        let page = page.await.map_err(|_| "agent_queue_store_failed")?;
        after = page.next_after;
        for input in page.inputs {
            let id = input.client_message_id.as_str();
            // A copy that a turn took and gave back waits under a second ID
            // of its own.
            let mut first = id;
            while let Some(of) = dure_app::refused_steer_original_id(first) {
                first = of;
            }
            if first != original && !dure_app::is_edited_input_of(first, original) {
                continue;
            }
            if first != id {
                let kept = store.inspect_agent_input(&session, &input.client_message_id);
                let kept = kept.await.map_err(|_| "agent_queue_store_failed")?;
                let alone = kept.is_some_and(|kept| {
                    dure_app::cut_notice_messages(&kept.intent().input).len() < 2
                });
                if !alone {
                    continue;
                }
            }
            let withdrawal = dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                client_message_id: input.client_message_id,
                notice_revision: None,
            };
            // Go on with the rest: each would start a turn of its own.
            if let Err(error) = withdraw_queued(state, &withdrawal).await {
                done = Err(error);
            }
        }
    }
    let held = held().await;
    inbox.and(done).and(held)
}

/// Inspect a queued input even if its sender is still waiting for fresh evidence.
pub(crate) async fn queued_input(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
    ids: &InboxMessageIds,
    cancel: bool,
) -> Result<Option<Handed>, BackendDispatchError> {
    let conversations = &state.agent_conversations;
    let binding = conversations.service().binding_for_agent(agent_id).await;
    let binding = binding.map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?;
    let Some(binding) = binding else {
        return Ok(None);
    };
    let input = AgentClientMessageIdV1::new(ids.input_id.clone())
        .map_err(|_| BackendDispatchError::from("agent_inbox_input_invalid"))?;
    let session = binding.interaction_session_id;
    let Some(kept) = kept_input(state, &session, &input).await? else {
        return Ok(None);
    };
    let handed = Handed::kept(state, agent_id, &kept).await?;
    if handed != Handed::Waits || !cancel {
        return Ok(Some(handed));
    }
    let withdrawal = dure_app::AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: session,
        // A busy cloud thread can leave the prompt waiting under its fallback ID.
        client_message_id: kept.intent().client_message_id.clone(),
        notice_revision: None,
    };
    withdraw_queued(state, &withdrawal).await?;
    Ok(None)
}

/// Cancel first. The store serializes cancellation with claims, makes an
/// abandoned reservation uncertain and prevents any later claim. Inspection
/// after commit therefore sees even an attempt made just before cancellation.
pub(crate) async fn withdraw_queued(
    state: &ServiceState,
    request: &dure_app::AgentCancelQueuedTurnV1,
) -> Result<(), BackendDispatchError> {
    state
        .agent_conversations
        .cancel_queued(request)
        .await
        .map_err(|error| BackendDispatchError::from(error.code()))?;
    match kept_input(
        state,
        &request.interaction_session_id,
        &request.client_message_id,
    )
    .await?
    {
        Some(AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled =>
        {
            Ok(())
        }
        // Cancellation succeeded. Inspection exposes a turn here only
        // when that canceled input has an unconfirmed attempt.
        Some(AgentInputReceiptV1::Turn { .. }) => {
            Err(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into())
        }
        _ => Err(RECIPIENT_UNAVAILABLE.into()),
    }
}

/// A terminal Session's inbox, or `None` once the Session exited.
async fn session_inbox(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<Option<AgentInbox>, BackendDispatchError> {
    Ok(match current_session(state, session).await? {
        Some(session) => Some(terminal_inbox(state, session).await),
        None => None,
    })
}

/// A live Session's inbox, or its terminal when no Dispatch binds it. Any
/// other answer of the lookup is the inbox's to give when the Message opens.
pub(crate) async fn terminal_inbox(
    state: &ServiceState,
    session: WorkflowSessionGenerationV1,
) -> AgentInbox {
    match dispatch_of_session(state, &session).await {
        Ok(SessionDispatch::Unassigned) => AgentInbox::Terminal(session),
        _ => AgentInbox::Session(session),
    }
}

/// What the Session's Host says of it now.
pub(crate) async fn inspect(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<HmuxSessionInspection, BackendDispatchError> {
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
    Ok(inspection)
}

/// The Session's current generation, or `None` once it has exited.
async fn current_session(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<Option<WorkflowSessionGenerationV1>, BackendDispatchError> {
    let inspection = inspect(state, session).await?;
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
    resting_agent_id: Option<AgentIdV1>,
) -> Result<(), BackendDispatchError> {
    let InboxMessage {
        ids,
        title,
        markdown,
        from,
        ..
    } = message;
    let interaction_id = ids.interaction_id;
    let context =
        crate::inbox_wake_policy::context(state, &session, resting_agent_id.as_ref()).await?;
    let opened = open_session_message(
        state,
        ExactSessionMessageOpenBody {
            resting_agent_id,
            wake_urgency: None,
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
        // The inbox has the Message even if the separate wake failed.
        Ok(_) => Ok(()),
        // The stable ID already opened this Message, before a restart.
        Err(error) if already_opened(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

/// A sender that must remember the final Host call across restarts.
pub(crate) enum Typing<'a> {
    Work(WorkTyping<'a>),
    /// The original outcome ID survives a change of recipient.
    QuietChild(&'a str),
    PullRequest(&'a Delivery),
    Review(i64),
    Context {
        before: &'a dure_app_sqlite::ContextAction,
        after: &'a dure_app_sqlite::ContextAction,
        /// The only conversation it may be typed into.
        conversation: Option<&'a str>,
    },
}

impl Typing<'_> {
    async fn record(
        &self,
        state: &ServiceState,
        ids: &InboxMessageIds,
        sending: bool,
    ) -> Result<(), BackendDispatchError> {
        match self {
            Self::Work(work) => work.record(sending).await,
            Self::QuietChild(outcome) => {
                if !state
                    .store
                    .record_child_typing(outcome, &ids.interaction_id, &ids.typing_key(), sending)
                    .await
                    .map_err(crate::orchestration_store_error)?
                {
                    return Err(RECIPIENT_BUSY.into());
                }
                Ok(())
            }
            Self::Review(id) => {
                let status = if sending { "uncertain" } else { "waiting" };
                if !state.is_mutation_authority()
                    || !state
                        .store
                        .review_delivery(*id, status, 0)
                        .await
                        .map_err(|_| "agent_runtime_store_failed")?
                {
                    return Err("agent_inbox_busy".into());
                }
                Ok(())
            }
            Self::PullRequest(f) => f.typing(state, sending).await,
            // As with Work, commit the claim immediately before typing and
            // restore it only on a definite refusal.
            Self::Context { before, after, .. } => state
                .store
                .keep_context_action(if sending { after } else { before }, None)
                .await
                .map_err(|_| "agent_queue_store_failed".into()),
        }
    }
}

/// Types one Message into a terminal that has no inbox: its title, then its
/// body, which says how to answer. It goes as an inbox wake does
/// ([`interaction_wake::prepare_wake_request`]): the Host types it at the
/// agent's next step, and refuses while a question, an approval, a dialog or
/// the person's unsent input is open, so the sender tries again. A Message
/// typed, or that the Host may have typed, is never typed again while this
/// backend runs ([`TypedMessages`]); one being typed now is a Host that has
/// not answered yet, to its other sender. `at_start`, its Host keeps the text
/// until the provider can take its first prompt, and what becomes of it then
/// is followed ([`crate::first_prompt`]).
async fn type_message(
    state: &ServiceState,
    session: WorkflowSessionGenerationV1,
    message: InboxMessage,
    at_start: bool,
    typing: Option<Typing<'_>>,
    prompt: Option<&mut FirstPrompt>,
) -> Result<(), BackendDispatchError> {
    let key = message.ids.input_id.clone();
    let claim = match state.typed_messages.claim(&key) {
        Claim::Typed => return Ok(()),
        Claim::Typing => return Err(RECIPIENT_SILENT.into()),
        Claim::Held(claim) => claim,
    };
    let text = message.typed();
    let typed_key = message.ids.typing_key();
    let request = if at_start {
        WorkflowPromptDeliveryRequestV1 {
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux")
                .map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?,
            delivery_idempotency_key: typed_key,
            session: session.clone(),
            intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
            handoff: text,
            start_wait: None,
        }
    } else {
        interaction_wake::prepare_wake_request(state, &session, typed_key, text, None, false, None)
            .await
            .map_err(BackendDispatchError::from)?
    };
    // The Host checks the conversation the request names as it writes.
    if let Some(Typing::Context {
        conversation: Some(only),
        ..
    }) = &typing
        && !matches!(&request.intent, WorkflowPromptDeliveryIntentV1::AgentMessage {
            provider_conversation_id, ..
        } if provider_conversation_id == only)
    {
        return Err(RECIPIENT_UNAVAILABLE.into());
    }
    if let Some(typing) = &typing {
        typing.record(state, &message.ids, true).await?;
    }
    let outcome = match state.workflow_prompt_deliverer.deliver(request).await {
        Ok(_) => {
            if let Some(prompt) = prompt {
                *prompt = FirstPrompt::Written;
            }
            TypingOutcome::Accepted
        }
        // The Host keeps this prompt and types it once the agent can take
        // one, or lets it go. One that can't say which has accepted it, as
        // before a Host could.
        Err(failure) if failure.code == WORKFLOW_PROMPT_HELD_FOR_START => {
            let answer = prompt_host(state, &session)
                .await
                .map_or(FirstPrompt::Held, |host| {
                    host.first_prompt(&session.terminal_epoch)
                });
            // A send belongs to its caller. Follow just the generation, never
            // retain its text for the internal Message retry.
            if let Some(prompt) = prompt {
                *prompt = answer;
                claim.keep(TypingOutcome::Accepted);
                if answer != FirstPrompt::NotSaid {
                    state.first_prompts.follow(session, HeldFor::Start);
                }
                return Ok(());
            }
            match answer {
                FirstPrompt::NotSaid | FirstPrompt::Written => TypingOutcome::Accepted,
                FirstPrompt::Held | FirstPrompt::LetGo(_) | FirstPrompt::Unknown => {
                    // Followed only once the claim is kept, which the
                    // answer changes.
                    claim.keep(TypingOutcome::Held);
                    let sender = match typing {
                        // Its row says what became of it, and only the person
                        // sends it again.
                        Some(Typing::Context { .. } | Typing::QuietChild(_)) => return Ok(()),
                        Some(Typing::Work(work)) => HeldFor::Note(HeldNote {
                            key,
                            attempt: HeldAttempt::Work(work.attempt()),
                        }),
                        Some(Typing::Review(id)) => HeldFor::Note(HeldNote {
                            key,
                            attempt: HeldAttempt::Review(id),
                        }),
                        Some(Typing::PullRequest(f)) => HeldFor::Note(HeldNote {
                            key,
                            attempt: HeldAttempt::PullRequest(f.clone()),
                        }),
                        None => HeldFor::Message(Box::new(HeldMessage(message))),
                    };
                    state.first_prompts.follow(session, sender);
                    return Ok(());
                }
            }
        }
        Err(failure) if !failure.may_have_written => {
            if let Some(typing) = typing {
                typing.record(state, &message.ids, false).await?;
            }
            return Err(failure.code.into());
        }
        // The Host may have written it. Keep Work's notice for the person.
        Err(_) => TypingOutcome::Uncertain,
    };
    if matches!(outcome, TypingOutcome::Accepted)
        && let Some(Typing::Work(typing)) = typing
    {
        typing.confirmed();
    }
    claim.keep(outcome);
    Ok(())
}

/// Read this worker's own terminal. A failed read says nothing about an exit.
pub(crate) async fn prompt_host(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<HmuxSessionInspection, BackendDispatchError> {
    let fence = crate::HmuxStopFence {
        runner_principal: session.runner_principal.clone(),
        runner_instance: session.runner_instance.clone(),
        channel_epoch: session.channel_epoch.clone(),
        host_instance_id: session.host_instance_id.clone(),
        terminal_epoch: session.terminal_epoch.clone(),
    };
    let host = crate::query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &session.session_id,
        &session.workspace_id,
        &fence,
    )
    .await
    .map_err(|e| BackendDispatchError::from(e.code()))?;
    if host.provider_id != session.provider_id.as_str() {
        return Err("hmux_descriptor_mismatch".into());
    }
    Ok(host)
}

enum HeldAttempt {
    Work(TypingAttempt),
    PullRequest(Delivery),
    Review(i64),
}

/// A tracked message the Host holds as the agent's first prompt.
pub(crate) struct HeldNote {
    /// Its key in [`TypedMessages`], which its line in Work reads.
    key: String,
    attempt: HeldAttempt,
}

impl HeldNote {
    /// Its line in Work says from now on what became of it. One the agent
    /// never got is not sent again here: the person may have typed something
    /// else since, and says themselves whether they still want it.
    pub(crate) async fn settle(
        self,
        state: &ServiceState,
        session: WorkflowSessionGenerationV1,
        answer: FirstPrompt,
    ) {
        let outcome = match answer {
            FirstPrompt::NotSaid | FirstPrompt::Written => TypingOutcome::Accepted,
            FirstPrompt::LetGo(reason) => TypingOutcome::LetGo(LetGo {
                reason,
                terminal_epoch: session.terminal_epoch,
            }),
            FirstPrompt::Held | FirstPrompt::Unknown => TypingOutcome::Uncertain,
        };
        let arrived = outcome == TypingOutcome::Accepted;
        state.typed_messages.settle(&self.key, outcome);
        if arrived {
            match self.attempt {
                HeldAttempt::Work(work) => work.arrived(state).await,
                HeldAttempt::Review(id) => {
                    let _ = state.store.review_delivery(id, "told", 0).await;
                }
                HeldAttempt::PullRequest(f) => {
                    let _ = f.record(state, "told").await;
                }
            }
        }
    }
}

/// How often a Message its agent never got is typed again, and how long apart.
const AGAIN_TRIES: u32 = 120;
const AGAIN_PAUSE: Duration = Duration::from_secs(5);

/// A Message no one has a line for, which its agent's Host holds as the
/// agent's first prompt.
pub(crate) struct HeldMessage(InboxMessage);

impl HeldMessage {
    /// One the agent never got is typed as it would have been had the agent
    /// run already: nothing of it was written. Where the agent ended too, or
    /// its Host never said, it is not typed again, and the log says so.
    pub(crate) async fn settle(
        self,
        state: &ServiceState,
        session: WorkflowSessionGenerationV1,
        answer: FirstPrompt,
    ) {
        let key = &self.0.ids.input_id;
        match answer {
            FirstPrompt::NotSaid | FirstPrompt::Written => {
                state.typed_messages.settle(key, TypingOutcome::Accepted);
                return;
            }
            FirstPrompt::LetGo(reason) if reason != FreshPromptLetGoReason::AgentExited => {
                state.typed_messages.forget(key);
                // A person at the terminal holds it back while they type.
                for attempt in 0..AGAIN_TRIES {
                    if attempt > 0 {
                        tokio::time::sleep(AGAIN_PAUSE).await;
                    }
                    let inbox = AgentInbox::Terminal(session.clone());
                    if inbox.deliver(state, self.0.clone()).await.is_ok() {
                        return;
                    }
                }
            }
            // Nobody reads what this process remembers of it: it is only
            // never typed again.
            FirstPrompt::LetGo(_) => {}
            FirstPrompt::Held | FirstPrompt::Unknown => {
                state.typed_messages.settle(key, TypingOutcome::Uncertain);
            }
        }
        backend_log::record(first_prompt_not_given(
            HeldText::Message,
            matches!(answer, FirstPrompt::Held | FirstPrompt::Unknown),
        ));
    }
}

/// `text` as it is typed: lines, without what could steer a terminal.
fn typed_text(text: &str) -> String {
    text.chars()
        .filter_map(|char| match char {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            char if char.is_control() => None,
            char => Some(char),
        })
        .collect()
}

/// The most Message keys [`TypedMessages`] remembers.
const TYPED_MESSAGES_KEPT: usize = 4096;

/// The Messages typed into terminals that have no inbox, by key: those
/// typed, the oldest first, and those being typed now. A sender hands a
/// Message on again until all of its Messages are handed on, as an inbox's
/// idempotency keys allow; a typed one must not be typed twice. Kept while
/// the backend runs. Work also records each attempt on the message itself
/// before typing, so a new backend will not repeat it (#4108).
#[derive(Default)]
pub(crate) struct TypedMessages(Mutex<Keys>);

#[derive(Default)]
struct Keys {
    typed: VecDeque<(String, TypingOutcome)>,
    typing: HashSet<String>,
}

/// No result allows a retry, but only acceptance rules out a lost receipt.
#[derive(Clone, Eq, PartialEq)]
enum TypingOutcome {
    Accepted,
    Uncertain,
    /// Its Host keeps it until the agent can take a first prompt.
    Held,
    /// Its Host kept it, and let it go with nothing of it written.
    LetGo(LetGo),
}

/// Why an agent never got a first prompt its Host held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LetGo {
    pub(crate) reason: FreshPromptLetGoReason,
    /// The terminal of the start it was meant for, which alone it is about.
    pub(crate) terminal_epoch: String,
}

/// What this process knows of one attempt to type a Message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Attempt {
    Typing,
    Accepted,
    /// The agent's Host keeps it as the agent's first prompt.
    Held,
    /// The agent never got it, for this reason.
    LetGo(LetGo),
    /// It ended without a receipt, or another process made it.
    Unknown,
}

/// What [`TypedMessages::claim`] found for one key.
enum Claim<'a> {
    /// It was typed, or may have been.
    Typed,
    /// Another sender types it now.
    Typing,
    /// This sender types it.
    Held(TypedClaim<'a>),
}

impl TypedMessages {
    /// An unsettled Work delivery can still be waiting for the Host or for
    /// the rest of the same release to finish before its receipt is kept.
    pub(crate) fn attempt(&self, key: &str) -> Attempt {
        let keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let typed = keys.typed.iter().find(|(typed, _)| typed == key);
        match typed.map(|(_, outcome)| outcome) {
            Some(TypingOutcome::Accepted) => Attempt::Accepted,
            Some(TypingOutcome::Held) => Attempt::Held,
            Some(TypingOutcome::LetGo(why)) => Attempt::LetGo(why.clone()),
            Some(TypingOutcome::Uncertain) => Attempt::Unknown,
            None if keys.typing.contains(key) => Attempt::Typing,
            None => Attempt::Unknown,
        }
    }

    /// What became of a Message whose Host held it.
    fn settle(&self, key: &str, outcome: TypingOutcome) {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, kept)) = keys.typed.iter_mut().find(|(typed, _)| typed == key) {
            *kept = outcome;
        }
    }

    /// Its Host wrote nothing of this one: it may be typed again.
    fn forget(&self, key: &str) {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.typed.retain(|(typed, _)| typed != key);
    }

    fn claim(&self, key: &str) -> Claim<'_> {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if keys.typed.iter().any(|(typed, _)| typed == key) {
            return Claim::Typed;
        }
        if !keys.typing.insert(key.to_owned()) {
            return Claim::Typing;
        }
        Claim::Held(TypedClaim {
            typed: self,
            key: key.to_owned(),
            kept: None,
        })
    }
}

/// One typing's hold on its key: it lets go unless it [`Self::keep`]s it.
struct TypedClaim<'a> {
    typed: &'a TypedMessages,
    key: String,
    kept: Option<TypingOutcome>,
}

impl TypedClaim<'_> {
    /// The Message was typed, or may have been.
    fn keep(mut self, outcome: TypingOutcome) {
        self.kept = Some(outcome);
    }
}

impl Drop for TypedClaim<'_> {
    fn drop(&mut self) {
        let mut keys = self.typed.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.typing.remove(&self.key);
        if let Some(outcome) = self.kept.take() {
            if keys.typed.len() == TYPED_MESSAGES_KEPT {
                keys.typed.pop_front();
            }
            keys.typed
                .push_back((std::mem::take(&mut self.key), outcome));
        }
    }
}

/// Gives the conversation's agent one Message, heard at its next step
/// ([`crate::agent_conversation_api::AgentConversationApi::deliver_input`])
/// or in the queue when no running turn takes it. Input that is Dure's
/// `notice` is kept as it, in the turn that takes it or while it waits; the
/// agent's input is `input`, as this backend framed it.
async fn give_input(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    id: String,
    input: String,
    hearing: Hearing,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> Result<(), BackendDispatchError> {
    let intent = input_intent(binding, id, input)?;
    let conversations = &state.agent_conversations;
    let given = match hearing {
        Hearing::NextStep | Hearing::OwnTurn => {
            match conversations.deliver_input(&intent, notice).await {
                Ok(held) if held.state == crate::agent_conversation_api::InputState::Awaiting => {
                    return Err(RECIPIENT_SILENT.into());
                }
                result => result.map(|_| ()),
            }
        }
        Hearing::NextTurn => return own_turn::start(state, binding, &intent, notice).await,
        // The person's words reach the running turn as their typing does;
        // only what no turn takes waits for one of its own (#3132).
        Hearing::PersonsTurn => {
            let person = Some(dure_app::AgentInputOriginV1::Person);
            match conversations
                .steer_input_from(&intent, person, SteerPolicy::Work)
                .await
            {
                Ok(steered) => conversations
                    .queue_unsteered(
                        &intent,
                        steered,
                        person,
                        dure_app::AgentQueuedInputRouteV1::Backend(notice),
                    )
                    .await
                    .map(|_| ()),
                Err(error) => Err(error),
            }
        }
    };
    given.map_err(|error| error.code().into())
}

/// Dure's notice of who a Message from an agent on another backend is from,
/// as a Chat shows it: the label, and the agent there a link read, when it
/// read one.
pub(crate) fn remote_notice(sender: &InteractionSender) -> Option<dure_app::AgentNoticeV1> {
    let sender = dure_app::AgentNoticeSenderV1 {
        label: sender.label.clone()?,
        remote: sender
            .remote
            .as_ref()
            .map(|remote| dure_app::AgentNoticeRemoteSenderV1 {
                profile_id: remote.profile_id.clone(),
                agent_id: remote.agent_id.clone(),
                name: remote.name.clone(),
            }),
    };
    Some(dure_app::AgentNoticeV1::remote_message(sender))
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

pub(super) fn accepts_advice(runtime: &crate::hmux_session_inspection::AgentRuntimeState) -> bool {
    use crate::hmux_session_inspection::{AgentRuntimeAttention, AgentRuntimeLifecycle};
    runtime.lifecycle == AgentRuntimeLifecycle::Running
        && runtime.is_turn_running()
        && runtime.attention == AgentRuntimeAttention::None
}

/// Only a confirmed refusal allows a new ID. A lost acknowledgement
/// must not cause a duplicate or tell the person the agent heard it.
pub(crate) enum Advice {
    Accepted,
    Unknown,
    Refused(AgentTurnIdV1),
    /// No delivery was attempted. Wait for a change in the recipient.
    WaitForChange,
    /// A running terminal could take advice, but delivery failed.
    RetryTerminal,
    Wait,
}

impl Advice {
    pub(crate) fn from_receipt(receipt: &dure_app::AgentTurnEffectReceiptV1) -> Self {
        use dure_app::AgentTurnEffectStateV1 as Effect;
        match receipt.state {
            Effect::Accepted => Self::Accepted,
            Effect::Failed
                if !dure_app::agent_input_is_unanswered(receipt.provider_receipt.as_ref()) =>
            {
                Self::Refused(receipt.intent.turn_id.clone())
            }
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, TypedMessages, TypingOutcome};

    /// A Message being typed is busy to its other sender, never done: only
    /// one typed, or that may have been, is done. A typing that failed lets
    /// the next try type it.
    #[test]
    fn a_message_is_done_only_once_it_was_typed() {
        let typed = TypedMessages::default();
        let Claim::Held(first) = typed.claim("m") else {
            panic!("the first sender types it");
        };
        assert!(matches!(typed.claim("m"), Claim::Typing));
        drop(first);
        let Claim::Held(again) = typed.claim("m") else {
            panic!("a failed typing lets the next try type it");
        };
        again.keep(TypingOutcome::Accepted);
        assert!(matches!(typed.claim("m"), Claim::Typed));
        assert!(matches!(typed.claim("n"), Claim::Held(_)));
    }
}
