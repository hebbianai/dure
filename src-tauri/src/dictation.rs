//! Dictation in the composer: the thin wiring between the webview and
//! `dure-dictation`.
//!
//! Which engine hears, which device listens and how a model arrives are
//! chosen in `parts` and nowhere else; the commands below know only the
//! traits. Speech is read on this computer and is never sent anywhere: the
//! one request this module makes is the download of the model's file.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use dure_dictation::{
    AudioSource, Dictation, DictationError, Engine, Fetch, Microphone, ModelStore, WhisperEngine,
};

/// A loaded model holds as much memory as its file is long; one nobody has
/// spoken to for this long is let go and loaded again when next needed.
const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that hears nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// The parts dictation runs on. To change the engine, the device or the way
/// models arrive, change what this returns.
fn parts(store: ModelStore) -> Dictation {
    let engines: Vec<Arc<dyn Engine>> = vec![Arc::new(WhisperEngine)];
    let source: Box<dyn AudioSource> = Box::new(Microphone);
    Dictation::new(engines, source, store)
}

fn fetcher() -> impl Fetch {
    Https
}

#[derive(Default)]
pub(crate) struct DictationState {
    dictation: Mutex<Option<Dictation>>,
    download: Arc<Download>,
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
    /// Runs `f` on the one dictation, made on first use: the app's home may
    /// not be there when the app starts.
    fn with<T>(
        &self,
        f: impl FnOnce(&mut Dictation) -> Result<T, DictationError>,
    ) -> Result<T, String> {
        let mut slot = lock(&self.dictation);
        if slot.is_none() {
            *slot = Some(parts(model_store()?));
        }
        f(slot.as_mut().expect("made above")).map_err(refused)
    }
}

fn model_store() -> Result<ModelStore, String> {
    let (root, _) = crate::app_home::app_root_resolution()?;
    crate::app_home::ensure_app_root(&root).map_err(|error| error.to_string())?;
    Ok(ModelStore::new(root.join("dictation").join("models")))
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
    recording: bool,
    /// How loud the microphone is now, 0 to 1.
    level: f32,
}

#[tauri::command]
pub(crate) fn dictation_status(
    state: tauri::State<'_, DictationState>,
) -> Result<DictationStatus, String> {
    let downloading = *lock(&state.download.running);
    let received_bytes = state.download.received.load(Ordering::Relaxed);
    let download_failure = *lock(&state.download.failure);
    // While speech is being read the dictation is held; nothing is recording
    // then, and the model that reads it is there.
    let held = matches!(state.dictation.try_lock(), Err(TryLockError::WouldBlock));
    if held {
        return Ok(DictationStatus {
            model: "ready",
            model_bytes: 0,
            received_bytes,
            download_failure,
            recording: false,
            level: 0.0,
        });
    }
    state.with(|dictation| {
        let (engine, model) = dictation.resolve(None, None)?;
        let installed = dictation.store().installed(engine.id(), model);
        Ok(DictationStatus {
            model: match (installed, downloading) {
                (true, _) => "ready",
                (false, true) => "downloading",
                (false, false) => "missing",
            },
            model_bytes: model.bytes,
            received_bytes,
            download_failure,
            recording: dictation.recording(),
            level: dictation.level().unwrap_or(0.0),
        })
    })
}

/// Starts fetching the default model and returns at once; `dictation_status`
/// says how far it is. A download that is already going on is left alone.
#[tauri::command]
pub(crate) fn dictation_model_download(
    state: tauri::State<'_, DictationState>,
) -> Result<(), String> {
    let (engine, model, store) = state.with(|dictation| {
        let (engine, model) = dictation.resolve(None, None)?;
        Ok((engine, model, dictation.store().clone()))
    })?;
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
                let result = store.install(engine.id(), model, &fetcher(), &|received| {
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

#[tauri::command]
pub(crate) fn dictation_start(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    state.with(|dictation| dictation.start(None, None))
}

#[tauri::command]
pub(crate) fn dictation_cancel(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    state.with(|dictation| {
        dictation.cancel();
        Ok(())
    })
}

#[derive(serde::Serialize)]
pub(crate) struct DictationTranscript {
    text: String,
    language: Option<String>,
}

/// Stops the recording and reads it. Reading takes seconds, so it runs off
/// the thread that answers the webview.
#[tauri::command]
pub(crate) async fn dictation_finish<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<DictationTranscript, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let transcript = app
            .state::<DictationState>()
            .with(|dictation| dictation.finish(None, None))?;
        let _ = std::thread::Builder::new()
            .name("dictation-idle".into())
            .spawn(move || {
                std::thread::sleep(MODEL_IDLE);
                let _ = app.state::<DictationState>().with(|dictation| {
                    dictation.unload_idle(MODEL_IDLE);
                    Ok(())
                });
            });
        Ok(DictationTranscript {
            text: transcript.text,
            language: transcript.language,
        })
    })
    .await
    .map_err(|error| error.to_string())?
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
