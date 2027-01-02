//! The app's update: the Beta or the Stable feed, as the person chose under
//! App updates (#2865), and the download and install of what it offers.
//!
//! Both feeds offer the same signed files. The window says which feed it
//! reads and never passes a URL. The transfer, the signature check and the
//! install are the updater plugin's; its own window commands can't stop a
//! download, so the app has these instead (#4105).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::{ipc::Channel, Manager, Resource, ResourceId, Url};
use tauri_plugin_updater::{Update, UpdaterBuilder, UpdaterExt};

/// The feeds the release tooling writes (`scripts/lib/release-feed.mjs`;
/// `scripts/release-distribution.test.mjs` checks that both match).
const BETA_FEED: &str =
    "https://raw.githubusercontent.com/hebbianai/hebbian-releases/main/beta/latest.json";
const STABLE_FEED: &str =
    "https://raw.githubusercontent.com/hebbianai/hebbian-releases/main/stable/latest.json";

/// What the window's `AppUpdate` class reads (`src/lib/ipc/appUpdateFeed.ts`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppUpdateOffer {
    rid: ResourceId,
    current_version: String,
    version: String,
    body: Option<String>,
    /// What changed in this release and the ones before it, as the feed lists
    /// it (#5714). The window reads and checks it.
    whats_new: Option<serde_json::Value>,
}

/// How far a download is, as the window's `AppUpdateDownloadEvent`.
#[derive(Clone, Serialize)]
#[serde(tag = "event", content = "data")]
pub(crate) enum DownloadEvent {
    #[serde(rename_all = "camelCase")]
    Started { content_length: Option<u64> },
    #[serde(rename_all = "camelCase")]
    Progress { chunk_length: usize },
    /// The transfer is over; the signature is not checked yet.
    Finished,
}

/// The update's package: about 200 MB of memory while there is one.
enum Package {
    None,
    Downloading(tokio::task::AbortHandle),
    /// Downloaded, and its signature checked.
    Ready(Vec<u8>),
}

/// One offered release and its package, until the window closes it.
pub(crate) struct AppUpdate {
    update: Update,
    package: Mutex<Package>,
}

impl Resource for AppUpdate {
    fn close(self: Arc<Self>) {
        self.drop_package();
    }
}

impl AppUpdate {
    fn new(update: Update) -> Self {
        Self {
            update,
            package: Mutex::new(Package::None),
        }
    }

    fn package(&self) -> MutexGuard<'_, Package> {
        self.package.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Downloads the package and checks its signature. A download that fails
    /// or is cancelled keeps none of it.
    async fn download(
        &self,
        on_event: impl Fn(DownloadEvent) + Send + Sync + 'static,
    ) -> Result<(), String> {
        let task = {
            let mut package = self.package();
            if matches!(*package, Package::Downloading(_)) {
                return Err("app_update_busy: this update is already downloading".into());
            }
            let update = self.update.clone();
            // A task of its own, so cancelling drops the transfer and what it
            // has read at once.
            let task = tauri::async_runtime::spawn(async move {
                let mut started = false;
                update
                    .download(
                        |chunk_length, content_length| {
                            if !std::mem::replace(&mut started, true) {
                                on_event(DownloadEvent::Started { content_length });
                            }
                            on_event(DownloadEvent::Progress { chunk_length });
                        },
                        || on_event(DownloadEvent::Finished),
                    )
                    .await
            });
            *package = Package::Downloading(task.inner().abort_handle());
            task
        };
        let downloaded = task.await;
        let mut package = self.package();
        if !matches!(*package, Package::Downloading(_)) {
            return Err("app_update_cancelled".into());
        }
        *package = Package::None;
        let bytes = downloaded
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        *package = Package::Ready(bytes);
        Ok(())
    }

    /// Stops a download under way, and lets go of a finished one.
    fn drop_package(&self) {
        if let Package::Downloading(task) = std::mem::replace(&mut *self.package(), Package::None) {
            task.abort();
        }
    }

    /// Installs the package. One that could not be installed is kept, so the
    /// person can try again without another download.
    fn install(&self) -> Result<(), String> {
        let mut package = self.package();
        let Package::Ready(bytes) = &*package else {
            return Err("app_update_missing: nothing is downloaded".into());
        };
        self.update
            .install(bytes)
            .map_err(|error| error.to_string())?;
        *package = Package::None;
        Ok(())
    }
}

fn offer(webview: &tauri::Webview, rid: ResourceId) -> Result<Arc<AppUpdate>, String> {
    webview
        .resources_table()
        .get::<AppUpdate>(rid)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn app_update_download(
    webview: tauri::Webview,
    rid: ResourceId,
    on_event: Channel<DownloadEvent>,
) -> Result<(), String> {
    offer(&webview, rid)?
        .download(move |event| {
            let _ = on_event.send(event);
        })
        .await
}

#[tauri::command]
pub(crate) async fn app_update_cancel(
    webview: tauri::Webview,
    rid: ResourceId,
) -> Result<(), String> {
    offer(&webview, rid)?.drop_package();
    Ok(())
}

/// On Windows the app exits once the installer has started; elsewhere the
/// window restarts it.
#[tauri::command]
pub(crate) async fn app_update_install(
    webview: tauri::Webview,
    rid: ResourceId,
) -> Result<(), String> {
    offer(&webview, rid)?.install()
}

#[tauri::command]
pub(crate) async fn app_update_check(
    webview: tauri::Webview,
    beta: bool,
) -> Result<Option<AppUpdateOffer>, String> {
    // Only the app's own windows show an update and prepare a restart, and
    // without an offer the other commands have nothing to act on.
    if webview.label() == crate::durable_window_exit::QUICK_MESSAGE_LABEL {
        return Err("app_update_unavailable: the quick message box shows no updates".into());
    }
    // A worktree build updates by being rebuilt, and has no updater plugin.
    if crate::worktree_release::profile()
        .map_err(|error| error.to_string())?
        .is_some()
    {
        return Err("app_update_unavailable: a worktree build updates by being rebuilt".into());
    }
    let feed = Url::parse(if beta { BETA_FEED } else { STABLE_FEED })
        .map_err(|error| error.to_string())?;
    let Some(update) = newer_release(webview.updater_builder(), feed, beta).await? else {
        return Ok(None);
    };
    Ok(Some(AppUpdateOffer {
        current_version: update.current_version.clone(),
        version: update.version.clone(),
        body: update.body.clone(),
        whats_new: whats_new(&update),
        rid: webview.resources_table().add(AppUpdate::new(update)),
    }))
}

/// The feed's `whats_new`, which the updater plugin doesn't know.
fn whats_new(update: &Update) -> Option<serde_json::Value> {
    update.raw_json.get("whats_new").cloned()
}

/// The release on `feed` that is newer than this app, if there is one.
/// Before the first Stable version exists the Stable feed isn't there: that
/// is "nothing newer", so the app keeps the version it has.
async fn newer_release(
    builder: UpdaterBuilder,
    feed: Url,
    beta: bool,
) -> Result<Option<Update>, String> {
    let updater = builder
        .endpoints(vec![feed])
        .and_then(UpdaterBuilder::build)
        .map_err(|error| error.to_string())?;
    match updater.check().await {
        // Until the first Stable version is written there is no Stable feed,
        // which is nothing newer. The plugin reports every unsuccessful status
        // as ReleaseNotFound, so this goes with the first Stable version
        // (#2865); after that a Stable feed it can't read is an error, as
        // Beta's is.
        Err(tauri_plugin_updater::Error::ReleaseNotFound) if !beta => Ok(None),
        result => result.map_err(|error| error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

    /// A feed server on 127.0.0.1: each path in `routes` answers its JSON,
    /// any other path a 404, as a feed that doesn't exist yet.
    fn serve(routes: Vec<(&'static str, String)>) -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                // Read the whole request before answering: closing a socket
                // with unread bytes can reset the connection.
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                    if line == "\r\n" {
                        break;
                    }
                    request.push_str(&line);
                    line.clear();
                }
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let response = match routes.iter().find(|(route, _)| *route == path) {
                    Some((_, body)) => format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    None => "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_string(),
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Url::parse(&format!("http://{address}/")).unwrap()
    }

    fn manifest(version: &str) -> String {
        format!(
            r#"{{"version":"{version}","url":"https://example.invalid/Dure.app.tar.gz","signature":"unchecked until a download"}}"#
        )
    }

    fn app() -> tauri::App<MockRuntime> {
        let mut context = mock_context(noop_assets());
        // The feed server here is plain http, which only a debug build
        // otherwise allows.
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({
                "pubkey": "unused here",
                "dangerousInsecureTransportProtocol": true,
            }),
        );
        mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap()
    }

    /// What `feed` offers this app on the channel `beta` chose.
    fn offered(
        app: &tauri::App<MockRuntime>,
        root: &Url,
        feed: &str,
        beta: bool,
    ) -> Result<Option<String>, String> {
        let builder = app.handle().updater_builder().no_proxy();
        tauri::async_runtime::block_on(newer_release(builder, root.join(feed).unwrap(), beta))
            .map(|update| update.map(|update| update.version))
    }

    #[test]
    fn each_channel_is_offered_the_version_of_its_own_feed() {
        let app = app();
        let root = serve(vec![
            ("/beta/latest.json", manifest("9.0.0")),
            ("/stable/latest.json", manifest("8.0.0")),
        ]);
        assert_eq!(
            offered(&app, &root, "beta/latest.json", true),
            Ok(Some("9.0.0".into()))
        );
        assert_eq!(
            offered(&app, &root, "stable/latest.json", false),
            Ok(Some("8.0.0".into()))
        );
    }

    #[test]
    fn a_stable_feed_that_does_not_exist_yet_offers_nothing() {
        let app = app();
        let root = serve(vec![("/beta/latest.json", manifest("9.0.0"))]);
        assert_eq!(offered(&app, &root, "stable/latest.json", false), Ok(None));
        // A missing Beta feed stays a failed check, as before.
        assert!(offered(&app, &root, "missing/latest.json", true).is_err());
    }

    #[test]
    fn a_feed_never_offers_a_version_that_is_not_newer() {
        let app = app();
        let root = serve(vec![("/stable/latest.json", manifest("0.0.1"))]);
        assert_eq!(offered(&app, &root, "stable/latest.json", false), Ok(None));
    }

    #[test]
    fn what_a_release_brings_comes_from_its_feed() {
        let app = app();
        let listed = r#"[{"version":"9.0.0","pr":1,"area":"work","text":"A change"}]"#;
        let root = serve(vec![
            (
                "/beta/latest.json",
                manifest("9.0.0").replacen('{', &format!(r#"{{"whats_new":{listed},"#), 1),
            ),
            ("/stable/latest.json", manifest("8.0.0")),
        ]);
        let read = |feed: &str, beta| {
            let builder = app.handle().updater_builder().no_proxy();
            let update = tauri::async_runtime::block_on(newer_release(
                builder,
                root.join(feed).unwrap(),
                beta,
            ));
            whats_new(&update.unwrap().unwrap())
        };
        assert_eq!(
            read("beta/latest.json", true),
            Some(serde_json::from_str(listed).unwrap())
        );
        // A feed from before #5714, or a release without the list.
        assert_eq!(read("stable/latest.json", false), None);
    }

    /// A cancelled download ends at once: the server's connection closes, and
    /// nothing is left to install. The same offer can be downloaded again.
    #[test]
    fn a_cancelled_download_stops_the_transfer_and_keeps_nothing() {
        let packages = TcpListener::bind("127.0.0.1:0").unwrap();
        let package_url = format!("http://{}/Dure.app.tar.gz", packages.local_addr().unwrap());
        let (closed, connection_closed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in packages.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 0) && line != "\r\n" {
                    line.clear();
                }
                // Part of the package, and then nothing more: only the app
                // ends this transfer.
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1000\r\n\r\npart")
                    .unwrap();
                line.clear();
                let _ = reader.read_line(&mut line);
                closed.send(()).unwrap();
            }
        });
        let app = app();
        let root = serve(vec![(
            "/beta/latest.json",
            manifest("9.0.0").replace("https://example.invalid/Dure.app.tar.gz", &package_url),
        )]);
        let builder = app.handle().updater_builder().no_proxy();
        let update = tauri::async_runtime::block_on(newer_release(
            builder,
            root.join("beta/latest.json").unwrap(),
            true,
        ))
        .unwrap()
        .unwrap();
        let offer = Arc::new(AppUpdate::new(update));
        for _ in 0..2 {
            let (progress, progressed) = std::sync::mpsc::channel();
            let downloading = tauri::async_runtime::spawn({
                let offer = offer.clone();
                async move {
                    offer
                        .download(move |event| {
                            if matches!(event, DownloadEvent::Progress { .. }) {
                                let _ = progress.send(());
                            }
                        })
                        .await
                }
            });
            let wait = std::time::Duration::from_secs(20);
            progressed.recv_timeout(wait).unwrap();
            offer.drop_package();
            assert_eq!(
                tauri::async_runtime::block_on(downloading).unwrap(),
                Err("app_update_cancelled".to_string())
            );
            connection_closed.recv_timeout(wait).unwrap();
            assert!(matches!(*offer.package(), Package::None));
            assert!(offer.install().is_err());
        }
    }

    #[test]
    fn the_feeds_are_the_two_the_release_tooling_writes() {
        assert_eq!(BETA_FEED.replace("/beta/", "/stable/"), STABLE_FEED);
        for feed in [BETA_FEED, STABLE_FEED] {
            assert_eq!(Url::parse(feed).unwrap().scheme(), "https");
        }
    }
}
