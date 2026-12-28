use serde_json::json;
use tauri::test::MockRuntime;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{Manager, TitleBarStyle, WebviewUrl, WebviewWindow, WindowEvent};

use super::test_support::{self, answer, create_window, invoke, window, MockApp};
use super::{
    caller, desktop_url, for_listed_windows, forget_destroyed, full_window_config,
    main_rebuilt_by, maximize_once_open, minted_label, open_desktop_window, open_secondary_window,
    own_page, presentation_window_frame, secondary_window_config, secondary_window_spec,
    MonitorWorkArea, OpenedWindowRole, OpenedWindows, SecondaryWindowFrame, SecondaryWindowOptions,
    SecondaryWindowRole, FULL_WINDOW_COMMANDS, MAIN_WINDOW_LABEL, PANE_WINDOW_COMMANDS,
    PRESENTATION_WINDOW_LABEL,
};

fn builder() -> tauri::Builder<MockRuntime> {
    tauri::test::mock_builder().invoke_handler(tauri::generate_handler![
        open_desktop_window,
        open_secondary_window,
    ])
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

fn open_secondary(
    window: &WebviewWindow<MockRuntime>,
    role: serde_json::Value,
    title: &str,
    options: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let mut body = json!({ "role": role, "title": title });
    if let Some(options) = options {
        body["options"] = options;
    }
    answer(window, "open_secondary_window", body)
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
fn no_window_can_create_arbitrary_windows_from_js() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk-a").unwrap();
    let torn_out = opened_since(&app, &before).pop().unwrap();

    for label in [
        MAIN_WINDOW_LABEL,
        torn_out.as_str(),
        "win-1751234567890-0",
        "win-popout-desk-a",
        "win-session-agent-a",
        "desktop-hmux-qa-run-a",
        "win-presentation",
        "win-diff-agent-a",
        "win-source-control",
    ] {
        let page = app
            .get_webview_window(label)
            .unwrap_or_else(|| window(&app, label));
        let refused = create_window(&page, "win-1-1").expect_err(label);
        assert!(refused.contains("not allowed"), "{label}: {refused}");
        assert!(app.get_webview_window("win-1-1").is_none(), "{label}");
    }
}

#[test]
fn pane_windows_open_secondary_windows_by_role_and_reuse_existing_ones() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![open_desktop_window, open_secondary_window],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk-a").unwrap();
    let torn_out = app
        .get_webview_window(&opened_since(&app, &before)[0])
        .unwrap();

    // main opens a popout; the popout opens a session window; the session
    // window opens diff, source control and presentation windows.
    let opened = open_secondary(
        &main,
        json!({ "kind": "popout", "desktopId": "desk-a" }),
        "Desk A",
        Some(json!({ "focus": false })),
    )
    .unwrap();
    assert_eq!(opened, json!({ "label": "win-popout-desk-a", "created": true }));
    let popout = app.get_webview_window("win-popout-desk-a").unwrap();
    assert_eq!(popout.url().unwrap().query(), Some("popout=desk-a"));
    let windows = app.state::<OpenedWindows>();
    assert_eq!(windows.role("win-popout-desk-a"), Some(OpenedWindowRole::Popout));
    assert!(windows.holds_panes("win-popout-desk-a"));
    assert!(!windows.admits("win-popout-desk-a"));

    // Asking for the same popout again reveals/reuses it atomically instead of failing.
    let reused = open_secondary(
        &torn_out,
        json!({ "kind": "popout", "desktopId": "desk-a" }),
        "Desk A",
        None,
    )
    .unwrap();
    assert_eq!(reused, json!({ "label": "win-popout-desk-a", "created": false }));
    let quiet_reused = open_secondary(
        &torn_out,
        json!({ "kind": "popout", "desktopId": "desk-a" }),
        "Desk A",
        Some(json!({ "focus": false })),
    )
    .unwrap();
    assert_eq!(
        quiet_reused,
        json!({ "label": "win-popout-desk-a", "created": false })
    );

    let session_opened = open_secondary(
        &popout,
        json!({
            "kind": "sessionWindow",
            "agentId": "agent-1",
            "sourceWindow": "win-popout-desk-a",
            "sourcePane": "desk-a:agent:agent-1"
        }),
        "Dure — Agent",
        Some(json!({ "focus": true, "alwaysOnTop": true })),
    )
    .unwrap();
    assert_eq!(
        session_opened,
        json!({ "label": "win-session-agent-1", "created": true })
    );
    let session = app.get_webview_window("win-session-agent-1").unwrap();
    assert_eq!(
        session.url().unwrap().query(),
        Some("sessionWindow=agent-1&sourceWindow=win-popout-desk-a&sourcePane=desk-a%3Aagent%3Aagent-1")
    );
    assert_eq!(
        windows.role("win-session-agent-1"),
        Some(OpenedWindowRole::SessionWindow)
    );
    assert!(windows.holds_panes("win-session-agent-1"));
    assert!(!windows.admits("win-session-agent-1"));

    let diff_opened = open_secondary(
        &session,
        json!({ "kind": "diff", "agentId": "agent-1" }),
        "Diff — Agent",
        None,
    )
    .unwrap();
    assert_eq!(
        diff_opened,
        json!({ "label": "win-diff-agent-1", "created": true })
    );
    assert_eq!(
        app.get_webview_window("win-diff-agent-1")
            .unwrap()
            .url()
            .unwrap()
            .query(),
        Some("diff=agent-1")
    );
    assert_eq!(windows.role("win-diff-agent-1"), Some(OpenedWindowRole::Diff));
    assert!(!windows.holds_panes("win-diff-agent-1"));

    let scm_opened = open_secondary(
        &session,
        json!({ "kind": "sourceControl" }),
        "Source Control",
        None,
    )
    .unwrap();
    assert_eq!(
        scm_opened,
        json!({ "label": "win-source-control", "created": true })
    );
    assert_eq!(
        app.get_webview_window("win-source-control")
            .unwrap()
            .url()
            .unwrap()
            .query(),
        Some("panel=source-control")
    );
    assert_eq!(
        windows.role("win-source-control"),
        Some(OpenedWindowRole::SourceControl)
    );
    assert!(!windows.holds_panes("win-source-control"));

    let presentation_opened = open_secondary(
        &popout,
        json!({ "kind": "presentation" }),
        "shot.png",
        Some(json!({
            "focus": true,
            "frame": { "width": 1361.0, "height": 850.0, "x": 76.0, "y": 85.0 }
        })),
    )
    .unwrap();
    assert_eq!(
        presentation_opened,
        json!({ "label": PRESENTATION_WINDOW_LABEL, "created": true })
    );
    assert_eq!(
        app.get_webview_window(PRESENTATION_WINDOW_LABEL)
            .unwrap()
            .url()
            .unwrap()
            .query(),
        Some("panel=presentation")
    );
    assert_eq!(
        windows.role(PRESENTATION_WINDOW_LABEL),
        Some(OpenedWindowRole::Presentation)
    );
    assert!(!windows.holds_panes(PRESENTATION_WINDOW_LABEL));

    // Destroying a secondary window removes its role from the table so it can
    // no longer invoke pane-window commands.
    forget_destroyed(&popout.as_ref().window(), &WindowEvent::Destroyed);
    assert_eq!(windows.role("win-popout-desk-a"), None);
    assert!(!windows.holds_panes("win-popout-desk-a"));
    let after_destroy = open_secondary(
        &popout,
        json!({ "kind": "sourceControl" }),
        "Source Control",
        None,
    )
    .unwrap_err();
    assert!(after_destroy.contains("pane_window_required"), "{after_destroy}");
}

#[test]
fn non_pane_windows_and_invalid_ids_cannot_open_secondary_windows() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![open_secondary_window],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    assert!(create_window(&main, "win-9-9").is_err());
    let unrecorded_full = window(&app, "win-9-9");

    for page in [
        unrecorded_full,
        window(&app, "win-popout-untracked"),
        window(&app, "win-session-untracked"),
        window(&app, "desktop-hmux-qa-run-a"),
        window(&app, "win-presentation"),
        window(&app, "win-diff-agent-a"),
        window(&app, "win-source-control"),
        window(&app, "win-popout"),
        window(&app, "win-popout-"),
        window(&app, "win-session-"),
        window(&app, "dure-design-browser"),
        window(&app, crate::quick_message::QUICK_MESSAGE_LABEL),
    ] {
        let before: Vec<String> = app.webview_windows().into_keys().collect();
        let refused = open_secondary(
            &page,
            json!({ "kind": "diff", "agentId": "agent-z" }),
            "Diff",
            None,
        )
        .expect_err(page.label());
        assert!(refused.contains("pane_window_required"), "{}: {refused}", page.label());
        assert!(opened_since(&app, &before).is_empty(), "{}", page.label());
    }

    // Reusing an unrecorded window with a matching label does not promote it
    // into OpenedWindows.
    let reused_untracked = open_secondary(
        &main,
        json!({ "kind": "popout", "desktopId": "untracked" }),
        "Untracked",
        None,
    )
    .unwrap();
    assert_eq!(
        reused_untracked,
        json!({ "label": "win-popout-untracked", "created": false })
    );
    assert_eq!(app.state::<OpenedWindows>().role("win-popout-untracked"), None);
    assert!(!app.state::<OpenedWindows>().holds_panes("win-popout-untracked"));

    // A Rust-opened pane window navigated to another site is refused too.
    open_secondary(
        &main,
        json!({ "kind": "popout", "desktopId": "desk-nav" }),
        "Desk Nav",
        None,
    )
    .unwrap();
    let popout = app.get_webview_window("win-popout-desk-nav").unwrap();
    popout.navigate("https://example.com/".parse().unwrap()).unwrap();
    let led_away = open_secondary(
        &popout,
        json!({ "kind": "sourceControl" }),
        "Source Control",
        None,
    )
    .unwrap_err();
    assert!(led_away.contains("pane_window_required"), "{led_away}");

    // Invalid IDs are refused before any window is built.
    let too_long = "a".repeat(120);
    for bad_id in ["", "space:1", "../main", "a&b=1", "a b", too_long.as_str()] {
        for role in [
            json!({ "kind": "popout", "desktopId": bad_id }),
            json!({ "kind": "diff", "agentId": bad_id }),
            json!({ "kind": "sessionWindow", "agentId": bad_id }),
        ] {
            let before: Vec<String> = app.webview_windows().into_keys().collect();
            let refused = open_secondary(&main, role.clone(), "Dure", None).expect_err(bad_id);
            assert_eq!(refused, "\"invalid_window_id\"", "{role}");
            assert!(opened_since(&app, &before).is_empty(), "{role}");
        }
    }
}

#[test]
fn secondary_window_configs_inherit_platform_chrome_and_apply_role_defaults() {
    let mut mac_config = Config::default();
    mac_config.app.windows = vec![WindowConfig {
        label: MAIN_WINDOW_LABEL.into(),
        title: "Dure".into(),
        width: 1480.0,
        height: 940.0,
        min_width: Some(900.0),
        min_height: Some(600.0),
        x: Some(10.0),
        y: Some(20.0),
        maximized: true,
        title_bar_style: TitleBarStyle::Overlay,
        hidden_title: true,
        transparent: true,
        accept_first_mouse: true,
        drag_drop_enabled: false,
        data_store_identifier: Some([7; 16]),
        data_directory: Some("store-dir".into()),
        ..Default::default()
    }];

    // Popout opens at 1200x820 (min 480x320) with main's chrome and storage,
    // without inheriting main's position or maximized state.
    let popout_spec = secondary_window_spec(SecondaryWindowRole::Popout {
        desktop_id: "desk-1".into(),
    })
    .unwrap();
    let popout = secondary_window_config(
        &mac_config,
        &popout_spec,
        "Desk 1".into(),
        SecondaryWindowOptions {
            focus: false,
            always_on_top: true,
            frame: None,
        },
    )
    .unwrap();
    assert_eq!(popout.label, "win-popout-desk-1");
    assert_eq!(popout.url, WebviewUrl::App("index.html?popout=desk-1".into()));
    assert_eq!((popout.width, popout.height), (1200.0, 820.0));
    assert_eq!((popout.min_width, popout.min_height), (Some(480.0), Some(320.0)));
    assert_eq!((popout.x, popout.y, popout.center, popout.maximized), (None, None, false, false));
    assert!(!popout.focus);
    assert!(popout.always_on_top);
    assert_eq!(popout.title_bar_style, TitleBarStyle::Overlay);
    assert!(popout.hidden_title);
    assert!(popout.transparent);
    assert!(popout.accept_first_mouse);
    assert!(!popout.drag_drop_enabled);
    assert_eq!(popout.data_store_identifier, Some([7; 16]));
    assert_eq!(popout.data_directory, Some("store-dir".into()));

    // Saved frame overrides size/place/maximized; non-finite values fall back.
    let placed = secondary_window_config(
        &mac_config,
        &popout_spec,
        "Desk 1".into(),
        SecondaryWindowOptions {
            focus: true,
            always_on_top: false,
            frame: Some(SecondaryWindowFrame {
                width: Some(900.0),
                height: Some(600.0),
                x: Some(300.0),
                y: Some(200.0),
                center: true,
                maximized: true,
            }),
        },
    )
    .unwrap();
    assert_eq!((placed.width, placed.height), (900.0, 600.0));
    assert_eq!((placed.x, placed.y, placed.center, placed.maximized), (Some(300.0), Some(200.0), false, true));

    // Where the window library would place a maximized window again, the
    // config keeps the frame and the maximizing is left for later.
    let mut later = placed.clone();
    assert!(maximize_once_open(&mut later, true));
    assert_eq!(later, WindowConfig { maximized: false, ..placed.clone() });
    assert!(!maximize_once_open(&mut later, true));
    let mut at_once = placed.clone();
    assert!(!maximize_once_open(&mut at_once, false));
    assert_eq!(at_once, placed);

    let sanitized = secondary_window_config(
        &mac_config,
        &popout_spec,
        "Desk 1".into(),
        SecondaryWindowOptions {
            focus: true,
            always_on_top: false,
            frame: Some(SecondaryWindowFrame {
                width: Some(-10.0),
                height: Some(f64::NAN),
                x: Some(f64::INFINITY),
                y: Some(100.0),
                center: false,
                maximized: false,
            }),
        },
    )
    .unwrap();
    assert_eq!((sanitized.width, sanitized.height), (1200.0, 820.0));
    assert_eq!((sanitized.x, sanitized.y), (None, None));

    // Source control keeps a standard visible title bar on macOS so traffic
    // lights do not overlap its header, while still inheriting glass & storage.
    let scm_spec = secondary_window_spec(SecondaryWindowRole::SourceControl).unwrap();
    let scm = secondary_window_config(
        &mac_config,
        &scm_spec,
        "Source Control".into(),
        SecondaryWindowOptions::default(),
    )
    .unwrap();
    assert_eq!(scm.label, "win-source-control");
    assert_eq!(scm.title_bar_style, TitleBarStyle::Visible);
    assert!(!scm.hidden_title);
    assert!(scm.drag_drop_enabled);
    assert!(scm.transparent);
    assert_eq!((scm.width, scm.height), (980.0, 720.0));
    assert_eq!((scm.min_width, scm.min_height), (Some(320.0), Some(400.0)));

    // Presentation centres by default, and uses exact coordinates when given.
    let pres_spec = secondary_window_spec(SecondaryWindowRole::Presentation).unwrap();
    let pres_default = secondary_window_config(
        &mac_config,
        &pres_spec,
        "shot.png".into(),
        SecondaryWindowOptions::default(),
    )
    .unwrap();
    assert_eq!(pres_default.label, PRESENTATION_WINDOW_LABEL);
    assert_eq!((pres_default.width, pres_default.height, pres_default.center), (1280.0, 860.0, true));
    assert_eq!((pres_default.min_width, pres_default.min_height), (Some(480.0), Some(360.0)));

    // Session window sanitizes control-char sourceWindow to main and drops invalid sourcePane.
    let session_spec = secondary_window_spec(SecondaryWindowRole::SessionWindow {
        agent_id: "agent-1".into(),
        source_window: Some("bad\nwindow".into()),
        source_pane: Some("bad\0pane".into()),
    })
    .unwrap();
    assert_eq!(
        session_spec.url,
        WebviewUrl::App("index.html?sessionWindow=agent-1&sourceWindow=main".into())
    );

    // On Linux and Windows, main is opaque without overlay chrome; secondary
    // windows match main instead of forcing macOS glass options.
    let mut opaque_config = Config::default();
    opaque_config.app.windows = vec![WindowConfig {
        label: MAIN_WINDOW_LABEL.into(),
        transparent: false,
        title_bar_style: TitleBarStyle::Visible,
        hidden_title: false,
        drag_drop_enabled: false,
        ..Default::default()
    }];
    let opaque_popout = secondary_window_config(
        &opaque_config,
        &popout_spec,
        "Desk 1".into(),
        SecondaryWindowOptions::default(),
    )
    .unwrap();
    assert!(!opaque_popout.transparent);
    assert_eq!(opaque_popout.title_bar_style, TitleBarStyle::Visible);
    assert!(!opaque_popout.hidden_title);
    assert!(opaque_popout.window_effects.is_none());
    assert_eq!(opaque_popout.data_store_identifier, None);
    assert_eq!(opaque_popout.data_directory, None);

    // Missing main window config fails closed instead of inventing storage/chrome.
    opaque_config.app.windows.clear();
    assert!(
        secondary_window_config(
            &opaque_config,
            &popout_spec,
            "Desk 1".into(),
            SecondaryWindowOptions::default(),
        )
        .is_err()
    );
}

#[test]
fn a_window_a_page_named_like_a_full_window_is_not_one() {
    let app = app();
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let refused = create_window(&main, "win-9-9").unwrap_err();
    assert!(refused.contains("not allowed"), "{refused}");
    // Defense in depth: even an unrecorded full-shaped window (e.g. opened by a
    // debug QA harness) is not admitted as a full window.
    let named = window(&app, "win-9-9");
    assert!(!app.state::<OpenedWindows>().admits("win-9-9"));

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
    for label in ["win-popout-desk-a", "win-session-agent-a", "win-1751234567890-0"] {
        let surviving = window(&app, label);
        let refused = create_window(&surviving, MAIN_WINDOW_LABEL).expect_err(label);
        assert!(refused.contains("not allowed"), "{label}: {refused}");
        assert!(app.get_webview_window(MAIN_WINDOW_LABEL).is_none(), "{label}");
    }
    // Defense in depth: even an unrecorded `main` is not admitted.
    let named = window(&app, MAIN_WINDOW_LABEL);
    assert!(!app.state::<OpenedWindows>().admits(MAIN_WINDOW_LABEL));
    assert_eq!(
        open_desktop(&named, "desk-a").unwrap_err(),
        "\"full_window_required\""
    );
}

#[test]
fn a_main_the_reopen_builds_is_main_and_one_a_page_made_is_not() {
    let admits = |app: &MockApp| app.state::<OpenedWindows>().admits(MAIN_WINDOW_LABEL);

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
    assert!(create_window(&popout, MAIN_WINDOW_LABEL).is_err());
    // Defense in depth: if an unrecorded `main` is already present, reopen
    // only reveals it and does not record it as a full window.
    window(&app, MAIN_WINDOW_LABEL);
    main_rebuilt_by(app.handle(), || {});
    assert!(!admits(&app));
}

#[test]
fn reopening_twice_rebuilds_and_records_main_once() {
    let app = test_support::app_without_windows(builder());
    let popout = window(&app, "win-popout-desk-a");
    super::reopen_main(app.handle());
    super::reopen_main(app.handle());
    assert!(app.state::<OpenedWindows>().admits(MAIN_WINDOW_LABEL));
    assert!(app.get_webview_window(MAIN_WINDOW_LABEL).is_some());
    assert!(app.get_webview_window(popout.label()).is_some());
    assert_eq!(app.webview_windows().len(), 2);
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
    assert!(app.state::<OpenedWindows>().admits(label));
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
    assert!(app.state::<OpenedWindows>().admits(&label));
    forget_destroyed(&full, &WindowEvent::Destroyed);
    assert!(!app.state::<OpenedWindows>().admits(&label));
    forget_destroyed(&main.as_ref().window(), &WindowEvent::Destroyed);
    assert!(!app.state::<OpenedWindows>().admits(MAIN_WINDOW_LABEL));
}

#[test]
fn a_minted_label_is_recorded_only_while_its_window_exists() {
    let app = app();
    let windows = app.state::<OpenedWindows>();
    let gone = windows.next_label();
    let open = windows.next_label();
    assert_ne!(gone, open);
    for label in [&gone, &open] {
        assert!(full_window_shape(label), "{label}");
        assert!(!windows.admits(label), "{label}");
    }
    assert_eq!(minted_label(1_751_234_567_890, 3), "win-1751234567890-3");

    // A window destroyed before Rust records it is already gone from the app.
    windows.record(app.handle(), &gone, OpenedWindowRole::Desktop);
    assert!(!windows.admits(&gone));
    window(&app, &open);
    windows.record(app.handle(), &open, OpenedWindowRole::Desktop);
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
        tauri::generate_handler![
            hub_host_act,
            hub_devices,
            open_desktop_window,
            open_secondary_window
        ],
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

    assert!(create_window(&main, "win-9-9").is_err());
    open_secondary(
        &main,
        json!({ "kind": "popout", "desktopId": "desk-a" }),
        "Desk A",
        None,
    )
    .unwrap();
    open_secondary(
        &main,
        json!({ "kind": "sessionWindow", "agentId": "agent-a" }),
        "Dure — Agent",
        None,
    )
    .unwrap();
    open_secondary(&main, json!({ "kind": "presentation" }), "shot.png", None).unwrap();
    let others = vec![
        window(&app, "win-9-9"),
        app.get_webview_window("win-popout-desk-a").unwrap(),
        app.get_webview_window("win-session-agent-a").unwrap(),
        app.get_webview_window(PRESENTATION_WINDOW_LABEL).unwrap(),
    ];
    for page in &others {
        let refused = invoke(page, "hub_host_act", json!({})).expect_err(page.label());
        assert!(refused.contains("full_window_required"), "{refused}");
        assert_eq!(invoke(page, "hub_devices", json!({})), Ok(()), "{}", page.label());
    }
}

#[test]
fn presentation_window_frame_sizes_to_monitor_work_area_and_falls_back() {
    let spec = secondary_window_spec(SecondaryWindowRole::Presentation).unwrap();

    // Covers 90% of a Retina work area, centred in logical points.
    assert_eq!(
        presentation_window_frame(
            Some(MonitorWorkArea {
                x: 0,
                y: 50,
                width: 3024,
                height: 1814,
                scale_factor: 2.0,
            }),
            spec.min_width,
            spec.min_height,
        ),
        Some(SecondaryWindowFrame {
            width: Some(1361.0),
            height: Some(816.0),
            x: Some(76.0),
            y: Some(71.0),
            center: false,
            maximized: false,
        })
    );

    // Centres on a secondary display offset from the primary one.
    assert_eq!(
        presentation_window_frame(
            Some(MonitorWorkArea {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1040,
                scale_factor: 1.0,
            }),
            spec.min_width,
            spec.min_height,
        ),
        Some(SecondaryWindowFrame {
            width: Some(1728.0),
            height: Some(936.0),
            x: Some(-1824.0),
            y: Some(52.0),
            center: false,
            maximized: false,
        })
    );

    // Never shrinks below the minimum on a small display unless the display is smaller.
    assert_eq!(
        presentation_window_frame(
            Some(MonitorWorkArea {
                x: 0,
                y: 0,
                width: 500,
                height: 380,
                scale_factor: 1.0,
            }),
            spec.min_width,
            spec.min_height,
        ),
        Some(SecondaryWindowFrame {
            width: Some(480.0),
            height: Some(360.0),
            x: Some(10.0),
            y: Some(10.0),
            center: false,
            maximized: false,
        })
    );
    assert_eq!(
        presentation_window_frame(
            Some(MonitorWorkArea {
                x: 0,
                y: 0,
                width: 400,
                height: 300,
                scale_factor: 1.0,
            }),
            spec.min_width,
            spec.min_height,
        ),
        Some(SecondaryWindowFrame {
            width: Some(400.0),
            height: Some(300.0),
            x: Some(0.0),
            y: Some(0.0),
            center: false,
            maximized: false,
        })
    );

    // Falls back to None (OS-centred 1280x860) without a usable display.
    for unusable in [
        None,
        Some(MonitorWorkArea {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 0.0,
        }),
        Some(MonitorWorkArea {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: f64::NAN,
        }),
        Some(MonitorWorkArea {
            x: 0,
            y: 0,
            width: 0,
            height: 1080,
            scale_factor: 1.0,
        }),
    ] {
        assert_eq!(
            presentation_window_frame(unusable, spec.min_width, spec.min_height),
            None
        );
    }
}

/// An agent's pane works the same wherever it is shown. A window without panes
/// — or an unrecorded window with a pane-window-like label — is refused.
#[test]
fn the_accounts_commands_answer_the_windows_that_hold_panes() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(for_listed_windows(
        tauri::generate_handler![ssh_copy_account, open_desktop_window, open_secondary_window],
    )));
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
    let before: Vec<String> = app.webview_windows().into_keys().collect();
    open_desktop(&main, "desk-a").unwrap();
    let torn_out = app
        .get_webview_window(&opened_since(&app, &before)[0])
        .unwrap();
    open_secondary(
        &main,
        json!({ "kind": "popout", "desktopId": "desk-a" }),
        "Desk A",
        None,
    )
    .unwrap();
    let popout = app.get_webview_window("win-popout-desk-a").unwrap();
    open_secondary(
        &main,
        json!({ "kind": "sessionWindow", "agentId": "agent-a" }),
        "Dure — Agent",
        None,
    )
    .unwrap();
    let session = app.get_webview_window("win-session-agent-a").unwrap();
    for page in [&main, &torn_out, &popout, &session] {
        assert_eq!(invoke(page, "ssh_copy_account", json!({})), Ok(()), "{}", page.label());
    }

    // Tracked non-pane secondary windows are refused.
    for (role, label) in [
        (json!({ "kind": "diff", "agentId": "agent-a" }), "win-diff-agent-a"),
        (json!({ "kind": "sourceControl" }), "win-source-control"),
        (json!({ "kind": "presentation" }), PRESENTATION_WINDOW_LABEL),
    ] {
        open_secondary(&main, role, "Secondary", None).unwrap();
        let page = app.get_webview_window(label).unwrap();
        let refused = invoke(&page, "ssh_copy_account", json!({})).expect_err(label);
        assert!(refused.contains("pane_window_required"), "{label}: {refused}");
    }

    // Unrecorded windows — even with win-popout-* or win-session-* labels — are refused.
    for label in [
        "win-popout-untracked",
        "win-session-untracked",
        "win-popout",
        "desktop-hmux-qa-run-a",
        "dure-design-browser",
    ] {
        let page = window(&app, label);
        let refused = invoke(&page, "ssh_copy_account", json!({})).expect_err(label);
        assert!(refused.contains("pane_window_required"), "{label}: {refused}");
        assert!(create_window(&page, "win-popout-desk-b").is_err(), "{label}");
    }

    // Leading a tracked pane window off the app's own page refuses it too.
    popout.navigate("https://example.com/".parse().unwrap()).unwrap();
    let led_away = invoke(&popout, "ssh_copy_account", json!({})).unwrap_err();
    assert!(led_away.contains("pane_window_required"), "{led_away}");

    // Destroying a tracked session window removes its pane-window access.
    forget_destroyed(&session.as_ref().window(), &WindowEvent::Destroyed);
    let destroyed = invoke(&session, "ssh_copy_account", json!({})).unwrap_err();
    assert!(destroyed.contains("pane_window_required"), "{destroyed}");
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
fn a_request_every_window_hears_goes_through_main_or_else_a_torn_out_window() {
    let windows = OpenedWindows::default();
    assert_eq!(windows.any_open(), None);
    // Secondary windows are tracked in the same table, but never chosen by any_open.
    windows
        .opened()
        .insert("win-popout-desk-a".to_owned(), OpenedWindowRole::Popout);
    windows
        .opened()
        .insert("win-session-agent-a".to_owned(), OpenedWindowRole::SessionWindow);
    windows
        .opened()
        .insert("win-diff-agent-a".to_owned(), OpenedWindowRole::Diff);
    windows
        .opened()
        .insert("win-source-control".to_owned(), OpenedWindowRole::SourceControl);
    windows
        .opened()
        .insert(PRESENTATION_WINDOW_LABEL.to_owned(), OpenedWindowRole::Presentation);
    assert_eq!(windows.any_open(), None);

    windows
        .opened()
        .insert("win-200-1".to_owned(), OpenedWindowRole::Desktop);
    windows
        .opened()
        .insert("win-100-0".to_owned(), OpenedWindowRole::Desktop);
    assert_eq!(windows.any_open().as_deref(), Some("win-100-0"));
    windows
        .opened()
        .insert(MAIN_WINDOW_LABEL.to_owned(), OpenedWindowRole::Main);
    assert_eq!(windows.any_open().as_deref(), Some(MAIN_WINDOW_LABEL));
    windows.forget(MAIN_WINDOW_LABEL);
    assert_eq!(windows.any_open().as_deref(), Some("win-100-0"));
    windows.forget("win-100-0");
    windows.forget("win-200-1");
    assert_eq!(windows.any_open(), None);
}
