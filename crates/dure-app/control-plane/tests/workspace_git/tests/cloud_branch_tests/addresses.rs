use super::*;
use dure_app::{AgentCloudRepositoryV1 as Repository, AgentCloudResultV1};
use std::io::Write;
use std::process::{Command, Stdio};

const KNOWN: &str = "known@example.com";
const NEW: &str = "new@example.org";

async fn commit(root: &Path, author: &str, committer: &str, message: &str) -> String {
    let mut child = Command::new("git")
        .current_dir(root)
        .args(["commit", "-q", "--allow-empty", "--no-gpg-sign", "-F", "-"])
        .env("GIT_AUTHOR_NAME", "Author")
        .env("GIT_AUTHOR_EMAIL", author)
        .env("GIT_COMMITTER_NAME", "Committer")
        .env("GIT_COMMITTER_EMAIL", committer)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(message.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    git(root, &["rev-parse", "HEAD"]).await
}

// The remote's HEAD stays on trunk while its cloud branch moves.
async fn clone_trunk() -> (tempfile::TempDir, tempfile::TempDir) {
    let origin = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "-q", "-b", "trunk"]).await;
    commit(
        origin.path(),
        KNOWN,
        "owner@example.com",
        "start\n\nSigned-off-by: A <first@example.org>\nCo-Authored-By: B <second@example.org>",
    )
    .await;
    git(
        root.path(),
        &["clone", "-q", origin.path().to_str().unwrap(), "."],
    )
    .await;
    (root, origin)
}

async fn result(root: &Path, tip: &str, repository: Repository) -> AgentCloudResultV1 {
    super::super::bring_branch(root, BRANCH, tip, repository, Default::default()).await
}

#[tokio::test]
async fn only_the_agents_commits_count_even_with_a_stale_project() {
    let (root, origin) = clone_trunk().await;
    let (root, origin) = (root.path(), origin.path());
    let stale = git(root, &["rev-parse", "origin/trunk"]).await;
    commit(
        origin,
        "merged@example.org",
        KNOWN,
        "merged since the clone",
    )
    .await;
    git(origin, &["checkout", "-qb", BRANCH]).await;
    let clean = commit(
        origin,
        "merged@example.org",
        KNOWN,
        "uses an address on trunk",
    )
    .await;
    git(origin, &["checkout", "-q", "trunk"]).await;
    let found = result(root, &clean, Repository::Public).await;
    assert_eq!(found.state, State::Here);
    assert_eq!(found.address_warning, None);
    assert_eq!(git(root, &["rev-parse", "origin/trunk"]).await, stale);
    git(origin, &["checkout", "-qb", "team"]).await;
    commit(origin, "team@example.org", KNOWN, "someone else's branch").await;
    git(
        root,
        &["fetch", "-q", "origin", "team:refs/remotes/origin/team"],
    )
    .await;
    git(origin, &["checkout", "-qB", BRANCH]).await;
    let author = commit(origin, NEW, KNOWN, "author").await;
    let committer = commit(origin, KNOWN, NEW, "committer").await;
    let coauthor = commit(
        origin,
        KNOWN,
        KNOWN,
        "a\n\ncO-AuThOrEd-By: Someone <new@example.org>",
    )
    .await;
    let signer = commit(
        origin,
        KNOWN,
        KNOWN,
        "b\n\nsIGNED-oFF-bY: Someone <new@example.org>",
    )
    .await;
    git(origin, &["checkout", "-q", "trunk"]).await;
    // Even the agent's tip may already have been fetched by the project.
    let tracking = format!("refs/remotes/origin/{BRANCH}");
    git(
        root,
        &["fetch", "-q", "origin", &format!("+{BRANCH}:{tracking}")],
    )
    .await;
    let found = result(root, &signer, Repository::Public).await;
    assert_eq!(found.state, State::Here);
    let warning = found.address_warning.as_ref().unwrap();
    assert_eq!(warning.repository, Repository::Public);
    assert_eq!(warning.count, 4);
    assert_eq!(warning.commits, [signer, coauthor, committer, author]);
    assert_eq!(git(root, &["rev-parse", "origin/trunk"]).await, stale);
    assert!(!found.summary().contains('@'));
    assert!(!format!("{found:?}").contains('@'));
    assert!(!serde_json::to_string(&found).unwrap().contains('@'));
}

#[tokio::test]
async fn default_history_covers_both_identities_and_both_trailers() {
    let (root, origin) = clone_trunk().await;
    let (root, origin) = (root.path(), origin.path());
    git(origin, &["checkout", "-qb", BRANCH]).await;
    let tip = commit(origin, "KNOWN@EXAMPLE.COM", "owner@example.com",
        "work\n\nSigned-off-by: Body <new@example.org>\n\nMore text.\n\nCo-authored-by: A <First@example.org>\nSigned-off-by: B <second@example.org>").await;
    git(origin, &["checkout", "-q", "trunk"]).await;
    // A missing remote HEAD falls back to the clone's origin/HEAD.
    for head in ["refs/heads/trunk", "refs/heads/missing"] {
        git(origin, &["symbolic-ref", "HEAD", head]).await;
        let found = result(root, &tip, Repository::Unknown).await;
        assert_eq!(found.state, State::Here);
        assert_eq!(found.address_warning, None);
    }
    // Git knows the agent's branch as pushed, and nothing else stays behind.
    assert_eq!(
        git(root, &["rev-parse", &format!("origin/{BRANCH}")]).await,
        tip
    );
    assert_eq!(
        git(root, &["for-each-ref", "refs/dure/cloud-default"]).await,
        ""
    );
}

#[tokio::test]
async fn a_fetched_tip_counts_even_when_the_local_branch_cannot_move() {
    let (root, origin) = clone_trunk().await;
    let (root, origin) = (root.path(), origin.path());
    git(root, &["checkout", "-qb", BRANCH]).await;
    let absent = git(root, &["rev-parse", "HEAD"]).await;
    let missing = result(root, &absent, Repository::Public).await;
    assert_eq!(missing.state, State::NotFetched);
    assert_eq!(missing.address_warning, None);
    assert_eq!(
        git(root, &["for-each-ref", "refs/dure/cloud-default"]).await,
        ""
    );
    git(origin, &["checkout", "-qb", BRANCH]).await;
    let tip = commit(origin, NEW, NEW, "both roles").await;
    git(origin, &["checkout", "-q", "trunk"]).await;
    let different = result(root, &absent, Repository::Public).await;
    assert_eq!(different.state, State::Different);
    assert_eq!(different.address_warning, None);
    assert_eq!(
        git(root, &["for-each-ref", "refs/dure/cloud-default"]).await,
        ""
    );
    for state in [State::CheckedOut, State::OwnCommits] {
        let found = result(root, &tip, Repository::Internal).await;
        assert_eq!(found.state, state);
        assert!(found.summary().contains("1 commit"));
        assert_eq!(
            found.address_warning.unwrap().commits,
            std::slice::from_ref(&tip)
        );
        let repeated = super::super::bring_branch(
            root,
            BRANCH,
            &tip,
            Repository::Internal,
            [tip.clone()].into(),
        )
        .await;
        assert_eq!(repeated.state, state);
        assert_eq!(repeated.address_warning, None);
        commit(root, KNOWN, KNOWN, "local").await;
    }
}

#[tokio::test]
async fn private_branches_skip_the_check_and_public_findings_keep_twenty_ids() {
    let (root, origin) = clone_trunk().await;
    let (root, origin) = (root.path(), origin.path());
    git(origin, &["checkout", "-qb", BRANCH]).await;
    let mut commits = Vec::new();
    for _ in 0..22 {
        commits.push(commit(origin, NEW, KNOWN, "work").await);
    }
    git(origin, &["checkout", "-q", "trunk"]).await;
    let tip = commits.last().unwrap();
    let private = result(root, tip, Repository::Private).await;
    assert_eq!(private.state, State::Here);
    assert_eq!(private.address_warning, None);
    assert_eq!(
        git(root, &["for-each-ref", "refs/dure/cloud-default"]).await,
        ""
    );
    let public = result(root, tip, Repository::Public).await;
    let warning = public.address_warning.unwrap();
    assert_eq!(warning.count, 22);
    assert_eq!(
        warning.commits,
        commits.into_iter().rev().take(20).collect::<Vec<_>>()
    );
}
