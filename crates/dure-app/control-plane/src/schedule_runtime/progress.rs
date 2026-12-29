//! Judge only a schedule's three mature Runs and any newer recovery.
//! The one-day probe limit never expires a stored decision.
use super::*;
use dure_app::{
    ScheduleBlockReasonV1 as Reason, ScheduleLaunchStateV1, ScheduleProgressV1 as Progress,
};
use futures_util::{StreamExt, stream};
use std::collections::BTreeMap;

const MINUTE: i64 = 60_000;
const PARALLEL: usize = 8;

#[derive(Default)]
pub(crate) struct Review {
    next_ms: i64,
    after: Option<ScheduleIdV1>,
}

pub(super) async fn review(
    state: &ServiceState,
    schedules: &[ScheduleRecordV1],
    now: i64,
) -> BTreeMap<ScheduleIdV1, Reason> {
    let mut review = state.schedule_review.lock().await;
    if now < review.next_ms {
        return BTreeMap::new();
    }
    review.next_ms = now + MINUTE;
    let mut ids: Vec<_> = schedules
        .iter()
        .filter(|s| s.target.run_template().is_some())
        .map(|s| s.schedule_id.clone())
        .collect();
    if let Some(after) = &review.after {
        let start = ids.partition_point(|id| id <= after);
        ids.rotate_left(start);
    }
    let mut pauses = BTreeMap::new();
    let mut finished = 0;
    let pass = async {
        let mut checks = stream::iter(ids.iter().cloned())
            .map(|id| async move { (check(state, &id, now).await, id) })
            .buffer_unordered(PARALLEL);
        while let Some((result, id)) = checks.next().await {
            finished += 1;
            match result {
                Ok(Some(reason)) => {
                    pauses.insert(id, reason);
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "Skipping a schedule progress check"),
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(3), pass)
        .await
        .is_err()
    {
        tracing::warn!("Schedule review reached its deadline");
    }
    // Advance one place per finished check, always past the first batch.
    // The last batch may have started just before timeout. Give it a full turn.
    let end = finished.max(PARALLEL).min(ids.len());
    review.after = ids[..end].last().cloned();
    pauses
}

async fn check(
    state: &ServiceState,
    id: &ScheduleIdV1,
    now: i64,
) -> Result<Option<Reason>, dure_app::DomainStoreErrorV1> {
    let cutoff = now - 10 * MINUTE;
    let mut runs = state.store.schedule_progress_window(id, cutoff).await?;
    // Share one Host timeout so a frozen terminal cannot starve later Runs.
    let probes = runs
        .iter()
        .filter(|(run, _)| run.launch_state == ScheduleLaunchStateV1::Started)
        .count();
    let share = crate::HMUX_QUERY_TIMEOUT / probes.max(1) as u32;
    // Preserve newest-first order within each group. Do not probe young
    // Runs unless a pause is actually imminent.
    runs.sort_by_key(|(r, _)| r.updated_at_ms > cutoff);
    let mut blocked = Vec::new();
    for (run, reported) in runs {
        let young = run.updated_at_ms > cutoff;
        if young && blocked.len() < 3 {
            break;
        }
        let Some(stored) = run.progress else { continue };
        let decision = if reported {
            Progress::Progressed
        } else if stored == Progress::Progressed {
            stored
        } else {
            decide(state, &run, now, share).await.unwrap_or(stored)
        };
        match decision {
            Progress::Blocked { .. } if young => continue,
            Progress::Blocked { reason, .. } => blocked.push(reason),
            // A newer unreadable Run might already have recovered.
            Progress::Undecided if young && run.launch_state == ScheduleLaunchStateV1::Started => {
                return Ok(None);
            }
            Progress::Undecided => continue,
            Progress::Progressed => {}
        }
        if decision != stored {
            state.store.record_schedule_progress(&run, decision).await?;
        }
        if young {
            return Ok(None);
        }
    }
    Ok((blocked.len() == 3).then(|| blocked[0]))
}

async fn decide(
    state: &ServiceState,
    run: &ScheduleOccurrenceRecordV2,
    now: i64,
    share: Duration,
) -> Option<Progress> {
    let reason = match run.launch_state {
        ScheduleLaunchStateV1::Started => {
            // Launch acceptance can follow a long wait for folder trust.
            if run.updated_at_ms < now - 1440 * MINUTE {
                return None;
            }
            let turn = tokio::time::timeout(share, observation::turn(state, run))
                .await
                .ok()??;
            return Some(turn.decision(run.progress));
        }
        // A folder hold can end in a launch failure. Keep its original reason.
        _ if run.progress != Some(Progress::Undecided) => return run.progress,
        ScheduleLaunchStateV1::Failed => match run.error_code.as_deref()? {
            REMOVED_FROM_QUEUE => return None,
            SKIPPED | folder_questions::DECLINED | "schedule_claude_project_trust_required" => {
                Reason::FolderTrust
            }
            dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
            | dure_app::PROJECT_ACCOUNTS_UNREADABLE_CODE_V1 => Reason::ProjectAccounts,
            code if crate::runtime_login_failures::wire_reason_code(code) => Reason::SignIn,
            _ => Reason::StartFailed,
        },
        ScheduleLaunchStateV1::Pending => {
            observation::waits_about(state, run).await?;
            Reason::FolderTrust
        }
    };
    Some(Progress::Blocked { reason, turn: 0 })
}
