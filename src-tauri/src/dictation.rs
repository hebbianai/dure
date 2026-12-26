//! Dictation in the composer: the thin wiring between the webview and
//! `dure-dictation`.
//!
//! Which engine hears, which device listens and how a model arrives are
//! chosen in `parts` and nowhere else; the commands below know only the
//! traits. Speech is read on this computer and is never sent anywhere: the
//! one request this module makes is the download of the model's file.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use dure_dictation::{
    AudioSource, Dictation, DictationError, Engine, Fetch, Meter, ModelDescriptor, ModelStore,
    WhisperEngine,
};
use tauri::{AppHandle, Manager, Runtime};

/// A loaded model holds as much memory as its file is long; one nobody has
/// spoken to for this long is let go and loaded again when next needed.
const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that hears nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the app's end waits for speech that is still being read.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);

/// The parts dictation runs on. To change the engine, the device or the way
/// models arrive, change what this returns.
fn parts<R: Runtime>(app: &AppHandle<R>) -> Result<Dictation, String> {
    let home = home()?;
    let engines: Vec<Arc<dyn Engine>> = vec![Arc::new(WhisperEngine)];
    let source = microphone(app, &home)?;
    Ok(Dictation::new(
        engines,
        source,
        ModelStore::new(home.join("models")),
    ))
}

fn home() -> Result<std::path::PathBuf, String> {
    let (root, _) = crate::app_home::app_root_resolution()?;
    crate::app_home::ensure_app_root(&root).map_err(|error| error.to_string())?;
    Ok(root.join("dictation"))
}

/// The model dictation reads with, and where it is kept.
struct Shelf {
    engine: &'static str,
    model: &'static ModelDescriptor,
    store: ModelStore,
}

#[cfg(not(target_os = "macos"))]
fn microphone<R: Runtime>(
    _: &AppHandle<R>,
    _: &std::path::Path,
) -> Result<Box<dyn AudioSource>, String> {
    Ok(Box::new(dure_dictation::Microphone))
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
    let bundled = app
        .path()
        .resource_dir()
        .map_err(|error| error.to_string())?
        .join(HELPER);
    let carried = if cfg!(debug_assertions) && !bundled.exists() {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(HELPER)
    } else {
        bundled
    };
    Ok(Box::new(dure_dictation::helper::HelperMicrophone::new(
        carried,
        home.join("helper"),
    )))
}

fn fetcher() -> impl Fetch {
    Https
}

#[derive(Default)]
pub(crate) struct DictationState {
    /// Held while a recording starts and while speech is read, for seconds or
    /// longer. Nothing that only looks waits for it.
    dictation: Mutex<Option<Dictation>>,
    turns: Mutex<Turns>,
    shelf: OnceLock<Shelf>,
    download: Arc<Download>,
}

/// Whose turn it is to dictate. A turn begins with the press, before anything
/// is waited for, so it can end while its microphone is still opening.
#[derive(Default)]
struct Turns {
    last: u64,
    now: Option<Turn>,
}

struct Turn {
    id: u64,
    window: String,
    /// While the microphone is open for it.
    meter: Option<Arc<dyn Meter>>,
}

impl Turns {
    fn begin(&mut self, window: &str) -> Option<u64> {
        if self.now.is_some() {
            return None;
        }
        self.last += 1;
        self.now = Some(Turn {
            id: self.last,
            window: window.into(),
            meter: None,
        });
        Some(self.last)
    }

    /// Notes that the turn's microphone is open, or that it closed. False when
    /// the turn has ended.
    fn listen(&mut self, id: u64, meter: Option<Arc<dyn Meter>>) -> bool {
        match self.now.as_mut().filter(|turn| turn.id == id) {
            Some(turn) => {
                turn.meter = meter;
                true
            }
            None => false,
        }
    }

    fn end(&mut self, id: u64) -> bool {
        self.now.take_if(|turn| turn.id == id).is_some()
    }

    fn end_of(&mut self, window: &str) -> bool {
        self.now.take_if(|turn| turn.window == window).is_some()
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

/// The code a client shows words for; the detail goes to the log only.
fn refused(error: DictationError) -> String {
    eprintln!("[dictation] {error}");
    error.code().to_string()
}

impl DictationState {
    fn shelf(&self) -> Result<&Shelf, String> {
        if let Some(shelf) = self.shelf.get() {
            return Ok(shelf);
        }
        let store = ModelStore::new(home()?.join("models"));
        Ok(self.shelf.get_or_init(|| Shelf {
            engine: WhisperEngine.id(),
            model: &WhisperEngine.models()[0],
            store,
        }))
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
            *slot = Some(parts(app)?);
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
    if lock(&state.turns).end_of(window) {
        tauri::async_runtime::spawn(close(app.clone()));
    }
}

/// Closes a microphone whose turn has ended. When another turn has begun, its
/// start closes it.
async fn close<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let state_of = app.clone();
    aside(app, move |dictation| {
        if lock(&state_of.state::<DictationState>().turns)
            .now
            .is_none()
        {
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
    lock(&state.turns).now = None;
    let until = Instant::now() + EXIT_TIMEOUT;
    loop {
        match state.dictation.try_lock() {
            Ok(mut slot) => return drop(slot.take()),
            Err(TryLockError::Poisoned(slot)) => return drop(slot.into_inner().take()),
            Err(TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => return,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationStatus {
    /// `missing`, `downloading` or `ready`.
    model: &'static str,
    /// How long the model's file is, for the person who is asked to
    /// download it and for the progress of the download.
    model_bytes: u64,
    received_bytes: u64,
    download_failure: Option<&'static str>,
    /// The turn whose microphone is open.
    recording: Option<u64>,
    /// How loud the microphone is now, 0 to 1.
    level: f32,
    /// Whether the open recording hears nothing more.
    ended: bool,
}

#[tauri::command]
pub(crate) async fn dictation_status<R: Runtime>(
    app: AppHandle<R>,
) -> Result<DictationStatus, String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let downloading = *lock(&state.download.running);
    let download_failure = *lock(&state.download.failure);
    let open = lock(&state.turns)
        .now
        .as_ref()
        .and_then(|turn| Some((turn.id, turn.meter.clone()?)));
    Ok(DictationStatus {
        model: match (
            shelf.store.installed(shelf.engine, shelf.model),
            downloading,
        ) {
            (true, _) => "ready",
            (false, true) => "downloading",
            (false, false) => "missing",
        },
        model_bytes: shelf.model.bytes,
        received_bytes: state.download.received.load(Ordering::Relaxed),
        download_failure,
        recording: open.as_ref().map(|(id, _)| *id),
        level: open.as_ref().map_or(0.0, |(_, meter)| meter.level()),
        ended: open.is_some_and(|(_, meter)| meter.ended()),
    })
}

/// Starts fetching the default model and returns at once; `dictation_status`
/// says how far it is. A download that is already going on is left alone.
#[tauri::command]
pub(crate) async fn dictation_model_download<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let state = app.state::<DictationState>();
    let shelf = state.shelf()?;
    let (engine, model, store) = (shelf.engine, shelf.model, shelf.store.clone());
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
                let result = store.install(engine, model, &fetcher(), &|received| {
                    download.received.store(received, Ordering::Relaxed)
                });
                if let Err(error) = result {
                    eprintln!("[dictation] {error}");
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

/// Opens the microphone and answers with the turn that `dictation_finish` and
/// `dictation_cancel` name.
#[tauri::command]
pub(crate) async fn dictation_start<R: Runtime>(
    app: AppHandle<R>,
    webview: tauri::Webview<R>,
) -> Result<u64, String> {
    let state = app.state::<DictationState>();
    let turn = lock(&state.turns)
        .begin(webview.label())
        .ok_or_else(|| refused(DictationError::AlreadyRecording))?;
    let state_of = app.clone();
    let started = aside(app.clone(), move |dictation| {
        let turns = &state_of.state::<DictationState>().turns;
        // It may have ended while this waited.
        if !lock(turns).listen(turn, None) {
            return Err(DictationError::NotRecording);
        }
        // One whose turn has ended and that nobody closed yet.
        dictation.cancel();
        let meter = dictation.start(None, None)?;
        if !lock(turns).listen(turn, Some(meter)) {
            dictation.cancel();
            return Err(DictationError::NotRecording);
        }
        Ok(turn)
    })
    .await;
    if started.is_err() {
        lock(&state.turns).end(turn);
    }
    started
}

#[tauri::command]
pub(crate) async fn dictation_cancel<R: Runtime>(
    app: AppHandle<R>,
    turn: u64,
) -> Result<(), String> {
    if !lock(&app.state::<DictationState>().turns).end(turn) {
        return Ok(());
    }
    close(app).await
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
    // The turn goes on until its speech is read, so no other takes its place.
    if !lock(&state.turns).listen(turn, None) {
        return Err(refused(DictationError::NotRecording));
    }
    let read = aside(app.clone(), |dictation| dictation.finish(None, None)).await;
    lock(&state.turns).end(turn);
    let transcript = read?;
    let _ = std::thread::Builder::new()
        .name("dictation-idle".into())
        .spawn(move || {
            std::thread::sleep(MODEL_IDLE);
            let _ = app.state::<DictationState>().with(&app, |dictation| {
                dictation.unload_idle(MODEL_IDLE);
                Ok(())
            });
        });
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
        fn ended(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_turn_that_ended_while_it_waited_never_opens_the_microphone() {
        let mut turns = Turns::default();
        let turn = turns.begin("main").expect("the first turn");
        assert!(turns.end_of("main"));
        assert!(!turns.listen(turn, Some(Arc::new(Open))));
        // Its late calls do nothing to the next one.
        let next = turns.begin("quick").expect("a turn after it");
        assert!(!turns.end(turn));
        assert!(turns.listen(next, Some(Arc::new(Open))));
    }

    #[test]
    fn one_turn_at_a_time_and_only_its_own_window_ends_it() {
        let mut turns = Turns::default();
        let turn = turns.begin("main").expect("the first turn");
        assert_eq!(turns.begin("quick"), None);
        assert!(!turns.end_of("quick"));
        assert!(turns.end(turn));
        assert!(turns.begin("quick").is_some());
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
