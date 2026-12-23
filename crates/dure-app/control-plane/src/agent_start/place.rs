use std::path::{Path, PathBuf};

use dure_app::AgentIdV1;
use dure_session_runtime::canonical_namespace_path;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::project_catalog::ProjectAuthority;
use crate::{BackendDispatchError, ServiceState};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Place {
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

pub(super) struct Resolved {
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
pub(super) async fn lookup(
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
            let path = std::fs::canonicalize(path)
                .map_err(|_| BackendDispatchError::terminal("backend_project_root_unavailable"))?;
            if matches!(place, Place::CurrentDirectory { .. }) {
                let home = state
                    .agent_directory_root
                    .parent()
                    .and_then(Path::parent)
                    .map(|home| home.canonicalize().unwrap_or_else(|_| home.to_path_buf()));
                let agents = canonical_namespace_path(&state.agent_directory_root)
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
                project: ProjectAuthority::for_folder(id, display_name, root)?,
                owned: false,
                register: true,
            }
        }
    }))
}

fn folder_name(agent: &AgentIdV1, name: &str) -> Result<String, BackendDispatchError> {
    let suffix = agent
        .as_str()
        .strip_prefix("agent-")
        .ok_or_else(super::invalid)?;
    Ok(format!("{name}-{}", &suffix[..8]))
}

/// The canonical path the agent's own folder has when it is a folder itself,
/// not a link to another one.
pub(super) fn own_folder(state: &ServiceState, agent: &AgentIdV1, name: &str) -> Option<PathBuf> {
    let parent = state.agent_directory_root.canonicalize().ok()?;
    Some(parent.join(folder_name(agent, name).ok()?))
}

pub(super) fn owned(
    state: &ServiceState,
    agent: &AgentIdV1,
    name: &str,
) -> Result<Resolved, BackendDispatchError> {
    let root = state.agent_directory_root.join(folder_name(agent, name)?);
    let root = canonical_namespace_path(&root)
        .map_err(|_| BackendDispatchError::terminal("backend_project_root_unavailable"))?;
    Ok(Resolved {
        project: ProjectAuthority::for_agent_folder(agent.as_str().into(), name.into(), root),
        owned: true,
        register: false,
    })
}

/// Called only after the existing Run journal admits the final start.
pub(super) async fn materialize(
    state: &ServiceState,
    resolved: &Resolved,
) -> Result<(), BackendDispatchError> {
    let project = &resolved.project;
    if resolved.owned {
        std::fs::create_dir_all(project.root())
            .map_err(|_| BackendDispatchError::from("backend_project_root_unavailable"))?;
    }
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
    Ok(())
}
