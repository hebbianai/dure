//! Real Host progress through the shared observer and both CLI list adapters.

use super::*;

#[test]
#[ignore = "run pnpm test:hmux-rehost-cli progress with the isolated guardian and prepared CLI"]
fn list_and_inspect_preserve_the_same_host_progress() {
    let root = std::path::PathBuf::from(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").unwrap());
    let state = tempfile::tempdir_in(root).unwrap();
    let discovery = state.path().join("discovery");
    let hmux = std::env::var_os("DURE_QA_HMUX_BIN").unwrap();
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery)
        .create(rehostable_create_request(
            state.path(),
            &state.path().join("conversation"),
            "progress-list",
        ))
        .unwrap();
    let descriptor = created.session().descriptor().clone();
    let report = AgentStateReport {
        approval_request: None,
        question_request: None,
        progress: Some(hmux_client::AgentProgressReport {
            source_id: "native-progress-fixture".into(),
            sequence: 1,
            phase: hmux_client::AgentProgressPhase::Thinking,
            turn_id: Some("turn-1".into()),
            message_turns: vec![],
        }),
        identity_only: false,
        activity: hmux_client::AgentRuntimeActivity::Working,
        attention: hmux_client::AgentRuntimeAttention::None,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compacting: None,
        compaction_pending: false,
    };
    let reporter = ManagedAgentStateReporter::new(
        env!("CARGO_BIN_EXE_hmux-runtime"),
        state.path(),
        ReportWait::Patient,
    )
    .with_discovery_root(&discovery);
    assert_eq!(
        reporter
            .report_agent_state(
                ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id)
                    .unwrap(),
                report,
            )
            .unwrap(),
        AgentStateReportOutcome::Applied,
    );

    let native = |args: &[&str]| {
        let output = Command::new(&hmux)
            .arg("--discovery-root")
            .arg(&discovery)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let show = native(&[
        "session",
        "show",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
    ]);
    assert_eq!(
        show["agentRuntimeState"]["progress"]["report"]["phase"],
        "thinking"
    );
    let expected = &show["agentRuntimeState"]["progress"];
    // sessions.list on local and SSH backends invokes this same bounded native
    // list, with one shared observer budget instead of per-session show calls.
    let query = serde_json::json!({ "schemaVersion": 1, "maxItems": 128,
        "maxOutputBytes": 983040, "prioritized": [] })
    .to_string();
    let list = native(&[
        "session",
        "list",
        "--catalog-query-json",
        &query,
        "--probe-budget-ms",
        "1000",
    ]);
    assert_eq!(
        &list["sessions"][0]["agentRuntimeState"]["progress"],
        expected
    );
    let targets = serde_json::json!([{
        "sessionId": descriptor.session_id, "workspaceId": descriptor.workspace_id,
    }])
    .to_string();
    let batch = native(&[
        "session",
        "probe-batch",
        "--targets-json",
        &targets,
        "--include-runtime-state",
    ]);
    assert_eq!(
        &batch["results"][0]["agentRuntimeState"]["progress"],
        expected
    );
    assert_eq!(
        batch["results"][0]["terminalEpoch"],
        descriptor.terminal_epoch
    );
    assert_eq!(batch["results"][0]["outputSequence"], show["output_seq"]);
    let legacy = native(&["session", "probe-batch", "--targets-json", &targets]);
    assert!(legacy["results"][0].get("agentRuntimeState").is_none());
    let skipped = native(&[
        "session",
        "probe-batch",
        "--targets-json",
        &targets,
        "--include-runtime-state",
        "--probe-budget-ms",
        "0",
    ]);
    assert_eq!(skipped["results"][0]["liveness"], "unknown");
    assert!(skipped["results"][0].get("agentRuntimeState").is_none());

    let dure = |args: &[&str]| {
        let output = Command::new("node")
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../cli/dure.mjs"))
            .args(args)
            .env("DURE_HOME", state.path().join("dure"))
            .env("DURE_APP_CHANNEL", "stable")
            .env("DURE_HMUX_BIN", &hmux)
            .env(hmux_client::DISCOVERY_ROOT_ENV, &discovery)
            .env_remove("DURE_BACKEND_PROFILE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let list: serde_json::Value = serde_json::from_str(&dure(&["ls", "--json"])).unwrap();
    let show: serde_json::Value = serde_json::from_str(&dure(&[
        "inspect",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        &list["sessions"][0]["runtime"]["agentRuntimeState"]["progress"],
        expected
    );
    assert_eq!(
        list["sessions"][0]["runtime"]["agentRuntimeState"],
        show["session"]["runtime"]["agentRuntimeState"]
    );
    assert!(dure(&["ls"]).contains("thinking"));

    ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), state.path())
        .with_discovery_root(&discovery)
        .stop(exact_managed_stop_request(
            "stop-progress-list",
            &descriptor,
        ))
        .unwrap();
}

#[test]
#[ignore = "run pnpm test:hmux-rehost-cli idle with the isolated guardian and prepared CLI"]
fn list_and_inspect_report_how_long_a_quiet_agent_has_been_idle() {
    let root = std::path::PathBuf::from(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").unwrap());
    let state = tempfile::tempdir_in(root).unwrap();
    let discovery = state.path().join("discovery");
    let hmux = std::env::var_os("DURE_QA_HMUX_BIN").unwrap();
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery)
        .create(rehostable_create_request(
            state.path(),
            &state.path().join("conversation"),
            "idle-list",
        ))
        .unwrap();
    let descriptor = created.session().descriptor().clone();
    let reporter = ManagedAgentStateReporter::new(
        env!("CARGO_BIN_EXE_hmux-runtime"),
        state.path(),
        ReportWait::Patient,
    )
    .with_discovery_root(&discovery);
    assert!(matches!(
        reporter
            .report_agent_state(
                ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id)
                    .unwrap(),
                AgentStateReport {
                    approval_request: None,
                    question_request: None,
                    progress: None,
                    identity_only: false,
                    activity: hmux_client::AgentRuntimeActivity::Waiting,
                    attention: hmux_client::AgentRuntimeAttention::None,
                    turn_completed: false,
                    turn_completion_id: None,
                    causality: None,
                    working_ttl_ms: None,
                    conversation_identity: None,
                    expected_observation: None,
                    background_work: false,
                    scheduled_only: false,
                    startup_gate: None,
                    turn_failure: None,
                    resolved_startup_gate: None,
                    compacting: None,
                    compaction_pending: false,
                },
            )
            .unwrap(),
        AgentStateReportOutcome::Applied | AgentStateReportOutcome::NoOp
    ));
    // Long enough that the text column shows a duration, not a fresh zero.
    std::thread::sleep(std::time::Duration::from_millis(1_100));

    let native = |args: &[&str]| {
        let output = Command::new(&hmux)
            .arg("--discovery-root")
            .arg(&discovery)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let age = |value: &serde_json::Value| -> u64 {
        value
            .as_str()
            .unwrap_or_else(|| panic!("semantic idle age must be a decimal string: {value}"))
            .parse()
            .unwrap()
    };
    let show = native(&[
        "session",
        "show",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
    ]);
    assert_eq!(show["agentRuntimeState"]["activity"], "waiting");
    assert!(age(&show["semanticIdleMs"]) >= 1_000, "{show}");

    let targets = serde_json::json!([{
        "sessionId": descriptor.session_id, "workspaceId": descriptor.workspace_id,
    }])
    .to_string();
    let batch = native(&[
        "session",
        "probe-batch",
        "--targets-json",
        &targets,
        "--include-runtime-state",
        "--include-semantic-idle",
    ]);
    assert!(
        age(&batch["results"][0]["semanticIdleMs"]) >= 1_000,
        "{batch}"
    );
    // Readers that requested only the runtime state refuse unrequested keys.
    let runtime_only = native(&[
        "session",
        "probe-batch",
        "--targets-json",
        &targets,
        "--include-runtime-state",
    ]);
    assert!(
        runtime_only["results"][0].get("semanticIdleMs").is_none(),
        "{runtime_only}"
    );

    let dure = |args: &[&str]| {
        let output = Command::new("node")
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../cli/dure.mjs"))
            .args(args)
            .env("DURE_HOME", state.path().join("dure"))
            .env("DURE_APP_CHANNEL", "stable")
            .env("DURE_HMUX_BIN", &hmux)
            .env(hmux_client::DISCOVERY_ROOT_ENV, &discovery)
            .env_remove("DURE_BACKEND_PROFILE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let list: serde_json::Value = serde_json::from_str(&dure(&["ls", "--json"])).unwrap();
    let show: serde_json::Value = serde_json::from_str(&dure(&[
        "inspect",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
        "--json",
    ]))
    .unwrap();
    for session in [&list["sessions"][0], &show["session"]] {
        let idle = age(&session["runtime"]["semanticIdleMs"]);
        assert!(idle >= 1_000, "{session}");
        assert_eq!(session["fieldSources"]["idleSinceMs"], "hmux_host");
        assert_eq!(
            session["idleSinceMs"].as_u64().unwrap(),
            session["liveness"]["observedAtMs"].as_u64().unwrap() - idle,
        );
    }
    let table = dure(&["ls"]);
    let mut lines = table.lines();
    let header: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let row: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let column = header.iter().position(|name| *name == "IDLE").unwrap();
    assert_ne!(row[column], "-", "{table}");

    ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), state.path())
        .with_discovery_root(&discovery)
        .stop(exact_managed_stop_request("stop-idle-list", &descriptor))
        .unwrap();
}

#[test]
#[ignore = "run pnpm test:hmux-rehost-cli load with the isolated guardian and prepared CLI"]
fn list_and_inspect_report_the_load_of_the_provider_process_tree() {
    let root = std::path::PathBuf::from(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").unwrap());
    let state = tempfile::tempdir_in(root).unwrap();
    let discovery = state.path().join("discovery");
    let hmux = std::env::var_os("DURE_QA_HMUX_BIN").unwrap();
    // Two busy children that end with their parent, so the tree is bounded
    // even if the stop below never runs.
    let busy = "while kill -0 $$ 2>/dev/null; do :; done";
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery)
        .create(rehostable_create_request_with_command(
            state.path(),
            &state.path().join("conversation"),
            "load-list",
            vec![
                "/bin/sh".into(),
                "-c".into(),
                format!("{busy} & {busy} & sleep 120"),
            ],
        ))
        .unwrap();
    let descriptor = created.session().descriptor().clone();

    let native = |args: &[&str]| {
        let output = Command::new(&hmux)
            .arg("--discovery-root")
            .arg(&discovery)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let show_args = [
        "session",
        "show",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
    ];
    // The Host reports a reading once its first window has ended.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let show = loop {
        let show = native(&show_args);
        if show["processLoad"].is_object() || std::time::Instant::now() >= deadline {
            break show;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    };
    let load = &show["processLoad"];
    // The shell may exec its last command, so the tree is the two busy
    // children plus either the shell and `sleep` or `sleep` alone.
    assert!(load["process_count"].as_u64().unwrap() >= 3, "{show}");
    assert!(load["cpu_percent"].as_u64().unwrap() >= 20, "{show}");
    assert!(load["window_ms"].as_u64().unwrap() >= 3_000, "{show}");

    // sessions.list on local and SSH backends reads the same probed catalog.
    let query = serde_json::json!({ "schemaVersion": 1, "maxItems": 128,
        "maxOutputBytes": 983040, "prioritized": [] })
    .to_string();
    let list = native(&[
        "session",
        "list",
        "--catalog-query-json",
        &query,
        "--probe-budget-ms",
        "1000",
    ]);
    assert!(list["sessions"][0]["processLoad"].is_object(), "{list}");
    let targets = serde_json::json!([{
        "sessionId": descriptor.session_id, "workspaceId": descriptor.workspace_id,
    }])
    .to_string();
    let batch = native(&[
        "session",
        "probe-batch",
        "--targets-json",
        &targets,
        "--include-process-load",
    ]);
    assert!(batch["results"][0]["processLoad"].is_object(), "{batch}");
    // Readers that did not ask for it refuse the key.
    let without = native(&["session", "probe-batch", "--targets-json", &targets]);
    assert!(
        without["results"][0].get("processLoad").is_none(),
        "{without}"
    );

    let dure = |args: &[&str]| {
        let output = Command::new("node")
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../cli/dure.mjs"))
            .args(args)
            .env("DURE_HOME", state.path().join("dure"))
            .env("DURE_APP_CHANNEL", "stable")
            .env("DURE_HMUX_BIN", &hmux)
            .env(hmux_client::DISCOVERY_ROOT_ENV, &discovery)
            .env_remove("DURE_BACKEND_PROFILE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let list: serde_json::Value = serde_json::from_str(&dure(&["ls", "--json"])).unwrap();
    let show: serde_json::Value = serde_json::from_str(&dure(&[
        "inspect",
        &descriptor.session_id,
        "--workspace",
        &descriptor.workspace_id,
        "--json",
    ]))
    .unwrap();
    for session in [&list["sessions"][0], &show["session"]] {
        assert_eq!(
            session["fieldSources"]["processLoad"], "hmux_host",
            "{session}"
        );
        assert!(
            session["processLoad"]["processCount"].as_u64().unwrap() >= 3,
            "{session}"
        );
    }
    let table = dure(&["ls"]);
    let mut lines = table.lines();
    let header: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let row: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let cell = |name: &str| row[header.iter().position(|column| *column == name).unwrap()];
    assert!(cell("CPU").ends_with('%'), "{table}");
    assert!(cell("PROCS").parse::<u32>().unwrap() >= 3, "{table}");

    ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), state.path())
        .with_discovery_root(&discovery)
        .stop(exact_managed_stop_request("stop-load-list", &descriptor))
        .unwrap();
}
