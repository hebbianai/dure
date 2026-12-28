//! Dictation in the composer: the thin wiring between the webview and
//! `dure-dictation`.
//!
//! Which speech model is active (persisted in `model.json` under
//! `$DURE_HOME/dictation`), which device listens and how a model arrives are
//! chosen here; the session knows only the traits. Speech is read on this
//! computer and is never sent anywhere: the only network request this module
//! makes is an explicit verified download of a model file.

use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use dure_dictation::{
    AudioSource, Dictation, DictationError, DictationFault, Ended, Engine, Fetch, Meter,
    ModelStore, Stop, WhisperEngine, WhisperModel,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// Told to open windows whenever the active model or a download state changes.
const MODELS_EVENT: &str = "dictation:models-changed";
const MODEL_CHOICE_FILE: &str = "model.json";
const MODEL_CHOICE_SCHEMA_VERSION: u32 = 1;
const MODEL_CHOICE_MAX_BYTES: u64 = 1024;

/// A loaded model holds as much memory as its file is long; one nobody has
/// spoken to for this long is let go and loaded again when next needed.
const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that hears nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the app's end waits for a turn it has stopped.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(serde::Serialize, serde::Deserialize)]
struct ModelChoiceDocument {
    schema_version: u32,
    model_id: String,
}

/// Persisted speech-to-text model choice on this computer (`model.json` under
/// `$DURE_HOME/dictation`), written atomically with owner-only permissions.
#[derive(Clone)]
struct ModelChoiceStore {
    path: PathBuf,
}

impl ModelChoiceStore {
    fn in_directory(directory: &Path) -> Self {
        Self {
            path: directory.join(MODEL_CHOICE_FILE),
        }
    }

    fn read(&self) -> Result<Option<WhisperModel>, String> {
        let metadata = match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err("dictation model choice path is not a regular file".into());
        }
        if metadata.len() > MODEL_CHOICE_MAX_BYTES {
            return Err("dictation model choice file exceeds the size limit".into());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        std::fs::File::open(&self.path)
            .map_err(|error| error.to_string())?
            .take(MODEL_CHOICE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MODEL_CHOICE_MAX_BYTES {
            return Err("dictation model choice file exceeds the size limit".into());
        }
        let document: ModelChoiceDocument =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if document.schema_version != MODEL_CHOICE_SCHEMA_VERSION {
            return Err("dictation model choice document version is not supported".into());
        }
        WhisperModel::parse(&document.model_id)
            .map(Some)
            .ok_or_else(|| format!("unknown dictation model id: {}", document.model_id))
    }

    fn write(&self, model: WhisperModel) -> Result<(), String> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| "dictation model choice path has no directory".to_string())?;
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err("dictation model choice path cannot be a symlink".into());
        }
        let document = ModelChoiceDocument {
            schema_version: MODEL_CHOICE_SCHEMA_VERSION,
            model_id: model.id().to_owned(),
        };
        let mut bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let mut temporary = tempfile::Builder::new()
            .prefix(&format!(".{MODEL_CHOICE_FILE}."))
            .suffix(".tmp")
            .tempfile_in(directory)
            .map_err(|error| error.to_string())?;
        temporary
            .as_file_mut()
            .write_all(&bytes)
            .map_err(|error| error.to_string())?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temporary
            .persist(&self.path)
            .map(|_| ())
            .map_err(|error| error.error.to_string())
    }
}

/// Where dictation models and the chosen model live on this computer.
struct Shelf {
    store: ModelStore,
    choice: ModelChoiceStore,
    active: Mutex<WhisperModel>,
}

impl Shelf {
    fn in_directory(directory: &Path) -> Self {
        let choice = ModelChoiceStore::in_directory(directory);
        let active = match choice.read() {
            Ok(Some(model)) => model,
            Ok(None) => WhisperModel::default(),
            Err(error) => {
                eprintln!("[dictation] ignoring saved model choice: {error}");
                WhisperModel::default()
            }
        };
        Self {
            store: ModelStore::new(directory.join("models")),
            choice,
            active: Mutex::new(active),
        }
    }

    fn active_model(&self) -> WhisperModel {
        *lock(&self.active)
    }

    fn engine_for(model: WhisperModel) -> Arc<dyn Engine> {
        Arc::new(WhisperEngine::new(model))
    }

    fn active_engine(&self) -> Arc<dyn Engine> {
        Self::engine_for(self.active_model())
    }

    /// Switches the active model once its verified file is already installed.
    fn select_installed(&self, model: WhisperModel) -> Result<(), String> {
        let engine = WhisperEngine::new(model);
        if !engine.supported() {
            return Err(refused(DictationError::EngineUnsupported));
        }
        if !self.store.installed(&engine) {
            return Err(refused(DictationError::ModelMissing));
        }
        if let Err(error) = self.choice.write(model) {
            eprintln!("[dictation] failed to save model choice: {error}");
            return Err("model_choice_save_failed".to_owned());
        }
        *lock(&self.active) = model;
        Ok(())
    }
}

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
    /// `missing`, `downloading` or `ready`.
    model: &'static str,
    /// How long the model's file is, for the person who is asked to
    /// download it and for the progress of the download.
    model_bytes: u64,
    /// Whether speech is read on a graphics chip, which is much faster.
    on_graphics_chip: bool,
    received_bytes: u64,
    download_failure: Option<&'static str>,
    /// The turn of the asking window whose microphone is open.
    recording: Option<u64>,
    words: Option<Words>,
    /// How loud the microphone is now, 0 to 1.
    level: f32,
    /// Why the open recording hears nothing more: `full` or `gone`.
    ended: Option<&'static str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationModelEntry {
    id: &'static str,
    file_name: &'static str,
    is_default: bool,
    bytes: u64,
    installed: bool,
    downloading: bool,
    received_bytes: u64,
    download_failure: Option<&'static str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationModelsState {
    supported: bool,
    on_graphics_chip: bool,
    busy: bool,
    recording_model_id: Option<&'static str>,
    active_model_id: &'static str,
    models: Vec<DictationModelEntry>,
}

fn snapshot_models(
    shelf: &Shelf,
    download: &Download,
    turns: &Mutex<Turns>,
) -> DictationModelsState {
    // Acquire locks in global order (`download.state -> turns -> shelf.active`)
    // and check installed files afterward so neither a finishing download nor a
    // starting turn produces a torn snapshot.
    let (active_model, recording_model, downloading_model, failure, received_bytes) = {
        let download_state = lock(&download.state);
        let recording_model = lock(turns).active_model();
        let active_model = shelf.active_model();
        let downloading_model = download_state.active.as_ref().map(|entry| entry.model);
        let failure = download_state.failure;
        let received_bytes = download.received.load(Ordering::Relaxed);
        (
            active_model,
            recording_model,
            downloading_model,
            failure,
            received_bytes,
        )
    };
    let default_engine = WhisperEngine::new(active_model);
    let models = WhisperModel::ALL
        .iter()
        .copied()
        .map(|model| {
            let engine = WhisperEngine::new(model);
            let downloading = downloading_model == Some(model);
            DictationModelEntry {
                id: model.id(),
                file_name: model.descriptor().file_name,
                is_default: model.is_default(),
                bytes: model.descriptor().bytes,
                installed: shelf.store.installed(&engine),
                downloading,
                received_bytes: if downloading { received_bytes } else { 0 },
                download_failure: failure
                    .filter(|(failed_model, _)| *failed_model == model)
                    .map(|(_, code)| code),
            }
        })
        .collect();
    DictationModelsState {
        supported: default_engine.supported(),
        on_graphics_chip: default_engine.on_graphics_chip(),
        busy: recording_model.is_some(),
        recording_model_id: recording_model.map(WhisperModel::id),
        active_model_id: active_model.id(),
        models,
    }
}

/// Switches to an installed model under `download.state` so an earlier
/// background download cannot overwrite a newer explicit choice. Mutates
/// download state only after `select_installed` succeeds so a failed switch
/// never silently cancels another download's pending activation.
fn activate_installed_model(
    shelf: &Shelf,
    download: &Download,
    target: WhisperModel,
) -> Result<(), String> {
    let mut download_state = lock(&download.state);
    shelf.select_installed(target)?;
    if let Some(active) = download_state.active.as_mut() {
        if active.model != target {
            active.activate_when_ready = false;
        }
    }
    if download_state
        .failure
        .is_some_and(|(failed_model, _)| failed_model == target)
    {
        download_state.failure = None;
    }
    download_state.cancelled = false;
    Ok(())
}

/// Removes one installed local model that is neither the active selection,
/// nor used by an active recording, nor downloading.
fn remove_unused_model(
    shelf: &Shelf,
    download: &Download,
    turns: &Mutex<Turns>,
    target: WhisperModel,
) -> Result<DictationModelsState, String> {
    {
        let mut download_state = lock(&download.state);
        let turns_guard = lock(turns);
        if shelf.active_model() == target
            || turns_guard.using(target)
            || download_state
                .active
                .as_ref()
                .is_some_and(|entry| entry.model == target)
        {
            return Err("model_in_use".to_owned());
        }
        let engine = WhisperEngine::new(target);
        if let Err(error) = shelf.store.remove(&engine) {
            eprintln!(
                "[dictation] failed to remove model {}: {error}",
                target.id()
            );
            return Err("model_remove_failed".to_owned());
        }
        if download_state
            .failure
            .is_some_and(|(failed_model, _)| failed_model == target)
        {
            download_state.failure = None;
        }
    }
    Ok(snapshot_models(shelf, download, turns))
}

fn resolve_download_target(
    model_id: Option<&str>,
    is_full_window: bool,
    active_model: WhisperModel,
) -> Result<(WhisperModel, bool), String> {
    match model_id {
        Some(id) => {
            if !is_full_window {
                return Err("full_window_required".to_owned());
            }
            let target = WhisperModel::parse(id).ok_or_else(|| "unknown_model".to_owned())?;
            Ok((target, true))
        }
        None => Ok((active_model, false)),
    }
}

struct ComposerModelStatus {
    model: &'static str,
    model_bytes: u64,
    received_bytes: u64,
    download_failure: Option<&'static str>,
    on_graphics_chip: bool,
}

fn composer_model_status(
    shelf: &Shelf,
    download: &Download,
) -> Result<ComposerModelStatus, String> {
    // Lock `download.state` before reading `shelf.active` and check the store
    // afterward: the download worker renames the file to disk before clearing
    // `download.state.active` and switching `shelf.active`, so a completing
    // download can never transiently appear as `missing` with no failure.
    let (active_model, downloading_target, failure_code, cancelled, received_bytes) = {
        let download_state = lock(&download.state);
        let active_model = shelf.active_model();
        let downloading_target = download_state
            .active
            .as_ref()
            .filter(|entry| {
                !entry.stop.stopped() && (entry.model == active_model || entry.activate_when_ready)
            })
            .map(|entry| entry.model);
        let failure_code = download_state.failure.map(|(_, code)| code);
        let cancelled = download_state.cancelled;
        let received_bytes = download.received.load(Ordering::Relaxed);
        (
            active_model,
            downloading_target,
            failure_code,
            cancelled,
            received_bytes,
        )
    };
    let engine = WhisperEngine::new(active_model);
    if !engine.supported() {
        return Err(refused(DictationError::EngineUnsupported));
    }
    let active_installed = shelf.store.installed(&engine);
    let download_failure = if active_installed {
        None
    } else if let Some(code) = failure_code {
        Some(code)
    } else if cancelled {
        Some(DictationError::ModelDownloadCancelled.code())
    } else {
        None
    };
    let (model, model_bytes, received_bytes) = if active_installed {
        ("ready", active_model.descriptor().bytes, 0)
    } else if let Some(target) = downloading_target {
        ("downloading", target.descriptor().bytes, received_bytes)
    } else {
        ("missing", active_model.descriptor().bytes, 0)
    };
    Ok(ComposerModelStatus {
        model,
        model_bytes,
        received_bytes,
        download_failure,
        on_graphics_chip: engine.on_graphics_chip(),
    })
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
        model: model_status.model,
        model_bytes: model_status.model_bytes,
        on_graphics_chip: model_status.on_graphics_chip,
        received_bytes: model_status.received_bytes,
        download_failure: model_status.download_failure,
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
/// file passes SHA-256 verification and then activates it.
#[tauri::command]
pub(crate) async fn dictation_model_download<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
    model_id: Option<String>,
) -> Result<(), String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let (target, explicit_target) = resolve_download_target(
        model_id.as_deref(),
        crate::full_window::caller(&webview).is_some(),
        shelf.active_model(),
    )?;
    let engine = Arc::new(WhisperEngine::new(target));
    if !engine.supported() {
        return Err(refused(DictationError::EngineUnsupported));
    }
    if shelf.store.installed(engine.as_ref()) {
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
mod tests {
    use super::*;

    struct Open;

    impl Meter for Open {
        fn level(&self) -> f32 {
            0.5
        }
        fn ended(&self) -> Option<Ended> {
            None
        }
    }

    #[test]
    fn a_turn_can_be_stopped_while_its_microphone_opens_and_then_never_listens() {
        let mut turns = Turns::default();
        let stop = turns
            .begin("main", 7, WhisperModel::LargeV3TurboQ5)
            .expect("the first turn");
        assert!(turns.stop(|turn| turn.window == "main"));
        assert!(stop.stopped());
        assert!(!turns.listen(7, Arc::new(Open)));
        // Its late calls do nothing to the next one.
        let next = turns
            .begin("quick", 8, WhisperModel::LargeV3TurboQ5)
            .expect("a turn after it");
        turns.end(7);
        assert!(!turns.stop(|turn| turn.id == 7));
        assert!(turns.read(7).is_none());
        assert!(turns.listen(8, Arc::new(Open)));
        assert!(!next.stopped());
    }

    #[test]
    fn what_was_said_is_read_for_a_box_that_has_gone_and_before_another_turn() {
        let mut turns = Turns::default();
        let stop = turns
            .begin("quick", 7, WhisperModel::LargeV3TurboQ5)
            .expect("the first turn");
        assert!(turns.read(7).is_none());
        assert!(turns.listen(7, Arc::new(Open)));
        assert!(turns.read(7).is_some());
        assert!(!turns.stop(|turn| turn.window == "quick"));
        assert!(!stop.stopped());
        assert!(turns
            .begin("main", 8, WhisperModel::LargeV3TurboQ5)
            .is_none());
        turns.end(7);
        assert!(turns
            .begin("main", 8, WhisperModel::LargeV3TurboQ5)
            .is_some());
    }

    #[test]
    fn the_person_can_end_a_turn_while_its_words_are_read() {
        let mut turns = Turns::default();
        let stop = turns
            .begin("main", 7, WhisperModel::LargeV3TurboQ5)
            .expect("the first turn");
        assert!(turns.listen(7, Arc::new(Open)));
        assert!(turns.read(7).is_some());
        assert!(!turns.cancel(8));
        assert!(!stop.stopped());
        assert!(turns.cancel(7));
        assert!(stop.stopped());
        assert!(turns
            .begin("main", 8, WhisperModel::LargeV3TurboQ5)
            .is_some());
    }

    /// Serves `body` once on a local port and gives the port.
    fn serve(status: u16, body: Vec<u8>) -> u16 {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind a local port");
        let port = server.server_addr().to_ip().expect("an IP address").port();
        std::thread::spawn(move || {
            if let Ok(request) = server.recv() {
                let response = tiny_http::Response::from_data(body).with_status_code(status);
                let _ = request.respond(response);
            }
        });
        port
    }

    /// What `Https` does once a connection stands, without the TLS a local
    /// server doesn't have.
    fn fetch_locally(
        port: u16,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
    ) -> Result<(), DictationError> {
        let client = client().build().expect("a client");
        let stop = Stop::default();
        let notify = tokio::sync::Notify::new();
        receive(
            &client,
            &format!("http://127.0.0.1:{port}/model.bin"),
            &stop,
            &notify,
            sink,
        )
    }

    #[test]
    fn a_models_file_arrives_whole_and_in_order() {
        let body: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
        let port = serve(200, body.clone());
        let mut received = Vec::new();
        fetch_locally(port, &mut |chunk| {
            received.extend_from_slice(chunk);
            Ok(())
        })
        .expect("the file is fetched");
        assert_eq!(received, body);
    }

    #[test]
    fn a_refusing_server_and_a_refusing_sink_both_stop_the_fetch() {
        let port = serve(404, b"gone".to_vec());
        let refused = fetch_locally(port, &mut |_| Ok(()));
        assert!(
            matches!(refused, Err(DictationError::ModelDownloadFailed(_))),
            "{refused:?}"
        );

        let port = serve(200, vec![7; 1024]);
        let stopped = fetch_locally(port, &mut |_| Err(DictationError::ModelCorrupt));
        assert_eq!(stopped, Err(DictationError::ModelCorrupt));
    }

    #[test]
    fn only_success_not_allowed_and_missing_count_as_a_permission_answer() {
        assert!(permission_answered(&Ok(())));
        assert!(permission_answered(&Err(
            DictationError::MicrophoneNotAllowed.code().to_owned()
        )));
        assert!(permission_answered(&Err(DictationError::MicrophoneMissing
            .code()
            .to_owned())));
        for code in [
            DictationError::NotRecording.code(),
            DictationError::AlreadyRecording.code(),
            DictationError::MicrophoneUnavailable("timeout".into()).code(),
            DictationError::ModelMissing.code(),
        ] {
            assert!(!permission_answered(&Err(code.to_owned())), "{code}");
        }
    }

    #[test]
    fn a_model_is_never_fetched_over_plain_http() {
        let port = serve(200, vec![7; 1024]);
        let https = Https {
            stop: Arc::new(Stop::default()),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        };
        let refused = https.fetch(&format!("http://127.0.0.1:{port}/model.bin"), &mut |_| {
            panic!("nothing may arrive")
        });
        assert!(
            matches!(refused, Err(DictationError::ModelDownloadFailed(_))),
            "{refused:?}"
        );
    }

    #[test]
    fn model_choice_persists_atomically_and_rejects_unknown_or_invalid_files() {
        let directory = tempfile::tempdir().unwrap();
        let store = ModelChoiceStore::in_directory(directory.path());
        assert_eq!(store.read().unwrap(), None);

        store.write(WhisperModel::SmallQ5).unwrap();
        assert_eq!(store.read().unwrap(), Some(WhisperModel::SmallQ5));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(directory.path().join(MODEL_CHOICE_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let path = directory.path().join(MODEL_CHOICE_FILE);
        std::fs::write(&path, r#"{"schema_version":1,"model_id":"unknown"}"#).unwrap();
        assert!(store.read().unwrap_err().contains("unknown"));

        std::fs::write(
            &path,
            r#"{"schema_version":2,"model_id":"whisper-small-q5_1"}"#,
        )
        .unwrap();
        assert!(store.read().unwrap_err().contains("version"));

        std::fs::write(&path, "x".repeat(MODEL_CHOICE_MAX_BYTES as usize + 1)).unwrap();
        assert!(store.read().unwrap_err().contains("size limit"));

        // Shelf falls back cleanly to the default without clobbering the file.
        let shelf = Shelf::in_directory(directory.path());
        assert_eq!(shelf.active_model(), WhisperModel::default());

        #[cfg(unix)]
        {
            let target = directory.path().join("elsewhere.json");
            std::fs::write(
                &target,
                r#"{"schema_version":1,"model_id":"whisper-small-q5_1"}"#,
            )
            .unwrap();
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&target, &path).unwrap();
            assert!(store.read().unwrap_err().contains("regular file"));
            assert!(store
                .write(WhisperModel::SmallQ5)
                .unwrap_err()
                .contains("symlink"));
        }
    }

    #[test]
    fn non_full_windows_cannot_choose_a_specific_download_model() {
        assert_eq!(
            resolve_download_target(
                Some("whisper-small-q5_1"),
                false,
                WhisperModel::LargeV3TurboQ5
            ),
            Err("full_window_required".to_owned())
        );
        assert_eq!(
            resolve_download_target(None, false, WhisperModel::LargeV3TurboQ5),
            Ok((WhisperModel::LargeV3TurboQ5, false))
        );
        assert_eq!(
            resolve_download_target(
                Some("whisper-small-q5_1"),
                true,
                WhisperModel::LargeV3TurboQ5
            ),
            Ok((WhisperModel::SmallQ5, true))
        );
        assert_eq!(
            resolve_download_target(Some("unknown"), true, WhisperModel::LargeV3TurboQ5),
            Err("unknown_model".to_owned())
        );
    }

    #[test]
    fn composer_status_keeps_previous_installed_model_ready_during_other_download_and_after_cancel()
    {
        let directory = tempfile::tempdir().unwrap();
        let shelf = Shelf::in_directory(directory.path());
        let default_path = shelf
            .store
            .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
        std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
        std::fs::File::create(&default_path)
            .unwrap()
            .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
            .unwrap();

        let download = Download::default();
        let stop = Arc::new(Stop::default());
        lock(&download.state).active = Some(ActiveDownload {
            model: WhisperModel::LargeV3Q5,
            activate_when_ready: true,
            stop: Arc::clone(&stop),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        });

        let during = composer_model_status(&shelf, &download).unwrap();
        assert_eq!(during.model, "ready");
        assert_eq!(
            during.model_bytes,
            WhisperModel::LargeV3TurboQ5.descriptor().bytes
        );
        assert_eq!(during.download_failure, None);

        assert!(download.cancel_active());
        assert!(stop.stopped());
        assert!(
            !lock(&download.state)
                .active
                .as_ref()
                .unwrap()
                .activate_when_ready
        );
        let after_cancel = composer_model_status(&shelf, &download).unwrap();
        assert_eq!(after_cancel.model, "ready");
        assert_eq!(after_cancel.download_failure, None);

        // Fresh install: cancelling while no model is installed immediately
        // reports `model_download_cancelled` (never a bogus failure) while
        // `snapshot_models` keeps `downloading: true` until the worker clears `active`.
        let fresh_dir = tempfile::tempdir().unwrap();
        let fresh_shelf = Shelf::in_directory(fresh_dir.path());
        let fresh_download = Download::default();
        lock(&fresh_download.state).active = Some(ActiveDownload {
            model: WhisperModel::LargeV3TurboQ5,
            activate_when_ready: true,
            stop: Arc::new(Stop::default()),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        });
        assert!(fresh_download.cancel_active());
        let fresh_composer = composer_model_status(&fresh_shelf, &fresh_download).unwrap();
        assert_eq!(fresh_composer.model, "missing");
        assert_eq!(
            fresh_composer.download_failure,
            Some(DictationError::ModelDownloadCancelled.code())
        );
        let fresh_turns = Mutex::new(Turns::default());
        let fresh_settings = snapshot_models(&fresh_shelf, &fresh_download, &fresh_turns);
        assert!(
            fresh_settings
                .models
                .iter()
                .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
                .unwrap()
                .downloading
        );
    }

    #[test]
    fn shelf_refuses_selecting_an_uninstalled_model_and_keeps_the_previous_one_active() {
        let directory = tempfile::tempdir().unwrap();
        let shelf = Shelf::in_directory(directory.path());
        assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);

        let default_path = shelf
            .store
            .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
        std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
        std::fs::File::create(&default_path)
            .unwrap()
            .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
            .unwrap();

        // Uninstalled target cannot become active.
        assert_eq!(
            shelf.select_installed(WhisperModel::SmallQ5),
            Err(DictationError::ModelMissing.code().to_owned())
        );
        assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);

        // Once installed, selecting persists and survives reload.
        let small_path = shelf.store.path(&WhisperEngine::new(WhisperModel::SmallQ5));
        std::fs::File::create(&small_path)
            .unwrap()
            .set_len(WhisperModel::SmallQ5.descriptor().bytes)
            .unwrap();
        shelf.select_installed(WhisperModel::SmallQ5).unwrap();
        assert_eq!(shelf.active_model(), WhisperModel::SmallQ5);

        let reloaded = Shelf::in_directory(directory.path());
        assert_eq!(reloaded.active_model(), WhisperModel::SmallQ5);
    }

    #[test]
    fn snapshot_reports_downloading_and_failure_per_model_without_clearing_the_active_one() {
        let directory = tempfile::tempdir().unwrap();
        let shelf = Shelf::in_directory(directory.path());
        let default_path = shelf
            .store
            .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
        std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
        std::fs::File::create(&default_path)
            .unwrap()
            .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
            .unwrap();

        let download = Download::default();
        download.received.store(42_000, Ordering::Relaxed);
        lock(&download.state).active = Some(ActiveDownload {
            model: WhisperModel::LargeV3Q5,
            activate_when_ready: true,
            stop: Arc::new(Stop::default()),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        });

        let turns = Mutex::new(Turns::default());
        lock(&turns)
            .begin("main", 1, WhisperModel::LargeV3TurboQ5)
            .unwrap();
        let during = snapshot_models(&shelf, &download, &turns);
        assert_eq!(during.active_model_id, WhisperModel::LargeV3TurboQ5.id());
        assert!(during.busy);
        assert_eq!(
            during.recording_model_id,
            Some(WhisperModel::LargeV3TurboQ5.id())
        );
        let turbo = during
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
            .unwrap();
        assert!(turbo.installed && !turbo.downloading && turbo.is_default);
        assert_eq!(turbo.file_name, "ggml-large-v3-turbo-q5_0.bin");
        let large = during
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::LargeV3Q5.id())
            .unwrap();
        assert!(!large.installed && large.downloading && large.received_bytes == 42_000);
        assert_eq!(large.file_name, "ggml-large-v3-q5_0.bin");

        {
            let mut state = lock(&download.state);
            state.active = None;
            state.failure = Some((WhisperModel::LargeV3Q5, "model_download_failed"));
        }
        lock(&turns).end(1);
        let after_failure = snapshot_models(&shelf, &download, &turns);
        assert_eq!(
            after_failure.active_model_id,
            WhisperModel::LargeV3TurboQ5.id()
        );
        let failed = after_failure
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::LargeV3Q5.id())
            .unwrap();
        assert_eq!(failed.download_failure, Some("model_download_failed"));
        let turbo_after = after_failure
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
            .unwrap();
        assert_eq!(turbo_after.download_failure, None);
    }

    #[test]
    fn cancelling_a_stalled_fetch_stops_promptly_without_waiting_for_read_timeout() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let port = listener.local_addr().unwrap().port();
        // Accept the connection and never send a response so the fetch blocks.
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                let _ = done_rx.recv_timeout(Duration::from_secs(5));
            }
        });

        let stop = Arc::new(Stop::default());
        let notify = Arc::new(tokio::sync::Notify::new());
        let stop_trigger = Arc::clone(&stop);
        let notify_trigger = Arc::clone(&notify);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            stop_trigger.stop();
            notify_trigger.notify_waiters();
        });

        let started = Instant::now();
        let client = client().build().expect("a client");
        let result = receive(
            &client,
            &format!("http://127.0.0.1:{port}/model.bin"),
            &stop,
            &notify,
            &mut |_| Ok(()),
        );
        let _ = done_tx.send(());
        assert_eq!(result, Err(DictationError::ModelDownloadCancelled));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn removing_a_model_deletes_unused_files_and_refuses_active_recording_or_downloading_ones() {
        let directory = tempfile::tempdir().unwrap();
        let shelf = Shelf::in_directory(directory.path());
        for model in [WhisperModel::SmallQ5, WhisperModel::LargeV3TurboQ5] {
            let path = shelf.store.path(&WhisperEngine::new(model));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::File::create(&path)
                .unwrap()
                .set_len(model.descriptor().bytes)
                .unwrap();
        }
        shelf
            .select_installed(WhisperModel::LargeV3TurboQ5)
            .unwrap();

        let download = Download::default();
        let turns = Mutex::new(Turns::default());

        // Active model cannot be removed.
        assert_eq!(
            remove_unused_model(&shelf, &download, &turns, WhisperModel::LargeV3TurboQ5)
                .err()
                .as_deref(),
            Some("model_in_use")
        );
        assert!(shelf
            .store
            .installed(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5)));

        // A model currently recording cannot be removed even after another model
        // is selected for the next turn.
        lock(&turns)
            .begin("main", 1, WhisperModel::SmallQ5)
            .expect("recording turn");
        assert_eq!(
            remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5)
                .err()
                .as_deref(),
            Some("model_in_use")
        );
        assert!(shelf
            .store
            .installed(&WhisperEngine::new(WhisperModel::SmallQ5)));
        lock(&turns).end(1);

        // A downloading model cannot be removed.
        lock(&download.state).active = Some(ActiveDownload {
            model: WhisperModel::LargeV3Q5,
            activate_when_ready: true,
            stop: Arc::new(Stop::default()),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        });
        assert_eq!(
            remove_unused_model(&shelf, &download, &turns, WhisperModel::LargeV3Q5)
                .err()
                .as_deref(),
            Some("model_in_use")
        );
        // A failed switch to an uninstalled model must not clear an unrelated
        // download's pending activation.
        assert_eq!(
            activate_installed_model(&shelf, &download, WhisperModel::BaseQ5),
            Err(DictationError::ModelMissing.code().to_owned())
        );
        assert!(
            lock(&download.state)
                .active
                .as_ref()
                .unwrap()
                .activate_when_ready
        );
        lock(&download.state).active = None;

        // An installed model not in use is removed cleanly without touching the
        // active model or saved choice.
        let after = remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5).unwrap();
        assert!(!shelf
            .store
            .installed(&WhisperEngine::new(WhisperModel::SmallQ5)));
        assert!(shelf
            .store
            .installed(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5)));
        assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);
        assert_eq!(
            shelf.choice.read().unwrap(),
            Some(WhisperModel::LargeV3TurboQ5)
        );
        assert!(
            !after
                .models
                .iter()
                .find(|entry| entry.id == WhisperModel::SmallQ5.id())
                .unwrap()
                .installed
        );

        // Idempotent when already absent.
        assert!(remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5).is_ok());
    }
}
