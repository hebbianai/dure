//! Project the running load tracker and the one durable context action onto a phone.
use super::*;
use dure_app::AgentRuntimeTransitionStore;
use dure_app_sqlite::ContextStep as Step;
use dure_hub_protocol::{
    agent_chat::valid_action_id,
    agent_context::{AgentLoad, ContextOutcome as Outcome, ContextRequest, Handover, LongLine},
};
use dure_phone_hub::permission::PhonePermission;
use sha2::{Digest, Sha256};

const STORE: &str = "agent_queue_store_failed";
type Result<T> = std::result::Result<T, BackendDispatchError>;

// The operation lock serializes presses for an agent. Keep answers after a
// cancellation or a compact removes the row, across all phone connections.
// Refuse new keys at capacity instead of evicting a receipt a phone can retry.
pub(super) type Presses = Mutex<BTreeMap<String, (bool, Outcome)>>;

async fn line(
    state: &ServiceState,
    id: &AgentIdV1,
    hide: Option<&str>,
) -> Result<(Option<LongLine>, i64)> {
    let Some(slot) = bound(state, id, true, false).await else {
        return Ok((None, 0));
    };
    let mut track = slot.lock().await;
    let now = now_ms().map_err(|_| "backend_clock_invalid")?;
    if track.update(state, id, now, true).await {
        state.agent_runtime_changes.announce(id);
    }
    let e = &track.episode;
    let next = [e.long, e.often, e.messages]
        .into_iter()
        .filter(|at| *at > now)
        .min()
        .unwrap_or_default();
    if !track.live
        || e.line(now) != Some("long")
        || track.chat.as_ref().is_some_and(|b| {
            b.provider_id.as_str() != "claude" || b.provider_conversation_ref.is_none()
        })
        || state
            .store
            .agent_runs_in_cloud(id)
            .await
            .map_err(|_| STORE)?
    {
        return Ok((None, next));
    }
    let line = LongLine {
        episode: e.key.clone(),
        held_up_seconds: e.figure,
    };
    if let Some(key) = hide.filter(|key| *key == line.episode) {
        track.episode.hide(key);
        state.agent_runtime_changes.announce(id);
    }
    Ok((Some(line), next))
}

pub(crate) async fn reading(
    state: &ServiceState,
    id: &AgentIdV1,
) -> Result<(Option<AgentLoad>, i64)> {
    let (line, until) = line(state, id, None).await?;
    let row = state.store.context_action(id).await.map_err(|_| STORE)?;
    // Neither can start while messages still wait for their turn.
    let waiting = row.as_ref().is_some_and(|job| !job.messages.is_empty());
    let handover = row
        .filter(|job| job.step != Step::Draining)
        .map(|job| Handover {
            episode: handover::episode(&job),
            state: handover::phase(&job).into(),
            reason: match job.step {
                Step::Failed(reason) => Some(reason),
                _ => None,
            },
            compact: job.compact,
        });
    let offer = line.is_some() && handover.is_none() && !waiting;
    let recent =
        hand_off::recent(state, id, now_ms().map_err(|_| "backend_clock_invalid")?).await?;
    let until = recent.as_ref().map_or(
        until,
        |(_, _, end)| if until > 0 { until.min(*end) } else { *end },
    );
    let hand_off = recent.map(|(_, hand, _)| hand);
    let load = (line.is_some() || handover.is_some() || hand_off.is_some()).then_some(AgentLoad {
        hand_off,
        line,
        handover,
        can_handover: offer,
        can_compact: offer,
    });
    Ok((load, until))
}

pub(crate) async fn act(
    state: &ServiceState,
    id: &AgentIdV1,
    device: &str,
    request: ContextRequest,
    permission: &PhonePermission,
) -> Result<Outcome> {
    use ContextRequest::*;
    let _guard = state.agent_operations.acquire(id).await;
    if !state.is_mutation_authority() || !permission.holds() {
        return Ok(Outcome::Refused);
    }
    let current = state.store.context_action(id).await.map_err(|_| STORE)?;
    let compact = matches!(request, Compact { .. });
    let cancel = matches!(request, Cancel { .. });
    match request {
        Handover { action_id } | Compact { action_id } => {
            if !valid_action_id(&action_id) {
                return Ok(Outcome::Refused);
            }
            let hash = Sha256::digest(format!("{device}\0{id}\0{action_id}"));
            let press = format!("phone-{hash:x}");
            // Transition admission reserves "handover-" for a fresh start.
            let restart = format!("handover-{press}");
            let summary = format!("compact-{press}");
            let answers = || {
                state
                    .compactions
                    .presses
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
            };
            if let Some((kind, outcome)) = answers().get(&press) {
                return Ok(if *kind == compact {
                    *outcome
                } else {
                    Outcome::Refused
                });
            }
            // The same key also names the Chat turn and restart journal.
            // Even a replacement backend recognizes the agent's latest action,
            // also one that was cancelled or has ended.
            let latest = state
                .store
                .latest_context_key(id)
                .await
                .map_err(|_| STORE)?;
            if let Some(latest) = latest.filter(|key| *key == restart || *key == summary) {
                return Ok(if (latest == summary) == compact {
                    Outcome::Accepted
                } else {
                    Outcome::Refused
                });
            }
            if state
                .store
                .agent_runtime_transition_by_idempotency_key(&restart)
                .await
                .map_err(|_| STORE)?
                .is_some()
            {
                return Ok(if compact {
                    Outcome::Refused
                } else {
                    Outcome::Accepted
                });
            }
            if answers().len() >= 65536 {
                return Ok(Outcome::Busy);
            }
            let outcome = if current.is_some_and(|j| {
                !matches!(j.step, Step::Failed(_) | Step::Draining) || !j.messages.is_empty()
            }) {
                Outcome::Busy
            } else {
                let action = if compact { "compact" } else { "handover" };
                match handover::request_locked(
                    state,
                    id.clone(),
                    action.into(),
                    None,
                    Some(if compact { summary } else { restart }),
                )
                .await
                {
                    Ok(_) => Outcome::Accepted,
                    Err(error) if error.code == "agent_context_unsupported" => Outcome::Refused,
                    Err(error) => return Err(error),
                }
            };
            answers().insert(press, (compact, outcome));
            Ok(outcome)
        }
        Resend { episode } => {
            if !current.is_some_and(|j| {
                matches!(j.step, Step::Uncertain(_)) && handover::episode(&j) == episode
            }) {
                return Ok(Outcome::Stale);
            }
            handover::request_locked(state, id.clone(), "resend".into(), Some(episode), None)
                .await?;
            Ok(Outcome::Accepted)
        }
        Cancel { episode } | Dismiss { episode } => {
            if let Some(mut job) = current.filter(|j| handover::episode(j) == episode) {
                let allowed = if cancel {
                    job.step == Step::Waiting
                } else {
                    matches!(job.step, Step::Failed(_) | Step::Uncertain(_))
                };
                if allowed && handover::dismiss_locked(state, &mut job).await? {
                    return Ok(Outcome::Accepted);
                }
            } else if !cancel
                && line(state, id, Some(&episode))
                    .await?
                    .0
                    .is_some_and(|l| l.episode == episode)
            {
                return Ok(Outcome::Accepted);
            }
            Ok(Outcome::Stale)
        }
    }
}
