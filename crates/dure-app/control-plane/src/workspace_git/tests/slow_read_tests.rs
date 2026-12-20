use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const BRANCH_REF: &str = "refs/heads/agent/feature-x";

fn worktree_list(arguments: &[&str]) -> bool {
    arguments.starts_with(&["worktree", "list"])
}

fn branch_read(arguments: &[&str]) -> bool {
    arguments.starts_with(&["rev-parse"])
        && arguments.last() == Some(&format!("{BRANCH_REF}^{{commit}}").as_str())
}

/// Times out the first `times` reads `picks` chooses, and counts each read it
/// chose.
fn first_reads_time_out(
    times: usize,
    picks: fn(&[&str]) -> bool,
) -> (
    Arc<AtomicUsize>,
    impl Fn(&[&str]) -> bool + Send + Sync + 'static,
) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    (asked, move |arguments: &[&str]| {
        picks(arguments) && counted.fetch_add(1, Ordering::SeqCst) < times
    })
}

/// Changes the repository at once, as another writer would while a read waits.
fn another_writer(root: &Path, arguments: &[&str]) {
    let mut git = std::process::Command::new("git");
    git.arg("-C").arg(root).args(arguments);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            git.env_remove(key);
        }
    }
    assert!(git.status().unwrap().success());
}

#[tokio::test]
async fn a_read_that_timed_out_once_is_asked_again_and_makes_one_checkout() {
    for picks in [worktree_list as fn(&[&str]) -> bool, branch_read] {
        let root = repository().await;
        let request = request(root.path()).await;
        let (asked, times_out) = first_reads_time_out(1, picks);

        let handle = slow_reads::with(
            times_out,
            GitWorkspaceAcquirer::default().acquire(request.clone()),
        )
        .await
        .expect("a read that timed out once must be asked again");

        assert!(asked.load(Ordering::SeqCst) > 1);
        let target = root
            .path()
            .canonicalize()
            .unwrap()
            .join(".worktrees/feature-x");
        assert_eq!(handle.root, target);
        let worktrees = list_worktrees(root.path()).await.unwrap();
        assert_eq!(worktrees.len(), 2, "{worktrees:?}");
        assert_eq!(worktrees[1].path, target);
        assert_eq!(worktrees[1].branch_ref.as_deref(), Some(BRANCH_REF));
        assert!(!worktrees[1].initializing);
    }
}

#[tokio::test]
async fn a_second_timeout_ends_the_wait_and_names_the_read() {
    for (picks, read) in [
        (worktree_list as fn(&[&str]) -> bool, "worktree list"),
        (branch_read, "reference read"),
    ] {
        let root = repository().await;
        let request = request(root.path()).await;
        let (asked, times_out) = first_reads_time_out(2, picks);

        let failure = slow_reads::with(
            times_out,
            GitWorkspaceAcquirer::default().acquire(request.clone()),
        )
        .await
        .expect_err("a read that timed out twice must end the wait");

        assert_eq!(failure.code, "workspace_git_timeout");
        assert_eq!(
            failure.detail.as_deref(),
            Some(format!("Git {read} timed out twice, 20 seconds each").as_str())
        );
        assert_eq!(asked.load(Ordering::SeqCst), 2, "a read is asked twice");
        assert!(!root.path().join(".worktrees/feature-x").exists());
        assert!(
            read_ref(root.path(), &lease_ref(&request.workspace_id))
                .await
                .unwrap()
                .is_none()
        );
        assert!(read_ref(root.path(), BRANCH_REF).await.unwrap().is_none());

        // Retrying the same start once Git answers makes the checkout.
        GitWorkspaceAcquirer::default()
            .acquire(request)
            .await
            .expect("the same start must go through once Git answers");
    }
}

#[tokio::test]
async fn a_branch_that_changed_while_its_read_waited_still_stops_the_checkout() {
    for existing_branch in [false, true] {
        let root = repository().await;
        let mut request = request(root.path()).await;
        // Another writer creates the branch a new one would take, or moves the
        // existing branch away from the commit the plan froze.
        let change: &'static [&'static str] = if existing_branch {
            let base = branch_behind_head(root.path(), "agent/feature-x").await;
            let AgentSpawnWorktreePolicyV1::Dedicated {
                base_commit_sha,
                branch_mode,
                ..
            } = &mut request.policy
            else {
                panic!("dedicated fixture required");
            };
            *base_commit_sha = base;
            *branch_mode = AgentSpawnBranchModeV1::Existing;
            &["branch", "--force", "agent/feature-x", "HEAD"]
        } else {
            &["branch", "agent/feature-x", "HEAD"]
        };
        let head = resolve_base_commit(root.path(), None).await.unwrap();
        let repository_path = root.path().to_path_buf();
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        let times_out = move |arguments: &[&str]| {
            if !branch_read(arguments) || counted.fetch_add(1, Ordering::SeqCst) > 0 {
                return false;
            }
            another_writer(&repository_path, change);
            true
        };

        let failure = slow_reads::with(
            times_out,
            GitWorkspaceAcquirer::default().acquire(request.clone()),
        )
        .await
        .expect_err("a branch that changed must still stop the checkout");

        assert_eq!(failure.code, "workspace_identity_conflict");
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        assert!(!root.path().join(".worktrees/feature-x").exists());
        assert_eq!(list_worktrees(root.path()).await.unwrap().len(), 1);
        assert!(
            read_ref(root.path(), &lease_ref(&request.workspace_id))
                .await
                .unwrap()
                .is_none()
        );
        // The other writer's branch is left as it made it.
        assert_eq!(
            read_ref(root.path(), BRANCH_REF).await.unwrap().as_deref(),
            Some(head.as_str())
        );
    }
}
