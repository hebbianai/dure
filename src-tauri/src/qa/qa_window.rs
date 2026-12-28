//! Debug-only QA and fixture window opener.
//!
//! Shipped release builds compile neither `mod qa` nor `qa::plugin()`, and no
//! capability grants `core:webview:allow-create-webview-window`. In debug
//! builds, dev/QA harnesses run from `main` and open bounded app-relative test
//! windows — or pre-declared `create: false` windows from the app's launch
//! configuration — through this command instead.

use serde::Deserialize;
use tauri::utils::config::{BackgroundThrottlingPolicy, Config, WindowConfig};
use tauri::{Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const MAX_QA_LABEL_BYTES: usize = 128;
const MAX_QA_URL_BYTES: usize = 2_048;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct QaWindowRequest {
    pub(super) label: String,
    #[serde(default)]
    pub(super) url: Option<String>,
    #[serde(default)]
    pub(super) from_config: bool,
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) width: Option<f64>,
    #[serde(default)]
    pub(super) height: Option<f64>,
    #[serde(default)]
    pub(super) min_width: Option<f64>,
    #[serde(default)]
    pub(super) min_height: Option<f64>,
    #[serde(default)]
    pub(super) x: Option<f64>,
    #[serde(default)]
    pub(super) y: Option<f64>,
    #[serde(default)]
    pub(super) visible: Option<bool>,
    #[serde(default)]
    pub(super) focus: Option<bool>,
    #[serde(default)]
    pub(super) focusable: Option<bool>,
    #[serde(default)]
    pub(super) always_on_top: Option<bool>,
    #[serde(default)]
    pub(super) accept_first_mouse: Option<bool>,
    #[serde(default)]
    pub(super) inherit_main_chrome: bool,
}

fn validate_qa_label(label: &str, from_config: bool) -> Result<(), String> {
    if label.is_empty()
        || label.len() > MAX_QA_LABEL_BYTES
        || label == crate::full_window::MAIN_WINDOW_LABEL
        || label == crate::quick_message::QUICK_MESSAGE_LABEL
        || label == crate::design_mode::DESIGN_MODE_WINDOW_LABEL
        || (!from_config && !label.starts_with("win-"))
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err("invalid_qa_window_label".to_owned());
    }
    Ok(())
}

fn validate_qa_url(url: &str) -> Result<WebviewUrl, String> {
    if url.is_empty()
        || url.len() > MAX_QA_URL_BYTES
        || url.bytes().any(|byte| byte <= 0x1f || byte == 0x7f)
        || url.contains("://")
        || url.contains("..")
        || url.contains('\\')
        || url.contains('#')
    {
        return Err("invalid_qa_window_url".to_owned());
    }
    let lower = url.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return Err("invalid_qa_window_url".to_owned());
    }
    if url != "index.html" && !url.starts_with("index.html?") {
        return Err("invalid_qa_window_url".to_owned());
    }
    Ok(WebviewUrl::App(url.into()))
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

fn qa_window_config(config: &Config, request: &QaWindowRequest) -> Result<WindowConfig, String> {
    validate_qa_label(&request.label, request.from_config)?;
    let mut base = if request.from_config {
        if request.url.is_some() {
            return Err("invalid_qa_window_url".to_owned());
        }
        let declared = config
            .app
            .windows
            .iter()
            .find(|window| window.label == request.label && !window.create)
            .ok_or_else(|| "qa_window_not_declared".to_owned())?;
        WindowConfig {
            create: true,
            ..declared.clone()
        }
    } else {
        let url = validate_qa_url(request.url.as_deref().unwrap_or_default())?;
        let mut built = if request.inherit_main_chrome {
            let main = crate::full_window::main_window_config(config, "qa_window_unavailable")?;
            WindowConfig {
                label: request.label.clone(),
                url,
                x: None,
                y: None,
                center: false,
                maximized: false,
                fullscreen: false,
                ..main.clone()
            }
        } else {
            crate::webview_storage::window_config(config, &request.label, url)?
        };
        built.visible = false;
        built.focus = false;
        built.focusable = false;
        built.always_on_top = false;
        built
    };
    if let Some(title) = request.title.as_ref() {
        base.title = title.clone();
    }
    if let Some(width) = positive_finite(request.width) {
        base.width = width;
    }
    if let Some(height) = positive_finite(request.height) {
        base.height = height;
    }
    if let Some(min_width) = positive_finite(request.min_width) {
        base.min_width = Some(min_width);
    }
    if let Some(min_height) = positive_finite(request.min_height) {
        base.min_height = Some(min_height);
    }
    if let (Some(x), Some(y)) = finite_position(request.x, request.y) {
        base.x = Some(x);
        base.y = Some(y);
    }
    if let Some(visible) = request.visible {
        base.visible = visible;
    }
    if let Some(focus) = request.focus {
        base.focus = focus;
    }
    if let Some(focusable) = request.focusable {
        base.focusable = focusable;
    }
    if let Some(always_on_top) = request.always_on_top {
        base.always_on_top = always_on_top;
    }
    if let Some(accept_first_mouse) = request.accept_first_mouse {
        base.accept_first_mouse = accept_first_mouse;
    }
    base.background_throttling = Some(BackgroundThrottlingPolicy::Disabled);
    Ok(base)
}

#[tauri::command(async)]
pub(super) fn open_qa_window<R: Runtime>(
    window: WebviewWindow<R>,
    request: QaWindowRequest,
) -> Result<(), String> {
    if !cfg!(debug_assertions) {
        return Err("qa_window_debug_only".to_owned());
    }
    if crate::full_window::caller(window.as_ref()).as_deref()
        != Some(crate::full_window::MAIN_WINDOW_LABEL)
    {
        return Err("qa_window_main_required".to_owned());
    }
    let app = window.app_handle();
    let config = qa_window_config(app.config(), &request)?;
    WebviewWindowBuilder::from_config(app, &config)
        .and_then(WebviewWindowBuilder::build)
        .map_err(|error| format!("qa_window_unavailable: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tauri::test::MockRuntime;
    use tauri::utils::config::{BackgroundThrottlingPolicy, Config, WindowConfig};
    use tauri::{Manager, TitleBarStyle, WebviewUrl};

    use super::{open_qa_window, qa_window_config, QaWindowRequest};
    use crate::design_mode::DESIGN_MODE_WINDOW_LABEL;
    use crate::full_window::test_support::{self, invoke, window, MockApp};
    use crate::full_window::{OpenedWindows, MAIN_WINDOW_LABEL};
    use crate::quick_message::QUICK_MESSAGE_LABEL;

    fn app() -> MockApp {
        let plugin = tauri::plugin::Builder::<MockRuntime>::new("window-focus-qa")
            .invoke_handler(tauri::generate_handler![
                open_qa_window,
                super::super::storage_probe::storage_peer,
            ])
            .build();
        test_support::app(tauri::test::mock_builder().plugin(plugin).invoke_handler(
            tauri::generate_handler![crate::full_window::open_desktop_window,],
        ))
    }

    #[test]
    fn only_main_on_its_own_page_can_open_a_qa_window() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();

        invoke(
            &main,
            "plugin:window-focus-qa|open_qa_window",
            json!({
                "request": {
                    "label": "win-qa-peer",
                    "url": "index.html?qaChatDraftWindows=proof&peer=1",
                }
            }),
        )
        .unwrap();
        let peer = app.get_webview_window("win-qa-peer").unwrap();
        assert_eq!(
            peer.url().unwrap().query(),
            Some("qaChatDraftWindows=proof&peer=1")
        );
        // A QA window is never recorded as a product window, even with a
        // full-window or pane-window label shape.
        let windows = app.state::<OpenedWindows>();
        assert_eq!(windows.role("win-qa-peer"), None);
        assert!(!windows.admits("win-qa-peer"));
        assert!(!windows.holds_panes("win-qa-peer"));

        invoke(
            &main,
            "plugin:window-focus-qa|open_qa_window",
            json!({
                "request": {
                    "label": "win-195-1",
                    "url": "index.html?qaWebviewDiagnostics=proof",
                }
            }),
        )
        .unwrap();
        assert_eq!(windows.role("win-195-1"), None);
        assert!(!windows.admits("win-195-1"));

        invoke(
            &main,
            "plugin:window-focus-qa|open_qa_window",
            json!({
                "request": {
                    "label": "win-popout-qa-probe",
                    "url": "index.html?qaWebviewDiagnostics=proof",
                }
            }),
        )
        .unwrap();
        assert_eq!(windows.role("win-popout-qa-probe"), None);
        assert!(!windows.holds_panes("win-popout-qa-probe"));

        // Non-main windows (including torn-out full windows, popouts, session windows
        // and quick-message) are refused.
        invoke(
            &main,
            "open_desktop_window",
            json!({ "desktopId": "desk-a", "title": "Desk" }),
        )
        .unwrap();
        let torn_out_label = app
            .webview_windows()
            .into_keys()
            .find(|label| {
                label.starts_with("win-")
                    && label != "win-qa-peer"
                    && label != "win-195-1"
                    && label != "win-popout-qa-probe"
            })
            .unwrap();
        let torn_out = app.get_webview_window(&torn_out_label).unwrap();
        for page in [
            torn_out,
            peer,
            window(&app, "win-popout-desk-a"),
            window(&app, "win-session-agent-a"),
            window(&app, "desktop-hmux-qa-run-a"),
            window(&app, QUICK_MESSAGE_LABEL),
        ] {
            let err = invoke(
                &page,
                "plugin:window-focus-qa|open_qa_window",
                json!({
                    "request": {
                        "label": "win-denied",
                        "url": "index.html?qa=1",
                    }
                }),
            )
            .expect_err(page.label());
            assert!(
                err.contains("qa_window_main_required") || err.contains("not allowed"),
                "{}: {err}",
                page.label()
            );
            assert!(app.get_webview_window("win-denied").is_none());
        }

        // Disallowed fields (such as storage overrides) fail deserialization.
        let unknown = invoke(
            &main,
            "plugin:window-focus-qa|open_qa_window",
            json!({
                "request": {
                    "label": "win-qa-storage-attempt",
                    "url": "index.html?qa=1",
                    "dataStoreIdentifier": [1, 2, 3, 4],
                }
            }),
        )
        .unwrap_err();
        assert!(unknown.contains("unknown field"), "{unknown}");
        assert!(app.get_webview_window("win-qa-storage-attempt").is_none());

        // storage_peer refuses unconfigured/invalid proof and non-main callers.
        let refused_peer = invoke(
            &main,
            "plugin:window-focus-qa|storage_peer",
            json!({ "proof": "unconfigured-proof", "role": "isolated" }),
        )
        .unwrap_err();
        assert!(
            refused_peer.contains("not enabled"),
            "storage_peer should require matching env proof: {refused_peer}"
        );

        // main navigated to another site is refused too.
        main.navigate("https://example.com/".parse().unwrap())
            .unwrap();
        let led_away = invoke(
            &main,
            "plugin:window-focus-qa|open_qa_window",
            json!({
                "request": {
                    "label": "win-led-away",
                    "url": "index.html?qa=1",
                }
            }),
        )
        .unwrap_err();
        assert!(led_away.contains("qa_window_main_required"), "{led_away}");
        assert!(app.get_webview_window("win-led-away").is_none());
    }

    #[test]
    fn qa_window_config_validates_labels_urls_and_declared_config_windows() {
        let mut config = Config::default();
        config.app.windows = vec![
            WindowConfig {
                label: MAIN_WINDOW_LABEL.into(),
                title: "Dure".into(),
                width: 1480.0,
                height: 940.0,
                x: Some(10.0),
                y: Some(20.0),
                maximized: true,
                title_bar_style: TitleBarStyle::Overlay,
                hidden_title: true,
                transparent: true,
                accept_first_mouse: true,
                drag_drop_enabled: false,
                data_store_identifier: Some([9; 16]),
                data_directory: Some("store-dir".into()),
                ..Default::default()
            },
            WindowConfig {
                label: "win-session-deferred".into(),
                title: "Deferred fixture".into(),
                url: WebviewUrl::App("fixture/window.html?mode=1".into()),
                create: false,
                width: 1180.0,
                height: 880.0,
                x: Some(650.0),
                y: Some(100.0),
                title_bar_style: TitleBarStyle::Overlay,
                hidden_title: true,
                transparent: false,
                drag_drop_enabled: false,
                data_store_identifier: Some([9; 16]),
                ..Default::default()
            },
        ];

        // Default QA peer: inherits configured storage, hidden/unfocusable, background throttling disabled.
        let hidden = qa_window_config(
            &config,
            &QaWindowRequest {
                label: "win-rehost-proof".into(),
                url: Some("index.html?qaManagedRehostSync=proof&peer=1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(hidden.label, "win-rehost-proof");
        assert_eq!(
            hidden.url,
            WebviewUrl::App("index.html?qaManagedRehostSync=proof&peer=1".into())
        );
        assert!(!hidden.visible && !hidden.focus && !hidden.focusable);
        assert!(!hidden.transparent);
        assert_eq!(hidden.data_store_identifier, Some([9; 16]));
        assert_eq!(hidden.data_directory, Some("store-dir".into()));
        assert_eq!(
            hidden.background_throttling,
            Some(BackgroundThrottlingPolicy::Disabled)
        );

        // Inherit main chrome (workLargeWindow) without inheriting main's position/maximized state.
        let large = qa_window_config(
            &config,
            &QaWindowRequest {
                label: "win-session-agent-1".into(),
                url: Some("index.html?sessionWindow=agent-1&sourceWindow=main".into()),
                title: Some("Dure".into()),
                width: Some(900.0),
                height: Some(600.0),
                x: Some(-4000.0),
                y: Some(-2000.0),
                visible: Some(true),
                focus: Some(false),
                focusable: Some(false),
                inherit_main_chrome: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((large.width, large.height), (900.0, 600.0));
        assert_eq!((large.x, large.y), (Some(-4000.0), Some(-2000.0)));
        assert!(large.visible && !large.focus && !large.focusable && !large.maximized);
        assert!(large.transparent && large.accept_first_mouse && large.hidden_title);
        assert_eq!(large.title_bar_style, TitleBarStyle::Overlay);
        assert_eq!(large.data_store_identifier, Some([9; 16]));

        // Declared create=false window from launch config: inherits declared URL, frame, flags and chrome.
        let deferred = qa_window_config(
            &config,
            &QaWindowRequest {
                label: "win-session-deferred".into(),
                from_config: true,
                min_width: Some(720.0),
                min_height: Some(480.0),
                focus: Some(true),
                accept_first_mouse: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(deferred.create);
        assert_eq!(
            deferred.url,
            WebviewUrl::App("fixture/window.html?mode=1".into())
        );
        assert_eq!(deferred.title, "Deferred fixture");
        assert_eq!((deferred.width, deferred.height), (1180.0, 880.0));
        assert_eq!((deferred.x, deferred.y), (Some(650.0), Some(100.0)));
        assert_eq!(
            (deferred.min_width, deferred.min_height),
            (Some(720.0), Some(480.0))
        );
        assert!(
            deferred.visible && deferred.focus && deferred.focusable && deferred.accept_first_mouse
        );
        assert!(!deferred.transparent && deferred.hidden_title && !deferred.drag_drop_enabled);
        assert_eq!(deferred.title_bar_style, TitleBarStyle::Overlay);
        assert_eq!(deferred.data_store_identifier, Some([9; 16]));

        // from_config refuses undeclared windows, create=true windows, and custom URLs.
        assert_eq!(
            qa_window_config(
                &config,
                &QaWindowRequest {
                    label: "win-undeclared".into(),
                    from_config: true,
                    ..Default::default()
                },
            )
            .unwrap_err(),
            "qa_window_not_declared"
        );
        assert_eq!(
            qa_window_config(
                &config,
                &QaWindowRequest {
                    label: "win-session-deferred".into(),
                    from_config: true,
                    url: Some("index.html?override=1".into()),
                    ..Default::default()
                },
            )
            .unwrap_err(),
            "invalid_qa_window_url"
        );

        // Reserved, non-win-prefixed and malformed labels are refused.
        let too_long = format!("win-{}", "a".repeat(125));
        for bad_label in [
            "",
            MAIN_WINDOW_LABEL,
            QUICK_MESSAGE_LABEL,
            DESIGN_MODE_WINDOW_LABEL,
            "arbitrary-peer",
            "win-a b",
            "../x",
            too_long.as_str(),
        ] {
            let err = qa_window_config(
                &config,
                &QaWindowRequest {
                    label: bad_label.into(),
                    url: Some("index.html?qa=1".into()),
                    ..Default::default()
                },
            )
            .expect_err(bad_label);
            assert_eq!(err, "invalid_qa_window_label", "{bad_label}");
        }

        // External URLs, traversal and non-allowlisted paths are refused.
        for bad_url in [
            "",
            "https://example.com/",
            "http://127.0.0.1:8080/index.html",
            "javascript:alert(1)",
            "index.html?a=1#frag",
            "index.html?x=..%2fsecret",
            "index.html?x=../secret",
            "index.html?x=\\secret",
            "src/qa/webviewStorage.html?proof=1",
            "other.html",
        ] {
            let err = qa_window_config(
                &config,
                &QaWindowRequest {
                    label: "win-qa-bad-url".into(),
                    url: Some(bad_url.into()),
                    ..Default::default()
                },
            )
            .expect_err(bad_url);
            assert_eq!(err, "invalid_qa_window_url", "{bad_url}");
        }
    }
}
