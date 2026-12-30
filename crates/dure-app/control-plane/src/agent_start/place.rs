#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use dure_app::AgentIdV1;
use dure_session_runtime::canonical_namespace_path;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::project_catalog::ProjectAuthority;
use crate::{BackendDispatchError, ServiceState};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Place {
    Project {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Folder {
        path: String,
    },
    RegisteredPath {
        path: String,
    },
    NoProject,
    CurrentDirectory {
        path: String,
    },
}

impl Place {
    /// The folder the start was asked from, where it names one.
    pub(super) fn path(&self) -> Option<&str> {
        match self {
            Self::Folder { path }
            | Self::RegisteredPath { path }
            | Self::CurrentDirectory { path } => Some(path),
            Self::Project { .. } | Self::NoProject => None,
        }
    }
}

pub(crate) struct Resolved {
    pub project: ProjectAuthority,
    pub owned: bool,
    register: bool,
}

fn registered(project: ProjectAuthority) -> Resolved {
    Resolved {
        project,
        owned: false,
        register: false,
    }
}

pub(super) async fn resolve(
    state: &ServiceState,
    place: &Place,
    agent: &AgentIdV1,
    name: &str,
) -> Result<Resolved, BackendDispatchError> {
    match lookup(state, place).await? {
        Some(project) => Ok(project),
        None => owned(state, agent, name),
    }
}

/// The same project for looking up a preference and starting a Run. No agent
/// directory, registration or generated agent identity is needed for a read.
pub(crate) async fn lookup(
    state: &ServiceState,
    place: &Place,
) -> Result<Option<Resolved>, BackendDispatchError> {
    let catalog = crate::projects_catalog_before_effects(state).await?;
    Ok(Some(match place {
        Place::Project { project_id } => catalog
            .project(project_id)
            .map(registered)
            .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_project_not_found"))?,
        Place::RegisteredPath { path } => catalog
            .project_for_path(path)
            .map(registered)
            .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_project_not_found"))?,
        Place::NoProject => return Ok(None),
        Place::Folder { path } | Place::CurrentDirectory { path } => {
            if !crate::valid_project_path(path) {
                return Err(super::invalid());
            }
            let path = dunce::canonicalize(path)
                .map_err(|_| BackendDispatchError::terminal("backend_project_root_unavailable"))?;
            if matches!(place, Place::CurrentDirectory { .. }) {
                let home = state
                    .agent_directory_root
                    .parent()
                    .and_then(Path::parent)
                    .map(|home| dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()));
                let agents = canonical_folder(&state.agent_directory_root)
                    .unwrap_or_else(|_| state.agent_directory_root.clone());
                if path.parent().is_none()
                    || home.as_deref() == Some(path.as_path())
                    || path.starts_with(&agents)
                {
                    return Ok(None);
                }
                if let Some(project) =
                    catalog.project_for_path(path.to_str().ok_or_else(super::invalid)?)
                {
                    return Ok(Some(registered(project)));
                }
            }
            if let Some(project) = catalog.projects().find(|project| project.root() == path) {
                return Ok(Some(registered(project)));
            }
            let root = path.to_str().ok_or_else(super::invalid)?.to_owned();
            let id = format!(
                "folder-{}",
                &format!("{:x}", Sha256::digest(root.as_bytes()))[..24]
            );
            let display_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Folder")
                .to_owned();
            Resolved {
                project: ProjectAuthority::for_folder(
                    id,
                    display_name,
                    root,
                    state.credential_profiles.dure_home(),
                )?,
                owned: false,
                register: true,
            }
        }
    }))
}

pub(super) fn owned(
    state: &ServiceState,
    agent: &AgentIdV1,
    name: &str,
) -> Result<Resolved, BackendDispatchError> {
    let suffix = agent
        .as_str()
        .strip_prefix("agent-")
        .ok_or_else(super::invalid)?;
    let root: PathBuf = state
        .agent_directory_root
        .join(format!("{name}-{}", &suffix[..8]));
    let root = canonical_folder(&root)
        .map_err(|_| BackendDispatchError::terminal("backend_project_root_unavailable"))?;
    Ok(Resolved {
        project: ProjectAuthority::for_agent_folder(agent.as_str().into(), name.into(), root),
        owned: true,
        register: false,
    })
}

/// `path` as `dunce::canonicalize` gives it, also while it isn't made yet.
fn canonical_folder(path: &Path) -> std::io::Result<PathBuf> {
    canonical_namespace_path(path).map(|path| dunce::simplified(&path).to_path_buf())
}

/// Creates the agent's own folder, private to the user. Says whether this call
/// made it: one that was there already, empty or not, is any other folder.
fn create_owned(root: &Path) -> std::io::Result<bool> {
    if let Some(parent) = root.parent() {
        dure_private_files::create_private_folders(parent)?;
    }
    match dure_private_files::create_private_directory(root) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// Closes Dure's folder for its agents to others, who could put another folder
/// in an agent's place: an earlier version left it open to the user's group, by
/// their umask. The one above only while nothing else is in it. An error where
/// either is a link.
pub(super) fn close_to_others(state: &ServiceState) -> std::io::Result<()> {
    let agents = state.agent_directory_root.as_path();
    let above = agents.parent().ok_or(std::io::ErrorKind::NotFound)?;
    // A Windows ACL that lets others in cannot be repaired with chmod.
    #[cfg(windows)]
    assert_closed(above, agents)?;
    #[cfg(unix)]
    let alone = std::fs::read_dir(above)?.count() == 1;
    #[cfg(unix)]
    for (folder, dures) in [(above, alone), (agents, true)] {
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(folder)?;
        let mut permissions = opened.metadata()?.permissions();
        if dures && permissions.mode() & 0o022 != 0 {
            permissions.set_mode(permissions.mode() & !0o022);
            opened.set_permissions(permissions)?;
        }
    }
    Ok(())
}

/// Another program may let its accounts read the folder above, as a sandbox
/// does at the top of a profile.
#[cfg(windows)]
fn assert_closed(above: &Path, agents: &Path) -> std::io::Result<()> {
    use dure_private_files::{assert_only_owner_writes, assert_owner_directory};
    assert_only_owner_writes(above).map_err(std::io::Error::other)?;
    assert_owner_directory(agents).map_err(std::io::Error::other)
}

/// Called only after the existing Run journal admits the final start. Says
/// whether it created the agent's own folder just now.
pub(super) async fn materialize(
    state: &ServiceState,
    resolved: &Resolved,
) -> Result<bool, BackendDispatchError> {
    let project = &resolved.project;
    let created = resolved.owned
        && create_owned(project.root())
            .map_err(|_| BackendDispatchError::from("backend_project_root_unavailable"))?;
    crate::project_catalog::validate_project_root(project)?;
    if resolved.register {
        crate::register_backend_project(
            state,
            crate::ProjectsRegisterBody {
                schema_version: 1,
                project_id: project.projection().id.clone(),
                display_name: project.projection().display_name.clone(),
                root: project.root().to_str().ok_or_else(super::invalid)?.into(),
            },
        )
        .await?;
    }
    Ok(created)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use dure_backend_client::test_support::grant_everyone;

    #[test]
    fn others_may_read_the_folder_above_the_agents_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let above = root.path().join("Dure");
        let agents = above.join("Agents");
        for folder in [&above, &agents] {
            dure_private_files::create_private_directory(folder).unwrap();
        }
        assert_closed(&above, &agents).unwrap();
        grant_everyone(&above, "(OI)(CI)RX");
        assert_closed(&above, &agents).unwrap();
        grant_everyone(&agents, "(OI)(CI)RX");
        assert!(assert_closed(&above, &agents).is_err());

        let changeable = root.path().join("changeable");
        let agents = changeable.join("Agents");
        for folder in [&changeable, &agents] {
            dure_private_files::create_private_directory(folder).unwrap();
        }
        grant_everyone(&changeable, "(OI)(CI)M");
        assert!(assert_closed(&changeable, &agents).is_err());
    }
}
