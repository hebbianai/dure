//! What the app runs for a backend profile with its own channel CLI. Settings
//! → Backends checks an SSH Host (`dure backend check <ID> --host <HOST>
//! --json`, which says whether an install would go ahead and the room it
//! needs; a CLI from before it refuses the command instead of installing),
//! sets one up there (`dure backend install <ID> --host <HOST> --json`, which
//! installs this release and pins a profile linked to that Host), updates one
//! (`dure backend update <ID> --json`, through that profile's pinned files
//! alone) and pins one again: to the backend that replaced the one it pinned
//! (`dure backend repin <ID> --json`, #1932), by itself after another
//! computer updated it (`--if-updated`, which pins only the same install on
//! the same or a newer release, #1995), or, for a profile left pinning no
//! host key, to the keys the app trusts for its Host now
//! (`dure profiles add <ID> --host <HOST> --json`, #2232).
//! Removing a Host takes its profile out (`dure profiles remove <ID> --json`).
//! Removing a backend from its server (#2245) first reads what that would stop,
//! delete and leave (`dure backend remove <ID> --json`), and carries out exactly
//! that plan by its token (`--plan <TOKEN>`).
//! Each stage line an install or a removal prints on stderr reaches the window
//! that asked; its report or refusal is the answer.

use super::{required_channel_cli, use_app_catalog, valid_token, MAX_INSTALL_OUTPUT_BYTES};
use crate::dure_backend_transport::DureBackendTransportState;
use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;

/// Above the sum of the CLI's own step deadlines (download, install,
/// readiness, pin), so the CLI ends every slow step itself and can roll back.
/// This only ends a CLI that hangs.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(90 * 60);
/// Above the CLI's own deadlines for reading the host's backend and asking it.
const REPIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Removing a profile connects to nothing.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(60);
/// Above the CLI's own deadlines for reading the host and the release.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Above the CLI's own deadline for a removal, with the plan it reads again
/// before it.
const REMOVAL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// A plan names every agent and worktree there.
const MAX_REMOVAL_OUTPUT_BYTES: usize = 1024 * 1024;
const INSTALL_PROGRESS: Progress = Progress {
    kind: "dure.backend.install.progress",
    stages: &["download", "install", "connect", "check"],
};
const REMOVAL_PROGRESS: Progress = Progress {
    kind: "dure.backend.remove.progress",
    stages: &[
        "settings",
        "service",
        "phones",
        "backend",
        BACKEND_STOPPED_STAGE,
    ],
};
/// The removal's step that begins once the backend has stopped. It waits for
/// what still runs from the release there, this app's own links included.
const BACKEND_STOPPED_STAGE: &str = "files";
const MAX_MESSAGE_CHARS: usize = 2_048;
const INSTALL_API: Reports = Reports {
    api_version: "dure.backend-install/v1",
    error_kind: "dure.backend.install.error",
};
const REMOVAL_API: Reports = Reports {
    api_version: "dure.backend-remove/v1",
    error_kind: "dure.backend.remove.error",
};
const PROFILES_API: Reports = Reports {
    api_version: "dure.backend-profiles/v1",
    error_kind: "dure.backend_profiles.error",
};

/// Profiles with an action running in this app, so a second one for the same
/// backend, from another window or the backends watch, waits for the first.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Told each time an action ends, for a removal waiting on it.
static ENDED: Condvar = Condvar::new();

/// What the app runs for a backend profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackendAction {
    Check,
    Setup,
    Update,
    Repin,
    RepinIfUpdated,
    PinAgain,
    /// Takes the profile out here; the backend stays on its server.
    Remove,
    RemovalPlan,
    /// Pauses the schedules there and stops the agents a removal waits for,
    /// then gives the plan of what is left.
    StopForRemoval,
    /// Takes the backend off its server, then its profiles out here.
    RemoveBackend,
}

/// The stage lines of one CLI command family.
#[derive(Clone, Copy)]
struct Progress {
    kind: &'static str,
    stages: &'static [&'static str],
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
            Self::Check => ["backend", "check"],
            Self::Setup => ["backend", "install"],
            Self::Update => ["backend", "update"],
            Self::Repin | Self::RepinIfUpdated => ["backend", "repin"],
            Self::PinAgain => ["profiles", "add"],
            Self::Remove => ["profiles", "remove"],
            Self::RemovalPlan | Self::StopForRemoval | Self::RemoveBackend => ["backend", "remove"],
        }
    }

    /// The CLI's options after the profile ID, besides `--json`.
    fn options(self) -> &'static [&'static str] {
        match self {
            Self::RepinIfUpdated => &["--if-updated"],
            _ => &[],
        }
    }

    /// Whether it acts on an app SSH Host, which it names with `--host`.
    fn takes_host(self) -> bool {
        matches!(self, Self::Check | Self::Setup | Self::PinAgain)
    }

    /// Whether it changes the profile, so one at a time runs for it. A check
    /// and a removal's plan change nothing.
    fn claims(self) -> bool {
        !matches!(self, Self::Check | Self::RemovalPlan)
    }

    /// How long it waits for another action on the profile to end, rather
    /// than being refused: a removal waits out a re-pin the backends watch
    /// runs by itself, which it can't see coming.
    fn waits_for(self) -> Duration {
        match self {
            Self::Remove => REPIN_TIMEOUT,
            _ => Duration::ZERO,
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Setup | Self::Update => INSTALL_TIMEOUT,
            Self::Check | Self::RemovalPlan => CHECK_TIMEOUT,
            Self::StopForRemoval | Self::RemoveBackend => REMOVAL_TIMEOUT,
            Self::Repin | Self::RepinIfUpdated | Self::PinAgain => REPIN_TIMEOUT,
            Self::Remove => REMOVE_TIMEOUT,
        }
    }

    /// The reports it prints, and the kind of the one that says it was done.
    fn reports(self) -> (Reports, &'static str) {
        match self {
            Self::Check => (INSTALL_API, "dure.backend.install.check"),
            Self::Setup => (INSTALL_API, "dure.backend.install"),
            Self::Update => (INSTALL_API, "dure.backend.update"),
            Self::Repin | Self::RepinIfUpdated => (PROFILES_API, "dure.backend_profiles.repin"),
            Self::PinAgain => (PROFILES_API, "dure.backend_profiles.add"),
            Self::Remove => (PROFILES_API, "dure.backend_profiles.remove"),
            Self::RemovalPlan | Self::StopForRemoval => (REMOVAL_API, "dure.backend.remove.plan"),
            Self::RemoveBackend => (REMOVAL_API, "dure.backend.remove.done"),
        }
    }

    /// The stage lines it prints.
    fn progress(self) -> Progress {
        match self {
            Self::StopForRemoval => Progress {
                kind: REMOVAL_PROGRESS.kind,
                stages: &["schedules", "agents"],
            },
            Self::RemoveBackend => REMOVAL_PROGRESS,
            _ => INSTALL_PROGRESS,
        }
    }

    /// Whether a report of it done may come with exit 1: a check that found
    /// the host can't take the release ran, and says no, and so did a look at a
    /// backend that can't be removed now.
    fn done_on_refusal(self) -> bool {
        matches!(self, Self::Check | Self::RemovalPlan | Self::StopForRemoval)
    }

    fn max_output_bytes(self) -> usize {
        match self {
            Self::RemovalPlan | Self::StopForRemoval | Self::RemoveBackend => {
                MAX_REMOVAL_OUTPUT_BYTES
            }
            _ => MAX_INSTALL_OUTPUT_BYTES,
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
pub(crate) struct BackendUpdated {
    version: String,
}

/// What a check says of an SSH Host: the room the install needs there and
/// what is free, once it got that far, whether the host ends the user's
/// processes at logout while the user doesn't linger there (the install asks
/// it to first), and why the host can't take this release, if it can't.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackendSetupCheck {
    needed_bytes: Option<u64>,
    free_bytes: Option<u64>,
    stops_at_logout: bool,
    refusal: Option<BackendUpdateError>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackendUpdateError {
    code: String,
    message: String,
    /// Which case a refused sign-in was, for the app to word.
    #[serde(skip_serializing_if = "Option::is_none")]
    login: Option<RefusedLogin>,
    /// "refused" when the server showed another key than the trusted one.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_key: Option<String>,
    /// The releases an older-release refusal compared, for the row to name.
    #[serde(skip_serializing_if = "Option::is_none")]
    releases: Option<RefusedReleases>,
    /// How far a removal of a backend got, for its row to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    removal: Option<Box<StoppedRemoval>>,
}

/// A removal of a backend that didn't go through.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct StoppedRemoval {
    /// The last step it began; none means that nothing has changed.
    step: Option<&'static str>,
    /// The server's own code for why.
    reason: Option<String>,
    /// What a backend that still runs has lost by then.
    lost: Vec<LostPart>,
}

/// One thing a half removed backend has lost, with the command that brings it
/// back, for a person to copy. `there` is one to run on the server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct LostPart {
    what: String,
    command: Option<String>,
    #[serde(default)]
    there: bool,
}

/// Why a server took no key, and the key file others may open with the command
/// that closes it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefusedLogin {
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

/// What runs on the host now, and what this computer pinned there.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct RefusedReleases {
    running: String,
    pinned: String,
}

fn refusal(code: &str, message: impl Into<String>) -> BackendUpdateError {
    BackendUpdateError {
        code: code.to_string(),
        message: message.into(),
        login: None,
        server_key: None,
        releases: None,
        removal: None,
    }
}

/// Whether this release's backend would install on app SSH Host `host_id`
/// as backend profile `profile_id`, and the room it needs there. Nothing is
/// written, here or on the host.
#[tauri::command(async)]
pub(crate) async fn dure_backend_setup_check(
    host_id: String,
    profile_id: String,
) -> Result<BackendSetupCheck, BackendUpdateError> {
    run_action(BackendAction::Check, profile_id, Some(host_id), |command| {
        run_command(BackendAction::Check, command, |_| {}).map(checked)
    })
    .await
}

/// Sets up the Dure backend of this release on app SSH Host `host_id`, as
/// backend profile `profile_id`, linked to that Host.
#[tauri::command(async)]
pub(crate) async fn dure_backend_setup(
    app: tauri::AppHandle,
    host_id: String,
    profile_id: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    installed(
        app,
        BackendAction::Setup,
        profile_id,
        Some(host_id),
        on_stage,
    )
    .await
}

#[tauri::command(async)]
pub(crate) async fn dure_backend_update(
    app: tauri::AppHandle,
    profile_id: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    installed(app, BackendAction::Update, profile_id, None, on_stage).await
}

/// Pins profile `profile_id` to the backend now running on its host: a
/// person's Pin again.
#[tauri::command(async)]
pub(crate) async fn dure_backend_repin(profile_id: String) -> Result<(), BackendUpdateError> {
    repin(BackendAction::Repin, profile_id).await
}

/// What the backends watch runs by itself for a replaced backend: pins
/// profile `profile_id` again only when the CLI finds the install it pinned
/// there, on the same or a newer release, and refuses with the check that
/// failed otherwise. Its own command, so an app whose native side predates it
/// refuses it instead of pinning whatever runs there.
#[tauri::command(async)]
pub(crate) async fn dure_backend_repin_if_updated(
    profile_id: String,
) -> Result<(), BackendUpdateError> {
    repin(BackendAction::RepinIfUpdated, profile_id).await
}

async fn repin(action: BackendAction, profile_id: String) -> Result<(), BackendUpdateError> {
    run_action(action, profile_id, None, move |command| {
        run_command(action, command, |_| {}).map(drop)
    })
    .await
}

/// Pins backend profile `profile_id` again, from the keys the app trusts for
/// app SSH Host `host_id` now: the Host it is linked to, after its key was
/// withdrawn and the person accepted one again (#2232).
#[tauri::command(async)]
pub(crate) async fn dure_backend_pin_again(
    host_id: String,
    profile_id: String,
) -> Result<(), BackendUpdateError> {
    run_action(
        BackendAction::PinAgain,
        profile_id,
        Some(host_id),
        |command| run_command(BackendAction::PinAgain, command, |_| {}).map(drop),
    )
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

/// What removing the backend that profile `profile_id` reaches would stop,
/// delete and leave on its server, whether it can be removed now, and the token
/// that carries exactly that out. Only an explicit list asks the CLI to
/// pause schedules and stop those sessions before returning the new plan.
#[tauri::command(async)]
pub(crate) async fn dure_backend_removal_plan(
    webview: tauri::Webview,
    profile_id: String,
    stop_agents: Option<Vec<String>>,
    on_stage: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Value, BackendUpdateError> {
    let progress = on_stage.map(|id| id.channel_on(webview));
    let sessions = stop_agents.unwrap_or_default();
    let action = if sessions.is_empty() {
        BackendAction::RemovalPlan
    } else {
        BackendAction::StopForRemoval
    };
    run_action(action, profile_id, None, move |command| {
        let mut command = command.clone();
        if action == BackendAction::StopForRemoval {
            command.arg("--stop-agents");
            for id in sessions {
                command.arg(format!("--session={id}"));
            }
        }
        whole_report(action, &command, |stage| {
            if let Some(channel) = &progress {
                let _ = channel.send(stage);
            }
        })
    })
    .await
}

/// Takes the backend that profile `profile_id` reaches off its server, as the
/// plan that `token` stands for said, and then its profiles out here.
#[tauri::command(async)]
pub(crate) async fn dure_backend_remove(
    app: tauri::AppHandle,
    profile_id: String,
    token: String,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<Value, BackendUpdateError> {
    if !valid_token(&token) {
        return Err(refusal(
            "backend_remove_token_invalid",
            "that isn't the token of a removal's plan",
        ));
    }
    let removed = profile_id.clone();
    run_action(
        BackendAction::RemoveBackend,
        profile_id,
        None,
        move |command| {
            let mut command = command.clone();
            command.args(["--plan", &token]);
            whole_report(BackendAction::RemoveBackend, &command, |stage| {
                if stage.stage == BACKEND_STOPPED_STAGE {
                    let (app, removed) = (app.clone(), removed.clone());
                    tauri::async_runtime::spawn(async move {
                        use tauri::Manager as _;
                        let Ok(root) = crate::dure_backend_transport::app_root() else {
                            return;
                        };
                        if let Some(transport) = app.try_state::<DureBackendTransportState>() {
                            transport
                                .end_links_of_removed_backend(&root, &removed)
                                .await;
                        }
                    });
                }
                // A window that closed stops listening; the removal goes on.
                let _ = on_stage.send(stage);
            })
        },
    )
    .await
}

/// The whole of the report that says the action was done, for the window to
/// read.
fn whole_report(
    action: BackendAction,
    command: &CommandSpec,
    on_stage: impl FnMut(BackendUpdateStage),
) -> Result<Value, BackendUpdateError> {
    let output = run_to_end(action, command, on_stage)?;
    answer(action, output.status, &output.stdout)?;
    serde_json::from_slice(&output.stdout).map_err(|_| exited(action, Some(output.status)))
}

/// Runs an action that installs a release, passing each stage on to the
/// window that asked; answers the release now running.
async fn installed(
    app: tauri::AppHandle,
    action: BackendAction,
    profile_id: String,
    host_id: Option<String>,
    on_stage: Channel<BackendUpdateStage>,
) -> Result<BackendUpdated, BackendUpdateError> {
    let updated = run_action(action, profile_id.clone(), host_id, move |command| {
        let report = run_command(action, command, |stage| {
            // A window that closed stops listening; the install goes on.
            let _ = on_stage.send(stage);
        })?;
        installed_release(action, report)
    })
    .await?;
    // The install is done whatever becomes of this.
    tauri::async_runtime::spawn(async move {
        crate::hub::phone_answers::put_key_on_host(&app, &profile_id).await;
    });
    Ok(updated)
}

/// The release an install's report says is now running, or a failure when
/// it names none this app can take.
fn installed_release(
    action: BackendAction,
    report: Report,
) -> Result<BackendUpdated, BackendUpdateError> {
    report
        .release
        .filter(|release| valid_token(&release.version))
        .map(|release| BackendUpdated {
            version: release.version,
        })
        .ok_or_else(|| exited(action, None))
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
        let _running = action
            .claims()
            .then(|| claim(&profile_id, action.waits_for()))
            .transpose()?;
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
        ENDED.notify_all();
    }
}

/// Claims `profile_id` for one action, waiting up to `wait` for one under way
/// to end.
fn claim(profile_id: &str, wait: Duration) -> Result<Running, BackendUpdateError> {
    let deadline = Instant::now() + wait;
    let mut running = RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while running.contains(profile_id) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(refusal(
                "backend_update_running",
                "this backend is already being set up, updated, pinned again or removed",
            ));
        }
        running = ENDED
            .wait_timeout(running, left)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
    running.insert(profile_id.to_string());
    Ok(Running(profile_id.to_string()))
}

/// `host_id` is the app SSH Host a check or set-up acts on; only they take
/// one, and they must.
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
    command
        .args(action.command())
        .arg(profile_id)
        .args(action.options());
    match (action.takes_host(), host_id) {
        // An ID the app makes, which never reads as an option.
        (true, Some(host_id))
            if crate::ssh::accepted::valid_host_id(host_id) && !host_id.starts_with('-') =>
        {
            command.args(["--host", host_id]);
        }
        (false, None) => {}
        _ => {
            return Err(refusal(
                "backend_update_host_invalid",
                "the SSH Host identity is invalid",
            ));
        }
    }
    command
        .arg("--json")
        .env(crate::app_channel::APP_CHANNEL_ENV, channel)
        .capture_stderr(true);
    use_app_catalog(&mut command, app_root);
    Ok(command)
}

/// Runs the command, passing on each stage line it prints, and reads its
/// report that it was done (`answer`).
fn run_command(
    action: BackendAction,
    command: &CommandSpec,
    on_stage: impl FnMut(BackendUpdateStage),
) -> Result<Report, BackendUpdateError> {
    let output = run_to_end(action, command, on_stage)?;
    answer(action, output.status, &output.stdout)
}

/// Runs the command, passing on each stage line it prints.
fn run_to_end(
    action: BackendAction,
    command: &CommandSpec,
    mut on_stage: impl FnMut(BackendUpdateStage),
) -> Result<hebbian_bounded_process::CommandOutput, BackendUpdateError> {
    let mut read = 0;
    let output = hebbian_bounded_process::run_watching_stderr(
        command,
        action.timeout(),
        action.max_output_bytes(),
        |stderr| {
            let complete = stderr
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |end| end + 1);
            stderr[read..complete]
                .split(|byte| *byte == b'\n')
                .filter_map(|line| progress_stage(action.progress(), line))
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
    Ok(output)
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
fn progress_stage(progress: Progress, line: &[u8]) -> Option<BackendUpdateStage> {
    let line: ProgressLine = serde_json::from_slice(line).ok()?;
    let stage = known_stage(progress, &line.stage)?;
    (line.schema_version == 1
        && line.kind == progress.kind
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
    space: Option<Space>,
    /// A CLI from before #1948 doesn't say.
    #[serde(default)]
    stops_at_logout: bool,
    refusal: Option<ReportError>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Space {
    needed_bytes: u64,
    free_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportError {
    code: String,
    message: String,
    login: Option<RefusedLogin>,
    server_key: Option<String>,
    releases: Option<RefusedReleases>,
    step: Option<String>,
    reason: Option<String>,
    #[serde(default)]
    lost: Vec<LostPart>,
}

fn known_stage(progress: Progress, name: &str) -> Option<&'static str> {
    progress
        .stages
        .iter()
        .find(|stage| **stage == name)
        .copied()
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

/// The report on stdout that says the action was done, or the CLI's refusal
/// with its own code.
fn answer(
    action: BackendAction,
    status: ExitStatus,
    stdout: &[u8],
) -> Result<Report, BackendUpdateError> {
    let exited = || exited(action, Some(status));
    let (reports, done) = action.reports();
    let report: Report = serde_json::from_slice(stdout).map_err(|_| exited())?;
    if report.schema_version != 1 || report.api_version != reports.api_version {
        return Err(exited());
    }
    let finished = status.success()
        || (action.done_on_refusal() && status.code() == Some(1) && report.refusal.is_some());
    if report.kind == done && report.error.is_none() && finished {
        return Ok(report);
    }
    // The server can't be removed any more as the person was shown: the CLI
    // answers with its plan of now, and has changed nothing.
    if action == BackendAction::RemoveBackend
        && report.kind == BackendAction::RemovalPlan.reports().1
        && status.code() == Some(1)
    {
        return Err(report
            .refusal
            .filter(|refusal| valid_token(&refusal.code))
            .map_or_else(exited, |refusal| cli_refusal(action, refusal)));
    }
    match report.error {
        Some(error)
            if report.kind == reports.error_kind
                && report.release.is_none()
                && !status.success()
                && valid_token(&error.code) =>
        {
            Err(cli_refusal(action, error))
        }
        _ => Err(exited()),
    }
}

/// What a check's report says, or a failure when it says nothing a check
/// says.
fn checked(report: Report) -> BackendSetupCheck {
    BackendSetupCheck {
        needed_bytes: report.space.as_ref().map(|space| space.needed_bytes),
        free_bytes: report.space.and_then(|space| space.free_bytes),
        stops_at_logout: report.stops_at_logout,
        refusal: report
            .refusal
            .filter(|refusal| valid_token(&refusal.code))
            .map(|refusal| cli_refusal(BackendAction::Check, refusal)),
    }
}

/// The CLI's own refusal, with its sentence bounded for the details, the
/// releases it compared when it names two this app can show, and how far a
/// removal got.
fn cli_refusal(action: BackendAction, error: ReportError) -> BackendUpdateError {
    let a_line = |text: &String| text.len() <= 512 && !text.chars().any(char::is_control);
    BackendUpdateError {
        login: error.login.map(|login| RefusedLogin {
            reason: login.reason.filter(|reason| valid_token(reason)),
            key_file: login.key_file.filter(a_line),
            command: login.command.filter(a_line),
        }),
        server_key: error.server_key.filter(|said| valid_token(said)),
        removal: (action == BackendAction::RemoveBackend).then(|| {
            Box::new(StoppedRemoval {
                step: error
                    .step
                    .as_deref()
                    .and_then(|step| known_stage(REMOVAL_PROGRESS, step)),
                reason: error.reason.filter(|reason| valid_token(reason)),
                lost: error
                    .lost
                    .into_iter()
                    .filter(|part| valid_token(&part.what) && part.command.iter().all(a_line))
                    .collect(),
            })
        }),
        releases: error
            .releases
            .filter(|releases| valid_token(&releases.running) && valid_token(&releases.pinned)),
        ..refusal(
            &error.code,
            error
                .message
                .chars()
                .take(MAX_MESSAGE_CHARS)
                .collect::<String>(),
        )
    }
}

#[cfg(all(test, unix))]
#[path = "backend_actions_tests.rs"]
mod tests;
