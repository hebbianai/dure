//! The app on the mock runtime with its real capabilities (`capabilities/`),
//! and pages that call it through IPC, for tests of who may do what.

use serde_json::{json, Value};
use tauri::test::MockRuntime;
use tauri::{WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::{configure, main_opened, MAIN_WINDOW_LABEL};

pub(crate) type MockApp = tauri::App<MockRuntime>;

/// The origin of the app's own pages: Windows serves them over http. The app
/// refuses a request from any other.
pub(crate) const LOCAL_ORIGIN: &str = if cfg!(windows) {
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
    invoke_from(window, LOCAL_ORIGIN, command, body)
}

/// `command` from the page at `url`, shown in `window`.
pub(crate) fn invoke_from(
    window: &WebviewWindow<MockRuntime>,
    url: &str,
    command: &str,
    body: Value,
) -> Result<(), String> {
    respond(window, url, command, body).map(|_| ())
}

/// `command`'s answer to `window`'s page; an error is its JSON text.
pub(crate) fn answer(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    body: Value,
) -> Result<Value, String> {
    respond(window, LOCAL_ORIGIN, command, body)
        .map(|answer| answer.deserialize().expect("an answer is JSON"))
}

fn respond(
    window: &WebviewWindow<MockRuntime>,
    url: &str,
    command: &str,
    body: Value,
) -> Result<tauri::ipc::InvokeResponseBody, String> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: url.parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map_err(|error| error.to_string())
}

/// Each Rust source of the app: its path under `src`, and its text.
pub(crate) fn sources() -> Vec<(std::path::PathBuf, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut folders = vec![root.clone()];
    let mut sources = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                sources.push((path.strip_prefix(&root).unwrap().to_owned(), text));
            }
        }
    }
    sources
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
