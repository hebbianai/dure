//! The older backend that keeps this app's from taking over (#1995), as
//! Settings → Backends and the title bar show it, and what the CLI says of it.
//! The coordinator owns that state: it looks for one after each activation
//! that failed, and forgets it once the backend is ready. A person may end it.
//! The app runs that for every window at once, so closing Settings or the
//! window that asked stops nothing.
//!
//! This only runs the channel CLI and reads what it says. Its control plane
//! makes every check and sends the signals (`dure backend previous`, `dure
//! backend end-previous --process <TOKEN>`).

use super::{required_channel_cli, use_app_catalog, valid_token, MAX_INSTALL_OUTPUT_BYTES};
use crate::dure_backend_coordinator::DureBackendCoordinator;
use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::Emitter;

const CHANGED_EVENT: &str = "dure://backend/previous";
const API_VERSION: &str = "dure.backend-previous/v1";
/// Above the CLI's own limits for both commands (`backend-previous.mjs`).
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const END_TIMEOUT: Duration = Duration::from_secs(100);
const MAX_PROCESS_CHARS: usize = 200;

/// What Dure knows of the older backend, as the CLI reports it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OlderBackend {
    state: OlderBackendState,
    release: Option<String>,
    process_id: Option<u32>,
    started_at_ms: Option<i64>,
    executable: Option<String>,
    #[serde(default)]
    checks: Vec<Check>,
    /// Names exactly this process for an end; absent unless every check held.
    process: Option<String>,
    /// A terminal ends it now.
    #[serde(default)]
    being_ended: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum OlderBackendState {
    Answers,
    Unreachable,
    Unverified,
    Hung,
    /// No older backend is in the way; never shown.
    None,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Check {
    check: CheckName,
    ok: bool,
    recorded: Option<String>,
    found: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CheckName {
    Process,
    Owner,
    Executable,
    Start,
    Lock,
}

/// Where the end a person asked for stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum End {
    /// It is asked once more whether it answers.
    Asking,
    /// It was told to stop.
    Ending,
    /// It is gone, and the app starts its own backend.
    Starting,
    /// It answered after all, so the activation stops it the usual way.
    Answered,
    /// Another process is there than the one the person was shown.
    Changed,
    /// Another backend was starting, so nothing was ended.
    BackendStarting,
    /// It was told to stop and still holds its lock.
    StillRunning,
    /// It is gone, but the app's own backend has not started.
    NotStarted,
    /// The CLI could not say how it went.
    Failed,
}

impl End {
    /// Whether it is still under way, so no other end starts.
    fn runs(self) -> bool {
        matches!(
            self,
            Self::Asking | Self::Ending | Self::Starting | Self::Answered
        )
    }
}

/// Whether this computer's backend can be asked (#4418). Windows show what they
/// knew while it starts, and a failure only once its start has failed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BackendStart {
    /// It starts, also while a failed attempt is repeated.
    #[default]
    Starting,
    /// It started; one that recovers is up.
    Up,
    /// Its start took longer than the app allows. Attempts go on.
    Failed,
}

/// What every full window shows; both are none while nothing is in the way.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownPreviousBackend {
    /// This app's own release, the one that can't take over.
    app_version: &'static str,
    pub(crate) backend: Option<OlderBackend>,
    pub(crate) end: Option<End>,
    /// A person asked for this app's own backend in place of an older one that
    /// serves, and it is being started.
    pub(crate) starting_current: bool,
    /// This computer's backend is still starting while its store schema upgrades.
    pub(crate) updating_data: bool,
    /// Follows from the coordinator's phase, which sets it with each change.
    pub(crate) start: BackendStart,
}

impl Default for ShownPreviousBackend {
    fn default() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION"),
            backend: None,
            end: None,
            starting_current: false,
            updating_data: false,
            start: BackendStart::default(),
        }
    }
}

/// The same as a window gets it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToldPreviousBackend {
    #[serde(flatten)]
    shown: ShownPreviousBackend,
    /// Whether the end is under way still, so no other is offered.
    under_way: bool,
}

impl From<&ShownPreviousBackend> for ToldPreviousBackend {
    fn from(shown: &ShownPreviousBackend) -> Self {
        Self {
            shown: shown.clone(),
            under_way: match shown.end {
                Some(end) => end.runs(),
                None => shown.is_ended_elsewhere(),
            },
        }
    }
}

impl ShownPreviousBackend {
    fn is_ended_elsewhere(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|backend| backend.being_ended)
    }

    /// Whether an older backend is currently known to block startup, so a slow
    /// start is explained by that older backend rather than a store upgrade.
    pub(crate) fn older_backend_blocks_startup(&self) -> bool {
        self.backend.is_some() && !matches!(self.end, Some(End::Starting | End::NotStarted))
    }

    /// An older backend was looked for. `later` says that an activation failed
    /// that started once the one a person ended was gone. Whether one that a
    /// terminal ended is gone since, so that an activation goes on now.
    pub(crate) fn found(&mut self, found: Option<OlderBackend>, later: bool) -> bool {
        if self.end.is_none() && self.is_ended_elsewhere() && found.is_none() {
            self.end = Some(End::Starting);
            return true;
        }
        self.keep(found, later);
        false
    }

    fn keep(&mut self, found: Option<OlderBackend>, later: bool) {
        match self.end {
            Some(End::Asking | End::Ending) => return,
            Some(End::Starting | End::Answered) if !later => return,
            Some(End::Starting) if found.is_none() => {
                self.end = Some(End::NotStarted);
                return;
            }
            Some(End::NotStarted) if found.is_none() => return,
            Some(End::Starting | End::Answered | End::NotStarted) => self.end = None,
            // How an end went is said while the same process is in the way.
            Some(_) if self.backend != found => self.end = None,
            _ => {}
        }
        self.backend = found;
        if self.older_backend_blocks_startup() {
            self.updating_data = false;
        }
    }

    /// That activation failed, and nothing could be read of an older backend.
    /// The new one did not start all the same.
    pub(crate) fn activation_failed(&mut self) {
        match self.end {
            Some(End::Starting) => self.end = Some(End::NotStarted),
            Some(End::Answered) => self.end = None,
            _ => {}
        }
    }

    /// Whether an end may start now; it is under way then.
    pub(crate) fn begin_end(&mut self) -> bool {
        let begins = self.backend.is_some()
            && !self.is_ended_elsewhere()
            && !self.end.is_some_and(End::runs);
        if begins {
            self.end = Some(End::Asking);
            self.updating_data = false;
        }
        begins
    }

    pub(crate) fn is_being_ended(&self) -> bool {
        matches!(self.end, Some(End::Asking | End::Ending))
    }

    /// How an end went, and what is in the way since, when that was read.
    /// Whether it is for an activation to go on.
    pub(crate) fn ended(&mut self, next: Option<End>, found: Option<OlderBackend>) -> bool {
        self.end = next;
        if found.is_some() {
            self.backend = found;
        }
        if self.older_backend_blocks_startup() {
            self.updating_data = false;
        }
        next.is_some_and(End::runs)
    }
}

/// Tells every window what it shows now.
pub(crate) fn tell_windows(app: &tauri::AppHandle) -> impl Fn(&ShownPreviousBackend) {
    let app = app.clone();
    move |shown| {
        if let Err(error) = app.emit(CHANGED_EVENT, ToldPreviousBackend::from(shown)) {
            eprintln!("[previous-backend] windows were not told of a change: {error}");
        }
    }
}

/// What to say after an end, and, unless it is under way still, what is in
/// the way now: both are told at once, so a process that took the place of
/// the one that was shown is never taken for it.
fn after_end(
    report: Result<EndReport, String>,
    look: impl FnOnce() -> Result<Option<OlderBackend>, String>,
) -> (Option<End>, Option<OlderBackend>) {
    let next = match report {
        Ok(report) => report.next(),
        Err(error) => {
            eprintln!("[previous-backend] ending it failed: {error}");
            Some(End::Failed)
        }
    };
    if next.is_some_and(End::runs) {
        return (next, None);
    }
    match look() {
        // It is gone after all.
        Ok(None) => (Some(End::Starting), None),
        Ok(found) => (next, found),
        Err(error) => {
            eprintln!("[previous-backend] could not be read: {error}");
            (next, None)
        }
    }
}

/// What the windows show now.
#[tauri::command]
pub(crate) fn dure_previous_backend(
    coordinator: tauri::State<'_, DureBackendCoordinator>,
) -> ToldPreviousBackend {
    (&coordinator.handle().shown()).into()
}

/// Looks at the older backend again; the answer comes as a change.
#[tauri::command(async)]
pub(crate) async fn dure_previous_backend_check(
    coordinator: tauri::State<'_, DureBackendCoordinator>,
) -> Result<(), String> {
    coordinator.handle().look(None, read_older_backend).await;
    Ok(())
}

/// Ends the older backend's process `process`, as a person was shown it. It
/// goes on when the window that asked closes; each stage comes as a change.
#[tauri::command(async)]
pub(crate) async fn dure_previous_backend_end(
    process: String,
    coordinator: tauri::State<'_, DureBackendCoordinator>,
) -> Result<(), String> {
    if !valid_process(&process) {
        return Err("the process is invalid".into());
    }
    let backend = coordinator.handle();
    tauri::async_runtime::spawn(async move {
        backend
            .end(move |on_stage| {
                let report = command(&["end-previous", "--process", &process])
                    .and_then(|command| run_end(&command, on_stage));
                after_end(report, read_older_backend)
            })
            .await;
    });
    Ok(())
}

/// A token as `dure backend previous` prints one; never an option.
fn valid_process(process: &str) -> bool {
    process.len() <= MAX_PROCESS_CHARS
        && process.contains(':')
        && process.starts_with(|first: char| first.is_ascii_lowercase())
        && process
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-:".contains(&byte))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    schema_version: u32,
    api_version: String,
    kind: String,
}

/// The report `stdout` carries, when it is one of `kind`.
fn report<T: serde::de::DeserializeOwned>(stdout: &[u8], kind: &str) -> Result<T, String> {
    let envelope: Envelope =
        serde_json::from_slice(stdout).map_err(|_| "the CLI gave no report".to_string())?;
    if envelope.schema_version != 1 || envelope.api_version != API_VERSION || envelope.kind != kind
    {
        return Err(format!("the CLI reported {}", envelope.kind));
    }
    serde_json::from_slice(stdout)
        .map_err(|error| format!("the CLI's report is unreadable: {error}"))
}

fn older_backend(stdout: &[u8]) -> Result<Option<OlderBackend>, String> {
    let found: OlderBackend = report(stdout, "dure.backend.previous")?;
    Ok(
        (found.state != OlderBackendState::None).then(|| OlderBackend {
            release: found.release.filter(|release| valid_token(release)),
            process: found.process.filter(|process| valid_process(process)),
            ..found
        }),
    )
}

pub(crate) fn read_older_backend() -> Result<Option<OlderBackend>, String> {
    let output = hebbian_bounded_process::run(
        &command(&["previous"])?,
        READ_TIMEOUT,
        MAX_INSTALL_OUTPUT_BYTES,
    )
    .map_err(|error| error.stage().to_string())?;
    older_backend(&output.stdout)
}

/// What `dure backend end-previous --json` reports.
#[derive(Debug, Deserialize)]
struct EndReport {
    outcome: EndOutcome,
    reason: Option<String>,
    /// The signal a refusal came after.
    signal: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
enum EndOutcome {
    Ended,
    Refused,
    StillRunning,
}

impl EndReport {
    /// What is said next; none where what is found of it now says it all.
    fn next(&self) -> Option<End> {
        match (self.outcome, self.reason.as_deref()) {
            (EndOutcome::Ended, _) => Some(End::Starting),
            (EndOutcome::StillRunning, _) => Some(End::StillRunning),
            // It ended by itself meanwhile.
            (EndOutcome::Refused, Some("none")) => Some(End::Starting),
            (EndOutcome::Refused, Some("answers")) => Some(End::Answered),
            (EndOutcome::Refused, Some("starting")) => Some(End::BackendStarting),
            // The one that was shown was told to stop, and another took its
            // place.
            (EndOutcome::Refused, Some("changed")) if self.signal.is_some() => None,
            (EndOutcome::Refused, Some("changed")) => Some(End::Changed),
            // It was told to stop, whatever can be said of it now.
            (EndOutcome::Refused, _) if self.signal.is_some() => Some(End::StillRunning),
            (EndOutcome::Refused, _) => None,
        }
    }
}

fn run_end(command: &CommandSpec, on_stage: &dyn Fn(End)) -> Result<EndReport, String> {
    let mut read = 0;
    let output = hebbian_bounded_process::run_watching_stderr(
        command,
        END_TIMEOUT,
        MAX_INSTALL_OUTPUT_BYTES,
        |stderr| {
            let complete = stderr
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |end| end + 1);
            stderr[read..complete]
                .split(|byte| *byte == b'\n')
                .filter_map(stage)
                .for_each(on_stage);
            read = complete;
        },
    )
    .map_err(|error| error.stage().to_string())?;
    report(&output.stdout, "dure.backend.end_previous")
}

/// The stage a line of the CLI's stderr names, if it is one.
fn stage(line: &[u8]) -> Option<End> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Line {
        schema_version: u32,
        kind: String,
        stage: String,
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    if line.schema_version != 1 || line.kind != "dure.backend.end_previous.progress" {
        return None;
    }
    match line.stage.as_str() {
        "asking" => Some(End::Asking),
        "ending" => Some(End::Ending),
        _ => None,
    }
}

/// `dure backend <arguments> --json` with this channel's CLI, on the app's
/// own root.
fn command(arguments: &[&str]) -> Result<CommandSpec, String> {
    let channel = crate::app_channel::current_name().map_err(|error| error.to_string())?;
    let home = dirs::home_dir().ok_or("the home folder is unknown")?;
    let (app_root, _) = crate::app_home::app_root_resolution()?;
    let mut command = CommandSpec::new(required_channel_cli(&channel, &home)?);
    command
        .arg("backend")
        .args(arguments)
        .arg("--json")
        .env(crate::app_channel::APP_CHANNEL_ENV, &channel)
        .capture_stderr(true);
    use_app_catalog(&mut command, &app_root);
    Ok(command)
}

#[cfg(all(test, unix))]
#[path = "previous_backend_tests.rs"]
mod tests;
