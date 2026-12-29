//! Hardened, bounded git inspection for an Agent's dedicated worktree (#4859).

use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{AgentUnfinishedWorktreeV1, MAX_UNFINISHED_BRANCH_BYTES_V1};
use dure_source_control::{Budget, GitReader, is_argv_safe_sha};

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(2);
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

pub(super) async fn inspect_worktree_within(
    root: PathBuf,
    base_commit_sha: Option<String>,
    timeout: Duration,
) -> Option<AgentUnfinishedWorktreeV1> {
    tokio::task::spawn_blocking(move || {
        inspect_sync_with_timeout(&root, base_commit_sha.as_deref(), timeout)
    })
    .await
    .ok()
    .flatten()
}

pub(crate) fn inspect_sync(
    root: &Path,
    base_commit_sha: Option<&str>,
) -> Option<AgentUnfinishedWorktreeV1> {
    inspect_sync_with_timeout(root, base_commit_sha, GIT_TIMEOUT)
}

fn inspect_sync_with_timeout(
    root: &Path,
    base_commit_sha: Option<&str>,
    timeout: Duration,
) -> Option<AgentUnfinishedWorktreeV1> {
    if !root.is_dir() {
        return None;
    }
    let reader = GitReader::new(root, Budget::new(timeout, GIT_OUTPUT_LIMIT));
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
    if clean.is_empty() {
        return None;
    }
    let mut end = clean.len().min(MAX_UNFINISHED_BRANCH_BYTES_V1);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    Some(clean[..end].to_owned())
}

pub(crate) fn parse_porcelain_v2(output: &str) -> (u32, Option<String>) {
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
