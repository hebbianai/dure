//! Claude's reader for the account usage check, for every host that runs
//! the check: the desktop app, and a backend with logins of its own (#3202).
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
//!
//! What differs between hosts is behind [`ClaudeUsageHost`]: its HTTPS
//! client, where it finds the stored login, how it sees the running
//! programs, and how it finds `claude` as a launch would
//! ([`Launches`]).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use hebbian_process_sampler::RunningProgram;
use hmux_runtime_contract::ProviderStateEnvironment;

use super::ClaudeUsageReading;
use super::StoredLoginStamp;
use super::StoredLoginUnreadable;
use super::claude::{self as claude_check, LOGIN_EXPIRED, SERVICE_UNREACHABLE, UsageHttp};
use super::collector::{AccountUsageReader, RenewalRun, UsageAccount};
use super::launch::{LaunchError, Launches};

/// How long the usage request may take, as each host's client sets it.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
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
const PROVIDER: &str = "claude";
const CREDENTIAL_UNAVAILABLE: &str = "claude_usage_credential_unavailable";

/// What the Claude reader needs from the host that runs the check.
pub trait ClaudeUsageHost: Send + Sync + 'static {
    /// The host's HTTPS client for the usage request, which times out after
    /// [`REQUEST_TIMEOUT`] and follows no redirect.
    type Http: UsageHttp;

    /// The client, or `None` when it cannot be built.
    fn client() -> Option<Self::Http>;

    /// The stamp of every store the account's login is read from, without
    /// the secret. `scoped` is false for the person's default login.
    fn login_stamp<'a>(
        directory: &'a Path,
        scoped: bool,
    ) -> impl Future<Output = Vec<StoredLoginStamp>> + Send + 'a;

    /// The account's stored login: `Ok(None)` when its store holds none.
    fn stored_login<'a>(
        directory: &'a Path,
        scoped: bool,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, LoginStoreError>> + Send + 'a;

    /// The programs running now, or `None` when they cannot be seen.
    fn running_programs() -> impl Future<Output = Option<Vec<RunningProgram>>> + Send;

    /// How the host finds `claude` as its launches would, for a renewal.
    type Launch: Launches;
}

/// Why the host could not give an account's stored login.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoginStoreError {
    /// The store holds a login that could not be read.
    Unreadable,
    /// The account's store could not be named, as a Keychain item named after
    /// a directory whose path is not text.
    Unnamed,
}

/// Claude's usage reader on the host `H`.
pub struct ClaudeUsage<H>(PhantomData<fn() -> H>);

impl<H: ClaudeUsageHost> AccountUsageReader for ClaudeUsage<H> {
    const PROVIDER: &'static str = PROVIDER;
    const CACHE_FILE_NAME: &'static str = crate::login_usage::CLAUDE_USAGE_CHECK;
    const HOME_UNAVAILABLE: &'static str = "claude_usage_home_unavailable";
    const CREDENTIAL_UNAVAILABLE: &'static str = CREDENTIAL_UNAVAILABLE;
    const UNREACHABLE: &'static [&'static str] = &[SERVICE_UNREACHABLE];
    type Reading = ClaudeUsageReading;
    type Context = H::Http;
    /// The stores the login is read from: the credential file and, where
    /// the host reads one, the Keychain item.
    type Login = Vec<StoredLoginStamp>;
    type Renewal = PreparedRenewal;

    fn default_directory(home: &Path) -> PathBuf {
        default_login(home)
    }

    async fn prepare(_home: &Path) -> Result<H::Http, &'static str> {
        H::client().ok_or("claude_usage_client_unavailable")
    }

    fn comparable(login: &Self::Login, reading: &Self::Reading, at: u64) -> super::UsageComparison {
        if login
            .iter()
            .any(|stamp| !matches!(stamp, StoredLoginStamp::Absent | StoredLoginStamp::Unknown))
            && !login.contains(&StoredLoginStamp::Unknown)
        {
            super::UsageComparison::claude(reading, at)
        } else {
            super::UsageComparison::default()
        }
    }

    async fn login<'a>(account: &'a UsageAccount, directory: &'a Path) -> Self::Login {
        H::login_stamp(directory, account.credential_id.is_some()).await
    }

    const RENEWABLE: Option<&'static str> = Some(LOGIN_EXPIRED);

    /// Whether a Claude Code process runs on this account's login now: two
    /// renewals at once could race for its refresh token.
    async fn login_in_use<'a>(
        home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> bool {
        let selected = account.credential_id.as_ref().map(|_| directory);
        let programs = H::running_programs().await;
        claude_uses_login(programs.as_deref(), selected, home)
    }

    async fn prepare_renewal<'a>(
        home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> Result<PreparedRenewal, &'static str> {
        let command =
            H::Launch::launch_command(PROVIDER, home)
                .await
                .map_err(|error| match error {
                    LaunchError::Unavailable => "claude_usage_renewal_claude_unavailable",
                    LaunchError::Failed => "claude_usage_renewal_environment_failed",
                })?;
        let home_text = home.to_str().ok_or("claude_usage_renewal_home_invalid")?;
        let directory_text = directory
            .to_str()
            .ok_or("claude_usage_renewal_directory_invalid")?;
        let selection = crate::managed_provider_state_environment(
            PROVIDER,
            home_text,
            account.credential_id.as_deref(),
            account.credential_id.as_ref().map(|_| directory_text),
        )
        .map_err(|_| "claude_usage_renewal_profile_invalid")?;
        Ok(PreparedRenewal {
            executable: command.executable,
            environment: renewal_environment(home, command.environment, &selection)?,
        })
    }

    /// Claude Code renews the login itself, as one more Claude Code process
    /// on it; Dure never handles its tokens. A renewal that fails leaves the
    /// check failing as before.
    async fn renew<'a>(
        _client: &'a H::Http,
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
        client: &'a H::Http,
        _home: &'a Path,
        account: &'a UsageAccount,
        directory: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        let stored = match H::stored_login(directory, account.credential_id.is_some()).await {
            Ok(login) => Ok(login),
            Err(LoginStoreError::Unreadable) => Err(StoredLoginUnreadable),
            Err(LoginStoreError::Unnamed) => return Err(CREDENTIAL_UNAVAILABLE),
        };
        claude_check::read_usage(client, stored, now_ms()).await
    }
}

/// Without CLAUDE_CONFIG_DIR, Claude Code keeps its state in `~/.claude`.
fn default_login(home: &Path) -> PathBuf {
    home.join(".claude")
}

/// `claude plugin list` as a launch on this account would run Claude Code:
/// the program on the login shell's PATH, with the shell's environment and
/// the account's login selected.
pub struct PreparedRenewal {
    executable: PathBuf,
    environment: BTreeMap<String, String>,
}

/// The environment of a renewal: the shell's, with the account's login
/// selected as a managed launch selects it, and without the variables that
/// would sign Claude Code in some other way.
fn renewal_environment(
    home: &Path,
    shell: BTreeMap<String, String>,
    selection: &ProviderStateEnvironment,
) -> Result<BTreeMap<String, String>, &'static str> {
    let policy = dure_app::provider_credential_environment_policy_v1(PROVIDER)
        .ok_or("claude_usage_renewal_profile_invalid")?;
    let mut environment: BTreeMap<String, String> = shell
        .into_iter()
        .filter(|(name, _)| {
            !selection
                .removals()
                .iter()
                .any(|key| super::launch::same_name(key, name))
                && !policy
                    .selected_environment_removals()
                    .iter()
                    .any(|key| super::launch::same_name(key, name))
                && !policy
                    .state_roots()
                    .iter()
                    .any(|key| super::launch::same_name(key, name))
        })
        .collect();
    environment.extend(selection.values().iter().map(|(key, value)| {
        (
            key.clone(),
            dunce::simplified(Path::new(value))
                .to_string_lossy()
                .into_owned(),
        )
    }));
    environment.insert(
        "HOME".into(),
        dunce::simplified(home)
            .to_str()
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
    let mut command = hebbian_bounded_process::CommandSpec::new(dunce::simplified(executable));
    command
        .args(RENEWAL_COMMAND)
        .current_dir(dunce::simplified(directory))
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

/// Whether a Claude Code process other than this one runs on the login
/// `selected` names (a registered account's config directory; `None` is
/// Claude Code's default login under `home`). Without a view of the running
/// programs, or of a Claude Code process's environment, any might use it.
pub fn claude_uses_login(
    programs: Option<&[RunningProgram]>,
    selected: Option<&Path>,
    home: &Path,
) -> bool {
    let Some(programs) = programs else {
        return true;
    };
    let own = std::process::id();
    programs.iter().any(|program| {
        program.pid != own
            && is_claude_program(
                &program.name,
                program.executable.as_deref(),
                &program.arguments,
            )
            && selects_login(&program.environment, selected, home)
    })
}

/// Whether a process runs Claude Code: its native program, named `claude`
/// (`claude.exe` in its npm package, on every system) or kept by version under a `claude/versions` directory (the native
/// installer's, which a resolved launch runs by that path), or the package's
/// script under a runtime.
pub fn is_claude_program(name: &OsStr, exe: Option<&Path>, cmd: &[OsString]) -> bool {
    fn named(path: Option<&Path>, name: &str) -> bool {
        path.and_then(Path::file_name).is_some_and(|file| {
            file == name || (cfg!(windows) && file.eq_ignore_ascii_case(OsStr::new(name)))
        })
    }
    let claude_program = |path: &Path| {
        named(Some(path), "claude")
            || named(Some(path), "claude.exe")
            || (named(path.parent(), "versions")
                && named(path.parent().and_then(Path::parent), "claude"))
            || path.to_string_lossy().contains("claude-code")
    };
    name == "claude"
        || (cfg!(windows) && name.eq_ignore_ascii_case(OsStr::new("claude.exe")))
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
fn selects_login(environment: &[OsString], selected: Option<&Path>, home: &Path) -> bool {
    if environment.is_empty() {
        return true;
    }
    let Some(policy) = dure_app::provider_credential_environment_policy_v1(PROVIDER) else {
        return true;
    };
    let default_directory = || default_login(home);
    let roots: Vec<(&str, PathBuf)> = environment
        .iter()
        .filter_map(|entry| {
            let (name, value) = entry.to_str()?.split_once('=')?;
            let name = policy
                .state_roots()
                .iter()
                .find(|root| super::launch::same_name(root, name))?;
            Some((*name, PathBuf::from(value)))
        })
        .collect();
    let same =
        |left: &Path, right: &Path| match (dunce::canonicalize(left), dunce::canonicalize(right)) {
            (Ok(left), Ok(right)) => left == right,
            _ => dunce::simplified(left) == dunce::simplified(right),
        };
    let login = selected
        .map(Path::to_path_buf)
        .unwrap_or_else(default_directory);
    // Claude Code reads the policy's first state root, CLAUDE_CONFIG_DIR, and
    // its default login without one; a login any state root names counts as
    // used too, since which one a program reads is its own.
    let reads = roots
        .iter()
        .find(|(name, _)| Some(name) == policy.state_roots().first())
        .map_or_else(default_directory, |(_, root)| root.clone());
    same(&reads, &login) || roots.iter().any(|(_, root)| same(root, &login))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
