//! Codex's reader for the account usage check, for every host that runs
//! the check: the desktop app, and a backend with logins of its own (#3202).
//!
//! Codex writes its session logs only after an account is used. This reader
//! asks the official Codex App Server for `account/rateLimits/read` in each
//! account's CODEX_HOME, so it reads an account nobody uses too, with no
//! pane or turn. The schedule, the account catalog and the owner-only cache
//! are the shared check's (`collector`).
//!
//! What differs between hosts is behind [`CodexUsageHost`]: how it finds
//! `codex` as its launches would, and the version it names itself with.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use dure_provider_adapter::program_files;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::collector::{AccountUsageReader, UsageAccount};
use super::launch::{LaunchCommand, LaunchError, Launches};
use super::{CodexRateLimitUsage, CodexUsageReading, StoredLoginStamp, credential_file_stamp};

const PROVIDER: &str = "codex";
const BOOT_TIMEOUT: Duration = Duration::from_secs(40);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_LINE_BYTES: u64 = 1024 * 1024;
const MARKETPLACE_STAGING_ABANDONED_AFTER: Duration = Duration::from_secs(60 * 60);
const MAX_MARKETPLACE_STAGING_SWEEP: usize = 256;
/// The login App Server signs in with, in the profile's CODEX_HOME.
const CODEX_AUTH_FILE: &str = "auth.json";
/// The profile holds no login. The account listing marks it signed out.
const NOT_SIGNED_IN: &str = crate::login_usage::CODEX_NOT_SIGNED_IN;
/// The profile holds a login App Server cannot use: Codex can no longer
/// refresh its token. The account listing marks it signed out too.
const LOGIN_EXPIRED: &str = crate::login_usage::CODEX_LOGIN_EXPIRED;
/// App Server could not read the limits, for no reason it named.
const UNAVAILABLE: &str = "codex_usage_unavailable";
const AMBIENT_PROVIDER_AUTH_ENVIRONMENT: [&str; 7] = [
    "OPENAI_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "CODEX_API_KEY",
    "CODEX_HOME",
    "CODEX_SQLITE_HOME",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

fn is_ambient_provider_auth_environment(key: &str) -> bool {
    AMBIENT_PROVIDER_AUTH_ENVIRONMENT
        .iter()
        .any(|name| super::launch::same_name(name, key))
}

/// What the Codex reader needs from the host that runs the check.
pub trait CodexUsageHost: Send + Sync + 'static {
    /// The version the host names itself with to App Server.
    const CLIENT_VERSION: &'static str;

    /// How the host finds `codex` as its launches would.
    type Launch: Launches;
}

/// Codex's usage reader on the host `H`.
pub struct CodexUsage<H>(PhantomData<fn() -> H>);

/// What one collection resolves once for every Codex account.
pub struct CodexUsageContext {
    command: LaunchCommand,
    sqlite_home: PathBuf,
}

impl<H: CodexUsageHost> AccountUsageReader for CodexUsage<H> {
    const PROVIDER: &'static str = PROVIDER;
    const CACHE_FILE_NAME: &'static str = crate::login_usage::CODEX_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "codex_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "codex_usage_credential_unavailable";
    /// App Server answers a read it could not make with an error this probe
    /// does not tell apart from a refusal, so no failure is known to be one.
    const UNREACHABLE: &'static [&'static str] = &[];
    type Reading = CodexUsageReading;
    type Context = CodexUsageContext;
    /// The profile's `auth.json`, which App Server signs in with.
    type Login = StoredLoginStamp;
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        home.join(".codex")
    }

    async fn prepare(home: &Path) -> Result<Self::Context, &'static str> {
        let sqlite_home = crate::resolve_codex_canonical_state_directory(&home.to_string_lossy())
            .map_err(|_| "codex_usage_canonical_state_unavailable")?;
        let command =
            H::Launch::launch_command(PROVIDER, home)
                .await
                .map_err(|error| match error {
                    LaunchError::Unavailable => "codex_usage_codex_unavailable",
                    LaunchError::Failed => "codex_usage_environment_failed",
                })?;
        Ok(CodexUsageContext {
            command,
            sqlite_home,
        })
    }

    fn comparable(login: &Self::Login, reading: &Self::Reading, at: u64) -> super::UsageComparison {
        if matches!(login, StoredLoginStamp::File { .. }) {
            super::UsageComparison::codex(reading, at)
        } else {
            super::UsageComparison::default()
        }
    }

    async fn login<'a>(_account: &'a UsageAccount, codex_home: &'a Path) -> Self::Login {
        credential_file_stamp(&codex_home.join(CODEX_AUTH_FILE))
    }

    async fn read<'a>(
        context: &'a Self::Context,
        home: &'a Path,
        account: &'a UsageAccount,
        codex_home: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        read_profile(
            &context.command,
            H::CLIENT_VERSION,
            home,
            &context.sqlite_home,
            account.credential_id.is_some(),
            codex_home,
        )
        .await
    }
}

/// Never start App Server to look for a login outside the file.
fn require_login_file(codex_home: &Path) -> Result<(), &'static str> {
    match std::fs::metadata(codex_home.join(CODEX_AUTH_FILE)) {
        Ok(meta) if meta.is_file() => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(test)]
            let system = codex_home.join("etc/codex");
            #[cfg(not(test))]
            let system = crate::sign_in::codex_system_directory();
            if crate::sign_in::codex_uses_file_store(codex_home, &system) {
                Err(NOT_SIGNED_IN)
            } else {
                Err(UNAVAILABLE)
            }
        }
        _ => Err(UNAVAILABLE),
    }
}

/// Read one profile's limits. A registered account's folder gets its links to
/// Codex's shared state first, as a launch makes them: App Server installs
/// its system skills into CODEX_HOME when it starts, and a folder without the
/// `skills` link keeps them as its own, which every launch then refuses
/// (#3866). A folder with no login gets none, as it starts nothing; one whose
/// links can't be made is not started in at all.
async fn read_profile(
    command: &LaunchCommand,
    client_version: &str,
    home: &Path,
    sqlite_home: &Path,
    registered: bool,
    codex_home: &Path,
) -> Result<CodexUsageReading, &'static str> {
    require_login_file(codex_home)?;
    let (shared_home, profile) = (home.to_path_buf(), codex_home.to_path_buf());
    let linked = tokio::task::spawn_blocking(move || {
        // Nothing is removed in a folder that others may have changed.
        let dure_home = profile.ancestors().nth(2);
        if registered
            && !dure_home.is_some_and(|dure_home| {
                crate::close_account_to_others(PROVIDER, Some(&shared_home), dure_home, &profile)
                    .is_ok()
            })
        {
            return false;
        }
        sweep_abandoned_marketplace_staging(&profile, SystemTime::now());
        !registered
            || crate::overlay_topology::link_provider_profile_shared_state(
                PROVIDER,
                &shared_home,
                &profile,
            )
            .is_ok()
    })
    .await;
    if !matches!(linked, Ok(true)) {
        return Err(UNAVAILABLE);
    }
    probe_profile(command, client_version, home, sqlite_home, codex_home).await
}

async fn probe_profile(
    command: &LaunchCommand,
    client_version: &str,
    home: &Path,
    sqlite_home: &Path,
    codex_home: &Path,
) -> Result<CodexUsageReading, &'static str> {
    require_login_file(codex_home)?;
    let path = command
        .environment
        .iter()
        .find(|(name, _)| super::launch::same_name(name, "PATH"))
        .map(|(_, path)| std::ffi::OsStr::new(path));
    let mut probe = program_files::command(dunce::simplified(&command.executable), path)
        .map_err(|_| "codex_usage_probe_spawn_failed")?;
    hebbian_bounded_process::without_console_window(&mut probe);
    let mut probe = Command::from(probe);
    probe
        // App Server is the complete probe interface. TUI execution policy
        // flags are unrelated to this protocol and have changed across Codex
        // releases, so coupling the collector to them makes upgrades fail
        // before initialize can run.
        .arg("app-server")
        // A probe lives a few seconds. With plugins on, App Server starts a
        // marketplace upgrade at launch that the probe's stop interrupts,
        // leaving its staging copy in CODEX_HOME every poll. Codex ignores an
        // unrecognized feature override, so older releases still start.
        .args(["-c", "features.plugins=false"])
        .current_dir(dunce::simplified(home))
        .env_clear()
        .envs(
            command
                .environment
                .iter()
                .filter(|(key, _)| !is_ambient_provider_auth_environment(key)),
        )
        // The selected profile's auth.json is the credential authority. A
        // login-shell token must not silently turn every profile probe into
        // the same ambient account.
        .env("HOME", dunce::simplified(home))
        .env("CODEX_HOME", dunce::simplified(codex_home))
        .env("CODEX_SQLITE_HOME", dunce::simplified(sqlite_home))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = probe
        .spawn()
        .map_err(|_| "codex_usage_probe_spawn_failed")?;
    let Some(mut stdin) = child.stdin.take() else {
        stop_probe(&mut child).await;
        return Err("codex_usage_probe_stdio_unavailable");
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        stop_probe(&mut child).await;
        return Err("codex_usage_probe_stdio_unavailable");
    };
    let mut reader = BufReader::new(stdout);

    let result = run_protocol(&mut stdin, &mut reader, client_version).await;
    drop(stdin);
    stop_probe(&mut child).await;
    result
}

async fn run_protocol(
    stdin: &mut ChildStdin,
    stdout: &mut BufReader<ChildStdout>,
    client_version: &str,
) -> Result<CodexUsageReading, &'static str> {
    write_message(
        stdin,
        serde_json::json!({
            "method": "initialize",
            "id": 1,
            "params": {
                "clientInfo": {
                    "name": "dure",
                    "title": "Dure",
                    "version": client_version,
                }
            }
        }),
    )
    .await?;
    tokio::time::timeout(BOOT_TIMEOUT, read_answer(stdout, 1))
        .await
        .map_err(|_| "codex_usage_probe_boot_timeout")??
        .ok_or(UNAVAILABLE)?;

    write_message(
        stdin,
        serde_json::json!({ "method": "initialized", "params": {} }),
    )
    .await?;
    write_message(
        stdin,
        serde_json::json!({ "method": "account/rateLimits/read", "id": 2 }),
    )
    .await?;
    let response = tokio::time::timeout(READ_TIMEOUT, read_answer(stdout, 2))
        .await
        .map_err(|_| "codex_usage_probe_read_timeout")??;
    match response {
        Some(response) => parse_rate_limits(&response),
        None => Err(failed_read(stdin, stdout).await),
    }
}

/// Why App Server answered the limits read with an error, which does not say
/// why. Its account answer, asked as a launch asks it, tells a login it can
/// no longer use from a read that failed for another reason.
async fn failed_read(stdin: &mut ChildStdin, stdout: &mut BufReader<ChildStdout>) -> &'static str {
    let signed_out = async {
        write_message(
            stdin,
            serde_json::json!({
                "method": "account/read",
                "id": 3,
                "params": { "refreshToken": false },
            }),
        )
        .await
        .ok()?;
        let answer = tokio::time::timeout(READ_TIMEOUT, read_answer(stdout, 3))
            .await
            .ok()?
            .ok()??;
        Some(dure_provider_adapter::codex_account_signed_out(
            answer.get("result")?,
        ))
    }
    .await;
    if signed_out == Some(true) {
        LOGIN_EXPIRED
    } else {
        UNAVAILABLE
    }
}

async fn write_message(
    stdin: &mut ChildStdin,
    message: serde_json::Value,
) -> Result<(), &'static str> {
    let mut encoded = serde_json::to_vec(&message).map_err(|_| "codex_usage_invalid_request")?;
    encoded.push(b'\n');
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| "codex_usage_probe_write_failed")?;
    stdin
        .flush()
        .await
        .map_err(|_| "codex_usage_probe_write_failed")
}

/// App Server's answer to one request; `None` when it answered with an error.
async fn read_answer(
    reader: &mut BufReader<ChildStdout>,
    response_id: u64,
) -> Result<Option<serde_json::Value>, &'static str> {
    loop {
        let mut line = Vec::new();
        let count = reader
            .take(MAX_RESPONSE_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| "codex_usage_probe_read_failed")?;
        if count == 0 {
            return Err("codex_usage_probe_closed");
        }
        if count as u64 > MAX_RESPONSE_LINE_BYTES {
            return Err("codex_usage_probe_response_too_large");
        }
        let message: serde_json::Value =
            serde_json::from_slice(&line).map_err(|_| "codex_usage_probe_invalid_response")?;
        if message.get("id").and_then(serde_json::Value::as_u64) != Some(response_id) {
            continue;
        }
        if message.get("error").is_some_and(|error| !error.is_null()) {
            return Ok(None);
        }
        return Ok(Some(message));
    }
}

fn parse_rate_limits(response: &serde_json::Value) -> Result<CodexUsageReading, &'static str> {
    let result = response
        .get("result")
        .and_then(serde_json::Value::as_object)
        .ok_or("codex_usage_probe_invalid_response")?;
    let mut limits = Vec::new();
    let rate_limit_resets_available = result
        .get("rateLimitResetCredits")
        .and_then(|credits| credits.get("availableCount"))
        .and_then(serde_json::Value::as_u64);
    if let Some(by_id) = result
        .get("rateLimitsByLimitId")
        .and_then(serde_json::Value::as_object)
    {
        for (id, value) in by_id {
            if let Some(limit) = parse_rate_limit(value, id) {
                limits.push(limit);
            }
        }
    }
    if let Some(value) = result.get("rateLimits").filter(|_| limits.is_empty()) {
        if let Some(limit) = parse_rate_limit(value, "codex") {
            limits.push(limit);
        }
    }
    limits.sort_by(|left, right| left.limit_id.cmp(&right.limit_id));
    if limits.is_empty() && rate_limit_resets_available.is_none() {
        return Err("codex_usage_no_rate_limits");
    }
    Ok(CodexUsageReading {
        rate_limits: limits,
        rate_limit_resets_available,
    })
}

fn parse_rate_limit(value: &serde_json::Value, fallback_id: &str) -> Option<CodexRateLimitUsage> {
    let mut limit = CodexRateLimitUsage {
        limit_id: value
            .get("limitId")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .unwrap_or(fallback_id)
            .to_string(),
        limit_name: value
            .get("limitName")
            .and_then(serde_json::Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_string),
        credits: value
            .get("credits")
            .and_then(|credits| serde_json::from_value(credits.clone()).ok()),
        ..CodexRateLimitUsage::default()
    };
    for key in ["primary", "secondary"] {
        let Some(window) = value.get(key).filter(|window| window.is_object()) else {
            continue;
        };
        let Some(used_percent) = window
            .get("usedPercent")
            .and_then(serde_json::Value::as_f64)
        else {
            continue;
        };
        let used_percent = used_percent.clamp(0.0, 100.0);
        let duration = window
            .get("windowDurationMins")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let resets_at = window.get("resetsAt").and_then(serde_json::Value::as_u64);
        if duration > 1440 || (duration == 0 && key == "secondary") {
            limit.used_percent_weekly = Some(used_percent);
            limit.weekly_resets_at = resets_at;
        } else {
            limit.used_percent = Some(used_percent);
            limit.resets_at = resets_at;
        }
    }
    (limit.used_percent.is_some() || limit.used_percent_weekly.is_some() || limit.credits.is_some())
        .then_some(limit)
}

/// Probes before `features.plugins=false` stopped App Server during its
/// marketplace upgrade and left one staging clone per poll in CODEX_HOME.
/// Codex removes a copy it finishes with, so a copy untouched for an hour is
/// abandoned. Each poll removes a bounded batch and never follows a link out
/// of the profile's CODEX_HOME.
fn sweep_abandoned_marketplace_staging(codex_home: &Path, now: SystemTime) -> usize {
    let mut staging = codex_home.to_path_buf();
    for component in [".tmp", "marketplaces", ".staging"] {
        staging.push(component);
        if !std::fs::symlink_metadata(&staging).is_ok_and(|metadata| metadata.is_dir()) {
            return 0;
        }
    }
    let Ok(entries) = std::fs::read_dir(&staging) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if removed == MAX_MARKETPLACE_STAGING_SWEEP {
            break;
        }
        let path = entry.path();
        let upgrade_copy = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("marketplace-upgrade-"));
        let abandoned = std::fs::symlink_metadata(&path).is_ok_and(|metadata| {
            metadata.is_dir()
                && metadata
                    .modified()
                    .ok()
                    .and_then(|modified| now.duration_since(modified).ok())
                    .is_some_and(|age| age >= MARKETPLACE_STAGING_ABANDONED_AFTER)
        });
        if upgrade_copy && abandoned && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

async fn stop_probe(child: &mut Child) {
    #[cfg(windows)]
    let _ = child.start_kill();
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: the pid is the exact child this reader just spawned and
        // still owns.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
    if tokio::time::timeout(DRAIN_TIMEOUT, child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests;
