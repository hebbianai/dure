//! The app's product windows: `main`, each full window a Desktop tab is torn
//! out into, and each secondary window (popout, diff, session, source control,
//! presentation) opened by typed role.
//!
//! Rust opens every product window itself and tracks it by label and typed role
//! in [`OpenedWindows`] until its window is destroyed. It mints a torn-out
//! window's label (`win-<unix ms>-<n>`, the shape `isFullDesktopWindowLabel`
//! reads in the frontend). Commands meant only for full windows are in
//! [`FULL_WINDOW_COMMANDS`] (or ask [`caller`] itself), and commands meant for
//! windows that hold agent panes (`Main`, `Desktop`, `Popout`, `SessionWindow`)
//! are in [`PANE_WINDOW_COMMANDS`]. Neither checks label prefixes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::ipc::Invoke;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{
    AppHandle, Manager, Monitor, Runtime, TitleBarStyle, Url, Webview, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

/// Tauri's label for the window `tauri.conf.json` declares without one.
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";
/// Must match FILE_PRESENTATION_WINDOW_LABEL in the frontend's window module.
pub(crate) const PRESENTATION_WINDOW_LABEL: &str = "win-presentation";
const SOURCE_CONTROL_WINDOW_LABEL: &str = "win-source-control";
const MAX_WINDOW_LABEL_BYTES: usize = 128;
/// Share of the calling window's display work area a new presentation window
/// covers when no saved frame overrides it.
const PRESENTATION_WORK_AREA_SHARE: f64 = 0.9;

/// Which product window role Rust opened for a label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenedWindowRole {
    /// The primary full workspace window (`main`).
    Main,
    /// A torn-out full workspace window (`win-<unix ms>-<n>`).
    Desktop,
    /// One Space's panes without sidebar or Desktop bar (`win-popout-<id>`).
    Popout,
    /// One agent's diff review (`win-diff-<id>`).
    Diff,
    /// One agent's Terminal or Chat in a large window (`win-session-<id>`).
    SessionWindow,
    /// The single source control mirror window (`win-source-control`).
    SourceControl,
    /// The single file presentation window (`win-presentation`).
    Presentation,
}

impl OpenedWindowRole {
    pub(crate) const fn is_full(self) -> bool {
        matches!(self, Self::Main | Self::Desktop)
    }

    pub(crate) const fn holds_panes(self) -> bool {
        matches!(
            self,
            Self::Main | Self::Desktop | Self::Popout | Self::SessionWindow
        )
    }
}

/// Every product window Rust opened and whose window still exists, keyed by
/// its label and typed role.
#[derive(Default)]
pub(crate) struct OpenedWindows {
    opened: Mutex<HashMap<String, OpenedWindowRole>>,
    /// Serializes secondary window open-or-reveal so concurrent requests for
    /// the same role race cleanly without duplicating creation. Never acquired
    /// by `forget_destroyed`, which runs on the main thread.
    secondary_open: Mutex<()>,
    next: AtomicU64,
}

impl OpenedWindows {
    /// The typed role Rust recorded for `label`, if that window still exists.
    pub(crate) fn role(&self, label: &str) -> Option<OpenedWindowRole> {
        self.opened().get(label).copied()
    }

    /// Whether `label` names a full workspace window (`Main` or `Desktop`) Rust
    /// opened and that has not been destroyed.
    pub(crate) fn admits(&self, label: &str) -> bool {
        self.role(label).is_some_and(OpenedWindowRole::is_full)
    }

    /// Whether `label` names a product window Rust opened that shows agent
    /// panes (`Main`, `Desktop`, `Popout`, or `SessionWindow`).
    pub(crate) fn holds_panes(&self, label: &str) -> bool {
        self.role(label).is_some_and(OpenedWindowRole::holds_panes)
    }

    /// Records the window Rust has just opened under `label` with `role`. One
    /// destroyed before this stays out: Tauri lets a window go before its
    /// `Destroyed` listeners run, so it is gone by the time this looks.
    fn record<R: Runtime>(&self, app: &AppHandle<R>, label: &str, role: OpenedWindowRole) {
        self.opened().insert(label.to_owned(), role);
        if app.get_webview_window(label).is_none() {
            self.forget(label);
        }
    }

    /// A full window open now: main while it is, otherwise one torn out of
    /// it. Secondary windows are never returned. A request every window hears
    /// needs only one full window to reach them.
    pub(crate) fn any_open(&self) -> Option<String> {
        let opened = self.opened();
        if opened.get(MAIN_WINDOW_LABEL) == Some(&OpenedWindowRole::Main) {
            return Some(MAIN_WINDOW_LABEL.to_owned());
        }
        opened
            .iter()
            .filter(|(_, role)| role.is_full())
            .map(|(label, _)| label)
            .min()
            .cloned()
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

    fn opened(&self) -> MutexGuard<'_, HashMap<String, OpenedWindowRole>> {
        self.opened.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn secondary_open(&self) -> MutexGuard<'_, ()> {
        self.secondary_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn minted_label(unix_ms: u128, count: u64) -> String {
    format!("win-{unix_ms}-{count}")
}

/// Rust has opened `main` from the app's configuration.
pub(crate) fn main_opened<R: Runtime>(app: &AppHandle<R>) {
    if let Some(windows) = app.try_state::<OpenedWindows>() {
        windows.record(app, MAIN_WINDOW_LABEL, OpenedWindowRole::Main);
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
        .try_state::<OpenedWindows>()
        .is_some_and(|windows| windows.admits(label));
    (full_window && shows_own_page(webview)).then(|| label.to_owned())
}

/// Whether `webview` shows agents' panes: a full window, a popout, or a session
/// window opened by Rust and showing the app's own page.
fn holds_panes<R: Runtime>(webview: &Webview<R>) -> bool {
    let label = webview.label();
    let pane_window = webview
        .try_state::<OpenedWindows>()
        .is_some_and(|windows| windows.holds_panes(label));
    pane_window && shows_own_page(webview)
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
    "hub_provider_move_result",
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
    "dictation_models",
    "dictation_model_select",
    "dictation_model_remove",
    "dictation_model_download_cancel",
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
/// an agent's pane opens secondary windows, signs in, switches its account and
/// starts agents wherever it is shown. A diff, source control or presentation
/// window has no such pane.
pub(crate) const PANE_WINDOW_COMMANDS: &[&str] = &[
    // Secondary windows opened from panes (popout, diff, session, source control, presentation).
    "open_secondary_window",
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

/// Builds an app-relative `index.html?...` URL with safely encoded query pairs.
fn app_url(params: &[(&str, &str)]) -> WebviewUrl {
    let mut query = tauri::Url::parse("tauri://localhost/index.html").expect("a fixed URL parses");
    {
        let mut pairs = query.query_pairs_mut();
        for (key, value) in params {
            pairs.append_pair(key, value);
        }
    }
    WebviewUrl::App(format!("index.html?{}", query.query().unwrap_or_default()).into())
}

/// The app page a full window opens on one Desktop: `?desktop=<id>`, which
/// the frontend's `currentWindowRole` reads back.
fn desktop_url(desktop_id: &str) -> WebviewUrl {
    app_url(&[("desktop", desktop_id)])
}

pub(crate) fn main_window_config<'a>(
    config: &'a Config,
    unavailable: &str,
) -> Result<&'a WindowConfig, String> {
    config
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW_LABEL)
        .ok_or_else(|| format!("{unavailable}: the main window's configuration is missing"))
}

/// A full window is the main window again: its configured size, title bar,
/// glass and storage, under its own label, page and title.
fn full_window_config(
    config: &Config,
    label: &str,
    url: WebviewUrl,
    title: String,
) -> Result<WindowConfig, String> {
    let main = main_window_config(config, "full_window_unavailable")?;
    Ok(WindowConfig {
        label: label.to_owned(),
        url,
        title,
        visible: true,
        focus: true,
        ..main.clone()
    })
}

/// Which secondary window Rust opens. The role alone chooses the window's
/// label, URL and chrome; callers pass only the identity and optional placement.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum SecondaryWindowRole {
    /// One Desktop's panes without the sidebar or Desktop bar (`?popout=<id>`).
    #[serde(rename_all = "camelCase")]
    Popout { desktop_id: String },
    /// One agent's diff without workspace chrome (`?diff=<id>`).
    #[serde(rename_all = "camelCase")]
    Diff { agent_id: String },
    /// One agent's Terminal or Chat in a large window (`?sessionWindow=<id>`).
    #[serde(rename_all = "camelCase")]
    SessionWindow {
        agent_id: String,
        #[serde(default)]
        source_window: Option<String>,
        #[serde(default)]
        source_pane: Option<String>,
    },
    /// The single source control mirror window (`?panel=source-control`).
    SourceControl,
    /// The single file presentation window (`?panel=presentation`).
    Presentation,
}

/// Optional saved size and placement for a secondary window.
#[derive(Debug, Default, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecondaryWindowFrame {
    pub(crate) width: Option<f64>,
    pub(crate) height: Option<f64>,
    pub(crate) x: Option<f64>,
    pub(crate) y: Option<f64>,
    #[serde(default)]
    pub(crate) center: bool,
    #[serde(default)]
    pub(crate) maximized: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecondaryWindowOptions {
    #[serde(default = "default_focus")]
    pub(crate) focus: bool,
    #[serde(default)]
    pub(crate) always_on_top: bool,
    #[serde(default)]
    pub(crate) frame: Option<SecondaryWindowFrame>,
}

impl Default for SecondaryWindowOptions {
    fn default() -> Self {
        Self {
            focus: true,
            always_on_top: false,
            frame: None,
        }
    }
}

fn default_focus() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecondaryWindowOpened {
    pub(crate) label: String,
    pub(crate) created: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct SecondaryWindowSpec {
    label: String,
    role: OpenedWindowRole,
    url: WebviewUrl,
    width: f64,
    height: f64,
    min_width: f64,
    min_height: f64,
    center: bool,
    /// Source control keeps a standard native title bar on macOS because its
    /// header has no traffic-light inset.
    standard_title_bar: bool,
}

fn secondary_label(prefix: &str, id: &str) -> Result<String, String> {
    if id.is_empty()
        || prefix.len() + id.len() > MAX_WINDOW_LABEL_BYTES
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err("invalid_window_id".to_owned());
    }
    Ok(format!("{prefix}{id}"))
}

fn valid_source_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && !value.bytes().any(|byte| byte <= 0x1f || byte == 0x7f)
}

fn secondary_window_spec(role: SecondaryWindowRole) -> Result<SecondaryWindowSpec, String> {
    match role {
        SecondaryWindowRole::Popout { desktop_id } => Ok(SecondaryWindowSpec {
            label: secondary_label("win-popout-", &desktop_id)?,
            role: OpenedWindowRole::Popout,
            url: app_url(&[("popout", &desktop_id)]),
            width: 1200.0,
            height: 820.0,
            min_width: 480.0,
            min_height: 320.0,
            center: false,
            standard_title_bar: false,
        }),
        SecondaryWindowRole::Diff { agent_id } => Ok(SecondaryWindowSpec {
            label: secondary_label("win-diff-", &agent_id)?,
            role: OpenedWindowRole::Diff,
            url: app_url(&[("diff", &agent_id)]),
            width: 1100.0,
            height: 860.0,
            min_width: 640.0,
            min_height: 420.0,
            center: false,
            standard_title_bar: false,
        }),
        SecondaryWindowRole::SessionWindow {
            agent_id,
            source_window,
            source_pane,
        } => {
            let label = secondary_label("win-session-", &agent_id)?;
            let source_window = source_window
                .as_deref()
                .filter(|value| valid_source_identifier(value, MAX_WINDOW_LABEL_BYTES))
                .unwrap_or(MAIN_WINDOW_LABEL);
            let mut params = vec![
                ("sessionWindow", agent_id.as_str()),
                ("sourceWindow", source_window),
            ];
            if let Some(pane) = source_pane
                .as_deref()
                .filter(|value| valid_source_identifier(value, 512))
            {
                params.push(("sourcePane", pane));
            }
            Ok(SecondaryWindowSpec {
                label,
                role: OpenedWindowRole::SessionWindow,
                url: app_url(&params),
                width: 1180.0,
                height: 880.0,
                min_width: 720.0,
                min_height: 480.0,
                center: false,
                standard_title_bar: false,
            })
        }
        SecondaryWindowRole::SourceControl => Ok(SecondaryWindowSpec {
            label: SOURCE_CONTROL_WINDOW_LABEL.to_owned(),
            role: OpenedWindowRole::SourceControl,
            url: app_url(&[("panel", "source-control")]),
            width: 980.0,
            height: 720.0,
            min_width: 320.0,
            min_height: 400.0,
            center: false,
            standard_title_bar: true,
        }),
        SecondaryWindowRole::Presentation => Ok(SecondaryWindowSpec {
            label: PRESENTATION_WINDOW_LABEL.to_owned(),
            role: OpenedWindowRole::Presentation,
            url: app_url(&[("panel", "presentation")]),
            width: 1280.0,
            height: 860.0,
            min_width: 480.0,
            min_height: 360.0,
            center: true,
            standard_title_bar: false,
        }),
    }
}

/// Physical work area and scale factor of a display, used to size a new
/// presentation window in logical points.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MonitorWorkArea {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_factor: f64,
}

impl MonitorWorkArea {
    fn from_monitor(monitor: &Monitor) -> Self {
        let area = monitor.work_area();
        Self {
            x: area.position.x,
            y: area.position.y,
            width: area.size.width,
            height: area.size.height,
            scale_factor: monitor.scale_factor(),
        }
    }
}

/// Logical frame for a new presentation window: 90% of the calling window's
/// display work area, centred on it, respecting the role's minimum size unless
/// the display itself is smaller. Returns `None` without a usable display so
/// the role's OS-centred fallback applies.
fn presentation_window_frame(
    monitor: Option<MonitorWorkArea>,
    min_width: f64,
    min_height: f64,
) -> Option<SecondaryWindowFrame> {
    let monitor = monitor?;
    if !monitor.scale_factor.is_finite()
        || monitor.scale_factor <= 0.0
        || monitor.width == 0
        || monitor.height == 0
    {
        return None;
    }
    let area_x = f64::from(monitor.x) / monitor.scale_factor;
    let area_y = f64::from(monitor.y) / monitor.scale_factor;
    let area_w = f64::from(monitor.width) / monitor.scale_factor;
    let area_h = f64::from(monitor.height) / monitor.scale_factor;
    let width = (area_w * PRESENTATION_WORK_AREA_SHARE)
        .max(min_width.min(area_w))
        .round();
    let height = (area_h * PRESENTATION_WORK_AREA_SHARE)
        .max(min_height.min(area_h))
        .round();
    let x = (area_x + (area_w - width) / 2.0).round();
    let y = (area_y + (area_h - height) / 2.0).round();
    Some(SecondaryWindowFrame {
        width: Some(width),
        height: Some(height),
        x: Some(x),
        y: Some(y),
        center: false,
        maximized: false,
    })
}

fn positive_finite(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value > 0.0)
}

fn finite_position(x: Option<f64>, y: Option<f64>) -> (Option<f64>, Option<f64>) {
    match (x, y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => (Some(x), Some(y)),
        _ => (None, None),
    }
}

/// Builds a secondary window from `main`'s platform chrome, glass and storage,
/// overriding geometry, role URL, title bar and placement.
fn secondary_window_config(
    config: &Config,
    spec: &SecondaryWindowSpec,
    title: String,
    options: SecondaryWindowOptions,
) -> Result<WindowConfig, String> {
    let main = main_window_config(config, "secondary_window_unavailable")?;
    let frame = options.frame.unwrap_or_default();
    let (x, y) = finite_position(frame.x, frame.y);
    let width = positive_finite(frame.width).unwrap_or(spec.width);
    let height = positive_finite(frame.height).unwrap_or(spec.height);
    let center = x.is_none() && (frame.center || spec.center);
    Ok(WindowConfig {
        label: spec.label.clone(),
        url: spec.url.clone(),
        title,
        width,
        height,
        min_width: Some(spec.min_width),
        min_height: Some(spec.min_height),
        max_width: None,
        max_height: None,
        x,
        y,
        center,
        maximized: frame.maximized,
        fullscreen: false,
        resizable: true,
        visible: true,
        focus: options.focus,
        focusable: true,
        always_on_top: options.always_on_top,
        always_on_bottom: false,
        create: true,
        title_bar_style: if spec.standard_title_bar {
            TitleBarStyle::Visible
        } else {
            main.title_bar_style
        },
        hidden_title: if spec.standard_title_bar {
            false
        } else {
            main.hidden_title
        },
        drag_drop_enabled: if spec.standard_title_bar {
            true
        } else {
            main.drag_drop_enabled
        },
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
    if caller(window.as_ref()).is_none() {
        return Err("full_window_required".to_owned());
    }
    if desktop_id.is_empty() {
        return Err("desktop_id_required".to_owned());
    }
    let app = window.app_handle();
    let windows = app.state::<OpenedWindows>();
    let label = windows.next_label();
    let config = full_window_config(app.config(), &label, desktop_url(&desktop_id), title)?;
    WebviewWindowBuilder::from_config(app, &config)
        .and_then(WebviewWindowBuilder::build)
        .map_err(|error| format!("full_window_unavailable: {error}"))?;
    windows.record(app, &label, OpenedWindowRole::Desktop);
    Ok(())
}

/// Whether a window with this config is to be maximized only once it is open;
/// the config then no longer asks for it. On macOS tauri-runtime-wry 2.12
/// places a window again after it has begun to maximize it, which leaves it at
/// full size on the corner it had before, where macOS no longer takes it for
/// maximized.
fn maximize_once_open(config: &mut WindowConfig, places_again: bool) -> bool {
    places_again && std::mem::take(&mut config.maximized)
}

/// Shows, unminimizes and focuses a secondary window in Rust so callers do not
/// follow `open_secondary_window` with separate window-control round-trips.
fn reveal_window<R: Runtime>(window: &WebviewWindow<R>) {
    if let Err(error) = window.show() {
        eprintln!("[window] {} was not shown: {error}", window.label());
    }
    if let Err(error) = window.unminimize() {
        eprintln!("[window] {} was not unminimized: {error}", window.label());
    }
    if let Err(error) = window.set_focus() {
        eprintln!("[window] {} was not focused: {error}", window.label());
    }
}

/// Atomically opens a secondary window (popout, diff, session, source control
/// or presentation) by typed role, or reveals its existing window when `focus`
/// is true. Only windows that hold panes may ask.
#[tauri::command(async)]
pub(crate) fn open_secondary_window<R: Runtime>(
    window: WebviewWindow<R>,
    role: SecondaryWindowRole,
    title: String,
    options: Option<SecondaryWindowOptions>,
) -> Result<SecondaryWindowOpened, String> {
    if !holds_panes(window.as_ref()) {
        return Err("pane_window_required".to_owned());
    }
    let spec = secondary_window_spec(role)?;
    let mut options = options.unwrap_or_default();
    let app = window.app_handle();
    let windows = app.state::<OpenedWindows>();
    let _open = windows.secondary_open();
    if let Some(existing) = app.get_webview_window(&spec.label) {
        if options.focus {
            reveal_window(&existing);
        }
        return Ok(SecondaryWindowOpened {
            label: spec.label,
            created: false,
        });
    }
    if spec.role == OpenedWindowRole::Presentation && options.frame.is_none() {
        let monitor = window
            .current_monitor()
            .ok()
            .flatten()
            .map(|monitor| MonitorWorkArea::from_monitor(&monitor));
        options.frame = presentation_window_frame(monitor, spec.min_width, spec.min_height);
    }
    let focus = options.focus;
    let mut config = secondary_window_config(app.config(), &spec, title, options)?;
    let maximize = maximize_once_open(&mut config, cfg!(target_os = "macos"));
    match WebviewWindowBuilder::from_config(app, &config).and_then(WebviewWindowBuilder::build) {
        Ok(opened) => {
            windows.record(app, &spec.label, spec.role);
            // The window is open, at the frame it goes back to, also when this
            // fails.
            if let Some(Err(error)) = maximize.then(|| opened.maximize()) {
                eprintln!("[window] {} was not maximized: {error}", spec.label);
            }
            if focus {
                reveal_window(&opened);
            }
            Ok(SecondaryWindowOpened {
                label: spec.label,
                created: true,
            })
        }
        Err(error) => {
            if let Some(existing) = app.get_webview_window(&spec.label) {
                if focus {
                    reveal_window(&existing);
                }
                Ok(SecondaryWindowOpened {
                    label: spec.label,
                    created: false,
                })
            } else {
                Err(format!("secondary_window_unavailable: {error}"))
            }
        }
    }
}

/// Keeps the record of opened product windows for the app's commands.
pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(OpenedWindows::default())
        .on_window_event(forget_destroyed)
}

/// A destroyed window's label leaves the record, so a later window of the
/// same name is not taken for it.
fn forget_destroyed<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    if matches!(event, WindowEvent::Destroyed) {
        window.state::<OpenedWindows>().forget(window.label());
    }
}

#[cfg(test)]
#[path = "full_window_test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "full_window_tests.rs"]
mod tests;
