use serde_json::{json, Value};
use tauri::test::MockRuntime;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{Manager, TitleBarStyle, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use super::{
    configure, desktop_url, forget_destroyed, full_window_config, main_opened, minted_label,
    open_desktop_window, FullWindows, MAIN_WINDOW_LABEL,
};

const CREATE_WINDOW: &str = "plugin:webview|create_webview_window";

/// The app as built, with the capabilities in `capabilities/`, on the mock
/// runtime, before any window opens.
fn app_without_windows() -> tauri::App<MockRuntime> {
    configure(tauri::test::mock_builder())
        .invoke_handler(tauri::generate_handler![open_desktop_window])
        .build(tauri::generate_context!(test = true))
        .expect("the mock app builds")
}

/// The app with its main window, opened and recorded as the app's setup does
/// (the mock opens configured windows only once it runs).
fn app() -> tauri::App<MockRuntime> {
    let app = app_without_windows();
    window(&app, MAIN_WINDOW_LABEL);
    main_opened(app.handle());
    app
}

/// A window a page opened under `label`, showing the app's own page.
fn window(app: &tauri::App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .build()
        .expect("the window opens")
}

fn invoke(window: &WebviewWindow<MockRuntime>, command: &str, body: Value) -> Result<(), String> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// What a page asks when it creates a window with `new WebviewWindow(label)`.
fn create_window(window: &WebviewWindow<MockRuntime>, label: &str) -> Result<(), String> {
    invoke(
        window,
        CREATE_WINDOW,
        json!({ "options": { "label": label, "url": "index.html" } }),
    )
}

fn open_desktop(window: &WebviewWindow<MockRuntime>, desktop_id: &str) -> Result<(), String> {
    invoke(
        window,
        "open_desktop_window",
        json!({ "desktopId": desktop_id, "title": "Dure — Desk" }),
    )
}

/// The labels of windows that exist now and did not before.
fn opened_since(app: &tauri::App<MockRuntime>, before: &[String]) -> Vec<String> {
    app.webview_windows()
        .into_keys()
        .filter(|label| !before.contains(label))
        .collect()
}

fn full_window_shape(label: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    label
        .strip_prefix("win-")
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(time, count)| digits(time) && digits(count))
}

#[test]
fn a_qa_window_page_cannot_create_a_window_with_a_full_window_label() {
    let app = app();
    for label in [
        "desktop-hmux-qa-run-a",
        "win-presentation",
        "win-diff-agent-a",
        "win-source-control",
    ] {
        let page = window(&app, label);
        let refused = create_window(&page, "win-1-1").expect_err(label);
        assert!(refused.contains("not allowed"), "{label}: {refused}");
        assert!(app.get_webview_window("win-1-1").is_none(), "{label}");
    }
}

#[test]
fn windows_whose_panes_open_windows_keep_window_creation() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let mut pages = vec![main];
    for label in [
        "win-1751234567890-0",
        "win-popout-desk-a",
        "win-session-agent-a",
    ] {
        pages.push(window(&app, label));
    }
    for (index, page) in pages.iter().enumerate() {
        let created = format!("win-diff-agent-{index}");
        create_window(page, &created).unwrap_or_else(|error| panic!("{}: {error}", page.label()));
        assert!(
            app.get_webview_window(&created).is_some(),
            "{}",
            page.label()
        );
    }
}

#[test]
fn a_window_a_page_named_like_a_full_window_is_not_one() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    // main may still create windows, under any label it chooses.
    create_window(&main, "win-9-9").unwrap();
    let named = app.get_webview_window("win-9-9").unwrap();
    assert!(!app.state::<FullWindows>().admits("win-9-9"));

    for page in [
        named,
        window(&app, "desktop-hmux-qa-run-a"),
        window(&app, "win-popout-desk-a"),
    ] {
        let before: Vec<String> = app.webview_windows().into_keys().collect();
        assert_eq!(
            open_desktop(&page, "desk-a").expect_err(page.label()),
            "\"full_window_required\"",
            "{}",
            page.label()
        );
        assert!(opened_since(&app, &before).is_empty(), "{}", page.label());
    }
}

#[test]
fn a_window_a_page_names_main_while_main_is_closed_is_not_main() {
    let app = app_without_windows();
    let popout = window(&app, "win-popout-desk-a");
    create_window(&popout, MAIN_WINDOW_LABEL).unwrap();
    let named = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    assert!(!app.state::<FullWindows>().admits(MAIN_WINDOW_LABEL));
    assert_eq!(
        open_desktop(&named, "desk-a").unwrap_err(),
        "\"full_window_required\""
    );
}

#[test]
fn a_full_window_opens_a_full_window_on_its_desktop() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();

    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk a&b").unwrap();
    let opened = opened_since(&app, &before);
    let [label] = opened.as_slice() else {
        panic!("one window opens: {opened:?}");
    };
    assert!(full_window_shape(label), "{label}");
    assert!(app.state::<FullWindows>().admits(label));
    let full = app.get_webview_window(label).unwrap();
    assert_eq!(full.url().unwrap().query(), Some("desktop=desk+a%26b"));

    // A torn-out window tears out the next one.
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&full, "desk-b").unwrap();
    assert_eq!(opened_since(&app, &before).len(), 1);

    assert_eq!(
        open_desktop(&main, "").unwrap_err(),
        "\"desktop_id_required\""
    );
}

#[test]
fn a_destroyed_full_window_leaves_the_record() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk-a").unwrap();
    let label = opened_since(&app, &before).pop().unwrap();
    let full = app.get_webview_window(&label).unwrap();
    let full = full.as_ref().window();

    forget_destroyed(&full, &WindowEvent::Focused(false));
    assert!(app.state::<FullWindows>().admits(&label));
    forget_destroyed(&full, &WindowEvent::Destroyed);
    assert!(!app.state::<FullWindows>().admits(&label));
    forget_destroyed(&main.as_ref().window(), &WindowEvent::Destroyed);
    assert!(!app.state::<FullWindows>().admits(MAIN_WINDOW_LABEL));
}

#[test]
fn a_minted_label_is_recorded_only_while_its_window_exists() {
    let app = app();
    let windows = app.state::<FullWindows>();
    let gone = windows.next_label();
    let open = windows.next_label();
    assert_ne!(gone, open);
    for label in [&gone, &open] {
        assert!(full_window_shape(label), "{label}");
        assert!(!windows.admits(label), "{label}");
    }
    assert_eq!(minted_label(1_751_234_567_890, 3), "win-1751234567890-3");

    // A window destroyed before Rust records it is already gone from the app.
    windows.record(app.handle(), &gone);
    assert!(!windows.admits(&gone));
    window(&app, &open);
    windows.record(app.handle(), &open);
    assert!(windows.admits(&open));

    for label in [
        "win-1-1",
        "win-popout-desk-a",
        "desktop-hmux-qa-run-a",
        "Main",
        "",
    ] {
        assert!(!windows.admits(label), "{label}");
    }
}

#[test]
fn a_desktop_url_names_its_desktop_as_the_frontend_reads_it() {
    assert_eq!(
        desktop_url("desk-Ab_3"),
        WebviewUrl::App("index.html?desktop=desk-Ab_3".into())
    );
    assert_eq!(
        desktop_url("a b&c=d"),
        WebviewUrl::App("index.html?desktop=a+b%26c%3Dd".into())
    );
}

#[test]
fn a_full_window_is_the_main_window_under_its_own_label_page_and_title() {
    let mut config = Config::default();
    config.app.windows = vec![
        WindowConfig {
            label: "qa-sibling".into(),
            width: 1.0,
            ..Default::default()
        },
        WindowConfig {
            label: MAIN_WINDOW_LABEL.into(),
            title: "Dure".into(),
            width: 1480.0,
            height: 940.0,
            min_width: Some(900.0),
            title_bar_style: TitleBarStyle::Overlay,
            hidden_title: true,
            transparent: true,
            drag_drop_enabled: false,
            data_store_identifier: Some([7; 16]),
            visible: false,
            focus: false,
            ..Default::default()
        },
    ];
    let url = desktop_url("desk-a");
    let full = full_window_config(&config, "win-5-0", url.clone(), "Dure — A".into()).unwrap();
    assert_eq!(
        full,
        WindowConfig {
            label: "win-5-0".into(),
            url,
            title: "Dure — A".into(),
            visible: true,
            focus: true,
            ..config.app.windows[1].clone()
        }
    );

    config.app.windows.remove(1);
    assert!(full_window_config(&config, "win-5-0", WebviewUrl::default(), "Dure".into()).is_err());
}
