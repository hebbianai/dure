use super::*;

/// The execution profile `dure run` without `--account` plans, or the message
/// of the refusal. The fixture provider never runs, so only the plan counts.
fn run_account(root: &Path, hmux: &Path, key: &str) -> Result<Value, String> {
    let output = command(
        root,
        hmux,
        &[
            "run",
            "hello",
            "--project",
            "fixture",
            "--provider",
            "codex",
            "--runtime",
            "terminal",
            "--idempotency-key",
            key,
            "--backend",
            "local",
            "--json",
        ],
    );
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
            "capabilities": ["agent.launch_account_v1"],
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
    assert_eq!(
        run_account(root, &hmux, "selected"),
        Ok(
            json!({ "kind": "credential_reference", "reference_id": "acc-work",
            "credential_generation": registered["profile"]["credentialGeneration"] })
        )
    );

    // The usage check recorded the login signed out.
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let usage = root.join("codex-usage-snapshots.json");
    write_owner_file(
        &usage,
        &serde_json::to_vec(&json!({ "schemaVersion": 1, "snapshots": [
            { "credentialId": "acc-work", "capturedAt": null, "attemptedAt": now_s,
                "error": "codex_usage_not_signed_in", "rateLimits": [] },
        ] }))
        .unwrap(),
    );
    let signed_out = run_account(root, &hmux, "signed-out").unwrap_err();
    assert!(
        signed_out.contains("codex-work, is signed out on backend local"),
        "{signed_out}"
    );
    fs::remove_file(&usage).unwrap();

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
