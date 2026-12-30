//! The Agent's runtime workspace and folder, and why a transition step cannot
//! use them.
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use dure_app::{AgentRuntimeSelectionV1, DomainStore};

use super::{ServiceState, store_error};

pub(crate) const WORKSPACE_UNAVAILABLE: &str = "agent_runtime_workspace_unavailable";

/// Whether `error` refuses the Agent's workspace, with or without the detail
/// naming what is missing.
pub(crate) fn is_workspace_unavailable(error: &str) -> bool {
    error.split(':').next() == Some(WORKSPACE_UNAVAILABLE)
}

/// Why [`runtime_workspace`] refused. Each message starts with a stable code,
/// and a refused workspace names what is missing after
/// [`WORKSPACE_UNAVAILABLE`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeWorkspaceError {
    /// The Agent's own folder is gone while its project checkout is still
    /// there, so it was removed rather than briefly out of reach: an unmounted
    /// volume takes the project checkout with it. Retrying cannot bring it
    /// back; only an owner that restores the checkout can.
    FolderRemoved(String),
    /// Any other refusal, including a folder that may come back.
    Other(String),
}

impl RuntimeWorkspaceError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::FolderRemoved(message) | Self::Other(message) => message,
        }
    }
}

impl From<String> for RuntimeWorkspaceError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<RuntimeWorkspaceError> for String {
    fn from(error: RuntimeWorkspaceError) -> Self {
        match error {
            RuntimeWorkspaceError::FolderRemoved(message)
            | RuntimeWorkspaceError::Other(message) => message,
        }
    }
}

/// The Agent's runtime workspace and folder.
pub(crate) async fn runtime_workspace(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
) -> Result<(String, PathBuf), RuntimeWorkspaceError> {
    let agent = state
        .store
        .agent(&source.agent_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_runtime_agent_unavailable".to_string())?;
    if agent.provider_id != source.provider_id {
        return Err("agent_runtime_selection_stale".to_string().into());
    }
    let workspace = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            format!(
                "{WORKSPACE_UNAVAILABLE}: the backend has no record of workspace {}",
                agent.workspace_id.as_str()
            )
        })?;
    let project = state
        .store
        .project(&workspace.project_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            format!(
                "{WORKSPACE_UNAVAILABLE}: the backend has no record of project {}",
                workspace.project_id.as_str()
            )
        })?;
    let runtime_workspace_id = dure_app::agent_bootstrap_runtime_workspace(
        &agent.agent_id,
        &workspace.workspace_id,
        &project.project_id,
    )
    .map_err(|_| "agent_checkpoint_binding_identity_mismatch".to_string())?
    .unwrap_or(workspace.workspace_id);
    let root = PathBuf::from(workspace.root_path);
    agent_folder(&root, Path::new(&project.root_path))?;
    Ok((runtime_workspace_id.as_str().into(), root))
}

/// Checks that the Agent's folder is a usable directory, and tells a removed
/// folder from one that is out of reach for now.
fn agent_folder(root: &Path, project_root: &Path) -> Result<(), RuntimeWorkspaceError> {
    let refusal = |reason: &str| {
        format!(
            "{WORKSPACE_UNAVAILABLE}: the Agent's folder {} {reason}",
            root.display()
        )
    };
    if !root.is_absolute() {
        return Err(RuntimeWorkspaceError::Other(refusal(
            "is not an absolute path",
        )));
    }
    match std::fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(RuntimeWorkspaceError::Other(refusal("is not a folder"))),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let message = refusal("no longer exists");
            Err(if project_root.is_dir() {
                RuntimeWorkspaceError::FolderRemoved(message)
            } else {
                RuntimeWorkspaceError::Other(message)
            })
        }
        Err(error) => Err(RuntimeWorkspaceError::Other(refusal(&format!(
            "cannot be read ({})",
            error.kind()
        )))),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_folder_is_told_from_one_out_of_reach() {
        let project = tempfile::tempdir().unwrap();
        let worktree = project.path().join("agent-worktree");
        std::fs::create_dir(&worktree).unwrap();
        assert_eq!(agent_folder(&worktree, project.path()), Ok(()));

        std::fs::remove_dir(&worktree).unwrap();
        let removed = agent_folder(&worktree, project.path()).unwrap_err();
        assert!(matches!(removed, RuntimeWorkspaceError::FolderRemoved(_)));
        assert_eq!(
            removed.message(),
            format!(
                "{WORKSPACE_UNAVAILABLE}: the Agent's folder {} no longer exists",
                worktree.display()
            )
        );

        // An unmounted volume or moved project takes the project checkout
        // with it, and so does an Agent that runs in the checkout itself.
        let volume = project.path().join("unmounted-volume");
        for (folder, project_root) in [
            (volume.join("agent-worktree"), volume.clone()),
            (volume.clone(), volume.clone()),
        ] {
            assert!(matches!(
                agent_folder(&folder, &project_root),
                Err(RuntimeWorkspaceError::Other(message)) if is_workspace_unavailable(&message)
            ));
        }
    }

    #[test]
    fn a_folder_that_cannot_be_read_or_is_not_a_folder_is_not_removed() {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("not-a-folder");
        std::fs::write(&file, b"").unwrap();
        // A lookup below a file fails with an error other than "not found",
        // as a permission or I/O failure does, even for a privileged user.
        // Windows says "not found" there.
        let below = cfg!(unix).then(|| file.join("agent-worktree"));
        for folder in [Some(file.clone()), below].into_iter().flatten() {
            assert!(matches!(
                agent_folder(&folder, project.path()),
                Err(RuntimeWorkspaceError::Other(message)) if is_workspace_unavailable(&message)
            ));
        }
        assert!(matches!(
            agent_folder(Path::new("relative/agent-worktree"), project.path()),
            Err(RuntimeWorkspaceError::Other(_))
        ));
    }
}
