use hmux_client::{interactive_terminal_environment_policy, TerminalEnvironment};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::login_shell::resolve_login_shell;
use dure_provider_adapter::program_files::{folders_in, programs_in, starting};
use hebbian_bounded_process::person_launch;

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const ENVIRONMENT_TIMEOUT: Duration = Duration::from_secs(3);
// Interactive startup files (nvm, oh-my-zsh) commonly take a second or more.
const INTERACTIVE_ENVIRONMENT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(unix)]
const INTERACTIVE_ENVIRONMENT_BEGIN: &[u8] = b"__DURE_INTERACTIVE_ENVIRONMENT_BEGIN__";
#[cfg(unix)]
const INTERACTIVE_ENVIRONMENT_END: &[u8] = b"__DURE_INTERACTIVE_ENVIRONMENT_END__";
// The supplement is embedded in the managed launch argv, whose arguments are bounded.
const MAX_PATH_SUPPLEMENT_BYTES: usize = 8 * 1024;
const PATH_SUPPLEMENT_REUSE: Duration = Duration::from_secs(30);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(unix)]
const MAX_ENVIRONMENT_OUTPUT: usize = 256 * 1024;
const MAX_VERSION_OUTPUT: usize = 8 * 1024;
const MAX_MESSAGE_BYTES: usize = 512;
const MAX_SYMLINK_DEPTH: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum InteractiveEnvironmentStatus {
    Timeout,
    Failed,
}

fn serialize_redacted_message<S: serde::Serializer>(
    text: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let redacted = dure_team::redact::redact(text).text;
    serializer.serialize_str(&bound_message(&redacted, MAX_MESSAGE_BYTES))
}

fn bound_message(text: &str, max_bytes: usize) -> std::borrow::Cow<'_, str> {
    if text.len() <= max_bytes {
        return std::borrow::Cow::Borrowed(text);
    }
    const ELLIPSIS: &str = "…";
    let limit = max_bytes.saturating_sub(ELLIPSIS.len());
    let mut end = limit.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    std::borrow::Cow::Owned(format!("{}{ELLIPSIS}", &text[..end]))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreflight {
    provider: String,
    command: String,
    ready: bool,
    status: &'static str,
    /// Can quote a shell's or a CLI's own output, and the app shows it.
    #[serde(serialize_with = "serialize_redacted_message")]
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    interactive_environment: Option<InteractiveEnvironmentStatus>,
    shell: String,
    cwd: String,
    environment_source: &'static str,
    path: Option<String>,
    command_path: Option<String>,
    resolved_path: Option<String>,
    symlink_chain: Vec<String>,
    executable: bool,
    version: Option<String>,
    version_timeout_ms: u64,
    inherited_no_color: Option<String>,
    effective_no_color: Option<String>,
    recovery_requires_user_approval: bool,
    suggested_recovery: Vec<String>,
}

/// The login shell's environment holds the person's secrets, so it is shown
/// by name alone.
#[derive(Clone)]
pub(crate) struct ResolvedLoginCommandEnvironment {
    pub executable: PathBuf,
    pub environment: BTreeMap<String, String>,
}

impl std::fmt::Debug for ResolvedLoginCommandEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedLoginCommandEnvironment")
            .field("executable", &self.executable)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Debug)]
pub(crate) enum LoginCommandEnvironmentError {
    Unavailable(String),
    Failed(String),
}

impl From<String> for LoginCommandEnvironmentError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<LoginCommandEnvironmentError> for String {
    fn from(error: LoginCommandEnvironmentError) -> Self {
        match error {
            LoginCommandEnvironmentError::Unavailable(message)
            | LoginCommandEnvironmentError::Failed(message) => message,
        }
    }
}

pub(crate) fn resolve_login_command_environment(
    command_name: &str,
    cwd: &Path,
    terminal_environment: TerminalEnvironment,
) -> Result<ResolvedLoginCommandEnvironment, LoginCommandEnvironmentError> {
    resolve_login_command_environment_with_shell(
        command_name,
        cwd,
        terminal_environment,
        &resolve_login_shell(),
        ENVIRONMENT_TIMEOUT,
    )
}

fn resolve_login_command_environment_with_shell(
    command_name: &str,
    cwd: &Path,
    terminal_environment: TerminalEnvironment,
    shell: &Path,
    timeout: Duration,
) -> Result<ResolvedLoginCommandEnvironment, LoginCommandEnvironmentError> {
    validate_command_name(command_name)?;
    terminal_environment
        .validate()
        .map_err(|error| error.to_string())?;
    let cwd = dunce::canonicalize(cwd)
        .map_err(|error| format!("resolve login command cwd failed: {error}"))?;
    if !cwd.is_dir() {
        return Err("login command cwd must be a directory".to_string().into());
    }
    let spawn = capture_spawn_environment(
        command_name,
        shell,
        &cwd,
        &terminal_environment,
        (timeout, INTERACTIVE_ENVIRONMENT_TIMEOUT),
        PathSupplementReuse::Recent,
    )
    .map_err(|failure| match failure {
        CommandFailure::Timeout => "login shell environment resolution timed out".to_string(),
        CommandFailure::Failed(message) => message,
    })?;
    resolve_login_command_from_environment(command_name, &cwd, spawn.environment)
}

fn resolve_login_command_from_environment(
    command_name: &str,
    cwd: &Path,
    environment: BTreeMap<String, String>,
) -> Result<ResolvedLoginCommandEnvironment, LoginCommandEnvironmentError> {
    let path = environment.get("PATH").map(String::as_str).unwrap_or("");
    let PathResolution::Ready {
        resolved_path: executable,
        ..
    } = resolve_from_path(command_name, path, cwd)
    else {
        return Err(LoginCommandEnvironmentError::Unavailable(format!(
            "{command_name} was not a runnable file in the login or interactive shell PATH"
        )));
    };
    Ok(ResolvedLoginCommandEnvironment {
        executable,
        environment,
    })
}

impl ProviderPreflight {
    fn base(
        provider: &str,
        command: &str,
        shell: &Path,
        cwd: &Path,
        inherited_no_color: Option<String>,
    ) -> Self {
        Self {
            provider: provider.to_string(),
            command: command.to_string(),
            ready: false,
            status: "environment_failed",
            message: "provider environment preflight did not complete".to_string(),
            interactive_environment: None,
            shell: shell.to_string_lossy().into_owned(),
            cwd: cwd.to_string_lossy().into_owned(),
            environment_source: "login_shell",
            path: None,
            command_path: None,
            resolved_path: None,
            symlink_chain: Vec::new(),
            executable: false,
            version: None,
            version_timeout_ms: VERSION_TIMEOUT.as_millis() as u64,
            inherited_no_color,
            effective_no_color: None,
            recovery_requires_user_approval: true,
            suggested_recovery: Vec::new(),
        }
    }
}

pub fn run(
    provider: &str,
    command_name: &str,
    cwd: &Path,
    terminal_environment: TerminalEnvironment,
    include_version: bool,
) -> Result<ProviderPreflight, String> {
    validate_command_name(command_name)?;
    terminal_environment
        .validate()
        .map_err(|error| error.to_string())?;
    let cwd = dunce::canonicalize(cwd)
        .map_err(|error| format!("resolve provider preflight cwd failed: {error}"))?;
    if !cwd.is_dir() {
        return Err("provider preflight cwd must be a directory".to_string());
    }
    let shell = resolve_login_shell();
    let inherited_no_color = std::env::var("NO_COLOR").ok();
    let mut result =
        ProviderPreflight::base(provider, command_name, &shell, &cwd, inherited_no_color);

    let spawn = match capture_spawn_environment(
        command_name,
        &shell,
        &cwd,
        &terminal_environment,
        (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
        PathSupplementReuse::Fresh,
    ) {
        Ok(spawn) => spawn,
        Err(CommandFailure::Timeout) => {
            result.status = "environment_timeout";
            result.message = format!(
                "login shell environment did not resolve within {} ms",
                ENVIRONMENT_TIMEOUT.as_millis()
            );
            result.suggested_recovery =
                vec!["Review slow or blocking login-shell startup files, then retry.".to_string()];
            return Ok(result);
        }
        Err(CommandFailure::Failed(message)) => {
            result.message = message;
            result.suggested_recovery = vec![
                "Review the configured SHELL and its login startup files, then retry.".to_string(),
            ];
            return Ok(result);
        }
    };
    result.environment_source = spawn.environment_source;

    let mut result = inspect_command(result, &cwd, &spawn.environment, include_version);
    if let Some((kind, failure)) = spawn.interactive_failure.filter(|_| !result.executable) {
        result.interactive_environment = Some(kind);
        result.message = format!("{}; {failure}", result.message);
    }
    Ok(result)
}

fn inspect_command(
    mut result: ProviderPreflight,
    cwd: &Path,
    environment: &BTreeMap<String, String>,
    include_version: bool,
) -> ProviderPreflight {
    let command_name = result.command.as_str();
    let provider = result.provider.as_str();
    result.path = environment.get("PATH").cloned();
    result.effective_no_color = environment.get("NO_COLOR").cloned();
    let path = environment.get("PATH").map(String::as_str).unwrap_or("");
    match resolve_from_path(command_name, path, cwd) {
        PathResolution::Ready {
            command_path,
            resolved_path,
            symlink_chain,
        } => {
            result.command_path = Some(command_path.to_string_lossy().into_owned());
            result.resolved_path = Some(resolved_path.to_string_lossy().into_owned());
            result.symlink_chain = display_paths(&symlink_chain);
            result.executable = true;

            if !include_version {
                result.ready = true;
                result.status = "ready";
                result.message = format!("{provider} executable is available");
                result.recovery_requires_user_approval = false;
                return result;
            }

            match run_version(&resolved_path, cwd, environment, VERSION_TIMEOUT) {
                Ok(version) => {
                    result.ready = true;
                    result.status = "ready";
                    result.message = format!("{provider} provider is ready");
                    result.version = Some(version);
                    result.recovery_requires_user_approval = false;
                }
                Err(CommandFailure::Timeout) => {
                    result.status = "version_timeout";
                    result.message = format!(
                        "{} --version exceeded the {} ms timeout",
                        resolved_path.display(),
                        VERSION_TIMEOUT.as_millis()
                    );
                    result.suggested_recovery = vec![
                        "Run the reported executable's --version command manually and inspect why it blocks."
                            .to_string(),
                    ];
                }
                Err(CommandFailure::Failed(message)) => {
                    result.status = "version_failed";
                    result.message = message;
                    result.suggested_recovery = vec![
                        "Inspect or reinstall the reported executable only after user approval."
                            .to_string(),
                    ];
                }
            }
        }
        PathResolution::BrokenSymlink {
            command_path,
            symlink_chain,
            missing_target,
        } => {
            result.status = "broken_symlink";
            result.command_path = Some(command_path.to_string_lossy().into_owned());
            result.symlink_chain = display_paths(&symlink_chain);
            result.message = format!(
                "{} resolves through a broken symlink; missing target: {}",
                command_path.display(),
                missing_target.display()
            );
            result.suggested_recovery = vec![
                "Repair or reinstall the provider only after explicit user approval.".to_string(),
                "Select another verified provider executable path for this session.".to_string(),
            ];
        }
        PathResolution::NotExecutable { command_path } => {
            result.status = "not_executable";
            result.command_path = Some(command_path.to_string_lossy().into_owned());
            result.resolved_path = dunce::canonicalize(&command_path)
                .ok()
                .map(|path| path.to_string_lossy().into_owned());
            result.message = format!(
                "{} exists in the spawn PATH but is not executable",
                command_path.display()
            );
            result.suggested_recovery = vec![
                "Review the file permissions or select another executable after user approval."
                    .to_string(),
            ];
        }
        PathResolution::NotFound => {
            if let Some(discovered) = discover_in_parent_path(command_name, path, cwd) {
                result.status = "path_missing";
                result.message = format!(
                    "{command_name} is absent from the login-shell spawn PATH but exists at {}",
                    discovered.display()
                );
                result.suggested_recovery = vec![
                    "Update the login-shell PATH or select the discovered executable after user approval."
                        .to_string(),
                ];
            } else {
                result.status = "not_found";
                result.message =
                    format!("{command_name} was not found in the login or interactive shell PATH");
                result.suggested_recovery = vec![
                    "Install the provider or configure its PATH only after explicit user approval."
                        .to_string(),
                ];
            }
        }
    }
    result
}

fn validate_command_name(command_name: &str) -> Result<(), String> {
    if command_name.is_empty()
        || command_name == "."
        || command_name == ".."
        || command_name.contains(['/', '\\'])
        || command_name.chars().any(char::is_whitespace)
    {
        return Err("provider preflight command must be a single executable basename".to_string());
    }
    Ok(())
}

#[cfg(unix)]
fn apply_terminal_environment(command: &mut Command, environment: &TerminalEnvironment) {
    let policy = interactive_terminal_environment_policy(environment);
    for key in policy.remove() {
        command.env_remove(key);
    }
    for (key, value) in policy.set() {
        command.env(key, value);
    }
}

/// Windows has no login shell: a program gets its environment from the account.
#[cfg(windows)]
fn capture_login_environment(
    _shell: &Path,
    _cwd: &Path,
    terminal_environment: &TerminalEnvironment,
    _timeout: Duration,
) -> Result<BTreeMap<String, String>, CommandFailure> {
    // Windows names no variable twice, however it is written.
    let mut environment: BTreeMap<String, String> = person_launch::environment()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .map(|(key, value)| (key.to_ascii_uppercase(), value))
        .collect();
    let policy = interactive_terminal_environment_policy(terminal_environment);
    for key in policy.remove() {
        environment.remove(&key.to_ascii_uppercase());
    }
    for (key, value) in policy.set() {
        environment.insert(key.to_ascii_uppercase(), value.to_string());
    }
    if let Some(path) = crate::login_shell::login_command_path(
        dirs::home_dir(),
        environment.get("PATH").map(std::ffi::OsString::from),
    ) {
        environment.insert("PATH".to_string(), path.to_string_lossy().into_owned());
    }
    Ok(environment)
}

#[cfg(unix)]
fn capture_login_environment(
    shell: &Path,
    cwd: &Path,
    terminal_environment: &TerminalEnvironment,
    timeout: Duration,
) -> Result<BTreeMap<String, String>, CommandFailure> {
    let mut command = Command::new(shell);
    command
        .args(["-lc", "env -0"])
        .current_dir(cwd)
        .stdin(Stdio::null());
    // The person's programs run with what this captures.
    hebbian_bounded_process::person_launch::restore(&mut command);
    apply_terminal_environment(&mut command, terminal_environment);
    let output = run_command(&mut command, timeout, MAX_ENVIRONMENT_OUTPUT)?;
    if !output.status.success() {
        return Err(CommandFailure::Failed(format!(
            "login shell environment exited with {}: {}",
            output.status,
            first_line(&output.stderr)
        )));
    }
    let mut environment = BTreeMap::new();
    for entry in output.stdout.split(|byte| *byte == 0) {
        let Some(separator) = entry.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let key = String::from_utf8_lossy(&entry[..separator]).into_owned();
        let value = String::from_utf8_lossy(&entry[separator + 1..]).into_owned();
        environment.insert(key, value);
    }
    // Match managed launch's user-command directory after shell startup,
    // including profiles that replace the GUI's inherited PATH.
    if let Some(path) = crate::login_shell::login_command_path(
        environment
            .get("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from),
        environment.get("PATH").map(std::ffi::OsString::from),
    ) {
        environment.insert("PATH".to_string(), path.to_string_lossy().into_owned());
    }
    Ok(environment)
}

/// The environment a provider launch resolves `command_name` in.
///
/// `$SHELL -lc` skips interactive startup files such as `~/.zshrc`, where
/// nvm-style installs commonly extend PATH, although Terminal and Dure shell
/// panes read them. Only when the login PATH cannot run the command is a
/// supplement appended after it, so a command the login shell already finds
/// resolves exactly as before. The environment is shown by name alone.
struct SpawnEnvironment {
    environment: BTreeMap<String, String>,
    path_supplement: Option<String>,
    environment_source: &'static str,
    interactive_failure: Option<(InteractiveEnvironmentStatus, String)>,
}

impl std::fmt::Debug for SpawnEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpawnEnvironment")
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .field("path_supplement", &self.path_supplement)
            .field("environment_source", &self.environment_source)
            .field("interactive_failure", &self.interactive_failure)
            .finish()
    }
}

/// What a provider launch appends after the login PATH to run one command.
#[derive(Clone, Debug, PartialEq)]
enum PathSupplement {
    /// The login PATH already runs the command.
    Unneeded,
    /// Entries only the interactive shell adds.
    Interactive(String),
    /// The directory holding the CLI a provider's desktop app ships.
    AppBundle(String),
    /// Nothing found makes the command runnable.
    Unavailable,
}

impl PathSupplement {
    fn entries(&self) -> Option<&str> {
        match self {
            Self::Interactive(entries) | Self::AppBundle(entries) => Some(entries),
            Self::Unneeded | Self::Unavailable => None,
        }
    }

    fn environment_source(&self) -> &'static str {
        match self {
            Self::Interactive(_) => "interactive_login_shell",
            Self::AppBundle(_) => "provider_app_bundle",
            Self::Unneeded | Self::Unavailable => "login_shell",
        }
    }
}

/// Whether a recent decision may stand in for starting the interactive shell
/// again. A provider preflight is the user's retry path, so it always looks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PathSupplementReuse {
    Fresh,
    Recent,
}

fn capture_spawn_environment(
    command_name: &str,
    shell: &Path,
    cwd: &Path,
    terminal_environment: &TerminalEnvironment,
    timeouts: (Duration, Duration),
    reuse: PathSupplementReuse,
) -> Result<SpawnEnvironment, CommandFailure> {
    let (timeout, interactive_timeout) = timeouts;
    let mut environment = capture_login_environment(shell, cwd, terminal_environment, timeout)?;
    let login_path = environment.get("PATH").cloned().unwrap_or_default();
    let runs_command = |path: &str| {
        matches!(
            resolve_from_path(command_name, path, cwd),
            PathResolution::Ready { .. }
        )
    };
    let runs_after_login =
        |supplement: &String| runs_command(&append_path(&login_path, supplement));
    let (decision, interactive_failure) = if runs_command(&login_path) {
        (PathSupplement::Unneeded, None)
    } else if let Some(decision) = (reuse == PathSupplementReuse::Recent)
        .then(|| remembered_path_supplement(shell, cwd, command_name))
        .flatten()
    {
        (decision, None)
    } else {
        let (interactive, interactive_failure) =
            match capture_interactive_path(shell, cwd, terminal_environment, interactive_timeout) {
                Ok(interactive_path) => (
                    path_supplement(&login_path, &interactive_path).filter(runs_after_login),
                    None,
                ),
                Err(CommandFailure::Timeout) => (
                    None,
                    Some((
                        InteractiveEnvironmentStatus::Timeout,
                        format!(
                            "the interactive shell environment did not resolve within {} ms",
                            interactive_timeout.as_millis()
                        ),
                    )),
                ),
                Err(CommandFailure::Failed(message)) => (
                    None,
                    Some((
                        InteractiveEnvironmentStatus::Failed,
                        format!("the interactive shell environment was unavailable: {message}"),
                    )),
                ),
            };
        // A CLI the user installed is preferred over one an app ships.
        let decision = match interactive {
            Some(entries) => PathSupplement::Interactive(entries),
            None => app_bundle_command_directories(
                command_name,
                environment.get("HOME").map(String::as_str),
            )
            .into_iter()
            .filter_map(|directory| directory.into_os_string().into_string().ok())
            .find(runs_after_login)
            .map_or(PathSupplement::Unavailable, PathSupplement::AppBundle),
        };
        (decision, interactive_failure)
    };
    remember_path_supplement(shell, cwd, command_name, decision.clone());
    // A remembered supplement no longer applies once its command is gone.
    let applied = decision
        .entries()
        .filter(|entries| runs_after_login(&entries.to_string()))
        .map(str::to_string);
    if let Some(entries) = applied.as_deref() {
        environment.insert("PATH".to_string(), append_path(&login_path, entries));
    }
    Ok(SpawnEnvironment {
        environment,
        environment_source: if applied.is_some() {
            decision.environment_source()
        } else {
            "login_shell"
        },
        path_supplement: applied,
        interactive_failure,
    })
}

/// Provider desktop apps that ship their full CLI inside the bundle, relative
/// to an Applications folder's parent.
const APP_BUNDLED_CLIS: &[(&str, &str)] = &[("codex", "Applications/Codex.app/Contents/Resources")];

/// Bundle directories that may hold `command_name`, the user's Applications
/// folder before the system's. Conversations started in such an app can then
/// continue in Dure without a separate CLI install.
fn app_bundle_command_directories(command_name: &str, home: Option<&str>) -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let Some((_, bundle)) = APP_BUNDLED_CLIS
        .iter()
        .find(|(command, _)| *command == command_name)
    else {
        return Vec::new();
    };
    let mut roots = home
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    // Tests see only fixture homes, never the apps installed on their host.
    if cfg!(not(test)) {
        roots.push(PathBuf::from("/"));
    }
    roots.into_iter().map(|root| root.join(bundle)).collect()
}

fn append_path(path: &str, supplement: &str) -> String {
    if path.is_empty() {
        supplement.to_string()
    } else {
        format!("{path}:{supplement}")
    }
}

/// Absolute interactive PATH entries the login PATH lacks, in interactive order.
fn path_supplement(login_path: &str, interactive_path: &str) -> Option<String> {
    let login = std::env::split_paths(login_path).collect::<HashSet<_>>();
    let mut appended = HashSet::new();
    let entries = std::env::split_paths(interactive_path)
        .filter(|entry| {
            entry.is_absolute() && !login.contains(entry) && appended.insert(entry.clone())
        })
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return None;
    }
    let supplement = std::env::join_paths(entries).ok()?.into_string().ok()?;
    (supplement.len() <= MAX_PATH_SUPPLEMENT_BYTES).then_some(supplement)
}

/// No shell of Windows adds folders that its programs don't get.
#[cfg(windows)]
fn capture_interactive_path(
    _shell: &Path,
    _cwd: &Path,
    _terminal_environment: &TerminalEnvironment,
    _timeout: Duration,
) -> Result<String, CommandFailure> {
    Ok(String::new())
}

#[cfg(unix)]
fn capture_interactive_path(
    shell: &Path,
    cwd: &Path,
    terminal_environment: &TerminalEnvironment,
    timeout: Duration,
) -> Result<String, CommandFailure> {
    // Startup files may print banners; only the marked environment is read.
    let script = format!(
        "printf '%s' {}; env -0; printf '%s' {}",
        String::from_utf8_lossy(INTERACTIVE_ENVIRONMENT_BEGIN),
        String::from_utf8_lossy(INTERACTIVE_ENVIRONMENT_END),
    );
    let mut command = Command::new(shell);
    command
        .args(["-i", "-l", "-c", &script])
        .current_dir(cwd)
        .stdin(Stdio::null());
    hebbian_bounded_process::person_launch::restore(&mut command);
    apply_terminal_environment(&mut command, terminal_environment);
    let output = run_command_in_new_session(&mut command, timeout, MAX_ENVIRONMENT_OUTPUT)?;
    interactive_path_from_output(&output.stdout).ok_or_else(|| {
        CommandFailure::Failed(format!(
            "interactive shell exited with {}: {}",
            output.status,
            first_line(&output.stderr)
        ))
    })
}

#[cfg(unix)]
fn interactive_path_from_output(stdout: &[u8]) -> Option<String> {
    let begin = stdout
        .windows(INTERACTIVE_ENVIRONMENT_BEGIN.len())
        .rposition(|window| window == INTERACTIVE_ENVIRONMENT_BEGIN)?
        + INTERACTIVE_ENVIRONMENT_BEGIN.len();
    let length = stdout[begin..]
        .windows(INTERACTIVE_ENVIRONMENT_END.len())
        .position(|window| window == INTERACTIVE_ENVIRONMENT_END)?;
    stdout[begin..begin + length]
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(b"PATH="))
        .map(|path| String::from_utf8_lossy(path).into_owned())
}

struct RememberedPathSupplement {
    shell: PathBuf,
    cwd: PathBuf,
    command_name: String,
    decision: PathSupplement,
    resolved_at: Instant,
}

static REMEMBERED_PATH_SUPPLEMENTS: Mutex<Vec<RememberedPathSupplement>> = Mutex::new(Vec::new());

fn remember_path_supplement(
    shell: &Path,
    cwd: &Path,
    command_name: &str,
    decision: PathSupplement,
) {
    let Ok(mut remembered) = REMEMBERED_PATH_SUPPLEMENTS.lock() else {
        return;
    };
    remembered.retain(|entry| {
        entry.resolved_at.elapsed() < PATH_SUPPLEMENT_REUSE
            && (entry.shell != shell || entry.cwd != cwd || entry.command_name != command_name)
    });
    remembered.push(RememberedPathSupplement {
        shell: shell.to_path_buf(),
        cwd: cwd.to_path_buf(),
        command_name: command_name.to_string(),
        decision,
        resolved_at: Instant::now(),
    });
}

fn remembered_path_supplement(
    shell: &Path,
    cwd: &Path,
    command_name: &str,
) -> Option<PathSupplement> {
    let remembered = REMEMBERED_PATH_SUPPLEMENTS.lock().ok()?;
    remembered
        .iter()
        .find(|entry| {
            entry.resolved_at.elapsed() < PATH_SUPPLEMENT_REUSE
                && entry.shell == shell
                && entry.cwd == cwd
                && entry.command_name == command_name
        })
        .map(|entry| entry.decision.clone())
}

/// PATH entries a managed launch of `command_name` appends after the
/// login-shell PATH. The provider preflight that normally precedes a launch
/// already resolved them, so the launch does not start the user's shell again.
pub(crate) fn launch_path_supplement(command_name: &str, cwd: &Path) -> Option<String> {
    launch_path_supplement_with_shell(command_name, cwd, &resolve_login_shell())
}

fn launch_path_supplement_with_shell(
    command_name: &str,
    cwd: &Path,
    shell: &Path,
) -> Option<String> {
    validate_command_name(command_name).ok()?;
    let cwd = dunce::canonicalize(cwd).ok()?;
    match remembered_path_supplement(shell, &cwd, command_name) {
        Some(decision) => decision.entries().map(str::to_string),
        None => {
            capture_spawn_environment(
                command_name,
                shell,
                &cwd,
                &TerminalEnvironment::default(),
                (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
                PathSupplementReuse::Recent,
            )
            .ok()?
            .path_supplement
        }
    }
}

/// Where a launch finds `command_name`, as its preflight does.
#[cfg(windows)]
pub(crate) fn launch_program(command_name: &str, cwd: &Path) -> Option<PathBuf> {
    validate_command_name(command_name).ok()?;
    let environment = capture_login_environment(
        Path::new(""),
        cwd,
        &TerminalEnvironment::default(),
        ENVIRONMENT_TIMEOUT,
    )
    .ok()?;
    match resolve_from_path(command_name, environment.get("PATH")?, cwd) {
        PathResolution::Ready { command_path, .. } => Some(command_path),
        _ => None,
    }
}

fn run_version(
    executable: &Path,
    cwd: &Path,
    environment: &BTreeMap<String, String>,
    timeout: Duration,
) -> Result<String, CommandFailure> {
    let (program, script) = starting(executable, environment.get("PATH").map(OsStr::new))
        .map_err(|error| CommandFailure::Failed(error.to_string()))?;
    let mut command = Command::new(program);
    command
        .args(script)
        .arg("--version")
        .current_dir(cwd)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null());
    let output = run_command(&mut command, timeout, MAX_VERSION_OUTPUT)?;
    let version = first_nonempty_line(&output.stdout)
        .or_else(|| first_nonempty_line(&output.stderr))
        .unwrap_or_default();
    if output.status.success() {
        Ok(version)
    } else {
        Err(CommandFailure::Failed(format!(
            "{} --version exited with {}{}",
            executable.display(),
            output.status,
            if version.is_empty() {
                String::new()
            } else {
                format!(": {version}")
            }
        )))
    }
}

#[derive(Debug)]
enum PathResolution {
    Ready {
        command_path: PathBuf,
        resolved_path: PathBuf,
        symlink_chain: Vec<PathBuf>,
    },
    BrokenSymlink {
        command_path: PathBuf,
        symlink_chain: Vec<PathBuf>,
        missing_target: PathBuf,
    },
    NotExecutable {
        command_path: PathBuf,
    },
    NotFound,
}

fn resolve_from_path(command_name: &str, path: &str, cwd: &Path) -> PathResolution {
    let mut broken = None;
    let mut not_executable = None;
    let candidates = folders_in(path.as_ref()).flat_map(|directory| {
        let directory = if directory.as_os_str().is_empty() {
            cwd.to_path_buf()
        } else if directory.is_relative() {
            cwd.join(directory)
        } else {
            directory
        };
        programs_in(&directory, command_name)
    });
    for candidate in candidates {
        if fs::symlink_metadata(&candidate).is_err() {
            continue;
        }
        match resolve_symlink_chain(&candidate) {
            Ok((resolved_path, symlink_chain)) if is_executable_file(&resolved_path) => {
                return PathResolution::Ready {
                    command_path: candidate,
                    resolved_path,
                    symlink_chain,
                };
            }
            Ok(_) => {
                not_executable.get_or_insert(candidate);
            }
            Err((symlink_chain, missing_target)) => {
                broken.get_or_insert((candidate, symlink_chain, missing_target));
            }
        }
    }
    if let Some((command_path, symlink_chain, missing_target)) = broken {
        PathResolution::BrokenSymlink {
            command_path,
            symlink_chain,
            missing_target,
        }
    } else if let Some(command_path) = not_executable {
        PathResolution::NotExecutable { command_path }
    } else {
        PathResolution::NotFound
    }
}

fn resolve_symlink_chain(path: &Path) -> Result<(PathBuf, Vec<PathBuf>), (Vec<PathBuf>, PathBuf)> {
    let mut current = path.to_path_buf();
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    for _ in 0..MAX_SYMLINK_DEPTH {
        if !visited.insert(current.clone()) {
            chain.push(current.clone());
            return Err((chain, current));
        }
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(_) => return Err((chain, current)),
        };
        if !metadata.file_type().is_symlink() {
            return match dunce::canonicalize(&current) {
                Ok(resolved) => Ok((resolved, chain)),
                Err(_) => Err((chain, current)),
            };
        }
        chain.push(current.clone());
        let target = fs::read_link(&current).map_err(|_| (chain.clone(), current.clone()))?;
        current = if target.is_absolute() {
            target
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(target)
        };
    }
    Err((chain, current))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn discover_in_parent_path(command_name: &str, spawn_path: &str, cwd: &Path) -> Option<PathBuf> {
    let parent_path = person_launch::search_path()?.into_string().ok()?;
    if parent_path == spawn_path {
        return None;
    }
    match resolve_from_path(command_name, &parent_path, cwd) {
        PathResolution::Ready { command_path, .. } => Some(command_path),
        _ => None,
    }
}

fn display_paths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[derive(Debug)]
pub(crate) enum CommandFailure {
    Timeout,
    Failed(String),
}

pub(crate) struct CommandOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) fn run_command(
    command: &mut Command,
    timeout: Duration,
    output_limit: usize,
) -> Result<CommandOutput, CommandFailure> {
    #[cfg(unix)]
    command.process_group(0);
    run_process_group_leader(command, timeout, output_limit)
}

/// Interactive startup files may read from or take over a controlling
/// terminal, such as the one a development build was started from. A new
/// session has none; its leader still owns the process group timeout cleanup
/// signals.
#[cfg(unix)]
fn run_command_in_new_session(
    command: &mut Command,
    timeout: Duration,
    output_limit: usize,
) -> Result<CommandOutput, CommandFailure> {
    // SAFETY: setsid is async-signal-safe and touches only the forked child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    run_process_group_leader(command, timeout, output_limit)
}

fn run_process_group_leader(
    command: &mut Command,
    timeout: Duration,
    output_limit: usize,
) -> Result<CommandOutput, CommandFailure> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = hebbian_bounded_process::without_console_window(command)
        .spawn()
        .map_err(|error| CommandFailure::Failed(format!("could not start command: {error}")))?;
    let tree = ProcessTree::of(&child);
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CommandFailure::Failed("command stdout was unavailable".to_string()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CommandFailure::Failed("command stderr was unavailable".to_string()))?;
    let (stdout_sender, stdout_receiver) = mpsc::sync_channel(1);
    let (stderr_sender, stderr_receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = stdout_sender.send(read_capped(stdout, output_limit));
    });
    thread::spawn(move || {
        let _ = stderr_sender.send(read_capped(stderr, output_limit));
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(PROCESS_POLL_INTERVAL),
            Ok(None) => {
                tree.end(&mut child);
                return Err(CommandFailure::Timeout);
            }
            Err(error) => {
                tree.end(&mut child);
                return Err(CommandFailure::Failed(format!(
                    "could not inspect command: {error}"
                )));
            }
        }
    };
    let stdout = match receive_output(stdout_receiver, deadline, "stdout") {
        Ok(stdout) => stdout,
        Err(error) => {
            tree.end(&mut child);
            return Err(error);
        }
    };
    let stderr = match receive_output(stderr_receiver, deadline, "stderr") {
        Ok(stderr) => stderr,
        Err(error) => {
            tree.end(&mut child);
            return Err(error);
        }
    };
    tree.leave();
    Ok(CommandOutput {
        status,
        stdout,
        stderr,
    })
}

/// A command and what it started, for the end of one that takes too long.
struct ProcessTree {
    #[cfg(unix)]
    group: u32,
    /// None where Windows gives no Job: then only the command itself is ended.
    #[cfg(windows)]
    job: Option<hebbian_bounded_process::windows_job::WindowsJob>,
}

impl ProcessTree {
    #[cfg(unix)]
    fn of(child: &Child) -> Self {
        Self { group: child.id() }
    }

    #[cfg(windows)]
    fn of(child: &Child) -> Self {
        use hebbian_bounded_process::windows_job::WindowsJob;
        use std::os::windows::io::AsHandle as _;

        let job = WindowsJob::create(None).and_then(|job| {
            job.assign(child.as_handle())?;
            Ok(job)
        });
        Self { job: job.ok() }
    }

    fn end(&self, child: &mut Child) {
        #[cfg(unix)]
        if let Ok(group) = i32::try_from(self.group) {
            // The diagnostic command owns this fresh process group, so timeout
            // cleanup cannot signal the app or an existing provider session.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            let _ = job.terminate(1);
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Lets what the finished command left behind run on, as Git's own upkeep.
    fn leave(&self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            let _ = job.release();
        }
    }
}

fn receive_output(
    receiver: mpsc::Receiver<Vec<u8>>,
    deadline: Instant,
    stream: &str,
) -> Result<Vec<u8>, CommandFailure> {
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(output) => Ok(output),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(CommandFailure::Timeout),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(CommandFailure::Failed(format!(
            "command {stream} reader stopped unexpectedly"
        ))),
    }
}

fn read_capped(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(length) => {
                let remaining = limit.saturating_sub(captured.len());
                captured.extend_from_slice(&buffer[..length.min(remaining)]);
            }
        }
    }
    captured
}

#[cfg(unix)]
fn first_line(bytes: &[u8]) -> String {
    first_nonempty_line(bytes).unwrap_or_else(|| "no diagnostic output".to_string())
}

fn first_nonempty_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fixture_executable::write_fixture_executable;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[test]
    fn a_resolved_environment_shows_its_names_alone() {
        let environment =
            BTreeMap::from([("GITHUB_TOKEN".to_owned(), "fixture-secret-token".to_owned())]);
        let resolved = ResolvedLoginCommandEnvironment {
            executable: PathBuf::from("/opt/claude/bin/claude"),
            environment: environment.clone(),
        };
        let spawn = SpawnEnvironment {
            environment,
            path_supplement: None,
            environment_source: "login_shell",
            interactive_failure: None,
        };
        for shown in [
            format!("{resolved:?}"),
            format!("{resolved:#?}"),
            format!("{spawn:?}"),
            format!("{spawn:#?}"),
        ] {
            assert!(shown.contains("GITHUB_TOKEN"), "{shown}");
            assert!(!shown.contains("fixture-secret-token"), "{shown}");
        }
    }

    #[test]
    fn a_credential_in_the_message_never_reaches_the_app() {
        let mut result = ProviderPreflight::base(
            "qwen-code",
            "qwen",
            Path::new("/bin/zsh"),
            Path::new("/"),
            None,
        );
        result.message = concat!(
            "login shell environment exited with exit status: 1: ",
            "curl: http://alice:hunter2@proxy.test:3128 refused",
        )
        .to_string();
        let json = serde_json::to_value(&result).unwrap();
        let message = json["message"].as_str().unwrap();
        assert!(!message.contains("hunter2"), "{message}");
        assert!(
            message.starts_with("login shell environment exited with exit status: 1"),
            "{message}"
        );
        assert!(json.get("interactiveEnvironment").is_none());
    }

    #[test]
    fn a_long_message_is_redacted_and_bounded_on_a_char_boundary() {
        let mut result = ProviderPreflight::base(
            "qwen-code",
            "qwen",
            Path::new("/bin/zsh"),
            Path::new("/"),
            None,
        );
        let tail = "가".repeat(300);
        result.message = format!(
            "http://alice:hunter2@proxy.test:3128 refused: {tail}"
        );
        let json = serde_json::to_value(&result).unwrap();
        let message = json["message"].as_str().unwrap();
        assert!(!message.contains("hunter2"), "{message}");
        assert!(message.len() <= MAX_MESSAGE_BYTES, "len={}", message.len());
        assert!(message.ends_with('…'), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn slow_or_failing_interactive_shell_reports_typed_status() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let quote = |path: &Path| crate::shell_words::quote(path.to_str().unwrap());

        let slow_shell = root.join("slow-shell");
        write_fixture_executable(
            &slow_shell,
            format!(
                "#!/bin/sh\n\
                 HOME={home}\n\
                 PATH=/usr/bin:/bin\n\
                 export HOME PATH\n\
                 if [ \"$1\" = -i ]; then exec /bin/sleep 2; fi\n\
                 for script; do :; done\n\
                 exec /bin/sh -c \"$script\"\n",
                home = quote(&root.join("home")),
            ),
        );

        let spawn = capture_spawn_environment(
            "missing-provider-cli",
            &slow_shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, Duration::from_millis(80)),
            PathSupplementReuse::Fresh,
        )
        .unwrap();
        assert!(matches!(
            spawn.interactive_failure,
            Some((InteractiveEnvironmentStatus::Timeout, _))
        ));

        let failing_shell = root.join("failing-shell");
        write_fixture_executable(
            &failing_shell,
            format!(
                "#!/bin/sh\n\
                 HOME={home}\n\
                 PATH=/usr/bin:/bin\n\
                 export HOME PATH\n\
                 if [ \"$1\" = -i ]; then printf 'bad rc\\n' >&2; exit 1; fi\n\
                 for script; do :; done\n\
                 exec /bin/sh -c \"$script\"\n",
                home = quote(&root.join("home")),
            ),
        );

        let spawn = capture_spawn_environment(
            "missing-provider-cli",
            &failing_shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();
        assert!(matches!(
            spawn.interactive_failure,
            Some((InteractiveEnvironmentStatus::Failed, _))
        ));
        let mut preflight = ProviderPreflight::base(
            "codex",
            "missing-provider-cli",
            &failing_shell,
            &root,
            None,
        );
        if let Some((kind, failure)) = spawn.interactive_failure {
            preflight.interactive_environment = Some(kind);
            preflight.message = failure;
        }
        let json = serde_json::to_value(&preflight).unwrap();
        assert_eq!(json["interactiveEnvironment"].as_str(), Some("failed"));
    }

    #[cfg(unix)]
    #[test]
    fn executable_only_preflight_never_invokes_the_provider() {
        let directory = tempfile::tempdir().unwrap();
        let command = directory.path().join("codex");
        write_fixture_executable(
            &command,
            "#!/bin/sh\nprintf invoked > version-invoked\nexit 7\n",
        );
        let environment = BTreeMap::from([(
            "PATH".to_string(),
            directory.path().to_string_lossy().into_owned(),
        )]);
        let preflight = || {
            ProviderPreflight::base("codex", "codex", Path::new("/bin/sh"), directory.path(), None)
        };

        let result = inspect_command(preflight(), directory.path(), &environment, false);
        assert!(
            !directory.path().join("version-invoked").exists(),
            "executable resolution must not run --version"
        );
        assert!(result.ready && result.executable);
        assert_eq!(result.status, "ready");
        assert!(result.version.is_none());
        assert_eq!(
            result.resolved_path,
            Some(dunce::canonicalize(&command).unwrap().to_string_lossy().into_owned())
        );

        let diagnostic = inspect_command(preflight(), directory.path(), &environment, true);
        assert!(directory.path().join("version-invoked").exists());
        assert!(!diagnostic.ready && diagnostic.executable);
        assert_eq!(diagnostic.status, "version_failed");
    }

    #[cfg(unix)]
    #[test]
    fn requested_version_diagnostics_keep_the_provider_version() {
        let directory = tempfile::tempdir().unwrap();
        let command = directory.path().join("claude");
        write_fixture_executable(&command, "#!/bin/sh\nprintf '2.1.212 (Claude Code)\\n'\n");
        let result = inspect_command(
            ProviderPreflight::base("claude", "claude", Path::new("/bin/sh"), directory.path(), None),
            directory.path(),
            &BTreeMap::from([(
                "PATH".to_string(),
                directory.path().to_string_lossy().into_owned(),
            )]),
            true,
        );
        assert!(result.ready && result.executable);
        assert_eq!(result.version.as_deref(), Some("2.1.212 (Claude Code)"));
    }

    #[cfg(unix)]
    #[test]
    fn executable_only_preflight_still_rejects_an_unrunnable_file() {
        let directory = tempfile::tempdir().unwrap();
        let command = directory.path().join("codex");
        fs::write(&command, "not executable").unwrap();
        fs::set_permissions(&command, fs::Permissions::from_mode(0o600)).unwrap();
        let result = inspect_command(
            ProviderPreflight::base("codex", "codex", Path::new("/bin/sh"), directory.path(), None),
            directory.path(),
            &BTreeMap::from([(
                "PATH".to_string(),
                directory.path().to_string_lossy().into_owned(),
            )]),
            false,
        );
        assert!(!result.ready && !result.executable);
        assert_eq!(result.status, "not_executable");
    }

    #[cfg(unix)]
    #[test]
    fn path_resolution_reports_a_broken_symlink() {
        let directory = tempfile::tempdir().unwrap();
        let command = directory.path().join("claude");
        symlink("missing-provider", &command).unwrap();

        let resolution = resolve_from_path(
            "claude",
            directory.path().to_string_lossy().as_ref(),
            directory.path(),
        );

        match resolution {
            PathResolution::BrokenSymlink {
                command_path,
                symlink_chain,
                missing_target,
            } => {
                assert_eq!(command_path, command);
                assert_eq!(symlink_chain, [command]);
                assert_eq!(missing_target, directory.path().join("missing-provider"));
            }
            other => panic!("expected broken symlink, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn path_resolution_follows_a_relative_symlink_to_an_executable() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("provider-real");
        write_fixture_executable(&target, "#!/bin/sh\nexit 0\n");
        let command = directory.path().join("codex");
        symlink("provider-real", &command).unwrap();

        let resolution = resolve_from_path(
            "codex",
            directory.path().to_string_lossy().as_ref(),
            directory.path(),
        );

        match resolution {
            PathResolution::Ready {
                command_path,
                resolved_path,
                symlink_chain,
            } => {
                assert_eq!(command_path, command);
                assert_eq!(resolved_path, dunce::canonicalize(target).unwrap());
                assert_eq!(symlink_chain, [command]);
            }
            other => panic!("expected ready executable, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn empty_path_entry_resolves_from_the_spawn_cwd() {
        let directory = tempfile::tempdir().unwrap();
        let command = directory.path().join("kimi");
        write_fixture_executable(&command, "#!/bin/sh\nexit 0\n");

        let resolution = resolve_from_path("kimi", "", directory.path());

        assert!(matches!(
            resolution,
            PathResolution::Ready { command_path, .. } if command_path == command
        ));
    }

    #[cfg(unix)]
    #[test]
    fn relative_path_entry_resolves_from_the_spawn_cwd() {
        let directory = tempfile::tempdir().unwrap();
        let tools = directory.path().join("tools");
        fs::create_dir(&tools).unwrap();
        let command = tools.join("codex");
        write_fixture_executable(&command, "#!/bin/sh\nexit 0\n");

        let resolution = resolve_from_path("codex", "tools", directory.path());

        assert!(matches!(
            resolution,
            PathResolution::Ready { command_path, .. } if command_path == command
        ));
    }

    #[cfg(windows)]
    #[test]
    fn a_program_in_the_project_is_not_taken_for_one_on_the_path() {
        let project = tempfile::tempdir().unwrap();
        let installed = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("tools")).unwrap();
        for program in ["claude.exe", "tools/claude.exe"] {
            fs::write(project.path().join(program), "not started").unwrap();
        }
        let folder = installed.path().to_str().unwrap();
        let paths = [
            ";;",
            "tools",
            ".",
            &format!("{folder};"),
            &format!(";{folder}"),
        ];
        for path in paths {
            let resolution = resolve_from_path("claude", path, project.path());
            assert!(
                matches!(resolution, PathResolution::NotFound),
                "{path}: {resolution:?}"
            );
        }

        let command = installed.path().join("claude.exe");
        fs::write(&command, "not started").unwrap();
        let resolution = resolve_from_path("claude", &format!(";tools;{folder};"), project.path());
        assert!(matches!(
            resolution,
            PathResolution::Ready { command_path, .. } if command_path == command
        ));
    }

    #[test]
    fn login_environment_preserves_explicit_session_override() {
        let environment = TerminalEnvironment::new(BTreeMap::from([
            ("NO_COLOR".to_string(), Some("session-explicit".to_string())),
            ("COLORTERM".to_string(), None),
        ]))
        .unwrap();

        let captured = capture_login_environment(
            Path::new("/bin/sh"),
            Path::new("/tmp"),
            &environment,
            Duration::from_secs(1),
        )
        .unwrap();

        assert_eq!(
            captured.get("NO_COLOR").map(String::as_str),
            Some("session-explicit")
        );
        assert!(!captured.contains_key("COLORTERM"));
    }

    #[cfg(unix)]
    #[test]
    fn login_command_resolution_uses_the_captured_path() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let tools = fixture.path().join("login-tools");
        fs::create_dir(&workspace).unwrap();
        fs::create_dir(&tools).unwrap();
        let executable = tools.join("bd");
        write_fixture_executable(&executable, "#!/bin/sh\nexit 0\n");
        let resolved = resolve_login_command_from_environment(
            "bd",
            &workspace,
            BTreeMap::from([("PATH".to_string(), tools.to_string_lossy().into_owned())]),
        )
        .unwrap();

        assert_eq!(resolved.executable, dunce::canonicalize(executable).unwrap());
        assert_eq!(
            resolved.environment.get("PATH").map(String::as_str),
            Some(tools.to_string_lossy().as_ref())
        );
    }

    #[cfg(unix)]
    #[test]
    fn interactive_path_supplement_keeps_only_entries_the_login_path_lacks() {
        assert_eq!(
            path_supplement(
                "/usr/bin:/bin",
                "/nvm/bin:/usr/bin:relative:/nvm/bin::/opt/tools"
            )
            .as_deref(),
            Some("/nvm/bin:/opt/tools")
        );
        assert_eq!(path_supplement("/usr/bin:/bin", "/bin:/usr/bin"), None);
        assert_eq!(
            path_supplement(
                "/usr/bin",
                &format!("/{}", "a".repeat(MAX_PATH_SUPPLEMENT_BYTES))
            ),
            None,
            "an unbounded supplement must not reach the launch argv"
        );
    }

    #[cfg(unix)]
    #[test]
    fn interactive_path_is_read_between_markers_despite_startup_output() {
        let mut stdout = b"welcome banner __DURE_INTERACTIVE_ENVIRONMENT_END__\n".to_vec();
        stdout.extend_from_slice(INTERACTIVE_ENVIRONMENT_BEGIN);
        stdout.extend_from_slice(b"HOME=/home/me\0PATH=/nvm/bin:/usr/bin\0SHLVL=1\0");
        stdout.extend_from_slice(INTERACTIVE_ENVIRONMENT_END);
        stdout.extend_from_slice(b"\nlogout hook output");

        assert_eq!(
            interactive_path_from_output(&stdout).as_deref(),
            Some("/nvm/bin:/usr/bin")
        );
        assert_eq!(interactive_path_from_output(b"banner only"), None);
    }

    /// A shell whose login PATH is fixed and whose interactive startup prints
    /// a banner and adds `interactive_tools`, the way `~/.zshrc` loads nvm.
    /// Its HOME is `root/home`, so the login PATH also leads with the user
    /// command directory.
    #[cfg(unix)]
    fn fake_login_shell(root: &Path, interactive_tools: &Path) -> PathBuf {
        let quote = |path: &Path| crate::shell_words::quote(path.to_str().unwrap());
        let shell = root.join("fake-shell");
        write_fixture_executable(
            &shell,
            format!(
                "#!/bin/sh\n\
                 HOME={home}\n\
                 PATH=/usr/bin:/bin\n\
                 if [ \"$1\" = -i ]; then\n\
                 \tprintf 'interactive banner\\n'\n\
                 \tprintf x >> {invocations}\n\
                 \tif (: </dev/tty) 2>/dev/null; then printf tty > {tty}; else printf no-tty > {tty}; fi\n\
                 \tPATH={tools}:$PATH\n\
                 fi\n\
                 export HOME PATH\n\
                 for script; do :; done\n\
                 exec /bin/sh -c \"$script\"\n",
                invocations = quote(&root.join("interactive-invocations")),
                tty = quote(&root.join("interactive-tty")),
                tools = quote(interactive_tools),
                home = quote(&root.join("home")),
            ),
        );
        shell
    }

    #[cfg(unix)]
    fn fixture_login_path(root: &Path) -> String {
        format!("{}:/usr/bin:/bin", root.join("home/.local/bin").display())
    }

    #[cfg(unix)]
    fn write_executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_fixture_executable(path, "#!/bin/sh\nexit 0\n");
    }

    #[cfg(unix)]
    #[test]
    fn interactive_only_command_resolves_after_the_login_path_without_a_terminal() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let tools = root.join("nvm").join("bin");
        write_executable(&tools.join("codex"));
        let shell = fake_login_shell(&root, &tools);

        let spawn = capture_spawn_environment(
            "codex",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        let tools = tools.to_str().unwrap();
        assert_eq!(spawn.path_supplement.as_deref(), Some(tools));
        assert_eq!(
            spawn.environment.get("PATH").map(String::as_str),
            Some(format!("{}:{tools}", fixture_login_path(&root)).as_str()),
            "interactive entries must not shadow login-shell commands"
        );
        assert_eq!(
            fs::read_to_string(root.join("interactive-tty")).unwrap(),
            "no-tty",
            "interactive startup files must not reach Dure's controlling terminal"
        );
        let preflight = inspect_command(
            ProviderPreflight::base("codex", "codex", &shell, &root, None),
            &root,
            &spawn.environment,
            false,
        );
        assert!(preflight.ready && preflight.executable);
    }

    #[cfg(unix)]
    #[test]
    fn login_path_command_never_starts_an_interactive_shell() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let tools = root.join("nvm").join("bin");
        write_executable(&tools.join("codex"));
        let shell = fake_login_shell(&root, &tools);

        let spawn = capture_spawn_environment(
            "sh",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        assert_eq!(spawn.path_supplement, None);
        assert_eq!(
            spawn.environment.get("PATH").map(String::as_str),
            Some(fixture_login_path(&root).as_str())
        );
        assert!(!root.join("interactive-invocations").exists());
    }

    #[cfg(unix)]
    #[test]
    fn command_missing_from_both_shells_gets_no_supplement() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let tools = root.join("nvm").join("bin");
        write_executable(&tools.join("codex"));
        let shell = fake_login_shell(&root, &tools);

        let spawn = capture_spawn_environment(
            "claude",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        assert_eq!(spawn.path_supplement, None);
        assert_eq!(
            spawn.environment.get("PATH").map(String::as_str),
            Some(fixture_login_path(&root).as_str())
        );
        assert_eq!(spawn.interactive_failure, None);
    }

    #[cfg(unix)]
    #[test]
    fn launch_reuses_the_supplement_its_preflight_just_resolved() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let tools = root.join("nvm").join("bin");
        write_executable(&tools.join("codex"));
        let shell = fake_login_shell(&root, &tools);
        let preflight = capture_spawn_environment(
            "codex",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        let launch = launch_path_supplement_with_shell("codex", &root, &shell);

        assert!(preflight.path_supplement.is_some());
        assert_eq!(launch, preflight.path_supplement);
        assert_eq!(
            fs::read_to_string(root.join("interactive-invocations")).unwrap(),
            "x",
            "the launch must not start the interactive shell again"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_app_cli_is_used_when_no_shell_path_runs_codex() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let bundle = root.join("home/Applications/Codex.app/Contents/Resources");
        write_executable(&bundle.join("codex"));
        let shell = fake_login_shell(&root, &root.join("nvm").join("bin"));

        let spawn = capture_spawn_environment(
            "codex",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        let bundle = bundle.to_str().unwrap();
        assert_eq!(spawn.path_supplement.as_deref(), Some(bundle));
        assert_eq!(spawn.environment_source, "provider_app_bundle");
        assert_eq!(
            spawn.environment.get("PATH").map(String::as_str),
            Some(format!("{}:{bundle}", fixture_login_path(&root)).as_str())
        );
        assert_eq!(
            launch_path_supplement_with_shell("codex", &root, &shell).as_deref(),
            Some(bundle)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_user_installed_cli_takes_precedence_over_the_codex_app() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let tools = root.join("nvm").join("bin");
        write_executable(&tools.join("codex"));
        write_executable(&root.join("home/Applications/Codex.app/Contents/Resources/codex"));
        let shell = fake_login_shell(&root, &tools);

        let spawn = capture_spawn_environment(
            "codex",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();

        assert_eq!(spawn.path_supplement.as_deref(), tools.to_str());
        assert_eq!(spawn.environment_source, "interactive_login_shell");
    }

    #[test]
    fn only_a_provider_whose_app_ships_its_cli_uses_an_app_bundle() {
        let home = "/Users/me";
        let candidates = app_bundle_command_directories("codex", Some(home));
        if cfg!(target_os = "macos") {
            assert_eq!(
                candidates,
                [PathBuf::from(
                    "/Users/me/Applications/Codex.app/Contents/Resources"
                )],
                "tests must not depend on the apps installed on the host"
            );
        } else {
            assert!(candidates.is_empty());
        }
        assert!(app_bundle_command_directories("claude", Some(home)).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn background_lookups_reuse_an_unhelpful_interactive_shell_but_preflight_retries() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let shell = fake_login_shell(&root, &root.join("nvm").join("bin"));
        let lookup = || {
            resolve_login_command_environment_with_shell(
                "gh",
                &root,
                TerminalEnvironment::default(),
                &shell,
                ENVIRONMENT_TIMEOUT,
            )
        };

        assert!(matches!(
            lookup(),
            Err(LoginCommandEnvironmentError::Unavailable(_))
        ));
        assert!(matches!(
            lookup(),
            Err(LoginCommandEnvironmentError::Unavailable(_))
        ));
        assert_eq!(
            fs::read_to_string(root.join("interactive-invocations")).unwrap(),
            "x",
            "a repeated background lookup must not restart the interactive shell"
        );

        write_executable(&root.join("nvm").join("bin").join("gh"));
        let preflight = capture_spawn_environment(
            "gh",
            &shell,
            &root,
            &TerminalEnvironment::default(),
            (ENVIRONMENT_TIMEOUT, INTERACTIVE_ENVIRONMENT_TIMEOUT),
            PathSupplementReuse::Fresh,
        )
        .unwrap();
        assert!(preflight.path_supplement.is_some());
        assert_eq!(
            fs::read_to_string(root.join("interactive-invocations")).unwrap(),
            "xx"
        );
        assert!(
            lookup().is_ok(),
            "the retried decision serves later lookups"
        );
    }

    #[test]
    fn command_name_must_be_a_single_executable_basename() {
        assert!(validate_command_name("cursor-agent").is_ok());
        assert!(validate_command_name("goose session").is_err());
        assert!(validate_command_name("../codex").is_err());
        assert!(validate_command_name("/opt/bin/claude").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_allows_a_loaded_provider_to_finish_within_the_policy_budget() {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("codex");
        write_fixture_executable(
            &executable,
            "#!/bin/sh\n/bin/sleep 4\nprintf 'codex-cli 0.146.0\\n'\n",
        );

        let result = run_version(
            &executable,
            directory.path(),
            &BTreeMap::new(),
            VERSION_TIMEOUT,
        );

        assert!(matches!(result.as_deref(), Ok("codex-cli 0.146.0")));
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_has_a_hard_timeout() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exec sleep 2"]);

        let started = Instant::now();
        let result = run_command(&mut command, Duration::from_millis(50), 1024);

        assert!(matches!(result, Err(CommandFailure::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn inherited_output_pipe_cannot_extend_the_hard_timeout() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 2 & exit 0"]);

        let started = Instant::now();
        let result = run_command(&mut command, Duration::from_millis(50), 1024);

        assert!(matches!(result, Err(CommandFailure::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
