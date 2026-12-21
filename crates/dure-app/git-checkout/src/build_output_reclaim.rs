//! Build-output-only reclaim for merged, unused linked worktrees (#2685).
//!
//! Removes only Git-ignored directories carrying a valid `CACHEDIR.TAG`
//! signature inside a linked worktree whose branch is already merged into the
//! default branch and that no active session or claim uses. Code, commits and
//! uncommitted files in the worktree stay untouched.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::authority::{ReclaimMembership, reclaim_membership};
use super::background::in_background;
use super::disk_usage::{Measure, is_build_output_path, measure};
use super::disposable::head_is_merged_into_default_branch;
use super::git_process::{GIT_TIMEOUT, capture_git_output};
use super::reclaim::{
    GitCheckoutReclaimCandidate, GitCheckoutReclaimHold, GitCheckoutReclaimOutcome, Occupants,
    repository_worktrees,
};
use super::{
    GitCheckoutInstanceError, GitCheckoutRegistrationV1, INSTANCE_TOKEN_FILE, observe_checkout,
    observe_repository, path_string, read_git_checkout_claims, read_instance_token,
    read_working_directory_claims, receipt,
};

const CACHEDIR_TAG_FILE: &str = "CACHEDIR.TAG";
const CACHEDIR_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// One Git-ignored `CACHEDIR.TAG` build output folder in a merged, unused
/// linked worktree that may be deleted without removing the worktree itself.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutBuildOutputCandidate {
    /// Canonical path of the linked worktree holding `relative_path`.
    pub checkout_path: String,
    /// Relative path inside `checkout_path` (for example `target` or `crates/app/target`).
    pub relative_path: String,
    pub size_bytes: u64,
}

fn safe_relative_path(relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.contains('\0') {
        return None;
    }
    let path = Path::new(relative);
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => return None,
        }
    }
    is_build_output_path(&clean).then_some(clean)
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

fn has_valid_cachedir_tag(directory: &Path) -> bool {
    let tag_path = directory.join(CACHEDIR_TAG_FILE);
    let Ok(metadata) = fs::symlink_metadata(&tag_path) else {
        return false;
    };
    if !metadata.file_type().is_file() {
        return false;
    }
    let Ok(mut file) = open_no_follow(&tag_path) else {
        return false;
    };
    let mut buffer = [0_u8; 43];
    file.read_exact(&mut buffer).is_ok() && buffer == CACHEDIR_TAG_SIGNATURE
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

fn is_git_ignored(checkout: &Path, relative: &Path) -> bool {
    let Some(relative_text) = relative.to_str() else {
        return false;
    };
    capture_git_output(
        checkout,
        &["check-ignore", "-q", "--", relative_text],
        None,
        GIT_TIMEOUT,
    )
    .is_ok_and(|output| output.status.success())
        && capture_git_output(
            checkout,
            &[
                "--literal-pathspecs",
                "ls-files",
                "--cached",
                "--",
                relative_text,
            ],
            None,
            GIT_TIMEOUT,
        )
        .is_ok_and(|output| output.status.success() && output.stdout.is_empty())
}

fn checkout_is_unused(
    repository: &Path,
    checkout: &Path,
    reclaim: Option<&GitCheckoutReclaimCandidate>,
) -> bool {
    if reclaim.is_some_and(|candidate| candidate.hold == Some(GitCheckoutReclaimHold::InUse)) {
        return false;
    }
    if !read_working_directory_claims(checkout).is_ok_and(|claims| claims.is_empty()) {
        return false;
    }
    let Ok(repo) = observe_repository(repository) else {
        return false;
    };
    let Ok(observed) = observe_checkout(&repo.git_common_dir, checkout) else {
        return false;
    };
    let token = observed.git_dir.join(INSTANCE_TOKEN_FILE);
    // Worktrees created by Git may have no Dure token. A malformed or
    // inaccessible token must never be mistaken for an unused worktree.
    match fs::symlink_metadata(&token) {
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
        Ok(metadata) if !metadata.is_file() => return false,
        Ok(_) => {}
    }
    let Ok(instance) = read_instance_token(&token).and_then(|token| receipt(&observed, token))
    else {
        return false;
    };
    let Ok(repository_path) = path_string(repository, "repository path") else {
        return false;
    };
    let registration = GitCheckoutRegistrationV1 {
        repository_path,
        instance,
    };
    match reclaim_membership(&registration) {
        Ok(ReclaimMembership::Idle) => true,
        // Adopted checkouts can carry agent claims without a creation record.
        Ok(ReclaimMembership::NotCreated) => {
            read_git_checkout_claims(&registration).is_ok_and(|claims| claims.is_empty())
        }
        _ => false,
    }
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Never follow an alias through a parent folder or cross into another repository.
fn valid_target_directory(checkout: &Path, relative: &Path) -> bool {
    let mut directory = checkout.to_path_buf();
    for component in relative {
        directory.push(component);
        if !is_real_directory(&directory) || !missing(&directory.join(".git")) {
            return false;
        }
    }
    dunce::canonicalize(&directory).is_ok_and(|actual| actual == directory)
        && has_valid_cachedir_tag(&directory)
        && is_git_ignored(checkout, relative)
}

/// Ignored `CACHEDIR.TAG` build output folders in a merged, unused linked
/// worktree that is not already offered for whole-worktree removal.
pub(super) fn reclaimable_build_outputs(
    repository: &Path,
    checkout: &Path,
    reclaim: Option<&GitCheckoutReclaimCandidate>,
    occupants: &Occupants,
    build_output_sizes: &[(PathBuf, u64)],
) -> Vec<GitCheckoutBuildOutputCandidate> {
    if build_output_sizes.is_empty()
        || reclaim.is_some_and(|candidate| candidate.hold.is_none())
        || occupants.hold(checkout)
        || !checkout_is_unused(repository, checkout, reclaim)
        || !head_is_merged_into_default_branch(checkout).unwrap_or(false)
    {
        return Vec::new();
    }
    let Some(checkout_path) = checkout.to_str() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (directory, size_bytes) in build_output_sizes {
        if *size_bytes == 0 {
            continue;
        }
        let Some(relative) = directory.strip_prefix(checkout).ok().and_then(Path::to_str) else {
            continue;
        };
        if !valid_target_directory(checkout, Path::new(relative)) {
            continue;
        }
        found.push(GitCheckoutBuildOutputCandidate {
            checkout_path: checkout_path.to_owned(),
            relative_path: relative.to_owned(),
            size_bytes: *size_bytes,
        });
    }
    found
}

/// Removes one offered `CACHEDIR.TAG` build output folder after re-checking
/// every safety condition right before deletion. Leaves the worktree's code,
/// commits and uncommitted files untouched.
pub fn reclaim_build_output(
    repository: &Path,
    candidate: &GitCheckoutBuildOutputCandidate,
    protected_roots: &[PathBuf],
) -> GitCheckoutReclaimOutcome {
    reclaim_one(repository, candidate, protected_roots).unwrap_or_else(|error| {
        GitCheckoutReclaimOutcome::Failed {
            code: error.code.to_owned(),
            message: error.message,
        }
    })
}

fn reclaim_one(
    repository: &Path,
    candidate: &GitCheckoutBuildOutputCandidate,
    protected_roots: &[PathBuf],
) -> Result<GitCheckoutReclaimOutcome, GitCheckoutInstanceError> {
    let changed = || {
        GitCheckoutInstanceError::new(
            "worktree_identity_changed",
            "the build output folder changed since it was offered",
        )
    };
    let relative = safe_relative_path(&candidate.relative_path).ok_or_else(changed)?;
    let root = observe_repository(repository)?.checkout_root;
    let worktrees = repository_worktrees(&root)?;
    let occupants = worktrees.occupants(protected_roots);
    let worktree = worktrees
        .linked
        .iter()
        .find(|worktree| {
            dunce::canonicalize(&worktree.path)
                .is_ok_and(|path| path == Path::new(&candidate.checkout_path))
        })
        .ok_or_else(changed)?;
    let checkout = dunce::canonicalize(&worktree.path).map_err(|_| changed())?;
    if worktree.locked {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Locked,
        });
    }
    if occupants.hold(&checkout) {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
        });
    }
    if !checkout_is_unused(&root, &checkout, None) {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::InUse,
        });
    }
    if !head_is_merged_into_default_branch(&checkout).unwrap_or(false) {
        return Err(changed());
    }
    let target = checkout.join(&relative);
    if !valid_target_directory(&checkout, &relative) {
        return Err(changed());
    }
    let usage =
        in_background(|| measure(&target, Measure::Everything, || false)).map_err(|_| changed())?;
    if usage.holds_repository || usage.incomplete {
        return Ok(GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
        });
    }
    // A large target can take time to walk. Recheck before removing it.
    if !checkout_is_unused(&root, &checkout, None)
        || !head_is_merged_into_default_branch(&checkout).unwrap_or(false)
        || !valid_target_directory(&checkout, &relative)
    {
        return Err(changed());
    }
    fs::remove_dir_all(&target).map_err(|error| {
        GitCheckoutInstanceError::new(
            "build_output_remove_failed",
            format!("could not remove build output: {error}"),
        )
    })?;
    Ok(GitCheckoutReclaimOutcome::Removed {
        freed_bytes: usage.total_bytes,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::checkout_fixture::Repository;
    use crate::tests::git;

    fn write_cachedir_tag(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(CACHEDIR_TAG_FILE),
            "Signature: 8a477f597d28d172789f06886806bc55\n# Created by cargo.\n",
        )
        .unwrap();
        fs::write(dir.join("artifact.bin"), vec![1_u8; 4096]).unwrap();
    }

    #[test]
    fn merged_unused_worktree_offers_and_reclaims_only_ignored_cachedir_build_output() {
        let repo = Repository::new();
        let repository = &repo.root;
        fs::write(repository.join(".gitignore"), "target/\n").unwrap();
        git(repository, &["add", ".gitignore"]);
        git(repository, &["commit", "-m", "ignore target"]);

        let worktree = repository.join(".worktrees/merged-hand");
        fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        git(
            repository,
            &[
                "worktree",
                "add",
                "-b",
                "merged-hand",
                worktree.to_str().unwrap(),
            ],
        );
        // Leave an uncommitted source file so whole-worktree reclaim would not remove it.
        fs::write(worktree.join("notes.txt"), "keep my edits\n").unwrap();
        write_cachedir_tag(&worktree.join("target"));

        let storage = crate::inspect_checkout_storage(repository, &[]).unwrap();
        let entry = storage
            .checkouts
            .iter()
            .find(|item| item.branch.as_deref() == Some("merged-hand"))
            .unwrap();
        assert_eq!(entry.reclaimable_build_outputs.len(), 1);
        let candidate = &entry.reclaimable_build_outputs[0];
        assert_eq!(candidate.relative_path, "target");
        assert!(candidate.size_bytes > 0);

        let outcome = reclaim_build_output(repository, candidate, &[]);
        assert!(matches!(
            outcome,
            GitCheckoutReclaimOutcome::Removed { freed_bytes } if freed_bytes > 0
        ));
        assert!(!worktree.join("target").exists());
        assert_eq!(
            fs::read_to_string(worktree.join("notes.txt")).unwrap(),
            "keep my edits\n",
            "code and uncommitted files stay intact"
        );
    }

    fn offered_target() -> (Repository, GitCheckoutBuildOutputCandidate) {
        let repo = Repository::new();
        let checkout = repo.path("merged");
        git(
            &repo.root,
            &[
                "worktree",
                "add",
                "-b",
                "merged",
                checkout.to_str().unwrap(),
            ],
        );
        fs::write(checkout.join(".gitignore"), "target/\nother/\n").unwrap();
        write_cachedir_tag(&checkout.join("target"));
        let storage = crate::inspect_checkout_storage(&repo.root, &[]).unwrap();
        let candidate = storage
            .checkouts
            .into_iter()
            .flat_map(|entry| entry.reclaimable_build_outputs)
            .next()
            .unwrap();
        (repo, candidate)
    }

    #[test]
    fn requests_cannot_substitute_an_ignored_folder_or_follow_a_symlink() {
        let (repo, mut candidate) = offered_target();
        let checkout = Path::new(&candidate.checkout_path);
        write_cachedir_tag(&checkout.join("other"));
        std::os::unix::fs::symlink(checkout, checkout.join("alias")).unwrap();
        for relative in [
            "other",
            "alias/target",
            "../target",
            ".git/target",
            "target/target",
        ] {
            candidate.relative_path = relative.to_owned();
            assert!(
                matches!(
                    reclaim_build_output(&repo.root, &candidate, &[]),
                    GitCheckoutReclaimOutcome::Failed { .. }
                ),
                "{relative}"
            );
        }
        assert!(checkout.join("other/artifact.bin").exists());
        assert!(checkout.join("target/artifact.bin").exists());
    }

    #[test]
    fn a_staged_file_or_nested_repository_after_inspection_blocks_removal() {
        let (repo, candidate) = offered_target();
        let checkout = Path::new(&candidate.checkout_path);
        let kept = || {
            assert!(!matches!(
                reclaim_build_output(&repo.root, &candidate, &[]),
                GitCheckoutReclaimOutcome::Removed { .. }
            ));
            assert!(checkout.join("target/artifact.bin").exists());
            assert!(
                crate::inspect_checkout_storage(&repo.root, &[])
                    .unwrap()
                    .checkouts
                    .iter()
                    .all(|entry| entry.reclaimable_build_outputs.is_empty())
            );
        };
        git(checkout, &["add", "-f", "target/artifact.bin"]);
        kept();
        git(checkout, &["reset", "--", "target/artifact.bin"]);
        fs::create_dir_all(checkout.join("target/nested/.git")).unwrap();
        kept();
    }

    #[test]
    fn a_protected_root_lock_or_new_claim_on_an_adopted_checkout_blocks_removal() {
        let (repo, candidate) = offered_target();
        let checkout = Path::new(&candidate.checkout_path);
        let kept = |protected: &[PathBuf]| {
            assert!(matches!(
                reclaim_build_output(&repo.root, &candidate, protected),
                GitCheckoutReclaimOutcome::Kept { .. }
            ));
            assert!(checkout.join("target/artifact.bin").exists());
        };
        kept(&[checkout.to_path_buf()]);
        git(&repo.root, &["worktree", "lock", &candidate.checkout_path]);
        kept(&[]);
        git(
            &repo.root,
            &["worktree", "unlock", &candidate.checkout_path],
        );
        let registration = crate::capture_git_checkout_registration(checkout)
            .unwrap()
            .unwrap();
        crate::claim_git_checkout_registration(
            checkout,
            &crate::checkout_fixture::operation("agent-claim"),
            Some(&registration),
        )
        .unwrap();
        kept(&[]);
        fs::write(
            Path::new(&registration.instance.git_dir).join(INSTANCE_TOKEN_FILE),
            "damaged",
        )
        .unwrap();
        kept(&[]);
    }

    #[test]
    fn unmerged_or_untagged_target_is_not_offered_for_build_output_reclaim() {
        let repo = Repository::new();
        let repository = &repo.root;
        fs::write(repository.join(".gitignore"), "target/\n").unwrap();
        git(repository, &["add", ".gitignore"]);
        git(repository, &["commit", "-m", "ignore target"]);

        let unmerged = repository.join(".worktrees/unmerged");
        fs::create_dir_all(unmerged.parent().unwrap()).unwrap();
        git(
            repository,
            &[
                "worktree",
                "add",
                "-b",
                "unmerged",
                unmerged.to_str().unwrap(),
            ],
        );
        fs::write(unmerged.join("feature.txt"), "new work\n").unwrap();
        git(&unmerged, &["add", "feature.txt"]);
        git(&unmerged, &["commit", "-m", "unmerged commit"]);
        write_cachedir_tag(&unmerged.join("target"));

        let untagged = repository.join(".worktrees/untagged");
        git(
            repository,
            &[
                "worktree",
                "add",
                "-b",
                "untagged",
                untagged.to_str().unwrap(),
            ],
        );
        fs::create_dir_all(untagged.join("target")).unwrap();
        fs::write(untagged.join("target/artifact.bin"), vec![1_u8; 4096]).unwrap();

        let storage = crate::inspect_checkout_storage(repository, &[]).unwrap();
        for branch in ["unmerged", "untagged"] {
            let entry = storage
                .checkouts
                .iter()
                .find(|item| item.branch.as_deref() == Some(branch))
                .unwrap();
            assert!(
                entry.reclaimable_build_outputs.is_empty(),
                "{branch} must not offer build output reclaim"
            );
        }
    }
}
