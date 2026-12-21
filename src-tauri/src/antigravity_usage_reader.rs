//! Antigravity's reader for the app's account usage check (#1925).
//!
//! Each Dure account's quota comes from `agy usage --json`, run on the
//! account's folder through `dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1`, as
//! every other agy process Dure starts on an account is. Only Dure accounts
//! are read. The person's own agy login is in their keychain, which Dure
//! never has agy use, so unlike Claude's and Codex's it gets no usage line.
//! The schedule, the account catalog and the owner-only cache are the
//! shared check's (`dure_provider_profile::usage_check::collector`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{provider_credential_environment_policy_v1, ANTIGRAVITY_ACCOUNT_INVOCATION_V1};
use dure_provider_profile::usage_check::collector::{AccountUsageReader, UsageAccount};
use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction};
use hmux_client::TerminalEnvironment;
use serde_json::Value;

use crate::provider_preflight::ResolvedLoginCommandEnvironment;
use crate::usage::{AntigravityUsageBucket, AntigravityUsageReading};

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

pub(crate) struct AntigravityUsage;

impl AccountUsageReader for AntigravityUsage {
    const PROVIDER: &'static str = "antigravity";
    const CACHE_FILE_NAME: &'static str =
        dure_provider_profile::login_usage::ANTIGRAVITY_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "antigravity_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "antigravity_usage_credential_unavailable";
    const READS_DEFAULT_LOGIN: bool = false;
    type Reading = AntigravityUsageReading;
    type Context = ResolvedLoginCommandEnvironment;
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
        let home = home.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || {
            crate::provider_preflight::resolve_login_command_environment(
                "agy",
                &home,
                TerminalEnvironment::default(),
            )
        })
        .await
        .map_err(|_| "antigravity_usage_environment_failed")?
        .map_err(|_| "antigravity_usage_agy_unavailable")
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
        resolved: &'a Self::Context,
        home: &'a Path,
        _account: &'a UsageAccount,
        account: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        let (resolved, home, account) =
            (resolved.clone(), home.to_path_buf(), account.to_path_buf());
        tauri::async_runtime::spawn_blocking(move || read_account(&resolved, &home, &account))
            .await
            .map_err(|_| "antigravity_usage_read_failed")?
    }
}

#[cfg(unix)]
fn read_account(
    resolved: &ResolvedLoginCommandEnvironment,
    home: &Path,
    account: &Path,
) -> Result<AntigravityUsageReading, &'static str> {
    use dure_app::ProviderAccountLoginRefusalV1 as Refusal;
    let invocation = &ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
    // The same check a launch on the account makes: a login another user
    // could read is refused, never used.
    invocation
        .require_private_login(account)
        .map_err(|refusal| match refusal {
            Refusal::Exposed => "antigravity_usage_login_exposed",
            Refusal::Untrusted => "antigravity_usage_login_untrusted",
            Refusal::Unreadable => "antigravity_usage_login_unreadable",
        })?;
    if !invocation
        .holds_login(account)
        .map_err(|_| "antigravity_usage_login_unreadable")?
    {
        return Err(dure_provider_profile::login_usage::ANTIGRAVITY_NOT_SIGNED_IN);
    }
    let workspace = usage_workspace(account)?;
    // The run owns agy's process group: agy's exit, the deadline or too much
    // output ends everything agy started.
    let output = hebbian_bounded_process::run(
        &account_usage_command(resolved, home, account, &workspace),
        READ_TIMEOUT,
        MAX_OUTPUT_BYTES,
    )
    .map_err(|failure| match failure {
        CommandFailure::Timeout(_) => "antigravity_usage_timeout",
        CommandFailure::OutputLimit => "antigravity_usage_output_too_large",
        CommandFailure::Spawn | CommandFailure::ProgramNotFound => "antigravity_usage_spawn_failed",
        _ => "antigravity_usage_read_failed",
    })?;
    if !output.status.success() {
        return Err("antigravity_usage_unavailable");
    }
    parse_usage(&output.stdout).map_err(|unrecognized| {
        // Names what was missing, never a value agy printed.
        eprintln!("antigravity usage: agy's answer had an unrecognized shape: {unrecognized}");
        UNRECOGNIZED
    })
}

/// The account's own folder that agy runs in for its usage, made private to
/// its owner the first time. Anything else at that name is refused.
#[cfg(unix)]
fn usage_workspace(account: &Path) -> Result<PathBuf, &'static str> {
    use std::os::unix::fs::DirBuilderExt;
    let workspace = account.join(USAGE_WORKSPACE);
    match std::fs::DirBuilder::new().mode(0o700).create(&workspace) {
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

/// Antigravity accounts are POSIX-only: on Windows agy keeps the person's
/// own login, which is never read.
#[cfg(not(unix))]
fn read_account(
    _resolved: &ResolvedLoginCommandEnvironment,
    _home: &Path,
    _account: &Path,
) -> Result<AntigravityUsageReading, &'static str> {
    Err("antigravity_usage_platform_unsupported")
}

/// `agy usage --json` on `account`, with the environment a launch on it
/// gets: the person's PATH and settings, none of the variables that would
/// sign agy in some other way, and the account invocation's flag and
/// variables.
fn account_usage_command(
    resolved: &ResolvedLoginCommandEnvironment,
    home: &Path,
    account: &Path,
    workspace: &Path,
) -> CommandSpec {
    let invocation = &ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
    let removals = provider_credential_environment_policy_v1(invocation.provider())
        .map_or(&[][..], |policy| policy.selected_environment_removals());
    let mut command = CommandSpec::new(&resolved.executable);
    command.clear_env();
    for (key, value) in &resolved.environment {
        if !removals.contains(&key.as_str()) {
            command.env(key, value);
        }
    }
    command.env("HOME", home);
    for (key, value) in invocation.environment() {
        command.env(key, value);
    }
    command
        .args(invocation.arguments(account))
        .args(invocation.usage_arguments())
        .current_dir(workspace)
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
pub(crate) fn parse_usage(stdout: &[u8]) -> Result<AntigravityUsageReading, &'static str> {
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
mod tests {
    use super::*;

    /// The shape of `agy usage --json` (agy 1.5.30), with made-up values:
    /// the fixture keeps field names and types only.
    fn answer() -> Value {
        serde_json::json!({
            "conversation_id": "conversation",
            "status": "SUCCESS",
            "response": "text",
            "duration_seconds": 1.5,
            "num_turns": 0,
            "usage": {"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0,
                      "cache_read_tokens": 0, "total_tokens": 0},
            "command": {"name": "usage", "data": {
                "description": "text",
                "groups": [
                    {"name": "Gemini Models", "description": "text", "buckets": [
                        {"id": "gemini-weekly", "name": "Weekly", "description": "text",
                         "window": "weekly", "remaining_fraction": 0.75,
                         "reset_time": "2026-12-20T00:00:00Z"},
                        {"id": "gemini-5h", "name": "5 hours", "window": "5h",
                         "remaining_fraction": 1, "reset_time": "2026-12-15T10:00:00Z"}]},
                    {"name": "Claude and GPT models", "description": "text", "buckets": [
                        {"id": "3p-weekly", "name": "Weekly", "window": "weekly",
                         "remaining_fraction": 0},
                        {"id": "3p-5h", "name": "5 hours", "window": "5h",
                         "remaining_fraction": 0.5}]}]}}
        })
    }

    fn parse(value: &Value) -> Result<AntigravityUsageReading, &'static str> {
        parse_usage(&serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn each_quota_is_kept_with_its_group_window_use_and_reset() {
        let reading = parse(&answer()).unwrap();
        let summary = reading
            .buckets
            .iter()
            .map(|bucket| {
                (
                    bucket.id.as_str(),
                    bucket.group.as_str(),
                    bucket.window.as_str(),
                    bucket.used_percent,
                    bucket.resets_at,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                (
                    "gemini-weekly",
                    "Gemini Models",
                    "weekly",
                    25.0,
                    Some(1_797_724_800)
                ),
                ("gemini-5h", "Gemini Models", "5h", 0.0, Some(1_797_328_800)),
                ("3p-weekly", "Claude and GPT models", "weekly", 100.0, None),
                ("3p-5h", "Claude and GPT models", "5h", 50.0, None),
            ]
        );
    }

    #[test]
    fn any_other_shape_is_refused_without_a_guess() {
        let mut cases: Vec<(&str, Value)> = Vec::new();
        let mut failed = answer();
        failed["status"] = "ERROR".into();
        cases.push(("status", failed));
        let mut other = answer();
        other["command"]["name"] = "models".into();
        cases.push(("command", other));
        let mut no_groups = answer();
        no_groups["command"]["data"] = serde_json::json!({"description": "text"});
        cases.push(("groups", no_groups));
        let mut empty = answer();
        empty["command"]["data"]["groups"] = serde_json::json!([]);
        cases.push(("empty", empty));
        for fraction in [
            serde_json::json!(1.5),
            serde_json::json!(-0.1),
            serde_json::json!("0.5"),
        ] {
            let mut wrong = answer();
            wrong["command"]["data"]["groups"][0]["buckets"][0]["remaining_fraction"] = fraction;
            cases.push(("fraction", wrong));
        }
        let mut reset = answer();
        reset["command"]["data"]["groups"][0]["buckets"][0]["reset_time"] = "tomorrow".into();
        cases.push(("reset", reset));
        let mut unnamed = answer();
        unnamed["command"]["data"]["groups"][1]["buckets"][0]
            .as_object_mut()
            .unwrap()
            .remove("id");
        cases.push(("id", unnamed));
        for (case, value) in cases {
            assert!(parse(&value).is_err(), "{case} was accepted");
        }
        assert!(parse_usage(b"Usage: agy usage [flags]").is_err());
    }

    #[test]
    fn a_reading_never_holds_more_quotas_than_dure_keeps() {
        let mut many = answer();
        let bucket = many["command"]["data"]["groups"][0]["buckets"][0].clone();
        many["command"]["data"]["groups"][0]["buckets"] =
            Value::Array(vec![bucket; MAX_BUCKETS + 1]);
        assert!(parse(&many).is_err());
    }

    fn resolved() -> ResolvedLoginCommandEnvironment {
        ResolvedLoginCommandEnvironment {
            // Never started: each test below stops before agy would run.
            executable: PathBuf::from("/nonexistent/agy"),
            environment: [
                ("PATH", "/fixture/bin"),
                ("GEMINI_API_KEY", "ambient"),
                ("GOOGLE_APPLICATION_CREDENTIALS", "/ambient.json"),
                ("AGY_ADC_AUTH", "1"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
        }
    }

    #[test]
    fn agy_reads_the_account_s_folder_and_none_of_the_other_logins() {
        let account = Path::new("/home/a/.dure/accounts/antigravity-work");
        let command = account_usage_command(
            &resolved(),
            Path::new("/home/a"),
            account,
            &account.join(USAGE_WORKSPACE),
        );
        let arguments = command
            .arguments()
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            arguments,
            [
                "--gemini_dir",
                "/home/a/.dure/accounts/antigravity-work/.gemini",
                "usage",
                "--json"
            ]
        );
        assert_eq!(
            command.current_directory(),
            Some(Path::new(
                "/home/a/.dure/accounts/antigravity-work/.dure-usage"
            ))
        );
        assert!(command.clears_environment());
        let environment = command
            .environment()
            .iter()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            environment.get("PATH").map(String::as_str),
            Some("/fixture/bin")
        );
        assert_eq!(environment.get("HOME").map(String::as_str), Some("/home/a"));
        assert_eq!(
            environment
                .get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                .map(String::as_str),
            Some("1")
        );
        for variable in [
            "GEMINI_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "AGY_ADC_AUTH",
        ] {
            assert!(
                !environment.contains_key(variable),
                "{variable} reached agy"
            );
        }
    }

    /// agy never starts on an account whose login another user could read,
    /// nor on one without a login: each check stops before the run, which
    /// would have failed to start the missing program.
    #[cfg(unix)]
    #[test]
    fn agy_never_runs_on_an_exposed_login_or_on_none() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join("antigravity-work");
        let login = account.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        for directory in [&account, &account.join(".gemini"), &login] {
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(
            read_account(&resolved(), home.path(), &account),
            Err("antigravity_usage_not_signed_in")
        );
        let token = login.join("antigravity-oauth-token-unified");
        let session = login.join("antigravity-oauth-token-unified-session");
        std::fs::write(&token, b"fixture").unwrap();
        std::fs::write(&session, b"").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_account(&resolved(), home.path(), &account),
            Err("antigravity_usage_login_exposed")
        );
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_account(&resolved(), home.path(), &account),
            Err("antigravity_usage_spawn_failed")
        );
        let workspace = std::fs::metadata(account.join(USAGE_WORKSPACE)).unwrap();
        assert_eq!(workspace.permissions().mode() & 0o777, 0o700);
    }
}
