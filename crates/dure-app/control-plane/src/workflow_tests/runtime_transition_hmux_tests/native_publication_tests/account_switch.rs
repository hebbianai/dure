use super::*;

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn cli_account_switch_preserves_conversation_with_real_hmux() {
    for provider in ["claude", "codex"] {
        account_switch(provider).await;
    }
}

async fn account_switch(provider: &str) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let starts = root.path().join("provider-starts");
    let environment = root.path().join("provider-environment");
    let executable = root.path().join("codex-fixture");
    write_fixture_executable(
        &executable,
        format!(
            "#!/bin/sh\nprintf 'started\\n' >> '{}'\nprintf '%s\\n' \"$CODEX_HOME\" \"$CLAUDE_CONFIG_DIR\" \"$@\" > '{}'\nexec sleep 120\n",
            starts.display(),
            environment.display(),
        ),
    );
    state.agent_providers = if provider == "claude" {
        claude_with_settings(root.path(), &executable)
    } else {
        Arc::new(provider_extension::test_bundled_provider_registry(
            provider,
            executable.to_str().unwrap(),
            false,
        ))
    };
    // Claude's launch settings are read in the process's own home, which the
    // account's folder must then link to.
    let home = if provider == "claude" {
        PathBuf::from(std::env::var_os("HOME").unwrap())
    } else {
        root.path().to_path_buf()
    };
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_platform_home(
            root.path().to_path_buf(),
            Some(home.clone()),
            Arc::clone(&state.store),
        ),
    );
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let profile_name = format!("{provider}-work");
    let profile_dir = accounts.join(&profile_name);
    fs::create_dir(&profile_dir).unwrap();
    fs::set_permissions(&profile_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.into(),
                reference_id: "work".into(),
                profile_directory_name: profile_name,
            },
        )
        .await
        .unwrap();
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "project-1".into(),
        "Account switch fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    if provider == "claude" {
        trust_in_claude(&home, repository.path());
    } else {
        trust_in_codex(&home, repository.path());
    }
    let hmux = RealHmux::install(root, &mut state);
    if provider == "claude" {
        // The fixture only sleeps, and the Host types a brief after Claude's start.
        hmux.claude_reports_its_start();
    }
    make_fixture_mutation_authority(&mut state);
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let prompt = "account switch fixture";
    let preview = preview_agent_spawn(&state, &authority, &json!({
        "schemaVersion": 1, "idempotencyKey": "account-switch-run", "projectId": "project-1",
        "providerId": provider, "agentName": "account-worker", "worktree": {"kind": "project_root"},
        "providerConversationRef": CONVERSATION, "interactionPreference": "native_cli",
        "promptDigest": dure_app::AgentSpawnPromptDigestV1::sha256(prompt),
    })).await.unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let applied = apply_agent_spawn(
        &state,
        &authority,
        agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: 1,
            operation_id: planned.operation_id,
            plan_token: planned.plan.plan_token,
            expected_last_sequence: planned.last_sequence,
            prompt: Some(prompt.into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let agent_id = AgentIdV1::new(applied["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap();
    let source = current_session(&hmux, provider);
    wait_for_provider_starts(&starts, 1).await;
    // After its start report, the first in order, come its turn's.
    state_reporter::report_prompt_taken_up(&hmux, &source, 2, "turn-1");
    let state = publication_state(state);
    let _server = PublicationServer::start(Arc::clone(&state));
    let (ok, discovered) = run_cli(
        &state,
        &hmux.root,
        &[
            "recovery",
            "get",
            provider,
            "--backend",
            "fixture",
            "--json",
        ],
        None,
        None,
    )
    .await;
    assert!(ok, "{discovered}");
    assert_eq!(discovered["profiles"][0]["referenceId"], "work");
    assert_eq!(
        discovered["profiles"][0]["credentialGeneration"],
        profile.credential_generation
    );
    let args = [
        "runs",
        "switch-account",
        "account-worker",
        "--account",
        "work",
        "--backend",
        "fixture",
        "--json",
    ];
    let (ok, preview) = run_cli(&state, &hmux.root, &args, None, None).await;
    assert!(ok, "{preview}");
    assert_eq!(preview["accountSwitch"]["state"], "preview");
    assert_eq!(hmux.requests().len(), 1);
    let mut confirmed = args.to_vec();
    confirmed.push("--confirm-restart");
    // The source account's own records show a background shell this session
    // started; the refusal names it so the person sees what exiting stops.
    let recorded_background = provider == "claude";
    if recorded_background {
        record_background_shell(provider);
    }
    let (ok, busy) = run_cli(&state, &hmux.root, &confirmed, None, None).await;
    assert!(!ok, "{busy}");
    assert_eq!(
        busy["error"]["remoteCode"], "agent_runtime_source_busy",
        "{busy}"
    );
    assert_eq!(busy["error"]["reasonCode"], "agent_working", "{busy}");
    assert_eq!(busy["accountSwitch"]["state"], "refused", "{busy}");
    if recorded_background {
        let work = &busy["error"]["backgroundWork"];
        assert_eq!(work["items"][0]["id"], "shell-qa-1", "{busy}");
        assert_eq!(work["items"][0]["kind"], "shell", "{busy}");
        assert_eq!(
            work["items"][0]["label"], "Run the release checks",
            "{busy}"
        );
        assert_eq!(work["counts"]["shells"], 1, "{busy}");
        assert!(!busy.to_string().contains("sleep 600"), "{busy}");
    } else {
        assert!(busy["error"].get("backgroundWork").is_none(), "{busy}");
    }
    assert_eq!(hmux.requests().len(), 1);
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
    state_reporter::report_turn_ended(&hmux, &source, 3, "turn-1");
    // The run launched on the account defaults, then changed model and
    // effort in session. The provider saved that only to the source
    // account's settings and recorded it on the conversation's turns.
    let (model, effort) = record_in_session_settings(&home, provider);
    let (ok, switched) = run_cli(&state, &hmux.root, &confirmed, None, None).await;
    assert!(ok, "{switched}");
    assert_eq!(switched["accountSwitch"]["state"], "completed");
    let receipt = &switched["accountSwitch"]["result"]["receipt"];
    assert_eq!(receipt["providerConversationRef"], CONVERSATION);
    assert_eq!(receipt["providerId"], provider);
    assert_eq!(receipt["authority"]["interactionProfile"], "native_cli");
    assert_eq!(receipt["executionProfile"]["reference_id"], "work");
    assert_eq!(
        receipt["executionProfile"]["credential_generation"],
        profile.credential_generation
    );
    wait_for_provider_starts(&starts, 2).await;
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    let launched = fs::read_to_string(&environment).unwrap();
    assert!(
        launched.contains(profile_dir.to_str().unwrap()),
        "selected profile not passed to provider"
    );
    assert!(
        launched.contains(CONVERSATION),
        "conversation not passed to provider"
    );
    let arguments = launched.lines().skip(2).collect::<Vec<_>>();
    assert!(
        arguments.windows(2).any(|pair| pair == ["--model", model]),
        "in-session model not carried: {arguments:?}"
    );
    assert!(
        arguments.windows(2).any(|pair| pair == effort),
        "in-session effort not carried: {arguments:?}"
    );
    let retry: Vec<&str> = switched["accountSwitch"]["continuation"]["retry"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    // A new CLI process can replay the exact request after losing success.
    for _ in 0..2 {
        let (ok, replay) = run_cli(&state, &hmux.root, &retry, None, None).await;
        assert!(ok, "{replay}");
        assert_eq!(&replay["result"]["receipt"], receipt);
        assert_eq!(hmux.requests().len(), 2);
    }
    assert_eq!(
        inspect(&state, &agent_id).await["receipt"]["executionProfile"]["reference_id"],
        "work"
    );
    hmux.stop(&current_session(&hmux, provider));
}

fn current_session(hmux: &RealHmux, provider: &str) -> WorkflowSessionGenerationV1 {
    let request = hmux.requests().last().unwrap().clone();
    let session = hmux_client::LocalSessionCatalog::new(&hmux.discovery)
        .find(&hmux_client::SessionSelector::new(
            &request.session_id,
            Some(request.workspace_id),
        ))
        .unwrap();
    WorkflowSessionGenerationV1 {
        session_id: session.session_id,
        workspace_id: session.workspace_id,
        provider_id: ProviderIdV1::new(provider).unwrap(),
        runner_principal: session.runner_principal,
        runner_instance: session.runner_instance,
        channel_epoch: session.channel_epoch,
        host_instance_id: session.host_instance_id,
        terminal_epoch: session.terminal_epoch,
    }
}

/// Record a background shell, started now, in the source conversation under
/// the provider-default account's own history.
fn record_background_shell(provider: &str) {
    let provider_id = ProviderIdV1::new(provider).unwrap();
    let canonical =
        crate::provider_credential_profile::provider_state_directory(&provider_id, None).unwrap();
    let directory = canonical.join("projects/account-switch-fixture");
    fs::create_dir_all(&directory).unwrap();
    for ancestor in directory
        .ancestors()
        .take_while(|path| path.starts_with(&canonical))
    {
        fs::set_permissions(ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let at = |offset: i64| {
        chrono::DateTime::from_timestamp_millis(now + offset)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let lines = [
        json!({"type": "assistant", "sessionId": CONVERSATION, "timestamp": at(0),
            "message": {"id": "message-qa-1", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-qa-1", "name": "Bash",
                "input": {"command": "sleep 600", "description": "Run the release checks",
                    "run_in_background": true}}]}}),
        json!({"type": "user", "sessionId": CONVERSATION, "timestamp": at(10),
            "message": {"role": "user", "content": [{"type": "tool_result",
                "tool_use_id": "tool-qa-1", "content": "ok"}]},
            "toolUseResult": {"backgroundTaskId": "shell-qa-1", "stdout": "", "stderr": "",
                "interrupted": false}}),
    ];
    fs::write(
        directory.join(format!("{CONVERSATION}.jsonl")),
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
    )
    .unwrap();
}

/// Record a turn that ran after an in-session model and effort change in the
/// canonical history every account profile links. Returns the model and the
/// effort arguments a successor must launch with.
fn record_in_session_settings(
    home: &std::path::Path,
    provider: &str,
) -> (&'static str, [&'static str; 2]) {
    let (directory, file, lines, model, effort) = match provider {
        "claude" => (
            home.join(".claude/projects/account-switch-fixture"),
            format!("{CONVERSATION}.jsonl"),
            vec![json!({"type": "assistant", "sessionId": CONVERSATION,
                "requestedModel": "claude-sonnet-5-5", "effort": "low",
                "message": {"model": "claude-sonnet-5-5", "content": "ok"}})],
            "claude-sonnet-5-5",
            ["--effort", "low"],
        ),
        "codex" => (
            home.join(".codex/sessions/2026/10/30"),
            format!("rollout-2026-10-30T00-00-00-{CONVERSATION}.jsonl"),
            vec![
                json!({"type": "session_meta", "payload": {"id": CONVERSATION}}),
                json!({"type": "turn_context", "payload": {"model": "gpt-6-astra",
                    "effort": "low", "collaboration_mode": {"mode": "default"}}}),
            ],
            "gpt-6-astra",
            ["-c", "model_reasoning_effort=low"],
        ),
        _ => unreachable!("fixture provider"),
    };
    fs::create_dir_all(&directory).unwrap();
    let canonical = home.join(format!(".{provider}"));
    for ancestor in directory
        .ancestors()
        .take_while(|path| path.starts_with(&canonical))
    {
        fs::set_permissions(ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        directory.join(file),
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
    )
    .unwrap();
    (model, effort)
}
