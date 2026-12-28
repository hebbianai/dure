#![cfg(unix)]
//! Integration tests (`antigravity_mcp_relay`) verifying that Antigravity's
//! installed `dure-inbox-v2` plugin invokes `dure-control-plane mcp-stdio-relay
//! --launch-env ...` directly, starts no Node process outside or inside a
//! dormant Dure session, replaces itself with the selected server via `exec`,
//! and stays inert outside Dure.

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn make_executable(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn copy_control_plane_into_stable_cli(home: &Path, build: &str) -> PathBuf {
    let install_root = home.join(".local/share/hebbian-ide-cli");
    let bin = install_root.join("versions").join(build).join("bin");
    fs::create_dir_all(&bin).unwrap();
    let binary = bin.join("dure-control-plane");
    fs::copy(env!("CARGO_BIN_EXE_dure-control-plane"), &binary).unwrap();
    make_executable(&binary);
    let current = install_root.join("current");
    let _ = fs::remove_file(&current);
    symlink(format!("versions/{build}"), &current).unwrap();
    current.join("bin/dure-control-plane")
}

fn install_antigravity_plugin(home: &Path, control: &Path) -> (PathBuf, Vec<String>) {
    let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
    for file in [
        "managed-antigravity-plugin.mjs",
        "managed-antigravity-mcp.mjs",
        "managed-antigravity-inbox-read.mjs",
        "managed-hook-extension.mjs",
    ] {
        let target = control.join(file);
        fs::copy(resources.join(file), &target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let output = Command::new("node")
        .arg(control.join("managed-antigravity-plugin.mjs"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "installer failed: status={:?} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let plugin = home.join(".gemini/config/plugins/dure-inbox-v2");
    let mut entries: Vec<String> = fs::read_dir(&plugin)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, vec!["mcp_config.json", "plugin.json"]);
    let config: Value =
        serde_json::from_slice(&fs::read(plugin.join("mcp_config.json")).unwrap()).unwrap();
    let server = &config["mcpServers"]["dure"];
    let command = PathBuf::from(server["command"].as_str().unwrap());
    let args = server["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    (command, args)
}

fn talk(
    command: &Path,
    args: &[String],
    env: &[(&str, &str)],
    messages: &[String],
) -> (Option<i32>, Vec<Value>, String) {
    let mut child = Command::new(command)
        .args(args)
        .env_clear()
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for message in messages {
            writeln!(stdin, "{message}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let answers = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (output.status.code(), answers, stderr)
}

#[test]
fn installed_antigravity_plugin_runs_native_relay_without_starting_node() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let control = root.path().join("control");
    let dure_home = root.path().join("dure-home");
    for dir in [&home, &control, &dure_home] {
        fs::create_dir_all(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let expected_command = copy_control_plane_into_stable_cli(&home, "build-1");
    // Place a failing trap as `bin/node` so any accidental Node invocation fails loudly.
    let node_trap_marker = root.path().join("node-was-started");
    let trap_node = home.join(".local/share/hebbian-ide-cli/versions/build-1/bin/node");
    fs::write(
        &trap_node,
        format!(
            "#!/bin/sh\necho started > {}\nexit 99\n",
            node_trap_marker.display()
        ),
    )
    .unwrap();
    make_executable(&trap_node);

    let (command, args) = install_antigravity_plugin(&home, &control);
    assert_eq!(command, expected_command);

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "agy", "version": "fixture" } }
    })
    .to_string();
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    let list_tools = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}).to_string();
    let ping = json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}).to_string();
    let conversation = [
        init.clone(),
        initialized.clone(),
        list_tools.clone(),
        ping.clone(),
    ];

    // 1. Outside Dure (no PATH, no Dure variables): offers no tools, writes nothing, starts no Node.
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[
            ("HOME", home.to_str().unwrap()),
            ("DURE_HOME", dure_home.to_str().unwrap()),
        ],
        &conversation,
    );
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        answers[0]["result"]["serverInfo"]["name"],
        "dure-orchestration"
    );
    assert_eq!(answers[1]["result"], json!({ "tools": [] }));
    assert_eq!(answers[2]["result"], json!({}));
    assert_eq!(fs::read_dir(&dure_home).unwrap().count(), 0);
    assert!(!node_trap_marker.exists());

    // 2. Inside a Dure terminal without v2 launch var or inside a v1 lifecycle launch: stays inert with diagnostic.
    let secret = "secret-value-never-printed";
    for (env_vars, expected_note) in [
        (
            vec![("HMUX_SESSION_ID", secret)],
            "Dure orchestration: HMUX_SESSION_ID is set but DURE_ANTIGRAVITY_ORCHESTRATION_V2 is not, so this server offers no tools.\n",
        ),
        (
            vec![("DURE_ANTIGRAVITY_HOOK_V2_PATH", secret)],
            "Dure orchestration: DURE_ANTIGRAVITY_HOOK_V2_PATH is set but DURE_ANTIGRAVITY_ORCHESTRATION_V2 is not, so this server offers no tools.\n",
        ),
        (
            vec![
                ("HMUX_SESSION_ID", secret),
                ("DURE_ANTIGRAVITY_HOOK_PATH", secret),
                (
                    "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
                    r#"{"schemaVersion":1,"mcp":{"command":"/bin/false","args":[]}}"#,
                ),
            ],
            "Dure orchestration: DURE_ANTIGRAVITY_HOOK_PATH is set, so this launch uses an older plugin version and this server offers no tools.\n",
        ),
    ] {
        let (code, answers, stderr) = talk(&command, &args, &env_vars, &conversation);
        assert_eq!(code, Some(0));
        assert_eq!(stderr, expected_note);
        assert!(!stderr.contains(secret));
        assert_eq!(answers[1]["result"], json!({ "tools": [] }));
    }

    // 3. Inside a Dure launch: execs the selected native `mcp-stdio-relay` and serves all
    //    catalogued tools with ZERO Node processes started.
    let catalogue_path = root.path().join("catalogue.json");
    fs::write(
        &catalogue_path,
        serde_json::to_string(&json!({
            "schemaVersion": 1,
            "kind": "dure.mcp.stateless-worker-catalogue",
            "initialize": {
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "dure-orchestration", "version": "1" }
            },
            "tools": {
                "tools": [
                    { "name": "orchestration_context_get_current", "inputSchema": { "type": "object" } },
                    { "name": "orchestration_events_read", "inputSchema": { "type": "object" } },
                    { "name": "orchestration_message_open_exact_session", "inputSchema": { "type": "object" } }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let launch_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": {
            "command": env!("CARGO_BIN_EXE_dure-control-plane"),
            "args": [
                "mcp-stdio-relay",
                "--node", trap_node.to_str().unwrap(),
                "--worker", "/nonexistent-worker.mjs",
                "--catalogue", catalogue_path.to_str().unwrap(),
                "--receipt-json", r#"{"schemaVersion":1,"provider":"antigravity"}"#
            ]
        }
    }))
    .unwrap();
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &launch_payload)],
        &conversation,
    );
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        answers[0]["result"]["serverInfo"]["name"],
        "dure-orchestration"
    );
    let tool_names: Vec<&str> = answers[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "orchestration_context_get_current",
            "orchestration_events_read",
            "orchestration_message_open_exact_session",
        ]
    );
    assert_eq!(answers[2]["result"], json!({}));
    assert!(
        !node_trap_marker.exists(),
        "installed Antigravity MCP server must not start any Node process"
    );

    // 4. Older channel launch racing with migration: an older channel installed v1 and exported
    //    `DURE_ANTIGRAVITY_ORCHESTRATION`, then a newer channel migrated to v2 and removed v1
    //    before the older channel's agy started. With v1 gone, v2 serves the older launch's
    //    own selected server (distinct catalogue, 1 working inbox); the newer launch gets its own
    //    v2 server; when v1 is present beside v2, v2 stays inert for the v1 launch so agy never
    //    gets duplicate servers.
    let older_catalogue_path = root.path().join("older-catalogue.json");
    fs::write(
        &older_catalogue_path,
        serde_json::to_string(&json!({
            "schemaVersion": 1,
            "kind": "dure.mcp.stateless-worker-catalogue",
            "initialize": {
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "dure-orchestration", "version": "1" }
            },
            "tools": {
                "tools": [
                    { "name": "orchestration_events_read", "inputSchema": { "type": "object" } }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let older_launch_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": {
            "command": env!("CARGO_BIN_EXE_dure-control-plane"),
            "args": [
                "mcp-stdio-relay",
                "--node", trap_node.to_str().unwrap(),
                "--worker", "/nonexistent-worker.mjs",
                "--catalogue", older_catalogue_path.to_str().unwrap(),
                "--receipt-json", r#"{"schemaVersion":1,"provider":"antigravity","version":"older"}"#
            ]
        }
    }))
    .unwrap();
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION", &older_launch_payload)],
        &conversation,
    );
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stderr, "");
    let older_tools: Vec<&str> = answers[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        older_tools,
        vec!["orchestration_events_read"],
        "older launch whose v1 plugin was removed before agy started must still get its own inbox"
    );
    assert!(!node_trap_marker.exists());

    // When `dure-inbox-v1/mcp_config.json` is present on disk beside `dure-inbox-v2`,
    // `dure-inbox-v2` stays inert for the v1 launch so `dure-inbox-v1` is the only server,
    // while still serving the v2 launch.
    let v1_dir = home.join(".gemini/config/plugins/dure-inbox-v1");
    fs::create_dir_all(&v1_dir).unwrap();
    fs::write(v1_dir.join("mcp_config.json"), "{}").unwrap();
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION", &older_launch_payload)],
        &conversation,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stderr,
        "Dure orchestration: DURE_ANTIGRAVITY_ORCHESTRATION is set, so this launch uses an older plugin version and this server offers no tools.\n"
    );
    assert_eq!(answers[1]["result"], json!({ "tools": [] }));
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &launch_payload)],
        &conversation,
    );
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stderr, "");
    assert_eq!(answers[1]["result"]["tools"].as_array().unwrap().len(), 3);
    fs::remove_dir_all(&v1_dir).unwrap();

    // 5. Direct exec preserves PID (no wrapper process) and propagates exit code directly.
    let exit_probe = root.path().join("exit-probe.sh");
    fs::write(&exit_probe, "#!/bin/sh\nprintf '%s\\n' \"$$\"\nexit 7\n").unwrap();
    make_executable(&exit_probe);
    let probe_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": { "command": exit_probe.to_str().unwrap(), "args": [] }
    }))
    .unwrap();
    let child = Command::new(&command)
        .args(&args)
        .env_clear()
        .env("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &probe_payload)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let child_pid = child.id();
    let probe_output = child.wait_with_output().unwrap();
    assert_eq!(probe_output.status.code(), Some(7));
    assert_eq!(
        String::from_utf8(probe_output.stdout).unwrap().trim(),
        child_pid.to_string(),
        "selected server must replace the relay process via exec with the same PID"
    );

    // 6. Damaged selection payload fails with exit 1 rather than pretending to be empty.
    let (code, answers, stderr) = talk(
        &command,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", "{}")],
        &[],
    );
    assert_eq!(code, Some(1));
    assert!(answers.is_empty());
    assert!(
        stderr.contains("DURE_ANTIGRAVITY_ORCHESTRATION_V2 does not name a server"),
        "stderr={stderr}"
    );
}

#[test]
fn launch_env_options_validate_variable_names_and_reject_mixing_modes() {
    let binary = Path::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    let run = |extra: &[&str]| {
        Command::new(binary)
            .arg("mcp-stdio-relay")
            .args(extra)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };

    let valid = run(&[
        "--launch-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
        "--fallback-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION",
        "--fallback-unless-path",
        "/fixture/.gemini/config/plugins/dure-inbox-v1/mcp_config.json",
        "--retired-env",
        "DURE_ANTIGRAVITY_HOOK_PATH",
        "--marker-env",
        "HMUX_SESSION_ID",
        "--marker-env",
        "DURE_ANTIGRAVITY_HOOK_V2_PATH",
    ]);
    assert!(
        valid.status.success(),
        "valid launch-env flags must exit 0 on EOF: stderr={}",
        String::from_utf8_lossy(&valid.stderr)
    );

    let too_long = "A".repeat(129);
    for invalid in [
        vec!["--retired-env", "OLD"],
        vec!["--launch-env"],
        vec!["--launch-env", ""],
        vec!["--launch-env", "1BAD"],
        vec!["--launch-env", "A=B"],
        vec!["--launch-env", too_long.as_str()],
        vec!["--launch-env", "A", "--launch-env", "B"],
        vec!["--launch-env", "A", "--fallback-env", "A"],
        vec![
            "--launch-env",
            "A",
            "--fallback-env",
            "B",
            "--fallback-env",
            "C",
        ],
        vec![
            "--launch-env",
            "A",
            "--fallback-env",
            "B",
            "--retired-env",
            "B",
        ],
        vec![
            "--launch-env",
            "A",
            "--fallback-env",
            "B",
            "--marker-env",
            "B",
        ],
        vec!["--launch-env", "A", "--fallback-unless-path", "/abs/path"],
        vec![
            "--launch-env",
            "A",
            "--fallback-env",
            "B",
            "--fallback-unless-path",
            "relative/path",
        ],
        vec![
            "--launch-env",
            "A",
            "--fallback-env",
            "B",
            "--fallback-unless-path",
            "/one",
            "--fallback-unless-path",
            "/two",
        ],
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
        let output = run(&invalid);
        assert!(
            !output.status.success(),
            "expected failure for {invalid:?}, got status {:?}",
            output.status.code()
        );
    }
}

#[test]
fn launch_env_selection_stays_inert_outside_dure_and_for_older_versions() {
    let binary = Path::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    let root = tempfile::tempdir().unwrap();
    let v1_config = root.path().join("dure-inbox-v1/mcp_config.json");
    let echo_server = root.path().join("echo-server.sh");
    fs::write(&echo_server, "#!/bin/sh\nprintf '%s\\n' \"$1\"\n").unwrap();
    make_executable(&echo_server);

    let args: Vec<String> = [
        "mcp-stdio-relay",
        "--launch-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
        "--fallback-env",
        "DURE_ANTIGRAVITY_ORCHESTRATION",
        "--fallback-unless-path",
        v1_config.to_str().unwrap(),
        "--retired-env",
        "DURE_ANTIGRAVITY_HOOK_PATH",
        "--marker-env",
        "HMUX_SESSION_ID",
        "--marker-env",
        "DURE_ANTIGRAVITY_HOOK_V2_PATH",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let list_tools = [json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()];

    // Outside Dure (even when v1 exists on disk): silent no-tools server.
    fs::create_dir_all(v1_config.parent().unwrap()).unwrap();
    fs::write(&v1_config, "{}").unwrap();
    let (code, answers, stderr) = talk(binary, &args, &[], &list_tools);
    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert_eq!(answers[0]["result"], json!({ "tools": [] }));
    let (code, answers, stderr) = talk(
        binary,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", "")],
        &list_tools,
    );
    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert_eq!(answers[0]["result"], json!({ "tools": [] }));

    // Dure markers without launch variable print only variable names.
    let secret = "secret-value-never-printed";
    for marker in ["HMUX_SESSION_ID", "DURE_ANTIGRAVITY_HOOK_V2_PATH"] {
        let (code, answers, stderr) = talk(binary, &args, &[(marker, secret)], &list_tools);
        assert_eq!(code, Some(0));
        assert_eq!(
            stderr,
            format!(
                "Dure orchestration: {marker} is set but DURE_ANTIGRAVITY_ORCHESTRATION_V2 is not, so this server offers no tools.\n"
            )
        );
        assert!(!stderr.contains(secret));
        assert_eq!(answers[0]["result"], json!({ "tools": [] }));
    }

    let v2_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": { "command": echo_server.to_str().unwrap(), "args": ["selected-v2"] }
    }))
    .unwrap();
    let v1_payload = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "mcp": { "command": echo_server.to_str().unwrap(), "args": ["selected-v1"] }
    }))
    .unwrap();

    // First lifecycle version stays inert even when both inbox variables are inherited.
    let (code, answers, stderr) = talk(
        binary,
        &args,
        &[
            ("HMUX_SESSION_ID", secret),
            ("DURE_ANTIGRAVITY_HOOK_PATH", secret),
            ("DURE_ANTIGRAVITY_ORCHESTRATION", &v1_payload),
            ("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &v2_payload),
        ],
        &list_tools,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stderr,
        "Dure orchestration: DURE_ANTIGRAVITY_HOOK_PATH is set, so this launch uses an older plugin version and this server offers no tools.\n"
    );
    assert_eq!(answers[0]["result"], json!({ "tools": [] }));

    // Nested older v1 launch while v1 config exists on disk: v2 stays inert.
    let (code, answers, stderr) = talk(
        binary,
        &args,
        &[
            ("HMUX_SESSION_ID", secret),
            ("DURE_ANTIGRAVITY_ORCHESTRATION", &v1_payload),
            ("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &v2_payload),
        ],
        &list_tools,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stderr,
        "Dure orchestration: DURE_ANTIGRAVITY_ORCHESTRATION is set, so this launch uses an older plugin version and this server offers no tools.\n"
    );
    assert_eq!(answers[0]["result"], json!({ "tools": [] }));

    // Nested older v1 launch after migration removed v1 config: v2 selects the v1 server.
    fs::remove_file(&v1_config).unwrap();
    let run_selected = |env: &[(&str, &str)]| {
        let output = Command::new(binary)
            .args(&args)
            .env_clear()
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(
        run_selected(&[
            ("DURE_ANTIGRAVITY_ORCHESTRATION", &v1_payload),
            ("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &v2_payload),
        ]),
        "selected-v1"
    );
    assert_eq!(
        run_selected(&[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", &v2_payload)]),
        "selected-v2"
    );

    // Damaged launch payloads fail without printing their value.
    for damaged in [
        "{",
        "{}",
        r#"{"schemaVersion":2,"mcp":{"command":"/bin/true","args":[]}}"#,
        r#"{"schemaVersion":1,"mcp":{"command":"relative","args":[]}}"#,
        r#"{"schemaVersion":1,"mcp":{"command":"/bin/true","args":[1]}}"#,
    ] {
        let (code, _, stderr) = talk(
            binary,
            &args,
            &[("DURE_ANTIGRAVITY_ORCHESTRATION_V2", damaged)],
            &[],
        );
        assert_eq!(code, Some(1), "{damaged}");
        assert!(
            stderr.contains("DURE_ANTIGRAVITY_ORCHESTRATION_V2 does not name a server"),
            "{damaged}: {stderr}"
        );
    }
    let (code, _, stderr) = talk(
        binary,
        &args,
        &[("DURE_ANTIGRAVITY_ORCHESTRATION", "{}")],
        &[],
    );
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("DURE_ANTIGRAVITY_ORCHESTRATION does not name a server"),
        "{stderr}"
    );
}

#[test]
fn no_tools_server_answers_mcp_requests_batches_and_invalid_json_without_side_effects() {
    let binary = Path::new(env!("CARGO_BIN_EXE_dure-control-plane"));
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

    let mut child = Command::new(binary)
        .args([
            "mcp-stdio-relay",
            "--launch-env",
            "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answers: Vec<Value> = String::from_utf8(output.stdout)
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
