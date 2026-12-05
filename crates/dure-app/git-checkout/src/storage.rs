//! What a repository's checkouts occupy on disk, and which of them could go.
//!
//! Every checkout is listed with its build output, so growth can be traced to
//! the worktree that builds. A linked worktree the product created also
//! carries the reclaim classification; a removable one says why it can go:
//! its branch is merged into the default branch, or no session uses it.
//!
//! It runs only when asked, one walk per checkout at background priority, and
//! stops when cancelled. It changes nothing a person or session sees; the
//! merged check's trial merge leaves only unreferenced tree objects, which
//! Git collects itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use super::disk_usage::{Measure, measure};
use super::disposable::head_is_merged_into_default_branch;
use super::reclaim::{
    GitCheckoutReclaimCandidate, ListedWorktree, classify, in_parallel, repository_worktrees,
    settle_removable,
};
use super::{GitCheckoutInstanceError, observe_repository, path_string};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutStorage {
    pub repository_path: String,
    /// The volume holding the repository; `None` when it cannot be read.
    pub volume: Option<GitCheckoutVolume>,
    /// The main checkout first, then linked worktrees as Git lists them.
    pub checkouts: Vec<GitCheckoutStorageEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutVolume {
    /// Equal for repositories on the same volume of this host.
    pub id: String,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

const GIB: u64 = 1024 * 1024 * 1024;
/// A release build of the desktop app alone needs well over 10 GiB.
const LOW_FREE_BYTES: u64 = 20 * GIB;
/// On a small disk, a tenth of it is the line instead.
const LOW_FREE_DIVISOR: u64 = 10;

impl GitCheckoutVolume {
    /// Free space below this is low: 20 GiB, or a tenth of a disk smaller
    /// than 200 GiB. The desktop's low-disk notice draws the same line
    /// (`src/lib/scm/worktrees/worktreeReclaim.ts`); both answer the cases in
    /// `test-vectors/low-disk-v1.json`.
    pub fn low_line(&self) -> u64 {
        LOW_FREE_BYTES.min(self.total_bytes / LOW_FREE_DIVISOR)
    }

    /// A volume that reported no size is never called low.
    pub fn is_low(&self) -> bool {
        self.total_bytes > 0
            && self.free_bytes < LOW_FREE_BYTES
            && u128::from(self.free_bytes) * u128::from(LOW_FREE_DIVISOR)
                < u128::from(self.total_bytes)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutStorageEntry {
    pub path: String,
    /// The checked-out branch; `None` when detached.
    pub branch: Option<String>,
    /// The repository's own checkout rather than a linked worktree.
    pub main: bool,
    pub build_output_bytes: u64,
    /// Present for a linked worktree the product created.
    pub reclaim: Option<GitCheckoutReclaimCandidate>,
    /// Present when `reclaim` offers it for removal.
    pub reclaim_reason: Option<GitCheckoutReclaimReason>,
}

/// Why a removable worktree can go.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitCheckoutReclaimReason {
    /// Everything its branch changed is on the default branch.
    Merged,
    /// No session or agent uses it any more.
    NoSession,
}

/// The Git common directory of the repository holding `path`: the same for
/// its main checkout, its linked worktrees and any folder inside them, and
/// different for a separate repository nested in one of them.
pub fn git_repository_identity(path: &Path) -> Result<PathBuf, GitCheckoutInstanceError> {
    Ok(observe_repository(path)?.git_common_dir)
}

/// Every checkout of `repository` with its build output, and for each linked
/// worktree the product created, whether it may be removed and why.
/// `protected_roots` are the registered project folders a removal must never
/// take. Fails with `storage_inspection_cancelled` once `cancel` is set.
pub fn inspect_checkout_storage(
    repository: &Path,
    protected_roots: &[PathBuf],
    cancel: &AtomicBool,
) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
    let root = observe_repository(repository)?.checkout_root;
    let worktrees = repository_worktrees(&root)?;
    let occupants = worktrees.occupants(protected_roots);
    let listed: Vec<(&ListedWorktree, bool)> = worktrees
        .main
        .iter()
        .map(|main| (main, true))
        .chain(worktrees.linked.iter().map(|linked| (linked, false)))
        .collect();
    let checkouts = in_parallel(&listed, cancel, |&(worktree, main)| {
        let reclaim = if main {
            None
        } else {
            classify(&root, worktree, &occupants)
        };
        entry(worktree, main, reclaim, cancel)
    });
    if cancel.load(Ordering::Relaxed) || checkouts.len() != listed.len() {
        return Err(GitCheckoutInstanceError::new(
            "storage_inspection_cancelled",
            "the storage inspection was cancelled",
        ));
    }
    Ok(GitCheckoutStorage {
        repository_path: path_string(&root, "repository checkout root")?,
        volume: checkout_volume(&root),
        checkouts,
    })
}

/// One walk per checkout: a removable one is measured whole, with its build
/// output counted on the way; any other only where build output can be.
fn entry(
    worktree: &ListedWorktree,
    main: bool,
    mut reclaim: Option<GitCheckoutReclaimCandidate>,
    cancel: &AtomicBool,
) -> Option<GitCheckoutStorageEntry> {
    let path = dunce::canonicalize(&worktree.path).unwrap_or_else(|_| worktree.path.clone());
    let removable = reclaim
        .as_mut()
        .filter(|candidate| candidate.hold.is_none());
    let what = if removable.is_some() {
        Measure::Everything
    } else {
        Measure::BuildOutput
    };
    let usage = measure(&path, what, cancel)?;
    let reclaim_reason = removable.and_then(|candidate| {
        settle_removable(candidate, &usage);
        candidate.hold.is_none().then(|| {
            if head_is_merged_into_default_branch(&path).unwrap_or(false) {
                GitCheckoutReclaimReason::Merged
            } else {
                GitCheckoutReclaimReason::NoSession
            }
        })
    });
    Some(GitCheckoutStorageEntry {
        build_output_bytes: usage.build_output_bytes,
        path: path.to_string_lossy().into_owned(),
        branch: worktree.branch_name(),
        main,
        reclaim,
        reclaim_reason,
    })
}

/// The free and total space of the volume holding `path`. Reads no folder.
pub fn checkout_volume(path: &Path) -> Option<GitCheckoutVolume> {
    Some(GitCheckoutVolume {
        id: volume_id(path)?,
        free_bytes: fs2::available_space(path).ok()?,
        total_bytes: fs2::total_space(path).ok()?,
    })
}

#[cfg(unix)]
fn volume_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    Some(std::fs::metadata(path).ok()?.dev().to_string())
}

#[cfg(not(unix))]
fn volume_id(path: &Path) -> Option<String> {
    let prefix = path.components().next()?;
    Some(prefix.as_os_str().to_string_lossy().into_owned())
}

#[cfg(all(test, unix))]
#[path = "storage/tests.rs"]
mod tests;
