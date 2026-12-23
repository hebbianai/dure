use super::*;

/// `dure run` without `--account` or `--runtime`, as a shell outside Dure
/// runs it.
fn run_command(root: &Path, hmux: &Path, key: &str) -> Command {
    cli_command(
        root,
        hmux,
        &[
            "run",
            "hello",
            "--project",
            "fixture",
            "--provider",
            "codex",
            "--no-parent",
            "--idempotency-key",
            key,
            "--backend",
            "local",
            "--json",
        ],
    )
}

fn run_account(root: &Path, hmux: &Path, key: &str) -> Result<Value, String> {
    planned_account(&mut run_command(root, hmux, key))
}

/// The execution profile a Run plans, or the message of its refusal. The
/// fixture provider never runs, so only the plan counts.
fn planned_account(run: &mut Command) -> Result<Value, String> {
    let output = run.output().unwrap();
    if let Ok(report) = serde_json::from_slice::<Value>(&output.stdout) {
        let profile = &report["receipt"]["plan"]["request"]["executionProfile"];
        assert!(profile.is_object(), "no plan in {report}");
        return Ok(profile.clone());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let refusal = stderr
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .unwrap_or_else(|| panic!("no refusal in {stderr}"));
    assert_eq!(
        refusal["error"]["code"], "agent_launch_account_unavailable",
        "{refusal}"
    );
    Err(refusal["error"]["message"].as_str().unwrap().into())
}

/// #1376: with the app closed, a Run that names no account starts on the one
/// the app last published, on the default login when it selected none, and is
/// refused by name when that account can no longer be used.
#[test]
fn a_run_uses_the_account_the_closed_app_last_selected() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-selected-account-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let hmux = write_session_query_fixture(root);
    let project = project_catalog_fixture_repository(root);
    assert!(
        output_with_recovery(&mut cli_command(
            root,
            &hmux,
            &["profiles", "list", "--json"],
        ))
        .status
        .success()
    );
    assert!(
        register_project_cli(root, &hmux, "fixture", "Fixture", project.to_str())
            .status
            .success()
    );
    let descriptor = read_descriptor(root);

    // A quit app leaves its descriptor behind, with nothing on its port.
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    write_owner_file(
        &root.join("server.json"),
        &serde_json::to_vec(&json!({
            "port": closed_port,
            "token": "closed-app",
            "channel": "stable",
            "capabilities": ["agent.launch_account_v1", "agent.launch_preference_v1",
                "agent.run_background_v1"],
        }))
        .unwrap(),
    );
    let provider_default = json!({ "kind": "provider_default" });
    assert_eq!(
        run_account(root, &hmux, "never-published"),
        Ok(provider_default.clone())
    );

    // What the app sends when an account is selected in it.
    let accounts = root.join("accounts");
    let directory = accounts.join("codex-work");
    for path in [&accounts, &directory] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let request = |operation: &str, body: Value| {
        let response = backend_request(
            root,
            &descriptor,
            operation,
            &["provider_credential_profile.register"],
            body,
        );
        assert_eq!(response["result"]["schemaVersion"], 1, "{response}");
        response["result"].clone()
    };
    let select = |accounts: Value| {
        request(
            "provider_credential_profile.select",
            json!({ "schemaVersion": 1, "appChannel": "stable", "accounts": accounts }),
        )
    };
    let registered = request(
        "provider_credential_profile.register",
        json!({ "schemaVersion": 1, "providerId": "codex", "referenceId": "acc-work",
            "profileDirectoryName": "codex-work" }),
    );
    select(json!({ "codex": "acc-work" }));
    let work = json!({ "kind": "credential_reference", "reference_id": "acc-work",
        "credential_generation": registered["profile"]["credentialGeneration"] });
    assert_eq!(run_account(root, &hmux, "selected"), Ok(work.clone()));

    // An agent in a pane the app left running asks it for more: where to
    // show the Run, and whether as a chat or a terminal.
    write_owner_file(
        &root.join("agents.json"),
        &serde_json::to_vec(&json!({ "version": 3, "updatedAt": 1, "agents": [], "projects": [],
            "clientPresentation": { "schemaVersion": 2, "complete": true,
                "spaces": [{ "id": "space", "name": "Space", "kind": "desktop", "windowLabel": "main",
                    "panes": [{ "id": "agent:caller", "type": "agent", "component": "agent",
                        "agentId": "caller", "binding": { "schemaVersion": 1,
                            "runtime": "hmux_managed_v1", "source": "local", "hostId": "local",
                            "workspaceId": "caller-workspace", "sessionId": "caller-session" } }] }],
                "limits": { "maxSpaces": 64, "maxPanesPerSpace": 128, "maxTotalPanes": 512 },
                "truncation": { "spaces": false, "panes": false, "omittedSpaceCount": 0,
                    "omittedPaneCount": 0 } } }))
        .unwrap(),
    );
    assert_eq!(
        planned_account(
            run_command(root, &hmux, "from-a-pane")
                .env("HMUX_SESSION_ID", "caller-session")
                .env("HMUX_WORKSPACE_ID", "caller-workspace")
        ),
        Ok(work.clone())
    );

    // The usage check recorded the login signed out. A backend that checks
    // Codex itself (a Linux build) already writes this file, so the reading
    // joins it, and stays: that backend's own check of acc-work, at its next
    // catalog read, finds it signed out too until `auth.json` is written. It
    // reads acc-work at all only once the person's own `.codex` is there,
    // which the launch on acc-work made.
    assert!(root.join(".codex").is_dir());
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let usage = root.join("codex-usage-snapshots.json");
    let mut snapshots = fs::read(&usage)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|cache| cache["snapshots"].as_array().cloned())
        .unwrap_or_default();
    snapshots.retain(|snapshot| snapshot["credentialId"] != "acc-work");
    snapshots.push(json!({ "credentialId": "acc-work", "capturedAt": null,
        "attemptedAt": now_s, "error": "codex_usage_not_signed_in", "rateLimits": [] }));
    let written = root.join("codex-usage-snapshots.json.written");
    write_owner_file(
        &written,
        &serde_json::to_vec(&json!({ "schemaVersion": 1, "snapshots": snapshots })).unwrap(),
    );
    fs::rename(&written, &usage).unwrap();
    let signed_out = run_account(root, &hmux, "signed-out").unwrap_err();
    assert!(
        signed_out.contains("codex-work, is signed out on backend local"),
        "{signed_out}"
    );
    assert!(
        signed_out.contains("start on it with --account acc-work"),
        "{signed_out}"
    );
    // Signing in again is enough, before any app checks the login.
    write_owner_file(&directory.join("auth.json"), b"{}\n");
    assert_eq!(run_account(root, &hmux, "signed-in-again"), Ok(work));

    fs::remove_dir_all(&directory).unwrap();
    let removed = run_account(root, &hmux, "removed").unwrap_err();
    assert!(
        removed.contains("acc-work, has no usable profile directory on backend local"),
        "{removed}"
    );
    assert!(removed.contains("--account default"), "{removed}");

    // Selecting the default login in the app clears the record.
    select(json!({}));
    assert_eq!(
        run_account(root, &hmux, "default-selected"),
        Ok(provider_default)
    );
    stop_owned_service(root, &descriptor);
}
