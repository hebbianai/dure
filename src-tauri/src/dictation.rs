//! Dictation in the composer: the thin wiring between the webview and
//! `dure-dictation`.
//!
//! Which speech model is active (persisted in `model.json` under
//! `$DURE_HOME/dictation`), which device listens and how a model arrives are
//! chosen here; the session knows only the traits. Speech is read on this
//! computer and is never sent anywhere: the only network request this module
//! makes is an explicit verified download of a model file.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use dure_dictation::{
    AudioSource, Dictation, DictationError, DictationFault, Ended, Engine, Fetch, Meter, Stop,
    WhisperEngine, WhisperModel,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};

mod models;
use models::{
    activate_installed_model, composer_model_status, remove_unused_model, resolve_download_target,
    snapshot_models, ComposerModelStatus, DictationModelEntry, DictationModelsState, Shelf,
};

/// Told to open windows whenever the active model or a download state changes.
const MODELS_EVENT: &str = "dictation:models-changed";

/// A loaded model holds as much memory as its file is long; one nobody has
/// spoken to for this long is let go and loaded again when next needed.
const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that hears nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the app's end waits for a turn it has stopped.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);

fn shelf() -> Result<Arc<Shelf>, String> {
    Ok(Arc::new(Shelf::in_directory(&home()?)))
}

fn home() -> Result<std::path::PathBuf, String> {
    let (root, _) = crate::app_home::app_root_resolution()?;
    crate::app_home::ensure_app_root(&root).map_err(|error| error.to_string())?;
    Ok(root.join("dictation"))
}

fn record_fault(fault: DictationFault, count: u32) {
    crate::dictation_diagnostics::record_fault(fault, count);
}

#[cfg(not(target_os = "macos"))]
fn microphone<R: Runtime>(
    _: &AppHandle<R>,
    _: &std::path::Path,
) -> Result<Box<dyn AudioSource>, String> {
    Ok(Box::new(dure_dictation::Microphone::with_fault_sink(
        Arc::new(record_fault),
    )))
}

/// macOS counts every program in Dure's terminals as Dure, so Dure itself
/// never holds the microphone: a small app of its own opens it
/// (scripts/stage-dictation-helper.mjs builds it into this one).
#[cfg(target_os = "macos")]
fn microphone<R: Runtime>(
    app: &AppHandle<R>,
    home: &std::path::Path,
) -> Result<Box<dyn AudioSource>, String> {
    const HELPER: &str = "resources/dictation/Dure Dictation.app";
    let bundled = crate::app_resources::resource_dir(app)
        .map_err(|error| error.to_string())?
        .join(HELPER);
    let carried = if cfg!(debug_assertions) && !bundled.exists() {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(HELPER)
    } else {
        bundled
    };
    Ok(Box::new(
        dure_dictation::helper::HelperMicrophone::new(carried, home.join("helper"))
            .with_fault_sink(Arc::new(record_fault)),
    ))
}

#[derive(Default)]
pub(crate) struct DictationState {
    /// Held while a recording starts and while speech is read, for seconds or
    /// longer. Nothing that only looks waits for it.
    dictation: Mutex<Option<Dictation>>,
    turns: Mutex<Turns>,
    shelf: OnceLock<Arc<Shelf>>,
    download: Arc<Download>,
    /// True once a recording has opened or reported `microphone_not_allowed` in
    /// this app run, so macOS will not show the first-time permission prompt.
    permission_answered: AtomicBool,
}

/// Whose turn it is to dictate. A turn begins with the press, before anything
/// is waited for, so it can end while its microphone is still opening.
#[derive(Default)]
struct Turns(Option<Turn>);

struct Turn {
    /// The box that dictates chose it, so it can end the turn at any moment.
    id: u64,
    window: String,
    model: WhisperModel,
    stop: Arc<Stop>,
    now: Now,
}

enum Now {
    Opening,
    Listening(Arc<dyn Meter>),
    /// The microphone is closed. The turn stays until its words are read, so
    /// that no other takes its place.
    Reading,
}

impl Turns {
    fn begin(&mut self, window: &str, id: u64, model: WhisperModel) -> Option<Arc<Stop>> {
        if self.0.is_some() {
            return None;
        }
        let stop = Arc::new(Stop::default());
        self.0 = Some(Turn {
            id,
            window: window.into(),
            model,
            stop: Arc::clone(&stop),
            now: Now::Opening,
        });
        Some(stop)
    }

    fn active_model(&self) -> Option<WhisperModel> {
        self.0.as_ref().map(|turn| turn.model)
    }

    /// Only the composer waiting for this reading can act on the offer. A
    /// choice made in Settings in the meantime takes precedence.
    fn faster_for(&self, window: &str, id: u64, active: WhisperModel) -> Option<WhisperModel> {
        let turn = self.0.as_ref()?;
        if turn.id != id
            || turn.window != window
            || turn.model != active
            || !matches!(turn.now, Now::Reading)
        {
            return None;
        }
        active.next_faster()
    }

    fn using(&self, model: WhisperModel) -> bool {
        self.active_model() == Some(model)
    }

    fn of(&mut self, id: u64) -> Option<&mut Turn> {
        self.0.as_mut().filter(|turn| turn.id == id)
    }

    /// False when the turn has ended.
    fn listen(&mut self, id: u64, meter: Arc<dyn Meter>) -> bool {
        self.of(id)
            .map(|turn| turn.now = Now::Listening(meter))
            .is_some()
    }

    fn read(&mut self, id: u64) -> Option<Arc<Stop>> {
        let turn = self
            .of(id)
            .filter(|turn| matches!(turn.now, Now::Listening(_)))?;
        turn.now = Now::Reading;
        Some(Arc::clone(&turn.stop))
    }

    /// The turn is over by itself.
    fn end(&mut self, id: u64) {
        self.0.take_if(|turn| turn.id == id);
    }

    /// Ends a turn whose microphone is open or opening. What was said to the
    /// end is still read, also for a box that has left the screen since.
    fn stop(&mut self, which: impl Fn(&Turn) -> bool) -> bool {
        let stopped = self
            .0
            .take_if(|turn| which(turn) && !matches!(turn.now, Now::Reading));
        if let Some(turn) = &stopped {
            turn.stop.stop();
        }
        stopped.is_some()
    }

    /// The person ends this turn, also while its words are read.
    fn cancel(&mut self, id: u64) -> bool {
        let cancelled = self.0.take_if(|turn| turn.id == id);
        if let Some(turn) = &cancelled {
            turn.stop.stop();
        }
        cancelled.is_some()
    }
}

#[derive(Default)]
struct Download {
    state: Mutex<DownloadState>,
    received: AtomicU64,
}

#[derive(Default)]
struct DownloadState {
    active: Option<ActiveDownload>,
    /// The model and code of what stopped the last failed download, cleared
    /// when a new download starts or that model is selected.
    failure: Option<(WhisperModel, &'static str)>,
    /// True when the last download ended because the person cancelled it, so
    /// composers watching it return to idle quietly instead of showing an error.
    cancelled: bool,
}

struct ActiveDownload {
    model: WhisperModel,
    /// When true, completing the download makes `model` the active choice.
    /// Cleared if the person cancels or explicitly switches to another
    /// installed model while this download is still running.
    activate_when_ready: bool,
    stop: Arc<Stop>,
    cancel_notify: Arc<tokio::sync::Notify>,
}

impl Download {
    fn cancel_active(&self) -> bool {
        let mut state = lock(&self.state);
        let Some(active) = state.active.as_mut() else {
            return false;
        };
        active.activate_when_ready = false;
        active.stop.stop();
        active.cancel_notify.notify_waiters();
        state.cancelled = true;
        true
    }
}

fn notify_models_changed<R: Runtime>(app: &AppHandle<R>) {
    if let Err(error) = app.emit(MODELS_EVENT, ()) {
        eprintln!("[dictation] windows were not told of model change: {error}");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The code a client shows words for; the detail goes to stderr and the
/// closed fault kind goes to the diagnostics journal (never sound or text).
fn refused(error: DictationError) -> String {
    eprintln!("[dictation] {error}");
    // `RecordingFailed` was already recorded by `Heard::fail` with the exact
    // stream or helper fault kind when the stop happened.
    if !matches!(error, DictationError::RecordingFailed(_)) {
        if let Some(fault) = DictationFault::from_error(&error) {
            record_fault(fault, 1);
        }
    }
    error.code().to_string()
}

impl DictationState {
    fn shelf(&self) -> Result<Arc<Shelf>, String> {
        if self.shelf.get().is_none() {
            let _ = self.shelf.set(shelf()?);
        }
        Ok(Arc::clone(self.shelf.get().expect("set above")))
    }

    /// Runs `f` on the one dictation, made on first use: the app's home may
    /// not be there when the app starts. It waits while a recording starts or
    /// is read, so never call it on the app's main thread.
    fn with<R: Runtime, T>(
        &self,
        app: &AppHandle<R>,
        f: impl FnOnce(&mut Dictation) -> Result<T, DictationError>,
    ) -> Result<T, String> {
        let mut slot = lock(&self.dictation);
        if slot.is_none() {
            let shelf = self.shelf()?;
            *slot = Some(Dictation::new(
                shelf.active_engine(),
                microphone(app, &home()?)?,
                shelf.store.clone(),
            ));
        }
        f(slot.as_mut().expect("made above")).map_err(refused)
    }

    /// Applies the currently selected model to an idle `Dictation` immediately
    /// so the previous model leaves memory. Never blocks or interrupts an
    /// active recording or transcription.
    fn sync_engine_if_idle(&self, model: WhisperModel) {
        let Ok(mut slot) = self.dictation.try_lock() else {
            return;
        };
        if let Some(dictation) = slot.as_mut() {
            let _ = dictation.set_engine(Shelf::engine_for(model));
        }
    }
}

/// Runs `f` on the one dictation off the app's main thread: a start waits for
/// the person's answer to the system, and a reading takes seconds.
async fn aside<R: Runtime, T: Send + 'static>(
    app: AppHandle<R>,
    f: impl FnOnce(&mut Dictation) -> Result<T, DictationError> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<DictationState>().with(&app, f))
        .await
        .map_err(|error| error.to_string())?
}

/// A window that closes or loads another page ends the recording it started.
pub(crate) fn configure(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder
        .manage(DictationState::default())
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("dictation")
                .on_page_load(|webview, payload| {
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                        end_recording_of(webview.app_handle(), webview.label());
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                end_recording_of(window.app_handle(), window.label());
            }
        })
}

/// Ends the recording that `window` started, also one that is still opening.
/// For a window that closes, loads another page or leaves the screen.
pub(crate) fn end_recording_of<R: Runtime>(app: &AppHandle<R>, window: &str) {
    let Some(state) = app.try_state::<DictationState>() else {
        return;
    };
    if lock(&state.turns).stop(|turn| turn.window == window) {
        notify_models_changed(app);
        tauri::async_runtime::spawn(close(app.clone()));
    }
}

/// Closes a microphone whose turn has ended. When another turn has begun, its
/// start closes it. Also releases a replaced warm model if the user switched
/// models while this recording was active.
async fn close<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let state_of = app.clone();
    aside(app, move |dictation| {
        let state = state_of.state::<DictationState>();
        if lock(&state.turns).0.is_none() {
            dictation.cancel();
            if let Ok(shelf) = state.shelf() {
                let _ = dictation.set_engine(shelf.active_engine());
            }
        }
        Ok(())
    })
    .await
}

/// Lets go of the microphone and the model before the process ends. A loaded
/// model that is still there when the process ends can stop it with a crash.
pub(crate) fn end<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<DictationState>();
    state.download.cancel_active();
    if let Some(turn) = lock(&state.turns).0.take() {
        turn.stop.stop();
    }
    let until = Instant::now() + EXIT_TIMEOUT;
    let dictation = loop {
        match state.dictation.try_lock() {
            Ok(mut slot) => break slot.take(),
            Err(TryLockError::Poisoned(slot)) => break slot.into_inner().take(),
            Err(TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => return,
        }
    };
    if let Some(dictation) = dictation {
        dictation.shutdown(until);
    }
}

#[derive(serde::Serialize)]
struct Words {
    settled: String,
    provisional: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationStatus {
    #[serde(flatten)]
    model_status: ComposerModelStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    faster_model: Option<DictationModelEntry>,
    /// The turn of the asking window whose microphone is open.
    recording: Option<u64>,
    words: Option<Words>,
    /// How loud the microphone is now, 0 to 1.
    level: f32,
    /// Why the open recording hears nothing more: `full` or `gone`.
    ended: Option<&'static str>,
}

/// Lists every supported local speech-to-text model, its size, installed state,
/// active selection and download progress. Never starts a download.
#[tauri::command]
pub(crate) async fn dictation_models<R: Runtime>(
    app: AppHandle<R>,
) -> Result<DictationModelsState, String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    Ok(snapshot_models(&shelf, &state.download, &state.turns))
}

/// Switches the active speech-to-text model to one already installed on this
/// computer. Applies to the next dictation in Work, Chat and Quick Message
/// without disrupting an active recording or transcription.
#[tauri::command]
pub(crate) async fn dictation_model_select<R: Runtime>(
    app: AppHandle<R>,
    model_id: String,
) -> Result<DictationModelsState, String> {
    let target = WhisperModel::parse(&model_id).ok_or_else(|| "unknown_model".to_owned())?;
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    activate_installed_model(&shelf, &state.download, target)?;
    state.sync_engine_if_idle(target);
    notify_models_changed(&app);
    Ok(snapshot_models(&shelf, &state.download, &state.turns))
}

/// Removes an installed speech-to-text model that isn't currently in use or
/// downloading, freeing its disk space without changing the active model.
#[tauri::command]
pub(crate) async fn dictation_model_remove<R: Runtime>(
    app: AppHandle<R>,
    model_id: String,
) -> Result<DictationModelsState, String> {
    let target = WhisperModel::parse(&model_id).ok_or_else(|| "unknown_model".to_owned())?;
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let snapshot = remove_unused_model(&shelf, &state.download, &state.turns, target)?;
    notify_models_changed(&app);
    Ok(snapshot)
}

/// Cancels an in-progress model download, leaving the previous active model
/// untouched and cleaning up partial bytes.
#[tauri::command]
pub(crate) async fn dictation_model_download_cancel<R: Runtime>(
    app: AppHandle<R>,
) -> Result<(), String> {
    let state = app.state::<DictationState>();
    if state.download.cancel_active() {
        notify_models_changed(&app);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn dictation_status<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
    turn: Option<u64>,
) -> Result<DictationStatus, String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let model_status = composer_model_status(&shelf, &state.download)?;
    // Take the same lock order as start. Never wait on opening or finishing
    // a different turn, and only return words to the listening composer.
    let mut slot = state.dictation.try_lock().ok();
    // Reading the level keeps a recording going, so only its own window does.
    let open = match &lock(&state.turns).0 {
        Some(Turn {
            id,
            window,
            now: Now::Listening(meter),
            ..
        }) if window == webview.label() => Some((*id, Arc::clone(meter))),
        _ => None,
    };
    let words = open.as_ref().and_then(|(id, _)| {
        if Some(*id) != turn {
            return None;
        }
        let live = slot.as_mut()?.as_mut()?.progress().ok()?;
        Some(Words {
            settled: live.settled,
            provisional: live.provisional,
        })
    });
    drop(slot);
    Ok(DictationStatus {
        words,
        faster_model: turn
            .filter(|_| open.is_none() && !model_status.on_graphics_chip)
            .and_then(|id| state.faster_model(&shelf, webview.label(), id)),
        model_status,
        recording: open.as_ref().map(|(id, _)| *id),
        level: open.as_ref().map_or(0.0, |(_, meter)| meter.level()),
        ended: open
            .and_then(|(_, meter)| meter.ended())
            .map(|ended| match ended {
                Ended::Full => "full",
                Ended::Gone => "gone",
            }),
    })
}

/// Starts fetching a model and returns at once; `dictation_status` and
/// `dictation_models` report its progress. When `model_id` is omitted, fetches
/// the active model (used by composers on first use). When `model_id` is
/// supplied (full windows only), keeps the current model active until the new
/// file passes SHA-256 verification and then activates it. A composer can
/// also accept the offer for its own reading. Only a sized offer sends
/// `model_id`, so a file removed since an unsized offer is never fetched.
#[tauri::command]
pub(crate) async fn dictation_model_download<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
    model_id: Option<String>,
    faster_for_turn: Option<u64>,
) -> Result<(), String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let (target, explicit_target) = if let Some(turn) = faster_for_turn {
        let target = state.faster_target(&shelf, webview.label(), turn, model_id.as_deref())?;
        (target, true)
    } else {
        resolve_download_target(
            model_id.as_deref(),
            crate::full_window::caller(&webview).is_some(),
            shelf.active_model(),
        )?
    };
    let engine = Arc::new(WhisperEngine::new(target));
    if !engine.supported() {
        return Err(refused(DictationError::EngineUnsupported));
    }
    let select_only = faster_for_turn.is_some() && model_id.is_none();
    if select_only || shelf.store.installed(engine.as_ref()) {
        // Non-full windows calling `dictation_model_download(None)` when the
        // active model is already installed must never cancel or alter an
        // in-progress full-window model switch.
        if !explicit_target {
            return Ok(());
        }
        activate_installed_model(&shelf, &state.download, target)?;
        state.sync_engine_if_idle(target);
        notify_models_changed(&app);
        return Ok(());
    }
    let download = Arc::clone(&state.download);
    let stop = Arc::new(Stop::default());
    let cancel_notify = Arc::new(tokio::sync::Notify::new());
    {
        let mut download_state = lock(&download.state);
        if let Some(active) = download_state.active.as_mut() {
            if active.stop.stopped() {
                return Err("download_in_progress".to_owned());
            }
            if active.model == target {
                active.activate_when_ready = true;
                return Ok(());
            }
            if !explicit_target && active.activate_when_ready {
                // A composer asked for a model while Settings is already
                // downloading one to activate; follow that download instead.
                return Ok(());
            }
            return Err("download_in_progress".to_owned());
        }
        // Reset byte counter before publishing `active` so concurrent polls
        // never flash the previous download's progress.
        download.received.store(0, Ordering::Relaxed);
        download_state.active = Some(ActiveDownload {
            model: target,
            activate_when_ready: true,
            stop: Arc::clone(&stop),
            cancel_notify: Arc::clone(&cancel_notify),
        });
        download_state.failure = None;
        download_state.cancelled = false;
    }
    notify_models_changed(&app);
    let spawned = std::thread::Builder::new()
        .name("dictation-model".into())
        .spawn({
            let app = app.clone();
            let shelf = Arc::clone(&shelf);
            let download = Arc::clone(&download);
            let fetcher = Https {
                stop: Arc::clone(&stop),
                cancel_notify: Arc::clone(&cancel_notify),
            };
            move || {
                let result = shelf
                    .store
                    .install(engine.as_ref(), &fetcher, &stop, &|received| {
                        download.received.store(received, Ordering::Relaxed)
                    });
                let mut activated = false;
                {
                    let mut download_state = lock(&download.state);
                    let entry = download_state.active.take();
                    let cancelled_by_user =
                        entry.as_ref().is_some_and(|active| active.stop.stopped());
                    let activate = entry
                        .is_some_and(|active| active.activate_when_ready && !active.stop.stopped());
                    match result {
                        Ok(_) => {
                            if activate {
                                if let Err(code) = shelf.select_installed(target) {
                                    download_state.failure = Some((
                                        target,
                                        if code == "model_choice_save_failed" {
                                            "model_choice_save_failed"
                                        } else {
                                            "engine_failed"
                                        },
                                    ));
                                } else {
                                    activated = true;
                                }
                            } else if cancelled_by_user {
                                download_state.cancelled = true;
                            }
                        }
                        Err(error)
                            if cancelled_by_user
                                || matches!(error, DictationError::ModelDownloadCancelled) =>
                        {
                            download_state.cancelled = true;
                        }
                        Err(error) => {
                            eprintln!("[dictation] {error}");
                            if let Some(fault) = DictationFault::from_error(&error) {
                                record_fault(fault, 1);
                            }
                            download_state.failure = Some((target, error.code()));
                        }
                    }
                }
                if activated {
                    app.state::<DictationState>().sync_engine_if_idle(target);
                }
                notify_models_changed(&app);
            }
        });
    if let Err(error) = spawned {
        let mut download_state = lock(&download.state);
        download_state.active = None;
        drop(download_state);
        notify_models_changed(&app);
        return Err(refused(DictationError::ModelDownloadFailed(
            error.to_string(),
        )));
    }
    Ok(())
}

/// Whether the result of `dictation_start` means the system microphone
/// permission question has been answered (Allow or Don't Allow, or already
/// decided), rather than cancelled, timed out, or failed before an answer.
/// `MicrophoneMissing` only arrives after `allowed()` returned true in the
/// macOS helper (`crates/dure-app/dictation/src/helper/program.rs`).
fn permission_answered(result: &Result<(), String>) -> bool {
    match result {
        Ok(()) => true,
        Err(code) => {
            code == DictationError::MicrophoneNotAllowed.code()
                || code == DictationError::MicrophoneMissing.code()
        }
    }
}

/// Opens the microphone for `turn`, a number the caller makes up and names to
/// `dictation_finish` and `dictation_cancel`.
#[tauri::command]
pub(crate) async fn dictation_start<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
    turn: u64,
) -> Result<(), String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let (stop, active_model) = {
        let mut turns = lock(&state.turns);
        let active_model = shelf.active_model();
        let stop = turns
            .begin(webview.label(), turn, active_model)
            .ok_or_else(|| refused(DictationError::AlreadyRecording))?;
        (stop, active_model)
    };
    notify_models_changed(&app);
    let opening = (webview.label() == crate::quick_message::QUICK_MESSAGE_LABEL).then(|| {
        let may_prompt = !state.permission_answered.load(Ordering::Relaxed);
        crate::quick_message::dictation_opening(&app, may_prompt, Arc::clone(&stop))
    });
    let active_engine = Shelf::engine_for(active_model);
    let state_of = app.clone();
    let started = aside(app.clone(), move |dictation| {
        // One whose turn has ended and that nobody closed yet.
        dictation.cancel();
        // Pick up any model switch made since the last dictation.
        dictation.set_engine(active_engine)?;
        // The turn may have ended while this waited, and while it opens.
        let opened = if stop.stopped() {
            Err(DictationError::NotRecording)
        } else {
            dictation.start(&stop)
        };
        let turns = &state_of.state::<DictationState>().turns;
        let opened = opened.map(|meter| lock(turns).listen(turn, meter));
        if stop.stopped() {
            dictation.cancel();
            return Err(DictationError::NotRecording);
        }
        opened.map(drop)
    })
    .await;
    if started.is_err() {
        lock(&state.turns).end(turn);
        notify_models_changed(&app);
    }
    let answered = permission_answered(&started);
    if answered {
        state.permission_answered.store(true, Ordering::Relaxed);
    }
    if let Some(opening) = opening {
        opening.finish(answered);
    }
    started
}

#[tauri::command]
pub(crate) async fn dictation_cancel<R: Runtime>(
    app: AppHandle<R>,
    turn: u64,
) -> Result<(), String> {
    let cancelled = lock(&app.state::<DictationState>().turns).cancel(turn);
    if cancelled {
        notify_models_changed(&app);
        close(app).await?;
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub(crate) struct DictationTranscript {
    text: String,
    language: Option<String>,
}

/// Stops the recording and reads it.
#[tauri::command]
pub(crate) async fn dictation_finish<R: Runtime>(
    app: AppHandle<R>,
    turn: u64,
) -> Result<DictationTranscript, String> {
    let state = app.state::<DictationState>();
    let stop = lock(&state.turns)
        .read(turn)
        .ok_or_else(|| refused(DictationError::NotRecording))?;
    let read = aside(app.clone(), move |dictation| dictation.finish(&stop)).await;
    lock(&state.turns).end(turn);
    notify_models_changed(&app);
    // If the person chose another model while this turn was active, let the
    // previous model leave memory now instead of waiting for the idle timer.
    if let Ok(shelf) = state.shelf() {
        state.sync_engine_if_idle(shelf.active_model());
    }
    // Also after a reading that failed or was cancelled: the model is loaded.
    let _ = std::thread::Builder::new()
        .name("dictation-idle".into())
        .spawn(move || {
            std::thread::sleep(MODEL_IDLE);
            let _ = app.state::<DictationState>().with(&app, |dictation| {
                dictation.unload_idle(MODEL_IDLE);
                Ok(())
            });
        });
    let transcript = read?;
    Ok(DictationTranscript {
        text: transcript.text,
        language: transcript.language,
    })
}

/// The model's file over HTTPS, following its publisher's redirects as long
/// as each of them stays on HTTPS, and stopping promptly when cancelled.
struct Https {
    stop: Arc<Stop>,
    cancel_notify: Arc<tokio::sync::Notify>,
}

impl Fetch for Https {
    fn fetch(
        &self,
        url: &str,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
    ) -> Result<(), DictationError> {
        let failed = |detail: String| DictationError::ModelDownloadFailed(detail);
        let client = client()
            .https_only(true)
            .build()
            .map_err(|error| failed(error.to_string()))?;
        receive(&client, url, &self.stop, &self.cancel_notify, sink)
    }
}

fn client() -> reqwest::ClientBuilder {
    // reqwest is built without a TLS provider of its own; a second install is
    // a harmless Err.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        // No limit on the whole file, which takes as long as the line allows:
        // only on how long the line may stay silent.
        .read_timeout(READ_TIMEOUT)
}

async fn next_or_cancel<T, F: std::future::Future<Output = T>>(
    future: F,
    stop: &Stop,
    notify: &tokio::sync::Notify,
) -> Option<T> {
    let mut future = std::pin::pin!(future);
    let mut notified = std::pin::pin!(notify.notified());
    std::future::poll_fn(|cx| {
        if stop.stopped() {
            return std::task::Poll::Ready(None);
        }
        if notified.as_mut().poll(cx).is_ready() || stop.stopped() {
            return std::task::Poll::Ready(None);
        }
        future.as_mut().poll(cx).map(Some)
    })
    .await
}

/// Hands the body at `url` to `sink` as it arrives, stopping promptly when
/// `stop` is triggered.
fn receive(
    client: &reqwest::Client,
    url: &str,
    stop: &Stop,
    notify: &tokio::sync::Notify,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
) -> Result<(), DictationError> {
    let failed = |detail: String| DictationError::ModelDownloadFailed(detail);
    tauri::async_runtime::block_on(async {
        let Some(response) = next_or_cancel(client.get(url).send(), stop, notify).await else {
            return Err(DictationError::ModelDownloadCancelled);
        };
        let mut response = response
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| failed(error.without_url().to_string()))?;
        loop {
            let Some(chunk) = next_or_cancel(response.chunk(), stop, notify).await else {
                return Err(DictationError::ModelDownloadCancelled);
            };
            let Some(chunk) = chunk.map_err(|error| failed(error.without_url().to_string()))?
            else {
                break;
            };
            sink(&chunk)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;
