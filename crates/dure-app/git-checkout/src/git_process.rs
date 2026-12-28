use super::ignored_files::{GitCheckoutIgnoredFiles, is_regenerable_ignored_entry};
use super::{GitCheckoutInstanceError, MAX_GIT_OUTPUT_BYTES};
use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction, run};
use std::ffi::{OsStr, OsString};
use std::path::Path;
#[cfg(test)]
use std::process::Command;
use std::process::Output;
use std::time::Duration;

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(20);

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
    std::env::vars_os().filter(|(key, _)| !key.to_string_lossy().starts_with("GIT_"))
}

#[cfg(test)]
pub(super) fn scrub_git_environment(command: &mut Command) {
    command.env_clear().envs(git_environment());
}

fn git_command(repository: &Path) -> CommandSpec {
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
    checkout_cleanliness_with_timeout(path, instance_token, GIT_TIMEOUT)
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

pub(super) fn checkout_cleanliness_with_timeout(
    path: &Path,
    instance_token: &str,
    timeout: Duration,
) -> Result<CheckoutCleanliness, GitCheckoutInstanceError> {
    let args = [
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignored=matching",
        "-z",
    ];
    match run_status(path, &args, timeout, MAX_GIT_OUTPUT_BYTES) {
        Err(CommandFailure::OutputLimit) => {
            let dirty_args = ["status", "--porcelain=v1", "--untracked-files=all", "-z"];
            match run_status(path, &dirty_args, timeout, 0) {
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
            let status = classify_status_output(path, instance_token, &output.stdout);
            if status != CheckoutCleanliness::Dirty && has_merge_autostash(path, timeout)? {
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

// A merge can leave status clean while the worktree's private ref holds
// local edits that Git will restore on commit or abort.
fn has_merge_autostash(path: &Path, timeout: Duration) -> Result<bool, GitCheckoutInstanceError> {
    let args = [
        "rev-parse",
        "--symbolic-full-name",
        "--verify",
        "--quiet",
        "MERGE_AUTOSTASH",
    ];
    let output = capture_git_output(path, &args, None, timeout)?;
    match output.status.code() {
        // A branch or tag of the same name alone resolves under refs/.
        // An ambiguous answer still keeps the checkout.
        Some(0) => Ok(!output.stdout.starts_with(b"refs/")),
        Some(1) => Ok(false),
        _ => Err(GitCheckoutInstanceError::new(
            "worktree_git_failed",
            "git could not check for a merge autostash",
        )),
    }
}

fn classify_status_output(
    checkout: &Path,
    instance_token: &str,
    stdout: &[u8],
) -> CheckoutCleanliness {
    let mut kept = Vec::new();
    for record in stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(raw_path) = record.strip_prefix(b"!! ") else {
            return CheckoutCleanliness::Dirty;
        };
        let regenerable = std::str::from_utf8(raw_path)
            .is_ok_and(|path| is_regenerable_ignored_entry(checkout, path));
        if !regenerable {
            kept.push(raw_path.to_vec());
        }
    }
    match GitCheckoutIgnoredFiles::from_raw_entries(instance_token, kept) {
        Some(ignored) => CheckoutCleanliness::IgnoredFiles(ignored),
        None => CheckoutCleanliness::Clean,
    }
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
        checkout_cleanliness_with_timeout(path, "", timeout)?,
        CheckoutCleanliness::Clean
    ))
}
