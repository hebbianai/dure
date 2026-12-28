use dure_app::{
    BranchRunV1, PullRequestCheckStateV1, PullRequestChecksV1, PullRequestEventKindV1,
    PullRequestEventSubjectV1, PullRequestEventV1, PullRequestRefV1,
};
use dure_source_control::forge::{HeadPullRequest, HeadPullRequestEvent};

use super::host_time;
use super::watch::BranchWatch;

pub(super) fn events(
    repository: &str,
    watch: &BranchWatch,
    pull_requests: &[HeadPullRequest],
    observed_at_ms: i64,
    history: &[PullRequestEventV1],
) -> Vec<PullRequestEventV1> {
    let Some(first_start) = watch.runs.first().map(|run| run.started_at_ms) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for pull_request in pull_requests {
        let (Some(opened_at), closed_at) = (
            time(Some(&pull_request.created_at)),
            time(pull_request.closed_at.as_ref()),
        ) else {
            continue;
        };
        let merged_at = time(pull_request.merged_at.as_ref());
        if pull_request.is_cross_repository
            || closed_at
                .or(merged_at)
                .is_some_and(|closed| closed < first_start)
        {
            continue;
        }
        let reference = PullRequestRefV1 {
            repository: repository.to_owned(),
            number: pull_request.number,
            url: pull_request.url.clone(),
            head_branch: watch.branch.clone(),
        };
        // Order the host's timeline before assigning events to Runs.
        let mut facts =
            std::collections::BTreeSet::from([(opened_at, PullRequestEventKindV1::Opened)]);
        if let Some(at) = merged_at {
            facts.insert((at, PullRequestEventKindV1::Merged));
        }
        for item in pull_request.timeline_items.nodes.iter().flatten() {
            let (kind, timestamp) = match item {
                HeadPullRequestEvent::Closed { created_at } => {
                    (PullRequestEventKindV1::Closed, created_at)
                }
                HeadPullRequestEvent::Reopened { created_at } => {
                    (PullRequestEventKindV1::Reopened, created_at)
                }
            };
            let Some(at) = host_time(timestamp) else {
                continue;
            };
            // GitHub closes a merged PR too. Only earlier, unmerged closes count.
            if at < first_start || merged_at.is_some_and(|merged| at >= merged) {
                continue;
            }
            facts.insert((at, kind));
        }
        // GitHub can timestamp the ClosedEvent a second after closedAt.
        // Only fall back to the snapshot when the last close is missing.
        if merged_at.is_none()
            && pull_request.state == "CLOSED"
            && let Some(at) = closed_at
            && !facts
                .iter()
                .any(|&(time, kind)| kind == PullRequestEventKindV1::Closed && time >= at)
        {
            facts.insert((at, PullRequestEventKindV1::Closed));
        }

        // A later answer can fill in a missing ClosedEvent. Keep the first
        // recorded time for that close. Only a reopening (in either source)
        // separates it from another close of this URL, even across restarts.
        let known = history
            .iter()
            .filter(|event| event.pull_request.url == reference.url);
        let reopened: std::collections::BTreeSet<_> = known
            .clone()
            .map(|event| (event.occurred_at_ms, event.kind))
            .chain(facts.iter().copied())
            .filter_map(|(at, kind)| (kind == PullRequestEventKindV1::Reopened).then_some(at))
            .collect();
        let known_closes = known
            .filter(|event| {
                event.kind == PullRequestEventKindV1::Closed
                    && event.source == watch.newest().source
                    && watch.claim_owner().is_none_or(|agent| {
                        *agent == event.subject.agent_id && event.subject.run == watch.newest().run
                    })
            })
            .map(|event| event.occurred_at_ms);
        for (occurred_at, kind) in facts {
            if kind == PullRequestEventKindV1::Closed
                && known_closes.clone().any(|at| {
                    reopened
                        .range(at.min(occurred_at)..at.max(occurred_at))
                        .next()
                        .is_none()
                })
            {
                continue;
            }
            let event = PullRequestEventV1::observed(
                kind,
                reference.clone(),
                owner(&watch.runs, occurred_at),
                occurred_at,
                observed_at_ms,
            )
            .with_source(watch.newest().source);
            // A fact the store would refuse (a URL that is not the pull
            // request's own) is left out rather than failing the others.
            if event.validate().is_ok() {
                events.push(event);
            }
        }

        // Unlike the timeline, the rollup only describes the current head.
        // The store decides whether this observation changes the last result.
        if pull_request.state == "OPEN"
            && merged_at.is_none()
            && closed_at.is_none()
            && let Some(rollup) = &pull_request.checks
        {
            let state = match rollup.state.as_str() {
                "FAILURE" | "ERROR" => PullRequestCheckStateV1::Failed,
                "SUCCESS" => PullRequestCheckStateV1::Passed,
                "PENDING" | "EXPECTED" => PullRequestCheckStateV1::Running,
                _ => continue,
            };
            let event = PullRequestEventV1::observed_checks(
                reference,
                owner(&watch.runs, observed_at_ms),
                PullRequestChecksV1 {
                    state,
                    head_commit: rollup.head_commit.clone(),
                },
                observed_at_ms,
            )
            .with_source(watch.newest().source);
            if event.validate().is_ok() {
                events.push(event);
            }
        }
    }
    events
}

/// The newest Run started at or before `at_ms`, else the first Run.
fn owner(runs: &[BranchRunV1], at_ms: i64) -> PullRequestEventSubjectV1 {
    let run = runs
        .iter()
        .rev()
        .find(|run| run.started_at_ms <= at_ms)
        .unwrap_or(&runs[0]);
    PullRequestEventSubjectV1 {
        agent_id: run.agent_id.clone(),
        run: run.run.clone(),
    }
}

fn time(value: Option<&String>) -> Option<i64> {
    host_time(value?)
}
