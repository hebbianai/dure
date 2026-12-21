//! Claude's reader for the app's account usage check.
//!
//! The statusLine input Claude Code gives the collector carries only the
//! 5-hour and overall weekly windows. Claude Code's `/usage` view asks the
//! account usage endpoint, which also reports each model's own weekly window.
//! This reader makes that request with the account's stored login.
//!
//! Claude Code stays the only writer of that login: an access token past its
//! expiry is a failed check that Claude Code fixes the next time the account
//! is used, never a refresh here. For an account nobody uses, the collector
//! asks Claude Code itself to renew it (`renew`), as a command that starts no
//! model turn. The token goes only into the request's bearer header; no
//! error, log or reading carries it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hmux_client::{ProviderStateEnvironment, TerminalEnvironment};
use serde_json::Value;

use dure_provider_profile::claude_login::CLAUDE_CREDENTIAL_FILE;

use crate::account_usage_collector::{AccountUsageReader, RenewalRun, UsageAccount};
use crate::login_identity::{
    claude_oauth_login, credential_file_stamp, read_claude_stored_login, StoredLoginStamp,
};
use crate::usage::{
    ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind,
};

const USAGE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
/// The API accepts a Claude login's OAuth bearer under this beta.
const OAUTH_BETA: &str = "oauth-2025-04-20";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// The request did not get a response: no network, or the service did not
/// answer in time.
const SERVICE_UNREACHABLE: &str = "claude_usage_unreachable";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// The stored access token is past its expiry.
const LOGIN_EXPIRED: &str = "claude_usage_login_expired";
/// What a renewal runs. Claude Code renews an expired access token as any
/// of its commands starts, and leaves a valid one alone. Listing plugins
/// reads local state only: no model turn, no MCP server, no session.
const RENEWAL_COMMAND: [&str; 2] = ["plugin", "list"];
/// One token request, then the listing. Generous: a renewal ended between
/// the token endpoint's answer and Claude Code storing it would lose it.
const RENEWAL_TIMEOUT: Duration = Duration::from_secs(60);
const RENEWAL_OUTPUT_BYTES: usize = 64 * 1024;
/// Keep a renewal to the login: no update check, no optional requests.
const RENEWAL_SETTINGS: [(&str, &str); 2] = [
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("DISABLE_AUTOUPDATER", "1"),
];

pub(crate) struct ClaudeUsage;

impl AccountUsageReader for ClaudeUsage {
    const PROVIDER: &'static str = "claude";
    const CACHE_FILE_NAME: &'static str = dure_provider_profile::login_usage::CLAUDE_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "claude_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = "claude_usage_credential_unavailable";
    const UNREACHABLE: &'static [&'static str] = &[SERVICE_UNREACHABLE];
    type Reading = ClaudeUsageReading;
    type Context = reqwest::Client;
    /// The stores `stored_login` reads: the credential file and, on macOS,
    /// the Keychain item.
    type Login = Vec<StoredLoginStamp>;
    type Renewal = PreparedRenewal;

    /// Without CLAUDE_CONFIG_DIR, Claude Code keeps its state in `~/.claude`.
    fn default_directory(home: &Path) -> PathBuf {
        home.join(".claude")
    }

    async fn prepare(_home: &Path) -> Result<Self::Context, &'static str> {
        // reqwest is built with `rustls-no-provider`; a second install is a
        // harmless Err.
        let _ = rustls::crypto::ring::default_provider().install_default();
        reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("dure/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "claude_usage_client_unavailable")
    }

    async fn login<'a>(account: &'a UsageAccount, directory: &'a Path) -> Self::Login {
        let scoped = account.credential_id.is_some();
        let directory = directory.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || stored_login_stamp(&directory, scoped))
            .await
            .unwrap_or_else(|_| vec![StoredLoginStamp::Unknown])
    }

    const RENEWABLE: Option<&'static str> = Some(LOGIN_EXPIRED);

    /// Whether a Claude Code process runs on this account's login now: two
    /// renewals at once could race for its refresh token.
    async fn login_in_use<'a>(
        home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> bool {
        let selected = account
            .credential_id
            .is_some()
            .then(|| directory.to_path_buf());
        let home = home.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || {
            claude_processes_use(selected.as_deref(), &home)
        })
        .await
        .unwrap_or(true)
    }

    async fn prepare_renewal<'a>(
        home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> Result<PreparedRenewal, &'static str> {
        prepare_renewal(home, account, directory).await
    }

    /// Claude Code renews the login itself, as one more Claude Code process
    /// on it; Dure never handles its tokens. A renewal that fails leaves the
    /// check failing as before.
    async fn renew<'a>(
        _client: &'a Self::Context,
        renewal: PreparedRenewal,
        directory: &'a Path,
    ) -> RenewalRun {
        run_renewal(
            &renewal.executable,
            renewal.environment,
            directory,
            RENEWAL_TIMEOUT,
        )
        .await
        .unwrap_or_else(|error| RenewalRun {
            exit_code: None,
            error: Some(error),
        })
    }

    async fn read<'a>(
        client: &'a Self::Context,
        _home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        let scoped = account.credential_id.is_some();
        let directory = directory.to_path_buf();
        let credential =
            tauri::async_runtime::spawn_blocking(move || stored_login(&directory, scoped))
                .await
                .map_err(|_| "claude_usage_credential_unreadable")??;
        let token = access_token(&credential, now_ms())?;
        drop(credential);
        let response = request_usage(client, USAGE_ENDPOINT, &token).await?;
        parse_usage(&response)
    }
}

/// The login Claude Code stored for this config directory (see
/// `read_claude_stored_login`), the Keychain item scoped by the directory for
/// an account profile.
fn stored_login(directory: &Path, scoped: bool) -> Result<Vec<u8>, &'static str> {
    #[cfg(target_os = "macos")]
    let root = keychain_root(directory, scoped)?;
    #[cfg(not(target_os = "macos"))]
    let root = {
        let _ = scoped;
        None
    };
    read_claude_stored_login(directory, root, None)
        .map_err(|_| "claude_usage_credential_unreadable")?
        .ok_or("claude_usage_not_signed_in")
}

/// The stamp of every store `stored_login` reads, without the secret.
fn stored_login_stamp(directory: &Path, scoped: bool) -> Vec<StoredLoginStamp> {
    let file = credential_file_stamp(&directory.join(CLAUDE_CREDENTIAL_FILE));
    #[cfg(target_os = "macos")]
    {
        let item = match keychain_root(directory, scoped) {
            Ok(root) => crate::login_identity::claude_keychain_item_stamp(root, None),
            Err(_) => StoredLoginStamp::Unknown,
        };
        vec![item, file]
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = scoped;
        vec![file]
    }
}

/// The config directory Claude Code names the login's Keychain item after:
/// the profile directory for an account profile, none for the default login.
#[cfg(target_os = "macos")]
fn keychain_root(directory: &Path, scoped: bool) -> Result<Option<&str>, &'static str> {
    if !scoped {
        return Ok(None);
    }
    directory
        .to_str()
        .map(Some)
        .ok_or("claude_usage_credential_unavailable")
}

/// `claude plugin list` as a launch on this account would run Claude Code:
/// the program on the login shell's PATH, with the shell's environment and
/// the account's login selected.
pub(crate) struct PreparedRenewal {
    executable: PathBuf,
    environment: BTreeMap<String, String>,
}

async fn prepare_renewal(
    home: &Path,
    account: &UsageAccount,
    directory: &Path,
) -> Result<PreparedRenewal, &'static str> {
    let shell_home = home.to_path_buf();
    let resolved = tauri::async_runtime::spawn_blocking(move || {
        crate::provider_preflight::resolve_login_command_environment(
            "claude",
            &shell_home,
            TerminalEnvironment::default(),
        )
    })
    .await
    .map_err(|_| "claude_usage_renewal_environment_failed")?
    .map_err(|error| match error {
        crate::provider_preflight::LoginCommandEnvironmentError::Unavailable(_) => {
            "claude_usage_renewal_claude_unavailable"
        }
        crate::provider_preflight::LoginCommandEnvironmentError::Failed(_) => {
            "claude_usage_renewal_environment_failed"
        }
    })?;
    let home_text = home.to_str().ok_or("claude_usage_renewal_home_invalid")?;
    let directory_text = directory
        .to_str()
        .ok_or("claude_usage_renewal_directory_invalid")?;
    let selection = dure_provider_profile::managed_provider_state_environment(
        ClaudeUsage::PROVIDER,
        home_text,
        account.credential_id.as_deref(),
        account.credential_id.as_ref().map(|_| directory_text),
    )
    .map_err(|_| "claude_usage_renewal_profile_invalid")?;
    Ok(PreparedRenewal {
        executable: resolved.executable,
        environment: renewal_environment(home, resolved.environment, &selection)?,
    })
}

/// The environment of a renewal: the shell's, with the account's login
/// selected as a managed launch selects it, and without the variables that
/// would sign Claude Code in some other way.
fn renewal_environment(
    home: &Path,
    shell: BTreeMap<String, String>,
    selection: &ProviderStateEnvironment,
) -> Result<BTreeMap<String, String>, &'static str> {
    let policy = dure_app::provider_credential_environment_policy_v1(ClaudeUsage::PROVIDER)
        .ok_or("claude_usage_renewal_profile_invalid")?;
    let mut environment: BTreeMap<String, String> = shell
        .into_iter()
        .filter(|(name, _)| {
            !selection.removals().contains(name)
                && !policy
                    .selected_environment_removals()
                    .contains(&name.as_str())
                && !policy.state_roots().contains(&name.as_str())
        })
        .collect();
    environment.extend(selection.values().clone());
    environment.insert(
        "HOME".into(),
        home.to_str()
            .ok_or("claude_usage_renewal_home_invalid")?
            .into(),
    );
    environment.extend(
        RENEWAL_SETTINGS
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into())),
    );
    Ok(environment)
}

/// Runs the renewal through the shared bounded-process owner, which ends
/// its whole process tree at the deadline. Its output is captured up to a
/// bound, so the listing never writes into a closed pipe, and not read.
async fn run_renewal(
    executable: &Path,
    environment: BTreeMap<String, String>,
    directory: &Path,
    timeout: Duration,
) -> Result<RenewalRun, &'static str> {
    let mut command = hebbian_bounded_process::CommandSpec::new(executable);
    command
        .args(RENEWAL_COMMAND)
        .current_dir(directory)
        .clear_env()
        .on_output_limit(hebbian_bounded_process::OutputLimitAction::CloseStream);
    for (name, value) in environment {
        command.env(name, value);
    }
    match hebbian_bounded_process::run_async(
        &command,
        timeout,
        RENEWAL_OUTPUT_BYTES,
        tokio::time::sleep,
    )
    .await
    {
        Ok(output) => Ok(RenewalRun {
            exit_code: output.status.code(),
            error: None,
        }),
        Err(hebbian_bounded_process::CommandFailure::Timeout(_)) => {
            Err("claude_usage_renewal_timeout")
        }
        Err(hebbian_bounded_process::CommandFailure::ProgramNotFound) => {
            Err("claude_usage_renewal_claude_unavailable")
        }
        Err(_) => Err("claude_usage_renewal_failed"),
    }
}

/// Whether a Claude Code process runs on the login `selected` names (a
/// registered account's config directory; `None` is Claude Code's default
/// login under `home`). A Claude Code process whose environment cannot be
/// read might use it.
fn claude_processes_use(selected: Option<&Path>, home: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    // Without a view of the running processes, any might use the login.
    let Ok(mut system) = System::new() else {
        return true;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_environ(UpdateKind::Always),
    );
    let own = std::process::id();
    system.processes().values().any(|process| {
        process.pid().as_u32() != own
            && is_claude_program(process.name(), process.exe(), process.cmd())
            && selects_login(process.environ(), selected, home)
    })
}

/// Whether a process runs Claude Code: its native program, named `claude`
/// or kept by version under a `claude/versions` directory (the native
/// installer's, which a resolved launch runs by that path), or the package's
/// script under a runtime.
fn is_claude_program(
    name: &std::ffi::OsStr,
    exe: Option<&Path>,
    cmd: &[std::ffi::OsString],
) -> bool {
    fn named(path: Option<&Path>, name: &str) -> bool {
        path.and_then(Path::file_name)
            .is_some_and(|file| file == name)
    }
    let claude_program = |path: &Path| {
        named(Some(path), "claude")
            || (named(path.parent(), "versions")
                && named(path.parent().and_then(Path::parent), "claude"))
            || path.to_string_lossy().contains("claude-code")
    };
    name == "claude"
        || exe.is_some_and(claude_program)
        || cmd
            .iter()
            .take(2)
            .any(|argument| claude_program(Path::new(argument)))
}

/// Whether a Claude Code process with `environment` uses the login
/// `selected` names: the config directory its state root names, or the
/// default login under `home` without one. An environment that could not be
/// read (empty) might name either.
fn selects_login(environment: &[std::ffi::OsString], selected: Option<&Path>, home: &Path) -> bool {
    if environment.is_empty() {
        return true;
    }
    let Some(policy) = dure_app::provider_credential_environment_policy_v1(ClaudeUsage::PROVIDER)
    else {
        return true;
    };
    let roots: Vec<(&str, PathBuf)> = environment
        .iter()
        .filter_map(|entry| {
            let (name, value) = entry.to_str()?.split_once('=')?;
            let name = policy.state_roots().iter().find(|root| **root == name)?;
            Some((*name, PathBuf::from(value)))
        })
        .collect();
    let same = |left: &Path, right: &Path| match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    };
    let login = selected
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ClaudeUsage::default_directory(home));
    // Claude Code reads the policy's first state root, CLAUDE_CONFIG_DIR, and
    // its default login without one; a login any state root names counts as
    // used too, since which one a program reads is its own.
    let reads = roots
        .iter()
        .find(|(name, _)| Some(name) == policy.state_roots().first())
        .map_or_else(
            || ClaudeUsage::default_directory(home),
            |(_, root)| root.clone(),
        );
    same(&reads, &login) || roots.iter().any(|(_, root)| same(root, &login))
}

/// The stored login's OAuth access token while it is still valid.
fn access_token(credential: &[u8], now_ms: u64) -> Result<String, &'static str> {
    let login = claude_oauth_login(credential)
        .map_err(|_| "claude_usage_credential_unreadable")?
        .ok_or("claude_usage_not_signed_in")?;
    if login
        .expires_at_ms
        .is_some_and(|expires_at| expires_at <= now_ms)
    {
        return Err(LOGIN_EXPIRED);
    }
    Ok(login.access_token)
}

async fn request_usage(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
) -> Result<Value, &'static str> {
    let mut response = client
        .get(endpoint)
        .bearer_auth(token)
        .header("anthropic-beta", OAUTH_BETA)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| SERVICE_UNREACHABLE)?;
    match response.status().as_u16() {
        200..=299 => {}
        401 => return Err("claude_usage_login_rejected"),
        // Claude Code reads a 403 here as the endpoint limiting requests too.
        403 | 429 => return Err("claude_usage_rate_limited"),
        _ => return Err("claude_usage_unavailable"),
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err("claude_usage_response_too_large");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| SERVICE_UNREACHABLE)? {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err("claude_usage_response_too_large");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "claude_usage_invalid_response")
}

/// Every limit window the response reports, typed, and the account's extra
/// usage. A top-level entry with a `utilization` and a `resets_at` is a
/// window; `limits` lists scoped ones, where `weekly_scoped` with a model is
/// that model's weekly window. Windows Dure does not know are kept as `Other`
/// under the response's name.
pub(crate) fn parse_usage(response: &Value) -> Result<ClaudeUsageReading, &'static str> {
    let entries = response
        .as_object()
        .ok_or("claude_usage_invalid_response")?;
    let mut windows = BTreeMap::new();
    for (name, entry) in entries {
        if matches!(name.as_str(), "limits" | "extra_usage")
            || !valid_name(name)
            || entry.get("resets_at").is_none()
        {
            continue;
        }
        let (kind, model) = match name.as_str() {
            "five_hour" => (ClaudeUsageWindowKind::FiveHour, None),
            "seven_day" => (ClaudeUsageWindowKind::Weekly, None),
            "seven_day_opus" => (ClaudeUsageWindowKind::ModelWeekly, Some("Opus")),
            "seven_day_sonnet" => (ClaudeUsageWindowKind::ModelWeekly, Some("Sonnet")),
            _ => (ClaudeUsageWindowKind::Other, None),
        };
        if let Some(window) = window(name.clone(), kind, model, entry, "utilization") {
            windows.insert(window.id.clone(), window);
        }
    }
    for entry in entries
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(scope) = entry
            .get("kind")
            .and_then(Value::as_str)
            .filter(|kind| valid_name(kind))
        else {
            continue;
        };
        let model = entry
            .pointer("/scope/model/display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty() && model.len() <= 128);
        let (id, kind) = match (scope, model) {
            ("weekly_scoped", Some(model)) => (
                format!("seven_day_{}", name_part(model)),
                ClaudeUsageWindowKind::ModelWeekly,
            ),
            (scope, Some(model)) => (
                format!("{scope}_{}", name_part(model)),
                ClaudeUsageWindowKind::Other,
            ),
            (scope, None) => (scope.to_owned(), ClaudeUsageWindowKind::Other),
        };
        if let Some(window) = window(id, kind, model, entry, "percent") {
            windows.insert(window.id.clone(), window);
        }
    }
    let mut windows: Vec<_> = windows.into_values().collect();
    windows.sort_by(|left, right| (left.kind, &left.id).cmp(&(right.kind, &right.id)));
    if windows.is_empty() {
        return Err("claude_usage_no_windows");
    }
    Ok(ClaudeUsageReading {
        windows,
        extra_usage: entries.get("extra_usage").and_then(extra_usage),
    })
}

/// `extra_usage` is `{is_enabled, utilization, ...}`: `is_enabled` is false
/// while extra usage cannot cover sends, and `utilization` is the share of
/// the billing period's spend limit used, null without a limit.
fn extra_usage(entry: &Value) -> Option<ClaudeExtraUsage> {
    Some(ClaudeExtraUsage {
        is_enabled: entry.get("is_enabled")?.as_bool()?,
        used_percent: used_percent(entry.get("utilization")),
    })
}

fn window(
    id: String,
    kind: ClaudeUsageWindowKind,
    model: Option<&str>,
    entry: &Value,
    used_field: &str,
) -> Option<ClaudeUsageWindow> {
    Some(ClaudeUsageWindow {
        id,
        kind,
        model: model.map(str::to_owned),
        used_percent: used_percent(entry.get(used_field))?,
        resets_at: reset_seconds(entry.get("resets_at")),
    })
}

/// A share used, from 0 to 100.
fn used_percent(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|used| used.is_finite())
        .map(|used| used.clamp(0.0, 100.0))
}

/// `resets_at` is an RFC 3339 time, or null when the window has not started.
fn reset_seconds(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::String(at) => chrono::DateTime::parse_from_rfc3339(at)
            .ok()
            .and_then(|at| u64::try_from(at.timestamp()).ok()),
        Value::Number(seconds) => seconds.as_u64(),
        _ => None,
    }
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// A model's display name as a window name part: `Fable 5.1` → `fable_5_1`.
fn name_part(model: &str) -> String {
    let mut part = String::new();
    for character in model.chars() {
        if character.is_ascii_alphanumeric() {
            part.push(character.to_ascii_lowercase());
        } else if !part.ends_with('_') && !part.is_empty() {
            part.push('_');
        }
    }
    part.trim_end_matches('_').to_owned()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn kinds(reading: &ClaudeUsageReading) -> Vec<(&str, ClaudeUsageWindowKind, Option<&str>)> {
        reading
            .windows
            .iter()
            .map(|window| (window.id.as_str(), window.kind, window.model.as_deref()))
            .collect()
    }

    #[test]
    fn parses_every_window_with_its_reset_and_keeps_unknown_ones_by_name() {
        let reading = parse_usage(&json!({
            "five_hour": {"utilization": 12.5, "resets_at": "2026-11-26T12:00:00.123456+00:00"},
            "seven_day": {"utilization": 40, "resets_at": "2026-11-30T00:00:00Z"},
            "seven_day_oauth_apps": null,
            "seven_day_opus": {"utilization": 0, "resets_at": null},
            "seven_day_sonnet": {"utilization": 130, "resets_at": "2026-11-30T00:00:00Z"},
            "seven_day_lantern": {"utilization": 7, "resets_at": "2026-11-29T00:00:00Z"},
            "extra_usage": {"is_enabled": true, "utilization": 50},
            "limits": [
                {"kind": "weekly_scoped", "scope": {"model": {"display_name": "Fable 5.1"}},
                    "percent": 100, "resets_at": "2026-11-28T06:00:00Z"},
                {"kind": "daily_scoped", "scope": {"model": {"display_name": "Fable"}},
                    "percent": 3, "resets_at": null},
                {"kind": "weekly_scoped", "percent": 9, "resets_at": null},
                {"kind": "Not A Name", "percent": 9, "resets_at": null},
                {"kind": "weekly_scoped", "scope": {"model": {"display_name": "Haiku"}}},
            ],
        }))
        .unwrap();
        assert_eq!(
            kinds(&reading),
            [
                ("five_hour", ClaudeUsageWindowKind::FiveHour, None),
                ("seven_day", ClaudeUsageWindowKind::Weekly, None),
                (
                    "seven_day_fable_5_1",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Fable 5.1")
                ),
                (
                    "seven_day_opus",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Opus")
                ),
                (
                    "seven_day_sonnet",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Sonnet")
                ),
                (
                    "daily_scoped_fable",
                    ClaudeUsageWindowKind::Other,
                    Some("Fable")
                ),
                ("seven_day_lantern", ClaudeUsageWindowKind::Other, None),
                ("weekly_scoped", ClaudeUsageWindowKind::Other, None),
            ]
        );
        let by_id = |id: &str| {
            reading
                .windows
                .iter()
                .find(|window| window.id == id)
                .unwrap()
        };
        assert_eq!(by_id("five_hour").used_percent, 12.5);
        assert_eq!(by_id("five_hour").resets_at, Some(1_795_694_400));
        assert_eq!(by_id("seven_day_fable_5_1").used_percent, 100.0);
        assert_eq!(by_id("seven_day_fable_5_1").resets_at, Some(1_795_845_600));
        assert_eq!(by_id("seven_day_opus").resets_at, None);
        assert_eq!(by_id("seven_day_sonnet").used_percent, 100.0);
        assert_eq!(
            reading.extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(50.0)
            })
        );

        // Unknown kinds round-trip as `other`, as an older reader sees them.
        let stored = serde_json::to_value(&reading).unwrap();
        assert_eq!(stored["windows"][2]["kind"], "modelWeekly");
        assert_eq!(stored["windows"][2]["model"], "Fable 5.1");
        let mut future = stored.clone();
        future["windows"][0]["kind"] = json!("someNewKind");
        let decoded: ClaudeUsageReading = serde_json::from_value(future).unwrap();
        assert_eq!(decoded.windows[0].kind, ClaudeUsageWindowKind::Other);
    }

    /// Extra usage rides beside the windows; it is never read as one, and a
    /// reading stored before Dure kept it decodes without it.
    #[test]
    fn keeps_the_accounts_extra_usage_beside_its_windows() {
        let extra = |entry: Value| {
            parse_usage(&json!({
                "seven_day": {"utilization": 100, "resets_at": "2026-11-30T00:00:00Z"},
                "extra_usage": entry,
            }))
            .unwrap()
        };
        let enabled = extra(json!({"is_enabled": true, "monthly_limit": 5000,
            "used_credits": 1000, "utilization": 20.0, "currency": "USD",
            "resets_at": "2026-12-01T00:00:00Z"}));
        assert_eq!(
            kinds(&enabled),
            [("seven_day", ClaudeUsageWindowKind::Weekly, None)]
        );
        assert_eq!(
            enabled.extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(20.0)
            })
        );
        // Without a spend limit nothing is used up.
        assert_eq!(
            extra(json!({"is_enabled": true, "monthly_limit": null,
                "used_credits": 700, "utilization": null}))
            .extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: None
            })
        );
        assert_eq!(
            extra(json!({"is_enabled": true, "utilization": 140})).extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(100.0)
            })
        );
        assert_eq!(
            extra(json!({"is_enabled": false, "monthly_limit": null,
                "used_credits": null, "utilization": null, "disabled_reason": "out_of_credits"}))
            .extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: false,
                used_percent: None
            })
        );
        assert_eq!(extra(Value::Null).extra_usage, None);
        assert_eq!(extra(json!({"utilization": 5})).extra_usage, None);

        let stored = serde_json::to_value(&enabled).unwrap();
        assert_eq!(
            stored["extraUsage"],
            json!({"isEnabled": true, "usedPercent": 20.0})
        );
        let without = extra(Value::Null);
        assert!(serde_json::to_value(&without)
            .unwrap()
            .get("extraUsage")
            .is_none());
        let older: ClaudeUsageReading =
            serde_json::from_value(json!({"windows": stored["windows"]})).unwrap();
        assert_eq!(older.extra_usage, None);
    }

    #[test]
    fn a_response_without_windows_is_a_failed_check() {
        assert_eq!(
            parse_usage(&json!({"five_hour": null, "limits": []})),
            Err("claude_usage_no_windows")
        );
        assert_eq!(
            parse_usage(&json!([])),
            Err("claude_usage_invalid_response")
        );
    }

    #[test]
    fn uses_only_an_unexpired_oauth_login() {
        let login = |oauth: Value| serde_json::to_vec(&json!({"claudeAiOauth": oauth})).unwrap();
        assert_eq!(
            access_token(
                &login(json!({"accessToken": "fixture-token", "expiresAt": 2_000})),
                1_000
            ),
            Ok("fixture-token".into())
        );
        assert_eq!(
            access_token(&login(json!({"accessToken": "fixture-token"})), 1_000),
            Ok("fixture-token".into())
        );
        assert_eq!(
            access_token(
                &login(json!({"accessToken": "fixture-token", "expiresAt": 1_000})),
                1_000
            ),
            Err("claude_usage_login_expired")
        );
        assert_eq!(
            access_token(&login(json!({"accessToken": ""})), 1_000),
            Err("claude_usage_not_signed_in")
        );
        assert_eq!(
            access_token(br#"{"mcpOAuth":{}}"#, 1_000),
            Err("claude_usage_not_signed_in")
        );
        assert_eq!(
            access_token(b"not json", 1_000),
            Err("claude_usage_credential_unreadable")
        );
    }

    /// A renewal runs with the account's login selected as a managed launch
    /// selects it, and with nothing that would sign Claude Code in another
    /// way: no API key or token, no other config directory.
    #[test]
    fn a_renewal_runs_with_the_accounts_login_and_no_other_sign_in() {
        let shell = BTreeMap::from(
            [
                ("PATH", "/opt/claude/bin:/usr/bin"),
                ("HOME", "/shell/home"),
                ("LANG", "en_US.UTF-8"),
                ("ANTHROPIC_API_KEY", "fixture-key"),
                ("CLAUDE_CODE_OAUTH_TOKEN", "fixture-token"),
                ("CLAUDE_CONFIG_DIR", "/elsewhere"),
                ("ANTHROPIC_CONFIG_DIR", "/elsewhere"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        let home = Path::new("/home/qa");
        let profile = "/home/qa/.dure/accounts/claude-work";
        let registered = ProviderStateEnvironment::from_mutations(
            BTreeMap::from([
                ("CLAUDE_CONFIG_DIR".to_owned(), profile.to_owned()),
                ("ANTHROPIC_CONFIG_DIR".to_owned(), profile.to_owned()),
            ]),
            Default::default(),
        )
        .unwrap();
        let environment = renewal_environment(home, shell.clone(), &registered).unwrap();
        let value =
            |environment: &BTreeMap<String, String>, name: &str| environment.get(name).cloned();
        assert_eq!(
            value(&environment, "CLAUDE_CONFIG_DIR").as_deref(),
            Some(profile)
        );
        assert_eq!(value(&environment, "HOME").as_deref(), Some("/home/qa"));
        assert_eq!(
            value(&environment, "PATH").as_deref(),
            Some("/opt/claude/bin:/usr/bin")
        );
        assert_eq!(
            value(&environment, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC").as_deref(),
            Some("1")
        );
        assert_eq!(
            value(&environment, "DISABLE_AUTOUPDATER").as_deref(),
            Some("1")
        );
        for name in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"] {
            assert_eq!(value(&environment, name), None, "{name}");
        }
        // The default login is Claude Code's own config directory.
        let default = dure_provider_profile::provider_default_state_environment("claude").unwrap();
        let environment = renewal_environment(home, shell, &default).unwrap();
        for name in [
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_CONFIG_DIR",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            assert_eq!(value(&environment, name), None, "{name}");
        }
    }

    /// The renewal is `claude plugin list` in the account's directory, with
    /// exactly the environment given, ended at its deadline.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_renewal_lists_plugins_in_the_accounts_directory_within_its_deadline() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("claude-work");
        std::fs::create_dir(&directory).unwrap();
        let script = |name: &str, body: &str| {
            let path = root.path().join(name);
            // Written and closed before it runs: Linux refuses to run a
            // file still open for writing.
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let claude = script(
            "claude",
            r#"printf '%s|%s|%s|%s' "$*" "$(pwd -P)" "$CLAUDE_CONFIG_DIR" "${ANTHROPIC_API_KEY-unset}" > ran"#,
        );
        let environment = BTreeMap::from([(
            "CLAUDE_CONFIG_DIR".to_owned(),
            directory.to_string_lossy().into_owned(),
        )]);
        assert_eq!(
            run_renewal(&claude, environment, &directory, Duration::from_secs(10)).await,
            Ok(RenewalRun {
                exit_code: Some(0),
                error: None
            })
        );
        assert_eq!(
            std::fs::read_to_string(directory.join("ran")).unwrap(),
            format!(
                "plugin list|{}|{}|unset",
                directory.canonicalize().unwrap().to_string_lossy(),
                directory.to_string_lossy()
            )
        );

        let stuck = script("stuck", "sleep 30");
        let path = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        let started = std::time::Instant::now();
        assert_eq!(
            run_renewal(&stuck, path, &directory, Duration::from_millis(200)).await,
            Err("claude_usage_renewal_timeout")
        );
        assert_eq!(
            run_renewal(
                &root.path().join("missing"),
                BTreeMap::new(),
                &directory,
                Duration::from_secs(10)
            )
            .await,
            Err("claude_usage_renewal_claude_unavailable")
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Claude Code runs as its native program or as the package's script.
    #[test]
    fn claude_code_is_known_by_its_program() {
        use std::ffi::{OsStr, OsString};
        let cmd = |arguments: &[&str]| arguments.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(is_claude_program(OsStr::new("claude"), None, &[]));
        assert!(is_claude_program(
            OsStr::new("2.1.346"),
            Some(Path::new("/opt/claude-code/2.1.346/claude")),
            &[]
        ));
        assert!(is_claude_program(
            OsStr::new("node"),
            Some(Path::new("/usr/bin/node")),
            &cmd(&[
                "node",
                "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ])
        ));
        // The native installer keeps each version under claude/versions.
        let version = Path::new("/Users/qa/.local/share/claude/versions/2.1.346");
        assert!(is_claude_program(OsStr::new("2.1.346"), Some(version), &[]));
        assert!(is_claude_program(
            OsStr::new("2.1.346"),
            None,
            &cmd(&["/Users/qa/.local/share/claude/versions/2.1.346", "plugin"])
        ));
        assert!(!is_claude_program(
            OsStr::new("2.1.346"),
            Some(Path::new(
                "/Users/qa/.local/share/hebbian-ide-cli/versions/2.1.346"
            )),
            &[]
        ));
        assert!(!is_claude_program(
            OsStr::new("zsh"),
            Some(Path::new("/bin/zsh")),
            &cmd(&["zsh", "-c", "claude"])
        ));
    }

    /// A Claude Code process uses the login its state root names, or the
    /// default login without one; one whose environment cannot be read
    /// might use any.
    #[test]
    fn a_claude_code_process_uses_the_login_its_config_directory_names() {
        use std::ffi::OsString;
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let work = home.join(".dure/accounts/claude-work");
        let other = home.join(".dure/accounts/claude-other");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let environment = |root: Option<&Path>| {
            let mut environment = vec![OsString::from("PATH=/usr/bin")];
            if let Some(root) = root {
                environment.push(format!("CLAUDE_CONFIG_DIR={}", root.display()).into());
            }
            environment
        };
        assert!(selects_login(&environment(Some(&work)), Some(&work), home));
        assert!(!selects_login(
            &environment(Some(&other)),
            Some(&work),
            home
        ));
        assert!(!selects_login(&environment(None), Some(&work), home));
        assert!(selects_login(&environment(None), None, home));
        assert!(selects_login(
            &environment(Some(&home.join(".claude"))),
            None,
            home
        ));
        assert!(!selects_login(&environment(Some(&work)), None, home));
        // A path spelled another way names the same directory.
        assert!(selects_login(
            &environment(Some(&work.join("../claude-work"))),
            Some(&work),
            home
        ));
        assert!(selects_login(&[], Some(&work), home));
        // Claude Code reads CLAUDE_CONFIG_DIR, wherever it sits; another
        // state root alone leaves it on its default login.
        let both = vec![
            OsString::from(format!("ANTHROPIC_CONFIG_DIR={}", other.display())),
            OsString::from(format!("CLAUDE_CONFIG_DIR={}", work.display())),
        ];
        assert!(selects_login(&both, Some(&work), home));
        let anthropic_only = vec![OsString::from(format!(
            "ANTHROPIC_CONFIG_DIR={}",
            other.display()
        ))];
        assert!(selects_login(&anthropic_only, None, home));
        assert!(selects_login(&anthropic_only, Some(&other), home));
        assert!(!selects_login(&anthropic_only, Some(&work), home));
    }

    /// A running Claude Code is found by its program and the config
    /// directory in its environment.
    #[cfg(unix)]
    #[test]
    fn a_running_claude_code_on_the_login_is_found() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let work = home.join(".dure/accounts/claude-work");
        let other = home.join(".dure/accounts/claude-other");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        // A program named claude that forks nothing: `sleep` under that name.
        let sleep = ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
            .unwrap();
        let claude = home.join("claude");
        std::fs::copy(sleep, &claude).unwrap();
        let mut child = std::process::Command::new(&claude)
            .arg("30")
            .env_clear()
            .env("CLAUDE_CONFIG_DIR", &work)
            .spawn()
            .unwrap();
        // A process caught while it starts reads as might-be-in-use, so
        // each answer is awaited rather than read once.
        let settles_to = |selected: &Path, expected: bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                let found = claude_processes_use(Some(selected), home);
                if found == expected || std::time::Instant::now() >= deadline {
                    return found == expected;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let found = settles_to(&work, true);
        let other_clear = settles_to(&other, false);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found);
        assert!(other_clear);
    }

    /// One local HTTP exchange: returns the request head it received.
    async fn serve_once(
        listener: tokio::net::TcpListener,
        status: &'static str,
        body: &'static str,
    ) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        while !request.windows(4).any(|end| end == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(read > 0);
            request.extend_from_slice(&buffer[..read]);
        }
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    }

    #[tokio::test]
    async fn requests_usage_with_the_login_bearer_and_types_refusals() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().build().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
        let server = tokio::spawn(serve_once(
            listener,
            "200 OK",
            r#"{"seven_day":{"utilization":5,"resets_at":null}}"#,
        ));
        let response = request_usage(&client, &endpoint, "fixture-token")
            .await
            .unwrap();
        let request = server.await.unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /api/oauth/usage http/1.1"));
        assert!(request.contains("authorization: bearer fixture-token\r\n"));
        assert!(request.contains("anthropic-beta: oauth-2025-04-20\r\n"));
        assert_eq!(response["seven_day"]["utilization"], 5);

        for (status, code) in [
            ("401 Unauthorized", "claude_usage_login_rejected"),
            ("429 Too Many Requests", "claude_usage_rate_limited"),
            ("500 Internal Server Error", "claude_usage_unavailable"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
            let server = tokio::spawn(serve_once(listener, status, "{}"));
            assert_eq!(
                request_usage(&client, &endpoint, "fixture-token").await,
                Err(code)
            );
            server.await.unwrap();
        }
    }
}
