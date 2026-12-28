//! Hardened, bounded git inspection for an Agent's dedicated worktree (#4859).

use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{AgentUnfinishedWorktreeV1, MAX_UNFINISHED_BRANCH_BYTES_V1};
use dure_source_control::{Budget, GitReader, is_argv_safe_sha};

use crate::agent_final_response::cut;

const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_OUTPUT_LIMIT: usize = 64 * 1024;
const MASS_DELETION_THRESHOLD: u32 = 20;
const MAX_CHERRY_COMMITS: u32 = 30;

/// Inspects a dedicated worktree for tracked uncommitted edits and commits
/// since `base_commit_sha` that have not reached any remote.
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
    // Exclude untracked files so large build/scratch trees never blow the 64 KiB
    // read budget and hide tracked edits or unpushed commits.
    let (uncommitted_files, mut branch) = reader
        .read(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=no",
        ])
        .ok()
        .map(|status| parse_porcelain_v2(&status))
        .unwrap_or((0, None));
    let unpushed_commits = count_unpushed(&reader, base_commit_sha);
    if unpushed_commits > 0 && branch.is_none() {
        branch = reader
            .read(&["symbolic-ref", "--short", "-q", "HEAD"])
            .ok()
            .and_then(|head| sanitize_branch(head.trim()));
    }
    let result = AgentUnfinishedWorktreeV1 {
        uncommitted_files,
        unpushed_commits,
        branch: (unpushed_commits > 0).then_some(branch).flatten(),
    };
    result.has_work().then_some(result)
}

fn sanitize_branch(head: &str) -> Option<String> {
    if matches!(head, "" | "(detached)" | "main" | "master") {
        return None;
    }
    let clean: String = head.chars().filter(|c| !c.is_control()).collect();
    (!clean.is_empty()).then(|| cut(&clean, MAX_UNFINISHED_BRANCH_BYTES_V1).0.to_owned())
}

fn parse_porcelain_v2(output: &str) -> (u32, Option<String>) {
    let (mut tracked, mut deletions, mut branch) = (0u32, 0u32, None);
    for line in output.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ").map(str::trim) {
            branch = sanitize_branch(head);
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            tracked = tracked.saturating_add(1);
            if line
                .strip_prefix("1 ")
                .and_then(|rest| rest.split_whitespace().next())
                .is_some_and(|xy| xy == ".D" || xy == "DD")
            {
                deletions = deletions.saturating_add(1);
            }
        }
    }
    // Emptied worktrees show mass `.D` deletions; ignore cleanup noise.
    let files = if tracked >= MASS_DELETION_THRESHOLD && tracked == deletions {
        0
    } else {
        tracked
    };
    (files, branch)
}

fn count_unpushed(reader: &GitReader, base_commit_sha: Option<&str>) -> u32 {
    let Some(base) = base_commit_sha.filter(|sha| is_argv_safe_sha(sha)) else {
        return 0;
    };
    if reader
        .read(&["remote"])
        .ok()
        .is_none_or(|r| r.trim().is_empty())
    {
        return 0;
    }
    let range = format!("{base}..HEAD");
    let count: u32 = reader
        .read(&["rev-list", "--count", &range, "--not", "--remotes"])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    if count == 0 {
        return 0;
    }
    if count <= MAX_CHERRY_COMMITS
        && let Some(default_ref) = remote_default_ref(reader)
        && let Ok(cherry) = reader.read(&["cherry", &default_ref, "HEAD"])
        && !cherry.lines().any(|line| line.starts_with("+ "))
    {
        return 0;
    }
    count
}

fn remote_default_ref(reader: &GitReader) -> Option<String> {
    if let Ok(sym) = reader.read(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
        && !sym.trim().is_empty()
    {
        return Some(sym.trim().to_owned());
    }
    ["refs/remotes/origin/main", "refs/remotes/origin/master"]
        .into_iter()
        .find(|cand| reader.read(&["rev-parse", "--verify", "-q", cand]).is_ok())
        .map(str::to_owned)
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
        run_git(
            &work,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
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
        let (files, branch) = parse_porcelain_v2(status);
        assert_eq!(files, 1);
        assert_eq!(branch.as_deref(), Some("agent/work"));

        let mut emptied = String::from("# branch.head agent/done\n");
        for i in 0..25 {
            emptied.push_str(&format!("1 .D N... 100644 100644 000000 aaa 000 f{i}.rs\n"));
        }
        assert_eq!(parse_porcelain_v2(&emptied).0, 0);
    }

    #[test]
    fn reports_uncommitted_tracked_and_unpushed_commits_and_skips_pushed_or_cherry_picked() {
        let (_tmp, _origin, work, base) = init_repo_with_origin();
        run_git(&work, &["checkout", "-b", "agent/feature"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);

        std::fs::write(work.join("scratch.tmp"), "ignore\n").unwrap();
        assert_eq!(inspect_sync(&work, Some(&base)), None);

        std::fs::write(work.join("a.txt"), "two\n").unwrap();
        let dirty = inspect_sync(&work, Some(&base)).unwrap();
        assert_eq!(dirty.uncommitted_files, 1);
        assert_eq!(dirty.unpushed_commits, 0);
        assert_eq!(dirty.branch, None);

        run_git(&work, &["add", "a.txt"]);
        run_git(&work, &["commit", "-m", "work"]);
        let unpushed = inspect_sync(&work, Some(&base)).unwrap();
        assert_eq!(unpushed.uncommitted_files, 0);
        assert_eq!(unpushed.unpushed_commits, 1);
        assert_eq!(unpushed.branch.as_deref(), Some("agent/feature"));

        run_git(&work, &["push", "-u", "origin", "agent/feature"]);
        assert_eq!(inspect_sync(&work, Some(&base)), None);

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
    fn large_untracked_tree_does_not_overflow_status_or_hide_tracked_edits() {
        let (_tmp, _origin, work, base) = init_repo_with_origin();
        run_git(&work, &["checkout", "-b", "agent/untracked-heavy"]);
        let dir = work.join("untracked_dump");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..1500 {
            let name = format!("very-long-untracked-fixture-artifact-filename-{i:04}.tmp");
            std::fs::write(dir.join(name), "").unwrap();
        }
        std::fs::write(work.join("a.txt"), "tracked edit\n").unwrap();
        let dirty = inspect_sync(&work, Some(&base)).unwrap();
        assert_eq!(dirty.uncommitted_files, 1);
    }

    #[test]
    fn unpushed_base_commit_with_zero_agent_commits_is_not_reported() {
        let (_tmp, _origin, work, _base) = init_repo_with_origin();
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
