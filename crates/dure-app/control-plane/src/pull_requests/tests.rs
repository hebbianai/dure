//! The observer's passes against a scripted host and a real store.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dure_app::{OperationIdV1, PullRequestEventKindV1};
use dure_source_control::forge::{
    ForgeRefusal, ForgeUnavailable, HeadPullRequest, HeadPullRequestQuery, HeadPullRequests,
    MAX_HEAD_BRANCHES,
};
use serde_json::json;
use tempfile::TempDir;

use super::forge::HeadPullRequestsFuture;
use super::watch::tests::branch_run;
use super::*;

const T0: i64 = 1_796_515_200_000; // 2026-12-06T00:00:00Z
const MINUTE: i64 = 60_000;

/// A host that answers from a script and remembers every request.
#[derive(Default)]
struct ScriptedForge {
    /// Pull requests by branch.
    pull_requests: Mutex<BTreeMap<String, Vec<HeadPullRequest>>>,
    /// Refusals by repository.
    refusals: Mutex<BTreeMap<PathBuf, ForgeRefusal>>,
    requests: Mutex<Vec<(PathBuf, Vec<String>)>>,
}

impl ScriptedForge {
    fn show(&self, branch: &str, pull_request: HeadPullRequest) {
        self.pull_requests
            .lock()
            .unwrap()
            .insert(branch.into(), vec![pull_request]);
    }

    fn refuse(&self, repository: &str, refusal: Option<ForgeRefusal>) {
        let mut refusals = self.refusals.lock().unwrap();
        match refusal {
            Some(refusal) => refusals.insert(repository.into(), refusal),
            None => refusals.remove(Path::new(repository)),
        };
    }

    fn requests(&self) -> Vec<(PathBuf, Vec<String>)> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }
}

impl PullRequestForge for ScriptedForge {
    fn head_pull_requests<'a>(
        &'a self,
        repository: &'a Path,
        query: &'a HeadPullRequestQuery,
    ) -> HeadPullRequestsFuture<'a> {
        self.requests
            .lock()
            .unwrap()
            .push((repository.into(), query.branches().to_vec()));
        let answer = match self.refusals.lock().unwrap().get(repository) {
            Some(refusal) => Err(*refusal),
            None => {
                let pull_requests = self.pull_requests.lock().unwrap();
                Ok(HeadPullRequests {
                    repository: "example/app".into(),
                    branches: query
                        .branches()
                        .iter()
                        .map(|branch| {
                            (
                                branch.clone(),
                                pull_requests.get(branch).cloned().unwrap_or_default(),
                            )
                        })
                        .collect(),
                    rate_limit: None,
                })
            }
        };
        Box::pin(async move { answer })
    }
}

fn pull_request(number: u64, merged_at: Option<&str>) -> HeadPullRequest {
    HeadPullRequest {
        number,
        url: format!("https://github.com/example/app/pull/{number}"),
        state: if merged_at.is_some() {
            "MERGED"
        } else {
            "OPEN"
        }
        .into(),
        created_at: "2026-12-06T01:00:00Z".into(),
        merged_at: merged_at.map(Into::into),
        closed_at: merged_at.map(Into::into),
        is_cross_repository: false,
    }
}

fn every_worktree_exists(_: &str) -> bool {
    true
}

async fn pass(
    observer: &mut PullRequestObserver,
    store: &SqliteDomainStore,
    forge: &ScriptedForge,
    observations: &PullRequestObservations,
    runs: &[BranchRunV1],
    now_ms: i64,
) {
    let io = PassIo {
        store,
        forge,
        observations,
        exists: &every_worktree_exists,
    };
    observer.pass(&io, runs.to_vec(), now_ms).await.unwrap();
}

async fn kinds(store: &SqliteDomainStore, run: &str) -> Vec<(PullRequestEventKindV1, u64)> {
    store
        .pull_request_events_of_runs(&[OperationIdV1::new(run).unwrap()])
        .await
        .unwrap()
        .into_iter()
        .map(|record| (record.event.kind, record.event.pull_request.number))
        .collect()
}

#[tokio::test]
async fn a_branch_yields_one_opened_and_one_merged_across_a_backend_restart() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let forge = ScriptedForge::default();
    let observations = PullRequestObservations::default();
    let runs = [branch_run("run", "/app/.git", "agent/fix", T0)];
    let mut observer = PullRequestObserver::default();

    // No pull request yet.
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + MINUTE,
    )
    .await;
    assert!(kinds(&store, "run").await.is_empty());

    forge.show("agent/fix", pull_request(12, None));
    // An active repository is asked again a minute after its last answer.
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + MINUTE + 30_000,
    )
    .await;
    assert!(kinds(&store, "run").await.is_empty());
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 2 * MINUTE,
    )
    .await;
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 3 * MINUTE,
    )
    .await;
    assert_eq!(
        kinds(&store, "run").await,
        [(PullRequestEventKindV1::Opened, 12)]
    );
    assert_eq!(forge.requests().len(), 3);
    store.close().await;

    // A new backend: a fresh schedule over the same store.
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let mut observer = PullRequestObserver::default();
    forge.show("agent/fix", pull_request(12, Some("2026-12-06T02:00:00Z")));
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 4 * MINUTE,
    )
    .await;
    assert_eq!(
        kinds(&store, "run").await,
        [
            (PullRequestEventKindV1::Opened, 12),
            (PullRequestEventKindV1::Merged, 12),
        ]
    );

    // Once merged, the branch is not asked about again, by this backend or
    // the next one.
    forge.requests();
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 60 * MINUTE,
    )
    .await;
    let mut restarted = PullRequestObserver::default();
    pass(
        &mut restarted,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 61 * MINUTE,
    )
    .await;
    assert!(forge.requests().is_empty());
    assert_eq!(kinds(&store, "run").await.len(), 2);
}

#[tokio::test]
async fn only_repositories_with_a_watched_branch_are_asked_about() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let forge = ScriptedForge::default();
    let observations = PullRequestObservations::default();
    let mut observer = PullRequestObserver::default();

    // No recent branch Run: nobody is asked.
    pass(&mut observer, &store, &forge, &observations, &[], T0).await;
    assert!(forge.requests().is_empty());

    // A Run whose worktree is gone and whose branch never had a pull request
    // is not watched; its repository is never asked about.
    let gone = branch_run("gone", "/gone/.git", "agent/gone", T0);
    let kept = branch_run("kept", "/app/.git", "agent/kept", T0);
    let io = PassIo {
        store: &store,
        forge: &forge,
        observations: &observations,
        exists: &|path: &str| path != gone.checkout_path,
    };
    observer
        .pass(&io, vec![gone.clone(), kept.clone()], T0 + MINUTE)
        .await
        .unwrap();
    assert_eq!(
        forge.requests(),
        [(PathBuf::from("/app/.git"), vec!["agent/kept".to_owned()])]
    );
}

#[tokio::test]
async fn a_signed_out_or_rate_limited_host_gives_no_events_and_a_visible_reason() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let forge = ScriptedForge::default();
    let observations = PullRequestObservations::default();
    let mut observer = PullRequestObserver::default();
    let app = branch_run("app", "/app/.git", "agent/app", T0);
    let lib = branch_run("lib", "/lib/.git", "agent/lib", T0);
    forge.show("agent/app", pull_request(12, None));
    forge.show("agent/lib", pull_request(13, None));
    forge.refuse("/app/.git", Some(ForgeUnavailable::NotAuthenticated.into()));
    forge.refuse("/lib/.git", Some(ForgeRefusal::RateLimited));

    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &[app.clone(), lib.clone()],
        T0 + MINUTE,
    )
    .await;

    assert!(kinds(&store, "app").await.is_empty());
    assert!(kinds(&store, "lib").await.is_empty());
    // The notices say why each repository is unobserved and when it is
    // asked again. The rate limit sets that time for both.
    let notices = observations.to_json();
    assert!(notices.contains(&json!({
        "repository": "/app/.git",
        "reason": "not_authenticated",
        "sinceMs": T0 + MINUTE,
        "retryAtMs": T0 + 6 * MINUTE,
    })));
    assert!(notices.contains(&json!({
        "repository": "/lib/.git",
        "reason": "rate_limited",
        "sinceMs": T0 + MINUTE,
        "retryAtMs": T0 + 16 * MINUTE,
    })));

    // The rate limit holds every repository: nothing is asked until it
    // resets, even after sign-in is fixed.
    forge.requests();
    forge.refuse("/app/.git", None);
    forge.refuse("/lib/.git", None);
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &[app.clone(), lib.clone()],
        T0 + 10 * MINUTE,
    )
    .await;
    assert!(forge.requests().is_empty());

    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &[app.clone(), lib.clone()],
        T0 + 16 * MINUTE,
    )
    .await;
    assert_eq!(forge.requests().len(), 2);
    assert_eq!(
        kinds(&store, "app").await,
        [(PullRequestEventKindV1::Opened, 12)]
    );
    assert_eq!(
        kinds(&store, "lib").await,
        [(PullRequestEventKindV1::Opened, 13)]
    );
    assert!(observations.to_json().is_empty());
}

#[tokio::test]
async fn one_pass_sends_at_most_five_requests() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let forge = ScriptedForge::default();
    let observations = PullRequestObservations::default();
    let mut observer = PullRequestObserver::default();
    let runs: Vec<BranchRunV1> = (0..7)
        .map(|index| {
            branch_run(
                &format!("run-{index}"),
                &format!("/repo-{index}/.git"),
                "agent/a",
                T0 + index,
            )
        })
        .collect();

    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + MINUTE,
    )
    .await;
    assert_eq!(forge.requests().len(), MAX_REQUESTS_PER_PASS);
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + MINUTE + 15_000,
    )
    .await;
    assert_eq!(forge.requests().len(), 2);
}

#[tokio::test]
async fn a_repository_with_more_branches_than_one_request_is_asked_in_turns() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let forge = ScriptedForge::default();
    let observations = PullRequestObservations::default();
    let mut observer = PullRequestObserver::default();
    let count = MAX_HEAD_BRANCHES + 3;
    let runs: Vec<BranchRunV1> = (0..count)
        .map(|index| {
            branch_run(
                &format!("run-{index}"),
                "/app/.git",
                &format!("agent/{index}"),
                T0 + index as i64,
            )
        })
        .collect();

    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + MINUTE,
    )
    .await;
    pass(
        &mut observer,
        &store,
        &forge,
        &observations,
        &runs,
        T0 + 2 * MINUTE,
    )
    .await;

    let requests = forge.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].1.len(), MAX_HEAD_BRANCHES);
    assert_eq!(requests[0].1[0], format!("agent/{}", count - 1));
    // The second request starts where the first stopped, so the oldest
    // branches are asked about too.
    assert_eq!(requests[1].1[..3], ["agent/2", "agent/1", "agent/0"]);
    assert!(observations.to_json().is_empty());
}
