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

use dure_app::OperationIdV1;
use dure_git_checkout::{
    GitCheckoutBuildOutputCandidate, GitCheckoutHolders, GitCheckoutInstanceV1, GitCheckoutScan,
    GitCheckoutStorage, GitCheckoutUnmeasured, reclaim_build_output, reclaim_checkout,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::conversation_storage::{
    ConversationInventory, ConversationProjectRoot, ConversationRemovalSummaryV1,
    ConversationRoots, OLD_CONVERSATION_CUTOFF_DAYS, ProviderRetentionSettingsV1, RemovalSession,
    clear_snapshot, collect_project_old_conversations, current_wall_ms, ended_within_cutoff,
    filter_snapshot_for_project, is_removable_conversation_provider,
    live_claude_session_protection, live_hmux_conversations, live_hmux_protection, load_inventory,
    load_removal_inventory, load_snapshot, measure_conversations, old_conversation_cutoff_secs,
    read_retention, remove_conversation_batch, save_snapshot, save_snapshot_after_removal,
};
use crate::project_catalog::{ProjectAuthority, ProjectCatalog, ProjectProjection};
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, projects_catalog};

pub(crate) const INSPECT_OPERATION: &str = "storage.inspect";
pub(crate) const RECLAIM_OPERATION: &str = "storage.reclaim";
pub(crate) const CONVERSATIONS_INSPECT_OPERATION: &str = "storage.conversations.inspect";
pub(crate) const CONVERSATIONS_REMOVE_OPERATION: &str = "storage.conversations.remove";
const SCHEMA_VERSION: u16 = 1;
/// Worktrees removed in one request. Removing one deletes its whole folder,
/// so a request stays small enough to answer within its deadline; the CLI
/// sends one at a time and reports each as it returns.
const MAX_RECLAIM_BATCH: usize = 4;
/// Maximum age of a conversation storage measurement that a removal confirmation
/// can bind to (matches Settings → Storage's 24-hour refresh threshold).
const MAX_REMOVAL_MEASUREMENT_AGE_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_REMOVAL_CLOCK_SKEW_MS: i64 = 60_000;
/// Bounded wall-clock budget for unlinking conversations in one request so a
/// huge removal stops cleanly between two conversations and returns progress
/// and remaining count well inside both the desktop transport deadline (45s)
/// and the backend workflow deadline (180s) (#4898).
const DEFAULT_REMOVAL_TIME_LIMIT_MS: u64 = 20_000;
const MAX_REMOVAL_TIME_LIMIT_MS: u64 = 120_000;
const DEFAULT_POST_REMOVE_MEASURE_TIME_LIMIT_MS: u64 = 15_000;
/// Re-read live SQLite, Hmux, and Claude live-session protection at least this
/// often during a conversation removal so an agent resumed mid-removal is
/// protected before its bundle is unlinked (#4898).
const REMOVAL_RECHECK_BUNDLES: usize = 32;
const REMOVAL_RECHECK_INTERVAL: Duration = Duration::from_secs(1);

/// A request waits this long for the inspection before it, then is told the
/// backend is busy rather than holding a request slot behind a walk that may be
/// stuck on a slow mount.
const WALK_WAIT: Duration = Duration::from_secs(2);

#[cfg(test)]
#[derive(Default)]
struct StorageTestHooks {
    allow_desktop_caller: AtomicBool,
    signed_desktop_caller: AtomicBool,
    recheck_bundles_override: std::sync::atomic::AtomicUsize,
    between_batches: std::sync::Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
}

/// A backend's one inspection walk at a time.
pub(crate) struct InspectionWalk {
    semaphore: Arc<Semaphore>,
    #[cfg(test)]
    test: StorageTestHooks,
}

impl Default for InspectionWalk {
    fn default() -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(1)),
            #[cfg(test)]
            test: StorageTestHooks::default(),
        }
    }
}

impl InspectionWalk {
    /// The turn to walk, or `None` while another inspection keeps it.
    pub(crate) async fn turn(&self) -> Option<OwnedSemaphorePermit> {
        tokio::time::timeout(WALK_WAIT, Arc::clone(&self.semaphore).acquire_owned())
            .await
            .ok()?
            .ok()
    }

    #[cfg(test)]
    pub(crate) fn set_test_allow_desktop_caller(&self, allow: bool) {
        self.test
            .allow_desktop_caller
            .store(allow, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn test_allows_desktop_caller(&self) -> bool {
        self.test.allow_desktop_caller.load(Ordering::SeqCst)
    }

    /// Whether the allowed caller counts as the signed release app.
    #[cfg(test)]
    pub(crate) fn set_test_signed_desktop_caller(&self, signed: bool) {
        self.test
            .signed_desktop_caller
            .store(signed, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn test_signs_desktop_caller(&self) -> bool {
        self.test.signed_desktop_caller.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn set_test_recheck_bundles(&self, bundles: usize) {
        self.test
            .recheck_bundles_override
            .store(bundles, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn install_test_between_batches_barrier(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self.test.between_batches.lock().unwrap() = Some((reached_tx, release_rx));
        (reached_rx, release_tx)
    }

    fn removal_recheck_bundles(&self) -> usize {
        #[cfg(test)]
        {
            let override_val = self.test.recheck_bundles_override.load(Ordering::SeqCst);
            if override_val > 0 {
                return override_val;
            }
        }
        REMOVAL_RECHECK_BUNDLES
    }

    #[cfg(test)]
    async fn wait_test_between_batches_if_set(&self) {
        let barrier = self.test.between_batches.lock().unwrap().take();
        if let Some((reached_tx, release_rx)) = barrier {
            let _ = reached_tx.send(());
            let _ = release_rx.await;
        }
    }
}

/// Agents named for one worktree; `more` counts the other holders.
const MAX_HOLDERS: usize = 8;

/// Stops the walk once its request is dropped.
pub(crate) struct CancelOnDrop(pub(crate) Arc<AtomicBool>);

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
    /// A reclaim preview needs neither holder names nor kept checkout sizes.
    #[serde(default)]
    reclaim_only: bool,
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

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ConversationsInspectMode {
    Cached,
    Measure,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InspectConversations {
    schema_version: u16,
    mode: ConversationsInspectMode,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    time_limit_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveConversations {
    schema_version: u16,
    project_id: String,
    /// Timestamp (`snapshot.measuredAtMs`) of the complete measurement the
    /// person saw when confirming removal. Anchors the 14-day cutoff so files
    /// that aged past 14 days only afterwards are never removed.
    measured_at_ms: i64,
    /// Number of old conversations the confirmation question named for this
    /// project. If more eligible conversations exist, nothing is deleted.
    expected_conversations: u64,
    /// Exact removable providers named in the confirmation question. Nothing
    /// from any other provider is touched.
    providers: Vec<String>,
    /// Wall-clock budget for unlinking conversations before stopping cleanly
    /// between two conversations and reporting how many remain (#4898).
    #[serde(default)]
    remove_time_limit_ms: Option<u64>,
    #[serde(default)]
    time_limit_ms: Option<u64>,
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
pub(crate) fn by_repository<T>(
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
pub(crate) fn adapt_storage_for_caller(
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
    request: &Inspect,
    listing_scan: GitCheckoutScan<'_>,
    scan: GitCheckoutScan<'_>,
) -> (Vec<Value>, GitCheckoutHolders) {
    let mut holders = GitCheckoutHolders::new();
    let listed: Vec<_> =
        by_repository(projects, |root| listing_scan.repository_identity(root).ok())
            .into_iter()
            .map(|(members, root)| (members, listing_scan.list_checkouts(&root, protected_roots)))
            .collect();
    let repositories = listed
        .into_iter()
        .map(|(members, listing)| match listing {
            Ok(listing) => {
                let (storage, claims) = listing.measure_for_inspection(scan, request.reclaim_only);
                holders.extend(claims);
                let storage = adapt_storage_for_caller(
                    storage,
                    request.partial_build_output || request.reclaim_only,
                );
                json!({ "projects": members, "storage": storage })
            }
            Err(error) => json!({
                "projects": members,
                "error": { "code": error.code, "message": error.message },
            }),
        })
        .collect();
    (repositories, holders)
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
    let started = Instant::now();
    let request: Inspect = parse(body)?;
    supported(request.schema_version)?;
    let maximum = crate::WORKFLOW_REQUEST_DEADLINE.saturating_sub(Duration::from_secs(10));
    let ends = request
        .time_limit_ms
        .map(|ms| started + Duration::from_millis(ms).min(maximum));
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
    // A zero limit explicitly asks for the unmeasured inventory (#2372).
    // Bound that listing after waiting for our turn, matching callers like
    // `dure backend remove` (10s), without allowing any measurement or naming.
    let list_ends = if request.time_limit_ms == Some(0) {
        Some((Instant::now() + Duration::from_secs(10)).min(started + maximum))
    } else {
        ends
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_on_drop = CancelOnDrop(Arc::clone(&cancel));
    let database_path = state.store.database_path().to_path_buf();
    let reclaim_only = request.reclaim_only;
    // The turn goes with the walk, so a walk still stopping after its request
    // was dropped keeps the next one waiting.
    let (mut repositories, holders, store_backups) = tokio::task::spawn_blocking(move || {
        let _walk = walk;
        let cancelled = || cancel.load(Ordering::Relaxed);
        let (repositories, holders) = inspect_repositories(
            located,
            &protected,
            &request,
            GitCheckoutScan::new(list_ends, &cancelled),
            GitCheckoutScan::new(ends, &cancelled),
        );
        let store_backups = dure_app_sqlite::migration_backups_summary(&database_path);
        (repositories, holders, store_backups)
    })
    .await
    .map_err(|_| "storage_inspection_failed")?;
    if !reclaim_only && !holders.is_empty() {
        let cancelled = || cancel_on_drop.0.load(Ordering::Relaxed);
        let naming = name_holders(
            state,
            &mut repositories,
            &holders,
            GitCheckoutScan::new(ends, &cancelled),
        );
        if let Some(end) = ends {
            let _ = tokio::time::timeout_at(end.into(), naming).await;
        } else {
            naming.await;
        }
    }
    Ok(json!({
        "schemaVersion": SCHEMA_VERSION,
        "repositories": repositories,
        "storeBackups": store_backups,
    }))
}

/// Adds `heldBy` to each worktree in use that Agents hold: their IDs and names,
/// and how many holders more there are. One whose holders can't be read, or that no
/// Agent holds, stays without it.
pub(crate) async fn name_holders(
    state: &ServiceState,
    repositories: &mut [Value],
    claims: &GitCheckoutHolders,
    scan: GitCheckoutScan<'_>,
) {
    for repository in repositories {
        let Some(checkouts) = repository
            .pointer_mut("/storage/checkouts")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for checkout in checkouts {
            if scan.stopped() {
                return;
            }
            if checkout["reclaim"]["hold"] != "in_use" {
                continue;
            }
            let Some(ids) = checkout["reclaim"]["instance"]["canonicalPath"]
                .as_str()
                .and_then(|path| claims.get(path))
            else {
                continue;
            };
            if let Ok((agents, more)) = holders(state, ids, scan).await
                && !agents.is_empty()
                && !scan.stopped()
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
    claims: &BTreeSet<OperationIdV1>,
    scan: GitCheckoutScan<'_>,
) -> Result<(Vec<Value>, usize), String> {
    let mut agents = BTreeMap::new();
    let mut more = 0;
    for claim in claims {
        if scan.stopped() {
            return Ok((Vec::new(), 0));
        }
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
        if scan.stopped() {
            return Ok((Vec::new(), 0));
        }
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

fn conversation_projects(catalog: &ProjectCatalog) -> Vec<ConversationProjectRoot> {
    catalog
        .projects()
        .map(|project| ConversationProjectRoot {
            project_id: project.projection().id.clone(),
            display_name: project.projection().display_name.clone(),
            root: project.root().to_path_buf(),
        })
        .collect()
}

async fn conversation_roots_and_retention(
    state: &ServiceState,
    failure_code: &'static str,
) -> Result<(Option<ConversationRoots>, ProviderRetentionSettingsV1), BackendDispatchError> {
    let person_home = state.account_usage.person_home().map(Path::to_path_buf);
    let dure_home = state.home.clone();
    let roots = person_home
        .as_deref()
        .map(|home| ConversationRoots::for_host(home, &dure_home));
    let retention = match roots.clone() {
        Some(roots_for_retention) => {
            tokio::task::spawn_blocking(move || read_retention(&roots_for_retention))
                .await
                .map_err(|_| failure_code)?
        }
        None => ProviderRetentionSettingsV1::default(),
    };
    Ok((roots, retention))
}

async fn inspect_conversations(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: InspectConversations = parse(body)?;
    supported(request.schema_version)?;
    let catalog = projects_catalog(state).await?;
    if let Some(project_id) = request.project_id.as_deref() {
        registered(&catalog, project_id)?;
    }

    let (roots, retention) =
        conversation_roots_and_retention(state, "storage_inspection_failed").await?;

    if request.mode == ConversationsInspectMode::Cached {
        let snapshot = load_snapshot(state).map(|snapshot| match request.project_id.as_deref() {
            Some(project_id) => filter_snapshot_for_project(snapshot, project_id),
            None => snapshot,
        });
        return Ok(json!({
            "schemaVersion": SCHEMA_VERSION,
            "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
            "retention": retention,
            "snapshot": snapshot,
        }));
    }

    let measured_at_ms = current_wall_ms()?;
    let Some(roots) = roots else {
        let empty = crate::conversation_storage::ConversationStorageSnapshotV1 {
            schema_version: SCHEMA_VERSION,
            measured_at_ms,
            ..Default::default()
        };
        return Ok(json!({
            "schemaVersion": SCHEMA_VERSION,
            "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
            "retention": retention,
            "snapshot": empty,
        }));
    };

    let ends = request
        .time_limit_ms
        .and_then(|limit| Instant::now().checked_add(Duration::from_millis(limit)));
    let all_projects = conversation_projects(&catalog);
    let mut inventory = load_inventory(state, "storage_inspection_failed").await?;
    let walk = state
        .storage_inspection
        .turn()
        .await
        .ok_or("storage_busy: another storage scan is running")?;
    // A zero limit explicitly asks for the unmeasured inventory (#2372).
    // Bound that listing after waiting for our turn, matching callers like
    // `dure backend remove` (10s), without allowing any measurement or naming.
    let list_ends = if request.time_limit_ms == Some(0) {
        Some((Instant::now() + Duration::from_secs(10)).min(started + maximum))
    } else {
        ends
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(Arc::clone(&cancel));
    let discovery_root = state.hmux_identity.discovery_root.clone();
    let retention_for_walk = retention.clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        let _walk = walk;
        dure_git_checkout::in_background(move || {
            let live = live_hmux_conversations(&discovery_root);
            inventory.protected_conversations.extend(live);
            let view = ConversationInventory {
                project_roots: &inventory.project_roots,
                conversation_projects: &inventory.conversation_projects,
                conversation_ended_at_ms: &inventory.conversation_ended_at_ms,
                protected_conversations: &inventory.protected_conversations,
            };
            measure_conversations(
                &roots,
                &retention_for_walk,
                &all_projects,
                &view,
                measured_at_ms,
                || {
                    cancel.load(Ordering::Relaxed)
                        || ends.is_some_and(|ends| Instant::now() >= ends)
                },
            )
        })
    })
    .await
    .map_err(|_| "storage_inspection_failed")?;

    if request.project_id.is_none() {
        let _ = save_snapshot(state, &snapshot);
    }
    let response_snapshot = match request.project_id.as_deref() {
        Some(project_id) => filter_snapshot_for_project(snapshot, project_id),
        None => snapshot,
    };

    Ok(json!({
        "schemaVersion": SCHEMA_VERSION,
        "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
        "retention": retention,
        "snapshot": response_snapshot,
    }))
}

pub(crate) async fn remove_conversations(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: RemoveConversations = parse(body)?;
    supported(request.schema_version)?;
    let catalog = projects_catalog(state).await?;
    registered(&catalog, &request.project_id)?;

    let started_ms = current_wall_ms()?;
    if request.measured_at_ms <= 0
        || request.measured_at_ms > started_ms.saturating_add(MAX_REMOVAL_CLOCK_SKEW_MS)
    {
        return Err(request_invalid("measuredAtMs is invalid"));
    }
    if started_ms.saturating_sub(request.measured_at_ms) > MAX_REMOVAL_MEASUREMENT_AGE_MS {
        return Err(request_invalid(
            "measurement is older than 24 hours; refresh and try again",
        ));
    }
    if request.expected_conversations == 0 {
        return Err(request_invalid("expectedConversations must be at least 1"));
    }
    if request.providers.is_empty() {
        return Err(request_invalid("providers must name at least one provider"));
    }
    let mut allowed_providers = BTreeSet::new();
    for provider in &request.providers {
        if !is_removable_conversation_provider(provider)
            || !allowed_providers.insert(provider.clone())
        {
            return Err(request_invalid(
                "providers must list unique removable provider IDs",
            ));
        }
    }

    // Bind against the persisted snapshot when present: never remove from a
    // measurement that stopped early or no longer matches what the person saw.
    let cached_snapshot = load_snapshot(state);
    if let Some(cached) = cached_snapshot.as_ref() {
        if cached.stopped_early {
            return Err(request_invalid(
                "cannot remove from a measurement that stopped early; refresh and try again",
            ));
        }
        if cached.measured_at_ms != request.measured_at_ms {
            return Err(request_invalid(
                "measurement changed since confirmation; refresh and try again",
            ));
        }
        let Some(cached_project) = cached
            .projects
            .iter()
            .find(|project| project.project_id == request.project_id)
        else {
            return Err(request_invalid(
                "measurement changed since confirmation; refresh and try again",
            ));
        };
        let cached_providers: BTreeSet<String> = cached_project
            .providers
            .iter()
            .filter(|provider| provider.old_conversation_count > 0)
            .map(|provider| provider.provider.clone())
            .collect();
        if cached_project.old_conversation_count != request.expected_conversations
            || cached_providers != allowed_providers
        {
            return Err(request_invalid(
                "measurement changed since confirmation; refresh and try again",
            ));
        }
    }

    let (roots, retention) =
        conversation_roots_and_retention(state, "storage_reclaim_failed").await?;

    let Some(roots) = roots else {
        let empty = crate::conversation_storage::ConversationStorageSnapshotV1 {
            schema_version: SCHEMA_VERSION,
            measured_at_ms: started_ms,
            ..Default::default()
        };
        return Ok(json!({
            "schemaVersion": SCHEMA_VERSION,
            "projectId": request.project_id,
            "removedConversations": 0,
            "removedFiles": 0,
            "freedBytes": 0,
            "keptConversations": 0,
            "remainingConversations": 0,
            "unverifiedTerminals": false,
            "failedConversations": 0,
            "errors": [],
            "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
            "retention": retention,
            "snapshot": empty,
        }));
    };

    let mut walk = Some(
        state
            .storage_inspection
            .turn()
            .await
            .ok_or("storage_busy: another storage scan is running")?,
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(Arc::clone(&cancel));
    let all_projects = conversation_projects(&catalog);
    // Anchor the 14-day cutoff at the measurement the person approved (never
    // ahead of wall clock), so conversations that aged past 14 days afterwards
    // are never included.
    let bound_now_ms = request.measured_at_ms.min(started_ms);
    let bound_cutoff_secs = old_conversation_cutoff_secs(bound_now_ms);
    // Single shared wall-clock budget covering both Phase 1 discovery and
    // Phase 2 unlinking so a slow initial walk never pushes the whole request
    // past the desktop's 45s transport deadline (#4898).
    let remove_limit_ms = request
        .remove_time_limit_ms
        .unwrap_or(DEFAULT_REMOVAL_TIME_LIMIT_MS)
        .min(MAX_REMOVAL_TIME_LIMIT_MS);
    let remove_ends = Instant::now().checked_add(Duration::from_millis(remove_limit_ms));
    let fallback_snapshot =
        |cached: Option<crate::conversation_storage::ConversationStorageSnapshotV1>| {
            cached.unwrap_or(crate::conversation_storage::ConversationStorageSnapshotV1 {
                schema_version: SCHEMA_VERSION,
                measured_at_ms: started_ms,
                ..Default::default()
            })
        };

    // Phase 1: discover candidate old bundles belonging to the requested
    // project within the person's bound providers, measurement cutoff, and
    // shared removal budget.
    let mut initial_inventory = load_inventory(state, "storage_reclaim_failed").await?;
    let discover_discovery_root = state.hmux_identity.discovery_root.clone();
    let discover_roots = roots.clone();
    let discover_projects = all_projects.clone();
    let discover_project_id = request.project_id.clone();
    let discover_providers = allowed_providers.clone();
    let discover_cancel = Arc::clone(&cancel);
    let discover_walk = walk.take();
    let (collected, returned_walk) = tokio::task::spawn_blocking(move || {
        let collected = dure_git_checkout::in_background(move || {
            initial_inventory
                .protected_conversations
                .extend(live_hmux_conversations(&discover_discovery_root));
            let view = ConversationInventory {
                project_roots: &initial_inventory.project_roots,
                conversation_projects: &initial_inventory.conversation_projects,
                conversation_ended_at_ms: &initial_inventory.conversation_ended_at_ms,
                protected_conversations: &initial_inventory.protected_conversations,
            };
            collect_project_old_conversations(
                &discover_roots,
                &discover_projects,
                &view,
                &discover_project_id,
                &discover_providers,
                bound_now_ms,
                || {
                    discover_cancel.load(Ordering::Relaxed)
                        || remove_ends.is_some_and(|ends| Instant::now() >= ends)
                },
            )
        });
        (collected, discover_walk)
    })
    .await
    .map_err(|_| "storage_reclaim_failed")?;
    walk = returned_walk;

    if collected.stopped_early {
        return Ok(json!({
            "schemaVersion": SCHEMA_VERSION,
            "projectId": request.project_id,
            "removedConversations": 0,
            "removedFiles": 0,
            "freedBytes": 0,
            "keptConversations": 0,
            "remainingConversations": request.expected_conversations,
            "unverifiedTerminals": false,
            "failedConversations": 0,
            "errors": [],
            "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
            "retention": retention,
            "snapshot": fallback_snapshot(cached_snapshot),
        }));
    }

    let mut candidates = collected.bundles;
    // Never remove more conversations than the person agreed to.
    if u64::try_from(candidates.len()).unwrap_or(u64::MAX) > request.expected_conversations {
        return Err(request_invalid(
            "old conversations changed since confirmation; refresh and try again",
        ));
    }
    candidates.sort_by(|left, right| {
        left.provider
            .cmp(right.provider)
            .then_with(|| left.conversation_id.cmp(&right.conversation_id))
    });
    let candidates = Arc::new(candidates);

    // Phase 2: remove candidates in bounded batches inside the remaining
    // removal time budget so a large removal stops cleanly between two
    // conversations. Re-read fresh SQLite, strict live Hmux, and live Claude
    // `sessions/*.json` protection between batches, and drop the cached
    // snapshot BEFORE the first file is unlinked. Once the first file has
    // gone, any mid-removal error stops cleanly and reports what went, how
    // many are left, and the error beside it.
    let recheck_bundles = state.storage_inspection.removal_recheck_bundles();
    let mut session = RemovalSession::default();
    let mut summary = ConversationRemovalSummaryV1::default();
    let mut index = 0usize;
    let mut cleared_cache = false;

    while index < candidates.len() && !cancel.load(Ordering::Relaxed) {
        if remove_ends.is_some_and(|ends| Instant::now() >= ends) {
            break;
        }
        let remaining_keys: BTreeSet<(String, String)> = candidates[index..]
            .iter()
            .map(|bundle| (bundle.provider.to_owned(), bundle.conversation_id.clone()))
            .collect();
        let fresh_inventory =
            match load_removal_inventory(state, &remaining_keys, "storage_reclaim_failed").await {
                Ok(inventory) => inventory,
                Err(error) => {
                    if cleared_cache {
                        clear_snapshot(state);
                        summary.push_error(error.message);
                        break;
                    }
                    return Err(error);
                }
            };
        let discovery_root = state.hmux_identity.discovery_root.clone();
        let claude_roots = roots.clone();
        let protection_walk = walk.take();
        let protection_join = tokio::task::spawn_blocking(move || {
            let result = dure_git_checkout::in_background(move || {
                let mut protection = live_hmux_protection(&discovery_root).map_err(|detail| {
                    BackendDispatchError::from(format!("storage_reclaim_failed: {detail}"))
                })?;
                protection.merge(live_claude_session_protection(&claude_roots));
                protection
                    .conversations
                    .extend(fresh_inventory.protected_conversations);
                for (key, ended_at_ms) in fresh_inventory.conversation_ended_at_ms {
                    if ended_within_cutoff(ended_at_ms, bound_cutoff_secs) {
                        protection.conversations.insert(key);
                    }
                }
                Ok::<_, BackendDispatchError>(protection)
            });
            (result, protection_walk)
        })
        .await;
        let protection = match protection_join {
            Ok((Ok(protection), returned_walk)) => {
                walk = returned_walk;
                protection
            }
            Ok((Err(error), returned_walk)) => {
                walk = returned_walk;
                if cleared_cache {
                    clear_snapshot(state);
                    summary.push_error(error.message);
                    break;
                }
                return Err(error);
            }
            Err(_) => {
                let error = BackendDispatchError::from("storage_reclaim_failed");
                if cleared_cache {
                    clear_snapshot(state);
                    summary.push_error(error.message);
                    break;
                }
                return Err(error);
            }
        };

        // Point 11: if unverified terminals block every remaining candidate
        // before anything has been deleted, answer truthfully without dropping
        // the cached snapshot or claiming files are "in use or changed recently".
        if !cleared_cache
            && (protection.protect_all
                || candidates[index..].iter().all(|bundle| {
                    protection.is_unverified(bundle.provider)
                        && !protection.is_in_use(bundle.provider, &bundle.conversation_id)
                }))
        {
            return Ok(json!({
                "schemaVersion": SCHEMA_VERSION,
                "projectId": request.project_id,
                "removedConversations": 0,
                "removedFiles": 0,
                "freedBytes": 0,
                "keptConversations": 0,
                "remainingConversations": 0,
                "unverifiedTerminals": true,
                "failedConversations": 0,
                "errors": [],
                "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
                "retention": retention,
                "snapshot": fallback_snapshot(cached_snapshot),
            }));
        }
        if protection.protect_all {
            summary.unverified_terminals = true;
            index = candidates.len();
            break;
        }

        // Point 10: drop the cached numbers BEFORE the first file is unlinked
        // so a crash or disconnect can never leave pre-removal counts cached.
        if !cleared_cache {
            clear_snapshot(state);
            cleared_cache = true;
        }

        let batch_candidates = Arc::clone(&candidates);
        let batch_providers = allowed_providers.clone();
        let batch_cancel = Arc::clone(&cancel);
        let batch_walk = walk.take();
        let batch_join = tokio::task::spawn_blocking(move || {
            let (batch_summary, processed, session) = dure_git_checkout::in_background(move || {
                let mut session = session;
                let (batch_summary, processed) = remove_conversation_batch(
                    &batch_candidates[index..],
                    &protection,
                    &batch_providers,
                    bound_cutoff_secs,
                    recheck_bundles,
                    REMOVAL_RECHECK_INTERVAL,
                    &mut session,
                    || {
                        batch_cancel.load(Ordering::Relaxed)
                            || remove_ends.is_some_and(|ends| Instant::now() >= ends)
                    },
                );
                (batch_summary, processed, session)
            });
            (batch_summary, processed, session, batch_walk)
        })
        .await;
        let (batch_summary, processed, returned_session, returned_walk) = match batch_join {
            Ok(done) => done,
            Err(_) => {
                clear_snapshot(state);
                summary.push_error("storage_reclaim_failed".to_owned());
                break;
            }
        };
        walk = returned_walk;
        session = returned_session;
        summary.merge(batch_summary);
        if processed == 0 {
            break;
        }
        index = index.saturating_add(processed);
        #[cfg(test)]
        if index < candidates.len() {
            state
                .storage_inspection
                .wait_test_between_batches_if_set()
                .await;
        }
    }

    summary.remaining_conversations =
        u64::try_from(candidates.len().saturating_sub(index)).unwrap_or(0);

    // If the time limit expired right after discovery before anything was
    // touched, keep the cached snapshot and avoid an unnecessary re-measure.
    if !cleared_cache
        && summary.remaining_conversations > 0
        && summary.removed_conversations == 0
        && summary.removed_files == 0
        && summary.kept_conversations == 0
        && summary.failed_conversations == 0
        && summary.errors.is_empty()
    {
        return Ok(json!({
            "schemaVersion": SCHEMA_VERSION,
            "projectId": request.project_id,
            "removedConversations": 0,
            "removedFiles": 0,
            "freedBytes": 0,
            "keptConversations": 0,
            "remainingConversations": summary.remaining_conversations,
            "unverifiedTerminals": summary.unverified_terminals,
            "failedConversations": 0,
            "errors": [],
            "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
            "retention": retention,
            "snapshot": fallback_snapshot(cached_snapshot),
        }));
    }

    // Phase 3: immediately re-measure with fresh SQLite + live Hmux + live
    // Claude session protection so the persisted snapshot reflects what
    // remains. Start `timeLimitMs` here so deletions never starve re-measure.
    // Once files have been unlinked, any re-measure failure must still return
    // what went and how many remain alongside the error (never hide progress).
    let removed_anything =
        cleared_cache || summary.removed_conversations > 0 || summary.removed_files > 0;
    let remeasure_result: Result<
        crate::conversation_storage::ConversationStorageSnapshotV1,
        BackendDispatchError,
    > = async {
        let mut post_inventory = load_inventory(state, "storage_reclaim_failed").await?;
        let measured_at_ms = current_wall_ms()?;
        let discovery_root = state.hmux_identity.discovery_root.clone();
        let retention_for_walk = retention.clone();
        let measure_time_limit_ms = request
            .time_limit_ms
            .or(Some(DEFAULT_POST_REMOVE_MEASURE_TIME_LIMIT_MS));
        let measure_walk = walk.take();
        tokio::task::spawn_blocking(move || {
            let _walk = measure_walk;
            dure_git_checkout::in_background(move || {
                let live = live_hmux_conversations(&discovery_root);
                post_inventory.protected_conversations.extend(live);
                let measure_ends = measure_time_limit_ms
                    .and_then(|limit| Instant::now().checked_add(Duration::from_millis(limit)));
                let view = ConversationInventory {
                    project_roots: &post_inventory.project_roots,
                    conversation_projects: &post_inventory.conversation_projects,
                    conversation_ended_at_ms: &post_inventory.conversation_ended_at_ms,
                    protected_conversations: &post_inventory.protected_conversations,
                };
                measure_conversations(
                    &roots,
                    &retention_for_walk,
                    &all_projects,
                    &view,
                    measured_at_ms,
                    || {
                        cancel.load(Ordering::Relaxed)
                            || measure_ends.is_some_and(|ends| Instant::now() >= ends)
                    },
                )
            })
        })
        .await
        .map_err(|_| BackendDispatchError::from("storage_reclaim_failed"))
    }
    .await;

    let snapshot_value = match remeasure_result {
        Ok(snapshot) => {
            let _ = save_snapshot_after_removal(state, &snapshot, removed_anything);
            json!(snapshot)
        }
        Err(error) if removed_anything => {
            clear_snapshot(state);
            summary.push_error(error.message);
            Value::Null
        }
        Err(error) => return Err(error),
    };

    Ok(json!({
        "schemaVersion": SCHEMA_VERSION,
        "projectId": request.project_id,
        "removedConversations": summary.removed_conversations,
        "removedFiles": summary.removed_files,
        "freedBytes": summary.freed_bytes,
        "keptConversations": summary.kept_conversations,
        "remainingConversations": summary.remaining_conversations,
        "unverifiedTerminals": summary.unverified_terminals,
        "failedConversations": summary.failed_conversations,
        "errors": summary.errors,
        "oldCutoffDays": OLD_CONVERSATION_CUTOFF_DAYS,
        "retention": retention,
        "snapshot": snapshot_value,
    }))
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        INSPECT_OPERATION => inspect(state, body).await,
        RECLAIM_OPERATION => reclaim(state, body).await,
        CONVERSATIONS_INSPECT_OPERATION => inspect_conversations(state, body).await,
        CONVERSATIONS_REMOVE_OPERATION => Err(BackendDispatchError::terminal(
            "backend_operation_unavailable",
        )),
        _ => Err("backend_operation_unsupported".into()),
    }
}
