//! Exact, read-only authority for adopting an existing linked Git worktree.
//!
//! [`resolve`] checks the selected reference against the durable spawn request
//! and rechecks the repository, worktree, branch, and HEAD before launch.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_GIT_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

pub use dure_app::GitCheckoutReferenceV1 as ExistingWorktreeRef;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedExistingWorktreeHandle {
    pub reference: ExistingWorktreeRef,
    pub disposition: &'static str,
    pub claim_id: String,
    pub receipt_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ExistingWorktreeResolution {
    Resolved {
        handle: Box<ResolvedExistingWorktreeHandle>,
    },
    Refused {
        code: &'static str,
        message: String,
        recovery: String,
    },
}

impl ExistingWorktreeResolution {
    fn refused(
        code: &'static str,
        message: impl Into<String>,
        recovery: impl Into<String>,
    ) -> Self {
        Self::Refused {
            code,
            message: message.into(),
            recovery: recovery.into(),
        }
    }
}

struct RepositorySnapshot {
    git_common_dir: String,
    entries: Vec<SnapshotEntry>,
}

#[derive(Debug)]
struct SnapshotEntry {
    reference: ExistingWorktreeRef,
    is_main: bool,
}

fn git_output(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args(args);
    crate::gitx::scrub_git_environment(&mut command);
    let output = crate::gitx::unseen(&mut command)
        .output()
        .map_err(|error| format!("Could not start the Git query: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git {} query failed", args.join(" "))
        } else {
            stderr
        });
    }
    if output.stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return Err("Git worktree query output exceeded the safety limit".to_string());
    }
    Ok(output.stdout)
}

fn git_line(repo: &Path, args: &[&str]) -> Result<String, String> {
    let raw = git_output(repo, args)?;
    let value = std::str::from_utf8(&raw)
        .map_err(|_| "The Git identity path is not valid UTF-8".to_string())?
        .trim();
    if value.is_empty() {
        return Err(format!("git {} returned an empty result", args.join(" ")));
    }
    Ok(value.to_string())
}

fn canonical(path: &Path, label: &str) -> Result<PathBuf, String> {
    dunce::canonicalize(path)
        .map_err(|error| format!("Could not find or canonicalize {label}: {error}"))
}

fn path_string(path: &Path, label: &str) -> Result<String, String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("The {label} path is not valid UTF-8"))
}

fn resolve_dot_git(worktree: &Path) -> Result<PathBuf, String> {
    let dot_git = worktree.join(".git");
    let metadata = std::fs::symlink_metadata(&dot_git)
        .map_err(|error| format!("Could not read the {} identity: {error}", dot_git.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "Rejected a symlink .git identity: {}",
            dot_git.display()
        ));
    }
    if metadata.is_dir() {
        return canonical(&dot_git, "Git directory");
    }
    if !metadata.is_file() || metadata.len() > 16 * 1024 {
        return Err(format!(
            "Invalid linked worktree .git identity: {}",
            dot_git.display()
        ));
    }
    let raw = std::fs::read_to_string(&dot_git)
        .map_err(|error| format!("Could not read the {} identity: {error}", dot_git.display()))?;
    let relative = raw
        .trim()
        .strip_prefix("gitdir: ")
        .ok_or_else(|| format!("Missing gitdir identity in {}", dot_git.display()))?;
    let path = Path::new(relative);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        worktree.join(path)
    };
    canonical(&resolved, "linked worktree Git directory")
}

#[derive(Default)]
struct PorcelainEntry {
    path: Option<String>,
    head: Option<String>,
    branch: Option<String>,
    detached: bool,
}

fn parse_worktree_porcelain(raw: &[u8]) -> Result<Vec<PorcelainEntry>, String> {
    let mut entries = Vec::new();
    let mut current = PorcelainEntry::default();
    for field in raw.split(|byte| *byte == 0) {
        if field.is_empty() {
            if current.path.is_some() {
                entries.push(std::mem::take(&mut current));
            }
            continue;
        }
        let field = std::str::from_utf8(field)
            .map_err(|_| "The Git worktree identity is not valid UTF-8".to_string())?;
        if let Some(value) = field.strip_prefix("worktree ") {
            if current.path.is_some() {
                return Err("The Git worktree porcelain record is ambiguous".to_string());
            }
            current.path = Some(value.to_string());
        } else if let Some(value) = field.strip_prefix("HEAD ") {
            current.head = Some(value.to_string());
        } else if let Some(value) = field.strip_prefix("branch refs/heads/") {
            current.branch = Some(value.to_string());
        } else if field == "detached" {
            current.detached = true;
        }
    }
    if current.path.is_some() {
        entries.push(current);
    }
    Ok(entries)
}

fn valid_head(head: &str) -> bool {
    (head.len() == 40 || head.len() == 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn repository_snapshot(repo: &str) -> Result<RepositorySnapshot, String> {
    let input = canonical(Path::new(repo), "repository")?;
    if !input.is_dir() {
        return Err("The repository path is not a directory".to_string());
    }
    canonical(
        Path::new(&git_line(&input, &["rev-parse", "--show-toplevel"])?),
        "repository checkout",
    )?;
    let common = canonical(
        Path::new(&git_line(
            &input,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?),
        "Git common directory",
    )?;
    let git_common_dir = path_string(&common, "Git common directory")?;
    let raw = git_output(&input, &["worktree", "list", "--porcelain", "-z"])?;
    let parsed = parse_worktree_porcelain(&raw)?;
    let mut entries = Vec::new();
    for record in parsed {
        let Some(record_path) = record.path else {
            continue;
        };
        let Some(head) = record.head.filter(|value| valid_head(value)) else {
            continue;
        };
        let branch = match (record.branch, record.detached) {
            (Some(branch), false) if !branch.is_empty() => branch,
            (None, true) => "(detached)".to_string(),
            _ => continue,
        };
        let Ok(worktree) = canonical(Path::new(&record_path), "linked worktree") else {
            continue;
        };
        let Ok(git_dir) = resolve_dot_git(&worktree) else {
            continue;
        };
        entries.push(SnapshotEntry {
            reference: ExistingWorktreeRef {
                canonical_path: path_string(&worktree, "linked worktree")?,
                git_common_dir: git_common_dir.clone(),
                git_dir: path_string(&git_dir, "worktree Git directory")?,
                branch,
                head: head.to_ascii_lowercase(),
            },
            is_main: git_dir == common,
        });
    }
    Ok(RepositorySnapshot {
        git_common_dir,
        entries,
    })
}

fn direct_reference(path: &Path) -> Result<ExistingWorktreeRef, String> {
    let canonical_path = canonical(path, "existing worktree")?;
    let common = canonical(
        Path::new(&git_line(
            &canonical_path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?),
        "Git common directory",
    )?;
    let git_dir = canonical(
        Path::new(&git_line(
            &canonical_path,
            &["rev-parse", "--path-format=absolute", "--absolute-git-dir"],
        )?),
        "worktree Git directory",
    )?;
    let head = git_line(&canonical_path, &["rev-parse", "--verify", "HEAD"])?;
    if !valid_head(&head) {
        return Err("Invalid existing worktree HEAD identity".to_string());
    }
    let branch = git_line(&canonical_path, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    Ok(ExistingWorktreeRef {
        canonical_path: path_string(&canonical_path, "existing worktree")?,
        git_common_dir: path_string(&common, "Git common directory")?,
        git_dir: path_string(&git_dir, "worktree Git directory")?,
        branch: if branch == "HEAD" {
            "(detached)".to_string()
        } else {
            branch
        },
        head: head.to_ascii_lowercase(),
    })
}

fn validate_target(
    repo: &str,
    expected: &ExistingWorktreeRef,
) -> Result<SnapshotEntry, ExistingWorktreeResolution> {
    let target_path = Path::new(&expected.canonical_path);
    if !target_path.is_absolute() {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_invalid_ref",
            "The existing worktree path is not absolute.",
            "Refresh the list and select the item again.",
        ));
    }
    if !target_path.exists() {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_missing",
            format!(
                "The selected worktree does not exist: {}",
                expected.canonical_path
            ),
            "Recover the Git worktree or refresh the list and select another checkout.",
        ));
    }
    let snapshot = repository_snapshot(repo).map_err(|error| {
        ExistingWorktreeResolution::refused(
            "existing_worktree_repository_unavailable",
            error,
            "Check repository access and Git status, then try again.",
        )
    })?;
    let direct = direct_reference(target_path).map_err(|error| {
        ExistingWorktreeResolution::refused(
            "existing_worktree_not_git",
            error,
            "Verify that this is a Git linked worktree path and refresh the list.",
        )
    })?;
    if direct.git_common_dir != snapshot.git_common_dir {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_foreign_repository",
            format!(
                "The selected checkout belongs to another repository: {}",
                direct.git_common_dir
            ),
            "Select a linked worktree with the same Git common-dir as the current project.",
        ));
    }
    let mut matches = snapshot
        .entries
        .into_iter()
        .filter(|entry| entry.reference.canonical_path == direct.canonical_path);
    let Some(entry) = matches.next() else {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_missing",
            "The path exists but is not in the current repository's linked worktree list.",
            "Repair the state reported by `git worktree list`, then refresh the list.",
        ));
    };
    if matches.next().is_some() {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_ambiguous",
            "Multiple Git worktree identities were observed at the same canonical path.",
            "Manually repair the duplicate Git worktree metadata, then try again.",
        ));
    }
    if entry.is_main {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_not_linked",
            "The main checkout cannot be selected as an existing linked worktree.",
            "Select a separate linked worktree or create a new worktree.",
        ));
    }
    if entry.reference != direct || &direct != expected {
        return Err(ExistingWorktreeResolution::refused(
            "existing_worktree_identity_changed",
            format!(
                "The worktree identity changed after selection (current branch={}, HEAD={}).",
                direct.branch, direct.head
            ),
            "Preserve the checkout's current work, refresh the list, and explicitly select it again.",
        ));
    }
    Ok(entry)
}

fn claim_id(reference: &ExistingWorktreeRef) -> String {
    let mut digest = Sha256::new();
    for value in [
        &reference.git_common_dir,
        &reference.git_dir,
        &reference.canonical_path,
    ] {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    format!("wtc_{}", crate::hex_lower(&digest.finalize()))
}

fn receipt_reference(receipt_id: &str) -> Option<ExistingWorktreeRef> {
    let receipt = crate::spawn::receipt_for_server(receipt_id).ok()?;
    serde_json::from_value(receipt.get("request")?.get("existingWorktreeRef")?.clone()).ok()
}

pub fn resolve(
    repo: &str,
    expected: ExistingWorktreeRef,
    receipt_id: &str,
) -> ExistingWorktreeResolution {
    if receipt_reference(receipt_id).as_ref() != Some(&expected) {
        return ExistingWorktreeResolution::refused(
            "existing_worktree_receipt_mismatch",
            "The selected worktree ref does not match the durable spawn request.",
            "Explicitly select the list item again in a new Create Agent request.",
        );
    }
    match validate_target(repo, &expected) {
        Ok(current) => ExistingWorktreeResolution::Resolved {
            handle: Box::new(ResolvedExistingWorktreeHandle {
                claim_id: claim_id(&current.reference),
                receipt_id: receipt_id.to_string(),
                disposition: "reused",
                reference: current.reference,
            }),
        },
        Err(refusal) => refusal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command
            .args(["-c", "commit.gpgsign=false"])
            .arg("-C")
            .arg(root)
            .args(args);
        crate::gitx::scrub_git_environment(&mut command);
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-b", "main"]);
        git(
            root.path(),
            &["config", "user.name", "Existing Worktree Test"],
        );
        git(
            root.path(),
            &["config", "user.email", "existing-worktree@example.invalid"],
        );
        std::fs::write(root.path().join("tracked.txt"), "base\n").unwrap();
        git(root.path(), &["add", "tracked.txt"]);
        git(root.path(), &["commit", "-m", "base"]);
        let linked = root.path().join("linked");
        git(
            root.path(),
            &[
                "worktree",
                "add",
                "-b",
                "agent/existing",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        );
        (root, linked)
    }

    fn refusal_code(result: Result<SnapshotEntry, ExistingWorktreeResolution>) -> &'static str {
        match result.unwrap_err() {
            ExistingWorktreeResolution::Refused { code, .. } => code,
            ExistingWorktreeResolution::Resolved { .. } => unreachable!(),
        }
    }

    #[test]
    fn exact_resolution_preserves_head_branch_index_and_all_wip() {
        let (root, linked) = fixture();
        std::fs::write(linked.join("staged.txt"), "staged\n").unwrap();
        git(&linked, &["add", "staged.txt"]);
        std::fs::write(linked.join("tracked.txt"), "unstaged\n").unwrap();
        std::fs::write(linked.join("untracked.txt"), "untracked\n").unwrap();

        let before_head = git(&linked, &["rev-parse", "HEAD"]);
        let before_branch = git(&linked, &["symbolic-ref", "--short", "HEAD"]);
        let before_status = git(&linked, &["status", "--porcelain=v1", "-uall"]);
        let before_index = std::fs::read(resolve_dot_git(&linked).unwrap().join("index")).unwrap();
        let before_staged = std::fs::read(linked.join("staged.txt")).unwrap();
        let before_tracked = std::fs::read(linked.join("tracked.txt")).unwrap();
        let before_untracked = std::fs::read(linked.join("untracked.txt")).unwrap();

        let repo = root.path().to_str().unwrap();
        let snapshot = repository_snapshot(repo).unwrap();
        let canonical_linked = dunce::canonicalize(&linked).unwrap();
        let selected = snapshot
            .entries
            .iter()
            .find(|entry| entry.reference.canonical_path == canonical_linked.to_string_lossy())
            .unwrap();
        assert_eq!(direct_reference(&linked).unwrap(), selected.reference);

        let app_home = tempfile::tempdir().unwrap();
        let _environment =
            crate::test_environment::TestEnvironment::set([("DURE_HOME", app_home.path())]);
        let request = serde_json::json!({ "existingWorktreeRef": selected.reference });
        let receipt = crate::spawn::spawn_saga_create(request, None).unwrap();
        let receipt_id = receipt["receiptId"].as_str().unwrap();
        let resolution = resolve(repo, selected.reference.clone(), receipt_id);
        let ExistingWorktreeResolution::Resolved { handle } = resolution else {
            panic!("Expected the selected checkout to resolve, got {resolution:?}");
        };
        assert_eq!(handle.reference, selected.reference);
        assert_eq!(handle.receipt_id, receipt_id);
        assert_eq!(handle.disposition, "reused");

        assert_eq!(git(&linked, &["rev-parse", "HEAD"]), before_head);
        assert_eq!(
            git(&linked, &["symbolic-ref", "--short", "HEAD"]),
            before_branch
        );
        assert_eq!(
            git(&linked, &["status", "--porcelain=v1", "-uall"]),
            before_status
        );
        assert_eq!(
            std::fs::read(resolve_dot_git(&linked).unwrap().join("index")).unwrap(),
            before_index
        );
        assert_eq!(
            std::fs::read(linked.join("staged.txt")).unwrap(),
            before_staged
        );
        assert_eq!(
            std::fs::read(linked.join("tracked.txt")).unwrap(),
            before_tracked
        );
        assert_eq!(
            std::fs::read(linked.join("untracked.txt")).unwrap(),
            before_untracked
        );
    }

    #[test]
    fn missing_foreign_and_changed_identity_fail_closed() {
        let (root, linked) = fixture();
        let expected = direct_reference(&linked).unwrap();

        let mut missing = expected.clone();
        missing.canonical_path = linked.join("missing").to_string_lossy().into_owned();
        assert_eq!(
            refusal_code(validate_target(root.path().to_str().unwrap(), &missing)),
            "existing_worktree_missing"
        );

        let (foreign_root, foreign_linked) = fixture();
        let foreign = direct_reference(&foreign_linked).unwrap();
        assert_eq!(
            refusal_code(validate_target(root.path().to_str().unwrap(), &foreign)),
            "existing_worktree_foreign_repository"
        );
        drop(foreign_root);

        git(
            &linked,
            &["commit", "--allow-empty", "-m", "identity changed"],
        );
        assert_eq!(
            refusal_code(validate_target(root.path().to_str().unwrap(), &expected)),
            "existing_worktree_identity_changed"
        );
    }
}
