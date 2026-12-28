//! Host storage for `dure storage`: what each registered project's checkouts
//! occupy, and the safe removal of the finished worktrees the product created.
//!
//! Both operations reuse `dure-git-checkout`'s inspection and reclaim, the
//! same owner the desktop's Settings → Storage calls. Nothing is measured until
//! asked; one inspection walks at a time, at background priority, and stops
//! when its request is dropped: at the response deadline, or once its client
//! has closed the connection. A client that names a time limit gets what was measured by then,
//! with the checkouts left over (#2372). A removal re-checks every worktree, keeps one
//! that holds another checkout or a registered project, and runs plain
//! `git worktree remove`, so branches and commits are kept. A worktree in use
//! says which Agents hold it, so a person knows whom to remove (#2424).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dure_app::{GitCheckoutRegistrationV1, OperationIdV1};
use dure_git_checkout::{
    GitCheckoutBuildOutputCandidate, GitCheckoutInstanceError, GitCheckoutInstanceV1,
    GitCheckoutStorage, GitCheckoutUnmeasured, git_repository_identity, list_checkouts,
    read_git_checkout_claims, read_working_directory_claims, reclaim_build_output,
    reclaim_checkout,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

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

/// A request waits this long for the inspection before it, then is told the
/// backend is busy rather than holding a request slot behind a walk that may be
/// stuck on a slow mount.
const WALK_WAIT: Duration = Duration::from_secs(2);

/// A backend's one inspection walk at a time.
pub(crate) struct InspectionWalk(Arc<Semaphore>);

impl Default for InspectionWalk {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(1)))
    }
}

impl InspectionWalk {
    /// The turn to walk, or `None` while another inspection keeps it.
    async fn turn(&self) -> Option<OwnedSemaphorePermit> {
        tokio::time::timeout(WALK_WAIT, Arc::clone(&self.0).acquire_owned())
            .await
            .ok()?
            .ok()
    }
}

/// Agents named for one worktree; `more` counts the other holders.
const MAX_HOLDERS: usize = 8;

/// Stops the walk once its request is dropped.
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
    /// Stop measuring after this long and answer with what there is, each
    /// checkout left over named under `unmeasured`. A client that sends it
    /// (`storage.time_limit.v1`) says so to its person; without it the
    /// inspection is whole or fails at the response deadline.
    #[serde(default)]
    time_limit_ms: Option<u64>,
    /// Opt in to `buildOutputIncomplete` on `checkouts` entries so checked
    /// worktrees whose size walk did not finish stay offered (`storage.partial_build_output.v1`).
    /// Without this opt-in, incomplete entries move into `unmeasured` and
    /// `buildOutputIncomplete` is omitted so older clients never print exact
    /// zero or partial totals.
    #[serde(default)]
    partial_build_output: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reclaim {
    schema_version: u16,
    project_id: String,
    #[serde(default)]
    instances: Vec<GitCheckoutInstanceV1>,
    #[serde(default)]
    build_outputs: Vec<GitCheckoutBuildOutputCandidate>,
    /// SHA-256 digests of the ignored-file sets the person saw in
    /// `storage.inspect` (#4806). A worktree held solely for `ignored_files` is
    /// removed only while its current digest matches one in this list.
    #[serde(default)]
    include_ignored: Vec<String>,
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

/// Preserves the pre-`storage.partial_build_output.v1` response shape for
/// callers that did not opt in: checkouts whose build-output walk did not
/// finish move into `unmeasured` (with `build_output_at_least_bytes`) and
/// `build_output_incomplete` is never serialized on `checkouts`.
fn adapt_storage_for_caller(
    mut storage: GitCheckoutStorage,
    partial_build_output: bool,
) -> GitCheckoutStorage {
    if partial_build_output {
        return storage;
    }
    let mut complete = Vec::with_capacity(storage.checkouts.len());
    for mut entry in storage.checkouts {
        if entry.build_output_incomplete {
            storage.unmeasured.push(GitCheckoutUnmeasured {
                path: entry.path,
                branch: entry.branch,
                main: entry.main,
                build_output_at_least_bytes: entry.build_output_bytes,
            });
        } else {
            entry.build_output_incomplete = false;
            complete.push(entry);
        }
    }
    storage.checkouts = complete;
    storage
}

/// Every repository is listed before the first is measured, so a walk that
/// `stopped` ends still names every checkout.
fn inspect_repositories(
    projects: Vec<(ProjectProjection, PathBuf)>,
    protected_roots: &[PathBuf],
    partial_build_output: bool,
    stopped: impl Fn() -> bool + Sync,
) -> Vec<Value> {
    let listed: Vec<_> = by_repository(projects, |root| git_repository_identity(root).ok())
        .into_iter()
        .map(|(members, root)| (members, list_checkouts(&root, protected_roots)))
        .collect();
    listed
        .into_iter()
        .map(|(members, listing)| match listing {
            Ok(listing) => {
                let storage =
                    adapt_storage_for_caller(listing.measure(&stopped), partial_build_output);
                json!({ "projects": members, "storage": storage })
            }
            Err(error) => json!({
                "projects": members,
                "error": { "code": error.code, "message": error.message },
            }),
        })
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
    let ends = request
        .time_limit_ms
        .and_then(|limit| Instant::now().checked_add(Duration::from_millis(limit)));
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
    let walk = state
        .storage_inspection
        .turn()
        .await
        .ok_or("storage_busy: another storage scan is running")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(Arc::clone(&cancel));
    let database_path = state.store.database_path().to_path_buf();
    let partial_build_output = request.partial_build_output;
    // The turn goes with the walk, so a walk still stopping after its request
    // was dropped keeps the next one waiting.
    let (mut repositories, store_backups) = tokio::task::spawn_blocking(move || {
        let _walk = walk;
        let repositories = inspect_repositories(located, &protected, partial_build_output, || {
            cancel.load(Ordering::Relaxed) || ends.is_some_and(|ends| Instant::now() >= ends)
        });
        let store_backups = dure_app_sqlite::migration_backups_summary(&database_path);
        (repositories, store_backups)
    })
    .await
    .map_err(|_| "storage_inspection_failed")?;
    name_holders(state, &mut repositories).await;
    Ok(json!({
        "schemaVersion": SCHEMA_VERSION,
        "repositories": repositories,
        "storeBackups": store_backups,
    }))
}

/// Adds `heldBy` to each worktree in use that Agents hold: their IDs and names,
/// and how many holders more there are. One whose holders can't be read, or that no
/// Agent holds, stays without it.
async fn name_holders(state: &ServiceState, repositories: &mut [Value]) {
    for repository in repositories {
        let Some(repository_path) = repository["storage"]["repositoryPath"]
            .as_str()
            .map(str::to_owned)
        else {
            continue;
        };
        let Some(checkouts) = repository["storage"]["checkouts"].as_array_mut() else {
            continue;
        };
        for checkout in checkouts {
            if checkout["reclaim"]["hold"] != "in_use" {
                continue;
            }
            let Ok(instance) = serde_json::from_value(checkout["reclaim"]["instance"].clone())
            else {
                continue;
            };
            let registration = GitCheckoutRegistrationV1 {
                repository_path: repository_path.clone(),
                instance,
            };
            if let Ok((agents, more)) = holders(state, registration).await
                && !agents.is_empty()
            {
                checkout["reclaim"]["heldBy"] = json!({ "agents": agents, "more": more });
            }
        }
    }
}

/// The Agents whose claims hold this checkout, at most [`MAX_HOLDERS`], each
/// with whether it was stopped and kept, and the number of other holders: more
/// Agents, a shell, or an Agent whose removal has not let go of it yet.
async fn holders(
    state: &ServiceState,
    registration: GitCheckoutRegistrationV1,
) -> Result<(Vec<Value>, usize), String> {
    let claims = tokio::task::spawn_blocking(move || {
        let mut claims: BTreeSet<OperationIdV1> = read_git_checkout_claims(&registration)?
            .into_iter()
            .map(|claim| claim.claim_id)
            .collect();
        claims.extend(read_working_directory_claims(Path::new(
            &registration.instance.canonical_path,
        ))?);
        Ok::<_, GitCheckoutInstanceError>(claims)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.message)?;
    let mut agents = BTreeMap::new();
    let mut more = 0;
    for claim in &claims {
        match state
            .store
            .agent_of_checkout_claim(claim)
            .await
            .map_err(|error| error.to_string())?
        {
            Some((agent_id, name)) => {
                agents.insert(agent_id, name);
            }
            None => more += 1,
        }
    }
    let mut named = Vec::new();
    for (agent_id, name) in agents {
        let stopped = match read_from(&state.store, &agent_id).await? {
            AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => None,
            AgentRuntimeObservedV1::Closed { close, .. } => {
                Some(close.state == dure_app::AgentRuntimeCloseStateV1::Stopped)
            }
            AgentRuntimeObservedV1::Unmanaged
            | AgentRuntimeObservedV1::Stable { .. }
            | AgentRuntimeObservedV1::Transitioning { .. } => Some(false),
        };
        match stopped {
            Some(stopped) if named.len() < MAX_HOLDERS => {
                named.push(json!({ "agentId": agent_id, "name": name, "stopped": stopped }));
            }
            _ => more += 1,
        }
    }
    Ok((named, more))
}

async fn reclaim(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request: Reclaim = parse(body)?;
    supported(request.schema_version)?;
    let has_instances = !request.instances.is_empty();
    let has_build_outputs = !request.build_outputs.is_empty();
    if has_instances == has_build_outputs {
        return Err(request_invalid(&format!(
            "provide 1 to {MAX_RECLAIM_BATCH} worktrees in instances or buildOutputs"
        )));
    }
    if !request.include_ignored.is_empty() && has_build_outputs {
        return Err(request_invalid(
            "includeIgnored applies only to worktree instances",
        ));
    }
    if request.include_ignored.len() > MAX_RECLAIM_BATCH
        || request
            .include_ignored
            .iter()
            .any(|digest| digest.is_empty())
    {
        return Err(request_invalid(
            "includeIgnored must name non-empty ignored-file digests",
        ));
    }
    let count = request.instances.len() + request.build_outputs.len();
    if count > MAX_RECLAIM_BATCH {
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
        if has_instances {
            request
                .instances
                .iter()
                .map(|instance| {
                    reclaim_checkout(&root, instance, &protected, &request.include_ignored)
                })
                .collect::<Vec<_>>()
        } else {
            request
                .build_outputs
                .iter()
                .map(|candidate| reclaim_build_output(&root, candidate, &protected))
                .collect::<Vec<_>>()
        }
    })
    .await
    .map_err(|_| "storage_reclaim_failed")?;
    state.credential_profiles.prune_worktree_trust().await;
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

    #[tokio::test(start_paused = true)]
    async fn one_backend_inspects_one_at_a_time_and_waits_for_no_other_backend() {
        let walks = InspectionWalk::default();
        let walking = walks.turn().await.expect("nothing walks yet");
        assert!(walks.turn().await.is_none(), "the walk before it goes on");
        assert!(InspectionWalk::default().turn().await.is_some());
        drop(walking);
        assert!(walks.turn().await.is_some());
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

    #[test]
    fn stopped_phase_two_walk_adapts_shape_for_legacy_and_opt_in_callers() {
        use std::sync::atomic::AtomicUsize;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let run_git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&root, &["init", "-b", "main"]);
        run_git(&root, &["config", "user.name", "Dure Test"]);
        run_git(&root, &["config", "user.email", "test@example.com"]);
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        run_git(&root, &["add", "README.md", ".gitignore"]);
        run_git(&root, &["commit", "-m", "initial"]);

        // Create build output on main so Phase 2c has work to stop on.
        let main_target = root.join("target");
        std::fs::create_dir_all(&main_target).unwrap();
        for index in 0..16 {
            std::fs::write(
                main_target.join(format!("obj-{index}.bin")),
                vec![1_u8; 512],
            )
            .unwrap();
        }
        // Create a Dure-owned finished worktree.
        std::fs::create_dir_all(root.join(".worktrees")).unwrap();
        let wt = root.join(".worktrees/clean");
        let spawn = OperationIdV1::new("spawn-clean").unwrap();
        let creation =
            dure_git_checkout::prepare_git_checkout_creation(&root, &wt, &spawn, &["HEAD"])
                .unwrap()
                .unwrap()
                .admit()
                .unwrap();
        run_git(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                "clean",
                wt.to_str().unwrap(),
                "HEAD",
            ],
        );
        creation.activate().unwrap();
        dure_git_checkout::release_git_checkout_registration(
            &dure_git_checkout::capture_git_checkout_registration(&wt)
                .unwrap()
                .unwrap(),
            &spawn,
            &OperationIdV1::new("release-clean").unwrap(),
        )
        .unwrap();

        // Find a stop limit where Phase 1 finishes (unmeasured is empty) and at
        // least one checkout's build-output walk is incomplete.
        let listing = list_checkouts(&root, &[]).unwrap();
        let stopped_walk = (1..120usize)
            .find_map(|limit| {
                let calls = AtomicUsize::new(0);
                let measured = listing.measure(|| calls.fetch_add(1, Ordering::Relaxed) >= limit);
                (measured.unmeasured.is_empty()
                    && measured
                        .checkouts
                        .iter()
                        .any(|entry| entry.build_output_incomplete))
                .then_some(measured)
            })
            .expect(
                "expected a Phase 2 stop where unmeasured is empty and build_output_incomplete is true",
            );

        // Opt-in caller (`storage.partial_build_output.v1`): keeps checked
        // worktrees in `checkouts` with `buildOutputIncomplete: true` and empty `unmeasured`.
        let opt_in =
            serde_json::to_value(adapt_storage_for_caller(stopped_walk.clone(), true)).unwrap();
        assert_eq!(opt_in["unmeasured"], Value::Null, "{opt_in}");
        let opt_in_checkouts = opt_in["checkouts"].as_array().unwrap();
        assert_eq!(opt_in_checkouts.len(), 2, "{opt_in}");
        assert!(
            opt_in_checkouts
                .iter()
                .any(|entry| entry["buildOutputIncomplete"] == Value::Bool(true)),
            "opt-in response must carry buildOutputIncomplete: {opt_in}"
        );

        // Legacy caller (without opt-in): incomplete entries move to `unmeasured`
        // and no entry in `checkouts` serializes `buildOutputIncomplete`.
        let legacy = serde_json::to_value(adapt_storage_for_caller(stopped_walk, false)).unwrap();
        let legacy_unmeasured = legacy["unmeasured"].as_array().unwrap();
        assert!(
            !legacy_unmeasured.is_empty(),
            "legacy response must move incomplete checkouts to unmeasured: {legacy}"
        );
        let legacy_checkouts = legacy["checkouts"].as_array().unwrap();
        assert_eq!(
            legacy_checkouts.len() + legacy_unmeasured.len(),
            2,
            "no checkout may be dropped: {legacy}"
        );
        for entry in legacy_checkouts {
            assert!(
                entry.get("buildOutputIncomplete").is_none(),
                "legacy response must never serialize buildOutputIncomplete: {legacy}"
            );
        }
    }
}
