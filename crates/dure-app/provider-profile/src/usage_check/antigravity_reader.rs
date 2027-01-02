//! Antigravity's reader for the account usage check (#1925), for every host
//! that runs the check: the desktop app, and a backend with logins of its own
//! (#3202).
//!
//! Each Dure account's quota comes from `agy usage --json`, run on the
//! account's folder through `dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1`, as
//! every other agy process Dure starts on an account is. Only Dure accounts
//! are read. The person's own agy login is in their keychain, which Dure
//! never has agy use, so unlike Claude's and Codex's it gets no usage line.
//! The schedule, the account catalog and the owner-only cache are the
//! shared check's (`collector`).
//!
//! What differs between hosts is behind [`AntigravityUsageHost`]: how it
//! finds `agy` as its launches would, and where it notes an answer the
//! reader does not know.

use std::ffi::OsString;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{ANTIGRAVITY_ACCOUNT_INVOCATION_V1, provider_credential_environment_policy_v1};
use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction};
use serde_json::Value;

use super::collector::{AccountUsageReader, UsageAccount};
use super::launch::{LaunchCommand, LaunchError, Launches};
use super::{AntigravityUsageBucket, AntigravityUsageReading};

const PROVIDER: &str = "antigravity";
/// The program the reader runs.
const PROGRAM: &str = "agy";
/// agy asks its service for the quota, so a read waits on the network.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// More than agy reports today (two groups of two quotas), with room to
/// grow, and small enough that the cache stays small.
const MAX_BUCKETS: usize = 32;
const MAX_TEXT_CHARS: usize = 128;
const UNRECOGNIZED: &str = "antigravity_usage_unrecognized";
/// The folder in the account that agy runs in for its usage, so whatever agy
/// keeps for the folder it starts in stays in one place per account.
const USAGE_WORKSPACE: &str = ".dure-usage";

/// What the Antigravity reader needs from the host that runs the check.
pub trait AntigravityUsageHost: Send + Sync + 'static {
    /// How the host finds `agy` as its launches would.
    type Launch: Launches;

    /// agy answered in a shape the reader does not know. `what` names what
    /// did not match, never a value agy printed.
    fn unrecognized_answer(what: &'static str);
}

/// Antigravity's usage reader on the host `H`.
pub struct AntigravityUsage<H>(PhantomData<fn() -> H>);

impl<H: AntigravityUsageHost> AccountUsageReader for AntigravityUsage<H> {
    const PROVIDER: &'static str = PROVIDER;
    const CACHE_FILE_NAME: &'static str = crate::login_usage::ANTIGRAVITY_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "antigravity_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "antigravity_usage_credential_unavailable";
    const READS_DEFAULT_LOGIN: bool = false;
    type Reading = AntigravityUsageReading;
    type Context = LaunchCommand;
    /// Which login files the account holds, by name: a sign-in or sign-out
    /// changes them. Their times are left out, since agy may rewrite its
    /// session as it reads the usage, which would discard every reading.
    type Login = Option<Vec<OsString>>;
    type Renewal = ();

    /// Never read: see `READS_DEFAULT_LOGIN`.
    fn default_directory(home: &Path) -> PathBuf {
        home.join(".gemini")
    }

    async fn prepare(home: &Path) -> Result<Self::Context, &'static str> {
        H::Launch::launch_command(PROGRAM, home)
            .await
            .map_err(|error| match error {
                LaunchError::Unavailable => "antigravity_usage_agy_unavailable",
                LaunchError::Failed => "antigravity_usage_environment_failed",
            })
    }

    fn comparable(login: &Self::Login, reading: &Self::Reading, at: u64) -> super::UsageComparison {
        if login.as_ref().is_some_and(|files| files.len() == 1) {
            super::UsageComparison::antigravity(reading, at)
        } else {
            super::UsageComparison::default()
        }
    }

    async fn login<'a>(_account: &'a UsageAccount, account: &'a Path) -> Self::Login {
        ANTIGRAVITY_ACCOUNT_INVOCATION_V1
            .login_files(account)
            .ok()
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| file.file_name())
                    .map(Into::into)
                    .collect()
            })
    }

    async fn read<'a>(
        command: &'a Self::Context,
        home: &'a Path,
        _account: &'a UsageAccount,
        account: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        let (command, home, account) = (command.clone(), home.to_path_buf(), account.to_path_buf());
        tokio::task::spawn_blocking(move || read_account(&command, &home, &account))
            .await
            .map_err(|_| "antigravity_usage_read_failed")?
            .map_err(|failure| match failure {
                ReadFailure::Refused(code) => code,
                ReadFailure::Unrecognized(what) => {
                    H::unrecognized_answer(what);
                    UNRECOGNIZED
                }
            })
    }
}

/// Why an account's read failed: a code to keep, or an answer whose shape
/// the reader does not know, named by what did not match.
#[derive(Debug, PartialEq)]
enum ReadFailure {
    Refused(&'static str),
    Unrecognized(&'static str),
}

impl From<&'static str> for ReadFailure {
    fn from(code: &'static str) -> Self {
        Self::Refused(code)
    }
}

fn read_account(
    command: &LaunchCommand,
    home: &Path,
    account: &Path,
) -> Result<AntigravityUsageReading, ReadFailure> {
    use dure_app::ProviderAccountLoginRefusalV1 as Refusal;
    let invocation = &ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
    // The same check a launch on the account makes: a login another user
    // could read is refused, never used.
    crate::platform::require_private_login(invocation, account).map_err(
        |refusal| match refusal {
            Refusal::Exposed => "antigravity_usage_login_exposed",
            Refusal::Untrusted => "antigravity_usage_login_untrusted",
            Refusal::Unreadable => "antigravity_usage_login_unreadable",
        },
    )?;
    if !invocation
        .holds_login(account)
        .map_err(|_| "antigravity_usage_login_unreadable")?
    {
        return Err(crate::login_usage::ANTIGRAVITY_NOT_SIGNED_IN.into());
    }
    let workspace = usage_workspace(account)?;
    // The run owns agy's process group: agy's exit, the deadline or too much
    // output ends everything agy started.
    let output = hebbian_bounded_process::run(
        &account_usage_command(command, home, account, &workspace),
        READ_TIMEOUT,
        MAX_OUTPUT_BYTES,
    )
    .map_err(|failure| match failure {
        CommandFailure::Timeout(_) => "antigravity_usage_timeout",
        CommandFailure::OutputLimit => "antigravity_usage_output_too_large",
        CommandFailure::Spawn | CommandFailure::ProgramNotFound | CommandFailure::Blocked => {
            "antigravity_usage_spawn_failed"
        }
        _ => "antigravity_usage_read_failed",
    })?;
    if !output.status.success() {
        return Err("antigravity_usage_unavailable".into());
    }
    parse_usage(&output.stdout).map_err(ReadFailure::Unrecognized)
}

/// The account's own folder that agy runs in for its usage, made private to
/// its owner the first time. Anything else at that name is refused.
fn usage_workspace(account: &Path) -> Result<PathBuf, &'static str> {
    let workspace = account.join(USAGE_WORKSPACE);
    match dure_private_files::create_private_directory(&workspace) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("antigravity_usage_workspace_unavailable"),
    }
    std::fs::symlink_metadata(&workspace)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .map(|_| workspace)
        .ok_or("antigravity_usage_workspace_unavailable")
}

/// `agy usage --json` on `account`, with the environment a launch on it
/// gets: the person's PATH and settings, none of the variables that would
/// sign agy in some other way, and the account invocation's flag and
/// variables.
fn account_usage_command(
    agy: &LaunchCommand,
    home: &Path,
    account: &Path,
    workspace: &Path,
) -> CommandSpec {
    let invocation = &ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
    let removals = provider_credential_environment_policy_v1(invocation.provider())
        .map_or(&[][..], |policy| policy.selected_environment_removals());
    let mut command = CommandSpec::new(dunce::simplified(&agy.executable));
    command.clear_env();
    for (key, value) in &agy.environment {
        if !removals.contains(&key.as_str()) {
            command.env(key, value);
        }
    }
    command.env("HOME", dunce::simplified(home));
    for (key, value) in invocation.environment() {
        command.env(key, value);
    }
    command
        .args(invocation.arguments(dunce::simplified(account)))
        .args(invocation.usage_arguments())
        .current_dir(dunce::simplified(workspace))
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    command
}

/// The quotas in agy's answer. Anything but the shape below is refused with
/// the path that did not match; nothing is guessed.
///
/// ```text
/// { "status": "SUCCESS",
///   "command": { "name": "usage",
///     "data": { "groups": [ { "name": …,
///       "buckets": [ { "id": …, "name": …, "window": …,
///                      "remaining_fraction": 0‥1, "reset_time"?: RFC 3339 } ] } ] } } }
/// ```
fn parse_usage(stdout: &[u8]) -> Result<AntigravityUsageReading, &'static str> {
    let document: Value = serde_json::from_slice(stdout).map_err(|_| "not one JSON document")?;
    if document.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return Err("status is not SUCCESS");
    }
    let command = document.get("command").ok_or("no command")?;
    if command.get("name").and_then(Value::as_str) != Some("usage") {
        return Err("command.name is not usage");
    }
    let groups = command
        .get("data")
        .and_then(|data| data.get("groups"))
        .and_then(Value::as_array)
        .ok_or("no command.data.groups list")?;
    let mut buckets = Vec::new();
    for group in groups {
        let group_name = text(group, "name").ok_or("a group without a name")?;
        let list = group
            .get("buckets")
            .and_then(Value::as_array)
            .ok_or("a group without a buckets list")?;
        for bucket in list {
            if buckets.len() == MAX_BUCKETS {
                return Err("more buckets than Dure keeps");
            }
            buckets.push(parse_bucket(bucket, &group_name)?);
        }
    }
    if buckets.is_empty() {
        return Err("no buckets");
    }
    Ok(AntigravityUsageReading { buckets })
}

fn parse_bucket(bucket: &Value, group: &str) -> Result<AntigravityUsageBucket, &'static str> {
    let remaining = bucket
        .get("remaining_fraction")
        .and_then(Value::as_f64)
        .filter(|remaining| (0.0..=1.0).contains(remaining))
        .ok_or("a bucket's remaining_fraction is not a number from 0 to 1")?;
    let resets_at = match bucket.get("reset_time") {
        None | Some(Value::Null) => None,
        Some(Value::String(at)) => Some(
            chrono::DateTime::parse_from_rfc3339(at)
                .ok()
                .and_then(|at| u64::try_from(at.timestamp()).ok())
                .ok_or("a bucket's reset_time is not an RFC 3339 time")?,
        ),
        Some(_) => return Err("a bucket's reset_time is not a string"),
    };
    Ok(AntigravityUsageBucket {
        id: text(bucket, "id").ok_or("a bucket without an id")?,
        name: text(bucket, "name").ok_or("a bucket without a name")?,
        group: group.to_string(),
        window: text(bucket, "window").ok_or("a bucket without a window")?,
        used_percent: (1.0 - remaining) * 100.0,
        resets_at,
    })
}

/// A short, non-empty text field.
fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty() && text.chars().count() <= MAX_TEXT_CHARS)
        .map(str::to_string)
}

#[cfg(test)]
mod tests;
