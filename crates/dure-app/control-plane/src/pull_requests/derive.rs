//! The events one answer from the host shows for one watched branch.
//!
//! What counts is a pull request whose head is in the same repository and
//! that was still open at or after the branch's first Run started, so an old
//! pull request on a reused branch name produces nothing. Lifecycle events carry
//! the host's own time, so one first seen late, after the backend was down,
//! is still recorded with when it happened. A fact belongs to the newest Run
//! that had started by then, or to the first Run when it happened earlier.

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_requests::watch::tests::branch_run;

    const STARTED: &str = "2026-12-06T00:00:00Z";
    const STARTED_MS: i64 = 1_796_515_200_000;

    fn pull_request(
        number: u64,
        created: &str,
        merged: Option<&str>,
        closed: Option<&str>,
    ) -> HeadPullRequest {
        HeadPullRequest {
            number,
            url: format!("https://github.com/example/app/pull/{number}"),
            state: if merged.is_some() {
                "MERGED"
            } else if closed.is_some() {
                "CLOSED"
            } else {
                "OPEN"
            }
            .into(),
            created_at: created.into(),
            merged_at: merged.map(Into::into),
            closed_at: closed.map(Into::into),
            timeline_items: Default::default(),
            is_cross_repository: false,
            revision: None,
            checks: None,
            reviews: None,
        }
    }

    fn watch(runs: Vec<BranchRunV1>) -> BranchWatch {
        BranchWatch {
            branch: "agent/fix".into(),
            runs,
        }
    }

    fn summary(events: &[PullRequestEventV1]) -> Vec<(&str, u64, &str, i64)> {
        events
            .iter()
            .map(|event| {
                (
                    event.kind.code(),
                    event.pull_request.number,
                    event.subject.run.as_str(),
                    event.occurred_at_ms,
                )
            })
            .collect()
    }

    #[test]
    fn an_open_then_merged_pull_request_yields_both_facts_at_the_hosts_times() {
        assert_eq!(time(Some(&STARTED.to_owned())), Some(STARTED_MS));
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let open = [pull_request(12, "2026-12-06T01:00:00Z", None, None)];
        let merged = [pull_request(
            12,
            "2026-12-06T01:00:00Z",
            Some("2026-12-06T02:00:00Z"),
            Some("2026-12-06T02:00:00Z"),
        )];

        assert_eq!(
            summary(&events("example/app", &watch, &open, 9, &[])),
            [("pr.opened", 12, "run", STARTED_MS + 3_600_000)]
        );
        let late = events("example/app", &watch, &merged, 9, &[]);
        assert_eq!(
            summary(&late),
            [
                ("pr.opened", 12, "run", STARTED_MS + 3_600_000),
                ("pr.merged", 12, "run", STARTED_MS + 7_200_000),
            ]
        );
        assert!(late.iter().all(|event| event.observed_at_ms == 9));
        assert_eq!(late[0].pull_request.head_branch, "agent/fix");
    }

    #[test]
    fn missing_unknown_and_invalid_rollups_leave_the_other_pull_requests_intact() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let mut answer = Vec::new();
        for (number, state, head) in [
            (11, None, "a".repeat(40)),
            (12, Some("FUTURE"), "b".repeat(40)),
            (13, Some("SUCCESS"), "bad".into()),
            (14, Some("SUCCESS"), "d".repeat(40)),
        ] {
            let mut pr = pull_request(number, STARTED, None, None);
            pr.checks = state.map(|state| dure_source_control::forge::HeadPullRequestChecks {
                state: state.into(),
                head_commit: head,
            });
            answer.push(pr);
        }
        let now = STARTED_MS + 1_000;
        assert_eq!(
            summary(&events("example/app", &watch, &answer, now, &[])),
            [
                ("pr.opened", 11, "run", STARTED_MS),
                ("pr.opened", 12, "run", STARTED_MS),
                ("pr.opened", 13, "run", STARTED_MS),
                ("pr.opened", 14, "run", STARTED_MS),
                ("pr.checks", 14, "run", now),
            ]
        );
    }

    #[test]
    fn a_pull_request_closed_before_the_branch_was_given_or_from_a_fork_is_not_counted() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let mut fork = pull_request(30, "2026-12-06T01:00:00Z", None, None);
        fork.is_cross_repository = true;
        let answer = [
            fork,
            pull_request(
                9,
                "2026-12-01T00:00:00Z",
                Some("2026-12-02T00:00:00Z"),
                Some("2026-12-02T00:00:00Z"),
            ),
            // Opened before the Run and still open when it started: the Run
            // took the pull request over.
            pull_request(11, "2026-12-05T00:00:00Z", None, None),
        ];

        assert_eq!(
            summary(&events("example/app", &watch, &answer, 9, &[])),
            [("pr.opened", 11, "run", STARTED_MS - 86_400_000)]
        );
    }

    #[test]
    fn late_observation_keeps_both_cycles_but_never_counts_a_merge_as_a_close() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let answer = serde_json::from_value(serde_json::json!({
            "number": 12, "url":"https://github.com/example/app/pull/12", "state":"MERGED",
            "createdAt": STARTED, "closedAt":"2026-12-06T05:00:00Z","mergedAt":"2026-12-06T05:00:00Z",
            "timelineItems":{"nodes":[
                {"__typename":"ClosedEvent","createdAt":"2026-12-06T01:00:00Z"},
                {"__typename":"ReopenedEvent","createdAt":"2026-12-06T02:00:00Z"},
                {"__typename":"ClosedEvent","createdAt":"2026-12-06T03:00:00Z"},
                {"__typename":"ReopenedEvent","createdAt":"2026-12-06T04:00:00Z"},
                {"__typename":"ClosedEvent","createdAt":"2026-12-06T05:00:00Z"}
            ]}
        })).unwrap();
        let late = events("example/app", &watch, &[answer], 42, &[]);
        assert_eq!(
            summary(&late),
            [
                ("pr.opened", 12, "run", STARTED_MS),
                ("pr.closed", 12, "run", STARTED_MS + 3_600_000),
                ("pr.reopened", 12, "run", STARTED_MS + 7_200_000),
                ("pr.closed", 12, "run", STARTED_MS + 10_800_000),
                ("pr.reopened", 12, "run", STARTED_MS + 14_400_000),
                ("pr.merged", 12, "run", STARTED_MS + 18_000_000),
            ]
        );
        assert!(late.iter().all(|event| event.observed_at_ms == 42));
    }

    #[test]
    fn a_timeline_close_takes_precedence_over_an_earlier_snapshot_time() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let mut answer = pull_request(12, STARTED, None, Some("2026-12-06T01:00:00Z"));
        let close = |at: &str| {
            Some(HeadPullRequestEvent::Closed {
                created_at: at.into(),
            })
        };
        answer.timeline_items.nodes = vec![
            close("2026-12-06T00:15:00Z"),
            Some(HeadPullRequestEvent::Reopened {
                created_at: "2026-12-06T00:30:00Z".into(),
            }),
        ];
        let observed = |pr| events("example/app", &watch, &[pr], 42, &[]);
        // An earlier cycle does not supply the missing final close.
        let fallback = observed(answer.clone());
        assert_eq!(fallback.len(), 4);
        assert_eq!(fallback[3].occurred_at_ms, STARTED_MS + 3_600_000);
        answer
            .timeline_items
            .nodes
            .push(close("2026-12-06T01:00:01Z"));
        assert_eq!(
            summary(&observed(answer)),
            [
                ("pr.opened", 12, "run", STARTED_MS),
                ("pr.closed", 12, "run", STARTED_MS + 900_000),
                ("pr.reopened", 12, "run", STARTED_MS + 1_800_000),
                ("pr.closed", 12, "run", STARTED_MS + 3_601_000),
            ]
        );
    }

    #[test]
    fn only_an_unmerged_close_since_the_run_started_counts() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let answer = [
            pull_request(
                11,
                "2026-12-01T00:00:00Z",
                None,
                Some("2026-12-05T00:00:00Z"),
            ),
            pull_request(12, STARTED, None, Some("2026-12-06T01:00:00Z")),
        ];
        assert_eq!(
            summary(&events("example/app", &watch, &answer, 9, &[])),
            [
                ("pr.opened", 12, "run", STARTED_MS),
                ("pr.closed", 12, "run", STARTED_MS + 3_600_000),
            ]
        );
    }

    #[test]
    fn each_fact_belongs_to_the_newest_run_started_by_then() {
        let watch = watch(vec![
            branch_run("first", "/app/.git", "agent/fix", STARTED_MS),
            branch_run("second", "/app/.git", "agent/fix", STARTED_MS + 7_200_000),
        ]);
        let answer = [pull_request(
            12,
            "2026-12-06T01:00:00Z",
            Some("2026-12-06T03:00:00Z"),
            Some("2026-12-06T03:00:00Z"),
        )];

        assert_eq!(
            summary(&events("example/app", &watch, &answer, 9, &[])),
            [
                ("pr.opened", 12, "first", STARTED_MS + 3_600_000),
                ("pr.merged", 12, "second", STARTED_MS + 10_800_000),
            ]
        );
    }

    #[test]
    fn a_fact_with_an_unreadable_time_or_a_foreign_url_is_left_out() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let mut foreign = pull_request(13, "2026-12-06T01:00:00Z", None, None);
        foreign.url = "https://github.com/other/app/pull/13".into();

        assert!(
            events(
                "example/app",
                &watch,
                &[pull_request(12, "yesterday", None, None), foreign],
                9,
                &[]
            )
            .is_empty()
        );
    }

    #[test]
    fn a_branch_is_closed_when_every_pull_request_of_its_newest_run_closed_unmerged() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let closed = pull_request(
            12,
            "2026-12-06T01:00:00Z",
            None,
            Some("2026-12-06T02:00:00Z"),
        );
        let open = pull_request(13, "2026-12-06T03:00:00Z", None, None);
        let merged = pull_request(
            14,
            "2026-12-06T01:00:00Z",
            Some("2026-12-06T02:00:00Z"),
            Some("2026-12-06T02:00:00Z"),
        );
        // Closed before this Run started: an earlier Run's.
        let earlier = pull_request(
            9,
            "2026-12-01T00:00:00Z",
            None,
            Some("2026-12-02T00:00:00Z"),
        );

        let closed_unmerged = |watch: &BranchWatch, pulls: &[HeadPullRequest]| {
            let now = STARTED_MS + 12_000_000;
            watch.pace(&events("example/app", watch, pulls, now, &[]), now)
                == crate::pull_requests::watch::Pace::Closed
        };
        assert!(closed_unmerged(&watch, std::slice::from_ref(&closed)));
        assert!(closed_unmerged(&watch, &[closed.clone(), earlier.clone()]));
        assert!(!closed_unmerged(&watch, &[]));
        assert!(!closed_unmerged(&watch, &[earlier]));
        assert!(!closed_unmerged(&watch, &[open, closed.clone()]));
        assert!(!closed_unmerged(&watch, &[merged, closed]));
    }
}
