//! A Chat that stays open after an update keeps running where the older
//! build started it, with that build's code: a Claude Chat on the Claude SDK
//! Host of the older backend (#2553). Once such a Chat has been quiet for five
//! minutes, this moves it to this build: a hibernation and a wake at once,
//! through the same fenced steps as by hand, one Chat at a time. The move
//! writes no row, so the conversation reads as it did and nothing says it
//! stopped. A Chat that answers, waits for an answer or runs background work
//! is left where it is. One the Host refuses, or whose move fails, is asked
//! again after 30 minutes, 1 hour, 2 hours, then every 4 hours.
//!
//! A Chat that does not wake on this build reads as stopped, as any Chat that
//! stopped: the row the move withheld is written after all, with the reason,
//! and its next message wakes it. So is one whose backend ended between the
//! hibernation and the wake: the next backend finds it as it starts
//! ([`settle_interrupted_moves`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionBindingV1,
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionStore, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMutationV1, AgentTimelineStore, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use sha2::{Digest, Sha256};

use crate::agent_conversation_outcome::{ConversationActivity, ConversationOutcome, read_tail};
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

/// The wait before a refused or failed Chat is asked again.
const BACKOFF_MS: i64 = 30 * 60 * 1_000;

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut timer = tokio::time::interval(SCAN_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut backoff = Backoff::default();
    let mut settled = false;
    loop {
        timer.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        if !settled {
            settled = settle_interrupted_moves(&state).await.is_ok();
        }
        for provider in state.structured_runtimes.providers() {
            let Some(runtime) = state.structured_runtimes.resolve(&provider) else {
                continue;
            };
            let Ok(conversations) = runtime.conversations_on_older_hosts().await else {
                continue;
            };
            // One at a time: each move is done, or has failed, before the
            // next begins.
            for binding in conversations {
                let Ok(now) = now_ms() else { break };
                if !backoff.due(&binding.agent_id, now) {
                    continue;
                }
                match move_if_quiet(&state, runtime.as_ref(), &binding).await {
                    Ok(true) => backoff.clear(&binding.agent_id),
                    Ok(false) => {}
                    Err(code) => {
                        backoff.refused(&binding.agent_id, now);
                        // The Host refusing a busy Chat is expected.
                        if !code.contains("busy") {
                            eprintln!(
                                "dure-control-plane: Chat {} stays where the older build started it: {code}",
                                binding.interaction_session_id.as_str(),
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Closes the session of each hibernated Chat that still reads as running:
/// one a move hibernated, whose backend ended before the wake (#2553). Its
/// next message wakes it, as any hibernated Chat. A move that runs now is
/// left alone.
pub(crate) async fn settle_interrupted_moves(state: &ServiceState) -> Result<(), String> {
    const PAGE: usize = 128;
    let mut after = None;
    loop {
        let page = state
            .store
            .agent_interactions(after.as_ref(), PAGE)
            .await
            .map_err(|_| "chat_move_conversations_unavailable".to_owned())?;
        for binding in &page {
            let Ok(Some(transition)) = state
                .store
                .active_agent_runtime_transition(&binding.agent_id)
                .await
            else {
                continue;
            };
            let Some(conversation) = transition.dormant_conversation() else {
                continue;
            };
            if state
                .structured_runtimes
                .resolve(&conversation.provider_id)
                .is_some_and(|runtime| runtime.is_moving(conversation))
            {
                continue;
            }
            let _ = close_withheld_session(state, conversation, "chat_move_interrupted").await;
        }
        if page.len() < PAGE {
            return Ok(());
        }
        after = page
            .last()
            .map(|binding| binding.interaction_session_id.clone());
    }
}

/// When each refused or failed Chat is asked again, in memory only.
#[derive(Default)]
struct Backoff(BTreeMap<AgentIdV1, (u32, i64)>);

impl Backoff {
    fn due(&self, agent_id: &AgentIdV1, now_ms: i64) -> bool {
        self.0.get(agent_id).is_none_or(|(_, due)| now_ms >= *due)
    }

    fn refused(&mut self, agent_id: &AgentIdV1, now_ms: i64) {
        let refusals = self.0.get(agent_id).map_or(0, |(refusals, _)| *refusals) + 1;
        let wait = BACKOFF_MS << (refusals.clamp(1, 4) - 1);
        self.0
            .insert(agent_id.clone(), (refusals, now_ms.saturating_add(wait)));
    }

    fn clear(&mut self, agent_id: &AgentIdV1) {
        self.0.remove(agent_id);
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
    let hibernated = hibernate_for_move(state, &selection, binding).await;
    let moved = match hibernated {
        Ok(()) => wake_after_move(state, binding).await,
        Err(code) => Err(code),
    };
    runtime.mark_moving(binding, false);
    // A Chat that stopped and did not wake reads as stopped, with the
    // reason. One the Host refused still runs where it was, and one that
    // something else woke runs on another runtime: both are left alone.
    if let Err(code) = &moved
        && !runs_on(state, binding).await
    {
        let _ = close_withheld_session(state, binding, &format!("chat_move_failed:{code}")).await;
    }
    moved.map(|()| true)
}

/// Whether the Chat of `binding` still runs on that exact runtime.
async fn runs_on(state: &ServiceState, binding: &AgentInteractionBindingV1) -> bool {
    matches!(
        crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id).await,
        Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { authority, .. })
            if matches!(
                &*authority,
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current }
                    if current.same_runtime_authority(binding)
            )
    )
}

/// The move's first half: the hibernation, with its end's row withheld.
pub(crate) async fn hibernate_for_move(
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
    .map(|_| ())
    .map_err(|error| error.code)
}

/// The move's second half: the wake, on this build. A Chat that something
/// else woke first, as a message does, has moved all the same.
pub(crate) async fn wake_after_move(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<(), String> {
    let attempt = move_attempt(binding);
    let Some(transition) = state
        .store
        .active_agent_runtime_transition(&binding.agent_id)
        .await
        .map_err(|_| "chat_move_transition_unavailable".to_owned())?
        .filter(|transition| transition.is_dormant())
    else {
        return woken_elsewhere(state, binding).await;
    };
    let woken = wake(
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
    .await;
    match woken {
        Ok(_) => Ok(()),
        Err(error) => woken_elsewhere(state, binding)
            .await
            .map_err(|_| error.code),
    }
}

/// Ok when the Chat runs again on another runtime than the one it moved
/// from: woken by the move, or by a message first.
async fn woken_elsewhere(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<(), String> {
    match crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id).await? {
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { authority, .. }
            if matches!(
                &*authority,
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current }
                    if !current.same_runtime_authority(binding)
            ) =>
        {
            Ok(())
        }
        _ => Err("chat_move_not_woken".to_owned()),
    }
}

/// Writes the row a move withheld, when the Chat of `binding` did not wake
/// on this build: the conversation then reads as stopped, with `reason`, as
/// any Chat that stopped, and its next message wakes it (#2553). Nothing is
/// written while its runtime is another, or while its newest session row
/// already says it ended. True when it wrote the row.
pub(crate) async fn close_withheld_session(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    reason: &str,
) -> Result<bool, String> {
    let page = read_tail(&state.store, binding, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1)
        .await
        .map_err(|_| "chat_move_conversation_unavailable".to_owned())?
        .ok_or_else(|| "chat_move_conversation_changed".to_owned())?;
    let reads_running = page.rows.iter().rev().find_map(|row| match row.item.body {
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionReady,
            ..
        } => Some(true),
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            ..
        } => Some(false),
        _ => None,
    });
    if !page.binding.same_runtime_authority(binding)
        || reads_running != Some(true)
        || ConversationOutcome::from_page(&page)
            .provider_exit
            .is_some()
    {
        return Ok(false);
    }
    let service = &state.agent_conversations;
    let cursor = service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .map_err(|_| "chat_move_cursor_unavailable".to_owned())?;
    let at = now_ms().map_err(|_| "chat_move_clock_unavailable".to_owned())?;
    let item_id = AgentTimelineItemIdV1::new(format!("query-exited-{}", move_attempt(binding)))
        .map_err(|_| "chat_move_row_invalid".to_owned())?;
    service
        .commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: cursor.committed_through_sequence + 1,
            },
            source_fingerprint: format!("chat-move-exit:{reason}"),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id,
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(serde_json::json!({ "reason": reason }).to_string()),
                    },
                    created_at_ms: at,
                },
            }],
            recorded_at_ms: at,
        })
        .await
        .map_err(|_| "chat_move_row_unwritten".to_owned())?;
    Ok(true)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused or failed Chat is asked again after 30 minutes, 1 hour,
    /// 2 hours, then every 4 hours, and at once after it moved.
    #[test]
    fn a_refused_chat_is_asked_again_later_each_time() {
        const HALF_HOUR: i64 = 30 * 60 * 1_000;
        let agent = AgentIdV1::new("moving-chat").unwrap();
        let mut backoff = Backoff::default();
        assert!(backoff.due(&agent, 0));
        let mut at = 0;
        for wait in [
            HALF_HOUR,
            2 * HALF_HOUR,
            4 * HALF_HOUR,
            8 * HALF_HOUR,
            8 * HALF_HOUR,
        ] {
            backoff.refused(&agent, at);
            assert!(!backoff.due(&agent, at + wait - 1));
            assert!(backoff.due(&agent, at + wait));
            at += wait;
        }
        backoff.clear(&agent);
        assert!(backoff.due(&agent, at));
    }
}
