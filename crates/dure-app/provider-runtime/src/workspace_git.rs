use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use dure_app::{
    AgentSpawnBranchModeV1, AgentSpawnStageDispositionV1, AgentSpawnWorkspaceLeaseV1,
    AgentSpawnWorktreePolicyV1, GitCheckoutRegistrationV1, OperationIdV1, WorkspaceIdV1,
};
use sha2::{Digest, Sha256};

mod checkout;
mod cloud_branch;
pub(crate) mod destination;
mod existing_checkout;
pub(crate) mod process;
use checkout::{acquire_workspace, resolve_workspace, restore_workspace};
pub(crate) use cloud_branch::bring_branch;
use destination::{
    ensure_worktree_root, prepare_workspace_destination, resolve_workspace_destination,
};
pub use existing_checkout::*;
#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub use process::slow_reads;
use process::{Anchor, GitRead, git_output_bound, git_read};
pub use process::{git_output, git_output_local};

#[derive(Clone, Debug)]
pub struct WorkspaceAcquireRequest {
    pub project_root: PathBuf,
    pub workspace_id: WorkspaceIdV1,
    pub registration_id: OperationIdV1,
    pub registration: Option<GitCheckoutRegistrationV1>,
    pub policy: AgentSpawnWorktreePolicyV1,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceHandle {
    pub root: PathBuf,
    pub disposition: AgentSpawnStageDispositionV1,
    pub lease: Option<AgentSpawnWorkspaceLeaseV1>,
    pub registration: Option<GitCheckoutRegistrationV1>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceFailure {
    pub code: String,
    pub detail: Option<String>,
}

impl WorkspaceFailure {
    fn new(code: &'static str) -> Self {
        Self {
            code: code.into(),
            detail: None,
        }
    }
    pub(crate) fn with_detail(code: &'static str, message: &str) -> Self {
        Self {
            code: code.into(),
            detail: bounded_detail(message),
        }
    }

    /// A cleanup problem says what was left behind. The stage still failed for
    /// its original reason, so the code does not change.
    fn with_cleanup_problem(self, problem: &str) -> Self {
        let evidence = match &self.detail {
            Some(detail) => format!("{detail}; cleanup incomplete: {problem}"),
            None => format!("cleanup incomplete: {problem}"),
        };
        Self {
            detail: bounded_detail(&evidence),
            ..self
        }
    }
}

pub type WorkspaceFuture =
    Pin<Box<dyn Future<Output = Result<WorkspaceHandle, WorkspaceFailure>> + Send + 'static>>;

pub trait WorkspaceAcquirer: Send + Sync {
    fn acquire(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture;
    fn resolve(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture;
}

pub type CreationOwnerFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Says whether the operation behind a creation reservation has ended. An
/// operation it cannot account for counts as still running.
pub trait CreationOwnerLedger: Send + Sync {
    fn has_finished<'a>(&'a self, operation: &'a OperationIdV1) -> CreationOwnerFuture<'a>;
}

/// A checkout reservation's operation is the spawn that made it. Only a spawn
/// the journal records as stopped can have abandoned its reservation; a missing
/// or unreadable receipt proves nothing.
impl CreationOwnerLedger for dure_app_sqlite::SqliteDomainStore {
    fn has_finished<'a>(&'a self, operation: &'a OperationIdV1) -> CreationOwnerFuture<'a> {
        use dure_app::{AgentSpawnJournalStateV1, AgentSpawnJournalStore};
        Box::pin(async move {
            matches!(
                self.agent_spawn_receipt(operation).await,
                Ok(Some(receipt)) if matches!(
                    receipt.state,
                    AgentSpawnJournalStateV1::RetryRequired | AgentSpawnJournalStateV1::Failed
                )
            )
        })
    }
}

/// Without a ledger, a reservation only ever yields to its own operation.
#[derive(Clone, Default)]
pub struct GitWorkspaceAcquirer {
    creation_owners: Option<Arc<dyn CreationOwnerLedger>>,
}

impl GitWorkspaceAcquirer {
    pub fn with_creation_owners(creation_owners: Arc<dyn CreationOwnerLedger>) -> Self {
        Self {
            creation_owners: Some(creation_owners),
        }
    }
}

impl WorkspaceAcquirer for GitWorkspaceAcquirer {
    fn acquire(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        let creation_owners = self.creation_owners.clone();
        Box::pin(async move {
            let request = normalize_workspace_request(request)?;
            let registration_id = request.registration_id.clone();
            let registration = request.registration.clone();
            claim_workspace(
                acquire_workspace(request, creation_owners.as_deref()).await?,
                registration_id,
                registration,
            )
            .await
        })
    }

    fn resolve(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        Box::pin(async move {
            let request = normalize_workspace_request(request)?;
            let registration_id = request.registration_id.clone();
            let registration = request.registration.clone();
            claim_workspace(
                resolve_workspace(request).await?,
                registration_id,
                registration,
            )
            .await
        })
    }
}

fn normalize_workspace_request(
    mut request: WorkspaceAcquireRequest,
) -> Result<WorkspaceAcquireRequest, WorkspaceFailure> {
    request.project_root = canonical_project_root(&request)?;
    if request.registration.is_none()
        && let AgentSpawnWorktreePolicyV1::ExistingCheckout { instance, .. } = &request.policy
    {
        request.registration = Some(GitCheckoutRegistrationV1 {
            repository_path: request.project_root.to_string_lossy().into_owned(),
            instance: instance.clone(),
        });
    }
    Ok(request)
}

/// Bring back a Dure-owned checkout at its original path. Creation commits the
/// registration's claim, so the caller retires that claim when it removes it.
pub async fn restore_owned_checkout(
    request: WorkspaceAcquireRequest,
) -> Result<PathBuf, WorkspaceFailure> {
    let request = normalize_workspace_request(request)?;
    Ok(restore_workspace(request).await?.root)
}

/// The workspace ref keeps the launch commit reachable for wake. Verify it
/// and compare the branch tip in one transaction so a concurrent commit wins.
pub async fn remove_untouched_branch(
    repository: &Path,
    workspace_id: &WorkspaceIdV1,
    branch: &str,
    start: &str,
) {
    let reference = format!("refs/heads/{branch}");
    if !matches!(read_ref(repository, &reference).await, Ok(Some(tip)) if tip == start) {
        return;
    }
    let Ok(entries) = list_worktrees(repository).await else {
        return;
    };
    if entries
        .iter()
        .any(|entry| entry.branch_ref.as_deref() == Some(&reference))
    {
        return;
    }
    let lease = lease_ref(workspace_id);
    let transaction = format!("verify {lease} {start}\ndelete {reference} {start}\n");
    let _ = git_output(
        repository,
        ["update-ref", "--no-deref", "--stdin"],
        Some(transaction.as_bytes()),
    )
    .await;
}

async fn claim_workspace(
    mut handle: WorkspaceHandle,
    registration_id: OperationIdV1,
    registration: Option<GitCheckoutRegistrationV1>,
) -> Result<WorkspaceHandle, WorkspaceFailure> {
    tokio::task::spawn_blocking(move || {
        handle.registration = dure_git_checkout::claim_git_checkout_registration(
            &handle.root,
            &registration_id,
            registration.as_ref(),
        )
        .map_err(|error| WorkspaceFailure::with_detail(error.code, &error.message))?;
        Ok(handle)
    })
    .await
    .map_err(|_| WorkspaceFailure::new("workspace_claim_unavailable"))?
}

/// Kept in sync with the spawn receipt's MAX_ERROR_DETAIL_BYTES.
pub const DETAIL_BYTES: usize = 1024;

/// The existing receipt accepts one line of evidence, at most 1024 UTF-8
/// bytes. Diagnostic prose never determines the machine code.
pub fn bounded_detail(message: &str) -> Option<String> {
    let mut detail = String::new();
    for word in message.split(|character: char| character.is_whitespace() || character.is_control())
    {
        if word.is_empty() {
            continue;
        }
        if !detail.is_empty() && detail.len() < DETAIL_BYTES {
            detail.push(' ');
        }
        for character in word.chars() {
            if detail.len() + character.len_utf8() > DETAIL_BYTES {
                return Some(detail.trim_end().into());
            }
            detail.push(character);
        }
    }
    (!detail.is_empty()).then_some(detail)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorktreeEntry {
    pub(crate) path: PathBuf,
    head: String,
    pub(crate) branch_ref: Option<String>,
    /// Git still holds its own lock from a `worktree add` that never finished.
    pub(crate) initializing: bool,
}

pub async fn resolve_base_commit(
    project_root: &Path,
    requested: Option<&str>,
) -> Result<String, String> {
    let revision = requested.unwrap_or("HEAD");
    let object = format!("{revision}^{{commit}}");
    let output = git_output(
        project_root,
        ["rev-parse", "--verify", object.as_str()],
        None,
    )
    .await
    // Git itself failed: that says nothing about the commit.
    .map_err(|failure| failure.code)?;
    if !output.status.success() {
        return Err("agent_spawn_worktree_base_invalid".into());
    }
    let resolved = single_line(&output.stdout)
        .ok_or_else(|| "agent_spawn_worktree_base_invalid".to_string())?;
    if requested.is_some_and(|requested| requested != resolved) {
        return Err("agent_spawn_worktree_base_invalid".into());
    }
    Ok(resolved.into())
}

/// Whether HEAD is a branch that has no commit yet, so that no worktree can
/// start from it. A HEAD that Git can't read isn't one.
pub async fn has_no_commit(project_root: &Path) -> bool {
    let Ok(head) = git_output(project_root, ["symbolic-ref", "--quiet", "HEAD"], None).await else {
        return false;
    };
    let Some(branch) = single_line(&head.stdout).filter(|_| head.status.success()) else {
        return false;
    };
    let Ok(found) = git_output(
        project_root,
        ["for-each-ref", "--count=1", "--format=%(refname)", branch],
        None,
    )
    .await
    else {
        return false;
    };
    found.status.success() && found.stdout.is_empty() && found.stderr.is_empty()
}

pub async fn resolve_branch_base(project_root: &Path, branch: &str) -> Result<String, String> {
    let commit = read_ref(project_root, &format!("refs/heads/{branch}"))
        .await
        .map_err(|failure| failure.code)?
        .ok_or_else(|| "agent_spawn_worktree_base_invalid".to_string())?;
    resolve_base_commit(project_root, Some(&commit)).await
}

/// `new_plan` is false when the idempotency key already has a receipt: its
/// own apply may have created the branch, and the replay must still return
/// that plan. A new plan that would create a branch the repository already
/// has is refused here, before a Run is recorded under its name; the
/// worktree stage would otherwise stop at `workspace_identity_conflict`.
pub async fn validate_preview_policy(
    project_root: &Path,
    policy: &AgentSpawnWorktreePolicyV1,
    new_plan: bool,
) -> Result<(), String> {
    let (base_commit_sha, branch, branch_mode) = match policy {
        AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha,
            branch,
            branch_mode,
            ..
        } => (base_commit_sha, branch, branch_mode),
        AgentSpawnWorktreePolicyV1::Cloud { .. }
        | AgentSpawnWorktreePolicyV1::ProjectRoot
        | AgentSpawnWorktreePolicyV1::ExistingCheckout { .. }
        | AgentSpawnWorktreePolicyV1::ExistingWorkspace { .. } => return Ok(()),
    };
    validate_branch(project_root, branch)
        .await
        .map_err(|failure| match failure.code.as_str() {
            "workspace_branch_invalid" => "agent_spawn_worktree_branch_invalid".to_string(),
            _ => failure.code,
        })?;
    resolve_base_commit(project_root, Some(base_commit_sha)).await?;
    if new_plan
        && *branch_mode == AgentSpawnBranchModeV1::Create
        && read_ref(project_root, &format!("refs/heads/{branch}"))
            .await
            .map_err(|failure| failure.code)?
            .is_some()
    {
        return Err(AGENT_SPAWN_WORKTREE_BRANCH_EXISTS.into());
    }
    Ok(())
}

pub const AGENT_SPAWN_WORKTREE_BRANCH_EXISTS: &str = "agent_spawn_worktree_branch_exists";

pub(crate) fn canonical_project_root(
    request: &WorkspaceAcquireRequest,
) -> Result<PathBuf, WorkspaceFailure> {
    if !request.project_root.is_absolute()
        || !request.project_root.is_dir()
        || request.project_root.to_str().is_none()
    {
        return Err(WorkspaceFailure::new("workspace_project_root_invalid"));
    }
    dunce::canonicalize(&request.project_root)
        .map_err(|_| WorkspaceFailure::new("workspace_project_root_invalid"))
}

fn project_root_handle(root: PathBuf) -> WorkspaceHandle {
    WorkspaceHandle {
        root,
        disposition: AgentSpawnStageDispositionV1::AdoptedExisting,
        lease: None,
        registration: None,
    }
}

fn dedicated_handle(root: PathBuf, lease: AgentSpawnWorkspaceLeaseV1) -> WorkspaceHandle {
    WorkspaceHandle {
        root,
        disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
        lease: Some(lease),
        registration: None,
    }
}

fn is_exact_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && dunce::canonicalize(path).is_ok_and(|canonical| canonical == path)
    })
}

pub(crate) fn lease_ref(workspace_id: &WorkspaceIdV1) -> String {
    let digest = Sha256::digest(workspace_id.as_str().as_bytes());
    format!("refs/dure/workspaces/{digest:x}")
}

async fn validate_branch(project_root: &Path, branch: &str) -> Result<(), WorkspaceFailure> {
    let output = git_output(project_root, ["check-ref-format", "--branch", branch], None).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(WorkspaceFailure::new("workspace_branch_invalid"))
    }
}

pub(crate) async fn read_ref(
    project_root: &Path,
    reference: &str,
) -> Result<Option<String>, WorkspaceFailure> {
    let object = format!("{reference}^{{commit}}");
    let output = git_read(
        project_root,
        GitRead::Reference {
            object: object.as_str(),
        },
    )
    .await?;
    if output.status.success() {
        return single_line(&output.stdout)
            .map(str::to_string)
            .ok_or_else(|| WorkspaceFailure::new("workspace_repository_response_invalid"))
            .map(Some);
    }
    if output.status.code() == Some(1) && output.stdout.is_empty() {
        return Ok(None);
    }
    Err(WorkspaceFailure::new("workspace_repository_unavailable"))
}

pub(crate) async fn create_ownership_refs(
    project_root: &Path,
    lease_ref: &str,
    branch_ref: &str,
    base_commit_sha: &str,
    branch_mode: AgentSpawnBranchModeV1,
    anchors: &[Anchor<'_>],
) -> Result<(), WorkspaceFailure> {
    let branch_action = match branch_mode {
        AgentSpawnBranchModeV1::Create => "create",
        AgentSpawnBranchModeV1::Existing => "verify",
    };
    let transaction = format!(
        "start\ncreate {lease_ref} {base_commit_sha}\n{branch_action} {branch_ref} {base_commit_sha}\nprepare\ncommit\n"
    );
    let output = git_output_bound(
        project_root,
        ["update-ref", "--stdin"],
        Some(transaction.as_bytes()),
        anchors,
    )
    .await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(WorkspaceFailure::new("workspace_identity_conflict"))
    }
}

pub(crate) async fn list_worktrees(
    project_root: &Path,
) -> Result<Vec<WorktreeEntry>, WorkspaceFailure> {
    let output = git_read(project_root, GitRead::WorktreeList).await?;
    if !output.status.success() {
        return Err(WorkspaceFailure::new("workspace_repository_unavailable"));
    }
    parse_worktrees(&output.stdout)
}

fn parse_worktrees(source: &[u8]) -> Result<Vec<WorktreeEntry>, WorkspaceFailure> {
    let mut entries = Vec::new();
    let mut path = None;
    let mut head = None;
    let mut branch_ref = None;
    let mut initializing = false;
    for field in source.split(|byte| *byte == 0) {
        if field.is_empty() {
            if let Some(path) = path.take() {
                entries.push(WorktreeEntry {
                    path,
                    head: head.take().ok_or_else(|| {
                        WorkspaceFailure::new("workspace_repository_response_invalid")
                    })?,
                    branch_ref: branch_ref.take(),
                    initializing: std::mem::take(&mut initializing),
                });
            }
            continue;
        }
        let field = std::str::from_utf8(field)
            .map_err(|_| WorkspaceFailure::new("workspace_repository_response_invalid"))?;
        if let Some(value) = field.strip_prefix("worktree ") {
            if path.is_some() {
                return Err(WorkspaceFailure::new(
                    "workspace_repository_response_invalid",
                ));
            }
            path = Some(PathBuf::from(value));
        } else if let Some(value) = field.strip_prefix("HEAD ") {
            head = Some(value.into());
        } else if let Some(value) = field.strip_prefix("branch ") {
            branch_ref = Some(value.into());
        } else if field == "locked initializing" {
            initializing = true;
        }
    }
    if path.is_some() || head.is_some() || branch_ref.is_some() {
        return Err(WorkspaceFailure::new(
            "workspace_repository_response_invalid",
        ));
    }
    Ok(entries)
}

fn single_line(source: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(source)
        .ok()?
        .trim_end_matches(['\r', '\n']);
    (!text.is_empty() && !text.contains(['\r', '\n'])).then_some(text)
}

#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub mod tests {
    use super::*;

    pub mod existing_checkout_tests {
        use super::*;
        use dure_app::{GitCheckoutCaptureRequestV1, GitCheckoutReferenceV1};
        use dure_git_checkout::capture_git_checkout_instance;

        pub async fn selected_checkout(root: &Path) -> GitCheckoutReferenceV1 {
            let root = dunce::canonicalize(root).unwrap();
            let checkout = root.join("preexisting-checkout");
            assert!(
                git_output(
                    &root,
                    [
                        "worktree",
                        "add",
                        "-b",
                        "user/work",
                        checkout.to_str().unwrap(),
                        "HEAD"
                    ],
                    None,
                )
                .await
                .unwrap()
                .status
                .success()
            );
            let instance = capture_git_checkout_instance(&GitCheckoutCaptureRequestV1 {
                repository_path: root.to_str().unwrap().into(),
                checkout_path: checkout.to_str().unwrap().into(),
            })
            .unwrap();
            GitCheckoutReferenceV1 {
                canonical_path: instance.canonical_path,
                git_common_dir: instance.git_common_dir,
                git_dir: instance.git_dir,
                branch: "user/work".into(),
                head: resolve_base_commit(&checkout, None).await.unwrap(),
            }
        }
    }

    pub async fn repository() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for arguments in [
            vec!["init"],
            vec!["config", "user.email", "fixture@example.test"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "commit.gpgsign", "false"],
            vec!["config", "core.hooksPath", "/dev/null"],
            // Git for Windows would write CRLF into checkouts.
            vec!["config", "core.autocrlf", "false"],
        ] {
            assert!(
                git_output(root.path(), arguments, None)
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        }
        std::fs::write(root.path().join("README.md"), "fixture\n").unwrap();
        for arguments in [vec!["add", "README.md"], vec!["commit", "-m", "fixture"]] {
            assert!(
                git_output(root.path(), arguments, None)
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        }
        root
    }

    pub async fn branch_behind_head(root: &Path, branch: &str) -> String {
        let base = resolve_base_commit(root, None).await.unwrap();
        for arguments in [
            vec!["branch", branch, &base],
            vec!["commit", "--allow-empty", "-m", "advance primary checkout"],
        ] {
            assert!(
                git_output(root, arguments, None)
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        }
        assert_ne!(resolve_base_commit(root, None).await.unwrap(), base);
        base
    }
}

#[cfg(all(test, unix))]
mod without_git_tests {
    use super::{
        AgentSpawnBranchModeV1, AgentSpawnWorktreePolicyV1, resolve_base_commit,
        validate_preview_policy,
    };

    const CHILD: &str = "DURE_TEST_WITHOUT_GIT";

    fn policy(branch: &str) -> AgentSpawnWorktreePolicyV1 {
        AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: "0".repeat(40),
            branch: branch.into(),
            branch_mode: AgentSpawnBranchModeV1::Create,
            checkout_path: None,
        }
    }

    /// Runs itself again with an empty search path: this process keeps its own,
    /// which other tests use.
    #[tokio::test]
    async fn a_missing_git_is_not_taken_for_a_missing_commit() {
        let folder = tempfile::tempdir().unwrap();
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(
                resolve_base_commit(folder.path(), None).await,
                Err("workspace_git_unavailable".into())
            );
            assert_eq!(
                validate_preview_policy(folder.path(), &policy("agent/work"), true).await,
                Err("workspace_git_unavailable".into())
            );
            return;
        }
        // Git answers here, and there is no commit.
        assert_eq!(
            resolve_base_commit(folder.path(), None).await,
            Err("agent_spawn_worktree_base_invalid".into())
        );
        assert_eq!(
            validate_preview_policy(folder.path(), &policy("not a branch"), true).await,
            Err("agent_spawn_worktree_branch_invalid".into())
        );
        // Another crate's tests include this file under a path of their own.
        let (_, module) = module_path!().split_once("::").unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(format!(
                "{module}::a_missing_git_is_not_taken_for_a_missing_commit"
            ))
            .env("PATH", folder.path())
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
    }
}
