//! The app's update check: the Beta or the Stable feed, as the person chose
//! under App updates (#2865).
//!
//! Both feeds offer the same signed files. The window says which feed it
//! reads and never passes a URL. Downloading, the signature check and
//! installing stay the updater plugin's own commands, on the resource this
//! returns.

use serde::Serialize;
use tauri::{Manager, Url};
use tauri_plugin_updater::{Update, UpdaterBuilder, UpdaterExt};

/// The feeds the release tooling writes (`scripts/lib/release-feed.mjs`;
/// `scripts/release-distribution.test.mjs` checks that both match).
const BETA_FEED: &str =
    "https://raw.githubusercontent.com/hebbianai/hebbian-releases/main/beta/latest.json";
const STABLE_FEED: &str =
    "https://raw.githubusercontent.com/hebbianai/hebbian-releases/main/stable/latest.json";

/// The fields of the plugin's own check result that the window's `Update`
/// class reads. The window doesn't use the date; the manifest's `pub_date`
/// is in `raw_json`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppUpdateOffer {
    rid: tauri::ResourceId,
    current_version: String,
    version: String,
    body: Option<String>,
    raw_json: serde_json::Value,
}

#[tauri::command]
pub(crate) async fn app_update_check(
    webview: tauri::Webview,
    beta: bool,
) -> Result<Option<AppUpdateOffer>, String> {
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
        raw_json: update.raw_json.clone(),
        rid: webview.resources_table().add(update),
    }))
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
    use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};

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
                    None => {
                        "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_string()
                    }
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
    fn the_feeds_are_the_two_the_release_tooling_writes() {
        assert_eq!(BETA_FEED.replace("/beta/", "/stable/"), STABLE_FEED);
        for feed in [BETA_FEED, STABLE_FEED] {
            assert_eq!(Url::parse(feed).unwrap().scheme(), "https");
        }
    }
}
