use super::*;
use dure_app::{GitCheckoutCaptureRequestV1, GitCheckoutReferenceV1};

/// Normalize a selection once. Subsequent claims use the frozen incarnation,
/// not mutable HEAD or branch values that may legitimately advance during work.
pub(crate) async fn capture_existing_checkout(
    project_root: &Path,
    reference: GitCheckoutReferenceV1,
) -> Result<AgentSpawnWorktreePolicyV1, String> {
    let policy = capture_existing_checkout_at(project_root, &reference.canonical_path).await?;
    if frozen_checkout_reference(&policy).as_ref() != Some(&reference) {
        return Err("worktree_identity_changed".into());
    }
    Ok(policy)
}

/// Select the project's linked worktree whose root folder is `checkout_path`,
/// for a caller that names it without observing Git. This observation is the
/// one the plan freezes, as a reference selection's is.
pub(crate) async fn capture_existing_checkout_at(
    project_root: &Path,
    checkout_path: &str,
) -> Result<AgentSpawnWorktreePolicyV1, String> {
    let capture = GitCheckoutCaptureRequestV1 {
        repository_path: project_root.to_string_lossy().into_owned(),
        checkout_path: checkout_path.to_owned(),
    };
    let instance = tokio::task::spawn_blocking(move || {
        dure_git_checkout::capture_git_checkout_instance(&capture)
    })
    .await
    .map_err(|_| "workspace_claim_unavailable".to_string())?
    .map_err(|error| error.code.to_string())?;
    let entry = list_worktrees(project_root)
        .await
        .map_err(|error| error.code)?
        .into_iter()
        .find(|entry| entry.path == Path::new(&instance.canonical_path))
        .ok_or_else(|| "worktree_not_registered".to_string())?;
    let branch = entry
        .branch_ref
        .as_deref()
        .and_then(|branch| branch.strip_prefix("refs/heads/"))
        .unwrap_or("(detached)");
    Ok(AgentSpawnWorktreePolicyV1::ExistingCheckout {
        instance,
        branch: branch.into(),
        base_commit_sha: entry.head,
    })
}

/// The selection an existing-checkout plan froze.
pub(crate) fn frozen_checkout_reference(
    policy: &AgentSpawnWorktreePolicyV1,
) -> Option<GitCheckoutReferenceV1> {
    let AgentSpawnWorktreePolicyV1::ExistingCheckout {
        instance,
        branch,
        base_commit_sha,
    } = policy
    else {
        return None;
    };
    Some(GitCheckoutReferenceV1 {
        canonical_path: instance.canonical_path.clone(),
        git_common_dir: instance.git_common_dir.clone(),
        git_dir: instance.git_dir.clone(),
        branch: branch.clone(),
        head: base_commit_sha.clone(),
    })
}

/// Whether an existing-checkout plan froze the worktree rooted at `path`.
/// Only the folder is compared, so a retry still matches after work moved
/// the checkout's branch or HEAD.
pub(crate) fn frozen_checkout_root_is(policy: &AgentSpawnWorktreePolicyV1, path: &str) -> bool {
    frozen_checkout_reference(policy).is_some_and(|reference| {
        reference.canonical_path == path
            || std::fs::canonicalize(path)
                .is_ok_and(|canonical| canonical == Path::new(&reference.canonical_path))
    })
}

/// The worktree inside the checkout at `root`, other than that one, which
/// holds `folder`. A folder without a repository has none.
pub(crate) async fn linked_worktree_of(
    root: &Path,
    folder: &Path,
) -> Result<Option<PathBuf>, String> {
    if root
        .join(".git")
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    Ok(list_worktrees(root)
        .await
        .map_err(|failure| failure.code)?
        .into_iter()
        .map(|entry| entry.path)
        .filter(|path| path != root && path.starts_with(root) && folder.starts_with(path))
        .max_by_key(|path| path.components().count()))
}
