use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_provider_adapter::program_files::{folders_in, programs_in, starting};
use hebbian_bounded_process::person_launch;
use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction, run_async_detailed};
use serde_json::json;

use crate::backend_log::{
    self,
    event::{MoveProbe, ProbeFailure, SystemCode, project_move_probe_failed},
};
use crate::{BackendDispatchError, BackendFailureDispositionV1};

#[derive(Clone, Copy)]
enum Unavailable {
    NotFound,
    NotExecutable,
    LookupFailed,
    PathMissing,
}

/// The signal that ended a process. Windows has none.
fn ended_by(status: std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    return std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(windows)]
    {
        let _ = status;
        None
    }
}

/// Whether finding a provider's program failed because it is missing or
/// cannot run, as opposed to a lookup that could not tell.
pub(crate) fn provider_executable_missing(error: &BackendDispatchError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details["reasonCode"].as_str())
        .is_some_and(|reason| {
            matches!(
                reason,
                "provider_executable_not_found" | "provider_executable_not_executable"
            )
        })
}

impl Unavailable {
    fn error(self) -> BackendDispatchError {
        let (reason, message) = match self {
            Self::NotFound => (
                "provider_executable_not_found",
                "Provider executable not found on the execution host. Install the selected provider there or fix PATH, then retry this request.",
            ),
            Self::NotExecutable => (
                "provider_executable_not_executable",
                "The provider executable cannot run. Check its path and execute permissions on the execution host, then retry this request.",
            ),
            Self::LookupFailed => (
                "provider_executable_lookup_failed",
                "Dure could not inspect the provider executable on the execution host. Check path and access permissions, then retry this request.",
            ),
            Self::PathMissing => (
                "provider_executable_path_missing",
                "PATH is unavailable on the execution host. Restore PATH, then retry this request.",
            ),
        };
        BackendDispatchError {
            code: "workflow_provider_unavailable".into(),
            message: message.into(),
            details: Some(json!({"reasonCode": reason})),
            disposition: BackendFailureDispositionV1::Terminal,
        }
    }
}

/// Validate the program through its resolved target, but return the stable
/// location that was named or found on PATH. Package managers (Homebrew casks,
/// native installers, version managers) point a PATH symlink at a versioned
/// directory and delete that directory on upgrade, so the canonical target must
/// never be recorded in a launch or rehost recipe that outlives this call.
fn inspect(path: &Path) -> Result<PathBuf, Unavailable> {
    let canonical = dunce::canonicalize(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Unavailable::NotFound,
        _ => Unavailable::LookupFailed,
    })?;
    let metadata = fs::metadata(&canonical).map_err(|_| Unavailable::LookupFailed)?;
    if !metadata.is_file() || !crate::may_run(&metadata) {
        return Err(Unavailable::NotExecutable);
    }
    // A relative PATH entry has no stable absolute spelling of its own.
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        canonical
    })
}

/// Whether a recorded absolute program is proven gone or unusable now, by the
/// same checks a new launch applies. A failed lookup proves nothing.
pub(crate) fn recorded_program_unavailable(program: &Path) -> bool {
    matches!(
        inspect(program),
        Err(Unavailable::NotFound | Unavailable::NotExecutable)
    )
}

pub(super) fn resolve_provider_executable(
    executable: &str,
) -> Result<PathBuf, BackendDispatchError> {
    resolve_on_path(executable, person_launch::search_path().as_deref())
}

pub(crate) fn resolve_on_path(
    executable: &str,
    path: Option<&OsStr>,
) -> Result<PathBuf, BackendDispatchError> {
    let executable_path = Path::new(executable);
    if executable_path.is_absolute() {
        return inspect(executable_path).map_err(Unavailable::error);
    }
    if executable_path.components().count() != 1 || executable_path.file_name().is_none() {
        return Err("workflow_provider_plan_invalid".into());
    }
    let path = path.ok_or_else(|| Unavailable::PathMissing.error())?;
    let mut reason = Unavailable::NotFound;
    for directory in folders_in(path) {
        for program in programs_in(&directory, executable) {
            match inspect(&program) {
                Ok(canonical) => return Ok(canonical),
                Err(Unavailable::NotFound) => {}
                Err(failure) => {
                    // A failed lookup is unknown, even if another PATH entry is absent
                    // or unusable. Continue searching: a later executable still wins.
                    if !matches!(reason, Unavailable::LookupFailed) {
                        reason = failure;
                    }
                }
            }
        }
    }
    Err(reason.error())
}

/// The `present` keys to remove: inherited client identity plus settings
/// reserved by the SDK host.
/// Authentication and provider configuration retain their existing authority;
/// the SDK host supplies its own reserved settings after this boundary.
pub(crate) fn outer_claude_session_environment<'a>(
    present: impl Iterator<Item = &'a String>,
) -> BTreeSet<String> {
    const RESERVED: [&str; 4] = [
        "CLAUDE_AGENT_SDK_VERSION",
        "CLAUDE_PID",
        "CLAUDE_EFFORT",
        "DISABLE_AUTOUPDATER",
    ];
    hmux_runtime_contract::launching_client_session_env_keys(present)
        .into_iter()
        .chain(RESERVED.map(String::from))
        .collect()
}

/// The variables of its own environment this backend keeps from the providers
/// it runs: its session's and Hmux's.
fn withheld_from_providers(names: &[String]) -> BTreeSet<String> {
    let mut withheld = outer_claude_session_environment(names.iter());
    withheld.extend(
        names
            .iter()
            .filter(|name| {
                *name == "HMUX" || name.starts_with("HMUX_") || name.starts_with("DURE_")
            })
            .cloned(),
    );
    withheld
}

/// This backend's environment as a provider it runs gets it, before any
/// login's own variables. A variable that is not text is left out.
pub(crate) fn provider_environment() -> BTreeMap<String, String> {
    provider_environment_of(person_launch::environment())
}

fn provider_environment_of(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> BTreeMap<String, String> {
    let mut environment: BTreeMap<String, String> = variables
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let names: Vec<String> = environment.keys().cloned().collect();
    for name in withheld_from_providers(&names) {
        environment.remove(&name);
    }
    environment
}

/// Gives a provider process this backend's environment without its own
/// session and Hmux variables, and the selected login's `environment` on top.
pub(crate) fn apply_provider_environment(
    command: &mut tokio::process::Command,
    environment: &hmux_client::ProviderStateEnvironment,
) {
    command.envs(person_launch::path_override());
    let names: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    for name in withheld_from_providers(&names) {
        command.env_remove(name);
    }
    for key in environment.removals() {
        command.env_remove(key);
    }
    command.envs(environment.values());
}

/// A backend launch has already checked the program. The Windows launcher
/// runs in a separate process, so carry its answer only for that launch.
/// Desktop commands and replayable recipes carry no answer.
#[cfg(windows)]
pub(crate) fn approval_marker(checked: Option<bool>) -> &'static str {
    match checked {
        Some(true) => "--dure-approval-available",
        Some(false) => "--dure-approval-legacy",
        None => "--dure-approval-unchecked",
    }
}

/// New on the phone and explicit CLI choices must see what a launch sees.
pub(super) async fn terminal_approval_available(provider: &dure_app::ProviderIdV1) -> Option<bool> {
    let plan = dure_provider_adapter::native_provider_preflight_plan(provider)?;
    let path = resolve_provider_executable(&plan.executable).ok()?;
    let provider = provider.clone();
    tokio::task::spawn_blocking(move || approval_at(&provider, &path))
        .await
        .ok()?
}

/// Share one bounded check across previews, starts and concurrent readers.
/// Replacing the program invalidates even a failed check.
pub(super) fn approval_at(provider: &dure_app::ProviderIdV1, path: &Path) -> Option<bool> {
    use std::sync::{Arc, Mutex, OnceLock};
    #[derive(Default)]
    struct Installation {
        stamp: Option<(u64, std::time::SystemTime)>,
        answer: Arc<OnceLock<Option<bool>>>,
    }
    static CACHE: Mutex<BTreeMap<PathBuf, Installation>> = Mutex::new(BTreeMap::new());
    let meta = path.metadata().ok()?;
    let stamp = Some((meta.len(), meta.modified().ok()?));
    let answer = {
        let mut cache = CACHE.lock().ok()?;
        let entry = cache.entry(path.to_owned()).or_default();
        if entry.stamp != stamp {
            *entry = Installation {
                stamp,
                ..Installation::default()
            };
        }
        entry.answer.clone()
    };
    *answer.get_or_init(|| probe_approval(provider, path))
}

fn probe_approval(provider: &dure_app::ProviderIdV1, path: &Path) -> Option<bool> {
    let search = person_launch::search_path();
    let (program, script) = starting(path, search.as_deref()).ok()?;
    let mut command = CommandSpec::new(program);
    command
        .args(script)
        .arg("--help")
        .capture_stderr(true)
        .clear_env();
    for (key, value) in provider_environment() {
        if !dure_provider_adapter::managed_environment::INHERITED_LAUNCH_KEYS
            .iter()
            .any(|removed| key.eq_ignore_ascii_case(removed))
        {
            command.env(key, value);
        }
    }
    command.env("NO_COLOR", "1");
    if let Some(search) = search {
        command.env("PATH", search);
    }
    let output = hebbian_bounded_process::run(&command, Duration::from_secs(5), 128 * 1024).ok()?;
    if !output.status.success() || output.exceeded_limit {
        return None;
    }
    let mut help = output.stdout;
    help.push(b'\n');
    help.extend(output.stderr);
    dure_provider_adapter::terminal_approval_support(provider, std::str::from_utf8(&help).ok()?)
}

/// How long one version probe answers readers that only describe the host.
const RECENT_VERSION: std::time::Duration = std::time::Duration::from_secs(60);
pub(super) const VERSION_UNSUPPORTED: &str = "agent_project_move_provider_version_unsupported";
pub(super) const VERSION_UNAVAILABLE: &str = "agent_project_move_provider_version_unavailable";

/// Logged on the caller's thread, once for each check that failed, also where
/// the caller goes on without its answer. No provider text crosses here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProbeError {
    step: MoveProbe,
    reason: ProbeFailure,
    code: Option<SystemCode>,
}

impl ProbeError {
    pub(crate) fn record(self) -> &'static str {
        backend_log::record(project_move_probe_failed(self.step, self.reason, self.code));
        #[cfg(test)]
        eprintln!("project_move_probe_failed: {self:?}");
        VERSION_UNAVAILABLE
    }
}

impl MoveProbe {
    pub(crate) const fn failed(self, reason: ProbeFailure) -> ProbeError {
        ProbeError {
            step: self,
            reason,
            code: None,
        }
    }

    pub(crate) async fn read<T>(
        self,
        command: &mut CommandSpec,
        timeout: Duration,
        limit: usize,
        parse: impl FnOnce(&[u8]) -> Option<T>,
    ) -> Result<T, ProbeError> {
        command.on_output_limit(OutputLimitAction::TerminateProcessTree);
        let output = run_async_detailed(command, timeout, limit, tokio::time::sleep)
            .await
            .map_err(|(failure, errno)| {
                let reason = match failure {
                    CommandFailure::Spawn | CommandFailure::ProgramNotFound => ProbeFailure::Spawn,
                    CommandFailure::Timeout(_) => ProbeFailure::TimedOut,
                    CommandFailure::OutputLimit => ProbeFailure::OutputLimit,
                    _ => ProbeFailure::Unreadable,
                };
                ProbeError {
                    step: self,
                    reason,
                    code: errno.map(SystemCode),
                }
            })?;
        if !output.status.success() {
            let (reason, code) = match output.status.code() {
                Some(code) => (ProbeFailure::Exited, Some(code)),
                None => (ProbeFailure::Signaled, ended_by(output.status)),
            };
            return Err(ProbeError {
                step: self,
                reason,
                code: code.map(SystemCode),
            });
        }
        parse(&output.stdout).ok_or(self.failed(ProbeFailure::Unreadable))
    }
}

/// The versions of a provider's program a project move works with.
pub(super) struct ProviderVersionRange {
    pub(super) executable: String,
    pub(super) minimum: [u64; 3],
    /// From here the program can run a conversation outside its terminal, so
    /// a move also needs proof that it doesn't.
    pub(super) background_from: [u64; 3],
}

/// Only these systems' process tables can be read for that proof.
const BACKGROUND_PROVABLE: bool = cfg!(any(target_os = "linux", target_os = "macos"));

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MoveVersion {
    TerminalOnly,
    /// The move needs [`ProviderVersionRange::background_from`]'s proof.
    Background,
}

impl ProviderVersionRange {
    /// The refusal [`Self::require`] gives a version outside the range, or none
    /// when it is inside or couldn't be read. One probe answers everyone who
    /// asks at once or within a minute. What stops or starts a session asks
    /// [`Self::require`].
    pub(super) async fn recent_refusal(&self) -> Option<&'static str> {
        type Recent = BTreeMap<String, (std::time::Instant, Option<&'static str>)>;
        static RECENT: tokio::sync::Mutex<Recent> = tokio::sync::Mutex::const_new(BTreeMap::new());
        let mut recent = RECENT.lock().await;
        recent.retain(|_, (at, _)| at.elapsed() < RECENT_VERSION);
        if let Some((_, refusal)) = recent.get(&self.executable) {
            return *refusal;
        }
        let refusal = self
            .require()
            .await
            .err()
            .and_then(|code| (code == VERSION_UNSUPPORTED).then_some(VERSION_UNSUPPORTED));
        recent.insert(
            self.executable.clone(),
            (std::time::Instant::now(), refusal),
        );
        refusal
    }

    /// A bounded metadata probe through the shared process owner. This never
    /// starts a conversation and never receives an account's credential
    /// environment.
    pub(super) async fn require(&self) -> Result<MoveVersion, String> {
        let executable = resolve_provider_executable(&self.executable).map_err(|error| {
            MoveProbe::Version.failed(ProbeFailure::Lookup).record();
            error.code
        })?;
        let path = person_launch::search_path();
        let (program, script) = starting(&executable, path.as_deref()).map_err(|_| {
            MoveProbe::Version.failed(ProbeFailure::Lookup).record();
            "provider_executable_unavailable"
        })?;
        let mut command = CommandSpec::new(program);
        command.args(script).arg("--version").clear_env();
        if let Some(path) = path {
            command.env("PATH", path);
        }
        let version = MoveProbe::Version
            .read(&mut command, Duration::from_secs(3), 4096, printed_version)
            .await
            .map_err(ProbeError::record)?;
        self.move_version(version, BACKGROUND_PROVABLE)
            .ok_or_else(|| VERSION_UNSUPPORTED.into())
    }

    fn move_version(&self, version: [u64; 3], provable: bool) -> Option<MoveVersion> {
        if version < self.minimum {
            None
        } else if version < self.background_from {
            Some(MoveVersion::TerminalOnly)
        } else {
            provable.then_some(MoveVersion::Background)
        }
    }
}

/// The exact version a program printed, if it printed one.
fn printed_version(output: &[u8]) -> Option<[u64; 3]> {
    let version = std::str::from_utf8(output)
        .ok()?
        .split_whitespace()
        .next()?;
    let parts = version
        .split('.')
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    <[u64; 3]>::try_from(parts).ok()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    #[cfg(unix)]
    #[test]
    fn approval_probe_reads_both_streams_once_per_installation() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("omp");
        let id = dure_app::ProviderIdV1::new("oh-my-pi").unwrap();
        for (help, expected, count) in [
            ("--approval-mode=mode >&2", Some(true), 1),
            ("--resume", Some(false), 2),
            ("other", None, 3),
        ] {
            crate::fixture_executable::write_fixture_executable(
                &path,
                format!(
                    r#"#!/bin/sh
echo probe >> "$0.log"
echo {help}
"#
                ),
            );
            for _ in 0..2 {
                assert_eq!(approval_at(&id, &path), expected);
            }
            assert_eq!(
                fs::read_to_string(path.with_extension("log"))
                    .unwrap()
                    .lines()
                    .count(),
                count
            );
        }
    }

    /// A provider gets this backend's environment without the backend's own
    /// session and Hmux variables, and the usage check's renewal the same.
    #[test]
    fn a_provider_gets_the_environment_without_the_backends_own_variables() {
        let variables = [
            ("PATH", "/usr/bin"),
            ("ANTHROPIC_BASE_URL", "https://example.test"),
            ("HMUX", "1"),
            ("HMUX_SESSION", "s"),
            ("DURE_HOME", "/home/person/.dure"),
            ("CLAUDE_PID", "42"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE", "0"),
            ("DISABLE_AUTOUPDATER", "1"),
        ]
        .map(|(name, value)| (OsString::from(name), OsString::from(value)));
        assert_eq!(
            provider_environment_of(variables.into_iter()),
            BTreeMap::from([
                (
                    "ANTHROPIC_BASE_URL".to_owned(),
                    "https://example.test".to_owned()
                ),
                ("PATH".to_owned(), "/usr/bin".to_owned()),
            ])
        );
    }

    #[test]
    fn project_move_version_requires_known_supported_cross_project_resume() {
        use MoveVersion::{Background, TerminalOnly};
        let range = ProviderVersionRange {
            executable: "claude".into(),
            minimum: [2, 1, 223],
            background_from: [2, 1, 285],
        };
        for (output, answer) in [
            ("2.1.223 (Claude Code)", Some(TerminalOnly)),
            ("2.1.284 (Claude Code)", Some(TerminalOnly)),
            ("2.1.285 (Claude Code)", Some(Background)),
            ("3.0.0", Some(Background)),
            ("2.1.222 (Claude Code)", None),
            ("1.9.999", None),
        ] {
            let version = printed_version(output.as_bytes()).unwrap();
            assert_eq!(range.move_version(version, true), answer, "{output}");
            // Where the process table can't be read, nothing proves it.
            assert_eq!(
                range.move_version(version, false),
                answer.filter(|answer| *answer == TerminalOnly),
                "{output}"
            );
        }
        for output in [
            "",
            "unknown",
            "2.1",
            "2.1.223-dev",
            "999999999999999999999.0.0",
        ] {
            assert_eq!(printed_version(output.as_bytes()), None, "{output}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolution_distinguishes_absent_unusable_and_unobserved_without_running_commands() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().as_os_str();
        let missing = resolve_on_path("provider", Some(path)).unwrap_err();
        assert_eq!(
            missing.details.unwrap()["reasonCode"],
            "provider_executable_not_found"
        );
        let unset = resolve_on_path("provider", None).unwrap_err();
        assert_eq!(
            unset.details.unwrap()["reasonCode"],
            "provider_executable_path_missing"
        );
        let executable = root.path().join("provider");
        fs::write(&executable, "not executed").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
        let unusable = resolve_on_path("provider", Some(path)).unwrap_err();
        assert_eq!(
            unusable.details.unwrap()["reasonCode"],
            "provider_executable_not_executable"
        );
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(resolve_on_path("provider", Some(path)).unwrap(), executable);
        assert_eq!(
            resolve_on_path(executable.to_str().unwrap(), None).unwrap(),
            executable
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_install_resolves_to_its_stable_path_entry_across_upgrades() {
        // Homebrew casks and the native installers put a stable PATH symlink in
        // front of a versioned directory and remove that directory on upgrade.
        // A launch recipe recorded from the resolved path must survive that.
        let root = tempfile::tempdir().unwrap();
        let install = |version: &str| {
            let directory = root.path().join("versions").join(version);
            fs::create_dir_all(&directory).unwrap();
            let executable = directory.join("provider");
            fs::write(&executable, "not executed").unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            executable
        };
        let bin = root.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let stable = bin.join("provider");
        std::os::unix::fs::symlink(install("1.0.0"), &stable).unwrap();

        let recorded = resolve_on_path("provider", Some(bin.as_os_str())).unwrap();
        assert_eq!(recorded, stable);
        assert_eq!(
            resolve_on_path(stable.to_str().unwrap(), None).unwrap(),
            stable
        );

        let upgraded = install("1.0.1");
        fs::remove_dir_all(root.path().join("versions/1.0.0")).unwrap();
        fs::remove_file(&stable).unwrap();
        std::os::unix::fs::symlink(&upgraded, &stable).unwrap();
        assert_eq!(
            resolve_on_path(recorded.to_str().unwrap(), None).unwrap(),
            stable,
            "the recorded program must still resolve after the upgrade"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_later_executable_wins_but_failed_lookup_is_never_reported_as_missing() {
        let root = tempfile::tempdir().unwrap();
        let unknown = root.path().join("unknown");
        fs::create_dir(&unknown).unwrap();
        std::os::unix::fs::symlink("provider", unknown.join("provider")).unwrap();
        let ready = root.path().join("ready");
        fs::create_dir(&ready).unwrap();
        let path = std::env::join_paths([&unknown, &ready]).unwrap();
        let failure = resolve_on_path("provider", Some(&path)).unwrap_err();
        assert_eq!(
            failure.details.unwrap()["reasonCode"],
            "provider_executable_lookup_failed"
        );
        fs::write(ready.join("provider"), "not executed").unwrap();
        fs::set_permissions(ready.join("provider"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            resolve_on_path("provider", Some(&path)).unwrap(),
            ready.join("provider")
        );
        assert_eq!(
            resolve_on_path("relative/provider", Some(&path))
                .unwrap_err()
                .code,
            "workflow_provider_plan_invalid"
        );
    }
}
