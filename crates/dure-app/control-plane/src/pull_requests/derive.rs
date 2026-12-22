//! The events one answer from the host shows for one watched branch.
//!
//! What counts is a pull request whose head is in the same repository and
//! that was still open at or after the branch's first Run started, so an old
//! pull request on a reused branch name produces nothing. Each fact carries
//! the host's own time, so one first seen late, after the backend was down,
//! is still recorded with when it happened. A fact belongs to the newest Run
//! that had started by then, or to the first Run when it happened earlier.

use dure_app::{
    BranchRunV1, PullRequestEventKindV1, PullRequestEventSubjectV1, PullRequestEventV1,
    PullRequestRefV1, PullRequestStateV1, pull_request_facts,
};
use dure_source_control::forge::HeadPullRequest;

use super::host_time;
use super::watch::BranchWatch;

pub(super) fn events(
    repository: &str,
    watch: &BranchWatch,
    pull_requests: &[HeadPullRequest],
    known_events: &[PullRequestEventV1],
    observed_at_ms: i64,
) -> Vec<PullRequestEventV1> {
    let Some(first_start) = watch.runs.first().map(|run| run.started_at_ms) else {
        return Vec::new();
    };
    let known_facts = pull_request_facts(known_events.iter());
    let mut events = Vec::new();
    for pull_request in pull_requests {
        let (Some(opened_at), closed_at) = (
            time(Some(&pull_request.created_at)),
            time(pull_request.closed_at.as_ref()),
        ) else {
            continue;
        };
        if pull_request.is_cross_repository || closed_at.is_some_and(|closed| closed < first_start)
        {
            continue;
        }
        let reference = PullRequestRefV1 {
            repository: repository.to_owned(),
            number: pull_request.number,
            url: pull_request.url.clone(),
            head_branch: watch.branch.clone(),
        };
        let merged_at = time(pull_request.merged_at.as_ref());
        let closed_unmerged_at = (pull_request.state == "CLOSED" && merged_at.is_none())
            .then_some(closed_at)
            .flatten();
        let reopened_at = (pull_request.state == "OPEN")
            .then(|| {
                known_facts
                    .iter()
                    .find(|fact| fact.url == pull_request.url)
                    .filter(|fact| fact.state == PullRequestStateV1::Closed)
                    .map(|fact| {
                        // Guard against clock skew where the host's closedAt is
                        // slightly ahead of this backend's local clock.
                        fact.closed_at_ms
                            .map_or(observed_at_ms, |closed| observed_at_ms.max(closed))
                    })
            })
            .flatten();
        let facts = [
            (PullRequestEventKindV1::Opened, Some(opened_at)),
            (PullRequestEventKindV1::Closed, closed_unmerged_at),
            (PullRequestEventKindV1::Reopened, reopened_at),
            (PullRequestEventKindV1::Merged, merged_at),
        ];
        for (kind, occurred_at) in facts {
            let Some(occurred_at) = occurred_at else {
                continue;
            };
            let run = owner(&watch.runs, occurred_at);
            let event = PullRequestEventV1::observed(
                kind,
                reference.clone(),
                PullRequestEventSubjectV1 {
                    agent_id: run.agent_id.clone(),
                    run: run.run.clone(),
                },
                occurred_at,
                observed_at_ms,
            );
            // A fact the store would refuse (a URL that is not the pull
            // request's own) is left out rather than failing the others.
            if event.validate().is_ok() {
                events.push(event);
            }
        }
    }
    events
}

/// Whether the branch's newest Run has a pull request and every one of them
/// closed without merging. Pull requests that closed before that Run started
/// belong to an earlier Run on the same branch name and do not count.
pub(super) fn closed_unmerged(watch: &BranchWatch, pull_requests: &[HeadPullRequest]) -> bool {
    let started = watch.newest().started_at_ms;
    let mut counted = pull_requests
        .iter()
        .filter(|pull_request| {
            !pull_request.is_cross_repository
                && time(pull_request.closed_at.as_ref()).is_none_or(|closed| closed >= started)
        })
        .peekable();
    counted.peek().is_some() && counted.all(|pull_request| pull_request.state == "CLOSED")
}

/// The newest Run started at or before `at_ms`, else the first Run.
fn owner(runs: &[BranchRunV1], at_ms: i64) -> &BranchRunV1 {
    runs.iter()
        .rev()
        .find(|run| run.started_at_ms <= at_ms)
        .unwrap_or(&runs[0])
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
            is_cross_repository: false,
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
            summary(&events("example/app", &watch, &open, &[], 9)),
            [("pr.opened", 12, "run", STARTED_MS + 3_600_000)]
        );
        let late = events("example/app", &watch, &merged, &[], 9);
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
    fn a_closed_then_reopened_pull_request_yields_closed_and_reopened_facts() {
        let watch = watch(vec![branch_run(
            "run",
            "/app/.git",
            "agent/fix",
            STARTED_MS,
        )]);
        let closed_pr = [pull_request(
            12,
            "2026-12-06T01:00:00Z",
            None,
            Some("2026-12-06T02:00:00Z"),
        )];
        let closed_events = events(
            "example/app",
            &watch,
            &closed_pr,
            &[],
            STARTED_MS + 7_300_000,
        );
        assert_eq!(
            summary(&closed_events),
            [
                ("pr.opened", 12, "run", STARTED_MS + 3_600_000),
                ("pr.closed", 12, "run", STARTED_MS + 7_200_000),
            ]
        );

        let open_again = [pull_request(12, "2026-12-06T01:00:00Z", None, None)];
        let reopened_events = events(
            "example/app",
            &watch,
            &open_again,
            &closed_events,
            STARTED_MS + 9_000_000,
        );
        assert_eq!(
            summary(&reopened_events),
            [
                ("pr.opened", 12, "run", STARTED_MS + 3_600_000),
                ("pr.reopened", 12, "run", STARTED_MS + 9_000_000),
            ]
        );

        // Once reopened is known, polling while still OPEN emits no second reopen.
        let mut known = closed_events;
        known.extend(reopened_events);
        let steady = events(
            "example/app",
            &watch,
            &open_again,
            &known,
            STARTED_MS + 10_000_000,
        );
        assert_eq!(
            summary(&steady),
            [("pr.opened", 12, "run", STARTED_MS + 3_600_000)]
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
            summary(&events("example/app", &watch, &answer, &[], 9)),
            [("pr.opened", 11, "run", STARTED_MS - 86_400_000)]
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
            summary(&events("example/app", &watch, &answer, &[], 9)),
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
                &[],
                9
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

        assert!(closed_unmerged(&watch, std::slice::from_ref(&closed)));
        assert!(closed_unmerged(&watch, &[closed.clone(), earlier.clone()]));
        assert!(!closed_unmerged(&watch, &[]));
        assert!(!closed_unmerged(&watch, &[earlier]));
        assert!(!closed_unmerged(&watch, &[open, closed.clone()]));
        assert!(!closed_unmerged(&watch, &[merged, closed]));
    }
}
