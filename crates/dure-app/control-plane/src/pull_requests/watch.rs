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
pub(super) fn branch_run(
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
