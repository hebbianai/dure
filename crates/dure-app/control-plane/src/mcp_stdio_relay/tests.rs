use super::*;

fn catalogue() -> Value {
    json!({
        "schemaVersion":1,"kind":"dure.mcp.stateless-worker-catalogue",
        "initialize":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},
            "serverInfo":{"name":"dure-orchestration","version":"1"}},
        "tools":{"tools":[{"name":"fixture","inputSchema":{"type":"object"}}]}
    })
}

#[test]
fn stateful_capabilities_cannot_inherit_the_stateless_restart_contract() {
    assert!(Catalogue::parse(catalogue()).is_ok());
    for capabilities in [
        json!({"tools":{},"resources":{}}),
        json!({"tools":{"listChanged":true}}),
        json!({"tools":{},"tasks":{}}),
    ] {
        let mut value = catalogue();
        value["initialize"]["capabilities"] = capabilities;
        assert!(Catalogue::parse(value).is_err());
    }
}

#[test]
fn relay_options_require_exact_paths_and_a_positive_bounded_idle_interval() {
    let root = std::env::temp_dir();
    let valid = [
        "--node".into(),
        root.join("node").to_string_lossy().into_owned(),
        "--worker".into(),
        root.join("worker.mjs").to_string_lossy().into_owned(),
        "--catalogue".into(),
        root.join("catalogue.json").to_string_lossy().into_owned(),
        "--receipt-json".into(),
        "{}".into(),
    ];
    let parse = |extra: &[&str]| {
        Options::parse(
            valid
                .iter()
                .cloned()
                .chain(extra.iter().map(|value| (*value).into())),
        )
    };
    assert_eq!(
        parse(&[]).unwrap().idle,
        Duration::from_millis(DEFAULT_IDLE_MS)
    );
    assert!(parse(&["--idle-ms", "1"]).is_ok());
    for extra in [
        vec!["--idle-ms", "0"],
        vec!["--idle-ms", "86400001"],
        vec!["--node", "/different"],
        vec!["--idle-ms", "5", "--idle-ms", "6"],
        vec!["--receipt-json", "{}"],
    ] {
        assert!(parse(&extra).is_err());
    }
    let mut relative = valid.clone();
    relative[1] = "node".into();
    assert!(Options::parse(relative.into_iter()).is_err());
    for receipt in [
        "not-json".to_owned(),
        "[]".to_owned(),
        " ".repeat(16 * 1024 + 1),
    ] {
        let mut invalid_receipt = valid.clone();
        invalid_receipt[7] = receipt;
        assert!(Options::parse(invalid_receipt.into_iter()).is_err());
    }
}

#[test]
fn initialize_uses_the_handlers_nullish_protocol_default() {
    let catalogue = Catalogue::parse(catalogue()).unwrap();
    for params in [json!({}), json!({"protocolVersion":null})] {
        assert_eq!(
            catalogue.initialize_result(&params)["protocolVersion"],
            "2025-03-26"
        );
    }
    assert_eq!(
        catalogue.initialize_result(&json!({"protocolVersion":"2025-06-18"}))["protocolVersion"],
        "2025-06-18"
    );
}

#[tokio::test]
async fn frame_bytes_survive_a_cancelled_partial_read() {
    let (mut client, server) = tokio::io::duplex(128);
    let mut frames = Frames::new(server);
    client.write_all(b"{\"jsonrpc\":").await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(10), frames.next())
            .await
            .is_err()
    );
    client.write_all(b"\"2.0\",\"id\":7}\n").await.unwrap();
    assert_eq!(
        frames.next().await.unwrap(),
        Some(json!({"jsonrpc":"2.0","id":7}))
    );
    drop(client);
    assert!(frames.next().await.unwrap().is_none());
}

#[tokio::test]
async fn truncated_and_oversized_frames_are_not_completion_evidence() {
    assert!(Frames::new(b"{\"id\":1}".as_slice()).next().await.is_err());
    let bytes = vec![b'a'; MAX_FRAME_BYTES + 1];
    let mut frames = Frames::new(bytes.as_slice());
    assert!(frames.next().await.is_err());
    assert!(frames.pending.len() <= MAX_FRAME_BYTES);
}

#[tokio::test]
async fn metadata_is_available_without_starting_any_worker() {
    let mut relay = Relay {
        options: Options {
            node: "/nonexistent-node".into(),
            worker: "/nonexistent-worker".into(),
            catalogue: "/nonexistent-catalogue".into(),
            receipt: "{}".into(),
            idle: Duration::from_millis(1),
        },
        catalogue: Catalogue::parse(catalogue()).unwrap(),
        worker: None,
        initialization: None,
        initialized: false,
        idle_at: Instant::now(),
    };
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    ].map(|value| format!("{value}\n")).concat();
    let mut output = Vec::new();
    relay.run(input.as_bytes(), &mut output).await.unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(lines[1]["result"], catalogue()["tools"]);
    assert_eq!(lines[2]["result"], json!({}));
    assert!(relay.worker.is_none());
}

#[test]
fn launch_env_options_validate_variable_names_and_reject_mixing_modes() {
    use launch_env::LaunchEnvOptions;

    let parse = |args: &[&str]| LaunchEnvOptions::parse(args.iter().map(|arg| (*arg).to_owned()));
    let valid = parse(&[
        "--launch-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
        "--retired-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION",
        "--retired-env",
        "DURE_ANTIGRAVITY_HOOK_PATH",
        "--marker-env",
        "HMUX_SESSION_ID",
        "--marker-env",
        "DURE_ANTIGRAVITY_HOOK_V2_PATH",
    ])
    .unwrap();
    assert_eq!(valid.launch_env, "DURE_ANTIGRAVITY_ORCHESTRATION_V2");
    assert_eq!(
        valid.retired_env,
        vec![
            "DURE_ANTIGRAVITY_ORCHESTRATION",
            "DURE_ANTIGRAVITY_HOOK_PATH"
        ]
    );
    assert_eq!(
        valid.marker_env,
        vec!["HMUX_SESSION_ID", "DURE_ANTIGRAVITY_HOOK_V2_PATH"]
    );

    let too_long = "A".repeat(129);
    for invalid in [
        vec![],
        vec!["--retired-env", "OLD"],
        vec!["--launch-env"],
        vec!["--launch-env", ""],
        vec!["--launch-env", "1BAD"],
        vec!["--launch-env", "A=B"],
        vec!["--launch-env", too_long.as_str()],
        vec!["--launch-env", "A", "--launch-env", "B"],
        vec!["--launch-env", "A", "--retired-env", "A"],
        vec!["--launch-env", "A", "--marker-env", "A"],
        vec![
            "--launch-env",
            "A",
            "--retired-env",
            "B",
            "--retired-env",
            "B",
        ],
        vec![
            "--launch-env",
            "A",
            "--marker-env",
            "B",
            "--marker-env",
            "B",
        ],
        vec!["--launch-env", "A", "--node", "/bin/node"],
    ] {
        assert!(parse(&invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn launch_env_selection_stays_inert_outside_dure_and_for_older_versions() {
    use launch_env::{LaunchEnvOptions, LaunchSelection, SelectedServer, select_server};
    use std::ffi::OsString;

    let options = LaunchEnvOptions::parse(
        [
            "--launch-env",
            "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
            "--retired-env",
            "DURE_ANTIGRAVITY_ORCHESTRATION",
            "--retired-env",
            "DURE_ANTIGRAVITY_HOOK_PATH",
            "--marker-env",
            "HMUX_SESSION_ID",
            "--marker-env",
            "DURE_ANTIGRAVITY_HOOK_V2_PATH",
        ]
        .into_iter()
        .map(str::to_owned),
    )
    .unwrap();
    let pick = |pairs: &[(&str, &str)]| {
        select_server(&options, |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    };

    // Outside Dure: silent no-tools server.
    assert_eq!(pick(&[]).unwrap(), LaunchSelection::NoTools { note: None });
    assert_eq!(
        pick(&[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", "")]).unwrap(),
        LaunchSelection::NoTools { note: None }
    );

    // Dure terminal without launch variable: notes only the variable names.
    let secret = "secret-value-never-printed";
    for marker in ["HMUX_SESSION_ID", "DURE_ANTIGRAVITY_HOOK_V2_PATH"] {
        let selection = pick(&[(marker, secret)]).unwrap();
        assert_eq!(
            selection,
            LaunchSelection::NoTools {
                note: Some(format!(
                    "Dure orchestration: {marker} is set but DURE_ANTIGRAVITY_ORCHESTRATION_V2 is not, so this server offers no tools.\n"
                ))
            }
        );
    }

    // Older plugin version variable wins even if v2 is inherited alongside it.
    let valid_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": { "command": "/opt/dure/bin/dure-control-plane", "args": ["mcp-stdio-relay"] }
    }))
    .unwrap();
    for retired in [
        "DURE_ANTIGRAVITY_ORCHESTRATION",
        "DURE_ANTIGRAVITY_HOOK_PATH",
    ] {
        let selection = pick(&[
            ("HMUX_SESSION_ID", secret),
            (retired, secret),
            ("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &valid_payload),
        ])
        .unwrap();
        assert_eq!(
            selection,
            LaunchSelection::NoTools {
                note: Some(format!(
                    "Dure orchestration: {retired} is set, so this launch uses an older plugin version and this server offers no tools.\n"
                ))
            }
        );
    }

    // Valid launch payload selects the exact command and arguments.
    assert_eq!(
        pick(&[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &valid_payload)]).unwrap(),
        LaunchSelection::Selected(SelectedServer {
            command: PathBuf::from("/opt/dure/bin/dure-control-plane"),
            args: vec!["mcp-stdio-relay".into()],
        })
    );

    // Damaged launch payloads fail without printing their value.
    for damaged in [
        "{",
        "{}",
        r#"{"schemaVersion":2,"mcp":{"command":"/bin/true","args":[]}}"#,
        r#"{"schemaVersion":1,"mcp":{"command":"relative","args":[]}}"#,
        r#"{"schemaVersion":1,"mcp":{"command":"/bin/true","args":[1]}}"#,
    ] {
        let error = pick(&[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", damaged)]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("DURE_ANTIGRAVITY_ORCHESTRATION_V2 does not name a server"),
            "{damaged}: {error}"
        );
    }
}

#[test]
fn no_tools_server_answers_mcp_requests_batches_and_invalid_json_without_side_effects() {
    use launch_env::serve_no_tools;

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "agy", "version": "fixture" } }
    });
    let input = [
        init.to_string(),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}).to_string(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"orchestration_events_read","arguments":{}}}).to_string(),
        json!([init, {"jsonrpc":"2.0","method":"notifications/initialized"}, {"jsonrpc":"2.0","id":5,"method":"tools/list"}, 7]).to_string(),
        json!([{"jsonrpc":"2.0","method":"notifications/initialized"}]).to_string(),
        "[]".into(),
        "{not json".into(),
        "42".into(),
        "   ".into(),
        json!({"jsonrpc":"2.0","id":9,"method":"initialize"}).to_string(),
    ]
    .join("\r\n");
    let mut output = Vec::new();
    serve_no_tools(input.as_bytes(), &mut output).unwrap();
    let answers: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        answers,
        vec![
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"dure-orchestration","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"result":{"tools":[]}}),
            json!({"jsonrpc":"2.0","id":3,"result":{}}),
            json!({"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found"}}),
            json!([
                {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"dure-orchestration","version":"1"}}},
                {"jsonrpc":"2.0","id":5,"result":{"tools":[]}},
                {"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}}
            ]),
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}}),
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}}),
            json!({"jsonrpc":"2.0","id":9,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"dure-orchestration","version":"1"}}}),
        ]
    );
}
