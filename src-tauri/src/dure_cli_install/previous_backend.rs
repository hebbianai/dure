//! The older backend that keeps this app's from taking over (#1995), as
//! Settings → Backends and the title bar show it. The coordinator looks for
//! one after each activation that failed, and forgets it once the backend is
//! ready. A person may end it: that runs here, for every window at once, so
//! closing Settings or the window that asked stops nothing.
//!
//! This only runs the channel CLI and keeps what it says. Its control plane
//! makes every check and sends the signals (`dure backend previous`, `dure
//! backend end-previous --process <TOKEN>`).

use super::{required_channel_cli, use_app_catalog, valid_token, MAX_INSTALL_OUTPUT_BYTES};
use crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle;
use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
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
enum End {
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

/// What every full window shows; both are none while nothing is in the way.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownPreviousBackend {
    /// This app's own release, the one that can't take over.
    app_version: &'static str,
    backend: Option<OlderBackend>,
    end: Option<End>,
    /// A person asked for this app's own backend in place of an older one that
    /// serves, and it is being started.
    starting_current: bool,
}

impl Default for ShownPreviousBackend {
    fn default() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION"),
            backend: None,
            end: None,
            starting_current: false,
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
            under_way: shown.end.is_some_and(End::runs),
        }
    }
}

#[derive(Debug, Default)]
struct Tracked {
    shown: ShownPreviousBackend,
    /// The activation that was under way when the older backend was gone. Only
    /// a later one says whether the app's own backend starts.
    last_attempt: u64,
    /// How often the backend became ready: what was seen before that is over.
    readied: u64,
}

impl Tracked {
    /// An older backend was looked for: after failed activation `attempt`, or
    /// because a person asked.
    fn found(&mut self, found: Option<OlderBackend>, attempt: Option<u64>) {
        let later = attempt.is_some_and(|attempt| attempt > self.last_attempt);
        let ShownPreviousBackend { backend, end, .. } = &mut self.shown;
        match *end {
            Some(End::Asking | End::Ending) => return,
            Some(End::Starting | End::Answered) if !later => return,
            Some(End::Starting) if found.is_none() => {
                *end = Some(End::NotStarted);
                return;
            }
            Some(End::NotStarted) if found.is_none() => return,
            Some(End::Starting | End::Answered | End::NotStarted) => *end = None,
            // How an end went is said while the same process is in the way.
            Some(_) if *backend != found => *end = None,
            _ => {}
        }
        *backend = found;
    }

    /// An older backend was looked for after failed activation `attempt`, and
    /// nothing could be read. The new backend did not start all the same.
    fn unread(&mut self, attempt: Option<u64>) {
        if attempt.is_some_and(|attempt| attempt > self.last_attempt) {
            match self.shown.end {
                Some(End::Starting) => self.shown.end = Some(End::NotStarted),
                Some(End::Answered) => self.shown.end = None,
                _ => {}
            }
        }
    }

    fn asked_to_end(&mut self) -> bool {
        if self.shown.backend.is_none() || self.shown.end.is_some_and(End::runs) {
            return false;
        }
        self.shown.end = Some(End::Asking);
        true
    }
}

/// The app's one record of the older backend in the way.
#[derive(Clone, Default)]
pub(crate) struct PreviousBackend(Arc<Shared>);

#[derive(Default)]
struct Shared {
    tracked: Mutex<Tracked>,
    tell: OnceLock<Box<dyn Fn(&ShownPreviousBackend) + Send + Sync>>,
}

impl PreviousBackend {
    /// Tells every window each change from now on.
    pub(crate) fn tell_windows_of_changes(&self, app: &tauri::AppHandle) {
        let app = app.clone();
        let _ = self.0.tell.set(Box::new(move |shown| {
            if let Err(error) = app.emit(CHANGED_EVENT, ToldPreviousBackend::from(shown)) {
                eprintln!("[previous-backend] windows were not told of a change: {error}");
            }
        }));
    }

    fn tracked(&self) -> MutexGuard<'_, Tracked> {
        self.0
            .tracked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Windows hear of changes in the order they were made.
    fn update<T>(&self, change: impl FnOnce(&mut Tracked) -> T) -> T {
        let mut tracked = self.tracked();
        let before = tracked.shown.clone();
        let result = change(&mut tracked);
        if tracked.shown != before {
            if let Some(tell) = self.0.tell.get() {
                tell(&tracked.shown);
            }
        }
        result
    }

    /// Looks for an older backend after activation `attempt` failed.
    pub(crate) async fn activation_failed(&self, attempt: u64) {
        self.look(Some(attempt), read_older_backend).await;
    }

    /// The app's backend is ready: nothing is in its way.
    pub(crate) fn backend_ready(&self) {
        self.update(|tracked| {
            tracked.shown = ShownPreviousBackend::default();
            tracked.readied += 1;
        });
    }

    /// Says in every window that this app's own backend is being started,
    /// while `start` does; one at a time.
    pub(crate) async fn while_starting_current(
        &self,
        start: impl std::future::Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        if self.update(|tracked| std::mem::replace(&mut tracked.shown.starting_current, true)) {
            return Err("this computer's backend is being started already".into());
        }
        let started = start.await;
        self.update(|tracked| tracked.shown.starting_current = false);
        started
    }

    async fn look(
        &self,
        attempt: Option<u64>,
        read: impl FnOnce() -> Result<Option<OlderBackend>, String> + Send + 'static,
    ) {
        let readied = {
            let tracked = self.tracked();
            if matches!(tracked.shown.end, Some(End::Asking | End::Ending)) {
                return;
            }
            tracked.readied
        };
        let found = tauri::async_runtime::spawn_blocking(read)
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
        self.update(|tracked| match found {
            // It is from before the backend became ready.
            _ if tracked.readied != readied => {}
            Ok(found) => tracked.found(found, attempt),
            Err(error) => {
                eprintln!("[previous-backend] could not be read: {error}");
                tracked.unread(attempt);
            }
        });
    }

    /// Ends the older backend's process, unless an end is under way. `end` runs
    /// the CLI, says each stage, and answers what `after_end` does.
    async fn end(
        &self,
        backend: ManagedBackendCoordinatorHandle,
        end: impl FnOnce(&dyn Fn(End)) -> (Option<End>, Option<OlderBackend>) + Send + 'static,
    ) {
        if !self.update(Tracked::asked_to_end) {
            return;
        }
        let telling = self.clone();
        let (next, found) = tauri::async_runtime::spawn_blocking(move || {
            end(&|stage| telling.update(|tracked| tracked.shown.end = Some(stage)))
        })
        .await
        .unwrap_or_else(|error| {
            eprintln!("[previous-backend] ending it failed: {error}");
            (Some(End::Failed), None)
        });
        self.update(|tracked| {
            tracked.shown.end = next;
            if found.is_some() {
                tracked.shown.backend = found;
            }
            if next.is_some_and(End::runs) {
                // The activation finishes the replacement, at once rather
                // than after its usual pause.
                tracked.last_attempt = backend.activate_now();
            }
        });
        // One already under way may have made the backend ready before that.
        if backend.is_ready() {
            self.backend_ready();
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
    previous: tauri::State<'_, PreviousBackend>,
) -> ToldPreviousBackend {
    (&previous.tracked().shown).into()
}

/// Looks at the older backend again; the answer comes as a change.
#[tauri::command(async)]
pub(crate) async fn dure_previous_backend_check(
    previous: tauri::State<'_, PreviousBackend>,
) -> Result<(), String> {
    previous.look(None, read_older_backend).await;
    Ok(())
}

/// Ends the older backend's process `process`, as a person was shown it. It
/// goes on when the window that asked closes; each stage comes as a change.
#[tauri::command(async)]
pub(crate) async fn dure_previous_backend_end(
    process: String,
    previous: tauri::State<'_, PreviousBackend>,
    coordinator: tauri::State<'_, crate::dure_backend_coordinator::DureBackendCoordinator>,
) -> Result<(), String> {
    if !valid_process(&process) {
        return Err("the process is invalid".into());
    }
    let (previous, backend) = (previous.inner().clone(), coordinator.handle());
    tauri::async_runtime::spawn(async move {
        previous
            .end(backend, move |on_stage| {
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

fn read_older_backend() -> Result<Option<OlderBackend>, String> {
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

#[cfg(test)]
#[path = "previous_backend_tests.rs"]
mod tests;
