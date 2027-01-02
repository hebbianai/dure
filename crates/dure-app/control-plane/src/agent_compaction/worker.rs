//! Bind live conversations and drain coalesced changes independently per agent.
use super::*;

/// A Run was discovered, its conversation changed or its file grew.
pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    use futures_util::{StreamExt, stream::FuturesUnordered};
    use tokio::sync::broadcast::error::RecvError;
    let mut notifications = state.agent_conversations.state_notifications();
    let pending = &state.compactions.pending;
    let accepted = pending.clone();
    state
        .agent_conversations
        .service()
        .on_accepted_input(move |id| accepted.changed(id));
    state.wait_for_mutation_authority().await;
    queue_wait::seed(&state).await;
    state.compactions.restore_actions(&state).await;
    let mut after = None;
    while let Ok(page) = state
        .store
        .agent_runtime_idle_candidates(after.as_ref())
        .await
    {
        for agent in &page {
            pending.mark(agent, Change::Bind);
        }
        if page.len() < 64 {
            break;
        }
        after = page.last().cloned();
    }

    // A notification can need a store connection while the running jobs
    // hold every one. Keep polling those jobs throughout the lookup.
    let follow = async {
        loop {
            match notifications.recv().await {
                Ok(event) => {
                    if let Ok(Some(binding)) = state
                        .agent_conversations
                        .binding(&event.interaction_session_id)
                        .await
                    {
                        state.compactions.queue_changed(&binding.agent_id);
                        pending.retry_queue(Some(&binding.agent_id));
                    }
                }
                Err(RecvError::Lagged(_)) => queue_wait::seed(&state).await,
                Err(RecvError::Closed) => return,
            }
        }
    };
    tokio::pin!(follow);

    // At most one job and one coalesced mark per Agent. A Host can take
    // seconds to answer. Other Agents and the person's view stay free.
    let binding = tokio::sync::Semaphore::new(8);
    let mut jobs = FuturesUnordered::new();
    let mut active = std::collections::BTreeSet::new();
    loop {
        tokio::select! {
            () = &mut follow => return,
            () = state.compactions.queue_deadline() => {},
            () = pending.ready.notified() => {},
            Some(id) = jobs.next(), if !jobs.is_empty() => { active.remove(&id); }
        }
        state.wait_for_mutation_authority().await;
        let mut changes = pending
            .agents
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        changes.retain(|id, change| {
            if !active.insert(id.clone()) {
                return true;
            }
            jobs.push(process(&state, id.clone(), *change, &binding));
            false
        });
    }
}

pub(super) async fn process(
    state: &ServiceState,
    id: AgentIdV1,
    change: Change,
    binding: &tokio::sync::Semaphore,
) -> AgentIdV1 {
    if change != Change::Append
        && let Ok(now) = now_ms()
    {
        Box::pin(queue_wait::check(state, &id, now)).await;
    }
    if change == Change::Queue {
        return id;
    }
    if change != Change::Append
        && state
            .compactions
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
        && let Err(error) = Box::pin(handover::advance(state, &id)).await
    {
        tracing::warn!(agent_id=%id, code=%error.code, "context action will retry at rest");
    }
    let permit;
    let slot = if change >= Change::Bind {
        // Loading a Chat's input counts can read hours of history. Let
        // reconnecting clients read their lists before locking the track.
        permit = Some(state.store.background_history_slot(binding).await);
        bound(state, &id, true, change == Change::Ended).await
    } else {
        permit = None;
        state.compactions.existing(&id)
    };
    let Some(slot) = slot else {
        if change == Change::Ended {
            state.agent_runtime_changes.announce(&id);
        }
        return id;
    };
    let Ok(now) = now_ms() else {
        return id;
    };
    let mut track = slot.lock().await;
    let changed = track
        .update(state, &id, now, change != Change::Append)
        .await;
    let compaction_stop = if track.live {
        let reader = track.reader.lock().unwrap_or_else(PoisonError::into_inner);
        reader
            .stops
            .iter()
            .map(|stop| stop.end)
            .filter(|end| *end <= now && now.saturating_sub(*end) <= 30 * 60_000)
            .max()
            .map(|stop_end| (track.conversation.clone(), stop_end))
    } else {
        None
    };
    drop(permit);
    if changed || change == Change::Ended {
        state.agent_runtime_changes.announce(&id);
    }
    let report = track.live && (changed || change != Change::Append);
    drop(track);
    if let Some((conversation, stop_end)) = compaction_stop {
        crate::commitments::remind_after_compaction(state, &id, &conversation, stop_end, now).await;
    }
    if report
        && report_current(
            state,
            &id,
            &slot,
            now,
            matches!(change, Change::Retry | Change::State),
        )
        .await
    {
        state.agent_runtime_changes.announce(&id);
    }
    id
}

/// Allocate only after observing an actual conversation. A transition or
/// an unreadable binding may still lead back to this same conversation.
pub(super) async fn bound(
    state: &ServiceState,
    id: &AgentIdV1,
    live_only: bool,
    ended: bool,
) -> Option<Arc<AsyncMutex<Track>>> {
    let (observed, _) = crate::agent_runtime_projection::read_unwaited(state, id)
        .await
        .ok()?;
    if observed.is_removed() {
        state
            .compactions
            .tracks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        state.compactions.pending.load.forget(id);
        state.compactions.forget_queue(id);
        state
            .compactions
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        return None;
    }
    let Some(current) = agent_turn_model::current(state, observed).await else {
        if let Some(slot) = state.compactions.existing(id) {
            let mut track = slot.lock().await;
            track.live = false;
            track.unfollow();
        }
        return None;
    };
    let slot = state.compactions.track(id);
    let mut track = slot.lock().await;
    if ended {
        track.follow = None;
    }
    let found = track.bind(state, id, current, live_only).await;
    drop(track);
    found.then_some(slot)
}
