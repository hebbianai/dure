//! Settings → Backends' Update. The app's own channel CLI runs
//! `dure backend update <ID> --json`, which installs this release on the host
//! the profile reaches through that profile's pinned files alone and pins the
//! profile again. Each stage line it prints on stderr reaches the window that
//! asked; its report or refusal is the answer.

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
const STAGES: [&str; 4] = ["download", "install", "connect", "check"];
const MAX_MESSAGE_CHARS: usize = 2_048;
const API_VERSION: &str = "dure.backend-install/v1";

/// Profiles with an update running in this app, so a second Update of the
/// same backend from another window waits for the first.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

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
                "resolve home for the Dure backend update failed",
            )
        })?;
        let cli = required_channel_cli(&channel, &home)
            .map_err(|message| refusal("backend_update_cli_unavailable", message))?;
        let (app_root, _) = crate::app_home::app_root_resolution()
            .map_err(|message| refusal("backend_update_cli_unavailable", message))?;
        update_backend(
            &update_command(&cli, &channel, &app_root, &profile_id)?,
            BACKEND_UPDATE_TIMEOUT,
            |stage| {
                // A window that closed stops listening; the update goes on.
                let _ = on_stage.send(stage);
            },
        )
    })
    .await
    .map_err(|error| {
        refusal(
            "backend_update_failed",
            format!("Dure backend update task failed: {error}"),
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
            "this backend is already updating",
        ));
    }
    Ok(Running(profile_id.to_string()))
}

fn update_command(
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
        .args(["backend", "update", profile_id, "--json"])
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
            Err(refusal(
                &error.code,
                error
                    .message
                    .chars()
                    .take(MAX_MESSAGE_CHARS)
                    .collect::<String>(),
            ))
        }
        _ => Err(exited()),
    }
}

#[cfg(test)]
#[path = "backend_update_tests.rs"]
mod tests;
