//! A window whose page ended on its own (#3591): its web process crashed, or
//! the system ended it. The window stays open with nothing alive in it, so
//! what the page held in the app ends and the page is loaded again. macOS
//! tells the app through Tauri; on Linux WebKitGTK tells each web view.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::{Manager, Webview, Wry};

/// A window's page is loaded again at most this often within [`SPAN`]. One
/// that cannot run at all would otherwise start and end without pause: it is
/// left as it ended, and its window shows nothing until the app starts again.
const MOST_RELOADS: usize = 3;
const SPAN: Duration = Duration::from_secs(60);

/// When each window's page was loaded again after it ended.
#[derive(Default)]
struct Reloads(Mutex<HashMap<String, Vec<Instant>>>);

impl Reloads {
    /// Whether the page of the window `label`, which ended at `now`, is
    /// loaded again. A yes is one of its [`MOST_RELOADS`].
    fn admit(&self, label: &str, now: Instant) -> bool {
        let mut reloads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Windows come and go under new labels: none is kept past its span.
        reloads.retain(|_, times| {
            times.retain(|at| now.duration_since(*at) < SPAN);
            !times.is_empty()
        });
        let times = reloads.entry(label.to_owned()).or_default();
        if times.len() >= MOST_RELOADS {
            return false;
        }
        times.push(now);
        true
    }
}

/// Has every window's page loaded again when its web process ends.
pub(crate) fn configure(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    let builder = builder.manage(Reloads::default());
    #[cfg(target_os = "macos")]
    let builder =
        builder.on_web_content_process_terminate(|webview| page_ended(webview, "unknown"));
    #[cfg(target_os = "linux")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<Wry>::new("dure-webview-recovery")
            .on_webview_ready(hear_page_end)
            .build(),
    );
    builder
}

/// Linux: WebKitGTK tells of a web view's process that ended other than by
/// its window closing. Tauri passes that on for macOS alone.
#[cfg(target_os = "linux")]
fn hear_page_end(webview: Webview<Wry>) {
    use webkit2gtk::WebViewExt;
    let (app, label) = (webview.app_handle().clone(), webview.label().to_owned());
    let heard = webview.with_webview(move |platform| {
        platform
            .inner()
            .connect_web_process_terminated(move |_, reason| {
                if let Some(window) = app.get_webview_window(&label) {
                    page_ended(window.as_ref(), &format!("{reason:?}"));
                }
            });
    });
    if let Err(error) = heard {
        eprintln!(
            "[webview-recovery] a page that ends will stay ended: label={} error={error}",
            webview.label()
        );
    }
}

/// The page of `webview` ended on its own, for the `reason` its system gave
/// (macOS gives none).
/// What it held in the app ends at once, as when a page loads again, and the
/// page is loaded again.
fn page_ended(webview: &Webview<Wry>, reason: &str) {
    let (app, label) = (webview.app_handle(), webview.label());
    crate::mobile_simulator::live::close_window(label);
    dure_agent_transcripts::follow::end_page(label, true);
    crate::team::commands::end_page(app, label);
    let retired_plugin_subscribers = app
        .state::<crate::plugin_issue_tracker::DureIssueTrackerState>()
        .retire_window(label);
    let retired_hmux_observers = app
        .state::<crate::AppState>()
        .hmux
        .forget_observer_webview(label)
        .unwrap_or_default();
    let retired_backend_subscriptions = app
        .state::<crate::dure_backend_transport::DureBackendTransportState>()
        .cancel_window_subscriptions(label);
    eprintln!(
        "[webview-recovery] web process ended: label={label} reason={reason} retired_plugin_subscribers={retired_plugin_subscribers} retired_hmux_observers={retired_hmux_observers} retired_backend_subscriptions={retired_backend_subscriptions}"
    );
    if !app.state::<Reloads>().admit(label, Instant::now()) {
        eprintln!(
            "[webview-recovery] not loaded again: label={label} ended more than {MOST_RELOADS} times in {} s",
            SPAN.as_secs()
        );
        return;
    }
    if let Err(error) = webview.reload() {
        eprintln!("[webview-recovery] reload failed: label={label} error={error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_keeps_ending_is_loaded_again_three_times_a_minute() {
        let reloads = Reloads::default();
        let first = Instant::now();
        let at = |seconds| first + Duration::from_secs(seconds);
        for seconds in 0..3 {
            assert!(reloads.admit("main", at(seconds)));
        }
        assert!(!reloads.admit("main", at(3)));
        assert!(!reloads.admit("main", at(59)));
        // A minute after its first reload, that one no longer counts.
        assert!(reloads.admit("main", at(60)));
        assert!(!reloads.admit("main", at(60)));
    }

    #[test]
    fn each_window_has_its_own_count() {
        let reloads = Reloads::default();
        let now = Instant::now();
        for _ in 0..3 {
            assert!(reloads.admit("main", now));
        }
        assert!(!reloads.admit("main", now));
        assert!(reloads.admit("quick-message", now));
    }
}
