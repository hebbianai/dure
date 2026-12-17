//! Host storage for `dure storage`: what each registered project's checkouts
//! occupy, and the safe removal of the finished worktrees the product created.
//!
//! Both operations reuse `dure-git-checkout`'s inspection and reclaim, the
//! same owner the desktop's Settings → Storage calls. Nothing is measured until
//! asked; one inspection walks at a time, at background priority, and stops
//! when its request is dropped. A removal re-checks every worktree, keeps one
//! that holds another checkout or a registered project, and runs plain
//! `git worktree remove`, so branches and commits are kept. A worktree in use
//! says which Agents have it, so a person knows whom to remove (#2424).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dure_git_checkout::{
    GitCheckoutInstanceV1, git_repository_identity, inspect_checkout_storage, reclaim_checkout,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::project_catalog::{ProjectAuthority, ProjectCatalog, ProjectProjection};
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, projects_catalog};

pub(crate) const INSPECT_OPERATION: &str = "storage.inspect";
pub(crate) const RECLAIM_OPERATION: &str = "storage.reclaim";
const SCHEMA_VERSION: u16 = 1;
/// Worktrees removed in one request. Removing one deletes its whole folder,
/// so a request stays small enough to answer within its deadline; the CLI
/// sends one at a time and reports each as it returns.
const MAX_RECLAIM_BATCH: usize = 4;

/// One inspection walk per backend at a time. A later request waits this long
/// for it, then is told the backend is busy rather than holding a request
/// slot behind a walk that may be stuck on a slow mount.
static INSPECTION_WALKS: Semaphore = Semaphore::const_new(1);
const WALK_WAIT: Duration = Duration::from_secs(2);

/// Agents named for one worktree; `more` counts the rest.
const MAX_HOLDERS: usize = 8;

/// Stops the walk once its request is dropped, as on its response deadline.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inspect {
    schema_version: u16,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reclaim {
    schema_version: u16,
    project_id: String,
    instances: Vec<GitCheckoutInstanceV1>,
}

fn request_invalid(detail: &str) -> BackendDispatchError {
    BackendDispatchError::from(format!("storage_request_invalid: {detail}"))
        .with_disposition(BackendFailureDispositionV1::Terminal)
}

fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body.clone()).map_err(|error| request_invalid(&error.to_string()))
}

fn supported(schema_version: u16) -> Result<(), BackendDispatchError> {
    if schema_version == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(request_invalid("unsupported schemaVersion"))
    }
}

/// Projects grouped by the repository holding their root, in catalog order,
/// so a repository registered more than once (its root, a folder inside it, a
/// linked worktree) is measured once. A root whose repository cannot be told
/// is kept on its own.
fn by_repository<T>(
    projects: Vec<(T, PathBuf)>,
    identity: impl Fn(&Path) -> Option<PathBuf>,
) -> Vec<(Vec<T>, PathBuf)> {
    let mut grouped: Vec<(Option<PathBuf>, Vec<T>, PathBuf)> = Vec::new();
    for (project, root) in projects {
        let repository = identity(&root);
        match grouped
            .iter_mut()
            .find(|(known, ..)| known.is_some() && *known == repository)
        {
            Some((_, members, _)) => members.push(project),
            None => grouped.push((repository, vec![project], root)),
        }
    }
    grouped
        .into_iter()
        .map(|(_, members, root)| (members, root))
        .collect()
}

fn inspect_repositories(
    projects: Vec<(ProjectProjection, PathBuf)>,
    protected_roots: &[PathBuf],
    cancel: &AtomicBool,
) -> Vec<Value> {
    by_repository(projects, |root| git_repository_identity(root).ok())
        .into_iter()
        .take_while(|_| !cancel.load(Ordering::Relaxed))
        .map(
            |(members, root)| match inspect_checkout_storage(&root, protected_roots, cancel) {
                Ok(storage) => json!({ "projects": members, "storage": storage }),
                Err(error) => json!({
                    "projects": members,
                    "error": { "code": error.code, "message": error.message },
                }),
            },
        )
        .collect()
}

/// Every registered project folder: no removal may take one with it.
fn protected_roots(catalog: &ProjectCatalog) -> Vec<PathBuf> {
    catalog
        .projects()
        .map(|project| project.root().to_path_buf())
        .collect()
}

fn registered(
    catalog: &ProjectCatalog,
    project_id: &str,
) -> Result<ProjectAuthority, BackendDispatchError> {
    catalog
        .project(project_id)
        .ok_or_else(|| BackendDispatchError::terminal("backend_project_not_found"))
}

async fn inspect(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request: Inspect = parse(body)?;
    supported(request.schema_version)?;
    let catalog = projects_catalog(state).await?;
    let projects = match request.project_id.as_deref() {
        None => catalog.projects().collect(),
        Some(project_id) => vec![registered(&catalog, project_id)?],
    };
    let located = projects
        .into_iter()
        .map(|project| (project.projection().clone(), project.root().to_path_buf()))
        .collect();
    let protected = protected_roots(&catalog);
    let walk = match tokio::time::timeout(WALK_WAIT, INSPECTION_WALKS.acquire()).await {
        Ok(Ok(walk)) => walk,
        _ => return Err("storage_busy: another storage scan is running".into()),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(Arc::clone(&cancel));
    // The permit goes with the walk, so a walk still stopping after its
    // request was dropped keeps the next one waiting.
    let mut repositories = tokio::task::spawn_blocking(move || {
        let _walk = walk;
        inspect_repositories(located, &protected, &cancel)
    })
    .await
    .map_err(|_| "storage_inspection_failed")?;
    name_holders(state, &mut repositories).await;
    Ok(json!({ "schemaVersion": SCHEMA_VERSION, "repositories": repositories }))
}

/// Adds `heldBy` to each worktree in use that Agents have. One whose Agents
/// can't be read, or that a session without an Agent uses, stays without it.
async fn name_holders(state: &ServiceState, repositories: &mut [Value]) {
    let in_use: Vec<&mut Value> = repositories
        .iter_mut()
        .filter_map(|repository| repository["storage"]["checkouts"].as_array_mut())
        .flatten()
        .filter(|checkout| checkout["reclaim"]["hold"] == "in_use")
        .collect();
    for checkout in in_use {
        let Some(path) = checkout["path"].as_str() else {
            continue;
        };
        if let Ok(holders) = holders(state, path).await
            && !holders.is_empty()
        {
            let more = holders.len().saturating_sub(MAX_HOLDERS);
            checkout["reclaim"]["heldBy"] = json!({
                "agents": holders.into_iter().take(MAX_HOLDERS).collect::<Vec<_>>(),
                "more": more,
            });
        }
    }
}

/// The Agents that have this folder, without the removed ones, each with
/// whether it was stopped and kept.
async fn holders(state: &ServiceState, folder: &str) -> Result<Vec<Value>, String> {
    let recorded = state
        .store
        .agents_in_folder(folder)
        .await
        .map_err(|error| error.to_string())?;
    let mut holders = Vec::new();
    for (agent_id, name) in recorded {
        let stopped = match read_from(&state.store, &agent_id).await? {
            AgentRuntimeObservedV1::Unmanaged => continue,
            AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => continue,
            AgentRuntimeObservedV1::Closed { close, .. } => {
                close.state == dure_app::AgentRuntimeCloseStateV1::Stopped
            }
            AgentRuntimeObservedV1::Stable { .. }
            | AgentRuntimeObservedV1::Transitioning { .. } => false,
        };
        holders.push(json!({ "name": name, "stopped": stopped }));
    }
    Ok(holders)
}

async fn reclaim(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request: Reclaim = parse(body)?;
    supported(request.schema_version)?;
    if request.instances.is_empty() || request.instances.len() > MAX_RECLAIM_BATCH {
        return Err(request_invalid(&format!(
            "instances must name 1 to {MAX_RECLAIM_BATCH} worktrees"
        )));
    }
    let catalog = projects_catalog(state).await?;
    let root = registered(&catalog, &request.project_id)?
        .root()
        .to_path_buf();
    let protected = protected_roots(&catalog);
    let outcomes = tokio::task::spawn_blocking(move || {
        request
            .instances
            .iter()
            .map(|instance| reclaim_checkout(&root, instance, &protected))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| "storage_reclaim_failed")?;
    Ok(json!({ "schemaVersion": SCHEMA_VERSION, "outcomes": outcomes }))
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        INSPECT_OPERATION => inspect(state, body).await,
        RECLAIM_OPERATION => reclaim(state, body).await,
        _ => Err("backend_operation_unsupported".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_request_cancels_its_walk() {
        let cancel = Arc::new(AtomicBool::new(false));
        drop(CancelOnDrop(Arc::clone(&cancel)));
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_repository_registered_twice_is_measured_once_in_catalog_order() {
        let projects = ["app", "tools", "app-docs", "plain", "loose"]
            .map(|id| (id, PathBuf::from(format!("/projects/{id}"))));
        let grouped = by_repository(projects.into(), |root| match root.to_str() {
            Some("/projects/app" | "/projects/app-docs") => Some("/repos/a.git".into()),
            Some("/projects/tools") => Some("/repos/b.git".into()),
            _ => None,
        });
        assert_eq!(
            grouped,
            vec![
                (vec!["app", "app-docs"], PathBuf::from("/projects/app")),
                (vec!["tools"], PathBuf::from("/projects/tools")),
                (vec!["plain"], PathBuf::from("/projects/plain")),
                (vec!["loose"], PathBuf::from("/projects/loose")),
            ],
            "a folder outside any repository is never merged with another"
        );
    }
}
