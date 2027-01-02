//! Grok Build's reader for the account usage check (#4494).
//!
//! One program answers for the person's plan: `grok usage --json`. The same
//! program is also installed as `cursor-agent`, so the reader takes the first
//! of the two names that is this program, and never asks both: two names are
//! one login. An older program under either name is not asked at all, since it
//! can read `usage` as a prompt.
//!
//! Only the person's own login is read, in `~/.grok`, where the program keeps
//! it and renews it itself. Without a login file nothing is started. The
//! schedule, the account catalog and the owner-only cache are the shared
//! check's (`collector`).

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hebbian_bounded_process::{CommandFailure, CommandOutput, CommandSpec, OutputLimitAction};
use serde_json::Value;

use super::collector::{AccountUsageReader, UsageAccount};
use super::launch::{LaunchCommand, LaunchError, Launches};
use super::{GrokUsageReading, StoredLoginStamp, credential_file_stamp};
use crate::login_usage::{GROK_NOT_SIGNED_IN, GROK_UNAVAILABLE_HERE};

const PROVIDER: &str = "grok";
/// The names the program is installed under, in the order they are tried.
pub const PROGRAMS: [&str; 2] = ["grok", "cursor-agent"];
/// The first major version whose `usage --json` and model catalog apply.
const FIRST_SUPPORTED_MAJOR: u32 = 2;
const LOGIN_FILE: &str = "auth.json";
/// Environment variable that stops Grok Build from self-updating during a
/// bounded read.
pub const DISABLE_AUTOUPDATER_ENV: (&str, &str) = ("GROK_DISABLE_AUTOUPDATER", "1");
/// Variables that would sign the program in some other way than the login
/// this check is compared by, or move its folder.
const LOGIN_ENVIRONMENT_PREFIXES: [&str; 3] = ["GROK_", "XAI_", "CURSOR_"];
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
/// The program asks its service for the plan and may renew its login first.
/// Generous: a run ended between the service's answer and the program storing
/// the renewed login would sign the person out.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_TEXT_CHARS: usize = 128;
const UNRECOGNIZED: &str = "grok_usage_unrecognized";
const UNAVAILABLE: &str = "grok_usage_unavailable";

/// Grok Build's usage reader, which finds the program as `L` does.
pub struct GrokUsage<L>(PhantomData<fn() -> L>);

impl<L: Launches + Send + Sync + 'static> AccountUsageReader for GrokUsage<L> {
    const PROVIDER: &'static str = PROVIDER;
    const CACHE_FILE_NAME: &'static str = crate::login_usage::GROK_USAGE_CHECK;
    // Not a refusal: grok_usage_home_unavailable
    const HOME_UNAVAILABLE: &'static str = "grok_usage_home_unavailable";
    // Not a refusal: grok_usage_credential_unavailable
    const CREDENTIAL_UNAVAILABLE: &'static str = "grok_usage_credential_unavailable";
    const READS_REGISTERED_LOGINS: bool = false;
    type Reading = GrokUsageReading;
    /// The programs found under the names it goes by.
    type Context = Vec<LaunchCommand>;
    type Login = StoredLoginStamp;
    type Renewal = ();

    fn default_directory(home: &Path) -> PathBuf {
        default_login_directory(home)
    }

    async fn prepare(home: &Path) -> Result<Self::Context, &'static str> {
        require_login_file(&Self::default_directory(home))?;
        let mut programs = Vec::new();
        for program in PROGRAMS {
            match L::launch_command(program, home).await {
                Ok(command) => programs.push(command),
                Err(LaunchError::Unavailable) => {}
                Err(LaunchError::Failed) => return Err("grok_usage_environment_failed"),
            }
        }
        if programs.is_empty() {
            return Err(GROK_UNAVAILABLE_HERE);
        }
        Ok(programs)
    }

    async fn login<'a>(_account: &'a UsageAccount, directory: &'a Path) -> Self::Login {
        credential_file_stamp(&directory.join(LOGIN_FILE))
    }

    async fn read<'a>(
        programs: &'a Self::Context,
        home: &'a Path,
        _account: &'a UsageAccount,
        directory: &'a Path,
    ) -> Result<Self::Reading, &'static str> {
        require_login_file(directory)?;
        let (programs, home) = (programs.clone(), home.to_path_buf());
        tokio::task::spawn_blocking(move || read_plan(&programs, &home))
            .await
            .map_err(|_| "grok_usage_read_failed")?
    }
}

/// Whether Grok Build's default login file (`~/.grok/auth.json`) exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrokLoginFile {
    Present,
    Missing,
    Unreadable,
}

/// Checks whether the default login file exists under `directory` without
/// starting the program.
pub fn check_login_file(directory: &Path) -> GrokLoginFile {
    match std::fs::metadata(directory.join(LOGIN_FILE)) {
        Ok(file) if file.is_file() => GrokLoginFile::Present,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => GrokLoginFile::Missing,
        _ => GrokLoginFile::Unreadable,
    }
}

/// Never start the program to look for a login that is not there.
fn require_login_file(directory: &Path) -> Result<(), &'static str> {
    match check_login_file(directory) {
        GrokLoginFile::Present => Ok(()),
        GrokLoginFile::Missing => Err(GROK_NOT_SIGNED_IN),
        GrokLoginFile::Unreadable => Err("grok_usage_login_unreadable"),
    }
}

/// Outcome when no candidate in [`PROGRAMS`] answered as Grok Build 2.x.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrokUnsupportedPrograms {
    /// Every inspected candidate was proven absent or an older version; none
    /// failed to look up or answer `--version`.
    OlderOrMissing,
    /// At least one candidate could not be looked up or failed to answer
    /// `--version`, so absence or an older version is not proven.
    CheckFailed,
}

/// Shared decision rule for choosing the first supported Grok Build 2.x
/// executable across [`PROGRAMS`] (#4494, #4615).
#[derive(Clone, Copy, Debug, Default)]
pub struct GrokProgramProbe {
    saw_unsupported: bool,
    saw_failure: bool,
}

impl GrokProgramProbe {
    pub fn record_unsupported(&mut self) {
        self.saw_unsupported = true;
    }

    pub fn record_failure(&mut self) {
        self.saw_failure = true;
    }

    pub fn saw_unsupported(&self) -> bool {
        self.saw_unsupported
    }

    pub fn saw_failure(&self) -> bool {
        self.saw_failure
    }

    pub fn finish(self) -> GrokUnsupportedPrograms {
        if self.saw_failure {
            GrokUnsupportedPrograms::CheckFailed
        } else {
            GrokUnsupportedPrograms::OlderOrMissing
        }
    }
}

fn read_plan(programs: &[LaunchCommand], home: &Path) -> Result<GrokUsageReading, &'static str> {
    let program = supported_program(programs, home)?;
    let output = run(program, home, &["usage", "--json"], READ_TIMEOUT)?;
    if !output.status.success() {
        // It says so in words only.
        let signed_out = String::from_utf8_lossy(&output.stderr).contains("Not signed in");
        return Err(if signed_out {
            GROK_NOT_SIGNED_IN
        } else {
            UNAVAILABLE
        });
    }
    let mut reading = parse_usage(&output.stdout)?;
    // Whose plan it is: the reading stands without it.
    reading.email = run(program, home, &["about", "--json"], READ_TIMEOUT)
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok())
        .and_then(|about| text(&about, "userEmail"));
    Ok(reading)
}

/// The first program that has `usage --json`. That there is none is said only
/// once each one named another version: one that could not be asked, as on a
/// busy computer, fails this check alone and the last reading stays.
fn supported_program<'a>(
    programs: &'a [LaunchCommand],
    home: &Path,
) -> Result<&'a LaunchCommand, &'static str> {
    let mut probe = GrokProgramProbe::default();
    let mut last_error = UNAVAILABLE;
    for program in programs {
        match run(program, home, &["--version"], VERSION_TIMEOUT) {
            Ok(output) if !output.status.success() => {
                probe.record_failure();
                last_error = UNAVAILABLE;
            }
            Ok(output) => {
                if supported_version(&String::from_utf8_lossy(&output.stdout)) {
                    return Ok(program);
                }
                probe.record_unsupported();
            }
            Err(code) => {
                probe.record_failure();
                last_error = code;
            }
        }
    }
    Err(match probe.finish() {
        GrokUnsupportedPrograms::OlderOrMissing => GROK_UNAVAILABLE_HERE,
        GrokUnsupportedPrograms::CheckFailed => last_error,
    })
}

/// Where Grok Build stores the person's default login (`~/.grok`).
pub fn default_login_directory(home: &Path) -> PathBuf {
    home.join(".grok")
}

/// Grok Build's default login file (`~/.grok/auth.json`).
pub fn default_login_file(home: &Path) -> PathBuf {
    default_login_directory(home).join(LOGIN_FILE)
}

/// `grok 2.0.25 (d45bc0d81417, …) [unified]`, under every name it goes by. An
/// older `cursor-agent` prints a date.
pub fn supported_version(printed: &str) -> bool {
    printed
        .trim_start()
        .strip_prefix("grok ")
        .and_then(|version| version.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major >= FIRST_SUPPORTED_MAJOR)
}

/// Runs the program outside any project, on the person's own login. The run
/// owns its process group: its exit, the deadline or too much output ends
/// everything in it.
fn run(
    program: &LaunchCommand,
    home: &Path,
    arguments: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, &'static str> {
    hebbian_bounded_process::run(
        &plan_command(program, home, arguments),
        timeout,
        MAX_OUTPUT_BYTES,
    )
    .map_err(|failure| match failure {
        // Not a refusal: grok_usage_timeout
        CommandFailure::Timeout(_) => "grok_usage_timeout",
        CommandFailure::OutputLimit => "grok_usage_output_too_large",
        CommandFailure::Spawn | CommandFailure::ProgramNotFound | CommandFailure::Blocked => {
            "grok_usage_spawn_failed"
        }
        _ => "grok_usage_read_failed",
    })
}

pub fn names_login_environment(name: &str, any_case: bool) -> bool {
    LOGIN_ENVIRONMENT_PREFIXES.iter().any(|prefix| {
        name.get(..prefix.len()).is_some_and(|start| {
            start == *prefix || (any_case && start.eq_ignore_ascii_case(prefix))
        })
    })
}

fn plan_command(program: &LaunchCommand, home: &Path, arguments: &[&str]) -> CommandSpec {
    let mut command = CommandSpec::new(&program.executable);
    command.clear_env();
    for (key, value) in &program.environment {
        // Windows names a variable without regard to case.
        if !names_login_environment(key, cfg!(windows)) {
            command.env(key, value);
        }
    }
    let (disable_key, disable_value) = DISABLE_AUTOUPDATER_ENV;
    command
        .env("HOME", home)
        // A check never installs a newer program.
        .env(disable_key, disable_value)
        .args(arguments)
        .current_dir(home)
        // Only its words tell a login it cannot use. They are never kept.
        .capture_stderr(true)
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    command
}

/// The plan's use in the program's answer. Anything but the shape below is
/// refused; nothing is guessed, and a report that says part of it failed is
/// not a reading.
///
/// ```text
/// { "status": "ok", "plan": …, "period": "weekly" | "monthly" | … | null,
///   "usedPercent": number, "resetsAt": RFC 3339 | null,
///   "payAsYouGo": { "mode": …, … } | null, "partialFailure": null }
/// ```
fn parse_usage(stdout: &[u8]) -> Result<GrokUsageReading, &'static str> {
    let report: Value = serde_json::from_slice(stdout).map_err(|_| UNRECOGNIZED)?;
    match report.get("status").and_then(Value::as_str) {
        Some("ok") => {}
        Some(_) => return Err(UNAVAILABLE),
        None => return Err(UNRECOGNIZED),
    }
    if report
        .get("partialFailure")
        .is_some_and(|failure| !failure.is_null())
    {
        return Err("grok_usage_partial");
    }
    let used_percent = report
        .get("usedPercent")
        .and_then(Value::as_f64)
        .filter(|used| used.is_finite() && *used >= 0.0)
        .ok_or(UNRECOGNIZED)?;
    let resets_at = match report.get("resetsAt") {
        None | Some(Value::Null) => None,
        Some(at) => Some(
            at.as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .and_then(|at| u64::try_from(at.timestamp()).ok())
                .ok_or(UNRECOGNIZED)?,
        ),
    };
    Ok(GrokUsageReading {
        email: None,
        plan: text(&report, "plan"),
        period: text(&report, "period"),
        used_percent: Some(used_percent),
        resets_at,
        unlimited_past_plan: report
            .pointer("/payAsYouGo/mode")
            .and_then(Value::as_str)
            .is_some_and(|mode| mode == "unlimited"),
    })
}

/// A short, non-empty text field.
fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.chars().count() <= MAX_TEXT_CHARS)
        .map(str::to_string)
}

#[cfg(test)]
mod tests;
