//! Judge only a schedule's three mature Runs and any newer recovery.
//! A missing reading cannot decide a Run or contribute to a pause.
use super::*;
use dure_app::{
    ScheduleBlockReasonV1 as Reason, ScheduleLaunchStateV1, ScheduleProgressV1 as Progress,
};
use futures_util::{StreamExt, stream};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

const MINUTE: i64 = 60_000;

pub(super) async fn review(
    state: &ServiceState,
    schedules: &[ScheduleRecordV1],
    now: i64,
) -> BTreeMap<ScheduleIdV1, Reason> {
    let next = &state.next_schedule_review_ms;
    if now < next.load(Ordering::Relaxed) {
        return BTreeMap::new();
    }
    next.store(now + MINUTE, Ordering::Relaxed);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut checks = Vec::new();
    for schedule in schedules
        .iter()
        .filter(|s| s.target.run_template().is_some())
    {
        checks.push(async move {
            let review = check(state, &schedule.schedule_id, now);
            match tokio::time::timeout_at(deadline, review).await {
                Ok(Ok(reason)) => return reason.map(|r| (schedule.schedule_id.clone(), r)),
                Ok(Err(e)) => tracing::warn!(error = %e, "Skipping a schedule progress check"),
                Err(_) => tracing::warn!("Schedule review reached its deadline"),
            }
            None
        });
    }
    stream::iter(checks)
        .buffer_unordered(8)
        .filter_map(std::future::ready)
        .collect()
        .await
}

async fn check(
    state: &ServiceState,
    id: &ScheduleIdV1,
    now: i64,
) -> Result<Option<Reason>, dure_app::DomainStoreErrorV1> {
    let cutoff = now - 10 * MINUTE;
    let mut runs = state
        .store
        .schedule_progress_window(id, cutoff, now - 1440 * MINUTE)
        .await?;
    // Preserve newest-first order within each group. Do not probe young
    // Runs unless a pause is actually imminent.
    runs.sort_by_key(|(r, _)| r.updated_at_ms > cutoff);
    let mut blocked = Vec::new();
    for (run, reported) in runs {
        let young = run.updated_at_ms > cutoff;
        if young && blocked.len() < 3 {
            break;
        }
        let decision = if reported || run.progress == Some(Progress::Progressed) {
            Progress::Progressed
        } else if let Some(result) = decide(state, &run).await {
            result
        } else if young && run.launch_state == ScheduleLaunchStateV1::Started {
            // This run might already have recovered.
            return Ok(None);
        } else {
            continue;
        };
        if let Progress::Blocked { reason, .. } = decision {
            if young {
                continue;
            }
            blocked.push(reason);
        }
        if Some(decision) != run.progress {
            state.store.record_schedule_progress(&run, decision).await?;
        }
        if young {
            return Ok(None);
        }
    }
    Ok((blocked.len() == 3).then(|| blocked[0]))
}

async fn decide(state: &ServiceState, run: &ScheduleOccurrenceRecordV2) -> Option<Progress> {
    let reason = match run.launch_state {
        ScheduleLaunchStateV1::Failed => match run.error_code.as_deref()? {
            SKIPPED | folder_questions::DECLINED | "schedule_claude_project_trust_required" => {
                Reason::FolderTrust
            }
            code if crate::runtime_login_failures::wire_reason_code(code) => Reason::SignIn,
            _ => Reason::StartFailed,
        },
        ScheduleLaunchStateV1::Pending => {
            observation::waits_about(state, run).await?;
            Reason::FolderTrust
        }
        ScheduleLaunchStateV1::Started => {
            return Some(observation::turn(state, run).await?.decision(run.progress));
        }
    };
    Some(Progress::Blocked { reason, turn: 0 })
}
