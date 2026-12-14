//! Settings → Backends' Update and Re-pin. The app's own channel CLI runs
//! `dure backend update <ID> --json`, which installs this release on the host
//! the profile reaches through that profile's pinned files alone and pins the
//! profile again, or `dure backend repin <ID> --json`, which only pins it to
//! the backend now running there (#1932). Each stage line the update prints on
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
const BACKEND_UPDATE_TIMEOUT: Duration = Duration::from_secs(90 * 60);
/// Above the CLI's own deadlines for reading the host's backend and asking it.
const BACKEND_REPIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const STAGES: [&str; 4] = ["download", "install", "connect", "check"];
const MAX_MESSAGE_CHARS: usize = 2_048;
const API_VERSION: &str = "dure.backend-install/v1";
const PROFILES_API_VERSION: &str = "dure.backend-profiles/v1";

/// Profiles with an update or a re-pin running in this app, so a second one
/// of the same backend from another window waits for the first.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// What Settings → Backends runs for a backend profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackendAction {
    Update,
    Repin,
}

impl BackendAction {
    fn subcommand(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Repin => "repin",
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Update => BACKEND_UPDATE_TIMEOUT,
            Self::Repin => BACKEND_REPIN_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct BackendUpdateStage {
    stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackendUpdated {
    version: String,
    previous_version: Option<String>,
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

#[tauri::command(async)]
pub(crate) async fn dure_backend_update(
    profile_id: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    run_action(BackendAction::Update, profile_id, move |command| {
        update_backend(command, BackendAction::Update.timeout(), |stage| {
            // A window that closed stops listening; the update goes on.
            let _ = on_stage.send(stage);
        })
    })
    .await
}

#[tauri::command(async)]
pub(crate) async fn dure_backend_repin(profile_id: String) -> Result<(), BackendUpdateError> {
    run_action(BackendAction::Repin, profile_id, repin_backend).await
}

/// Runs `action` for `profile_id` with this channel's CLI, one at a time per
/// profile in this app, reading the CLI's answer with `run`.
async fn run_action<T: Send + 'static>(
    action: BackendAction,
    profile_id: String,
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
        )?)
    })
    .await
    .map_err(|error| {
        refusal(
            "backend_update_failed",
            format!("Dure backend {} task failed: {error}", action.subcommand()),
        )
    })?
}

/// Held while `profile_id` updates; dropping it lets the next update start.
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
            "this backend is already updating or being pinned again",
        ));
    }
    Ok(Running(profile_id.to_string()))
}

fn backend_command(
    action: BackendAction,
    cli: &Path,
    channel: &str,
    app_root: &Path,
    profile_id: &str,
) -> Result<CommandSpec, BackendUpdateError> {
    if !valid_token(profile_id) {
        return Err(refusal(
            "backend_update_profile_invalid",
            "the backend profile identity is invalid",
        ));
    }
    let mut command = CommandSpec::new(cli);
    command
        .args(["backend", action.subcommand(), profile_id, "--json"])
        .env(crate::app_channel::APP_CHANNEL_ENV, channel)
        .capture_stderr(true);
    use_app_catalog(&mut command, app_root);
    Ok(command)
}

fn update_backend(
    command: &CommandSpec,
    timeout: Duration,
    mut on_stage: impl FnMut(BackendUpdateStage),
) -> Result<BackendUpdated, BackendUpdateError> {
    let mut read = 0;
    let output = hebbian_bounded_process::run_watching_stderr(
        command,
        timeout,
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
            format!("run Dure backend update failed: {}", error.stage()),
        )
    })?;
    if output.exceeded_limit {
        return Err(refusal(
            "backend_update_output_limit",
            "Dure backend update output exceeded its limit",
        ));
    }
    answer(output.status, &output.stdout)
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
    previous_release: Option<String>,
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

/// The update's report on stdout: the release now running, or the CLI's
/// refusal with its own code.
fn answer(status: ExitStatus, stdout: &[u8]) -> Result<BackendUpdated, BackendUpdateError> {
    let exited = || {
        refusal(
            "backend_update_failed",
            format!("Dure backend update exited with {status}"),
        )
    };
    let report: Report = serde_json::from_slice(stdout).map_err(|_| exited())?;
    if report.schema_version != 1 || report.api_version != API_VERSION {
        return Err(exited());
    }
    match (report.kind.as_str(), report.release, report.error) {
        ("dure.backend.update", Some(release), None)
            if status.success()
                && valid_token(&release.version)
                && report.previous_release.as_deref().is_none_or(valid_token) =>
        {
            Ok(BackendUpdated {
                version: release.version,
                previous_version: report.previous_release,
            })
        }
        ("dure.backend.install.error", None, Some(error))
            if !status.success() && valid_token(&error.code) =>
        {
            Err(cli_refusal(error))
        }
        _ => Err(exited()),
    }
}

/// Runs `dure backend repin <ID> --json`: its report says the profile now
/// pins the backend running there, or its refusal keeps the CLI's code.
fn repin_backend(command: &CommandSpec) -> Result<(), BackendUpdateError> {
    let output = hebbian_bounded_process::run(
        command,
        BackendAction::Repin.timeout(),
        MAX_INSTALL_OUTPUT_BYTES,
    )
    .map_err(|error| {
        refusal(
            "backend_update_process_failed",
            format!("run Dure backend repin failed: {}", error.stage()),
        )
    })?;
    if output.exceeded_limit {
        return Err(refusal(
            "backend_update_output_limit",
            "Dure backend repin output exceeded its limit",
        ));
    }
    repin_answer(output.status, &output.stdout)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesReport {
    schema_version: u32,
    api_version: String,
    kind: String,
    error: Option<ReportError>,
}

fn repin_answer(status: ExitStatus, stdout: &[u8]) -> Result<(), BackendUpdateError> {
    let exited = || {
        refusal(
            "backend_update_failed",
            format!("Dure backend repin exited with {status}"),
        )
    };
    let report: ProfilesReport = serde_json::from_slice(stdout).map_err(|_| exited())?;
    if report.schema_version != 1 || report.api_version != PROFILES_API_VERSION {
        return Err(exited());
    }
    match (report.kind.as_str(), report.error) {
        ("dure.backend_profiles.repin", None) if status.success() => Ok(()),
        ("dure.backend_profiles.error", Some(error))
            if !status.success() && valid_token(&error.code) =>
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
#[path = "backend_update_tests.rs"]
mod tests;
