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
//! Each stage line an install prints on stderr reaches the window that asked;
//! its report or refusal is the answer.

use super::{required_channel_cli, use_app_catalog, valid_token, MAX_INSTALL_OUTPUT_BYTES};
use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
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
            Self::Check => ["backend", "check"],
            Self::Setup => ["backend", "install"],
            Self::Update => ["backend", "update"],
            Self::Repin | Self::RepinIfUpdated => ["backend", "repin"],
            Self::PinAgain => ["profiles", "add"],
            Self::Remove => ["profiles", "remove"],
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
    /// changes nothing.
    fn claims(self) -> bool {
        self != Self::Check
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
            Self::Check => CHECK_TIMEOUT,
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
        }
    }

    /// Whether a report of it done may come with exit 1: a check that found
    /// the host can't take the release ran, and says no.
    fn done_on_refusal(self) -> bool {
        self == Self::Check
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
pub(crate) struct BackendUpdateError {
    code: String,
    message: String,
    /// The releases an older-release refusal compared, for the row to name.
    #[serde(skip_serializing_if = "Option::is_none")]
    releases: Option<RefusedReleases>,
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
        releases: None,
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
    mut on_stage: impl FnMut(BackendUpdateStage),
) -> Result<Report, BackendUpdateError> {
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
struct ReportError {
    code: String,
    message: String,
    releases: Option<RefusedReleases>,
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
    match report.error {
        Some(error)
            if report.kind == reports.error_kind
                && report.release.is_none()
                && !status.success()
                && valid_token(&error.code) =>
        {
            Err(cli_refusal(error))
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
            .map(cli_refusal),
    }
}

/// The CLI's own refusal, with its sentence bounded for the details, and the
/// releases it compared when it names two this app can show.
fn cli_refusal(error: ReportError) -> BackendUpdateError {
    BackendUpdateError {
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

#[cfg(test)]
#[path = "backend_actions_tests.rs"]
mod tests;
