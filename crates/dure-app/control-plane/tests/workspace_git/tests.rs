use crate::source::workspace_git::destination::{dedicated_path, ensure_worktree_root};
use crate::source::workspace_git::tests::{branch_behind_head, repository};
use crate::source::workspace_git::*;
use dure_app::{
    AgentSpawnBranchModeV1, AgentSpawnStageDispositionV1, AgentSpawnWorkspaceLeaseV1,
    AgentSpawnWorktreePolicyV1, OperationIdV1, WorkspaceIdV1,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[tokio::test]
async fn release_reads_disable_lazy_fetch_without_changing_workspace_commands() {
    let repo = repository().await;
    let args = [
        "-c",
        r#"alias.probe=!printf '%s' "$GIT_NO_LAZY_FETCH$GIT_ALLOW_PROTOCOL""#,
        "probe",
    ];
    let local = git_output_local(repo.path(), args).await.unwrap();
    let normal = git_output(repo.path(), args, None).await.unwrap();
    assert!(local.status.success() && normal.status.success());
    assert_eq!(local.stdout, b"1none");
    assert!(normal.stdout.is_empty());
}

#[test]
fn checkout_failure_detail_remains_bounded_single_line_evidence() {
    let failure = WorkspaceFailure::with_detail(
        "worktree_git_failed",
        "\n fatal:\0\tunsupported\u{2028}format\r\n",
    );
    assert_eq!(failure.code, "worktree_git_failed");
    assert_eq!(failure.detail.as_deref(), Some("fatal: unsupported format"));
    let long = WorkspaceFailure::with_detail("worktree_git_failed", &"가".repeat(1024));
    assert_eq!(long.code, "worktree_git_failed");
    assert_eq!(long.detail.as_deref(), Some("가".repeat(341).as_str()));
    assert!(
        WorkspaceFailure::with_detail("worktree_git_failed", "\0\n\t")
            .detail
            .is_none()
    );
}

mod cloud_branch_tests;
mod creation_recovery_tests;
mod destination_tests;
mod existing_branch_tests;
mod existing_checkout_tests;
mod lifecycle_tests;
mod membership_tests;
#[cfg(unix)]
mod process_lifetime_tests;
mod slow_read_tests;

async fn request(root: &Path) -> WorkspaceAcquireRequest {
    WorkspaceAcquireRequest {
        project_root: root.to_path_buf(),
        workspace_id: WorkspaceIdV1::new("workspace-fixture").unwrap(),
        registration_id: OperationIdV1::new("spawn-fixture").unwrap(),
        registration: None,
        policy: AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: resolve_base_commit(root, None).await.unwrap(),
            branch: "agent/feature-x".into(),
            branch_mode: Default::default(),
            checkout_path: None,
        },
    }
}

mod checkout_limit {
    use crate::source::workspace_git::process::checkout_limit::LIMIT;
    use std::future::Future;
    use std::time::Duration;

    pub(super) async fn with<T>(limit: Duration, work: impl Future<Output = T>) -> T {
        LIMIT.scope(limit, work).await
    }
}
