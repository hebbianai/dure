//! The app's own Refresh and Resume command, driven as the screen does.

use serde_json::{json, Value};

use crate::disposable_launch_home;

#[test]
fn refresh_carries_the_backends_answers() {
    disposable_launch_home::run("conversation_account::launch_tests::refresh_command_process");
}

#[test]
#[ignore = "child process entry point for the Refresh command test"]
fn refresh_command_process() {
    let home = disposable_launch_home::home();
    crate::managed_hooks::publish_claude_settings_for_test(&home.join(".dure")).unwrap();
    let project = home.join("project");
    std::fs::create_dir(&project).unwrap();
    let app = tauri::test::mock_builder()
        .manage(crate::AppState::default())
        .invoke_handler(tauri::generate_handler![
            crate::hmux_managed_create_advance_v1
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "refresh", Default::default())
        .build()
        .unwrap();
    // The disposable home has no Hmux runtime, so the command stops after it
    // has composed the launch.
    let refresh = |launch: &str, moved: bool, features: &[&str]| {
        // The screen sends the key of the create a Refresh replaces.
        let launch_id = crate::launch_answers::managed_create_launch_id(launch, true);
        super::remember(
            &launch_id,
            super::Moved {
                account: moved,
                ..Default::default()
            },
        );
        crate::launch_features::remember(
            &launch_id,
            features
                .iter()
                .map(|name| dure_app::ProviderLaunchFeatureIdV1::new(*name).unwrap())
                .collect(),
        );
        let refused = tauri::test::get_ipc_response(
            &window,
            tauri::webview::InvokeRequest {
                cmd: "hmux_managed_create_advance_v1".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(json!({ "request": {
                    "replaceCurrent": true,
                    "idempotencyKey": launch,
                    "sessionId": "refresh-session",
                    "workspaceId": "refresh-workspace",
                    "providerId": "claude",
                    "conversationId": "conversation-1",
                    "permissionMode": "default",
                    "credentialId": null,
                    "credentialDirectory": null,
                    "credentialGeneration": null,
                    "cwd": project,
                    "command": "claude --resume conversation-1",
                    "rows": 24,
                    "columns": 80,
                    "terminalEnv": null,
                    "terminalDefaultColors": hmux_client::TerminalDefaultColors::default(),
                } })),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .expect_err("the disposable home has no Hmux runtime");
        assert!(
            refused
                .to_string()
                .contains(disposable_launch_home::NO_RUNTIME),
            "{refused}"
        );
        let mut environments = disposable_launch_home::composed_claude_environments(&home);
        environments.sort_by_key(Value::to_string);
        environments
    };
    assert_eq!(refresh("refresh-own", false, &[]), Vec::<Value>::new());
    let moved = json!({ "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1" });
    assert_eq!(
        refresh("refresh-moved", true, &[]),
        std::slice::from_ref(&moved)
    );
    assert_eq!(
        refresh("refresh-code-mode", false, &["experimental_code_mode"]),
        [moved, json!({ "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1" })],
        "Code Mode turned on in Settings joins the launch's settings"
    );
}
