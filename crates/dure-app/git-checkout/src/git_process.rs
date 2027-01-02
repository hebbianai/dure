use super::ignored_files::{GitCheckoutIgnoredFiles, is_regenerable_ignored_entry};
use super::{GitCheckoutInstanceError, MAX_GIT_OUTPUT_BYTES};
use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction, run};
use std::ffi::{OsStr, OsString};
use std::path::Path;
#[cfg(test)]
use std::process::Command;
use std::process::Output;
use std::time::{Duration, Instant};

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(20);

/// One budget shared by repository discovery and all workers of a read-only scan.
#[derive(Clone, Copy)]
pub struct GitCheckoutScan<'a> {
    ends: Option<Instant>,
    cancelled: &'a (dyn Fn() -> bool + Sync),
    git_timeout: Duration,
}

impl<'a> GitCheckoutScan<'a> {
    pub(crate) const UNLIMITED: Self = Self::new(None, &|| false);

    pub const fn new(ends: Option<Instant>, cancelled: &'a (dyn Fn() -> bool + Sync)) -> Self {
        Self {
            ends,
            cancelled,
            git_timeout: GIT_TIMEOUT,
        }
    }

    fn remaining(self) -> Duration {
        if (self.cancelled)() {
            return Duration::ZERO;
        }
        self.ends.map_or(self.git_timeout, |end| {
            end.saturating_duration_since(Instant::now())
                .min(self.git_timeout)
        })
    }

    pub fn stopped(self) -> bool {
        self.remaining().is_zero()
    }

    pub(crate) fn check(self) -> Result<(), GitCheckoutInstanceError> {
        self.timeout().map(|_| ())
    }

    pub(crate) fn timeout(self) -> Result<Duration, GitCheckoutInstanceError> {
        let remaining = self.remaining();
        if remaining.is_zero() {
            return Err(GitCheckoutInstanceError::new(
                "worktree_scan_stopped",
                "checkout scan stopped",
            ));
        }
        Ok(remaining)
    }

    pub(crate) fn capture(
        self,
        repository: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Output, GitCheckoutInstanceError> {
        capture_git_output(repository, args, input, self.timeout()?)
    }
}

fn git_arguments(repository: &Path) -> [&OsStr; 5] {
    [
        OsStr::new("--no-replace-objects"),
        OsStr::new("-C"),
        repository.as_os_str(),
        OsStr::new("-c"),
        OsStr::new(if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        }),
    ]
}

fn git_environment() -> impl Iterator<Item = (OsString, OsString)> {
    hebbian_bounded_process::person_launch::environment()
        .filter(|(key, _)| !key.to_string_lossy().starts_with("GIT_"))
}

#[cfg(test)]
pub(super) fn scrub_git_environment(command: &mut Command) {
    command.env_clear().envs(git_environment());
}

pub(super) fn git_command(repository: &Path) -> CommandSpec {
    let mut command = CommandSpec::new("git");
    command
        .args(git_arguments(repository))
        .clear_env()
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    for (key, value) in git_environment() {
        command.env(key, value);
    }
    command
}

fn command_failure(args: &[&str], cause: CommandFailure) -> GitCheckoutInstanceError {
    GitCheckoutInstanceError::new(
        match cause {
            CommandFailure::Spawn
            | CommandFailure::ProgramNotFound
            | CommandFailure::Blocked
            | CommandFailure::StdinPrepare => "worktree_git_unavailable",
            CommandFailure::OutputLimit => "worktree_git_output_too_large",
            _ => "worktree_git_failed",
        },
        format!("git {} failed at {}", args.join(" "), cause.stage()),
    )
}

pub(super) fn capture_git_output(
    repository: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, GitCheckoutInstanceError> {
    capture_git_output_using(repository, args, input, |command| {
        run(command, timeout, MAX_GIT_OUTPUT_BYTES).map_err(|cause| command_failure(args, cause))
    })
}

#[cfg(unix)]
pub(super) fn capture_bound_git_output(
    repository: &Path,
    args: &[&str],
    anchors: &[hebbian_bounded_process::UnixDirectoryAnchor<'_>],
) -> Result<Output, GitCheckoutInstanceError> {
    capture_git_output_using(repository, args, None, |command| {
        hebbian_bounded_process::run_unix_bound_command(
            command,
            anchors,
            None,
            GIT_TIMEOUT,
            MAX_GIT_OUTPUT_BYTES,
        )
        .map_err(|cause| match cause {
            hebbian_bounded_process::UnixBoundCommandFailure::Command(cause) => {
                command_failure(args, cause)
            }
            _ => GitCheckoutInstanceError::new(
                "worktree_git_unavailable",
                format!("Git execution anchor: {cause:?}"),
            ),
        })
    })
}

fn capture_git_output_using(
    repository: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    execute: impl FnOnce(
        &CommandSpec,
    )
        -> Result<hebbian_bounded_process::CommandOutput, GitCheckoutInstanceError>,
) -> Result<Output, GitCheckoutInstanceError> {
    let mut command = git_command(repository);
    command.args(args).capture_stderr(true);
    if let Some(input) = input {
        command.input(input);
    }
    let output = execute(&command)?;
    Ok(Output {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

pub(super) fn git_output(
    repository: &Path,
    args: &[&str],
) -> Result<Vec<u8>, GitCheckoutInstanceError> {
    git_output_with_timeout(repository, args, GIT_TIMEOUT)
}

pub(super) fn git_output_with_timeout(
    repository: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, GitCheckoutInstanceError> {
    let output = capture_git_output(repository, args, None, timeout)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim_end_matches(['\r', '\n']);
        return Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            if detail.is_empty() {
                format!("git {} failed", args.join(" "))
            } else {
                format!("git {} failed: {detail}", args.join(" "))
            },
        ));
    }
    Ok(output.stdout)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum CheckoutCleanliness {
    /// No tracked changes, no untracked files, and no non-regenerable ignored files.
    Clean,
    /// Uncommitted tracked changes or untracked files.
    Dirty,
    /// Clean to Git, except for ignored files that cannot simply be made again.
    IgnoredFiles(GitCheckoutIgnoredFiles),
}

pub(super) fn checkout_cleanliness(
    path: &Path,
    instance_token: &str,
) -> Result<CheckoutCleanliness, GitCheckoutInstanceError> {
    checkout_cleanliness_in_scan(path, instance_token, GitCheckoutScan::UNLIMITED)
}

fn run_status(
    path: &Path,
    args: &[&str],
    timeout: Duration,
    output_limit: usize,
) -> Result<hebbian_bounded_process::CommandOutput, CommandFailure> {
    let mut command = git_command(path);
    // Only a question: refreshing the index would take index.lock and could
    // fail a session's own Git command in that checkout.
    command.arg("--no-optional-locks").args(args);
    run(&command, timeout, output_limit)
}

pub(super) fn checkout_cleanliness_in_scan(
    path: &Path,
    instance_token: &str,
    scan: GitCheckoutScan<'_>,
) -> Result<CheckoutCleanliness, GitCheckoutInstanceError> {
    let args = [
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignored=matching",
        "-z",
    ];
    match run_status(path, &args, scan.timeout()?, MAX_GIT_OUTPUT_BYTES) {
        Err(CommandFailure::OutputLimit) => {
            let dirty_args = ["status", "--porcelain=v1", "--untracked-files=all", "-z"];
            match run_status(path, &dirty_args, scan.timeout()?, 0) {
                Err(CommandFailure::OutputLimit) => Ok(CheckoutCleanliness::Dirty),
                Err(cause) => Err(command_failure(&dirty_args, cause)),
                Ok(output) if output.status.success() => {
                    Err(command_failure(&args, CommandFailure::OutputLimit))
                }
                Ok(_) => Err(GitCheckoutInstanceError::new(
                    "worktree_git_failed",
                    "git status failed during clean-checkout preflight",
                )),
            }
        }
        Err(cause) => Err(command_failure(&args, cause)),
        Ok(output) if output.status.success() => {
            let status = classify_status_output(path, instance_token, &output.stdout, scan)?;
            if status != CheckoutCleanliness::Dirty
                && (has_autostash(path, scan)? || has_hidden_index_edits(path, scan)?)
            {
                return Ok(CheckoutCleanliness::Dirty);
            }
            Ok(status)
        }
        Ok(_) => Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            "git status failed during clean-checkout preflight",
        )),
    }
}

// Status can be clean while the only record of local edits is in this
// worktree's private Git directory or one of its root refs.
fn has_autostash(path: &Path, scan: GitCheckoutScan<'_>) -> Result<bool, GitCheckoutInstanceError> {
    // rev-parse treats a missing ref and everything after it as paths.
    // Try the switch ref by default if the merge ref is missing, and
    // explicitly if the merge name resolved to an ordinary branch or tag.
    let args = [
        "rev-parse",
        "--absolute-git-dir",
        "--symbolic-full-name",
        "--revs-only",
        "--default",
        "CHECKOUT_AUTOSTASH_HEAD",
        "MERGE_AUTOSTASH",
        "CHECKOUT_AUTOSTASH_HEAD",
    ];
    let output = scan.capture(path, &args, None)?;
    let unavailable = || {
        GitCheckoutInstanceError::new(
            "worktree_git_failed",
            "could not check for worktree autostashes",
        )
    };
    if !output.status.success() {
        return Err(unavailable());
    }
    // An ambiguous name is left out of the answer with a line on stderr. A
    // Git that warns about something else must not hold every checkout.
    if !output.stderr.is_empty() {
        for name in ["CHECKOUT_AUTOSTASH_HEAD", "MERGE_AUTOSTASH"] {
            let args = ["rev-parse", "--verify", "--quiet", name];
            let named = scan.capture(path, &args, None)?;
            match named.status.code() {
                Some(0) => return Ok(true),
                Some(1) => {}
                _ => return Err(unavailable()),
            }
        }
    }
    let mut lines = std::str::from_utf8(&output.stdout)
        .map_err(|_| unavailable())?
        .lines();
    let git_dir = lines
        .next()
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .ok_or_else(unavailable)?;
    if lines.any(|name| !name.starts_with("refs/")) {
        return Ok(true);
    }
    for marker in ["rebase-merge/autostash", "rebase-apply/autostash"] {
        match std::fs::symlink_metadata(git_dir.join(marker)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unavailable()),
        }
    }
    Ok(false)
}

/// Checks `git ls-files -v -z` for tracked files whose edits `git status`
/// hides via `--assume-unchanged` (lowercase tag) or `--skip-worktree` (`S`
/// while the file still exists in the working tree). Excess output or an
/// unreadable path also fails closed as dirty.
fn has_hidden_index_edits(
    path: &Path,
    scan: GitCheckoutScan<'_>,
) -> Result<bool, GitCheckoutInstanceError> {
    let args = ["ls-files", "-v", "-z"];
    match run_status(path, &args, scan.timeout()?, MAX_GIT_OUTPUT_BYTES) {
        Err(CommandFailure::OutputLimit) => Ok(true),
        Err(cause) => Err(command_failure(&args, cause)),
        Ok(output) if output.status.success() => {
            ls_files_has_hidden_entries(path, &output.stdout, scan)
        }
        Ok(_) => Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            "git ls-files failed during clean-checkout preflight",
        )),
    }
}

fn ls_files_has_hidden_entries(
    checkout: &Path,
    stdout: &[u8],
    scan: GitCheckoutScan<'_>,
) -> Result<bool, GitCheckoutInstanceError> {
    for record in stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        if record.len() < 3 || record[1] != b' ' {
            return Ok(true);
        }
        let tag = record[0];
        if tag.is_ascii_lowercase() {
            return Ok(true);
        }
        if tag == b'S' {
            scan.check()?;
            let raw_path = &record[2..];
            #[cfg(unix)]
            let rel_path = {
                use std::os::unix::ffi::OsStrExt;
                Some(Path::new(OsStr::from_bytes(raw_path)))
            };
            #[cfg(not(unix))]
            let rel_path = std::str::from_utf8(raw_path).ok().map(Path::new);
            let Some(rel_path) = rel_path else {
                return Ok(true);
            };
            match std::fs::symlink_metadata(checkout.join(rel_path)) {
                Ok(_) => return Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Ok(true),
            }
        }
    }
    Ok(false)
}

fn classify_status_output(
    checkout: &Path,
    instance_token: &str,
    stdout: &[u8],
    scan: GitCheckoutScan<'_>,
) -> Result<CheckoutCleanliness, GitCheckoutInstanceError> {
    let mut kept = Vec::new();
    for record in stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(raw_path) = record.strip_prefix(b"!! ") else {
            return Ok(CheckoutCleanliness::Dirty);
        };
        scan.check()?;
        let regenerable = std::str::from_utf8(raw_path)
            .is_ok_and(|path| is_regenerable_ignored_entry(checkout, path));
        if !regenerable {
            kept.push(raw_path.to_vec());
        }
    }
    Ok(
        match GitCheckoutIgnoredFiles::from_raw_entries(instance_token, kept) {
            Some(ignored) => CheckoutCleanliness::IgnoredFiles(ignored),
            None => CheckoutCleanliness::Clean,
        },
    )
}

pub(super) fn checkout_is_clean_for_plain_remove(
    path: &Path,
) -> Result<bool, GitCheckoutInstanceError> {
    checkout_is_clean_with_timeout(path, GIT_TIMEOUT)
}

pub(super) fn checkout_is_clean_with_timeout(
    path: &Path,
    timeout: Duration,
) -> Result<bool, GitCheckoutInstanceError> {
    Ok(matches!(
        checkout_cleanliness_in_scan(
            path,
            "",
            GitCheckoutScan {
                git_timeout: timeout,
                ..GitCheckoutScan::UNLIMITED
            }
        )?,
        CheckoutCleanliness::Clean
    ))
}
