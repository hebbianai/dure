//! A Chat that stays open after an update keeps running where the older
//! build started it, with that build's code: a Claude Chat on the Claude SDK
//! Host of the older backend (#2553). Once such a Chat has been quiet for five
//! minutes, this moves it to this build: a hibernation and a wake at once,
//! through the same fenced steps as by hand, one Chat at a time. The move
//! writes no row, so the conversation reads as it did and nothing says it
//! stopped. A Chat that answers, waits for an answer or runs background work
//! is left where it is and asked again a minute later.

use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore,
};
use sha2::{Digest, Sha256};

use crate::agent_conversation_outcome::{ConversationActivity, read_tail};
use crate::agent_runtime_transition_apply::deferred::idle::lock_stable_source;
use crate::agent_runtime_transition_apply::deferred::{
    HibernateBodyV1, WakeBodyV1, hibernate, wake,
};
use crate::structured_provider_runtime::StructuredProviderRuntime;
use crate::{ServiceState, now_ms};

const SCAN_INTERVAL: Duration = Duration::from_secs(60);

/// How long a Chat is quiet before it moves: a pause in its work, not a
/// moment between two of its steps.
const QUIET_FOR_MS: i64 = 5 * 60 * 1_000;

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut timer = tokio::time::interval(SCAN_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        for provider in state.structured_runtimes.providers() {
            let Some(runtime) = state.structured_runtimes.resolve(&provider) else {
                continue;
            };
            let Ok(conversations) = runtime.conversations_on_older_hosts().await else {
                continue;
            };
            for binding in conversations {
                match move_if_quiet(&state, runtime.as_ref(), &binding).await {
                    Ok(_) => {}
                    // A Chat that became busy since it was read stays.
                    Err(code) if code.contains("busy") => {}
                    Err(code) => eprintln!(
                        "dure-control-plane: Chat {} stays where the older build started it: {code}",
                        binding.interaction_session_id.as_str(),
                    ),
                }
            }
        }
    }
}

/// Moves the Chat of `binding` to this build if it has been quiet for
/// [`QUIET_FOR_MS`]. True when it moved.
pub(crate) async fn move_if_quiet(
    state: &ServiceState,
    runtime: &dyn StructuredProviderRuntime,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, String> {
    let (selection, page) = {
        let (_guard, selection, authority) = lock_stable_source(state, &binding.agent_id).await?;
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current } = *authority
        else {
            return Ok(false);
        };
        if !current.same_runtime_authority(binding) {
            return Ok(false);
        }
        let page = read_tail(&state.store, &current, 1)
            .await
            .map_err(|_| "chat_move_conversation_unavailable".to_owned())?
            .ok_or_else(|| "chat_move_conversation_changed".to_owned())?;
        (selection, page)
    };
    let activity = ConversationActivity::from_page(&page);
    let now = now_ms().map_err(|_| "chat_move_clock_unavailable".to_owned())?;
    let quiet_since = activity.last_activity_ms.max(selection.updated_at_ms);
    if !activity.quiescent
        || binding.provider_conversation_ref.is_none()
        || now.saturating_sub(quiet_since) < QUIET_FOR_MS
    {
        return Ok(false);
    }
    runtime.mark_moving(binding, true);
    let moved = move_now(state, &selection, binding).await;
    runtime.mark_moving(binding, false);
    moved.map(|()| true)
}

/// Hibernates the Chat and wakes it at once. A Chat whose wake fails stays
/// hibernated, and the next message to it wakes it, as one hibernated by
/// hand.
async fn move_now(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Result<(), String> {
    let attempt = move_attempt(binding);
    hibernate(
        state,
        &attempt,
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
            expected_source_revision: selection.revision,
            expected_idle: None,
        },
    )
    .await
    .map_err(|error| error.code)?;
    let transition = state
        .store
        .active_agent_runtime_transition(&binding.agent_id)
        .await
        .map_err(|_| "chat_move_transition_unavailable".to_owned())?
        .filter(|transition| transition.is_dormant())
        .ok_or_else(|| "chat_move_not_hibernated".to_owned())?;
    wake(
        state,
        &attempt,
        WakeBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            expected_provider_conversation_ref: binding.provider_conversation_ref.clone(),
        },
    )
    .await
    .map(|_| ())
    .map_err(|error| error.code)
}

/// One move per runtime: a lost response never moves the Chat twice.
fn move_attempt(binding: &AgentInteractionBindingV1) -> String {
    let mut digest = Sha256::new();
    for field in [
        b"dure-chat-host-move/v1".as_slice(),
        binding.interaction_session_id.as_str().as_bytes(),
        binding.runtime.runtime_generation.as_bytes(),
        binding.runtime.provider_epoch.as_bytes(),
    ] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    format!("chat-host-move-{:x}", digest.finalize())
}
