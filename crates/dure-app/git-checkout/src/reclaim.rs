//! Offer finished checkouts back to the disk.
//!
//! Only a linked worktree this crate's checkout authority created is a
//! candidate. It is offered when removing it with plain `git worktree remove`
//! cannot lose anything: no claim or retained working directory holds it, Git
//! has not locked it, it has no uncommitted or untracked changes, and its HEAD
//! is on a branch or reachable from a branch, tag or remote ref. It must also
//! hold no other checkout: Dure excludes `.worktrees/` from Git status, so a
//! worktree or registered project nested inside it would read as clean and
//! be deleted with it. Removal keeps every branch and commit, so the checkout
//! can be created again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use dure_app_protocol::OperationIdV1;
use serde::Serialize;

use super::authority::{ReclaimMembership, ReclaimSnapshot, reclaim_membership};
use super::background::{in_background, lower_current_thread};
use super::disk_usage::{Measure, Usage, measure};
use super::disposable::DefaultBranchContext;
#[cfg(all(test, unix))]
use super::git_process::checkout_cleanliness;
use super::git_process::{
    CheckoutCleanliness, checkout_cleanliness_in_scan, git_output_with_timeout,
};
use super::ignored_files::GitCheckoutIgnoredFiles;
use super::{
    GitCheckoutHolders, GitCheckoutInstanceError, GitCheckoutInstanceV1, GitCheckoutRegistrationV1,
    GitCheckoutRemovalOperation, GitCheckoutRemovalPolicyV1, GitCheckoutRemovalRequestV1,
    GitCheckoutScan, observe_repository, path_string, reobserve_checkout_in_scan,
    reobserve_git_checkout_instance_at,
};

/// Checkouts inspected at once; see `in_parallel`.
const SCAN_WORKERS: usize = 4;

/// Why a checkout the product created is kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitCheckoutReclaimHold {
    /// A session, agent or removal still holds it.
    InUse,
    /// `git worktree lock` protects it.
    Locked,
    /// Another worktree of the repository, or a registered project, lies
    /// inside it and would be deleted with it.
    ContainsCheckout,
    /// It has uncommitted or untracked changes.
    Dirty,
    /// Its detached HEAD is on no branch, tag or remote ref.
    DetachedUnreachable,
    /// Clean to Git, except for ignored files that cannot simply be made again.
    IgnoredFiles,
    /// Git could not answer one of the checks.
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutReclaimCandidate {
    pub instance: GitCheckoutInstanceV1,
    /// The checked-out branch, without `refs/heads/`; `None` when detached.
    pub branch: Option<String>,
    /// `None` when it may be removed.
    pub hold: Option<GitCheckoutReclaimHold>,
    /// Bytes on disk, measured for removable checkouts and those held only for
    /// ignored files.
    pub size_bytes: Option<u64>,
    /// Present when `hold` is `Some(GitCheckoutReclaimHold::IgnoredFiles)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_files: Option<GitCheckoutIgnoredFiles>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutReclaimScan {
    pub repository_path: String,
    pub checkouts: Vec<GitCheckoutReclaimCandidate>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GitCheckoutReclaimOutcome {
    #[serde(rename_all = "camelCase")]
    Removed {
        freed_bytes: u64,
    },
    /// It changed since it was offered and is kept for this reason.
    #[serde(rename_all = "camelCase")]
    Kept {
        hold: GitCheckoutReclaimHold,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ignored_files: Option<GitCheckoutIgnoredFiles>,
    },
    Failed {
        code: String,
        message: String,
    },
}

/// One `git worktree list --porcelain` record.
#[derive(Debug, Default)]
pub(super) struct ListedWorktree {
    pub(super) path: PathBuf,
    pub(super) head: Option<String>,
    pub(super) branch: Option<String>,
    pub(super) locked: bool,
    prunable: bool,
    bare: bool,
}

impl ListedWorktree {
    /// The checked-out branch, without `refs/heads/`; `None` when detached.
    pub(super) fn branch_name(&self) -> Option<String> {
        self.branch.as_deref().map(|branch| {
            branch
                .strip_prefix("refs/heads/")
                .unwrap_or(branch)
                .to_owned()
        })
    }
}

/// A repository's worktrees that have a working tree on disk, as Git lists
/// them.
pub(super) struct RepositoryWorktrees {
    /// The repository's own checkout; `None` for a bare repository.
    pub(super) main: Option<ListedWorktree>,
    pub(super) linked: Vec<ListedWorktree>,
    /// Every path Git lists, bare and prunable included.
    listed_paths: Vec<PathBuf>,
}

impl RepositoryWorktrees {
    /// What lives inside a checkout of this repository, given the registered
    /// project roots the caller protects.
    pub(super) fn occupants(&self, protected_roots: &[PathBuf]) -> Occupants {
        let canonical = |path: &PathBuf| dunce::canonicalize(path).unwrap_or_else(|_| path.clone());
        Occupants {
            worktrees: self.listed_paths.iter().map(canonical).collect(),
            protected_roots: protected_roots.iter().map(canonical).collect(),
        }
    }

    fn listed_counts(
        &self,
        scan: GitCheckoutScan<'_>,
    ) -> Result<HashMap<PathBuf, usize>, GitCheckoutInstanceError> {
        let mut counts = HashMap::with_capacity(self.listed_paths.len());
        for path in &self.listed_paths {
            scan.check()?;
            if let Ok(canonical) = dunce::canonicalize(path) {
                *counts.entry(canonical).or_insert(0) += 1;
            }
        }
        Ok(counts)
    }
}

/// Per-repository facts loaded once per scan and shared by `storage.rs` and
/// `scan_reclaimable_checkouts` so hundreds of worktrees never repeat
/// repository observation, worktree listing, checkout-use ref reads,
/// working-directory claim locks, or default-branch resolution (#4806).
pub(super) struct RepositoryScanContext<'a> {
    pub(super) root: PathBuf,
    pub(super) git_common_dir: PathBuf,
    pub(super) worktrees_dir: Option<PathBuf>,
    pub(super) listed_counts: HashMap<PathBuf, usize>,
    pub(super) occupants: &'a Occupants,
    pub(super) snapshot: ReclaimSnapshot,
    pub(super) scan: GitCheckoutScan<'a>,
    pub(super) default_branch: DefaultBranchContext,
}

impl<'a> RepositoryScanContext<'a> {
    pub(super) fn load(
        root: &Path,
        git_common_dir: &Path,
        worktrees: &RepositoryWorktrees,
        occupants: &'a Occupants,
        scan: GitCheckoutScan<'a>,
    ) -> Result<Self, GitCheckoutInstanceError> {
        scan.check()?;
        let worktrees_dir = dunce::canonicalize(git_common_dir.join("worktrees")).ok();
        let listed_counts = worktrees.listed_counts(scan)?;
        let snapshot = ReclaimSnapshot::load(root, git_common_dir, scan)?;
        let default_branch = DefaultBranchContext::load(root, scan);
        scan.check()?;
        Ok(Self {
            scan,
            root: root.to_path_buf(),
            git_common_dir: git_common_dir.to_path_buf(),
            worktrees_dir,
            listed_counts,
            occupants,
            snapshot,
            default_branch,
        })
    }
}

/// Outcome of the cheap local/in-memory pass for one linked worktree before
/// any `git status` or size walk runs.
pub(super) enum CheapClassification {
    /// Not created by Dure (foreign or adopted); retains the raw token
    /// observation so build-output reclaim need not re-read `.git` or token.
    NotCreated(Result<Option<GitCheckoutInstanceV1>, GitCheckoutInstanceError>),
    /// Settled without running Git (`InUse`, `Locked`, `ContainsCheckout`).
    Settled(GitCheckoutReclaimCandidate),
    /// Idle, unlocked, non-containing Dure worktree; needs `git status`.
    NeedsGitChecks(GitCheckoutInstanceV1),
}

pub(super) fn repository_worktrees(
    root: &Path,
) -> Result<RepositoryWorktrees, GitCheckoutInstanceError> {
    repository_worktrees_in(root, GitCheckoutScan::UNLIMITED)
}

pub(super) fn repository_worktrees_in(
    root: &Path,
    scan: GitCheckoutScan<'_>,
) -> Result<RepositoryWorktrees, GitCheckoutInstanceError> {
    let checked_out = |worktree: &ListedWorktree| !worktree.prunable && !worktree.bare;
    let listed = listed_worktrees(root, scan)?;
    let listed_paths = listed
        .iter()
        .map(|worktree| worktree.path.clone())
        .collect();
    // Git lists the main worktree first.
    let mut listed = listed.into_iter();
    Ok(RepositoryWorktrees {
        main: listed.next().filter(checked_out),
        linked: listed.filter(checked_out).collect(),
        listed_paths,
    })
}

/// The checkouts and registered projects that removing a checkout would take
/// with it.
pub(super) struct Occupants {
    worktrees: Vec<PathBuf>,
    protected_roots: Vec<PathBuf>,
}

impl Occupants {
    /// Whether another worktree lies inside `checkout`, or a registered
    /// project root is `checkout` or lies inside it.
    pub(super) fn hold(&self, checkout: &Path) -> bool {
        self.worktrees
            .iter()
            .any(|worktree| worktree != checkout && worktree.starts_with(checkout))
            || self
                .protected_roots
                .iter()
                .any(|root| root.starts_with(checkout))
    }
}

/// `inspect` applied to every item a few at a time on threads at background
/// priority, one result per item in item order; `None` for an item not started
/// once `stopped` said so. Each check runs Git and size walks read every file, so
/// a project with hundreds of checkouts is never inspected all at once.
pub(super) fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    stopped: &(impl Fn() -> bool + Sync),
    inspect: impl Fn(&T) -> R + Sync,
) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<Option<R>> = items.iter().map(|_| None).collect();
    if items.is_empty() || stopped() {
        return results;
    }
    let found: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..SCAN_WORKERS.min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    lower_current_thread();
                    let mut found = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break found;
                        };
                        if stopped() {
                            break found;
                        }
                        found.push((index, inspect(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    });
    for (index, result) in found {
        results[index] = Some(result);
    }
    results
}

fn listed_worktrees(
    repository: &Path,
    scan: GitCheckoutScan<'_>,
) -> Result<Vec<ListedWorktree>, GitCheckoutInstanceError> {
    let output = git_output_with_timeout(
        repository,
        &["worktree", "list", "--porcelain", "-z"],
        scan.timeout()?,
    )?;
    let mut worktrees = Vec::new();
    let mut current: Option<ListedWorktree> = None;
    for field in output.split(|byte| *byte == 0) {
        if field.is_empty() {
            worktrees.extend(current.take());
            continue;
        }
        let field = std::str::from_utf8(field).map_err(|_| {
            GitCheckoutInstanceError::new(
                "worktree_non_utf8_identity",
                "git worktree list returned a non-UTF-8 record",
            )
        })?;
        if let Some(path) = field.strip_prefix("worktree ") {
            worktrees.extend(current.replace(ListedWorktree {
                path: PathBuf::from(path),
                ..ListedWorktree::default()
            }));
            continue;
        }
        let Some(worktree) = current.as_mut() else {
            continue;
        };
        let (key, value) = field.split_once(' ').unwrap_or((field, ""));
        match key {
            "HEAD" => worktree.head = Some(value.to_owned()),
            "branch" => worktree.branch = Some(value.to_owned()),
            "locked" => worktree.locked = true,
            "prunable" => worktree.prunable = true,
            "bare" => worktree.bare = true,
            _ => {}
        }
    }
    worktrees.extend(current);
    Ok(worktrees)
}

/// Every linked worktree of `repository` the product created, each with
/// whether it may be removed and why not. `protected_roots` are the caller's
/// registered project folders. Read-only: nothing is claimed, reserved or
/// marked, and a checkout without the product's instance token is never given
/// one.
///
/// Shares `GitCheckoutListing::measure_reclaim`'s two-phase engine: checks
/// every worktree first (cheap local checks before Git checks), then measures
/// sizes afterwards and only for those that can go (#4806).
pub fn scan_reclaimable_checkouts(
    repository: &Path,
    protected_roots: &[PathBuf],
) -> Result<GitCheckoutReclaimScan, GitCheckoutInstanceError> {
    let storage = super::storage::list_checkouts(repository, protected_roots)?
        .measure_worktrees_only(|| false)?;
    Ok(GitCheckoutReclaimScan {
        repository_path: storage.repository_path,
        checkouts: storage
            .checkouts
            .into_iter()
            .filter_map(|entry| entry.reclaim)
            .collect(),
    })
}

impl GitCheckoutReclaimCandidate {
    /// Whether this candidate is removable (plain or after opting to remove
    /// ignored files) and therefore needs a whole-checkout walk to check for
    /// nested repositories and measure its size.
    pub(super) fn needs_whole_walk(&self) -> bool {
        self.hold.is_none() || self.hold == Some(GitCheckoutReclaimHold::IgnoredFiles)
    }
}

/// Completes a removable (or ignored-files-held) candidate from the walk of
/// the whole checkout. Git status can miss an ignored nested repository,
/// so only a complete walk can rule one out.
pub(super) fn settle_removable(candidate: &mut GitCheckoutReclaimCandidate, usage: &Usage) {
    if usage.holds_repository || usage.incomplete {
        candidate.hold = Some(if usage.holds_repository {
            GitCheckoutReclaimHold::ContainsCheckout
        } else {
            GitCheckoutReclaimHold::Unavailable
        });
        candidate.ignored_files = None;
        candidate.size_bytes = None;
    } else {
        candidate.size_bytes = Some(usage.total_bytes);
    }
}

/// Cheap local/in-memory phase for one linked worktree (zero Git subprocesses
/// when the snapshot and fast `.git` observation succeed).
pub(super) fn classify_cheap(
    ctx: &RepositoryScanContext<'_>,
    worktree: &ListedWorktree,
    holders: Option<&mut GitCheckoutHolders>,
) -> CheapClassification {
    let observed = reobserve_checkout_in_scan(
        &ctx.root,
        &ctx.git_common_dir,
        ctx.worktrees_dir.as_deref(),
        &ctx.listed_counts,
        &worktree.path,
        ctx.scan,
    );
    let instance = match &observed {
        Ok(Some(instance)) => instance.clone(),
        _ => return CheapClassification::NotCreated(observed),
    };
    let Ok(membership) = ctx.snapshot.reclaim_membership(&instance, holders) else {
        return CheapClassification::NotCreated(observed);
    };
    if membership == ReclaimMembership::NotCreated {
        return CheapClassification::NotCreated(observed);
    }
    let checkout = Path::new(&instance.canonical_path);
    if let Some(hold) = cheap_hold(membership, worktree, ctx.occupants, checkout) {
        return CheapClassification::Settled(GitCheckoutReclaimCandidate {
            size_bytes: None,
            branch: worktree.branch_name(),
            hold: Some(hold),
            ignored_files: None,
            instance,
        });
    }
    CheapClassification::NeedsGitChecks(instance)
}

/// Git-based cleanliness and detached-HEAD reachability checks for an idle,
/// unlocked, non-containing Dure worktree.
pub(super) fn finish_classify(
    ctx: &RepositoryScanContext<'_>,
    worktree: &ListedWorktree,
    instance: GitCheckoutInstanceV1,
) -> Option<GitCheckoutReclaimCandidate> {
    let checkout = Path::new(&instance.canonical_path);
    let result = git_hold(
        &ctx.root,
        checkout,
        &instance.instance_token,
        worktree,
        Some(&ctx.default_branch),
        ctx.scan,
    );
    // A subprocess stopped by the scan deadline did not answer the check.
    if ctx.scan.stopped() {
        return None;
    }
    let (hold, ignored_files) = result.unwrap_or((Some(GitCheckoutReclaimHold::Unavailable), None));
    Some(GitCheckoutReclaimCandidate {
        size_bytes: None,
        branch: worktree.branch_name(),
        hold,
        ignored_files,
        instance,
    })
}

/// Live per-checkout classification used by `reclaim_checkout` right before
/// destructive removal (never relies on a scan snapshot).
pub(super) fn classify(
    repository: &Path,
    worktree: &ListedWorktree,
    occupants: &Occupants,
) -> Option<GitCheckoutReclaimCandidate> {
    // Only an existing token: observing must never mark a checkout as ours.
    let instance = reobserve_git_checkout_instance_at(repository, &worktree.path).ok()?;
    let registration = GitCheckoutRegistrationV1 {
        repository_path: path_string(repository, "repository path").ok()?,
        instance,
    };
    let membership = reclaim_membership(&registration).ok()?;
    if membership == ReclaimMembership::NotCreated {
        return None;
    }
    let checkout = PathBuf::from(&registration.instance.canonical_path);
    let (hold, ignored_files) = cheap_hold(membership, worktree, occupants, &checkout)
        .map(|hold| (Some(hold), None))
        .unwrap_or_else(|| {
            git_hold(
                repository,
                &checkout,
                &registration.instance.instance_token,
                worktree,
                None,
                GitCheckoutScan::UNLIMITED,
            )
            .unwrap_or((Some(GitCheckoutReclaimHold::Unavailable), None))
        });
    Some(GitCheckoutReclaimCandidate {
        size_bytes: None,
        branch: worktree.branch_name(),
        hold,
        ignored_files,
        instance: registration.instance,
    })
}

fn cheap_hold(
    membership: ReclaimMembership,
    worktree: &ListedWorktree,
    occupants: &Occupants,
    checkout: &Path,
) -> Option<GitCheckoutReclaimHold> {
    if membership == ReclaimMembership::Held {
        Some(GitCheckoutReclaimHold::InUse)
    } else if worktree.locked {
        Some(GitCheckoutReclaimHold::Locked)
    } else if occupants.hold(checkout) {
        Some(GitCheckoutReclaimHold::ContainsCheckout)
    } else {
        None
    }
}

fn git_hold(
    repository: &Path,
    checkout: &Path,
    instance_token: &str,
    worktree: &ListedWorktree,
    default_branch: Option<&DefaultBranchContext>,
    scan: GitCheckoutScan<'_>,
) -> Result<
    (
        Option<GitCheckoutReclaimHold>,
        Option<GitCheckoutIgnoredFiles>,
    ),
    GitCheckoutInstanceError,
> {
    let ignored_files = match checkout_cleanliness_in_scan(checkout, instance_token, scan)? {
        CheckoutCleanliness::Clean => None,
        CheckoutCleanliness::Dirty => return Ok((Some(GitCheckoutReclaimHold::Dirty), None)),
        CheckoutCleanliness::IgnoredFiles(ignored) => Some(ignored),
    };
    if worktree.branch.is_none()
        && !default_branch.is_some_and(|ctx| ctx.head_is_known_merged(worktree.head.as_deref()))
        && !head_is_reachable(repository, worktree.head.as_deref(), scan)?
    {
        return Ok((Some(GitCheckoutReclaimHold::DetachedUnreachable), None));
    }
    if let Some(ignored) = ignored_files {
        return Ok((Some(GitCheckoutReclaimHold::IgnoredFiles), Some(ignored)));
    }
    Ok((None, None))
}

/// Whether a branch, tag or remote ref keeps `head` after its checkout goes.
pub(super) fn head_is_reachable(
    repository: &Path,
    head: Option<&str>,
    scan: GitCheckoutScan<'_>,
) -> Result<bool, GitCheckoutInstanceError> {
    let Some(head) = head.filter(|head| head.bytes().all(|byte| byte.is_ascii_hexdigit())) else {
        return Ok(false);
    };
    let output = scan.capture(
        repository,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
            head,
            "refs/heads",
            "refs/tags",
            "refs/remotes",
        ],
        None,
    )?;
    if !output.status.success() {
        return Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            "git for-each-ref --contains failed",
        ));
    }
    Ok(!output.stdout.is_empty())
}

/// Remove one offered checkout if it is still exactly what was offered and
/// still safe: every check runs again, `protected_roots` included, and the
/// authority's removal admission fences claims once more before plain
/// `git worktree remove`. A checkout held solely for `IgnoredFiles` is removed
/// only when its current ignored-file digest appears in `include_ignored`; if
/// another ignored file appeared since the scan, it is kept with its new names.
pub fn reclaim_checkout(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
    protected_roots: &[PathBuf],
    include_ignored: &[String],
) -> GitCheckoutReclaimOutcome {
    reclaim_checkout_if(
        repository,
        instance,
        protected_roots,
        include_ignored,
        |_, _| true,
    )
}

/// Same authoritative removal as [`reclaim_checkout`], plus a predicate
/// re-verified after acquiring the removal permit (fencing new claims) and
/// right before invoking plain `git worktree remove`. Receives the checkout
/// path and the admitted permit's authority revision. If the predicate returns
/// `false`, the permit is aborted cleanly and the worktree stays.
pub(super) fn reclaim_checkout_if(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
    protected_roots: &[PathBuf],
    include_ignored: &[String],
    verify_admitted: impl FnOnce(&Path, Option<u64>) -> bool,
) -> GitCheckoutReclaimOutcome {
    reclaim(
        repository,
        instance,
        protected_roots,
        include_ignored,
        verify_admitted,
    )
    .unwrap_or_else(|error| {
        if error.code == "checkout_use_in_use" {
            return GitCheckoutReclaimOutcome::Kept {
                hold: GitCheckoutReclaimHold::InUse,
                ignored_files: None,
            };
        }
        GitCheckoutReclaimOutcome::Failed {
            code: error.code.to_owned(),
            message: error.message,
        }
    })
}

fn accepted_ignored_digest(
    candidate: &GitCheckoutReclaimCandidate,
    include_ignored: &[String],
) -> Option<String> {
    if candidate.hold != Some(GitCheckoutReclaimHold::IgnoredFiles) {
        return None;
    }
    let digest = &candidate.ignored_files.as_ref()?.digest;
    include_ignored
        .iter()
        .any(|accepted| accepted == digest)
        .then(|| digest.clone())
}

fn reclaim(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
    protected_roots: &[PathBuf],
    include_ignored: &[String],
    verify_admitted: impl FnOnce(&Path, Option<u64>) -> bool,
) -> Result<GitCheckoutReclaimOutcome, GitCheckoutInstanceError> {
    let changed = || {
        GitCheckoutInstanceError::new(
            "worktree_identity_changed",
            "the checkout changed since it was offered",
        )
    };
    let root = observe_repository(repository)?.checkout_root;
    let worktrees = repository_worktrees(&root)?;
    let occupants = worktrees.occupants(protected_roots);
    let worktree = worktrees
        .linked
        .iter()
        .find(|worktree| {
            dunce::canonicalize(&worktree.path)
                .is_ok_and(|path| path == Path::new(&instance.canonical_path))
        })
        .ok_or_else(changed)?;
    let candidate = classify(&root, worktree, &occupants).ok_or_else(changed)?;
    if candidate.instance != *instance {
        return Err(changed());
    }
    let accepted_digest = accepted_ignored_digest(&candidate, include_ignored);
    if let Some(hold) = candidate.hold
        && hold != GitCheckoutReclaimHold::IgnoredFiles
    {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold,
            ignored_files: None,
        });
    }
    let request = GitCheckoutRemovalRequestV1 {
        repository_path: path_string(&root, "repository checkout root")?,
        instance: instance.clone(),
        policy: GitCheckoutRemovalPolicyV1::RequireClean,
    };
    let checkout = PathBuf::from(&instance.canonical_path);
    let mut measured = candidate;
    let usage = in_background(|| measure(&checkout, Measure::Everything, || false))
        .map_err(|_| changed())?;
    settle_removable(&mut measured, &usage);
    // Anything nested since the first look keeps it too.
    if repository_worktrees(&root)?
        .occupants(protected_roots)
        .hold(&checkout)
    {
        measured.hold = Some(GitCheckoutReclaimHold::ContainsCheckout);
        measured.ignored_files = None;
    }
    if let Some(hold) = measured.hold
        && !(accepted_digest.is_some() && hold == GitCheckoutReclaimHold::IgnoredFiles)
    {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold,
            ignored_files: measured.ignored_files,
        });
    }
    let freed_bytes = usage.total_bytes;
    let operation_id = OperationIdV1::new(format!("checkout-reclaim-{}", instance.instance_token))
        .map_err(|_| GitCheckoutInstanceError::new("worktree_request_invalid", "invalid token"))?;
    let removal = || GitCheckoutRemovalOperation::new(&request, &operation_id);
    let admitted = removal()?.admit()?;
    if !verify_admitted(&checkout, admitted.permit_revision()) {
        let _ = admitted.abort();
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Unavailable,
            ignored_files: None,
        });
    }
    let removed = match accepted_digest.as_deref() {
        Some(digest) => admitted.remove_with_ignored_digest(digest),
        None => admitted.remove(),
    };
    removed.inspect_err(|_| {
        // Leave it usable: a held permit would refuse the next session there.
        let _ = removal().and_then(GitCheckoutRemovalOperation::abort);
    })?;
    Ok(GitCheckoutReclaimOutcome::Removed { freed_bytes })
}

#[cfg(all(test, unix))]
#[path = "reclaim/tests.rs"]
mod tests;
