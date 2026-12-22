//! Which repositories and branches the observer asks about.
//!
//! A Run's branch is watched while its newest Run has no recorded merge, no
//! pull request that closed unmerged, and either a pull request was already
//! seen for that Run or one of the branch's worktrees is still there. A
//! repository's default branch is never watched: no pull request comes from
//! it. The observer keeps only Runs from the last 30 days, so an old branch
//! drops out on its own.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    BranchRunV1, OperationIdV1, PullRequestEventKindV1, PullRequestEventV1, PullRequestStateV1,
    pull_request_facts,
};

/// A Run started this recently, or a pull request opened this recently,
/// makes its repository active, and an active repository is asked more often.
pub(super) const ACTIVE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// What answers taught the observer that the store does not record, kept in
/// memory.
#[derive(Debug, Default)]
pub(super) struct Learned {
    /// Each repository's default branch, by shared Git directory.
    pub(super) default_branches: BTreeMap<String, String>,
    /// Newest Runs whose pull requests all closed without merging.
    pub(super) closed: BTreeSet<OperationIdV1>,
}

/// One repository the observer asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RepositoryWatch {
    /// The shared Git directory, which `gh` runs in.
    pub(super) git_common_dir: String,
    /// Newest Run first.
    pub(super) branches: Vec<BranchWatch>,
    pub(super) active: bool,
}

/// One watched branch and the Runs that were given it, oldest first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct BranchWatch {
    pub(super) branch: String,
    pub(super) runs: Vec<BranchRunV1>,
}

impl BranchWatch {
    pub(super) fn newest(&self) -> &BranchRunV1 {
        self.runs.last().expect("a watched branch has a Run")
    }
}

/// The repositories to ask about, newest activity first.
pub(super) fn watches<'a>(
    runs: impl IntoIterator<Item = &'a BranchRunV1>,
    events: &[PullRequestEventV1],
    learned: &Learned,
    now_ms: i64,
    exists: &dyn Fn(&str) -> bool,
) -> Vec<RepositoryWatch> {
    let mut branches: BTreeMap<(&str, &str), Vec<BranchRunV1>> = BTreeMap::new();
    for run in runs {
        branches
            .entry((run.git_common_dir.as_str(), run.branch.as_str()))
            .or_default()
            .push(run.clone());
    }
    let mut repositories: BTreeMap<String, RepositoryWatch> = BTreeMap::new();
    for ((git_common_dir, branch), mut runs) in branches {
        if learned
            .default_branches
            .get(git_common_dir)
            .is_some_and(|default| default == branch)
        {
            continue;
        }
        runs.sort_by(|left, right| {
            (left.started_at_ms, &left.run).cmp(&(right.started_at_ms, &right.run))
        });
        let watch = BranchWatch {
            branch: branch.to_owned(),
            runs,
        };
        let newest = &watch.newest().run;
        let events_of_newest: Vec<&PullRequestEventV1> = events
            .iter()
            .filter(|event| &event.subject.run == newest)
            .collect();
        let facts_of_newest = pull_request_facts(events_of_newest.iter().copied());
        let merged = facts_of_newest
            .iter()
            .any(|fact| fact.state == PullRequestStateV1::Merged);
        let closed = !facts_of_newest.is_empty()
            && facts_of_newest
                .iter()
                .all(|fact| fact.state == PullRequestStateV1::Closed);
        let seen = !events_of_newest.is_empty();
        if merged
            || closed
            || learned.closed.contains(newest)
            || !(seen || watch.runs.iter().any(|run| exists(&run.checkout_path)))
        {
            continue;
        }
        let active = watch.newest().started_at_ms >= now_ms - ACTIVE_WINDOW_MS
            || events.iter().any(|event| {
                matches!(
                    event.kind,
                    PullRequestEventKindV1::Opened | PullRequestEventKindV1::Reopened
                ) && event.occurred_at_ms >= now_ms - ACTIVE_WINDOW_MS
                    && watch.runs.iter().any(|run| run.run == event.subject.run)
            });
        let repository = repositories
            .entry(git_common_dir.to_owned())
            .or_insert_with(|| RepositoryWatch {
                git_common_dir: git_common_dir.to_owned(),
                branches: Vec::new(),
                active: false,
            });
        repository.active |= active;
        repository.branches.push(watch);
    }
    let mut repositories: Vec<RepositoryWatch> = repositories.into_values().collect();
    for repository in &mut repositories {
        repository
            .branches
            .sort_by_key(|watch| std::cmp::Reverse(watch.newest().started_at_ms));
    }
    repositories.sort_by_key(|repository| {
        std::cmp::Reverse(
            repository
                .branches
                .first()
                .map_or(0, |watch| watch.newest().started_at_ms),
        )
    });
    repositories
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dure_app::{AgentIdV1, OperationIdV1, PullRequestEventSubjectV1, PullRequestRefV1};

    pub(in crate::pull_requests) fn branch_run(
        run: &str,
        git_common_dir: &str,
        branch: &str,
        started_at_ms: i64,
    ) -> BranchRunV1 {
        BranchRunV1 {
            run: OperationIdV1::new(run).unwrap(),
            agent_id: AgentIdV1::new(format!("agent-{run}")).unwrap(),
            branch: branch.into(),
            checkout_path: format!("/worktrees/{run}"),
            git_common_dir: git_common_dir.into(),
            started_at_ms,
        }
    }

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

    const DAY: i64 = ACTIVE_WINDOW_MS;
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
                    watch.active,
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
            .active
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

    /// The default branch is never watched, and neither is a branch whose
    /// newest Run's pull requests all closed unmerged. A newer Run on that
    /// branch is watched again.
    #[test]
    fn the_default_branch_and_a_closed_pull_request_are_not_watched() {
        let main = branch_run("main", "/app/.git", "main", NOW - DAY);
        let closed = branch_run("closed", "/app/.git", "agent/closed", NOW - 3 * DAY);
        let feature = branch_run("feature", "/app/.git", "agent/feature", NOW - DAY);
        let mut learned = Learned::default();
        learned
            .default_branches
            .insert("/app/.git".into(), "main".into());
        learned.closed.insert(closed.run.clone());

        let watched = watches(
            &[main, closed.clone(), feature.clone()],
            &[],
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
            &[],
            &learned,
            NOW,
            &every_worktree_exists,
        );
        assert_eq!(watched[0].branches[0].newest().run.as_str(), "again");
    }
}
