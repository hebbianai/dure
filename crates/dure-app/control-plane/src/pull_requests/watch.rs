//! Which repositories and branches the observer asks about.
//!
//! The newest Run's pull requests keep a branch watched after its worktree
//! is gone. Its merge ends the watch. The pace also accounts for pull
//! requests still open when the newest Run took over the branch.

use std::collections::BTreeMap;

use dure_app::{
    AgentIdV1, BranchRunV1, OperationIdV1, PullRequestCheckStateV1, PullRequestEventKindV1,
    PullRequestEventV1, PullRequestSourceV1, PullRequestStateV1, pull_request_facts,
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const CLOSED_WINDOW_MS: i64 = 7 * DAY_MS;

/// What answers taught the observer that the store does not record, kept in
/// memory.
#[derive(Debug, Default)]
pub(super) struct Learned {
    /// Each repository's default branch, by shared Git directory.
    pub(super) default_branches: BTreeMap<String, String>,
    pub(super) run_branches: std::collections::BTreeSet<(String, String)>,
    pub(super) claims: Vec<BranchRunV1>,
}

impl Learned {
    pub(super) fn eligible(&self, claim: &BranchRunV1) -> bool {
        self.default_branches.get(&claim.git_common_dir) != Some(&claim.branch)
            && !self
                .run_branches
                .contains(&(claim.git_common_dir.clone(), claim.branch.clone()))
    }
}

/// One repository the observer asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RepositoryWatch {
    /// The shared Git directory, which `gh` runs in.
    pub(super) git_common_dir: String,
    /// Newest Run first.
    pub(super) branches: Vec<BranchWatch>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pace {
    Active,
    Idle,
    Closed,
    Finished,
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

    pub(super) fn key(&self) -> (OperationIdV1, String) {
        (self.newest().run.clone(), self.branch.clone())
    }

    pub(super) fn claim_owner(&self) -> Option<&AgentIdV1> {
        (self.newest().source == PullRequestSourceV1::Claim).then_some(&self.newest().agent_id)
    }

    pub(super) fn pace(&self, events: &[PullRequestEventV1], now_ms: i64) -> Pace {
        let newest = self.newest();
        if events.iter().any(|event| {
            belongs(event, newest)
                && event.kind == PullRequestEventKindV1::Merged
                && (newest.source == PullRequestSourceV1::Run
                    || event.occurred_at_ms >= newest.started_at_ms)
        }) {
            return Pace::Finished;
        }
        // Older Runs can still have an open pull request on this branch.
        // Fold its full history before discarding earlier uses of the branch.
        let urls: std::collections::BTreeSet<_> = events
            .iter()
            .filter(|event| self.runs.iter().any(|run| belongs(event, run)))
            .map(|event| &event.pull_request.url)
            .collect();
        let mut facts = pull_request_facts(
            events
                .iter()
                .filter(|event| urls.contains(&event.pull_request.url)),
        );
        facts.retain(|fact| match fact.state {
            PullRequestStateV1::Merged => false,
            PullRequestStateV1::Closed => fact
                .closed_at_ms
                .is_some_and(|at| at >= newest.started_at_ms),
            PullRequestStateV1::Opened | PullRequestStateV1::Reopened => true,
        });
        if facts
            .iter()
            .all(|fact| fact.state == PullRequestStateV1::Closed)
            && let Some(last) = facts.iter().filter_map(|fact| fact.closed_at_ms).max()
        {
            return if now_ms.saturating_sub(last) < CLOSED_WINDOW_MS {
                Pace::Closed
            } else {
                Pace::Finished
            };
        }
        let recent = now_ms - DAY_MS;
        if newest.started_at_ms >= recent
            || facts.iter().any(|fact| {
                fact.opened_at_ms
                    .max(fact.reopened_at_ms)
                    .is_some_and(|at| at >= recent)
                    || (fact.state != PullRequestStateV1::Closed
                        && fact.checks.as_ref().is_some_and(|checks| {
                            checks.state == PullRequestCheckStateV1::Running
                                && checks.at_ms > recent
                        }))
            })
        {
            Pace::Active
        } else {
            Pace::Idle
        }
    }
}

fn belongs(event: &PullRequestEventV1, run: &BranchRunV1) -> bool {
    event.subject.run == run.run
        && event.source == run.source
        && event.pull_request.head_branch == run.branch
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
        if run.source == PullRequestSourceV1::Claim && !learned.eligible(run) {
            continue;
        }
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
        let seen = events.iter().any(|event| {
            belongs(event, watch.newest()) && event.kind != PullRequestEventKindV1::Checks
        });
        if watch.pace(events, now_ms) == Pace::Finished
            || !(seen || watch.runs.iter().any(|run| exists(&run.checkout_path)))
        {
            continue;
        }
        let repository = repositories
            .entry(git_common_dir.to_owned())
            .or_insert_with(|| RepositoryWatch {
                git_common_dir: git_common_dir.to_owned(),
                branches: Vec::new(),
            });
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
    use dure_app::{
        AgentIdV1, OperationIdV1, PullRequestEventKindV1, PullRequestEventSubjectV1,
        PullRequestRefV1,
    };

    pub(in crate::pull_requests) fn branch_run(
        run: &str,
        git_common_dir: &str,
        branch: &str,
        started_at_ms: i64,
    ) -> BranchRunV1 {
        BranchRunV1 {
            source: dure_app::PullRequestSourceV1::Run,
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
