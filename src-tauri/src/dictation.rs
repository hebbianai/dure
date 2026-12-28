//! Dictation in the composer: the thin wiring between the webview and
//! `dure-dictation`.
//!
//! Which engine hears, which device listens and how a model arrives are
//! chosen in `shelf`, `microphone` and `Https` and nowhere else; the commands below know only the
//! traits. Speech is read on this computer and is never sent anywhere: the
//! one request this module makes is the download of the model's file.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use dure_dictation::{
    AudioSource, Dictation, DictationError, DictationFault, Ended, Engine, Fetch, Meter,
    ModelStore, Stop, WhisperEngine,
};
use tauri::{AppHandle, Manager, Runtime};

/// A loaded model holds as much memory as its file is long; one nobody has
/// spoken to for this long is let go and loaded again when next needed.
const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that hears nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the app's end waits for a turn it has stopped.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);

/// What dictation reads with, and where that is kept. To change the engine,
/// change what `shelf` returns.
#[derive(Clone)]
struct Shelf {
    engine: Arc<dyn Engine>,
    store: ModelStore,
}

fn shelf() -> Result<Shelf, String> {
    Ok(Shelf {
        engine: Arc::new(WhisperEngine),
        store: ModelStore::new(home()?.join("models")),
    })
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
    shelf: OnceLock<Shelf>,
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
    fn begin(&mut self, window: &str, id: u64) -> Option<Arc<Stop>> {
        if self.0.is_some() {
            return None;
        }
        let stop = Arc::new(Stop::default());
        self.0 = Some(Turn {
            id,
            window: window.into(),
            stop: Arc::clone(&stop),
            now: Now::Opening,
        });
        Some(stop)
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
    running: Mutex<bool>,
    received: AtomicU64,
    /// The code of what stopped the last download, until the next one starts.
    failure: Mutex<Option<&'static str>>,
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
    fn shelf(&self) -> Result<&Shelf, String> {
        if self.shelf.get().is_none() {
            let _ = self.shelf.set(shelf()?);
        }
        Ok(self.shelf.get().expect("set above"))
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
            let Shelf { engine, store } = self.shelf()?.clone();
            *slot = Some(Dictation::new(engine, microphone(app, &home()?)?, store));
        }
        f(slot.as_mut().expect("made above")).map_err(refused)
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
        tauri::async_runtime::spawn(close(app.clone()));
    }
}

/// Closes a microphone whose turn has ended. When another turn has begun, its
/// start closes it.
async fn close<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let state_of = app.clone();
    aside(app, move |dictation| {
        if lock(&state_of.state::<DictationState>().turns).0.is_none() {
            dictation.cancel();
        }
        Ok(())
    })
    .await
}

/// Lets go of the microphone and the model before the process ends. A loaded
/// model that is still there when the process ends can stop it with a crash.
pub(crate) fn end<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<DictationState>();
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

#[tauri::command]
pub(crate) async fn dictation_status<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
    turn: Option<u64>,
) -> Result<DictationStatus, String> {
    let state = app.state::<DictationState>();
    let Shelf { engine, store } = state.shelf()?;
    if !engine.supported() {
        return Err(refused(DictationError::EngineUnsupported));
    }
    let downloading = *lock(&state.download.running);
    let download_failure = *lock(&state.download.failure);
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
        model: match (store.installed(engine.as_ref()), downloading) {
            (true, _) => "ready",
            (false, true) => "downloading",
            (false, false) => "missing",
        },
        model_bytes: engine.model().bytes,
        on_graphics_chip: engine.on_graphics_chip(),
        received_bytes: state.download.received.load(Ordering::Relaxed),
        download_failure,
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

/// Starts fetching the model and returns at once; `dictation_status`
/// says how far it is. A download that is already going on is left alone.
#[tauri::command]
pub(crate) async fn dictation_model_download<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let state = app.state::<DictationState>();
    let Shelf { engine, store } = state.shelf()?.clone();
    let download = Arc::clone(&state.download);
    {
        let mut running = lock(&download.running);
        if *running {
            return Ok(());
        }
        *running = true;
    }
    download.received.store(0, Ordering::Relaxed);
    *lock(&download.failure) = None;
    let spawned = std::thread::Builder::new()
        .name("dictation-model".into())
        .spawn({
            let download = Arc::clone(&download);
            move || {
                let result = store.install(engine.as_ref(), &Https, &|received| {
                    download.received.store(received, Ordering::Relaxed)
                });
                if let Err(error) = result {
                    eprintln!("[dictation] {error}");
                    if let Some(fault) = DictationFault::from_error(&error) {
                        record_fault(fault, 1);
                    }
                    *lock(&download.failure) = Some(error.code());
                }
                *lock(&download.running) = false;
            }
        });
    if let Err(error) = spawned {
        *lock(&download.running) = false;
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
    let stop = lock(&state.turns)
        .begin(webview.label(), turn)
        .ok_or_else(|| refused(DictationError::AlreadyRecording))?;
    let opening = (webview.label() == crate::quick_message::QUICK_MESSAGE_LABEL).then(|| {
        let may_prompt = !state.permission_answered.load(Ordering::Relaxed);
        crate::quick_message::dictation_opening(&app, may_prompt, Arc::clone(&stop))
    });
    let state_of = app.clone();
    let started = aside(app.clone(), move |dictation| {
        // One whose turn has ended and that nobody closed yet.
        dictation.cancel();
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
/// as each of them stays on HTTPS.
struct Https;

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
        receive(&client, url, sink)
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

/// Hands the body at `url` to `sink` as it arrives.
fn receive(
    client: &reqwest::Client,
    url: &str,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
) -> Result<(), DictationError> {
    let failed = |detail: String| DictationError::ModelDownloadFailed(detail);
    tauri::async_runtime::block_on(async {
        let mut response = client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| failed(error.without_url().to_string()))?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| failed(error.without_url().to_string()))?
        {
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
        let stop = turns.begin("main", 7).expect("the first turn");
        assert!(turns.stop(|turn| turn.window == "main"));
        assert!(stop.stopped());
        assert!(!turns.listen(7, Arc::new(Open)));
        // Its late calls do nothing to the next one.
        let next = turns.begin("quick", 8).expect("a turn after it");
        turns.end(7);
        assert!(!turns.stop(|turn| turn.id == 7));
        assert!(turns.read(7).is_none());
        assert!(turns.listen(8, Arc::new(Open)));
        assert!(!next.stopped());
    }

    #[test]
    fn what_was_said_is_read_for_a_box_that_has_gone_and_before_another_turn() {
        let mut turns = Turns::default();
        let stop = turns.begin("quick", 7).expect("the first turn");
        assert!(turns.read(7).is_none());
        assert!(turns.listen(7, Arc::new(Open)));
        assert!(turns.read(7).is_some());
        assert!(!turns.stop(|turn| turn.window == "quick"));
        assert!(!stop.stopped());
        assert!(turns.begin("main", 8).is_none());
        turns.end(7);
        assert!(turns.begin("main", 8).is_some());
    }

    #[test]
    fn the_person_can_end_a_turn_while_its_words_are_read() {
        let mut turns = Turns::default();
        let stop = turns.begin("main", 7).expect("the first turn");
        assert!(turns.listen(7, Arc::new(Open)));
        assert!(turns.read(7).is_some());
        assert!(!turns.cancel(8));
        assert!(!stop.stopped());
        assert!(turns.cancel(7));
        assert!(stop.stopped());
        assert!(turns.begin("main", 8).is_some());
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
        receive(&client, &format!("http://127.0.0.1:{port}/model.bin"), sink)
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
        let refused = Https.fetch(&format!("http://127.0.0.1:{port}/model.bin"), &mut |_| {
            panic!("nothing may arrive")
        });
        assert!(
            matches!(refused, Err(DictationError::ModelDownloadFailed(_))),
            "{refused:?}"
        );
    }
}
