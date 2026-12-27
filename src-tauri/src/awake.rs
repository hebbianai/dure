//! Keeps the app awake, and its pages while a request waits for them.
//!
//! macOS naps an app whose windows are all covered: the app's process and the
//! process of each page drop to the lowest priority, and on a busy Mac an answer
//! then takes many seconds or never comes (#2736). The two rest separately. The
//! app's process never naps: on a busy Mac a napping one doesn't get to run, so
//! it couldn't wake itself for a request. The pages, which do most of the work,
//! nap until a request needs them, and stay awake for as long as it waits and
//! [`LINGER`] longer. Other systems nap neither.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime, Wry};

/// One command asks several things in a row, and waking takes a napping page a
/// while: the next question finds it awake.
const LINGER: Duration = Duration::from_secs(10);

/// Who waits, apart from what waking means on this system.
#[derive(Default)]
struct Waiting {
    requests: usize,
    /// Counts the times nobody waited any more, so that only the newest rests.
    quiet: u64,
    awake: bool,
}

impl Waiting {
    /// Whether the pages have to be woken for this request.
    fn arrive(&mut self) -> bool {
        self.requests += 1;
        !std::mem::replace(&mut self.awake, true)
    }

    /// What to hand to [`Self::rest`] later, when this was the last request.
    fn answered(&mut self) -> Option<u64> {
        self.requests -= 1;
        (self.requests == 0).then(|| {
            self.quiet += 1;
            self.quiet
        })
    }

    /// Whether nothing was asked since `quiet`, so the pages may rest.
    fn rest(&mut self, quiet: u64) -> bool {
        let rests = self.awake && self.requests == 0 && self.quiet == quiet;
        if rests {
            self.awake = false;
        }
        rests
    }
}

struct Awake {
    app: AppHandle,
    waiting: Mutex<Waiting>,
}

/// One request that waits for its answer.
pub(crate) struct AwakeForRequest(Arc<Awake>);

/// Called once, when the app starts.
pub(crate) fn start(app: &AppHandle) {
    system::never_nap_the_app();
    let awake = Arc::new(Awake {
        app: app.clone(),
        waiting: Mutex::default(),
    });
    app.manage(Arc::clone(&awake));
    // A request can open the window whose page answers it.
    let told = app.plugin(
        tauri::plugin::Builder::<Wry>::new("dure-awake")
            .on_webview_ready(move |webview| {
                let (awake, label) = (Arc::clone(&awake), webview.label().to_owned());
                // The main thread, which this is, never waits for the lock.
                tauri::async_runtime::spawn(async move { awake.page_opened(&label) });
            })
            .build(),
    );
    if let Err(error) = told {
        eprintln!("a page opened while a request waits may nap: {error}");
    }
}

/// Keeps the pages awake until what it returns is dropped. Every request that a
/// page answers holds one, from the `dure` command and from a phone.
pub(crate) fn for_request<R: Runtime>(app: &AppHandle<R>) -> Option<AwakeForRequest> {
    app.try_state::<Arc<Awake>>()
        .map(|awake| awake.for_request())
}

impl Awake {
    fn page_opened(&self, label: &str) {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.awake {
            if let Some(window) = self.app.get_webview_window(label) {
                system::let_page_nap(&window, false);
            }
        }
    }

    fn let_pages_nap(&self, nap: bool) {
        for window in self.app.webview_windows().values() {
            system::let_page_nap(window, nap);
        }
    }

    fn for_request(self: &Arc<Self>) -> AwakeForRequest {
        // The pages are told under the lock, so they hear it in order.
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.arrive() {
            self.let_pages_nap(false);
        }
        AwakeForRequest(Arc::clone(self))
    }

    fn rest(&self, quiet: u64) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.rest(quiet) {
            self.let_pages_nap(true);
        }
    }
}

impl Drop for AwakeForRequest {
    fn drop(&mut self) {
        let mut waiting = self
            .0
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(quiet) = waiting.answered() {
            let awake = Arc::clone(&self.0);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(LINGER).await;
                awake.rest(quiet);
            });
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    use tauri::WebviewWindow;

    /// The Mac itself may still sleep.
    pub(super) fn never_nap_the_app() {
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("Answering the dure command, agents and phones"),
        );
        // It lasts until its token is released: as long as the app runs.
        std::mem::forget(activity);
    }

    /// Whether WebKit may nap the page of a window nobody sees. An activity of
    /// the app doesn't reach the page's process, and WebKit has no public switch.
    pub(super) fn let_page_nap(window: &WebviewWindow, nap: bool) {
        let told = window.with_webview(move |webview| {
            let page = webview.inner().cast::<AnyObject>();
            // SAFETY: Tauri runs this on the main thread with the window's live
            // `WKWebView`. The switch isn't public, so it is asked for first; a
            // WebKit without it keeps napping its pages.
            unsafe {
                let configuration: Retained<AnyObject> = msg_send![page, configuration];
                let preferences: Retained<AnyObject> = msg_send![&*configuration, preferences];
                let switch = sel!(_setPageVisibilityBasedProcessSuppressionEnabled:);
                if msg_send![&*preferences, respondsToSelector: switch] {
                    let () = msg_send![
                        &*preferences,
                        _setPageVisibilityBasedProcessSuppressionEnabled: nap
                    ];
                }
            }
        });
        if let Err(error) = told {
            eprintln!("could not tell a page whether it may nap: {error}");
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub(super) fn never_nap_the_app() {}

    pub(super) fn let_page_nap(_: &tauri::WebviewWindow, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::Waiting;

    #[test]
    fn only_the_first_waiting_request_wakes_the_pages() {
        let mut waiting = Waiting::default();
        assert!(waiting.arrive());
        assert!(!waiting.arrive());
        assert_eq!(waiting.answered(), None);
        assert!(!waiting.rest(0));
        let quiet = waiting.answered().unwrap();
        assert!(waiting.rest(quiet));
        assert!(!waiting.rest(quiet));
        assert!(waiting.arrive());
    }

    #[test]
    fn a_later_request_keeps_the_pages_awake_past_an_earlier_one() {
        let mut waiting = Waiting::default();
        assert!(waiting.arrive());
        let first = waiting.answered().unwrap();
        assert!(!waiting.arrive(), "still awake from the first");
        assert!(!waiting.rest(first), "a request waits");
        let second = waiting.answered().unwrap();
        assert!(!waiting.rest(first), "the second has its own time");
        assert!(waiting.rest(second));
    }
}
