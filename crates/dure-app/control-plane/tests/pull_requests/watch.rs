include!("../../src/pull_requests/watch.rs");

mod tests {
    use super::*;
    use dure_app::{PullRequestEventSubjectV1, PullRequestRefV1};

    fn event(kind: PullRequestEventKindV1, run: &BranchRunV1, at_ms: i64) -> PullRequestEventV1 {
        PullRequestEventV1::observed(
            kind,
            PullRequestRefV1 {
                repository: "example/app".into(),
                number: 7,
                url: "https://github.com/example/app/pull/7".into(),
                head_branch: run.branch.clone(),
            },
            PullRequestEventSubjectV1 {
                agent_id: run.agent_id.clone(),
                run: run.run.clone(),
            },
            at_ms,
            at_ms,
        )
    }

    const DAY: i64 = DAY_MS;
    const NOW: i64 = 100 * DAY;

    fn every_worktree_exists(_: &str) -> bool {
        true
    }

    #[test]
    fn branches_group_by_repository_newest_first_and_activity_marks_a_repository() {
        let runs = vec![
            branch_run("old", "/app/.git", "agent/old", NOW - 5 * DAY),
            branch_run("new", "/app/.git", "agent/new", NOW - DAY / 2),
            branch_run("lib", "/lib/.git", "agent/lib", NOW - 3 * DAY),
        ];

        let watches = watches(&runs, &[], &Learned::default(), NOW, &every_worktree_exists);

        assert_eq!(
            watches
                .iter()
                .map(|watch| (
                    watch.git_common_dir.as_str(),
                    watch
                        .branches
                        .iter()
                        .any(|branch| branch.pace(&[], NOW) == Pace::Active),
                    watch
                        .branches
                        .iter()
                        .map(|branch| branch.branch.as_str())
                        .collect::<Vec<_>>()
                ))
                .collect::<Vec<_>>(),
            [
                ("/app/.git", true, vec!["agent/new", "agent/old"]),
                ("/lib/.git", false, vec!["agent/lib"]),
            ]
        );
    }

    #[test]
    fn a_merged_branch_and_a_removed_worktree_without_a_pull_request_drop_out() {
        let merged = branch_run("merged", "/app/.git", "agent/merged", NOW - 3 * DAY);
        let gone = branch_run("gone", "/app/.git", "agent/gone", NOW - 3 * DAY);
        let gone_with_pull_request =
            branch_run("gone-pr", "/app/.git", "agent/gone-pr", NOW - 3 * DAY);
        let events = [
            event(PullRequestEventKindV1::Opened, &merged, NOW - 2 * DAY),
            event(PullRequestEventKindV1::Merged, &merged, NOW - DAY),
            event(
                PullRequestEventKindV1::Opened,
                &gone_with_pull_request,
                NOW - 2 * DAY,
            ),
        ];
        let exists = |path: &str| path == merged.checkout_path;

        let watches = watches(
            &[merged.clone(), gone, gone_with_pull_request],
            &events,
            &Learned::default(),
            NOW,
            &exists,
        );

        assert_eq!(watches.len(), 1);
        assert_eq!(
            watches[0]
                .branches
                .iter()
                .map(|branch| branch.branch.as_str())
                .collect::<Vec<_>>(),
            ["agent/gone-pr"]
        );
    }

    /// A branch name reused by a newer Run is watched again even though an
    /// older Run's pull request on it merged.
    #[test]
    fn a_newer_run_on_a_merged_branch_name_is_watched_again() {
        let first = branch_run("first", "/app/.git", "agent/fix", NOW - 9 * DAY);
        let second = branch_run("second", "/app/.git", "agent/fix", NOW - 2 * DAY);
        let events = [event(PullRequestEventKindV1::Merged, &first, NOW - 8 * DAY)];

        let watches = watches(
            &[second, first],
            &events,
            &Learned::default(),
            NOW,
            &every_worktree_exists,
        );

        assert_eq!(watches[0].branches[0].runs.len(), 2);
        assert_eq!(watches[0].branches[0].newest().run.as_str(), "second");
    }

    #[test]
    fn a_recently_opened_pull_request_keeps_its_repository_active() {
        let run = branch_run("run", "/app/.git", "agent/a", NOW - 5 * DAY);
        let events = [event(PullRequestEventKindV1::Opened, &run, NOW - DAY / 4)];

        assert!(
            watches(
                &[run],
                &events,
                &Learned::default(),
                NOW,
                &every_worktree_exists
            )[0]
            .branches[0]
                .pace(&events, NOW)
                == Pace::Active
        );
    }

    /// A pull request an older Run on the same branch name opened does not
    /// keep a newer Run watched once that Run's worktree is gone.
    #[test]
    fn only_the_newest_runs_pull_requests_keep_a_removed_worktree_watched() {
        let first = branch_run("first", "/app/.git", "agent/fix", NOW - 9 * DAY);
        let second = branch_run("second", "/app/.git", "agent/fix", NOW - 2 * DAY);
        let events = [event(PullRequestEventKindV1::Opened, &first, NOW - 8 * DAY)];

        assert!(
            watches(
                &[first, second],
                &events,
                &Learned::default(),
                NOW,
                &|_: &str| false
            )
            .is_empty()
        );
    }

    #[test]
    fn checks_alone_do_not_keep_a_removed_worktree_watched() {
        let first = branch_run("first", "/app/.git", "agent/fix", NOW - 9 * DAY);
        let second = branch_run("second", "/app/.git", "agent/fix", NOW - 2 * DAY);
        let opened = event(PullRequestEventKindV1::Opened, &first, NOW - 8 * DAY);
        let checks = PullRequestEventV1::observed_checks(
            opened.pull_request.clone(),
            PullRequestEventSubjectV1 {
                agent_id: second.agent_id.clone(),
                run: second.run.clone(),
            },
            dure_app::PullRequestChecksV1 {
                state: PullRequestCheckStateV1::Failed,
                head_commit: "a".repeat(40),
            },
            NOW,
        );
        assert!(
            watches(
                &[first, second],
                &[opened, checks],
                &Learned::default(),
                NOW,
                &|_| false
            )
            .is_empty()
        );
    }

    #[test]
    fn the_last_close_starts_the_grace_period_and_a_reopening_ends_it() {
        let run = branch_run("run", "/app/.git", "agent/a", NOW - 12 * DAY);
        let mut other = event(PullRequestEventKindV1::Closed, &run, NOW - 2 * DAY);
        other.pull_request.number = 8;
        other.pull_request.url = "https://github.com/example/app/pull/8".into();
        other.event_id = dure_app::pull_request_event_id(
            other.kind,
            &other.pull_request.url,
            other.occurred_at_ms,
        );
        let mut events = vec![
            event(PullRequestEventKindV1::Closed, &run, NOW - 9 * DAY),
            other,
        ];
        let watched = |events: &[PullRequestEventV1], now| {
            watches([&run], events, &Learned::default(), now, &|_| false)
        };
        assert_eq!(watched(&events, NOW).len(), 1);
        assert!(watched(&events, NOW + 5 * DAY).is_empty());
        events.push(event(PullRequestEventKindV1::Reopened, &run, NOW));
        assert_eq!(
            watched(&events, NOW)[0].branches[0].pace(&events, NOW),
            Pace::Active
        );
        assert_eq!(watched(&events, NOW + 6 * DAY).len(), 1);
    }

    /// The default branch and an expired close stay out. A newer Run on
    /// that branch is watched again.
    #[test]
    fn the_default_branch_and_an_expired_close_are_not_watched() {
        let main = branch_run("main", "/app/.git", "main", NOW - DAY);
        let closed = branch_run("closed", "/app/.git", "agent/closed", NOW - 9 * DAY);
        let feature = branch_run("feature", "/app/.git", "agent/feature", NOW - DAY);
        let mut learned = Learned::default();
        learned
            .default_branches
            .insert("/app/.git".into(), "main".into());
        let events = [event(
            PullRequestEventKindV1::Closed,
            &closed,
            NOW - 7 * DAY,
        )];

        let watched = watches(
            &[main, closed.clone(), feature.clone()],
            &events,
            &learned,
            NOW,
            &every_worktree_exists,
        );
        assert_eq!(watched.len(), 1);
        assert_eq!(
            watched[0]
                .branches
                .iter()
                .map(|branch| branch.branch.as_str())
                .collect::<Vec<_>>(),
            ["agent/feature"]
        );

        let reopened = branch_run("again", "/app/.git", "agent/closed", NOW - DAY / 2);
        let watched = watches(
            &[closed, reopened],
            &events,
            &learned,
            NOW,
            &every_worktree_exists,
        );
        assert_eq!(watched[0].branches[0].newest().run.as_str(), "again");
    }
}
