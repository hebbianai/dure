//! A turn of its own ([`super::Hearing::NextTurn`]): what is never sent on top of a
//! running turn, an open question or a turn that stopped at its account
//! (#3508). Until the agent is at rest its sender keeps the Message
//! ([`RECIPIENT_BUSY`]) and hands it on again later.
//!
//! A conversation's queue is no place to wait in: it hands its oldest input
//! to a running turn that can take it. So the input starts its turn itself,
//! only while the conversation is at rest, and the store refuses that start
//! once a turn runs or earlier input waits. It is queued only where nothing
//! runs the conversation, as after hibernation: the queue starts that
//! runtime, and the turn with it.
//!
//! A terminal has no such start. Its Host says how the agent stands just
//! before the Message is handed on, and types it at the agent's next step.

use dure_app::{
    AgentInteractionBindingV1, AgentSpawnParentV1, AgentStartTurnIntentV1, AgentTimelinePageV1,
    WorkflowSessionGenerationV1,
};

use super::{RECIPIENT_BUSY, RECIPIENT_UNAVAILABLE, inspect};
use crate::agent_conversation_api::{AgentConversationApiErrorV1, InputState};
use crate::agent_conversation_outcome::{ConversationActivity, read_tail};
use crate::{BackendDispatchError, ServiceState};

/// Refuses while the terminal agent can't start a turn of its own: it works,
/// waits on its person, or is stopped at its account. An agent at rest takes
/// the Message, and so does one whose Host can't say how it stands, as it
/// takes any other.
pub(super) async fn admits(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<(), BackendDispatchError> {
    let session = AgentSpawnParentV1 {
        session_id: session.session_id.clone(),
        workspace_id: session.workspace_id.clone(),
    };
    let observed = inspect(state, &session).await?;
    let stopped_at_account = observed.is_signed_out()
        || observed
            .settled_turn_failure()
            .is_some_and(|failure| failure.account_recovery_cause().is_some());
    if !observed.is_agent_at_rest()
        && (observed.is_agent_working() || observed.awaits_person() || stopped_at_account)
    {
        return Err(RECIPIENT_BUSY.into());
    }
    Ok(())
}

/// Starts `intent` as a turn of its own in the conversation, or queues it for
/// a runtime that has to start first. What the conversation keeps under the
/// input's ID decides where it stands, so handing it on again starts nothing
/// twice.
pub(super) async fn start(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> Result<(), BackendDispatchError> {
    let conversations = &state.agent_conversations;
    let refused = |error: AgentConversationApiErrorV1| BackendDispatchError::from(error.code());
    let kept =
        || conversations.input_state(&intent.interaction_session_id, &intent.client_message_id);
    if kept().await.map_err(refused)? != InputState::Undelivered {
        return Ok(());
    }
    let page = read_tail(&state.store, binding, 1)
        .await
        .map_err(|_| BackendDispatchError::from(RECIPIENT_UNAVAILABLE))?
        .ok_or(RECIPIENT_UNAVAILABLE)?;
    if !at_rest(&page) {
        return Err(RECIPIENT_BUSY.into());
    }
    let started = conversations.start_turn_intent(intent, None).await;
    // What the conversation keeps decides, whatever the start answered: a
    // turn its provider refused is kept too, and is not started again.
    if kept().await.map_err(refused)? != InputState::Undelivered {
        return Ok(());
    }
    match started {
        // Nothing runs the conversation: the queue starts its runtime.
        Err(AgentConversationApiErrorV1::RuntimeUnavailable) => conversations
            .queue_input(
                intent,
                dure_app::AgentQueuedInputRouteV1::Backend(notice),
                None,
            )
            .await
            .map_err(refused),
        // A turn started, or input was queued, since the look above, or the
        // provider's process has ended and its commands have not left yet.
        Err(AgentConversationApiErrorV1::Conflict) => Err(RECIPIENT_BUSY.into()),
        Err(error) => Err(refused(error)),
        // A start that answered and left nothing: its sender asks again.
        Ok(_) => Err(RECIPIENT_UNAVAILABLE.into()),
    }
}

/// Whether the conversation can start a turn of its own: nothing runs, waits
/// or is asked in it, and its last turn did not stop at its account, a usage
/// limit or a sign-in, where the next one would only stop again.
fn at_rest(page: &AgentTimelinePageV1) -> bool {
    let stopped_at_account = page
        .latest_failure
        .as_ref()
        .is_some_and(|failure| failure.reason.account_recovery_cause().is_some());
    ConversationActivity::from_page(page).quiescent && !stopped_at_account
}
