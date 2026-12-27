//! The schedule tick decides once a launch is ten minutes old. A later
//! turn can clear a block, but a later question cannot undo progress.
use super::*;
use dure_app::{
    ScheduleAutoPauseV1, ScheduleBlockReasonV1 as Reason, ScheduleLaunchStateV1,
    ScheduleProgressV1 as Progress,
};
use futures_util::{StreamExt, TryStreamExt, stream};

const GRACE_MS: i64 = 10 * 60_000;

pub(super) async fn review(state: &ServiceState, now: i64) -> Result<(), BackendDispatchError> {
    let due = state
        .store
        .schedule_progress_due(
            now - GRACE_MS,
            MAX_OCCURRENCE_ITEMS,
            now / SCHEDULE_TICK_INTERVAL.as_millis() as i64,
        )
        .await
        .map_err(schedule_store_error)?;
    stream::iter(due)
        .map(Ok)
        .try_for_each_concurrent(8, |(run, reported)| async move {
            let progress = if reported {
                Some(Progress::Progressed)
            } else {
                decide(state, &run).await
            };
            if let Some(progress) = progress {
                state
                    .store
                    .record_schedule_progress(&run, progress)
                    .await
                    .map_err(schedule_store_error)?;
            }
            Ok(())
        })
        .await
}

async fn decide(state: &ServiceState, run: &ScheduleOccurrenceRecordV2) -> Option<Progress> {
    let blocked = |reason| Some(Progress::Blocked { reason, turn: 0 });
    match run.launch_state {
        ScheduleLaunchStateV1::Failed => {
            return blocked(match run.error_code.as_deref()? {
                SKIPPED | folder_questions::DECLINED | "schedule_claude_project_trust_required" => {
                    Reason::FolderTrust
                }
                code if crate::runtime_login_failures::wire_reason_code(code) => Reason::SignIn,
                _ => Reason::StartFailed,
            });
        }
        ScheduleLaunchStateV1::Pending => {
            observation::waits_about(state, run).await?;
            return blocked(Reason::FolderTrust);
        }
        ScheduleLaunchStateV1::Started => {}
    }
    // No binding, a changed runtime or an unreachable Host leaves the
    // decision open. A past completion must not clear a gate on every tick.
    let current = observation::turn(state, run).await?;
    if let Some(Progress::Blocked { turn, .. }) = run.progress {
        return (current.completed > turn || (current.running && current.gate.is_none()))
            .then_some(Progress::Progressed);
    }
    Some(if let Some(reason) = current.gate {
        Progress::Blocked {
            reason,
            turn: current.completed,
        }
    } else if current.running || current.completed > 0 {
        Progress::Progressed
    } else {
        Progress::Blocked {
            reason: Reason::NoTurn,
            turn: 0,
        }
    })
}

/// Re-read the streak even after a crash between the decision and the
/// revision-checked pause. Nothing increments a counter on replay.
pub(super) async fn pause_if_blocked(
    state: &ServiceState,
    schedule: &ScheduleRecordV1,
    now: i64,
) -> Result<bool, BackendDispatchError> {
    if schedule.target.agent_prompt().is_some() {
        return Ok(false);
    }
    let Some(reason) = state
        .store
        .schedule_blocked_streak(&schedule.schedule_id, now - GRACE_MS)
        .await
        .map_err(schedule_store_error)?
    else {
        return Ok(false);
    };
    let why = format!(
        "schedule-blocked:{:x}",
        Sha256::digest(schedule.schedule_id.as_str())
    );
    let pause = ScheduleAutoPauseV1 { reason, at_ms: now };
    // A concurrent edit or a store failure should not launch this schedule
    // in the meantime or prevent another schedule from running.
    let _ = turn_off(state, schedule.clone(), &why, Some(pause)).await;
    Ok(true)
}
