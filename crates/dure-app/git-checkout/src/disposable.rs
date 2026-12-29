//! Whether removing a finished automated checkout could lose anything.

use std::collections::HashSet;
use std::path::Path;

use super::git_process::checkout_is_clean_for_plain_remove;
use super::{GitCheckoutInstanceError, GitCheckoutScan};

const ORIGIN_REFS: &str = "refs/remotes/origin/";

/// Per-repository default-branch facts loaded once per scan so checking
/// hundreds of worktrees avoids re-resolving `origin/HEAD`, `<tip>^{tree}`,
/// and `merge-base --is-ancestor` for every merged branch (#4806).
pub(super) struct DefaultBranchContext {
    tips: Vec<(String, Option<String>)>,
    merged_oids: HashSet<String>,
    merged_set_complete: bool,
}

impl DefaultBranchContext {
    pub(super) fn load(repository: &Path, scan: GitCheckoutScan<'_>) -> Self {
        let tip_refs = default_branch_tips_in(repository, scan).unwrap_or_default();
        let mut tips = Vec::with_capacity(tip_refs.len());
        let mut seen_tip_oids = HashSet::new();
        let mut merged_oids = HashSet::new();
        let mut merged_set_complete = true;
        for reference in tip_refs {
            if scan.stopped() {
                break;
            }
            if let Ok(Some(oid)) = query(
                scan,
                repository,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{reference}^{{commit}}"),
                ],
            ) {
                merged_oids.insert(oid.clone());
                if !seen_tip_oids.insert(oid) {
                    continue;
                }
            }
            let tree = query(
                scan,
                repository,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{reference}^{{tree}}"),
                ],
            )
            .ok()
            .flatten();
            if let Ok(output) = scan.capture(
                repository,
                &[
                    "for-each-ref",
                    "--merged",
                    &reference,
                    "--format=%(objectname)",
                    "refs/heads",
                    "refs/tags",
                    "refs/remotes",
                ],
                None,
            ) && output.status.success()
            {
                merged_oids.extend(
                    String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned),
                );
            } else {
                merged_set_complete = false;
            }
            tips.push((reference, tree));
        }
        Self {
            tips,
            merged_oids,
            merged_set_complete,
        }
    }

    pub(super) fn head_is_known_merged(&self, head: Option<&str>) -> bool {
        head.is_some_and(|oid| self.merged_oids.contains(oid))
    }

    pub(super) fn head_is_merged(
        &self,
        repository: &Path,
        checkout: &Path,
        head: Option<&str>,
        is_named_branch: bool,
        scan: GitCheckoutScan<'_>,
    ) -> Result<bool, GitCheckoutInstanceError> {
        if self.tips.is_empty() {
            return Ok(false);
        }
        let Some(head) = head.filter(|oid| oid.bytes().all(|byte| byte.is_ascii_hexdigit())) else {
            return head_is_merged_in(checkout, scan);
        };
        if self.merged_oids.contains(head) {
            return Ok(true);
        }
        for (reference, tree) in &self.tips {
            if (!is_named_branch || !self.merged_set_complete)
                && query(
                    scan,
                    repository,
                    &["merge-base", "--is-ancestor", head, reference],
                )?
                .is_some()
            {
                return Ok(true);
            }
            if let Some(tip_tree) = tree.as_deref()
                && query(
                    scan,
                    repository,
                    &["merge-tree", "--write-tree", reference, head],
                )?
                .and_then(|out| out.lines().next().map(str::to_owned))
                .as_deref()
                    == Some(tip_tree)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// True only when removing this linked checkout cannot lose work: it is still
/// on `branch`, has no uncommitted or untracked changes, and every commit on it
/// is already on the repository's default branch. Anything that cannot be
/// established, including which branch is the default, means it is kept.
pub fn git_checkout_is_disposable(
    checkout: &Path,
    branch: &str,
) -> Result<bool, GitCheckoutInstanceError> {
    // Another branch or a detached HEAD means someone moved this checkout on.
    let expected = format!("refs/heads/{branch}");
    if head_branch(checkout)?.as_deref() != Some(expected.as_str()) {
        return Ok(false);
    }
    for tip in default_branch_tips(checkout)? {
        let merged = query(
            GitCheckoutScan::UNLIMITED,
            checkout,
            &["merge-base", "--is-ancestor", "HEAD", &tip],
        )?;
        if merged.is_some() {
            return checkout_is_clean_for_plain_remove(checkout);
        }
    }
    Ok(false)
}

pub(super) fn head_branch(checkout: &Path) -> Result<Option<String>, GitCheckoutInstanceError> {
    query(
        GitCheckoutScan::UNLIMITED,
        checkout,
        &["symbolic-ref", "--quiet", "HEAD"],
    )
}

/// True when everything HEAD changed is already on the repository's default
/// branch: HEAD is an ancestor of it, or merging HEAD into it changes nothing,
/// which is how a squash-merged pull request's branch reads. A conflict, a
/// later edit of the same lines, or a default branch that cannot be told reads
/// as not merged.
pub(super) fn head_is_merged_into_default_branch(
    checkout: &Path,
) -> Result<bool, GitCheckoutInstanceError> {
    head_is_merged_in(checkout, GitCheckoutScan::UNLIMITED)
}

fn head_is_merged_in(
    checkout: &Path,
    scan: GitCheckoutScan<'_>,
) -> Result<bool, GitCheckoutInstanceError> {
    for tip in default_branch_tips_in(checkout, scan)? {
        if query(
            scan,
            checkout,
            &["merge-base", "--is-ancestor", "HEAD", &tip],
        )?
        .is_some()
        {
            return Ok(true);
        }
        let merged_tree = query(
            scan,
            checkout,
            &["merge-tree", "--write-tree", &tip, "HEAD"],
        )?;
        let tip_tree = query(
            scan,
            checkout,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{tip}^{{tree}}"),
            ],
        )?;
        if let (Some(merged_tree), Some(tip_tree)) = (merged_tree, tip_tree)
            && merged_tree.lines().next() == Some(tip_tree.as_str())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The refs that hold the default branch: its remote and local copies when
/// `origin` records one, otherwise a single conventional local branch.
pub(super) fn default_branch_tips(
    checkout: &Path,
) -> Result<Vec<String>, GitCheckoutInstanceError> {
    default_branch_tips_in(checkout, GitCheckoutScan::UNLIMITED)
}

fn default_branch_tips_in(
    checkout: &Path,
    scan: GitCheckoutScan<'_>,
) -> Result<Vec<String>, GitCheckoutInstanceError> {
    let origin_head = query(
        scan,
        checkout,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )?;
    if let Some(origin_head) = origin_head {
        let Some(name) = origin_head.strip_prefix(ORIGIN_REFS) else {
            return Ok(Vec::new());
        };
        return existing_refs(
            scan,
            checkout,
            &[format!("{ORIGIN_REFS}{name}"), format!("refs/heads/{name}")],
        );
    }
    let conventional = existing_refs(
        scan,
        checkout,
        &["refs/heads/main".into(), "refs/heads/master".into()],
    )?;
    Ok(if conventional.len() == 1 {
        conventional
    } else {
        Vec::new()
    })
}

fn existing_refs(
    scan: GitCheckoutScan<'_>,
    checkout: &Path,
    references: &[String],
) -> Result<Vec<String>, GitCheckoutInstanceError> {
    let mut existing = Vec::with_capacity(references.len());
    for reference in references {
        let commit = format!("{reference}^{{commit}}");
        if query(
            scan,
            checkout,
            &["rev-parse", "--verify", "--quiet", &commit],
        )?
        .is_some()
        {
            existing.push(reference.clone());
        }
    }
    Ok(existing)
}

/// Exit status 1 is Git's answer "no"; any other failure must not read as one.
fn query(
    scan: GitCheckoutScan<'_>,
    checkout: &Path,
    args: &[&str],
) -> Result<Option<String>, GitCheckoutInstanceError> {
    let output = scan.capture(checkout, args, None)?;
    match output.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&output.stdout)
                .trim_end_matches(['\r', '\n'])
                .to_owned(),
        )),
        Some(1) => Ok(None),
        _ => Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            format!("git {} failed", args.join(" ")),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::git;
    use std::path::PathBuf;
    use tempfile::TempDir;

    const BRANCH: &str = "automation-fixture";

    struct Repository {
        _temporary: TempDir,
        root: PathBuf,
        checkout: PathBuf,
    }

    impl Repository {
        fn new(default_branch: &str) -> Self {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().join("repository");
            std::fs::create_dir(&root).unwrap();
            git(&root, &["init", "-b", default_branch]);
            git(&root, &["config", "user.name", "Disposable Test"]);
            git(
                &root,
                &["config", "user.email", "disposable@example.invalid"],
            );
            git(&root, &["config", "commit.gpgsign", "false"]);
            std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
            git(&root, &["add", "tracked.txt"]);
            git(&root, &["commit", "-m", "base"]);
            let checkout = temporary.path().join("linked");
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    BRANCH,
                    checkout.to_str().unwrap(),
                    "HEAD",
                ],
            );
            Self {
                _temporary: temporary,
                root,
                checkout,
            }
        }

        fn disposable(&self) -> bool {
            git_checkout_is_disposable(&self.checkout, BRANCH).unwrap()
        }

        fn commit_in_checkout(&self) -> String {
            std::fs::write(self.checkout.join("work.txt"), "work\n").unwrap();
            git(&self.checkout, &["add", "work.txt"]);
            git(&self.checkout, &["commit", "-m", "work"]);
            git(&self.checkout, &["rev-parse", "HEAD"])
        }
    }

    #[test]
    fn an_untouched_checkout_is_disposable() {
        assert!(Repository::new("main").disposable());
    }

    #[test]
    fn uncommitted_or_untracked_changes_keep_the_checkout() {
        let repository = Repository::new("main");
        std::fs::write(repository.checkout.join("new.txt"), "new\n").unwrap();
        assert!(!repository.disposable(), "an untracked file");
        std::fs::remove_file(repository.checkout.join("new.txt")).unwrap();
        std::fs::write(repository.checkout.join("tracked.txt"), "edit\n").unwrap();
        assert!(!repository.disposable(), "a modified tracked file");
    }

    #[test]
    fn non_regenerable_ignored_files_keep_the_checkout() {
        let repository = Repository::new("main");
        std::fs::write(repository.root.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        git(&repository.root, &["add", ".gitignore"]);
        git(&repository.root, &["commit", "-m", "ignore"]);
        git(&repository.checkout, &["merge", "--ff-only", "main"]);
        std::fs::create_dir_all(repository.checkout.join("node_modules/pkg")).unwrap();
        std::fs::write(repository.checkout.join("node_modules/pkg/a.js"), "ok\n").unwrap();
        assert!(
            repository.disposable(),
            "regenerable packages alone keep it disposable"
        );
        std::fs::write(repository.checkout.join(".env"), "KEY=val\n").unwrap();
        assert!(
            !repository.disposable(),
            "an ignored .env file keeps the checkout"
        );
    }

    #[test]
    fn a_commit_keeps_the_checkout_until_the_default_branch_has_it() {
        let repository = Repository::new("main");
        repository.commit_in_checkout();
        assert!(!repository.disposable(), "the commit is only on its branch");
        git(&repository.root, &["merge", "--ff-only", BRANCH]);
        assert!(repository.disposable(), "the default branch now has it");
    }

    #[test]
    fn leaving_the_branch_keeps_the_checkout() {
        let repository = Repository::new("main");
        git(&repository.checkout, &["switch", "-c", "someone-else"]);
        assert!(!repository.disposable(), "another branch");
        git(&repository.checkout, &["switch", "--detach"]);
        assert!(!repository.disposable(), "a detached HEAD");
    }

    #[test]
    fn an_unknown_default_branch_keeps_the_checkout() {
        assert!(
            !Repository::new("trunk").disposable(),
            "no recorded or conventional default"
        );
        let ambiguous = Repository::new("main");
        git(&ambiguous.root, &["branch", "master"]);
        assert!(!ambiguous.disposable(), "main and master both exist");
    }

    #[test]
    fn the_default_branch_recorded_by_origin_is_authoritative() {
        let repository = Repository::new("trunk");
        let commit = repository.commit_in_checkout();
        git(
            &repository.root,
            &["update-ref", "refs/remotes/origin/trunk", "HEAD"],
        );
        git(
            &repository.root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        assert!(
            !repository.disposable(),
            "origin's default lacks the commit"
        );
        git(
            &repository.root,
            &["update-ref", "refs/remotes/origin/trunk", &commit],
        );
        assert!(repository.disposable(), "origin's default has the commit");
    }

    #[test]
    fn a_squash_merged_branch_reads_as_merged() {
        let repository = Repository::new("main");
        let merged = || head_is_merged_into_default_branch(&repository.checkout).unwrap();
        assert!(merged(), "an untouched branch adds nothing");
        repository.commit_in_checkout();
        assert!(!merged(), "the commit is only on its branch");
        git(&repository.root, &["merge", "--squash", BRANCH]);
        git(&repository.root, &["commit", "-m", "squash"]);
        assert!(merged(), "the default branch has its changes as one commit");
        assert!(
            !repository.disposable(),
            "disposal still asks for the commits themselves"
        );
        std::fs::write(repository.root.join("work.txt"), "edited later\n").unwrap();
        git(&repository.root, &["commit", "-am", "edit"]);
        assert!(
            !merged(),
            "a later edit of the same lines reads as not merged"
        );
    }
}
