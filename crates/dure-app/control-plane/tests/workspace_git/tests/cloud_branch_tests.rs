use super::*;
use dure_app::AgentCloudResultStateV1 as State;

const BRANCH: &str = "codex/dure-sample";

mod addresses;

async fn bring_branch(root: &Path, branch: &str, commit: &str) -> State {
    super::bring_branch(
        root,
        branch,
        commit,
        dure_app::AgentCloudRepositoryV1::Private,
        Default::default(),
    )
    .await
    .state
}

async fn git(root: &Path, arguments: &[&str]) -> String {
    let output = git_output(root, arguments, None).await.unwrap();
    assert!(output.status.success(), "{arguments:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A project and its origin, a repository of its own that `push` moves on.
async fn project() -> (tempfile::TempDir, tempfile::TempDir) {
    let (root, origin) = (repository().await, repository().await);
    git(
        root.path(),
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    )
    .await;
    (root, origin)
}

/// Commits on origin's branch, as an agent in the cloud does.
async fn push(origin: &Path) -> String {
    git(origin, &["checkout", "-q", "-B", BRANCH]).await;
    git(
        origin,
        &["commit", "-q", "--allow-empty", "-m", "cloud work"],
    )
    .await;
    git(origin, &["rev-parse", "HEAD"]).await
}

async fn local(root: &Path) -> Option<String> {
    read_ref(root, &format!("refs/heads/{BRANCH}"))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_pushed_branch_comes_back_and_a_correction_moves_it_forward() {
    let (root, origin) = project().await;
    let checkout = git(root.path(), &["symbolic-ref", "HEAD"]).await;
    for _ in 0..2 {
        let commit = push(origin.path()).await;
        for _ in 0..2 {
            assert_eq!(
                bring_branch(root.path(), BRANCH, &commit).await,
                State::Here
            );
            assert_eq!(local(root.path()).await, Some(commit.clone()));
        }
    }
    assert_eq!(git(root.path(), &["symbolic-ref", "HEAD"]).await, checkout);
    assert_eq!(git(root.path(), &["status", "--porcelain"]).await, "");
}

#[tokio::test]
async fn only_the_named_commit_is_taken() {
    let (root, origin) = project().await;
    let named = push(origin.path()).await;
    push(origin.path()).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &named).await,
        State::Different
    );
    assert_eq!(local(root.path()).await, None);
}

#[tokio::test]
async fn a_branch_that_is_not_on_origin_is_not_fetched() {
    let (root, origin) = project().await;
    let commit = git(origin.path(), &["rev-parse", "HEAD"]).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &commit).await,
        State::NotFetched
    );
    assert_eq!(local(root.path()).await, None);
}

#[tokio::test]
async fn a_local_branch_with_its_own_commits_or_a_checkout_stays_as_it_is() {
    let (root, origin) = project().await;
    let first = push(origin.path()).await;
    assert_eq!(bring_branch(root.path(), BRANCH, &first).await, State::Here);
    let next = push(origin.path()).await;
    git(root.path(), &["checkout", "-q", BRANCH]).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &next).await,
        State::CheckedOut
    );
    assert_eq!(local(root.path()).await, Some(first));
    git(
        root.path(),
        &["commit", "-q", "--allow-empty", "-m", "own work"],
    )
    .await;
    let own = local(root.path()).await;
    // Its commits keep it, checked out or not.
    for _ in 0..2 {
        assert_eq!(
            bring_branch(root.path(), BRANCH, &next).await,
            State::OwnCommits
        );
        git(root.path(), &["checkout", "-q", "--detach"]).await;
    }
    assert_eq!(local(root.path()).await, own);
}

#[tokio::test]
async fn an_amended_push_replaces_only_what_dure_gave_the_branch() {
    let (root, origin) = project().await;
    let first = push(origin.path()).await;
    assert_eq!(bring_branch(root.path(), BRANCH, &first).await, State::Here);
    let amend = ["commit", "-q", "--amend", "--allow-empty", "-m", "amended"];
    git(origin.path(), &amend).await;
    let amended = git(origin.path(), &["rev-parse", "HEAD"]).await;
    // While it is checked out it stays, and moves once it is free again.
    git(root.path(), &["checkout", "-q", BRANCH]).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &amended).await,
        State::CheckedOut
    );
    git(root.path(), &["checkout", "-q", "--detach"]).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &amended).await,
        State::Here
    );
    assert_eq!(local(root.path()).await, Some(amended));
}

#[tokio::test]
async fn a_branch_name_that_is_taken_is_no_branch_of_that_name() {
    let (root, origin) = project().await;
    let commit = push(origin.path()).await;
    git(root.path(), &["branch", "codex"]).await;
    assert_eq!(
        bring_branch(root.path(), BRANCH, &commit).await,
        State::NotFetched
    );
}
