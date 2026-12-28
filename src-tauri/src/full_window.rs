//! The app's full workspace windows: `main`, and each window a Desktop tab is
//! torn out into.
//!
//! Rust opens them itself and keeps a record of them until their windows are
//! destroyed. It mints a torn-out window's label (`win-<unix ms>-<n>`, the
//! shape `isFullDesktopWindowLabel` reads in the frontend). Capabilities grant
//! commands by label pattern, and a page that may create windows can give one
//! any label, `main` included once main is closed, so a command meant only for
//! full windows is in [`FULL_WINDOW_COMMANDS`], or asks [`caller`] itself.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::ipc::Invoke;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{
    AppHandle, Manager, Runtime, Url, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

/// Tauri's label for the window `tauri.conf.json` declares without one.
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";

/// The full windows Rust opened and whose windows still exist.
#[derive(Default)]
pub(crate) struct FullWindows {
    opened: Mutex<HashSet<String>>,
    next: AtomicU64,
}

impl FullWindows {
    /// Whether `label` names a full workspace window Rust opened and that has
    /// not been destroyed.
    pub(crate) fn admits(&self, label: &str) -> bool {
        self.opened().contains(label)
    }

    /// Records the window Rust has just opened under `label`. One destroyed
    /// before this stays out: Tauri lets a window go before its `Destroyed`
    /// listeners run, so it is gone by the time this looks.
    fn record<R: Runtime>(&self, app: &AppHandle<R>, label: &str) {
        self.opened().insert(label.to_owned());
        if app.get_webview_window(label).is_none() {
            self.forget(label);
        }
    }

    /// A full window open now: main while it is, otherwise one torn out of
    /// it. A request every window hears needs only one to reach them.
    pub(crate) fn any_open(&self) -> Option<String> {
        let opened = self.opened();
        if opened.contains(MAIN_WINDOW_LABEL) {
            return Some(MAIN_WINDOW_LABEL.to_owned());
        }
        opened.iter().min().cloned()
    }

    fn next_label(&self) -> String {
        minted_label(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis()),
            self.next.fetch_add(1, Ordering::Relaxed),
        )
    }

    fn forget(&self, label: &str) {
        self.opened().remove(label);
    }

    fn opened(&self) -> MutexGuard<'_, HashSet<String>> {
        self.opened.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn minted_label(unix_ms: u128, count: u64) -> String {
    format!("win-{unix_ms}-{count}")
}

/// Rust has opened `main` from the app's configuration.
pub(crate) fn main_opened<R: Runtime>(app: &AppHandle<R>) {
    if let Some(windows) = app.try_state::<FullWindows>() {
        windows.record(app, MAIN_WINDOW_LABEL);
    }
}

/// Runs `reopen`, the handler of macOS reopening the app, which builds `main`
/// from the configuration when it has none. A `main` there after it and not
/// before is the one it built: no other window is created while the main
/// thread runs it. One a page made while main was closed is only revealed.
pub(crate) fn main_rebuilt_by<R: Runtime>(app: &AppHandle<R>, reopen: impl FnOnce()) {
    let absent = app.get_webview_window(MAIN_WINDOW_LABEL).is_none();
    reopen();
    if absent {
        main_opened(app);
    }
}

/// Explicit requests from a Windows launch or the quick message shortcut
/// bring back main even when another window is visible. Run on the UI thread.
pub(crate) fn reopen_main<R: Runtime>(app: &AppHandle<R>) {
    main_rebuilt_by(app, || crate::durable_window_exit::reopen_main(app));
}

/// The window whose page calls, when it is a full window Rust opened and shows
/// the app's own page.
pub(crate) fn caller<R: Runtime>(webview: &Webview<R>) -> Option<String> {
    let label = webview.label();
    let full_window = webview
        .try_state::<FullWindows>()
        .is_some_and(|windows| windows.admits(label));
    (full_window && shows_own_page(webview)).then(|| label.to_owned())
}

/// Whether `webview` shows agents' panes: a full window, a popout, or a session
/// window, which shows one agent large. The last two are known by their label
/// alone. Only these windows may create a window, so no other page can give
/// itself such a label (`capabilities/window-creation.json`).
fn holds_panes<R: Runtime>(webview: &Webview<R>) -> bool {
    let labelled = ["win-popout-", "win-session-"]
        .iter()
        .any(|prefix| webview.label().starts_with(prefix));
    caller(webview).is_some() || (labelled && shows_own_page(webview))
}

pub(crate) fn shows_own_page<R: Runtime>(webview: &Webview<R>) -> bool {
    // Where this build's development server is (`pnpm app:dev` gives each
    // checkout its own port). A release build has no pages there.
    let config = webview.app_handle().config();
    let development = config.build.dev_url.as_ref().filter(|_| cfg!(debug_assertions));
    webview.url().is_ok_and(|url| own_page(&url, development))
}

/// The app's own page: never a site a window was led to.
fn own_page(url: &Url, development: Option<&Url>) -> bool {
    match (url.scheme(), url.host_str()) {
        ("tauri", Some("localhost")) => true,
        ("http" | "https", Some("tauri.localhost")) => true,
        _ => development.is_some_and(|server| server.origin() == url.origin()),
    }
}

/// The app's commands that answer full windows alone ([`for_listed_windows`]).
/// Only their screens send these. One that a popout or a session window sends
/// too belongs in [`PANE_WINDOW_COMMANDS`].
pub(crate) const FULL_WINDOW_COMMANDS: &[&str] = &[
    "shared_project_forget",
    // The phone connection: pairing, removing, and where it lives.
    "hub_pairing_offer",
    "hub_code_withdraw",
    "hub_device_revoke",
    "hub_removal_retry",
    "hub_removal_stop",
    "hub_host_phones",
    "hub_host_pairing_offer",
    "hub_host_code_withdraw",
    "hub_host_phone_remove",
    "hub_host_act",
    "hub_resume",
    // What the app shows its phones, and its answers to them.
    "hub_set_sidebar_layout",
    "hub_publish_launch_offer",
    "hub_publish_alert_rules",
    "hub_tell_host_alert_choices",
    "hub_start_agent_result",
    "hub_session_account_result",
    "hub_agent_setting_result",
    "hub_agent_remove_result",
    "hub_git_status_result",
    "hub_file_diff_result",
    "hub_push_agent_notification",
    "hub_notice_receipt",
    "hub_relay_notice",
    "hub_shown_server_name",
    // Plugins: their settings, permissions and the issue tracker.
    "dure_plugin_settings_update",
    "dure_plugin_permission_decide",
    "dure_plugin_permission_enable",
    "dure_plugin_permission_disable",
    "dure_issue_tracker_activate",
    // Settings: what they install and share, and what macOS allows the app.
    "claude_collector_install",
    "dure_backend_setup_check",
    "dure_backend_setup",
    "dure_backend_update",
    "dure_backend_repin",
    "dure_backend_pin_again",
    "dure_backend_repin_if_updated",
    "dure_backend_profile_remove",
    "dure_backend_removal_plan",
    "dure_backend_remove",
    "dure_backend_start_current",
    "dure_previous_backend",
    "dure_previous_backend_check",
    "dure_previous_backend_end",
    "telemetry_set_choice",
    "notification_request_authorization",
    "notification_open_settings",
    "open_privacy_pane",
    "request_privacy_prompt",
    // The quick message box's shortcut, and showing the box from the menu bar.
    "quick_message_shortcut_set",
    "quick_message_shortcut_state",
    "quick_message_show",
];

/// The app's commands that answer every window that holds panes, and no other:
/// an agent's pane signs in, switches its account and starts agents wherever it
/// is shown. A diff, source control or presentation window has no such pane.
pub(crate) const PANE_WINDOW_COMMANDS: &[&str] = &[
    // SSH logins the app keeps, and which Hosts use them.
    "ssh_secret_set",
    "ssh_secret_copy",
    "ssh_credential_claim_stage",
    "ssh_credential_claim_activate",
    "ssh_credential_claim_retire",
    "ssh_credential_claim_reconcile",
    // Accounts, here and on an SSH Host.
    "create_account_dir",
    "codex_sign_in_warning",
    "antigravity_setup_command",
    "account_usage_profiles_sync",
    "ssh_copy_account",
    "ssh_prepare_account_overlay",
    // A folder that becomes a project is trusted in Codex.
    "trust_project_folder",
];

/// `handler`, with the listed commands answered only to the windows their list
/// is for.
pub(crate) fn for_listed_windows<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let command = invoke.message.command();
        let webview = invoke.message.webview_ref();
        let refusal = if FULL_WINDOW_COMMANDS.contains(&command) && caller(webview).is_none() {
            "full_window_required"
        } else if PANE_WINDOW_COMMANDS.contains(&command) && !holds_panes(webview) {
            "pane_window_required"
        } else {
            return handler(invoke);
        };
        invoke.resolver.reject(refusal);
        true
    }
}

/// The app page a full window opens on one Desktop: `?desktop=<id>`, which
/// the frontend's `currentWindowRole` reads back.
fn desktop_url(desktop_id: &str) -> WebviewUrl {
    let mut query = tauri::Url::parse("tauri://localhost/index.html").expect("a fixed URL parses");
    query.query_pairs_mut().append_pair("desktop", desktop_id);
    WebviewUrl::App(format!("index.html?{}", query.query().unwrap_or_default()).into())
}

/// A full window is the main window again: its configured size, title bar,
/// glass and storage, under its own label, page and title.
fn full_window_config(
    config: &Config,
    label: &str,
    url: WebviewUrl,
    title: String,
) -> Result<WindowConfig, String> {
    let main = config
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW_LABEL)
        .ok_or("full_window_unavailable: the main window's configuration is missing")?;
    Ok(WindowConfig {
        label: label.to_owned(),
        url,
        title,
        visible: true,
        focus: true,
        ..main.clone()
    })
}

/// Opens a full workspace window on `desktop_id`, as when a Desktop tab is
/// torn out. Only a full window may ask.
#[tauri::command(async)]
pub(crate) fn open_desktop_window<R: Runtime>(
    window: WebviewWindow<R>,
    desktop_id: String,
    title: String,
) -> Result<(), String> {
    let app = window.app_handle();
    let windows = app.state::<FullWindows>();
    if !windows.admits(window.label()) {
        return Err("full_window_required".to_owned());
    }
    if desktop_id.is_empty() {
        return Err("desktop_id_required".to_owned());
    }
    let label = windows.next_label();
    let config = full_window_config(app.config(), &label, desktop_url(&desktop_id), title)?;
    WebviewWindowBuilder::from_config(app, &config)
        .and_then(WebviewWindowBuilder::build)
        .map_err(|error| format!("full_window_unavailable: {error}"))?;
    windows.record(app, &label);
    Ok(())
}

/// Keeps the record of full windows for the app's commands.
pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(FullWindows::default())
        .on_window_event(forget_destroyed)
}

/// A destroyed window's label leaves the record, so a later window of the
/// same name is not taken for it.
fn forget_destroyed<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    if matches!(event, WindowEvent::Destroyed) {
        window.state::<FullWindows>().forget(window.label());
    }
}

#[cfg(test)]
#[path = "full_window_test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "full_window_tests.rs"]
mod tests;
