//! What a repository's checkouts occupy on disk, and which of them could go.
//!
//! Every checkout is listed with its build output, so growth can be traced to
//! the worktree that builds. A linked worktree the product created also
//! carries the reclaim classification; a removable one says why it can go:
//! its branch is merged into the default branch, or no session uses it.
//!
//! It runs only when asked, one walk per checkout at background priority. A
//! walk told to stop answers with the checkouts it measured and names the
//! rest. It changes nothing a person or session sees; the merged check's trial
//! merge leaves only unreferenced tree objects, which Git collects itself.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::build_output_reclaim::{GitCheckoutBuildOutputCandidate, reclaimable_build_outputs};
use super::disk_usage::{Measure, StoppedWalk, measure};
use super::disposable::head_is_merged_into_default_branch;
use super::reclaim::{
    GitCheckoutReclaimCandidate, ListedWorktree, Occupants, RepositoryWorktrees, classify,
    in_parallel, repository_worktrees, settle_removable,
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
    /// The checkouts a stopped walk did not measure whole, in the same order.
    /// Nothing is known about removing one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unmeasured: Vec<GitCheckoutUnmeasured>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutUnmeasured {
    pub path: String,
    /// The checked-out branch; `None` when detached.
    pub branch: Option<String>,
    /// The repository's own checkout rather than a linked worktree.
    pub main: bool,
    /// Build output read before the walk stopped: it holds at least this much.
    pub build_output_at_least_bytes: u64,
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
    /// Ignored `CACHEDIR.TAG` build output folders in a merged, unused linked
    /// worktree that may be removed without deleting the worktree (#2685).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reclaimable_build_outputs: Vec<GitCheckoutBuildOutputCandidate>,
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

/// A repository's checkouts as Git lists them, before any is measured.
pub struct GitCheckoutListing {
    root: PathBuf,
    repository_path: String,
    worktrees: RepositoryWorktrees,
    occupants: Occupants,
}

/// Lists every checkout of `repository`. `protected_roots` are the registered
/// project folders a removal must never take.
pub fn list_checkouts(
    repository: &Path,
    protected_roots: &[PathBuf],
) -> Result<GitCheckoutListing, GitCheckoutInstanceError> {
    let root = observe_repository(repository)?.checkout_root;
    let worktrees = repository_worktrees(&root)?;
    Ok(GitCheckoutListing {
        repository_path: path_string(&root, "repository checkout root")?,
        occupants: worktrees.occupants(protected_roots),
        worktrees,
        root,
    })
}

impl GitCheckoutListing {
    /// Every checkout with its build output, and for each linked worktree the
    /// product created, whether it may be removed and why. Once `stopped` says
    /// so no more is read, and the checkouts not measured whole are named.
    pub fn measure(&self, stopped: impl Fn() -> bool + Sync) -> GitCheckoutStorage {
        let listed: Vec<(&ListedWorktree, bool)> = self
            .worktrees
            .main
            .iter()
            .map(|main| (main, true))
            .chain(self.worktrees.linked.iter().map(|linked| (linked, false)))
            .collect();
        let measured = in_parallel(&listed, &stopped, |&(worktree, main)| {
            let reclaim = if main {
                None
            } else {
                classify(&self.root, worktree, &self.occupants)
            };
            entry(
                &self.root,
                worktree,
                main,
                reclaim,
                &self.occupants,
                &stopped,
            )
        });
        let mut storage = GitCheckoutStorage {
            repository_path: self.repository_path.clone(),
            volume: checkout_volume(&self.root),
            checkouts: Vec::new(),
            unmeasured: Vec::new(),
        };
        for (&(worktree, main), measured) in listed.iter().zip(measured) {
            match measured {
                Some(Ok(entry)) => storage.checkouts.push(entry),
                partly => storage.unmeasured.push(GitCheckoutUnmeasured {
                    path: checkout_path(worktree).to_string_lossy().into_owned(),
                    branch: worktree.branch_name(),
                    main,
                    build_output_at_least_bytes: partly
                        .and_then(Result::err)
                        .map_or(0, |walk| walk.build_output_bytes),
                }),
            }
        }
        storage
    }
}

/// Lists and measures every checkout of `repository`, however long it takes.
pub fn inspect_checkout_storage(
    repository: &Path,
    protected_roots: &[PathBuf],
) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
    Ok(list_checkouts(repository, protected_roots)?.measure(|| false))
}

fn checkout_path(worktree: &ListedWorktree) -> PathBuf {
    dunce::canonicalize(&worktree.path).unwrap_or_else(|_| worktree.path.clone())
}

/// One walk per checkout: a removable one is measured whole, with its build
/// output counted on the way; any other only where build output can be.
fn entry(
    repository: &Path,
    worktree: &ListedWorktree,
    main: bool,
    mut reclaim: Option<GitCheckoutReclaimCandidate>,
    occupants: &Occupants,
    stopped: impl Fn() -> bool,
) -> Result<GitCheckoutStorageEntry, StoppedWalk> {
    let path = checkout_path(worktree);
    let removable = reclaim
        .as_mut()
        .filter(|candidate| candidate.hold.is_none());
    let what = if removable.is_some() {
        Measure::Everything
    } else {
        Measure::BuildOutput
    };
    let usage = measure(&path, what, stopped)?;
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
    let reclaimable_build_outputs = if main || worktree.locked || usage.incomplete {
        Vec::new()
    } else {
        reclaimable_build_outputs(
            repository,
            &path,
            reclaim.as_ref(),
            occupants,
            &usage.build_output_sizes,
        )
    };
    Ok(GitCheckoutStorageEntry {
        build_output_bytes: usage.build_output_bytes,
        path: path.to_string_lossy().into_owned(),
        branch: worktree.branch_name(),
        main,
        reclaim,
        reclaim_reason,
        reclaimable_build_outputs,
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
