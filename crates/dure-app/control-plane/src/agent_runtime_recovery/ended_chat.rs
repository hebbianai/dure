//! What a backend start does with a Chat whose process ended while no backend
//! ran: it is restored only if work waits for it (#3248).
use dure_app::{AgentInteractionBindingV1, AgentRuntimeSelectionV1};
use tokio::time::Instant;

use crate::agent_conversation::continuation::cut_turn::cut_to_tell;
use crate::agent_conversation_outcome::{
    ConversationOutcome, LEFT_ENDED, OUTCOME_TAIL_ROWS, read_tail,
};
use crate::agent_recovery::owns_unfinished_attempt;
use crate::agent_runtime_transition_apply::source_background_work::pending_scheduled_prompts;
use crate::chat_host_move::close_ended_session;
use crate::structured_provider_runtime::{SourceDriver, StructuredProviderRuntime};
use crate::{ServiceState, now_ms};

/// Leaves an ended Chat that nothing waits for ended, and says so in its
/// conversation. False when it is to be attached: it still runs, work waits
/// for it, or its end is not proven. An error is for recovery to try again:
/// nothing waits for the Chat meanwhile, and what comes to wait attaches it.
/// For a caller that holds the Agent's operation lock.
pub(super) async fn stays_ended(
    state: &ServiceState,
    runtime: &dyn StructuredProviderRuntime,
    selection: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, ()> {
    let ended = matches!(
        runtime.source_driver(binding).await,
        Ok(SourceDriver::Ended)
    );
    if !ended || work_waits(state, selection, binding).await? {
        return Ok(false);
    }
    // The provider's own stop first commits what the ended process still
    // said, its exit among it. A row written before that would take its place.
    runtime.stop_current(binding).await.map_err(|_| ())?;
    close_ended_session(state, &binding.agent_id, LEFT_ENDED)
        .await
        .map_err(|_| ())?;
    Ok(true)
}

/// Whether anything would continue the conversation once it runs: what its
/// timeline holds (a turn, queued input, an open question or an active goal),
/// an input the conversation loop asked for, a cut-off turn it is still to be
/// told of, a failed turn account recovery is to continue, or a prompt the conversation scheduled for itself, which
/// only its own process can run (#2576).
async fn work_waits(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, ()> {
    let agent_id = &binding.agent_id;
    if state
        .stable_runtime_requests
        .answers(agent_id, Instant::now())
    {
        return Ok(true);
    }
    let page = read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let outcome = ConversationOutcome::from_page(&page);
    if !outcome.activity.quiescent {
        return Ok(true);
    }
    // Account recovery does not restart a Chat whose exit is recorded: its
    // failed turn waits for the next start.
    if outcome.provider_exit.is_none()
        && owns_unfinished_attempt(state, agent_id)
            .await
            .map_err(|_| ())?
    {
        return Ok(true);
    }
    let now = now_ms().map_err(|_| ())?;
    if cut_to_tell(&state.store, binding, now)
        .await
        .map_err(|_| ())?
        .is_some()
    {
        return Ok(true);
    }
    let Some(conversation) = binding.provider_conversation_ref.as_deref() else {
        return Ok(false);
    };
    Ok(pending_scheduled_prompts(state, selection, conversation)
        .await
        .is_some_and(|prompts| !prompts.is_empty()))
}
