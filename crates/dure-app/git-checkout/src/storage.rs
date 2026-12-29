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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::build_output_reclaim::{
    GitCheckoutBuildOutputCandidate, can_have_reclaimable_build_outputs,
    collect_reclaimable_build_outputs,
};
use super::disk_usage::{Measure, measure};
use super::reclaim::{
    CheapClassification, GitCheckoutReclaimCandidate, ListedWorktree, Occupants,
    RepositoryScanContext, RepositoryWorktrees, classify_cheap, finish_classify, in_parallel,
    repository_worktrees_in, settle_removable,
};
use super::{GitCheckoutInstanceError, GitCheckoutScan, observe_repository_in, path_string};

/// Active checkout and directory claim IDs by canonical worktree path. Never serialized.
pub type GitCheckoutHolders = BTreeMap<String, BTreeSet<dure_app_protocol::OperationIdV1>>;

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

fn is_false(value: &bool) -> bool {
    !*value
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
    /// True when the size walk for this checkout was skipped or stopped
    /// before completion (`build_output_bytes` is a lower bound, or `0` when
    /// no walk ran). Omitted when measured in full.
    #[serde(default, skip_serializing_if = "is_false")]
    pub build_output_incomplete: bool,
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
    GitCheckoutScan::UNLIMITED.repository_identity(path)
}

/// A repository's checkouts as Git lists them, before any is measured.
pub struct GitCheckoutListing {
    root: PathBuf,
    git_common_dir: PathBuf,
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
    GitCheckoutScan::UNLIMITED.list_checkouts(repository, protected_roots)
}

impl GitCheckoutScan<'_> {
    pub fn repository_identity(self, path: &Path) -> Result<PathBuf, GitCheckoutInstanceError> {
        Ok(observe_repository_in(path, self)?.git_common_dir)
    }

    pub fn list_checkouts(
        self,
        repository: &Path,
        protected_roots: &[PathBuf],
    ) -> Result<GitCheckoutListing, GitCheckoutInstanceError> {
        let observed = observe_repository_in(repository, self)?;
        let root = observed.checkout_root;
        let worktrees = repository_worktrees_in(&root, self)?;
        Ok(GitCheckoutListing {
            repository_path: path_string(&root, "repository checkout root")?,
            occupants: worktrees.occupants(protected_roots),
            worktrees,
            root,
            git_common_dir: observed.git_common_dir,
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum MeasureScope {
    /// Check all checkouts first, then sizes for those that can go, then build
    /// output for remaining kept checkouts while time remains.
    All,
    /// Check all checkouts first, then sizes only for worktrees that can go
    /// and merged unused worktrees eligible for build-output reclaim.
    ReclaimOnly,
    /// Check linked worktrees only and measure sizes only for those that can go.
    WorktreesOnly,
}

impl GitCheckoutListing {
    /// Every checkout with its build output, and for each linked worktree the
    /// product created, whether it may be removed and why.
    ///
    /// Checks all worktrees first (cheap local checks before Git checks), then
    /// measures sizes afterwards starting with those that can go (#4806). A
    /// worktree whose size walk did not finish before `stopped` stays in
    /// `checkouts` with `size_bytes: None` and is still offered; checkouts not
    /// checked at all before `stopped` are named under `unmeasured`.
    pub fn measure(
        &self,
        stopped: impl Fn() -> bool + Sync,
    ) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
        self.measure_with_scope(
            MeasureScope::All,
            GitCheckoutScan::new(None, &stopped),
            None,
        )
    }

    /// Checks every worktree first and measures sizes only for those that can
    /// go, skipping build-output walks for kept checkouts (#4806).
    pub fn measure_reclaim(
        &self,
        stopped: impl Fn() -> bool + Sync,
    ) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
        self.measure_with_scope(
            MeasureScope::ReclaimOnly,
            GitCheckoutScan::new(None, &stopped),
            None,
        )
    }

    /// A bounded inspection. Only a full report needs to resolve holder names.
    pub fn measure_for_inspection(
        &self,
        scan: GitCheckoutScan<'_>,
        reclaim_only: bool,
    ) -> Result<(GitCheckoutStorage, GitCheckoutHolders), GitCheckoutInstanceError> {
        let mut holders = GitCheckoutHolders::new();
        let storage = if reclaim_only {
            self.measure_with_scope(MeasureScope::ReclaimOnly, scan, None)?
        } else {
            self.measure_with_scope(MeasureScope::All, scan, Some(&mut holders))?
        };
        Ok((storage, holders))
    }

    pub(super) fn measure_worktrees_only(
        &self,
        stopped: impl Fn() -> bool + Sync,
    ) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
        self.measure_with_scope(
            MeasureScope::WorktreesOnly,
            GitCheckoutScan::new(None, &stopped),
            None,
        )
    }

    fn measure_with_scope(
        &self,
        scope: MeasureScope,
        scan: GitCheckoutScan<'_>,
        mut holders: Option<&mut GitCheckoutHolders>,
    ) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
        let stopped = || scan.stopped();
        let include_main = scope != MeasureScope::WorktreesOnly;
        let listed: Vec<(&ListedWorktree, bool)> = self
            .worktrees
            .main
            .iter()
            .filter(|_| include_main)
            .map(|main| (main, true))
            .chain(self.worktrees.linked.iter().map(|linked| (linked, false)))
            .collect();
        let mut storage = GitCheckoutStorage {
            repository_path: self.repository_path.clone(),
            volume: include_main.then(|| checkout_volume(&self.root)).flatten(),
            checkouts: Vec::new(),
            unmeasured: Vec::new(),
        };
        // If the batch read stops because the scan deadline or cancellation
        // fired, leave every checkout unmeasured. A real read failure while
        // time remains must surface as an error rather than an empty list or
        // a false timeout (#5270).
        let ctx = match RepositoryScanContext::load(
            &self.root,
            &self.git_common_dir,
            &self.worktrees,
            &self.occupants,
            scan,
        ) {
            Ok(ctx) => ctx,
            Err(error) if scan.stopped() || error.code == "worktree_scan_stopped" => {
                storage.unmeasured = listed
                    .iter()
                    .map(|&(w, main)| unmeasured_entry(w, main, 0))
                    .collect();
                return Ok(storage);
            }
            Err(error) => return Err(error),
        };
        type Observed = Result<Option<super::GitCheckoutInstanceV1>, GitCheckoutInstanceError>;
        struct Item<'a> {
            worktree: &'a ListedWorktree,
            path: PathBuf,
            observed: Option<Observed>,
            entry: GitCheckoutStorageEntry,
            measured: bool,
        }
        let make = |worktree: &ListedWorktree, path: &Path, main, reclaim, reclaim_reason| {
            GitCheckoutStorageEntry {
                path: path.to_string_lossy().into_owned(),
                branch: worktree.branch_name(),
                main,
                build_output_bytes: 0,
                build_output_incomplete: false,
                reclaim,
                reclaim_reason,
                reclaimable_build_outputs: Vec::new(),
            }
        };
        // Phase 1a: cheap local/in-memory checks for every checkout first.
        let mut checked: Vec<Option<Item<'_>>> = (0..listed.len()).map(|_| None).collect();
        let mut need_git = Vec::new();
        for (index, &(worktree, main)) in listed.iter().enumerate() {
            if stopped() {
                break;
            }
            let path = checkout_path(worktree);
            if main {
                let entry = make(worktree, &path, true, None, None);
                checked[index] = Some(Item {
                    worktree,
                    path,
                    observed: None,
                    entry,
                    measured: false,
                });
                continue;
            }
            let classified = classify_cheap(&ctx, worktree, holders.as_deref_mut());
            if stopped() {
                break;
            }
            match classified {
                CheapClassification::NotCreated(obs) => {
                    let entry = make(worktree, &path, false, None, None);
                    checked[index] = Some(Item {
                        worktree,
                        path,
                        observed: Some(obs),
                        entry,
                        measured: false,
                    });
                }
                CheapClassification::Settled(candidate) => {
                    let entry = make(worktree, &path, false, Some(candidate), None);
                    checked[index] = Some(Item {
                        worktree,
                        path,
                        observed: None,
                        entry,
                        measured: false,
                    });
                }
                CheapClassification::NeedsGitChecks(instance) => {
                    need_git.push((index, worktree, path, instance));
                }
            }
        }
        // Phase 1b: Git status/reachability checks only for idle, unlocked,
        // non-containing Dure worktrees (before any merged/no-session labels
        // so label work never starves status checks on large repositories).
        let git_checked = in_parallel(&need_git, &stopped, |&(_, worktree, _, ref instance)| {
            finish_classify(&ctx, worktree, instance.clone())
        });
        for ((index, worktree, path, _), result) in need_git.into_iter().zip(git_checked) {
            if let Some(candidate) = result.flatten() {
                let entry = make(worktree, &path, false, Some(candidate), None);
                checked[index] = Some(Item {
                    worktree,
                    path,
                    observed: None,
                    entry,
                    measured: false,
                });
            }
        }
        let mut items = Vec::with_capacity(listed.len());
        for (&(worktree, main), item) in listed.iter().zip(checked) {
            match item {
                Some(item) => items.push(item),
                None => storage.unmeasured.push(unmeasured_entry(worktree, main, 0)),
            }
        }
        // Phase 1c: Merged / NoSession label for removable worktrees, in its
        // own pass after every worktree's status check. When `stopped` fires,
        // `reclaim_reason` stays `None` (never treated as merged) and the
        // worktree is still offered.
        if scope != MeasureScope::WorktreesOnly && !stopped() {
            let removable: Vec<usize> = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    item.entry
                        .reclaim
                        .as_ref()
                        .is_some_and(|candidate| candidate.hold.is_none())
                        .then_some(i)
                })
                .collect();
            let reasons = in_parallel(&removable, &stopped, |&i| {
                let item = &items[i];
                let merged = ctx
                    .default_branch
                    .head_is_merged(
                        &self.root,
                        &item.path,
                        item.worktree.head.as_deref(),
                        item.worktree.branch.is_some(),
                        scan,
                    )
                    .unwrap_or(false);
                (!stopped()).then_some(if merged {
                    GitCheckoutReclaimReason::Merged
                } else {
                    GitCheckoutReclaimReason::NoSession
                })
            });
            for (i, reason) in removable.into_iter().zip(reasons) {
                items[i].entry.reclaim_reason = reason.flatten();
            }
        }
        // Phase 2a: sizes afterwards, first for worktrees that can go
        // (removable and ignored-files). Unmeasured ones stay in `checkouts`
        // with `size_bytes: None` and are still offered.
        let walkable: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                item.entry
                    .reclaim
                    .as_ref()
                    .is_some_and(GitCheckoutReclaimCandidate::needs_whole_walk)
                    .then_some(i)
            })
            .collect();
        let whole_walks = in_parallel(&walkable, &stopped, |&i| {
            let item = &items[i];
            let walk = measure(&item.path, Measure::Everything, stopped);
            match walk {
                Ok(usage) => {
                    let reclaimable_build_outputs = if scope != MeasureScope::WorktreesOnly
                        && !usage.incomplete
                        && !usage.holds_repository
                        && can_have_reclaimable_build_outputs(
                            &ctx,
                            &item.path,
                            item.worktree.locked,
                            item.entry.reclaim.as_ref(),
                            item.observed.as_ref(),
                            item.worktree.head.as_deref(),
                            item.worktree.branch.is_some(),
                        ) {
                        collect_reclaimable_build_outputs(
                            &item.path,
                            &usage.build_output_sizes,
                            scan,
                        )
                    } else {
                        Vec::new()
                    };
                    Ok((usage, reclaimable_build_outputs))
                }
                Err(partial) => Err(partial),
            }
        });
        for (i, walk) in walkable.into_iter().zip(whole_walks) {
            if let Some(Ok((usage, reclaimable_build_outputs))) = walk {
                let item = &mut items[i];
                item.measured = !usage.incomplete;
                item.entry.build_output_bytes = usage.build_output_bytes;
                if let Some(candidate) = item.entry.reclaim.as_mut() {
                    settle_removable(candidate, &usage);
                    if candidate.hold.is_some() {
                        item.entry.reclaim_reason = None;
                    }
                }
                item.entry.reclaimable_build_outputs = reclaimable_build_outputs;
            } else if let Some(Err(partial)) = walk {
                items[i].entry.build_output_bytes = partial.build_output_bytes;
            }
        }
        // Phase 2b (`All` / `ReclaimOnly`): merged, unused linked worktrees
        // not offered whole (#2685). Each worker completes candidate validation
        // and collection before joining so earlier completed walks are never
        // discarded if a later walk hits `stopped()`.
        if scope != MeasureScope::WorktreesOnly && !stopped() {
            let unmeasured_linked: Vec<usize> = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| (!item.measured && !item.entry.main).then_some(i))
                .collect();
            let walks = in_parallel(&unmeasured_linked, &stopped, |&i| {
                let item = &items[i];
                if !can_have_reclaimable_build_outputs(
                    &ctx,
                    &item.path,
                    item.worktree.locked,
                    item.entry.reclaim.as_ref(),
                    item.observed.as_ref(),
                    item.worktree.head.as_deref(),
                    item.worktree.branch.is_some(),
                ) {
                    return None;
                }
                match measure(&item.path, Measure::BuildOutput, stopped) {
                    Ok(usage) => {
                        let candidates = if usage.incomplete {
                            Vec::new()
                        } else {
                            collect_reclaimable_build_outputs(
                                &item.path,
                                &usage.build_output_sizes,
                                scan,
                            )
                        };
                        Some(Ok((usage, candidates)))
                    }
                    Err(partial) => Some(Err(partial)),
                }
            });
            for (i, result) in unmeasured_linked.into_iter().zip(walks) {
                match result.flatten() {
                    Some(Ok((usage, candidates))) => {
                        let item = &mut items[i];
                        item.measured = !usage.incomplete;
                        item.entry.build_output_bytes = usage.build_output_bytes;
                        item.entry.reclaimable_build_outputs = candidates;
                    }
                    Some(Err(partial)) => {
                        items[i].entry.build_output_bytes = partial.build_output_bytes;
                    }
                    None => {}
                }
            }
        }
        // Phase 2c (`All` scope only): build output of remaining kept checkouts.
        if scope == MeasureScope::All && !stopped() {
            let remaining: Vec<usize> = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| (!item.measured).then_some(i))
                .collect();
            let walks = in_parallel(&remaining, &stopped, |&i| {
                measure(&items[i].path, Measure::BuildOutput, stopped)
            });
            for (i, walk) in remaining.into_iter().zip(walks) {
                match walk {
                    Some(Ok(usage)) => {
                        items[i].measured = !usage.incomplete;
                        items[i].entry.build_output_bytes = usage.build_output_bytes;
                    }
                    Some(Err(partial)) => {
                        items[i].entry.build_output_bytes = partial.build_output_bytes;
                    }
                    None => {}
                }
            }
        }
        for item in &mut items {
            item.entry.build_output_incomplete = !item.measured;
        }
        storage.checkouts = items.into_iter().map(|item| item.entry).collect();
        Ok(storage)
    }
}

/// Lists and measures every checkout of `repository`, however long it takes.
pub fn inspect_checkout_storage(
    repository: &Path,
    protected_roots: &[PathBuf],
) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
    list_checkouts(repository, protected_roots)?.measure(|| false)
}

fn checkout_path(worktree: &ListedWorktree) -> PathBuf {
    dunce::canonicalize(&worktree.path).unwrap_or_else(|_| worktree.path.clone())
}

fn unmeasured_entry(
    worktree: &ListedWorktree,
    main: bool,
    build_output_at_least_bytes: u64,
) -> GitCheckoutUnmeasured {
    GitCheckoutUnmeasured {
        path: checkout_path(worktree).to_string_lossy().into_owned(),
        branch: worktree.branch_name(),
        main,
        build_output_at_least_bytes,
    }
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
