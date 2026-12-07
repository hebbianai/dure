//! Whether Dure moved a conversation to the account it launches on.
//!
//! A provider can record the account a conversation began on and keep asking
//! about any other one (Claude Code does, and continuing the conversation does
//! not change its record). So the move matters to every later launch of that
//! conversation, not only to the transition that made it.

use dure_app::{
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionStore, AgentSpawnJournalStore,
    DomainStoreErrorV1,
};

use super::ServiceState;

/// This transition or an earlier one changed the account of the conversation
/// it resumes, or the Agent was started on it with a chosen account. A
/// conversation the Agent began later belongs to the account it ran on then.
pub(crate) async fn conversation_moved(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    let conversation = &intent.provider_conversation_ref;
    if conversation.as_option().is_none() {
        return Ok(false);
    }
    let mut launch = intent.clone();
    while !launch.moves_account() {
        let Some(selected_by) = &launch.source.selected_by_operation_id else {
            // The Agent's first runtime: how it was started decides.
            let started = state
                .store
                .agent_spawn_receipt_by_agent_id(&intent.source.agent_id)
                .await?
                .map(|receipt| receipt.plan.request);
            return Ok(started.is_some_and(|request| {
                &request.provider_conversation_ref == conversation
                    && request.resumes_on_chosen_account()
            }));
        };
        let earlier = state.store.agent_runtime_transition(selected_by).await?;
        match earlier.map(|earlier| earlier.intent) {
            Some(earlier) if &earlier.provider_conversation_ref == conversation => launch = earlier,
            _ => return Ok(false),
        }
    }
    Ok(true)
}
