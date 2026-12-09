//! The app on the mock runtime with its real capabilities (`capabilities/`),
//! and pages that call it through IPC, for tests of who may do what.

use serde_json::{json, Value};
use tauri::test::MockRuntime;
use tauri::{WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::{configure, main_opened, MAIN_WINDOW_LABEL};

pub(crate) type MockApp = tauri::App<MockRuntime>;

/// The origin of the app's own pages: Windows serves them over http.
const LOCAL_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// `builder` with the full-window record, built with the app's capabilities,
/// before any window opens (the mock opens configured windows only once it
/// runs).
pub(crate) fn app_without_windows(builder: tauri::Builder<MockRuntime>) -> MockApp {
    let mut context = tauri::generate_context!(test = true);
    // Tauri applies window effects to the native window, which the mock has
    // none of: on macOS, main's glass would crash the test process.
    for window in &mut context.config_mut().app.windows {
        window.window_effects = None;
    }
    configure(builder)
        .build(context)
        .expect("the mock app builds")
}

/// As above, with `main` opened and recorded as the app's setup does.
pub(crate) fn app(builder: tauri::Builder<MockRuntime>) -> MockApp {
    let app = app_without_windows(builder);
    window(&app, MAIN_WINDOW_LABEL);
    main_opened(app.handle());
    app
}

/// A window under `label` showing the app's own page, as a page would open it.
pub(crate) fn window(app: &MockApp, label: &str) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .build()
        .expect("the window opens")
}

/// `command` from `window`'s page; an error is its JSON text.
pub(crate) fn invoke(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    body: Value,
) -> Result<(), String> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: LOCAL_ORIGIN.parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// What a page asks when it runs `new WebviewWindow(label)`.
pub(crate) fn create_window(
    window: &WebviewWindow<MockRuntime>,
    label: &str,
) -> Result<(), String> {
    invoke(
        window,
        "plugin:webview|create_webview_window",
        json!({ "options": { "label": label, "url": "index.html" } }),
    )
}
