//! Per-project opt-in automatic removal of finished worktrees (#4806).
//!
//! Two private JSON records under `DURE_HOME`, each with a single writer:
//! - `worktree-auto-remove-v1.json`: written only by the desktop app (Settings
//!   → Storage) when the person turns `"Remove finished worktrees"` on/off or
//!   dismisses the one-time offer; read-only by `dure-control-plane`.
//! - `worktree-auto-remove-history-v1.json`: written only by
//!   `dure-control-plane` when a background pass removes worktrees; read-only
//!   by the desktop app to display one quiet line naming what went and when.
//!
//! Off by default. Any missing, unreadable, symlinked, or malformed preference
//! file fails closed (nothing is removed automatically).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::authority::authority_ref_path;
use super::disposable::head_is_merged_into_default_branch;
use super::reclaim::{GitCheckoutReclaimOutcome, reclaim_checkout};
use super::storage::{GitCheckoutReclaimReason, list_checkouts};
use super::{
    GitCheckoutInstanceError, GitCheckoutInstanceV1, INSTANCE_TOKEN_FILE, observe_repository,
    path_string,
};

/// Minimum idle time since a worktree's last use before automatic removal.
pub const AUTO_REMOVE_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const SCHEMA_VERSION: u16 = 1;
const PREFS_FILE: &str = "worktree-auto-remove-v1.json";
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

/// Canonical repository checkout root used as the shared key across Settings →
/// Storage and `dure-control-plane`.
pub fn repository_key(path: &Path) -> Option<String> {
    let root = observe_repository(path).ok()?.checkout_root;
    path_string(&root, "repository checkout root").ok()
}

fn prefs_path(dure_home: &Path) -> PathBuf {
    dure_home.join(PREFS_FILE)
}

fn history_path(dure_home: &Path) -> PathBuf {
    dure_home.join(HISTORY_FILE)
}

fn read_private_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let bytes = dure_private_files::read_owned_file(path, MAX_RECORD_BYTES).ok()?;
    serde_json::from_slice(&bytes).ok()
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
    let write_result = (|| -> std::io::Result<()> {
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

/// Reads per-repository auto-remove preferences from `dure_home`.
/// Missing, unreadable, symlinked, or invalid records fail closed (all off).
pub fn read_prefs(dure_home: &Path) -> BTreeMap<String, WorktreeAutoRemovePref> {
    let Some(file) = read_private_json::<PrefsFile>(&prefs_path(dure_home)) else {
        return BTreeMap::new();
    };
    if file.schema_version != SCHEMA_VERSION || file.projects.len() > MAX_ENTRIES {
        return BTreeMap::new();
    }
    file.projects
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
) -> BTreeMap<String, WorktreeAutoRemoveProjectState> {
    let prefs = read_prefs(dure_home);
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
    states
}

/// Updates one repository's preference in `worktree-auto-remove-v1.json`
/// (desktop Settings → Storage only) and returns its current combined state.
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
    let mut projects = read_prefs(dure_home);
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

/// Latest observed activity time for a linked worktree across its authority
/// reference (updated when claims are acquired or released), its private Git
/// admin files, and the worktree root itself. Uses `symlink_metadata` so
/// symlinks are never followed.
pub fn checkout_last_used_at(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
) -> Option<SystemTime> {
    let git_dir = Path::new(&instance.git_dir);
    let checkout = Path::new(&instance.canonical_path);
    let mut paths = vec![
        git_dir.to_path_buf(),
        git_dir.join("HEAD"),
        git_dir.join("index"),
        git_dir.join("logs").join("HEAD"),
        git_dir.join(INSTANCE_TOKEN_FILE),
        checkout.to_path_buf(),
        checkout.join(".git"),
    ];
    if let Some(ref_path) = authority_ref_path(repository, instance) {
        paths.push(ref_path);
    }
    let mut latest: Option<SystemTime> = None;
    for path in paths {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        latest = Some(match latest {
            Some(current) if current >= modified => current,
            _ => modified,
        });
    }
    latest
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
    now.duration_since(last_used)
        .is_ok_and(|elapsed| elapsed >= min_age)
}

/// Removes up to `max_removals` finished worktrees in `repository` that meet
/// every automatic-removal condition:
/// 1. Dure created it, no claim or retained working directory holds it (live
///    agent, shell/program, or kept stopped agent), unlocked, no nested repo.
/// 2. Everything in it is on the default branch (squash merges included),
///    re-checked right before removal.
/// 3. At least `min_age` (24 hours) has passed since its last use.
/// 4. Part 1's ignored-files rule lets it go (`include_ignored` is always
///    empty; plain `git worktree remove` keeps branches and commits).
pub fn auto_remove_repository_worktrees(
    repository: &Path,
    protected_roots: &[PathBuf],
    now: SystemTime,
    min_age: Duration,
    max_removals: usize,
    stopped: impl Fn() -> bool + Sync,
) -> Result<WorktreeAutoRemoveOutcome, GitCheckoutInstanceError> {
    if max_removals == 0 || stopped() {
        return Ok(WorktreeAutoRemoveOutcome::default());
    }
    let storage = list_checkouts(repository, protected_roots)?.measure(&stopped);
    let mut outcome = WorktreeAutoRemoveOutcome::default();
    let mut attempted = 0_usize;
    for entry in storage.checkouts {
        if attempted >= max_removals || stopped() {
            break;
        }
        if entry.reclaim_reason != Some(GitCheckoutReclaimReason::Merged) {
            continue;
        }
        let Some(candidate) = entry.reclaim else {
            continue;
        };
        if candidate.hold.is_some() {
            continue;
        }
        if !is_idle_for(repository, &candidate.instance, now, min_age) {
            continue;
        }
        let checkout_path = Path::new(&candidate.instance.canonical_path);
        // Re-check merged state live (including squash merges) right before
        // removing, in case the worktree gained a commit since the scan.
        if !head_is_merged_into_default_branch(checkout_path).unwrap_or(false) {
            continue;
        }
        if !is_idle_for(repository, &candidate.instance, now, min_age) {
            continue;
        }
        attempted += 1;
        if let GitCheckoutReclaimOutcome::Removed { freed_bytes } =
            reclaim_checkout(repository, &candidate.instance, protected_roots, &[])
        {
            outcome.removed_count = outcome.removed_count.saturating_add(1);
            outcome.freed_bytes = outcome.freed_bytes.saturating_add(freed_bytes);
        }
    }
    Ok(outcome)
}

#[cfg(all(test, unix))]
#[path = "auto_remove/tests.rs"]
mod tests;
