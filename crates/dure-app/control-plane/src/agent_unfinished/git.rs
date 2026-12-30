//! Hardened, bounded git inspection for an Agent's dedicated worktree (#4859).

use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{AgentUnfinishedWorktreeV1, MAX_UNFINISHED_BRANCH_BYTES_V1};
use dure_source_control::{Budget, GitReader, ReadFailure, is_argv_safe_sha};

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_OUTPUT_LIMIT: usize = 64 * 1024;
const MASS_DELETION_THRESHOLD: u32 = 20;
const MAX_CHERRY_COMMITS: u32 = 30;

/// Distinguishes a completed worktree probe (dirty or clean) from a Git timeout
/// or transient failure so callers never overwrite a cached reading with clean
/// when a check is late or fails (#4859).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorktreeProbe {
    Observed(Option<AgentUnfinishedWorktreeV1>),
    TimedOut,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeError {
    TimedOut,
    Failed,
}

impl From<ReadFailure> for ProbeError {
    fn from(failure: ReadFailure) -> Self {
        match failure {
            ReadFailure::TimedOut => Self::TimedOut,
            _ => Self::Failed,
        }
    }
}

impl From<ProbeError> for WorktreeProbe {
    fn from(error: ProbeError) -> Self {
        match error {
            ProbeError::TimedOut => Self::TimedOut,
            ProbeError::Failed => Self::Failed,
        }
    }
}

/// Inspects a dedicated worktree for tracked uncommitted edits and commits
/// since `base_commit_sha` that have not reached any remote, within `timeout`.
pub(super) async fn inspect_worktree_probe_within(
    root: PathBuf,
    base_commit_sha: Option<String>,
    timeout: Duration,
) -> WorktreeProbe {
    tokio::task::spawn_blocking(move || {
        inspect_sync_probe(&root, base_commit_sha.as_deref(), timeout)
    })
    .await
    .unwrap_or(WorktreeProbe::Failed)
}

pub(super) fn inspect_sync_probe(
    root: &Path,
    base_commit_sha: Option<&str>,
    timeout: Duration,
) -> WorktreeProbe {
    if !root.is_dir() {
        return WorktreeProbe::Observed(None);
    }
    let reader = GitReader::new(root, Budget::new(timeout, GIT_OUTPUT_LIMIT));
    // Exclude untracked files so large build/scratch trees never blow the 64 KiB
    // read budget and hide tracked edits or unpushed commits.
    let (uncommitted_files, mut branch) = match reader.read(&[
        "status",
        "--porcelain=v2",
        "--branch",
        "--untracked-files=no",
    ]) {
        Ok(status) => parse_porcelain_v2(&status),
        Err(ReadFailure::DirectoryMissing | ReadFailure::NotVersioned) => {
            return WorktreeProbe::Observed(None);
        }
        Err(err) if err.is_fatal() => match reader.root() {
            Err(ReadFailure::DirectoryMissing | ReadFailure::NotVersioned) => {
                return WorktreeProbe::Observed(None);
            }
            Err(root_err) => return ProbeError::from(root_err).into(),
            Ok(_) => return ProbeError::from(err).into(),
        },
        Err(err) => return ProbeError::from(err).into(),
    };
    let unpushed_commits = match count_unpushed(&reader, base_commit_sha) {
        Ok(count) => count,
        Err(err) => return err.into(),
    };
    if unpushed_commits > 0 && branch.is_none() {
        match reader.read(&["symbolic-ref", "--short", "-q", "HEAD"]) {
            Ok(head) => branch = sanitize_branch(head.trim()),
            Err(ReadFailure::TimedOut) => return WorktreeProbe::TimedOut,
            Err(_) => {}
        }
    }
    let result = AgentUnfinishedWorktreeV1 {
        uncommitted_files,
        unpushed_commits,
        branch: (unpushed_commits > 0).then_some(branch).flatten(),
    };
    WorktreeProbe::Observed(result.has_work().then_some(result))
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

/// Returns `Err(ProbeError)` when Git times out or fails so callers distinguish
/// a late/failed probe from a genuinely clean worktree.
fn count_unpushed(reader: &GitReader, base_commit_sha: Option<&str>) -> Result<u32, ProbeError> {
    let Some(base) = base_commit_sha.filter(|sha| is_argv_safe_sha(sha)) else {
        return Ok(0);
    };
    match reader.read(&["remote"]) {
        Ok(r) if !r.trim().is_empty() => {}
        Ok(_) => return Ok(0),
        Err(err) => return Err(ProbeError::from(err)),
    }
    let range = format!("{base}..HEAD");
    let count: u32 = match reader.read(&["rev-list", "--count", &range, "--not", "--remotes"]) {
        Ok(s) => s.trim().parse().map_err(|_| ProbeError::Failed)?,
        Err(ReadFailure::Exited { .. }) => 0,
        Err(err) => return Err(ProbeError::from(err)),
    };
    if count == 0 {
        return Ok(0);
    }
    if count <= MAX_CHERRY_COMMITS
        && let Some(default_ref) = remote_default_ref(reader)?
    {
        match reader.read(&["cherry", &default_ref, "HEAD"]) {
            Ok(cherry) if !cherry.lines().any(|line| line.starts_with("+ ")) => return Ok(0),
            Ok(_) => {}
            Err(ReadFailure::Exited { .. }) => {}
            Err(err) => return Err(ProbeError::from(err)),
        }
    }
    Ok(count)
}

fn remote_default_ref(reader: &GitReader) -> Result<Option<String>, ProbeError> {
    match reader.read(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]) {
        Ok(sym) if !sym.trim().is_empty() => return Ok(Some(sym.trim().to_owned())),
        Ok(_) => {}
        Err(ReadFailure::TimedOut) => return Err(ProbeError::TimedOut),
        Err(_) => {}
    }
    for cand in ["refs/remotes/origin/main", "refs/remotes/origin/master"] {
        match reader.read(&["rev-parse", "--verify", "-q", cand]) {
            Ok(_) => return Ok(Some(cand.to_owned())),
            Err(ReadFailure::TimedOut) => return Err(ProbeError::TimedOut),
            Err(_) => {}
        }
    }
    Ok(None)
}
