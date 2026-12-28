//! Per-project opt-in automatic removal of finished worktrees (#4806).
//!
//! Two private JSON records under `DURE_HOME`, each with a single writer:
//! - `worktree-auto-remove-v1.json`: written only by the desktop app (Settings
//!   → Storage) under an exclusive file lock when the person turns `"Remove
//!   finished worktrees"` on/off or dismisses the one-time offer; read-only by
//!   `dure-control-plane`.
//! - `worktree-auto-remove-history-v1.json`: written only by
//!   `dure-control-plane` when a background pass removes worktrees; read-only
//!   by the desktop app to display one quiet line naming what went and when.
//!
//! Off by default. Any missing, unreadable, symlinked, or malformed preference
//! file fails closed (nothing is removed automatically), and write paths refuse
//! to overwrite a corrupt or unreadable file so other projects' settings are
//! never silently wiped.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fs2::FileExt;
use serde::{Deserialize, Serialize};

use super::authority::{
    ReclaimMembership, authority_ref_path, authority_state_revision, reclaim_membership,
};
use super::disposable::head_is_merged_into_default_branch;
use super::reclaim::{
    GitCheckoutReclaimOutcome, classify, reclaim_checkout_if, repository_worktrees,
};
use super::storage::git_repository_identity;
use super::{
    GitCheckoutInstanceError, GitCheckoutInstanceV1, GitCheckoutRegistrationV1, observe_repository,
    path_string, reobserve_git_checkout_instance_at,
};

/// Minimum idle time since a worktree's last use before automatic removal.
pub const AUTO_REMOVE_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const SCHEMA_VERSION: u16 = 1;
const PREFS_FILE: &str = "worktree-auto-remove-v1.json";
const PREFS_LOCK_FILE: &str = "worktree-auto-remove-v1.lock";
const HISTORY_FILE: &str = "worktree-auto-remove-history-v1.json";
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_ENTRIES: usize = 256;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeAutoRemovePref {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub offer_dismissed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeAutoRemoveHistory {
    pub removed_count: u32,
    pub freed_bytes: u64,
    pub removed_at_ms: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAutoRemoveProjectState {
    pub enabled: bool,
    pub offer_dismissed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_removed: Option<WorktreeAutoRemoveHistory>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorktreeAutoRemoveOutcome {
    pub removed_count: u32,
    pub freed_bytes: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrefsFile {
    schema_version: u16,
    #[serde(default)]
    projects: BTreeMap<String, WorktreeAutoRemovePref>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryFile {
    schema_version: u16,
    #[serde(default)]
    projects: BTreeMap<String, WorktreeAutoRemoveHistory>,
}

/// Shared repository key reusing [`git_repository_identity`] (`git_common_dir`)
/// so the main checkout, subdirectories, and registered linked worktrees of one
/// repository share one setting and one history entry.
pub fn repository_key(path: &Path) -> Option<String> {
    let identity = git_repository_identity(path).ok()?;
    path_string(&identity, "repository identity").ok()
}

fn prefs_path(dure_home: &Path) -> PathBuf {
    dure_home.join(PREFS_FILE)
}

fn prefs_lock_path(dure_home: &Path) -> PathBuf {
    dure_home.join(PREFS_LOCK_FILE)
}

fn history_path(dure_home: &Path) -> PathBuf {
    dure_home.join(HISTORY_FILE)
}

#[cfg(windows)]
fn is_sharing_violation(error: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

#[cfg(not(windows))]
fn is_sharing_violation(_error: &io::Error) -> bool {
    false
}

/// Reads an owner-only record, retrying brief Windows sharing violations when
/// another process atomically replaces it.
fn read_owned_file_with_retry(path: &Path) -> io::Result<Vec<u8>> {
    let mut attempt = 0;
    loop {
        match dure_private_files::read_owned_file(path, MAX_RECORD_BYTES) {
            Ok(bytes) => return Ok(bytes),
            Err(error) if is_sharing_violation(&error) && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
}

enum StrictRead<T> {
    Missing,
    Present(T),
}

fn read_private_json_strict<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> Result<StrictRead<T>, GitCheckoutInstanceError> {
    match read_owned_file_with_retry(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(StrictRead::Present)
            .map_err(|error| {
                GitCheckoutInstanceError::new(
                    "worktree_auto_remove_corrupt",
                    format!("auto-remove record could not be parsed: {error}"),
                )
            }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(StrictRead::Missing),
        Err(error) => Err(GitCheckoutInstanceError::new(
            "worktree_auto_remove_io",
            format!("auto-remove record could not be read: {error}"),
        )),
    }
}

fn read_private_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    match read_private_json_strict(path) {
        Ok(StrictRead::Present(value)) => Some(value),
        _ => None,
    }
}

fn write_private_json<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), GitCheckoutInstanceError> {
    let io_error =
        |message: String| GitCheckoutInstanceError::new("worktree_auto_remove_io", message);
    let parent = path
        .parent()
        .ok_or_else(|| io_error("auto-remove record path has no parent folder".to_owned()))?;
    dure_private_files::create_private_folders(parent)
        .map_err(|error| io_error(format!("failed to prepare Dure home: {error}")))?;
    let mut bytes = serde_json::to_vec(value)
        .map_err(|error| io_error(format!("failed to encode auto-remove record: {error}")))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io_error(
            "auto-remove record exceeded maximum size".to_owned(),
        ));
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".worktree-auto-remove-{}-{nanos:x}-{seq:x}.tmp",
        std::process::id()
    ));
    let write_result = (|| -> io::Result<()> {
        let mut file = dure_private_files::create_private_file(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        dure_private_files::replace_file(&temp, path)?;
        dure_private_files::sync_folder(parent)?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(io_error(format!(
            "failed to save auto-remove record: {error}"
        )));
    }
    Ok(())
}

fn lock_prefs(dure_home: &Path) -> Result<fs::File, GitCheckoutInstanceError> {
    let io_error =
        |message: String| GitCheckoutInstanceError::new("worktree_auto_remove_io", message);
    dure_private_files::create_private_folders(dure_home)
        .map_err(|error| io_error(format!("failed to prepare Dure home: {error}")))?;
    let lock_path = prefs_lock_path(dure_home);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options
        .open(&lock_path)
        .map_err(|error| io_error(format!("failed to open auto-remove lock: {error}")))?;
    file.lock_exclusive()
        .map_err(|error| io_error(format!("failed to lock auto-remove preferences: {error}")))?;
    Ok(file)
}

fn read_prefs_strict(
    dure_home: &Path,
) -> Result<BTreeMap<String, WorktreeAutoRemovePref>, GitCheckoutInstanceError> {
    match read_private_json_strict::<PrefsFile>(&prefs_path(dure_home))? {
        StrictRead::Missing => Ok(BTreeMap::new()),
        StrictRead::Present(file) => {
            if file.schema_version != SCHEMA_VERSION || file.projects.len() > MAX_ENTRIES {
                return Err(GitCheckoutInstanceError::new(
                    "worktree_auto_remove_corrupt",
                    "auto-remove preferences have an unsupported schema or exceed entry limit",
                ));
            }
            Ok(file.projects)
        }
    }
}

/// Reads per-repository auto-remove preferences from `dure_home`.
/// Missing, unreadable, symlinked, or invalid records fail closed (all off).
pub fn read_prefs(dure_home: &Path) -> BTreeMap<String, WorktreeAutoRemovePref> {
    read_prefs_strict(dure_home).unwrap_or_default()
}

/// True only when `worktree-auto-remove-v1.json` is strictly readable and
/// `repo_key` is currently enabled. Missing, corrupt, unreadable, symlinked,
/// or disabled records return `false`.
pub fn is_project_enabled(dure_home: &Path, repo_key: &str) -> bool {
    read_prefs_strict(dure_home)
        .ok()
        .and_then(|prefs| prefs.get(repo_key).map(|pref| pref.enabled))
        .unwrap_or(false)
}

/// Cross-pass resume state for automatic finished-worktree sweeps across
/// registered projects: remembers the last project that hit the sweep budget
/// (so the next pass starts with the next project) and each project's last
/// visited worktree path.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorktreeAutoRemoveProgress {
    pub project_cursor: Option<String>,
    pub worktree_cursors: BTreeMap<String, Option<String>>,
}

impl WorktreeAutoRemoveProgress {
    pub fn clear(&mut self) {
        self.project_cursor = None;
        self.worktree_cursors.clear();
    }
}

/// Default per-pass scan budget and per-project removal cap for background sweeps.
pub const AUTO_REMOVE_SCAN_BUDGET: Duration = Duration::from_secs(15);
pub const AUTO_REMOVE_MAX_PER_PROJECT: usize = 16;

/// Records non-empty outcomes from a sweep pass in `worktree-auto-remove-history-v1.json`.
pub fn record_sweep_history(
    dure_home: &Path,
    outcomes: &[(String, WorktreeAutoRemoveOutcome)],
    removed_at_ms: i64,
) -> u32 {
    let mut total = 0_u32;
    for (key, outcome) in outcomes {
        let _ = record_history(dure_home, key, *outcome, removed_at_ms);
        total = total.saturating_add(outcome.removed_count);
    }
    total
}

/// Sweeps opted-in repositories in deterministic key order, resuming with the
/// next project after the one that used the previous pass's budget so later
/// projects never starve, and rechecking each project's switch under the
/// removal permit immediately before every removal.
#[allow(clippy::too_many_arguments)]
pub fn sweep_opted_in_repositories(
    dure_home: &Path,
    roots: &[PathBuf],
    protected_roots: &[PathBuf],
    now: SystemTime,
    min_age: Duration,
    max_per_project: usize,
    progress: &mut WorktreeAutoRemoveProgress,
    stopped: impl Fn() -> bool + Sync,
) -> Vec<(String, WorktreeAutoRemoveOutcome)> {
    let enabled_keys: BTreeSet<String> = read_prefs(dure_home)
        .into_iter()
        .filter_map(|(key, pref)| pref.enabled.then_some(key))
        .collect();
    if enabled_keys.is_empty() {
        progress.project_cursor = None;
        progress.worktree_cursors.clear();
        return Vec::new();
    }
    progress
        .worktree_cursors
        .retain(|key, _| enabled_keys.contains(key));

    let mut by_key: BTreeMap<String, PathBuf> = BTreeMap::new();
    for root in roots {
        if let Some(key) = repository_key(root)
            && enabled_keys.contains(&key)
        {
            by_key.entry(key).or_insert_with(|| root.clone());
        }
    }
    let targets: Vec<(String, PathBuf)> = by_key.into_iter().collect();
    if targets.is_empty() {
        progress.project_cursor = None;
        return Vec::new();
    }

    let start = progress
        .project_cursor
        .as_deref()
        .map(|after| {
            targets
                .iter()
                .position(|(key, _)| key.as_str() > after)
                .unwrap_or(0)
        })
        .unwrap_or(0);

    let mut outcomes = Vec::new();
    let mut last_project: Option<String> = None;
    let mut completed = true;
    for index in (start..targets.len()).chain(0..start) {
        if stopped() {
            completed = false;
            break;
        }
        let (key, root) = &targets[index];
        last_project = Some(key.clone());
        let cursor = progress.worktree_cursors.entry(key.clone()).or_insert(None);
        if let Ok(outcome) = auto_remove_repository_worktrees(
            root,
            protected_roots,
            now,
            min_age,
            max_per_project,
            cursor,
            || is_project_enabled(dure_home, key),
            &stopped,
        ) && outcome.removed_count > 0
        {
            outcomes.push((key.clone(), outcome));
        }
        if stopped() {
            completed = false;
            break;
        }
    }
    if completed {
        progress.project_cursor = None;
    } else if let Some(last_project) = last_project {
        progress.project_cursor = Some(last_project);
    }
    outcomes
}

/// Reads per-repository last auto-removal summaries from `dure_home`.
pub fn read_history(dure_home: &Path) -> BTreeMap<String, WorktreeAutoRemoveHistory> {
    let Some(file) = read_private_json::<HistoryFile>(&history_path(dure_home)) else {
        return BTreeMap::new();
    };
    if file.schema_version != SCHEMA_VERSION || file.projects.len() > MAX_ENTRIES {
        return BTreeMap::new();
    }
    file.projects
}

/// Joins preference and last-removed history for each requested local project
/// path, keyed by the caller's path string.
pub fn project_states(
    dure_home: &Path,
    repos: &[String],
) -> Result<BTreeMap<String, WorktreeAutoRemoveProjectState>, GitCheckoutInstanceError> {
    let prefs = read_prefs_strict(dure_home)?;
    let history = read_history(dure_home);
    let mut states = BTreeMap::new();
    for repo in repos {
        let key = repository_key(Path::new(repo));
        let pref = key
            .as_deref()
            .and_then(|key| prefs.get(key))
            .cloned()
            .unwrap_or_default();
        let last_removed = key.as_deref().and_then(|key| history.get(key)).cloned();
        states.insert(
            repo.clone(),
            WorktreeAutoRemoveProjectState {
                enabled: pref.enabled,
                offer_dismissed: pref.offer_dismissed,
                last_removed,
            },
        );
    }
    Ok(states)
}

/// Updates one repository's preference in `worktree-auto-remove-v1.json`
/// (desktop Settings → Storage only) under an exclusive file lock, refusing to
/// overwrite a corrupt or unreadable record, and returns its current state.
pub fn update_pref(
    dure_home: &Path,
    repository: &Path,
    update: impl FnOnce(&mut WorktreeAutoRemovePref),
) -> Result<WorktreeAutoRemoveProjectState, GitCheckoutInstanceError> {
    let key = repository_key(repository).ok_or_else(|| {
        GitCheckoutInstanceError::new(
            "worktree_request_invalid",
            "auto-remove setting requires a valid local Git repository",
        )
    })?;
    let _lock = lock_prefs(dure_home)?;
    let mut projects = read_prefs_strict(dure_home)?;
    let entry = projects.entry(key.clone()).or_default();
    update(entry);
    let pref = entry.clone();
    if !pref.enabled && !pref.offer_dismissed {
        projects.remove(&key);
    }
    if projects.len() > MAX_ENTRIES {
        return Err(GitCheckoutInstanceError::new(
            "worktree_request_invalid",
            "too many projects configured for worktree auto-remove",
        ));
    }
    write_private_json(
        &prefs_path(dure_home),
        &PrefsFile {
            schema_version: SCHEMA_VERSION,
            projects,
        },
    )?;
    let last_removed = read_history(dure_home).remove(&key);
    Ok(WorktreeAutoRemoveProjectState {
        enabled: pref.enabled,
        offer_dismissed: pref.offer_dismissed,
        last_removed,
    })
}

/// Records the latest non-empty automatic removal summary for one repository
/// in `worktree-auto-remove-history-v1.json` (`dure-control-plane` only).
pub fn record_history(
    dure_home: &Path,
    repo_key: &str,
    outcome: WorktreeAutoRemoveOutcome,
    removed_at_ms: i64,
) -> Result<(), GitCheckoutInstanceError> {
    if outcome.removed_count == 0 {
        return Ok(());
    }
    let mut projects = read_history(dure_home);
    projects.insert(
        repo_key.to_owned(),
        WorktreeAutoRemoveHistory {
            removed_count: outcome.removed_count,
            freed_bytes: outcome.freed_bytes,
            removed_at_ms,
        },
    );
    while projects.len() > MAX_ENTRIES {
        let Some(oldest) = projects
            .iter()
            .min_by_key(|(_, entry)| entry.removed_at_ms)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        projects.remove(&oldest);
    }
    write_private_json(
        &history_path(dure_home),
        &HistoryFile {
            schema_version: SCHEMA_VERSION,
            projects,
        },
    )
}

fn symlink_mtime(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path).ok()?.modified().ok()
}

/// Latest observed activity time for a linked worktree across its authority
/// reference (updated when claims are acquired or released; falling back to
/// `packed-refs` / `reftable/tables.list` if packed, and failing closed when
/// none can be observed), `HEAD`, `logs/HEAD`, and the worktree root.
///
/// The Git admin directory itself and `index` are intentionally excluded:
/// unrelated Git operations refresh them, and staged changes already keep a
/// worktree as uncommitted.
pub fn checkout_last_used_at(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
) -> Option<SystemTime> {
    // Authority ref update time is mandatory: if we cannot observe when the
    // last claim was released (loose ref, packed-refs, or reftable), fail
    // closed rather than falling back to older worktree mtimes.
    let ref_path = authority_ref_path(repository, instance)?;
    let git_common_dir = Path::new(&instance.git_common_dir);
    let authority_mtime = symlink_mtime(&ref_path)
        .or_else(|| symlink_mtime(&git_common_dir.join("packed-refs")))
        .or_else(|| symlink_mtime(&git_common_dir.join("reftable").join("tables.list")))?;

    let git_dir = Path::new(&instance.git_dir);
    let checkout = Path::new(&instance.canonical_path);
    let paths = [
        git_dir.join("HEAD"),
        git_dir.join("logs").join("HEAD"),
        checkout.to_path_buf(),
    ];
    let mut latest = authority_mtime;
    for path in paths {
        if let Some(modified) = symlink_mtime(&path)
            && modified > latest
        {
            latest = modified;
        }
    }
    Some(latest)
}

fn time_is_idle_for(modified: SystemTime, now: SystemTime, min_age: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|elapsed| elapsed >= min_age)
}

fn checkout_files_idle_for(
    instance: &GitCheckoutInstanceV1,
    now: SystemTime,
    min_age: Duration,
) -> bool {
    let git_dir = Path::new(&instance.git_dir);
    let checkout = Path::new(&instance.canonical_path);
    let Some(head_mtime) = symlink_mtime(&git_dir.join("HEAD")) else {
        return false;
    };
    let Some(root_mtime) = symlink_mtime(checkout) else {
        return false;
    };
    if !time_is_idle_for(head_mtime, now, min_age) || !time_is_idle_for(root_mtime, now, min_age) {
        return false;
    }
    if let Some(reflog_mtime) = symlink_mtime(&git_dir.join("logs").join("HEAD"))
        && !time_is_idle_for(reflog_mtime, now, min_age)
    {
        return false;
    }
    true
}

/// True only when a worktree's last-use time can be read and is at least
/// `min_age` before `now`. Future timestamps and unreadable metadata fail
/// closed (`false`).
pub fn is_idle_for(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
    now: SystemTime,
    min_age: Duration,
) -> bool {
    let Some(last_used) = checkout_last_used_at(repository, instance) else {
        return false;
    };
    time_is_idle_for(last_used, now, min_age)
}

/// Removes up to `max_removals` finished worktrees in `repository` that meet
/// every automatic-removal condition without walking the main checkout or
/// kept worktrees' build output:
/// 1. Dure created it, no claim or retained working directory holds it (live
///    agent, shell/program, or kept stopped agent), unlocked, no nested repo.
/// 2. At least `min_age` (24 hours) has passed since its last use (checked
///    before running `git status`).
/// 3. Everything in it is on the default branch (squash merges included).
/// 4. Part 1's ignored-files rule lets it go (`include_ignored` is always
///    empty; plain `git worktree remove` keeps branches and commits).
///
/// Resumes right after `*cursor` (deterministic path order, wrapping around)
/// so large repositories make steady progress across passes when the budget
/// expires; clears `*cursor` when a full pass completes.
///
/// Under the authoritative removal permit (`reclaim_checkout_if`), verifies
/// that `still_enabled()` is still true (stopping immediately if the person
/// switched it off or the prefs file became unreadable), that the permit's
/// authority revision immediately follows the pre-check revision (so no claim
/// slipped in without treating the permit's own write as a use), that `HEAD`,
/// `logs/HEAD` and the checkout root are still idle, and that HEAD is still
/// merged into the default branch.
#[allow(clippy::too_many_arguments)]
pub fn auto_remove_repository_worktrees(
    repository: &Path,
    protected_roots: &[PathBuf],
    now: SystemTime,
    min_age: Duration,
    max_removals: usize,
    cursor: &mut Option<String>,
    still_enabled: impl Fn() -> bool,
    stopped: impl Fn() -> bool + Sync,
) -> Result<WorktreeAutoRemoveOutcome, GitCheckoutInstanceError> {
    if max_removals == 0 || stopped() || !still_enabled() {
        return Ok(WorktreeAutoRemoveOutcome::default());
    }
    let root = observe_repository(repository)?.checkout_root;
    let root_str = path_string(&root, "repository path")?;
    let worktrees = repository_worktrees(&root)?;
    let occupants = worktrees.occupants(protected_roots);
    let mut linked = worktrees.linked;
    linked.sort_by(|left, right| {
        left.path
            .to_string_lossy()
            .cmp(&right.path.to_string_lossy())
    });
    let start = cursor
        .as_deref()
        .map(|after| {
            linked
                .iter()
                .position(|worktree| worktree.path.to_string_lossy().as_ref() > after)
                .unwrap_or(0)
        })
        .unwrap_or(0);

    let mut outcome = WorktreeAutoRemoveOutcome::default();
    let mut attempted = 0_usize;
    let mut last_visited: Option<String> = None;
    let mut completed = true;
    for index in (start..linked.len()).chain(0..start) {
        if attempted >= max_removals || stopped() || !still_enabled() {
            completed = false;
            break;
        }
        let worktree = &linked[index];
        last_visited = Some(worktree.path.to_string_lossy().into_owned());

        // Cheap checks first (before running `git status`): Dure membership,
        // active claims, lock, nested checkouts, and the 24-hour idle window.
        let Ok(instance) = reobserve_git_checkout_instance_at(&root, &worktree.path) else {
            continue;
        };
        let registration = GitCheckoutRegistrationV1 {
            repository_path: root_str.clone(),
            instance,
        };
        if !matches!(
            reclaim_membership(&registration),
            Ok(ReclaimMembership::Idle)
        ) {
            continue;
        }
        let checkout_path = Path::new(&registration.instance.canonical_path);
        if worktree.locked || occupants.hold(checkout_path) {
            continue;
        }
        let Some(expected_revision) = authority_state_revision(&root, &registration.instance)
        else {
            continue;
        };
        if !is_idle_for(&root, &registration.instance, now, min_age) {
            continue;
        }

        let Some(candidate) = classify(&root, worktree, &occupants) else {
            continue;
        };
        if candidate.hold.is_some() || candidate.instance != registration.instance {
            continue;
        }
        if !head_is_merged_into_default_branch(checkout_path).unwrap_or(false) {
            continue;
        }
        attempted += 1;
        let instance = &candidate.instance;
        let expected_permit_revision = expected_revision.checked_add(1);
        let mut disabled_under_permit = false;
        let reclaim_outcome = reclaim_checkout_if(
            &root,
            instance,
            protected_roots,
            &[],
            |admitted_path, permit_revision| {
                if !still_enabled() {
                    disabled_under_permit = true;
                    return false;
                }
                expected_permit_revision.is_some()
                    && permit_revision == expected_permit_revision
                    && checkout_files_idle_for(instance, now, min_age)
                    && head_is_merged_into_default_branch(admitted_path).unwrap_or(false)
            },
        );
        if disabled_under_permit {
            completed = false;
            break;
        }
        if let GitCheckoutReclaimOutcome::Removed { freed_bytes } = reclaim_outcome {
            outcome.removed_count = outcome.removed_count.saturating_add(1);
            outcome.freed_bytes = outcome.freed_bytes.saturating_add(freed_bytes);
        }
    }
    if completed {
        *cursor = None;
    } else if let Some(last_visited) = last_visited {
        *cursor = Some(last_visited);
    }
    Ok(outcome)
}

#[cfg(all(test, unix))]
#[path = "auto_remove/tests.rs"]
mod tests;
