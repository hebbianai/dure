use serde_json::json;
use tauri::test::MockRuntime;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{Manager, TitleBarStyle, WebviewUrl, WebviewWindow, WindowEvent};

use super::test_support::{self, create_window, invoke, window, MockApp};
use super::{
    caller, desktop_url, for_listed_windows, forget_destroyed, full_window_config,
    main_rebuilt_by, minted_label, open_desktop_window, own_page, FullWindows,
    FULL_WINDOW_COMMANDS, MAIN_WINDOW_LABEL, PANE_WINDOW_COMMANDS,
};

fn builder() -> tauri::Builder<MockRuntime> {
    tauri::test::mock_builder().invoke_handler(tauri::generate_handler![open_desktop_window])
}

fn app() -> MockApp {
    test_support::app(builder())
}

fn open_desktop(window: &WebviewWindow<MockRuntime>, desktop_id: &str) -> Result<(), String> {
    invoke(
        window,
        "open_desktop_window",
        json!({ "desktopId": desktop_id, "title": "Dure — Desk" }),
    )
}

/// The labels of windows that exist now and did not before.
fn opened_since(app: &MockApp, before: &[String]) -> Vec<String> {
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
    let app = test_support::app_without_windows(builder());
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
fn a_main_the_reopen_builds_is_main_and_one_a_page_made_is_not() {
    let admits = |app: &MockApp| app.state::<FullWindows>().admits(MAIN_WINDOW_LABEL);

    let app = test_support::app_without_windows(builder());
    main_rebuilt_by(app.handle(), || {});
    assert!(
        !admits(&app),
        "a reopen that builds nothing records nothing"
    );
    main_rebuilt_by(app.handle(), || {
        window(&app, MAIN_WINDOW_LABEL);
    });
    assert!(admits(&app));

    let app = test_support::app_without_windows(builder());
    let popout = window(&app, "win-popout-desk-a");
    create_window(&popout, MAIN_WINDOW_LABEL).unwrap();
    // The reopen finds that `main` and only reveals it.
    main_rebuilt_by(app.handle(), || {});
    assert!(!admits(&app));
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

#[test]
fn only_the_apps_own_page_is_a_caller() {
    let server = "http://127.0.0.1:23456".parse().unwrap();
    for url in [
        "tauri://localhost/",
        "http://tauri.localhost/",
        "https://tauri.localhost/x",
    ] {
        assert!(own_page(&url.parse().unwrap(), None), "{url}");
    }
    for url in [
        "https://example.com/",
        "http://localhost:8080/",
        "http://127.0.0.1:1420/",
        "tauri://elsewhere/",
        "file:///etc/passwd",
        "http://tauri.localhost.example.com/",
    ] {
        assert!(!own_page(&url.parse().unwrap(), Some(&server)), "{url}");
    }
    // The development server, in a development build only.
    let page = "http://127.0.0.1:23456/index.html".parse().unwrap();
    assert!(own_page(&page, Some(&server)));
    assert!(!own_page(&page, None));
}

#[test]
fn a_full_window_led_to_another_site_is_not_a_caller() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![hub_host_act],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    assert_eq!(caller(main.as_ref()).as_deref(), Some(MAIN_WINDOW_LABEL));

    main.navigate("https://example.com/".parse().unwrap()).unwrap();
    assert_eq!(caller(main.as_ref()), None);
    assert!(invoke(&main, "hub_host_act", json!({})).is_err());
}

/// Stands for every name in its list: the check reads the name alone.
#[tauri::command]
fn hub_host_act() {}

/// The same for the windows that hold panes.
#[tauri::command]
fn ssh_copy_account() {}

/// One that is in neither list.
#[tauri::command]
fn hub_devices() {}

/// Popouts, session windows and the rest show the app's own page too, and a
/// page that opens a window may give it any label.
#[test]
fn the_listed_commands_answer_full_windows_alone() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![hub_host_act, hub_devices, open_desktop_window],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk-a").unwrap();
    let torn_out = app
        .get_webview_window(&opened_since(&app, &before)[0])
        .unwrap();
    for page in [&main, &torn_out] {
        assert_eq!(invoke(page, "hub_host_act", json!({})), Ok(()), "{}", page.label());
    }

    create_window(&main, "win-9-9").unwrap();
    let mut others = vec![app.get_webview_window("win-9-9").unwrap()];
    for label in ["win-popout-desk-a", "win-session-agent-a", "win-presentation"] {
        others.push(window(&app, label));
    }
    for page in &others {
        let refused = invoke(page, "hub_host_act", json!({})).expect_err(page.label());
        assert!(refused.contains("full_window_required"), "{refused}");
        assert_eq!(invoke(page, "hub_devices", json!({})), Ok(()), "{}", page.label());
    }
}

/// An agent's pane works the same wherever it is shown. A window without panes
/// shows the app's own page too, and has no use for an account.
#[test]
fn the_accounts_commands_answer_the_windows_that_hold_panes() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![ssh_copy_account],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let popout = window(&app, "win-popout-desk-a");
    for page in [&main, &popout, &window(&app, "win-session-agent-a")] {
        assert_eq!(invoke(page, "ssh_copy_account", json!({})), Ok(()), "{}", page.label());
    }
    for label in [
        "win-presentation",
        "win-diff-agent-a",
        "win-source-control",
        "win-popout",
        "desktop-hmux-qa-run-a",
        "dure-design-browser",
    ] {
        let page = window(&app, label);
        let refused = invoke(&page, "ssh_copy_account", json!({})).expect_err(label);
        assert!(refused.contains("pane_window_required"), "{label}: {refused}");
        // It can't give itself the label of one that does, either.
        assert!(create_window(&page, "win-popout-desk-b").is_err(), "{label}");
    }

    popout.navigate("https://example.com/".parse().unwrap()).unwrap();
    let led_away = invoke(&popout, "ssh_copy_account", json!({})).unwrap_err();
    assert!(led_away.contains("pane_window_required"), "{led_away}");
}

/// A name nobody registers guards nothing: a renamed command must take its
/// place in the list with it. The handler lists functions, so no command may
/// answer to a name other than its function's.
#[test]
fn the_app_registers_each_listed_command_behind_the_check() {
    let (_, after) = include_str!("lib.rs")
        .split_once("full_window::for_listed_windows(tauri::generate_handler![")
        .expect("the app's commands are behind the check");
    let (commands, _) = after.split_once("]))").unwrap();
    let registered: Vec<&str> = commands
        .lines()
        .filter_map(|line| line.trim().strip_suffix(','))
        .filter_map(|path| path.rsplit("::").next())
        .collect();
    let listed = [FULL_WINDOW_COMMANDS, PANE_WINDOW_COMMANDS].concat();
    for command in &listed {
        for names in [&registered, &listed] {
            let count = names.iter().filter(|name| *name == command).count();
            assert_eq!(count, 1, "{command}");
        }
    }
    for (path, source) in test_support::sources() {
        for line in source.lines().filter(|line| line.contains("tauri::command(")) {
            assert!(!line.contains("rename ="), "{}: {line}", path.display());
        }
    }
}

#[test]
fn the_windows_shell_registers_window_commands_behind_the_check() {
    let source = include_str!("windows.rs");
    let (_, after) = source
        .split_once("crate::full_window::for_listed_windows(")
        .expect("the Windows app's commands are behind the full-window check");
    let (_, handler) = after
        .split_once("tauri::generate_handler![")
        .expect("the Windows app registers a Tauri command handler");
    let (commands, _) = handler.split_once(']').unwrap();
    let registered: Vec<&str> = commands
        .lines()
        .filter_map(|line| line.trim().strip_suffix(','))
        .filter_map(|path| path.rsplit("::").next())
        .collect();
    for required in ["open_desktop_window", "webview_storage_options"] {
        assert_eq!(
            registered.iter().filter(|name| **name == required).count(),
            1,
            "{required}"
        );
    }
    assert!(source.contains("crate::full_window::configure("));
    assert!(source.contains("crate::full_window::main_opened("));
}

#[test]
fn a_request_every_window_hears_goes_through_main_or_else_a_torn_out_window() {
    let windows = FullWindows::default();
    assert_eq!(windows.any_open(), None);
    windows.opened().insert("win-200-1".to_owned());
    windows.opened().insert("win-100-0".to_owned());
    assert_eq!(windows.any_open().as_deref(), Some("win-100-0"));
    windows.opened().insert(MAIN_WINDOW_LABEL.to_owned());
    assert_eq!(windows.any_open().as_deref(), Some(MAIN_WINDOW_LABEL));
    windows.forget(MAIN_WINDOW_LABEL);
    assert_eq!(windows.any_open().as_deref(), Some("win-100-0"));
}
