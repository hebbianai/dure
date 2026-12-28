//! Hardened, bounded git inspection for an Agent's dedicated worktree (#4859).
//!
//! Uses `dure_source_control::GitReader` so repository hooks, external diff
//! programs, pagers and `GIT_*` env vars can never execute on a read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{AgentUnfinishedWorktreeV1, MAX_UNFINISHED_BRANCH_BYTES_V1};
use dure_source_control::{Budget, GitReader, is_argv_safe_sha};

const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_OUTPUT_LIMIT: usize = 64 * 1024;
/// A worktree whose directory was emptied leaves dozens/thousands of tracked
/// worktree deletions (`1 .D`); ignore that instead of mistaking cleanup for
/// uncommitted work.
const MASS_DELETION_THRESHOLD: u32 = 20;
/// Cap `git cherry` checks to reasonable branch lengths so long histories
/// never burn the read budget.
const MAX_CHERRY_COMMITS: u32 = 30;

/// Inspects a dedicated worktree for tracked uncommitted edits and commits
/// made since `base_commit_sha` that have not reached any remote.
pub(crate) async fn inspect_worktree(
    root: PathBuf,
    base_commit_sha: Option<String>,
) -> Option<AgentUnfinishedWorktreeV1> {
    tokio::task::spawn_blocking(move || inspect_sync(&root, base_commit_sha.as_deref()))
        .await
        .ok()
        .flatten()
}

fn inspect_sync(root: &Path, base_commit_sha: Option<&str>) -> Option<AgentUnfinishedWorktreeV1> {
    if !root.is_dir() {
        return None;
    }
    let reader = GitReader::new(root, Budget::new(GIT_TIMEOUT, GIT_OUTPUT_LIMIT));
    let status = reader.read(&["status", "--porcelain=v2", "--branch"]).ok()?;
    let ParsedStatus {
        uncommitted_files,
        branch,
    } = parse_porcelain_v2(&status);
    let unpushed_commits = count_unpushed(&reader, base_commit_sha);
    let result = AgentUnfinishedWorktreeV1 {
        uncommitted_files,
        unpushed_commits,
        branch: (unpushed_commits > 0).then_some(branch).flatten(),
    };
    result.has_work().then_some(result)
}

struct ParsedStatus {
    uncommitted_files: u32,
    branch: Option<String>,
}

fn parse_porcelain_v2(output: &str) -> ParsedStatus {
    let mut tracked: u32 = 0;
    let mut worktree_deletions: u32 = 0;
    let mut branch: Option<String> = None;
    for line in output.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            let trimmed = head.trim();
            if !trimmed.is_empty()
                && trimmed != "(detached)"
                && trimmed != "main"
                && trimmed != "master"
            {
                branch = Some(bound_branch(trimmed));
            }
            continue;
        }
        if line.starts_with("# ") || line.starts_with("? ") || line.starts_with("! ") {
            continue;
        }
        if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            tracked = tracked.saturating_add(1);
            if line
                .strip_prefix("1 ")
                .and_then(|rest| rest.split_whitespace().next())
                .is_some_and(|xy| xy == ".D" || xy == "DD")
            {
                worktree_deletions = worktree_deletions.saturating_add(1);
            }
        }
    }
    let uncommitted_files = if tracked >= MASS_DELETION_THRESHOLD && tracked == worktree_deletions {
        0
    } else {
        tracked
    };
    ParsedStatus {
        uncommitted_files,
        branch,
    }
}

fn bound_branch(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_UNFINISHED_BRANCH_BYTES_V1 {
            break;
        }
        out.push(ch);
    }
    out
}

fn count_unpushed(reader: &GitReader, base_commit_sha: Option<&str>) -> u32 {
    let Some(base) = base_commit_sha.filter(|sha| is_argv_safe_sha(sha)) else {
        return 0;
    };
    // A repository with no remotes cannot have unpushed branches.
    let Ok(remotes) = reader.read(&["remote"]) else {
        return 0;
    };
    if remotes.trim().is_empty() {
        return 0;
    }
    let range = format!("{base}..HEAD");
    let Ok(count_text) = reader.read(&["rev-list", "--count", &range, "--not", "--remotes"]) else {
        return 0;
    };
    let count: u32 = count_text.trim().parse().unwrap_or(0);
    if count == 0 {
        return 0;
    }
    // Check whether local commits are already cherry-picked / patch-equivalent
    // on the remote default branch.
    if count <= MAX_CHERRY_COMMITS
        && let Some(default_ref) = remote_default_ref(reader)
        && let Ok(cherry) = reader.read(&["cherry", &default_ref, "HEAD"])
    {
        let unique = cherry
            .lines()
            .filter(|line| line.starts_with("+ "))
            .count();
        if unique == 0 {
            return 0;
        }
    }
    count
}

fn remote_default_ref(reader: &GitReader) -> Option<String> {
    if let Ok(sym) = reader.read(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]) {
        let trimmed = sym.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    for candidate in ["refs/remotes/origin/main", "refs/remotes/origin/master"] {
        if reader.read(&["rev-parse", "--verify", "-q", candidate]).is_ok() {
            return Some(candidate.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn init_repo_with_origin() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        run_git(&origin, &["init", "--bare"]);
        run_git(&work, &["init", "-b", "main"]);
        run_git(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
        std::fs::write(work.join("a.txt"), "one\n").unwrap();
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "initial"]);
        run_git(&work, &["push", "-u", "origin", "main"]);
        let base = run_git(&work, &["rev-parse", "HEAD"]);
        (tmp, origin, work, base)
    }

    #[test]
    fn porcelain_parser_ignores_untracked_and_mass_deletions() {
        let status = "\
# branch.oid 0123456789abcdef0123456789abcdef01234567
# branch.head agent/work
1 .M N... 100644 100644 100644 aaa bbb src/lib.rs
? output/capture.png
! target/
";
        let parsed = parse_porcelain_v2(status);
        assert_eq!(parsed.uncommitted_files, 1);
        assert_eq!(parsed.branch.as_deref(), Some("agent/work"));

        let mut emptied = String::from("# branch.head agent/done\n");
        for i in 0..25 {
            emptied.push_str(&format!("1 .D N... 100644 100644 000000 aaa 000 f{i}.rs\n"));
        }
        assert_eq!(parse_porcelain_v2(&emptied).uncommitted_files, 0);
    }

    #[test]
    fn reports_uncommitted_tracked_and_unpushed_commits_and_skips_pushed_or_cherry_picked() {
        let (_tmp, _origin, work, base) = init_repo_with_origin();
        // Clean branch at base: nothing reported.
        run_git(&work, &["checkout", "-b", "agent/feature"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);

        // Untracked file alone is ignored.
        std::fs::write(work.join("scratch.tmp"), "ignore\n").unwrap();
        assert_eq!(inspect_sync(&work, Some(&base)), None);

        // Tracked modification is reported.
        std::fs::write(work.join("a.txt"), "two\n").unwrap();
        let dirty = inspect_sync(&work, Some(&base)).unwrap();
        assert_eq!(dirty.uncommitted_files, 1);
        assert_eq!(dirty.unpushed_commits, 0);
        assert_eq!(dirty.branch, None);

        // Committing without pushing reports 1 unpushed commit and branch name.
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "work"]);
        let unpushed = inspect_sync(&work, Some(&base)).unwrap();
        assert_eq!(unpushed.uncommitted_files, 0);
        assert_eq!(unpushed.unpushed_commits, 1);
        assert_eq!(unpushed.branch.as_deref(), Some("agent/feature"));

        // Pushing clears unpushed work.
        run_git(&work, &["push", "-u", "origin", "agent/feature"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);

        // Cherry-picked commit on origin/main is not reported as unpushed.
        run_git(&work, &["checkout", "-b", "agent/cherry", &base]);
        std::fs::write(work.join("a.txt"), "three\n").unwrap();
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "cherry"]);
        let cherry_sha = run_git(&work, &["rev-parse", "HEAD"]);
        run_git(&work, &["checkout", "main"]);
        run_git(&work, &["cherry-pick", &cherry_sha]);
        run_git(&work, &["push", "origin", "main"]);
        run_git(&work, &["checkout", "agent/cherry"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);
    }

    #[test]
    fn unpushed_base_commit_with_zero_agent_commits_is_not_reported() {
        let (_tmp, _origin, work, _base) = init_repo_with_origin();
        // Create a local unpushed commit before spawning the agent.
        std::fs::write(work.join("a.txt"), "local-base\n").unwrap();
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "local base"]);
        let unpushed_base = run_git(&work, &["rev-parse", "HEAD"]);
        run_git(&work, &["checkout", "-b", "agent/from-local-base"]);
        assert_eq!(inspect_sync(&work, Some(&unpushed_base)), None);
    }

    #[test]
    fn repo_without_remote_reports_no_unpushed_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("local");
        std::fs::create_dir_all(&work).unwrap();
        run_git(&work, &["init", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "one\n").unwrap();
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "initial"]);
        let base = run_git(&work, &["rev-parse", "HEAD"]);
        run_git(&work, &["checkout", "-b", "agent/local"]);
        std::fs::write(work.join("a.txt"), "two\n").unwrap();
        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "local commit"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);
    }
}
