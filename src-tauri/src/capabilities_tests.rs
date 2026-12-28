//! Only the app's own pages may call the app, in every window it opens.
//!
//! Tauri takes a page for the app's own when it comes from the built frontend,
//! from a scheme the app registers, or from the development server in a
//! development build. It refuses any other page unless a capability names its
//! address under `remote`. These tests fail once something here opens the app
//! to another page, or once Tauri stops refusing. They do not see a
//! configuration that is given to a single build on its command line.

use serde_json::{json, Value};
use tauri::Manager;

use crate::full_window::test_support::{self, invoke, invoke_from, window};

/// Every capability file of this build, whatever its name or format: the build
/// script collects them here.
const BUILT_CAPABILITIES: &str = include_str!(concat!(env!("OUT_DIR"), "/capabilities.json"));

/// An app command. Tauri has no list of them, so it refuses by the page alone.
#[tauri::command]
fn app_command() {}

#[test]
fn no_capability_file_names_a_page_outside_the_app() {
    let capabilities: serde_json::Map<String, Value> =
        serde_json::from_str(BUILT_CAPABILITIES).unwrap();
    assert!(capabilities.contains_key("default"), "{:?}", capabilities.keys());
    for (name, capability) in &capabilities {
        assert!(
            capability.get("remote").is_none_or(Value::is_null),
            "the capability {name:?} lets pages outside the app call it: {}",
            capability["remote"]
        );
    }
}

/// The quick message box runs the app's page on the parts of Tauri's core a
/// page with events needs, without the menus and the tray, and may take the
/// focus back for its own window after its file picker. No page holds a
/// system-wide shortcut: only the app's own commands do.
#[test]
fn the_quick_message_box_has_tauris_core_without_menus_and_no_page_holds_a_shortcut() {
    let capabilities: serde_json::Map<String, Value> =
        serde_json::from_str(BUILT_CAPABILITIES).unwrap();
    let quick = &capabilities["quick-message"];
    assert_eq!(
        quick["windows"],
        json!([crate::quick_message::QUICK_MESSAGE_LABEL])
    );
    assert_eq!(
        quick["permissions"],
        json!([
            "core:app:default",
            "core:event:default",
            "core:path:default",
            "core:webview:default",
            "core:window:default",
            "core:window:allow-set-focus"
        ])
    );
    for (name, capability) in &capabilities {
        let permissions = capability["permissions"].to_string();
        assert!(
            !permissions.contains("global-shortcut"),
            "the capability {name:?} lets a page hold a system-wide shortcut: {permissions}"
        );
    }
}

#[test]
fn no_configuration_opens_the_app_to_another_page() {
    let mut configurations = 0;
    for entry in std::fs::read_dir(env!("CARGO_MANIFEST_DIR")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.starts_with("tauri.") && name.ends_with(".json")) {
            continue;
        }
        let configuration: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            configuration.pointer("/app/security/capabilities"),
            None,
            "{name}: capabilities belong in their own files, where these tests read them"
        );
        if let Some(frontend) = configuration.pointer("/build/frontendDist") {
            assert!(
                frontend.as_str().is_some_and(|path| !path.contains("://")),
                "{name}: a site would be the app's own page: {frontend}"
            );
        }
        configurations += 1;
    }
    assert!(configurations > 0);
}

#[test]
fn no_code_opens_the_app_to_another_page() {
    let mut schemes = Vec::new();
    for (path, source) in test_support::sources() {
        if path.ends_with(file!().rsplit(['/', '\\']).next().unwrap()) {
            continue;
        }
        let name = path.display();
        assert!(!source.contains("add_capability"), "{name} adds a capability");
        for (at, _) in source.match_indices("generate_context!") {
            let arguments = &source[at + "generate_context!".len()..];
            assert!(
                arguments.starts_with("()") || arguments.starts_with("(test = true)"),
                "{name}: generate_context! may name capability files these tests do not read"
            );
        }
        let registrations = source.matches("uri_scheme_protocol(").count();
        schemes.extend(std::iter::repeat_n(name.to_string(), registrations));
    }
    // It serves one video or PDF, never a page (`presented_media.rs`).
    assert_eq!(
        schemes,
        ["presented_media.rs"],
        "Tauri takes a page from a registered scheme for the app's own"
    );
}

#[test]
fn no_capability_grants_js_window_creation_and_qa_plugin_is_debug_only() {
    let capabilities: serde_json::Map<String, Value> =
        serde_json::from_str(BUILT_CAPABILITIES).unwrap();
    assert!(!capabilities.contains_key("window-creation"));
    for (name, capability) in &capabilities {
        let permissions = capability["permissions"].to_string();
        for forbidden in [
            "create-webview-window",
            "create-webview",
            "core:window:allow-create",
        ] {
            assert!(
                !permissions.contains(forbidden),
                "the capability {name:?} grants JS window creation ({forbidden}): {permissions}"
            );
        }
    }
    let lib = include_str!("lib.rs");
    assert!(
        lib.contains("#[cfg(debug_assertions)]\nmod qa;"),
        "qa module must stay debug-only"
    );
    assert!(
        lib.contains(
            "#[cfg(debug_assertions)]\n    let builder = builder\n        .manage(qa::WindowFocusQa::default())\n        .plugin(qa::plugin());"
        ),
        "qa plugin must stay debug-only"
    );
}

#[test]
fn a_page_outside_the_app_calls_nothing_from_any_window() {
    let app = test_support::app(
        tauri::test::mock_builder().invoke_handler(tauri::generate_handler![app_command]),
    );
    let mut pages = vec![app.get_webview_window("main").unwrap()];
    for label in [
        crate::design_mode::DESIGN_MODE_WINDOW_LABEL,
        "win-1751234567890-0",
        "win-popout-desk-a",
        "win-session-agent-a",
        "win-diff-agent-a",
        "win-presentation",
        "desktop-hmux-qa-run-a",
        crate::quick_message::QUICK_MESSAGE_LABEL,
    ] {
        pages.push(window(&app, label));
    }
    for page in &pages {
        let label = page.label();
        assert_eq!(invoke(page, "app_command", json!({})), Ok(()), "{label}");
        for url in [
            "https://example.com/",
            "http://localhost:3000/",
            "http://127.0.0.1:8080/",
            "https://tauri.localhost.example.com/",
            "file:///tmp/page.html",
            "about:srcdoc",
        ] {
            for command in [
                "app_command",
                "plugin:team|workspaces",
                "plugin:webview|create_webview_window",
                "plugin:clipboard-manager|read_text",
                "plugin:event|listen",
            ] {
                let refused = invoke_from(page, url, command, json!({}))
                    .expect_err(&format!("{command} from {url} in {label}"));
                assert!(refused.contains("not allowed"), "{command}: {refused}");
            }
        }
    }
}

/// A server key's card is answered from the main window's own page only. No
/// page from elsewhere reaches the answer, in any window, and the app's own
/// page in another window is refused by the command itself (#1787).
#[test]
fn only_the_main_windows_own_page_answers_a_key_card() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(tauri::generate_handler![
        crate::ssh::trust::ssh_host_key_answer,
        crate::ssh::accepted::asks::ssh_host_key_ask_again,
    ]));
    let main = app.get_webview_window("main").unwrap();
    let pages = [
        main.clone(),
        window(&app, crate::design_mode::DESIGN_MODE_WINDOW_LABEL),
        window(&app, "win-popout-desk-a"),
    ];
    let fingerprint = format!("SHA256:{}", "k".repeat(43));
    let question = json!({ "host": "db.example", "port": 22, "user": "dev", "auth": "auto", "hostId": "host-1" });
    let answer = json!({ "question": question, "fingerprint": fingerprint, "accept": true });
    let ask_again = json!({ "hostId": "host-1", "name": "db.example", "fingerprint": fingerprint });
    for page in &pages {
        let label = page.label();
        for url in [
            "https://example.com/",
            "http://localhost:3000/",
            "https://tauri.localhost.example.com/",
            "file:///tmp/page.html",
            "about:srcdoc",
        ] {
            for (command, body) in [("ssh_host_key_answer", &answer), ("ssh_host_key_ask_again", &ask_again)] {
                let refused = invoke_from(page, url, command, body.clone())
                    .expect_err(&format!("{command} from {url} in {label}"));
                assert!(refused.contains("not allowed"), "{command} from {url} in {label}: {refused}");
            }
        }
    }
    // The app's own page in another window: the command refuses it before it
    // reads anything.
    let refused = invoke(&pages[2], "ssh_host_key_answer", answer.clone()).unwrap_err();
    assert!(refused.contains("ssh_host_key_answer_refused"), "{refused}");
    // In main, the call reaches the command, which checks what it is given.
    let invalid = json!({ "question": question, "fingerprint": "MD5:00", "accept": true });
    let reached = invoke(&main, "ssh_host_key_answer", invalid).unwrap_err();
    assert!(reached.contains("ssh_host_key_answer_invalid"), "{reached}");
}

/// A folder is trusted, and that taken back, from the main window's own page
/// only: no page from elsewhere reaches either command in any window, and the
/// app's own page in another window is refused by the command itself (#3460).
/// So are the names a phone's question is shown with.
#[test]
fn only_the_main_windows_own_page_answers_for_the_person() {
    let app = test_support::app(tauri::test::mock_builder().invoke_handler(tauri::generate_handler![
        crate::cloud_push::cloud_push_allow,
        crate::cloud_push::cloud_push_take_back,
        crate::cloud_use::cloud_use_allow,
        crate::cloud_use::cloud_use_decline,
        crate::cloud_use::cloud_use_take_back,
        crate::folder_trust::shared_project_answer,
        crate::folder_trust::folder_trust_give,
        crate::folder_trust::folder_trust_take_back,
        crate::hub::phone_answers::hub_phone_answers,
        crate::hub::phone_answers::hub_host_phone_answers,
        crate::hub::server_ids::hub_server_id_confirm,
        crate::folder_trust::phone::folder_question_names,
        crate::folder_trust::server::server_folder_trust_give,
        crate::folder_trust::server::server_projects_trust,
        crate::folder_trust::server::server_folder_trust_take_back,
    ]));
    let main = app.get_webview_window("main").unwrap();
    let pages = [
        main.clone(),
        window(&app, crate::design_mode::DESIGN_MODE_WINDOW_LABEL),
        window(&app, "win-popout-desk-a"),
    ];
    // No agent waits for the one, and the other names a provider whose record
    // Dure doesn't write, so nothing is written even where a call gets through.
    let question = json!({ "folder": "/nowhere", "provider": "none", "account": null });
    let grant = json!({ "folder": "/nowhere", "provider": "none", "account": null, "answeredOn": "window", "atMs": 1 });
    let calls = [
        ("cloud_push_allow", json!({ "repository": "none", "seenBy": "public" }), "that is no GitHub repository"),
        ("cloud_push_take_back", json!({ "repository": "none" }), "that is no GitHub repository"),
        ("cloud_use_allow", json!({ "repository": "none", "clouds": ["codex"] }), "that is no GitHub repository"),
        ("cloud_use_decline", json!({ "repository": "none", "clouds": ["codex"] }), "that is no GitHub repository"),
        ("cloud_use_take_back", json!({ "repository": "none" }), "that is no GitHub repository"),
        (
            "shared_project_answer",
            json!({ "folder": "/nowhere", "identity": "none", "allow": true }),
            "no matching project refusal",
        ),
        ("folder_trust_give", json!({ "question": question }), "this app has no backend"),
        ("folder_trust_take_back", json!({ "grant": grant }), "keeps no folder trust"),
        ("hub_phone_answers", json!({ "deviceId": "device_none", "allow": true }), "no longer paired"),
        ("hub_host_phone_answers", json!({ "profileId": "none", "deviceId": "device_none", "allow": true, "replace": false }), "this app has no backend"),
        ("server_folder_trust_give", json!({ "profileId": "none", "operationId": "start", "question": question, "replace": false }), "this app has no backend"),
        ("server_projects_trust", json!({ "profileId": "none", "folders": ["/nowhere"], "replace": false }), "this app has no backend"),
        ("server_folder_trust_take_back", json!({ "profileId": "none", "grant": grant, "replace": false }), "this app has no backend"),
        ("hub_server_id_confirm", json!({ "profileId": "none", "said": { "account": "none", "ids": {} } }), "reports another ID by now"),
        ("folder_question_names", json!({ "names": vec![json!({ "operationId": "start" }); 65] }), "at most 64"),
    ];
    for (command, body, reaches) in &calls {
        for page in &pages {
            let label = page.label();
            for url in ["https://example.com/", "http://localhost:3000/", "file:///tmp/page.html", "about:srcdoc"] {
                let refused = invoke_from(page, url, command, body.clone())
                    .expect_err(&format!("{command} from {url} in {label}"));
                assert!(refused.contains("not allowed"), "{command} from {url} in {label}: {refused}");
            }
        }
        let refused = invoke(&pages[2], command, body.clone()).unwrap_err();
        assert!(refused.contains(&format!("{command}_refused: only the main window")), "{refused}");
        let reached = invoke(&main, command, body.clone()).unwrap_err();
        assert!(reached.contains(reaches), "{reached}");
    }
}

/// Only the main window's own page says how the Hosts whose keys wait on the
/// person are reached, for their phones. No page from elsewhere reaches the
/// command in any window, and the app's own page in another window is refused
/// by the command itself (#1787).
#[test]
fn only_the_main_windows_own_page_describes_the_hosts_for_the_phones() {
    let app = test_support::app(
        tauri::test::mock_builder().invoke_handler(tauri::generate_handler![crate::ssh::phone::ssh_host_key_ask_hosts]),
    );
    let main = app.get_webview_window("main").unwrap();
    let pages = [
        main.clone(),
        window(&app, crate::design_mode::DESIGN_MODE_WINDOW_LABEL),
        window(&app, "win-popout-desk-a"),
        window(&app, "win-session-agent-a"),
    ];
    let question = json!({ "host": "db.example", "port": 22, "user": "dev", "auth": "auto", "hostId": "host-1" });
    let hosts = json!({ "hosts": [{ "question": question, "label": "Build box" }] });
    for page in &pages {
        let label = page.label();
        for url in [
            "https://example.com/",
            "http://localhost:3000/",
            "https://tauri.localhost.example.com/",
            "file:///tmp/page.html",
            "about:srcdoc",
        ] {
            let refused = invoke_from(page, url, "ssh_host_key_ask_hosts", hosts.clone())
                .expect_err(&format!("from {url} in {label}"));
            assert!(refused.contains("not allowed"), "from {url} in {label}: {refused}");
        }
    }
    // The app's own page in any other window: the command refuses it before it
    // keeps anything.
    for page in &pages[1..] {
        let refused = invoke(page, "ssh_host_key_ask_hosts", hosts.clone()).unwrap_err();
        assert!(refused.contains("ssh_host_key_ask_hosts_refused"), "{}: {refused}", page.label());
    }
    // In main, the call reaches the command, which checks what it is given.
    let without_id = json!({ "hosts": [{ "question": { "host": "db.example", "port": 22, "user": "dev", "auth": "auto" }, "label": "Build box" }] });
    let reached = invoke(&main, "ssh_host_key_ask_hosts", without_id).unwrap_err();
    assert!(reached.contains("ssh_host_key_ask_hosts_invalid"), "{reached}");
}

/// No window shows a second page beside the app's own, such as another site
/// in a pane of the main window: the window-label checks of commands like
/// the key card's answer rely on one page per window. Tauri's API for it
/// is behind its `unstable` feature.
#[test]
fn no_window_holds_a_page_beside_the_apps_own() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    assert!(!manifest.contains("\"unstable\""), "Cargo.toml turns on a feature named unstable");
    for (path, source) in test_support::sources() {
        if path.ends_with(file!().rsplit(['/', '\\']).next().unwrap()) {
            continue;
        }
        assert!(!source.contains(".add_child("), "{} adds a webview to a window", path.display());
    }
}
