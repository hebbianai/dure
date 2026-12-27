//! The Chat agents a usage limit stopped, with when that limit resets, for
//! the card a phone draws of the stop (#4588).
//!
//! The time is the one the phone's alert and `dure ls` say of the stop
//! (`limit_stop.rs`). Only a conversation the activity feed already found
//! stopped at a limit is read, and nothing here asks a provider.

use std::collections::HashMap;

use dure_app::{AgentIdV1, AgentTimelinePageV1};
use dure_phone_hub::row_state::chat_count;

use crate::ServiceState;
use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationActivity, ConversationAttention, chat_runtime, read_tail,
};
use crate::agent_recovery::AgentLimitReachedV1;
use crate::limit_stop::{chat_reading, is_limit};
use crate::provider_login_observation::LaunchLimit;

/// Each Chat agent whose last turn stopped at a limit that still holds it at
/// `now_ms`, where something says until when. One that can't be read now is
/// left out.
pub(crate) async fn reached(state: &ServiceState, now_ms: i64) -> Vec<AgentLimitReachedV1> {
    let mut limits = Vec::new();
    for agent_id in state.agent_conversation_runtimes.stopped_at_limit() {
        limits.extend(limit_of(state, &agent_id, now_ms).await);
    }
    limits
}

/// [`reached`] by Agent id, as the phone's hub serves its rows.
pub(crate) async fn resets(state: &ServiceState, now_ms: i64) -> HashMap<String, u64> {
    reached(state, now_ms)
        .await
        .into_iter()
        .filter_map(|limit| {
            let resets_at_ms = u64::try_from(limit.resets_at_ms).ok()?;
            Some((limit.agent_id.as_str().to_owned(), resets_at_ms))
        })
        .collect()
}

async fn limit_of(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    now_ms: i64,
) -> Option<AgentLimitReachedV1> {
    let runtime = chat_runtime(&state.store, agent_id).await.ok()??;
    let rests = runtime.rests_at_limit();
    let binding = match runtime {
        ChatRuntime::Running(binding) => binding,
        ChatRuntime::Dormant { binding, .. } if rests => binding,
        _ => return None,
    };
    let page = read_tail(&state.store, &binding, 1).await.ok()??;
    if !stopped_at_limit(&page) {
        return None;
    }
    let reading = chat_reading(state, &page, now_ms).await.ok()??;
    Some(AgentLimitReachedV1 {
        agent_id: agent_id.clone(),
        terminal_epoch: chat_count(
            page.binding.interaction_session_id.as_str(),
            page.binding.timeline_epoch.as_str(),
        ),
        attention_id: page.latest_failure.as_ref()?.item_id.as_str().to_owned(),
        resets_at_ms: reading.stop.resets_at_ms.filter(|at| *at > now_ms)?,
        models: reading.window.and_then(LaunchLimit::models),
    })
}

/// Whether the conversation stands still on a turn a limit stopped: nothing
/// runs, waits to run or asks the person since.
pub(crate) fn stopped_at_limit(page: &AgentTimelinePageV1) -> bool {
    ConversationActivity::from_page(page).attention == ConversationAttention::Error
        && page
            .latest_failure
            .as_ref()
            .is_some_and(|failure| is_limit(failure.reason))
}
