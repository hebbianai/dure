//! A Chat that stays open after an update keeps running where the older
//! build started it, with that build's code: a Claude Chat on the Claude SDK
//! Host of the older backend (#2553). Once such a Chat has been quiet for five
//! minutes, this moves it to this build with the one guarded restart an
//! update's restart uses (`agent_runtime.hibernate` with `wakeAfterStop`,
//! #2694), one Chat at a time. The store grants the wake in the write that
//! records the stop, so a backend that ends in between leaves the rest to the
//! next backend's recovery. The move writes no row, so the conversation reads
//! as it did and nothing says it stopped. It holds the Agent's operation lock
//! from its check to the restart's end, so no other operation sees the Chat in
//! between. A Chat that answers, waits for an answer or runs background work
//! is left where it is, and so is one whose folder is gone, since it can't
//! start there (#2639), and one with a wakeup pending, which Claude Code drops
//! as it resumes a conversation: it moves once the wakeup has fired. One the
//! Host refuses, whose folder is gone, or whose move fails, is asked again
//! after 30 minutes, 1 hour, 2 hours, then every 4 hours, as the idle
//! schedule asks again. Once no older build's Host is left, the loop ends:
//! they all started before this backend, so none comes back.
//!
//! A Chat that stopped and does not start on this build reads as stopped, as
//! any Chat that stopped: the row the move withheld is written after all,
//! with the reason, and recovery goes on starting it as for any restart. A
//! move the backend's end cut off between the stop and the start leaves that
//! to the next backend, which writes the row as it starts
//! ([`settle_interrupted_moves`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionBindingV1,
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineItemIdV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMutationV1, AgentTimelineStore,
    MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use sha2::{Digest, Sha256};

use crate::agent_conversation_outcome::{ConversationActivity, read_tail};
use crate::agent_runtime_transition_apply::deferred::idle::{
    lock_stable_source, scheduled_backoff_ms,
};
use crate::agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate_locked};
use crate::agent_runtime_transition_apply::source_background_work::dropped_wakeup;
use crate::structured_provider_runtime::StructuredProviderRuntime;
use crate::{ServiceState, now_ms};

const SCAN_INTERVAL: Duration = Duration::from_secs(60);

/// How long a Chat is quiet before it moves: a pause in its work, not a
/// moment between two of its steps.
const QUIET_FOR_MS: i64 = 5 * 60 * 1_000;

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
        let hosts_left = scan(&state, &mut backoff).await;
        if settled && !hosts_left {
            return;
        }
    }
}

/// One look at the Chats an older build's Host runs, moving each that is
/// quiet. One at a time: each move is done, or has failed, before the next
/// begins. False once no older build's Host is left.
pub(crate) async fn scan(state: &ServiceState, backoff: &mut Backoff) -> bool {
    let Some(conversations) = state
        .structured_runtimes
        .conversations_on_older_hosts()
        .await
    else {
        return false;
    };
    for binding in conversations {
        let Some(runtime) = state.structured_runtimes.resolve(&binding.provider_id) else {
            continue;
        };
        let Ok(now) = now_ms() else { break };
        if !backoff.due(&binding.agent_id, now) {
            continue;
        }
        match move_if_quiet(state, runtime.as_ref(), &binding).await {
            Ok(true) => backoff.clear(&binding.agent_id),
            Ok(false) => {}
            Err(code) => {
                backoff.refused(&binding.agent_id, now);
                // The Host refusing a busy Chat is expected.
                if !code.contains("busy") && !code.contains("retained") {
                    crate::backend_log::record(crate::backend_log::event::chat_host_move_failed(
                        crate::backend_log::event::ConversationId::of(
                            &binding.interaction_session_id,
                        ),
                    ));
                }
            }
        }
    }
    true
}

/// When each refused or failed Chat is asked again, in memory only.
#[derive(Default)]
pub(crate) struct Backoff(BTreeMap<AgentIdV1, (u32, i64)>);

impl Backoff {
    fn due(&self, agent_id: &AgentIdV1, now_ms: i64) -> bool {
        self.0.get(agent_id).is_none_or(|(_, due)| now_ms >= *due)
    }

    fn refused(&mut self, agent_id: &AgentIdV1, now_ms: i64) {
        let refusals = self.0.get(agent_id).map_or(0, |(refusals, _)| *refusals) + 1;
        let due = now_ms.saturating_add(scheduled_backoff_ms(refusals));
        self.0.insert(agent_id.clone(), (refusals, due));
    }

    fn clear(&mut self, agent_id: &AgentIdV1) {
        self.0.remove(agent_id);
    }
}

/// The move's mark on a Query, for as long as the move runs, whatever ends
/// it.
struct MoveMark<'a> {
    runtime: &'a dyn StructuredProviderRuntime,
    binding: &'a AgentInteractionBindingV1,
}

impl<'a> MoveMark<'a> {
    fn new(
        runtime: &'a dyn StructuredProviderRuntime,
        binding: &'a AgentInteractionBindingV1,
    ) -> Self {
        runtime.mark_moving(binding, true);
        Self { runtime, binding }
    }
}

impl Drop for MoveMark<'_> {
    fn drop(&mut self) {
        self.runtime.mark_moving(self.binding, false);
    }
}

/// Moves the Chat of `binding` to this build if it has been quiet for
/// [`QUIET_FOR_MS`]. True when it moved.
pub(crate) async fn move_if_quiet(
    state: &ServiceState,
    runtime: &dyn StructuredProviderRuntime,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, String> {
    let (_guard, selection, authority) = lock_stable_source(state, &binding.agent_id).await?;
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current } = *authority else {
        return Ok(false);
    };
    if !current.same_runtime_authority(binding) {
        return Ok(false);
    }
    let page = read_tail(&state.store, &current, 1)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "agent_conversation_conflict".to_owned())?;
    let activity = ConversationActivity::from_page(&page);
    let now = now_ms().map_err(|error| error.to_string())?;
    let quiet_since = activity.last_activity_ms.max(selection.updated_at_ms);
    let Some(conversation) = binding.provider_conversation_ref.as_deref() else {
        return Ok(false);
    };
    if !activity.quiescent || now.saturating_sub(quiet_since) < QUIET_FOR_MS {
        return Ok(false);
    }
    // A Chat whose folder is gone or out of reach can't start there.
    if let Err(error) =
        crate::agent_runtime_transition_apply::runtime_workspace(state, &selection).await
    {
        return Err(error.message().to_owned());
    }
    // Claude Code drops a pending wakeup as it resumes a conversation, and a
    // Chat can't be told to set it again without a turn nobody asked for. So
    // it stays until the wakeup has fired; its records say when that was.
    // Its cron jobs come back with it.
    let as_of = u64::try_from(now).unwrap_or_default();
    if dropped_wakeup(state, &selection, conversation, as_of)
        .await
        .is_some()
    {
        return Ok(false);
    }
    let attempt = move_attempt(binding, now);
    let moved = {
        let _mark = MoveMark::new(runtime, binding);
        restart_locked(state, &selection, binding, &attempt).await
    };
    // A Chat that stopped and did not start again reads as stopped, with the
    // reason. One whose stop was refused, or did not happen, still runs where
    // it was, or its stop is retried, and its end writes its own row.
    if let Err(code) = &moved
        && stopped_unstarted(state, &binding.agent_id).await
    {
        let closed = close_withheld_session(
            state,
            &binding.agent_id,
            &format!("chat_move_failed:{code}"),
        )
        .await;
        report_unclosed(&binding.agent_id, closed);
    }
    moved.map(|()| true)
}

/// Writes, as the backend starts, the row a move withheld when the backend
/// before it ended between the move's stop and its start: the Chat then
/// reads as stopped until recovery starts it again. Under each Agent's
/// operation lock, so a start recovery made first is seen. A restart whose
/// stop wrote its own row is passed over.
pub(crate) async fn settle_interrupted_moves(state: &ServiceState) -> Result<(), String> {
    let agents = state
        .store
        .agent_runtime_incomplete_recovery_candidates()
        .await
        .map_err(|error| error.to_string())?;
    for agent_id in agents {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        if !stopped_unstarted(state, &agent_id).await {
            continue;
        }
        let closed = close_withheld_session(state, &agent_id, "chat_move_interrupted").await;
        report_unclosed(&agent_id, closed);
    }
    Ok(())
}

fn report_unclosed(agent_id: &AgentIdV1, closed: Result<bool, String>) {
    if closed.is_err() {
        crate::backend_log::record(crate::backend_log::event::chat_move_session_unclosed(
            crate::backend_log::event::AgentId::of(agent_id),
        ));
    }
}

/// Whether the Agent's Chat stopped and nothing started in its place: a
/// restart stopped its structured source and has not started the target,
/// whether it is still to, needs repair, or waits for a message. Not while
/// the stop is unconfirmed: its Query may still run, and write.
async fn stopped_unstarted(state: &ServiceState, agent_id: &AgentIdV1) -> bool {
    matches!(
        state.store.active_agent_runtime_transition(agent_id).await,
        Ok(Some(transition)) if matches!(
            transition.state,
            AgentRuntimeTransitionStateV1::SourceStopped
                | AgentRuntimeTransitionStateV1::RepairRequired
        ) && matches!(
            transition.intent.source_authority,
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
        )
    )
}

/// The move: the guarded restart that stops the Chat where it runs and starts
/// the same conversation on this build, with its end's row withheld, for a
/// caller that holds the Agent's operation lock. The Host's idle-only stop
/// refuses a Query that became busy.
async fn restart_locked(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
    attempt: &str,
) -> Result<(), String> {
    hibernate_locked(
        state,
        attempt,
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
            expected_source_revision: selection.revision,
            expected_idle: None,
            wake_after_stop: true,
            scheduled_work_holds: false,
            stop_background_work: false,
        },
    )
    .await
    .map(|_| ())
    .map_err(|error| error.code)
}

/// Writes the row a move withheld, for a caller that saw the Agent's Chat
/// stopped with nothing started in its place: the conversation then reads as
/// stopped, with `reason`, as any Chat that stopped (#2553). It goes on the
/// conversation's current runtime, also when a failed start left a new one,
/// which stopped too. Nothing is written while the newest session row already
/// says it ended; a page with none reads as running, as a long Chat's does.
/// The stop's own replay is committed by then: its Query was retired before
/// its source counted as stopped, so nothing else takes the row's place in
/// its numbering. True when it wrote the row.
async fn close_withheld_session(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    reason: &str,
) -> Result<bool, String> {
    let Some(binding) = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(false);
    };
    let page = read_tail(&state.store, &binding, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "agent_conversation_conflict".to_owned())?;
    let ended = page.rows.iter().rev().find_map(|row| match row.item.body {
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionReady,
            ..
        } => Some(false),
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            ..
        } => Some(true),
        _ => None,
    });
    if ended == Some(true) {
        return Ok(false);
    }
    let service = &state.agent_conversations;
    let cursor = service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .map_err(|error| error.to_string())?;
    let at = now_ms().map_err(|error| error.to_string())?;
    let item_id = AgentTimelineItemIdV1::new(format!(
        "query-exited-{}",
        move_attempt(&binding, cursor.committed_through_sequence)
    ))
    .map_err(|error| error.to_string())?;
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
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// One attempt per try: a lost response never moves the Chat twice, and a
/// try the Host refused never stands in for the next.
fn move_attempt(binding: &AgentInteractionBindingV1, tried_at: i64) -> String {
    let mut digest = Sha256::new();
    for field in [
        b"dure-chat-host-move/v2".as_slice(),
        binding.interaction_session_id.as_str().as_bytes(),
        binding.runtime.runtime_generation.as_bytes(),
        binding.runtime.provider_epoch.as_bytes(),
        &tried_at.to_be_bytes(),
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

    #[test]
    fn unclosed_chat_move_records_agent_id_without_error_text() {
        let _ = crate::backend_log::take_recorded();
        let agent = AgentIdV1::new("agent-0123456789abcdef0123456789abcdef").unwrap();
        report_unclosed(&agent, Err("sk-secret-token /home/jane".into()));
        let events = crate::backend_log::take_recorded();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "chat_move_session_unclosed");
        assert_eq!(
            events[0].field("agent"),
            Some(&serde_json::json!(agent.as_str()))
        );
    }
}
