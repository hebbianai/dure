//! What the app runs for a backend profile with its own channel CLI. Settings
//! → Backends sets one up on an SSH Host (`dure backend install <ID> --host
//! <HOST> --json`, which installs this release there and pins a profile
//! linked to that Host), updates one (`dure backend update <ID> --json`,
//! through that profile's pinned files alone) and pins one again (`dure
//! backend repin <ID> --json`, #1932). Removing a Host takes its profile out
//! (`dure profiles remove <ID> --json`). Each stage line an install prints on
//! stderr reaches the window that asked; its report or refusal is the answer.

use super::{required_channel_cli, use_app_catalog, valid_token, MAX_INSTALL_OUTPUT_BYTES};
use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::Mutex;
use std::time::Duration;
use tauri::ipc::Channel;

/// Above the sum of the CLI's own step deadlines (download, install,
/// readiness, pin), so the CLI ends every slow step itself and can roll back.
/// This only ends a CLI that hangs.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(90 * 60);
/// Above the CLI's own deadlines for reading the host's backend and asking it.
const REPIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Removing a profile connects to nothing.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(60);
const STAGES: [&str; 4] = ["download", "install", "connect", "check"];
const MAX_MESSAGE_CHARS: usize = 2_048;
const INSTALL_API: Reports = Reports {
    api_version: "dure.backend-install/v1",
    error_kind: "dure.backend.install.error",
};
const PROFILES_API: Reports = Reports {
    api_version: "dure.backend-profiles/v1",
    error_kind: "dure.backend_profiles.error",
};

/// Profiles with an action running in this app, so a second one for the same
/// backend from another window waits for the first.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// What the app runs for a backend profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackendAction {
    Setup,
    Update,
    Repin,
    Remove,
}

/// The reports of one CLI command family: their API, and the kind of a
/// refusal.
#[derive(Clone, Copy)]
struct Reports {
    api_version: &'static str,
    error_kind: &'static str,
}

impl BackendAction {
    /// The CLI's words before the profile ID.
    fn command(self) -> [&'static str; 2] {
        match self {
            Self::Setup => ["backend", "install"],
            Self::Update => ["backend", "update"],
            Self::Repin => ["backend", "repin"],
            Self::Remove => ["profiles", "remove"],
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Setup | Self::Update => INSTALL_TIMEOUT,
            Self::Repin => REPIN_TIMEOUT,
            Self::Remove => REMOVE_TIMEOUT,
        }
    }

    /// The reports it prints, and the kind of the one that says it was done.
    fn reports(self) -> (Reports, &'static str) {
        match self {
            Self::Setup => (INSTALL_API, "dure.backend.install"),
            Self::Update => (INSTALL_API, "dure.backend.update"),
            Self::Repin => (PROFILES_API, "dure.backend_profiles.repin"),
            Self::Remove => (PROFILES_API, "dure.backend_profiles.remove"),
        }
    }

    /// Whether it installs a release, so its report names it.
    fn installs(self) -> bool {
        matches!(self, Self::Setup | Self::Update)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct BackendUpdateStage {
    stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct BackendUpdated {
    version: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct BackendUpdateError {
    code: String,
    message: String,
}

fn refusal(code: &str, message: impl Into<String>) -> BackendUpdateError {
    BackendUpdateError {
        code: code.to_string(),
        message: message.into(),
    }
}

/// Sets up the Dure backend of this release on app SSH Host `host_id`, as
/// backend profile `profile_id`, linked to that Host.
#[tauri::command(async)]
pub(crate) async fn dure_backend_setup(
    host_id: String,
    profile_id: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    installed(
        BackendAction::Setup,
        profile_id,
        Some(host_id),
        on_stage,
    )
    .await
}

#[tauri::command(async)]
pub(crate) async fn dure_backend_update(
    profile_id: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    installed(BackendAction::Update, profile_id, None, on_stage).await
}

#[tauri::command(async)]
pub(crate) async fn dure_backend_repin(profile_id: String) -> Result<(), BackendUpdateError> {
    run_action(BackendAction::Repin, profile_id, None, |command| {
        run_command(BackendAction::Repin, command, |_| {}).map(drop)
    })
    .await
}

/// Takes SSH profile `profile_id` out of this computer's backend profiles,
/// with its link to a Host; the backend on that host keeps running.
#[tauri::command(async)]
pub(crate) async fn dure_backend_profile_remove(
    profile_id: String,
) -> Result<(), BackendUpdateError> {
    run_action(BackendAction::Remove, profile_id, None, |command| {
        run_command(BackendAction::Remove, command, |_| {}).map(drop)
    })
    .await
}

/// Runs an action that installs a release, passing each stage on to the
/// window that asked; answers the release now running.
async fn installed(
    action: BackendAction,
    profile_id: String,
    host_id: Option<String>,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    run_action(action, profile_id, host_id, move |command| {
        let version = run_command(action, command, |stage| {
            // A window that closed stops listening; the install goes on.
            let _ = on_stage.send(stage);
        })?;
        version
            .map(|version| BackendUpdated { version })
            .ok_or_else(|| exited(action, None))
    })
    .await
}

/// Runs `action` for `profile_id` with this channel's CLI, one at a time per
/// profile in this app, reading the CLI's answer with `run`.
async fn run_action<T: Send + 'static>(
    action: BackendAction,
    profile_id: String,
    host_id: Option<String>,
    run: impl FnOnce(&CommandSpec) -> Result<T, BackendUpdateError> + Send + 'static,
) -> Result<T, BackendUpdateError> {
    tauri::async_runtime::spawn_blocking(move || {
        let _running = claim(&profile_id)?;
        let channel = crate::app_channel::current_name().map_err(|error| {
            refusal(
                "backend_update_cli_unavailable",
                format!("resolve Dure app channel failed: {error}"),
            )
        })?;
        let home = dirs::home_dir().ok_or_else(|| {
            refusal(
                "backend_update_cli_unavailable",
                "resolve home for the Dure backend command failed",
            )
        })?;
        let cli = required_channel_cli(&channel, &home)
            .map_err(|message| refusal("backend_update_cli_unavailable", message))?;
        let (app_root, _) = crate::app_home::app_root_resolution()
            .map_err(|message| refusal("backend_update_cli_unavailable", message))?;
        run(&backend_command(
            action,
            &cli,
            &channel,
            &app_root,
            &profile_id,
            host_id.as_deref(),
        )?)
    })
    .await
    .map_err(|error| {
        refusal(
            "backend_update_failed",
            format!("Dure {} task failed: {error}", action.command().join(" ")),
        )
    })?
}

/// Held while `profile_id` runs an action; dropping it lets the next start.
struct Running(String);

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.0);
    }
}

fn claim(profile_id: &str) -> Result<Running, BackendUpdateError> {
    let mut running = RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !running.insert(profile_id.to_string()) {
        return Err(refusal(
            "backend_update_running",
            "this backend is already being set up, updated, pinned again or removed",
        ));
    }
    Ok(Running(profile_id.to_string()))
}

/// `host_id` is the app SSH Host a set-up links the profile to; only Set up
/// takes one, and it must.
fn backend_command(
    action: BackendAction,
    cli: &Path,
    channel: &str,
    app_root: &Path,
    profile_id: &str,
    host_id: Option<&str>,
) -> Result<CommandSpec, BackendUpdateError> {
    if !valid_token(profile_id) {
        return Err(refusal(
            "backend_update_profile_invalid",
            "the backend profile identity is invalid",
        ));
    }
    let mut command = CommandSpec::new(cli);
    command.args(action.command()).arg(profile_id);
    match (action, host_id) {
        // An ID the app makes, which never reads as an option.
        (BackendAction::Setup, Some(host_id))
            if crate::ssh::accepted::valid_host_id(host_id) && !host_id.starts_with('-') =>
        {
            command.args(["--host", host_id]);
        }
        (BackendAction::Setup, _) | (_, Some(_)) => {
            return Err(refusal(
                "backend_update_host_invalid",
                "the SSH Host identity is invalid",
            ));
        }
        (_, None) => {}
    }
    command
        .arg("--json")
        .env(crate::app_channel::APP_CHANNEL_ENV, channel)
        .capture_stderr(true);
    use_app_catalog(&mut command, app_root);
    Ok(command)
}

/// Runs the command, passing on each stage line it prints, and reads its
/// answer: the release it installed for an action that installs one.
fn run_command(
    action: BackendAction,
    command: &CommandSpec,
    mut on_stage: impl FnMut(BackendUpdateStage),
) -> Result<Option<String>, BackendUpdateError> {
    let mut read = 0;
    let output = hebbian_bounded_process::run_watching_stderr(
        command,
        action.timeout(),
        MAX_INSTALL_OUTPUT_BYTES,
        |stderr| {
            let complete = stderr
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |end| end + 1);
            stderr[read..complete]
                .split(|byte| *byte == b'\n')
                .filter_map(progress_stage)
                .for_each(&mut on_stage);
            read = complete;
        },
    )
    .map_err(|error| {
        refusal(
            "backend_update_process_failed",
            format!(
                "run Dure {} failed: {}",
                action.command().join(" "),
                error.stage()
            ),
        )
    })?;
    if output.exceeded_limit {
        return Err(refusal(
            "backend_update_output_limit",
            format!(
                "Dure {} output exceeded its limit",
                action.command().join(" ")
            ),
        ));
    }
    answer(action, output.status, &output.stdout)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgressLine {
    schema_version: u32,
    kind: String,
    stage: String,
    name: Option<String>,
}

/// A stage line the CLI printed, or None for anything else on stderr (a
/// runtime warning, say).
fn progress_stage(line: &[u8]) -> Option<BackendUpdateStage> {
    let line: ProgressLine = serde_json::from_slice(line).ok()?;
    let stage = STAGES.into_iter().find(|stage| *stage == line.stage)?;
    (line.schema_version == 1
        && line.kind == "dure.backend.install.progress"
        && line.name.as_deref().is_none_or(valid_token))
    .then_some(BackendUpdateStage {
        stage,
        name: line.name,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u32,
    api_version: String,
    kind: String,
    release: Option<Release>,
    error: Option<ReportError>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
}

#[derive(Deserialize)]
struct ReportError {
    code: String,
    message: String,
}

fn exited(action: BackendAction, status: Option<ExitStatus>) -> BackendUpdateError {
    let command = action.command().join(" ");
    refusal(
        "backend_update_failed",
        match status {
            Some(status) => format!("Dure {command} exited with {status}"),
            None => format!("Dure {command} did not report the release it installed"),
        },
    )
}

/// The report on stdout: done, with the release now running for an action
/// that installs one, or the CLI's refusal with its own code.
fn answer(
    action: BackendAction,
    status: ExitStatus,
    stdout: &[u8],
) -> Result<Option<String>, BackendUpdateError> {
    let exited = || exited(action, Some(status));
    let (reports, done) = action.reports();
    let report: Report = serde_json::from_slice(stdout).map_err(|_| exited())?;
    if report.schema_version != 1 || report.api_version != reports.api_version {
        return Err(exited());
    }
    match (report.kind.as_str(), report.release, report.error) {
        (kind, release, None) if kind == done && status.success() => match release {
            Some(release) if action.installs() && valid_token(&release.version) => {
                Ok(Some(release.version))
            }
            _ if !action.installs() => Ok(None),
            _ => Err(exited()),
        },
        (kind, None, Some(error))
            if kind == reports.error_kind && !status.success() && valid_token(&error.code) =>
        {
            Err(cli_refusal(error))
        }
        _ => Err(exited()),
    }
}

/// The CLI's own refusal, with its sentence bounded for the details.
fn cli_refusal(error: ReportError) -> BackendUpdateError {
    refusal(
        &error.code,
        error
            .message
            .chars()
            .take(MAX_MESSAGE_CHARS)
            .collect::<String>(),
    )
}

#[cfg(test)]
#[path = "backend_actions_tests.rs"]
mod tests;
