use super::*;
use std::os::unix::process::ExitStatusExt;

fn readiness_child() -> (Child, tokio::process::ChildStdin) {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    (child, input)
}

#[tokio::test(start_paused = true)]
async fn upstream_readiness_connects_when_the_server_takes_six_seconds() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.sock");
    let (mut child, input) = readiness_child();
    let result = {
        let connection = connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        assert!(futures_util::poll!(&mut connection).is_pending());
        tokio::time::advance(Duration::from_secs(6)).await;
        if let std::task::Poll::Ready(result) = futures_util::poll!(&mut connection) {
            result
        } else {
            let listener = bind_endpoint(&path).unwrap();
            tokio::time::advance(UPSTREAM_READY_INTERVAL).await;
            let (accepted, connected) = tokio::join!(
                async {
                    let (stream, _) = listener.accept().await.unwrap();
                    accept_async_with_config(stream, Some(websocket_configuration())).await
                },
                connection
            );
            accepted.unwrap();
            connected
        }
    };
    drop(input);
    child.wait().await.unwrap();
    result.expect("a server becoming ready after six seconds must still connect");
}

#[tokio::test(start_paused = true)]
async fn upstream_readiness_waits_while_a_live_server_backfills_its_session_history() {
    // Codex holds a 15-minute backfill lease while its first startup indexes
    // the rollout history. Stopping the server mid-backfill leaves that lease
    // running and blocks every Codex session sharing the account.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.sock");
    let (mut child, input) = readiness_child();
    let result = {
        let connection = connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        assert!(futures_util::poll!(&mut connection).is_pending());
        tokio::time::advance(Duration::from_secs(5 * 60)).await;
        if let std::task::Poll::Ready(result) = futures_util::poll!(&mut connection) {
            result
        } else {
            let listener = bind_endpoint(&path).unwrap();
            tokio::time::advance(UPSTREAM_READY_INTERVAL).await;
            let (accepted, connected) = tokio::join!(
                async {
                    let (stream, _) = listener.accept().await.unwrap();
                    accept_async_with_config(stream, Some(websocket_configuration())).await
                },
                connection
            );
            accepted.unwrap();
            connected
        }
    };
    drop(input);
    child.wait().await.unwrap();
    result.expect("a live server finishing its history backfill must still connect");
}

#[tokio::test]
async fn upstream_readiness_reports_a_server_that_exits_before_listening() {
    // Codex waiting on another process's backfill exits after its own 30
    // seconds; the long readiness ceiling must not hide that exit.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.sock");
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 1"])
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES),
    )
    .await
    .expect("a server exit must end readiness without waiting for the ceiling");
    assert_eq!(result.unwrap_err().reason, "upstream_exited");
}

#[tokio::test(start_paused = true)]
async fn upstream_readiness_still_stops_waiting_after_the_backfill_lease() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.sock");
    let (mut child, input) = readiness_child();
    let (expired_early, result) = {
        let connection = connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        assert!(futures_util::poll!(&mut connection).is_pending());
        tokio::time::advance(UPSTREAM_READY_TIMEOUT - Duration::from_secs(1)).await;
        if let std::task::Poll::Ready(result) = futures_util::poll!(&mut connection) {
            (true, result)
        } else {
            tokio::time::advance(Duration::from_secs(1)).await;
            let std::task::Poll::Ready(result) = futures_util::poll!(&mut connection) else {
                panic!("an absent endpoint must time out after the backfill lease");
            };
            (false, result)
        }
    };
    drop(input);
    child.wait().await.unwrap();
    assert!(
        !expired_early,
        "readiness must not time out before the backfill lease"
    );
    assert_eq!(result.unwrap_err().reason, "upstream_readiness_failed");
}

fn private_directory(mode: u32) -> tempfile::TempDir {
    // Under /tmp so a 64-hex socket name stays within the Unix path limit.
    let directory = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(mode)).unwrap();
    directory
}

#[tokio::test]
async fn upstream_readiness_follows_the_codex_rendezvous_alias_to_its_protected_socket() {
    // Codex 0.156 listens in its per-user daemon directory and publishes the
    // requested path as a symlink to that deterministic socket.
    let listen = private_directory(0o700);
    let daemon = private_directory(0o700);
    let alias = listen.path().join("server.sock");
    let physical = codex_protected_socket_path(&alias, daemon.path()).unwrap();
    let listener = bind_endpoint(&physical).unwrap();
    std::os::unix::fs::symlink(&physical, &alias).unwrap();
    let (mut child, input) = readiness_child();
    let (accepted, connected) = tokio::join!(
        async {
            let (stream, _) = listener.accept().await.unwrap();
            accept_async_with_config(stream, Some(websocket_configuration())).await
        },
        connect_upstream_in(&alias, &mut child, daemon.path(), MAX_MESSAGE_BYTES)
    );
    accepted.unwrap();
    drop(input);
    child.wait().await.unwrap();
    connected.expect("the deterministic Codex alias must connect to its protected socket");
}

#[tokio::test]
async fn upstream_readiness_rejects_an_alias_to_any_other_socket() {
    let listen = private_directory(0o700);
    let daemon = private_directory(0o700);
    let elsewhere = private_directory(0o700);
    let alias = listen.path().join("server.sock");
    let other = elsewhere.path().join("other.sock");
    let _listener = bind_endpoint(&other).unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();
    let (mut child, input) = readiness_child();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        connect_upstream_in(&alias, &mut child, daemon.path(), MAX_MESSAGE_BYTES),
    )
    .await
    .expect("an untrusted alias must be refused before any handshake");
    drop(input);
    child.wait().await.unwrap();
    assert_eq!(result.unwrap_err().reason, "upstream_socket_unsafe");
}

#[tokio::test]
async fn upstream_readiness_rejects_an_alias_into_a_shared_daemon_directory() {
    let listen = private_directory(0o700);
    let daemon = private_directory(0o755);
    let alias = listen.path().join("server.sock");
    let physical = codex_protected_socket_path(&alias, daemon.path()).unwrap();
    let _listener = bind_endpoint(&physical).unwrap();
    std::os::unix::fs::symlink(&physical, &alias).unwrap();
    let (mut child, input) = readiness_child();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        connect_upstream_in(&alias, &mut child, daemon.path(), MAX_MESSAGE_BYTES),
    )
    .await
    .expect("an untrusted alias must be refused before any handshake");
    drop(input);
    child.wait().await.unwrap();
    assert_eq!(result.unwrap_err().reason, "upstream_socket_unsafe");
}

#[test]
fn native_tui_failure_is_not_reported_as_a_successful_exit() {
    assert!(tui_exited(Ok(std::process::ExitStatus::from_raw(0))).is_ok());
    assert!(tui_exited(Ok(std::process::ExitStatus::from_raw(256))).is_err());
}

fn options(arguments: &[&str]) -> Options {
    Options::parse(
        ["--runtime", "/fixture/runtime", "--", "/fixture/codex"]
            .into_iter()
            .chain(arguments.iter().copied())
            .map(OsString::from),
    )
    .unwrap()
}

#[test]
fn server_inherits_config_without_reinterpreting_the_native_prompt() {
    let arguments = [
        "-c",
        "notify=[]",
        "--enable",
        "hooks",
        "--config=model_provider=fixture",
        "--disable=web_search",
        "--",
        "--remote=opaque-prompt",
    ];
    let options = options(&arguments);
    assert_eq!(options.arguments, arguments.map(OsString::from));
    assert_eq!(
        options.server_arguments().unwrap(),
        arguments[..6]
            .iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
    );
}

#[test]
fn private_native_endpoint_cannot_be_replaced_by_user_flags() {
    for argument in [
        "--remote",
        "--remote=unix://other",
        "--remote-auth-token-env",
        "--remote-auth-token-env=TOKEN",
    ] {
        assert_eq!(
            options(&[argument]).server_arguments().unwrap_err().reason,
            "native_endpoint_owned"
        );
    }
}

/// A driver whose Host takes no report.
fn managed_lifecycle(directory: &Path, guidance: Option<String>) -> ManagedLifecycle {
    ManagedLifecycle {
        guidance,
        resume_permissions: None,
        reporter: ManagedAgentStateReporter::new("/usr/bin/false", directory),
        discovery_root: None,
        readiness_timeout: READINESS_REPORT_TIMEOUT,
        host_ready: false,
        request: ManagedAttachRequest::new("fixture-session", "fixture-workspace").unwrap(),
        fence: SessionFence {
            session_id: "fixture-session".into(),
            workspace_id: "fixture-workspace".into(),
            runner_principal: "fixture".into(),
            runner_instance: "fixture-runner".into(),
            channel_epoch: 1,
            host_instance_id: "fixture-host".into(),
            terminal_epoch: "fixture-terminal".into(),
        },
        diagnostics: None,
        projection: Lifecycle::default(),
        recovery: None,
        recovery_changed: Arc::default(),
    }
}

#[tokio::test]
async fn picker_connections_can_overlap_reopen_and_close_without_stopping_the_tui() {
    use tokio::io::AsyncReadExt;

    let directory = tempfile::tempdir().unwrap();
    let upstream_path = directory.path().join("server.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let echo_server = tokio::spawn(async move {
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    peers.spawn(async move {
                        let mut socket = accept_async_with_config(stream, Some(websocket_configuration())).await.unwrap();
                        while let Some(Ok(message)) = socket.next().await {
                            if message.is_close() || socket.send(message).await.is_err() { break }
                        }
                    });
                }
                _ = peers.join_next(), if !peers.is_empty() => {}
            }
        }
    });
    // These direct children exit on stdin EOF; the test sends no process signals.
    let child = || {
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let mut server = child();
    let mut tui = child();
    let server_input = server.stdin.take().unwrap();
    let tui_input = tui.stdin.take().unwrap();
    let upstream = connect_upstream(&upstream_path, &mut server, MAX_MESSAGE_BYTES)
        .await
        .unwrap();
    let endpoint = directory.path().join("client.sock");
    let listener = bind_endpoint(&endpoint).unwrap();
    let lifecycle = managed_lifecycle(directory.path(), None);
    let driver = tokio::spawn(async move {
        let result = serve(
            listener,
            upstream_path,
            upstream,
            &mut server,
            &mut tui,
            lifecycle,
        )
        .await;
        drop(server_input);
        server.wait().await.unwrap();
        result
    });
    let interactions = async {
        let mut primary = open_upstream(&endpoint).await.unwrap();
        // A client that never upgrades cannot hold the accept loop hostage.
        let mut stalled = UnixStream::connect(&endpoint).await.unwrap();
        for index in 0..3 {
            let mut picker = open_upstream(&endpoint).await.unwrap();
            let primary_message = Message::Text(
                json!({"id": 0, "method": "fixture/echo", "params": "primary"})
                    .to_string()
                    .into(),
            );
            let picker_message = Message::Binary(
                json!({"id": 0, "method": "fixture/echo", "params": index})
                    .to_string()
                    .into_bytes()
                    .into(),
            );
            primary.send(primary_message.clone()).await.unwrap();
            picker.send(picker_message.clone()).await.unwrap();
            assert_eq!(picker.next().await.unwrap().unwrap(), picker_message);
            assert_eq!(primary.next().await.unwrap().unwrap(), primary_message);
            picker.close(None).await.unwrap();
        }
        // A temporary initial connection may also retire before the next client.
        primary.close(None).await.unwrap();
        let mut replacement = open_upstream(&endpoint).await.unwrap();
        let message = Message::Text(
            json!({"id": 0, "method": "fixture/echo"})
                .to_string()
                .into(),
        );
        replacement.send(message.clone()).await.unwrap();
        assert_eq!(replacement.next().await.unwrap().unwrap(), message);
        drop(tui_input);
        driver.await.unwrap().unwrap();
        assert_eq!(stalled.read(&mut [0]).await.unwrap(), 0);
        assert!(!matches!(replacement.next().await, Some(Ok(message)) if !message.is_close()));
    };
    let result = tokio::time::timeout(Duration::from_secs(5), interactions).await;
    echo_server.abort();
    let _ = echo_server.await;
    result.expect("picker connections must remain responsive");
}

fn thread_request(method: &str, params: serde_json::Value) -> Value {
    json!({"id": 7, "method": method, "params": params})
}

#[test]
fn thread_start_receives_the_checkout_guidance() {
    let mut payload = thread_request("thread/start", json!({"cwd": "/work"}));
    assert!(inject_thread_developer_guidance(&mut payload, "keep main"));
    assert_eq!(payload["params"]["developerInstructions"], "keep main");
    assert_eq!(payload["params"]["cwd"], "/work");
}

#[test]
fn thread_resume_receives_the_checkout_guidance() {
    let mut payload = thread_request("thread/resume", json!({"threadId": "t-1"}));
    assert!(inject_thread_developer_guidance(&mut payload, "keep main"));
    assert_eq!(payload["params"]["developerInstructions"], "keep main");
}

#[test]
fn existing_developer_instructions_are_kept_ahead_of_guidance() {
    let mut payload = thread_request(
        "thread/start",
        json!({"developerInstructions": "user rules"}),
    );
    assert!(inject_thread_developer_guidance(&mut payload, "keep main"));
    assert_eq!(
        payload["params"]["developerInstructions"],
        "user rules\n\nkeep main"
    );
}

#[test]
fn ephemeral_and_system_threads_keep_their_payload() {
    for params in [
        json!({"ephemeral": true}),
        json!({"threadSource": "system"}),
    ] {
        let mut payload = thread_request("thread/start", params.clone());
        assert!(!inject_thread_developer_guidance(&mut payload, "keep main"));
        assert_eq!(payload["params"], params);
    }
}

#[test]
fn other_methods_and_shapeless_requests_keep_their_payload() {
    for mut payload in [
        thread_request("turn/start", json!({"threadId": "t-1"})),
        json!({"id": 7, "method": "thread/start"}),
        json!({"id": 7, "method": "thread/start", "params": ["cwd"]}),
    ] {
        let before = payload.clone();
        assert!(!inject_thread_developer_guidance(&mut payload, "keep main"));
        assert_eq!(payload, before);
    }
}

/// Codex's question about hooks stays with the person when the Host cannot
/// record it, and recovery goes on until the Host knows that it is over.
#[tokio::test]
async fn a_question_about_hooks_outlives_a_host_that_takes_no_report() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    let asked = json!({"id": 1, "method": "hooks/list", "params": {}});
    let hooks = json!({"id": 1, "result": {"data": [{"hooks": [{"trustStatus": "untrusted"}]}]}});
    lifecycle.client(1, &asked).await.unwrap();
    lifecycle.provider(1, &hooks).await.unwrap();

    // Not before its time, then again and later each time.
    let first = lifecycle.recovery.as_ref().unwrap().after;
    assert_eq!(lifecycle.recover(1).await.unwrap(), None);
    assert_eq!(lifecycle.recovery_deadline(1), Some(first));
    lifecycle.recovery.as_mut().unwrap().after = Instant::now();
    assert_eq!(lifecycle.recover(1).await.unwrap(), None);
    let again = lifecycle.recovery.as_ref().unwrap();
    assert!(again.after > first && again.delay > Duration::from_secs(1));

    let start = json!({"id": 2, "method": "thread/start", "params": {}});
    let thread = json!({"id": "thread-main", "status": {"type": "idle"}});
    lifecycle.client(1, &start).await.unwrap();
    let started = json!({"id": 2, "result": {"thread": thread}});
    lifecycle.provider(1, &started).await.unwrap();
    // Now Codex says where its conversation stands, and only the connection
    // that can ask for it uses up the deadline.
    lifecycle.recovery.as_mut().unwrap().after = Instant::now();
    assert_eq!(lifecycle.recovery_deadline(2), None);
    assert_eq!(lifecycle.recover(2).await.unwrap(), None);
    let request = lifecycle.recover(1).await.unwrap().unwrap();
    assert_eq!(request["method"], "thread/read");
    let reply = json!({"id": request["id"], "result": {"thread": thread}});
    let rest = lifecycle
        .projection
        .provider(1, &reply, &lifecycle.fence)
        .unwrap()
        .unwrap();

    // A Host that took the work and then not the rest does not end Codex.
    let reports = lifecycle
        .projection
        .host_reports(rest.clone(), &lifecycle.fence);
    assert_eq!(reports.len(), 2);
    lifecycle.projection.admitted(&reports[0]);
    lifecycle.recovery = None;
    assert!(!lifecycle.publish(&json!({}), rest).await.unwrap());
    assert!(lifecycle.recovery.is_some());

    // Without that question a fresh Codex still needs its Host.
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    let initialize = json!({"id": 1, "method": "initialize", "params": {}});
    lifecycle.client(1, &initialize).await.unwrap();
    let ready = json!({"id": 1, "result": {}});
    assert!(lifecycle.provider(1, &ready).await.is_err());
}

#[tokio::test]
async fn relay_forwards_thread_start_with_the_checkout_guidance() {
    let directory = tempfile::tempdir().unwrap();
    let upstream_path = directory.path().join("server.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let echo_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() || socket.send(message).await.is_err() {
                break;
            }
        }
    });
    let child = || {
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let mut server = child();
    let mut tui = child();
    let server_input = server.stdin.take().unwrap();
    let tui_input = tui.stdin.take().unwrap();
    let upstream = connect_upstream(&upstream_path, &mut server, MAX_MESSAGE_BYTES)
        .await
        .unwrap();
    let endpoint = directory.path().join("client.sock");
    let listener = bind_endpoint(&endpoint).unwrap();
    let lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    let driver = tokio::spawn(async move {
        let result = serve(
            listener,
            upstream_path,
            upstream,
            &mut server,
            &mut tui,
            lifecycle,
        )
        .await;
        drop(server_input);
        server.wait().await.unwrap();
        result
    });
    let interactions = async {
        let mut client = open_upstream(&endpoint).await.unwrap();
        client
            .send(Message::Text(
                json!({"id": 0, "method": "thread/start", "params": {"cwd": "/work"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let echoed = message_json(client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(echoed["params"]["developerInstructions"], "keep main");
        assert_eq!(echoed["params"]["cwd"], "/work");
        // Requests outside a thread selection keep their exact payload.
        let passthrough = json!({"id": 1, "method": "thread/start",
            "params": {"ephemeral": true}});
        client
            .send(Message::Text(passthrough.to_string().into()))
            .await
            .unwrap();
        assert_eq!(
            message_json(client.next().await.unwrap().unwrap()).unwrap(),
            passthrough
        );
        drop(tui_input);
        driver.await.unwrap().unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), interactions)
        .await
        .unwrap();
    echo_server.abort();
    let _ = echo_server.await;
}

fn os(arguments: &[&str]) -> Vec<OsString> {
    arguments.iter().map(OsString::from).collect()
}

#[test]
fn remote_resume_moves_bypass_permissions_from_the_tui_to_the_thread() {
    // Codex 0.156 exits with "Permission overrides are not supported when
    // resuming a remote task." when the --remote TUI carries them.
    let options = options(&[
        "-c",
        "notify=[]",
        "--dangerously-bypass-approvals-and-sandbox",
        "-c",
        "check_for_update_on_startup=false",
        "resume",
        "01a0c396",
    ]);
    let (tui, permissions) = options.tui_arguments();
    assert_eq!(
        tui,
        os(&[
            "-c",
            "notify=[]",
            "-c",
            "check_for_update_on_startup=false",
            "resume",
            "01a0c396"
        ])
    );
    assert_eq!(
        permissions,
        Some(json!({"approvalPolicy": "never", "sandbox": "danger-full-access"}))
    );
}

#[test]
fn remote_resume_moves_auto_edit_permissions_in_both_flag_forms() {
    let options = options(&[
        "--sandbox",
        "workspace-write",
        "--ask-for-approval=on-request",
        "resume",
        "01a0c396",
    ]);
    let (tui, permissions) = options.tui_arguments();
    assert_eq!(tui, os(&["resume", "01a0c396"]));
    assert_eq!(
        permissions,
        Some(json!({"approvalPolicy": "on-request", "sandbox": "workspace-write"}))
    );
}

#[test]
fn a_new_native_session_keeps_its_permission_flags_on_the_tui() {
    for arguments in [
        &[
            "--dangerously-bypass-approvals-and-sandbox",
            "resume the audit",
        ][..],
        &["-c", "resume", "--sandbox", "read-only", "prompt"][..],
    ] {
        let options = options(arguments);
        assert_eq!(options.tui_arguments(), (os(arguments), None));
    }
}

#[test]
fn resume_permissions_fill_only_the_conversation_thread_resume() {
    let permissions = json!({"approvalPolicy": "never", "sandbox": "danger-full-access"});
    let mut payload = thread_request("thread/resume", json!({"threadId": "t-1"}));
    assert!(apply_resume_permissions(&mut payload, &permissions));
    assert_eq!(payload["params"]["approvalPolicy"], "never");
    assert_eq!(payload["params"]["sandbox"], "danger-full-access");

    let mut unset = thread_request(
        "thread/resume",
        json!({"threadId": "t-1", "approvalPolicy": null}),
    );
    assert!(apply_resume_permissions(&mut unset, &permissions));
    assert_eq!(unset["params"]["approvalPolicy"], "never");

    let mut explicit = thread_request(
        "thread/resume",
        json!({"threadId": "t-1", "sandbox": "read-only"}),
    );
    assert!(apply_resume_permissions(&mut explicit, &permissions));
    assert_eq!(explicit["params"]["sandbox"], "read-only");

    for mut untouched in [
        thread_request("thread/start", json!({})),
        thread_request(
            "thread/resume",
            json!({"threadId": "t-2", "ephemeral": true}),
        ),
        thread_request(
            "thread/resume",
            json!({"threadId": "t-2", "threadSource": "system"}),
        ),
    ] {
        let before = untouched.clone();
        assert!(!apply_resume_permissions(&mut untouched, &permissions));
        assert_eq!(untouched, before);
    }
}

fn readiness_manifest(socket_path: &Path, fence: &SessionFence) -> hmux_host::local_discovery::DiscoveryManifest {
    use hmux_host::local_discovery::{
        ClaimLinkage, DiscoveryManifest, HostLifetimeIdentity, LocalEndpoint, LocalEndpointKind,
        ManifestCommon, ReadyManifest, SessionClass,
    };
    use hmux_session_protocol::{
        AGENT_STATE_REPORT_CAPABILITY, AGENT_STATE_REPORT_CAUSALITY_CAPABILITY, PROTOCOL_V1,
        ProcessProof, RuntimeContext, VersionRange,
    };

    DiscoveryManifest::Ready(ReadyManifest {
        common: ManifestCommon {
            launch_program: None,
            schema_version: 1,
            host_build_version: "fixture-host".into(),
            supported_protocol: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            capabilities: vec![
                "screen_snapshot".into(),
                "live_output".into(),
                AGENT_STATE_REPORT_CAPABILITY.into(),
                AGENT_STATE_REPORT_CAUSALITY_CAPABILITY.into(),
            ],
            lifetime: HostLifetimeIdentity {
                workspace_id: fence.workspace_id.clone(),
                session_id: fence.session_id.clone(),
                runner_principal: fence.runner_principal.clone(),
                runner_instance: fence.runner_instance.clone(),
                channel_epoch: fence.channel_epoch,
            },
            host_instance_id: fence.host_instance_id.clone(),
            provider_id: "codex".into(),
            runtime_context: RuntimeContext::default(),
            claim_linkage: ClaimLinkage {
                claim_id: Some("claim-1".into()),
                kickoff_action_id: None,
            },
            host_process: ProcessProof {
                process_id: 100,
                start_marker: "host-start".into(),
            },
            created_unix_ms: 1,
            session_class: SessionClass::Managed,
            session_name: None,
            retirement_policy: None,
        },
        provider_process: ProcessProof {
            process_id: 101,
            start_marker: "provider-start".into(),
        },
        terminal_epoch: fence.terminal_epoch.clone(),
        ready_output_seq: 1,
        endpoint: LocalEndpoint {
            kind: LocalEndpointKind::UnixSocket,
            address: socket_path.to_string_lossy().into_owned(),
        },
        capability_token: "capability-secret".into(),
        ready_unix_ms: 2,
    })
}

fn serve_one_report_connection(
    mut stream: std::os::unix::net::UnixStream,
    fence: &SessionFence,
    outcome: hmux_session_protocol::AgentStateReportOutcome,
) {
    use hmux_session_protocol::{
        AGENT_STATE_REPORT_CAPABILITY, AGENT_STATE_REPORT_CAUSALITY_CAPABILITY,
        AgentStateReportReceipt, AuthorizationPosture, FrameBody, FrameCodec, FrameLimits,
        HelloAck, LifecycleState, PROTOCOL_V1, ProcessProof, ScreenSnapshot,
        ScreenSnapshotEncoding, WireFrame,
    };

    let codec = FrameCodec::new(FrameLimits::default());
    let FrameBody::Hello(_) = codec.read_from(&mut stream).unwrap().body else {
        panic!("observer must send Hello first");
    };
    let write =
        |stream: &mut std::os::unix::net::UnixStream, frame_id: u64, body: FrameBody| {
            codec
                .write_to(
                    stream,
                    &WireFrame {
                        protocol_version: PROTOCOL_V1,
                        frame_id,
                        body,
                    },
                )
                .unwrap();
        };
    write(
        &mut stream,
        1,
        FrameBody::HelloAck(HelloAck {
            selected_version: PROTOCOL_V1,
            selected_capabilities: vec![
                "screen_snapshot".into(),
                "live_output".into(),
                AGENT_STATE_REPORT_CAPABILITY.into(),
                AGENT_STATE_REPORT_CAUSALITY_CAPABILITY.into(),
            ],
            actual_fence: fence.clone(),
            host_build_version: "fixture-host".into(),
            lifecycle: LifecycleState::Observing,
            host_process: ProcessProof {
                process_id: 100,
                start_marker: "host-start".into(),
            },
            provider_process: Some(ProcessProof {
                process_id: 101,
                start_marker: "provider-start".into(),
            }),
            earliest_retained_output_seq: 1,
            current_output_seq: 1,
            controller_generation: 0,
            authorization_posture: AuthorizationPosture::DaemonAuthorized,
        }),
    );
    write(
        &mut stream,
        2,
        FrameBody::ScreenSnapshot(ScreenSnapshot {
            fence: fence.clone(),
            sequence_through: 1,
            rows: 24,
            columns: 80,
            encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
            controller_input_pending: None,
            semantic_idle_ms: None,
            repaint_bytes: b"ready".to_vec(),
            alternate_screen: false,
            cursor_visible: true,
            truncated: false,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            agent_runtime_state: None,
            provider_conversation_identity: None,
            process_load: None,
            recovered_presentation: None,
            actual_profile: None,
            in_reply_to_request_id: None,
        }),
    );
    let FrameBody::AgentStateReport(report) = codec.read_from(&mut stream).unwrap().body else {
        panic!("observer must send AgentStateReport");
    };
    write(
        &mut stream,
        3,
        FrameBody::AgentStateReportReceipt(AgentStateReportReceipt {
            request_id: report.request_id,
            outcome,
            provider_conversation_identity: None,
        }),
    );
    let _ = codec.read_from(&mut stream);
}

fn spawn_fake_report_host(
    socket_path: PathBuf,
    fence: SessionFence,
    outcomes: Vec<hmux_session_protocol::AgentStateReportOutcome>,
) -> std::thread::JoinHandle<usize> {
    let listener = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
    std::thread::spawn(move || {
        let mut handled = 0usize;
        for outcome in outcomes {
            let (stream, _) = listener.accept().unwrap();
            serve_one_report_connection(stream, &fence, outcome);
            handled += 1;
        }
        handled
    })
}

fn write_sequenced_attach_broker(
    root: &Path,
    responses: &[hmux_runtime_contract::ManagedAttachBrokerResponse],
) -> PathBuf {
    use hmux_runtime_contract::write_managed_attach_response;

    for (index, response) in responses.iter().enumerate() {
        let mut bytes = Vec::new();
        write_managed_attach_response(&mut bytes, response).unwrap();
        fs::write(root.join(format!("response-{index}.bin")), bytes).unwrap();
    }
    fs::write(root.join("count.txt"), "0").unwrap();
    let runtime = root.join("fake-hmux-runtime");
    let last = responses.len() - 1;
    fs::write(
        &runtime,
        format!(
            "#!/bin/sh\n\
             runtime_dir=${{0%/*}}\n\
             count=$(cat \"$runtime_dir/count.txt\")\n\
             next=$((count + 1))\n\
             printf '%s' \"$next\" > \"$runtime_dir/count.txt\"\n\
             idx=$count\n\
             if [ \"$idx\" -gt {last} ]; then idx={last}; fi\n\
             cat \"$runtime_dir/response-$idx.bin\"\n\
             cat >/dev/null\n"
        ),
    )
    .unwrap();
    let mut permissions = runtime.metadata().unwrap().permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&runtime, permissions).unwrap();
    runtime
}

#[tokio::test]
async fn readiness_report_retries_when_host_initially_returns_dropped_exited() {
    use hmux_runtime_contract::{ManagedAttachBrokerResponse, ManagedAttachReceipt};
    use hmux_session_protocol::AgentStateReportOutcome as ProtocolOutcome;

    let directory = tempfile::Builder::new()
        .prefix("dcr-native-")
        .tempdir_in("/tmp")
        .unwrap();
    let socket_path = directory.path().join("host.sock");
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    let manifest = readiness_manifest(&socket_path, &lifecycle.fence);
    let prepared = ManagedAttachBrokerResponse::prepared(
        ManagedAttachReceipt::new(
            "txn-1",
            &lifecycle.fence.session_id,
            &lifecycle.fence.workspace_id,
            manifest,
            "proof-1",
        )
        .unwrap(),
    );
    let runtime = write_sequenced_attach_broker(directory.path(), &[prepared]);
    lifecycle.reporter = ManagedAgentStateReporter::new(&runtime, directory.path());
    let host = spawn_fake_report_host(
        socket_path,
        lifecycle.fence.clone(),
        vec![ProtocolOutcome::DroppedExited, ProtocolOutcome::Applied],
    );

    let initialize = json!({"id": 1, "method": "initialize", "params": {}});
    lifecycle.client(1, &initialize).await.unwrap();
    let ready = json!({"id": 1, "result": {}});
    lifecycle
        .provider(1, &ready)
        .await
        .expect("readiness must retry transient DroppedExited until Applied");

    assert_eq!(host.join().unwrap(), 2);
}

#[tokio::test]
async fn readiness_report_waits_and_retries_while_host_is_starting() {
    use hmux_runtime_contract::{ManagedAttachBrokerResponse, ManagedAttachReceipt};
    use hmux_session_protocol::AgentStateReportOutcome as ProtocolOutcome;

    let directory = tempfile::Builder::new()
        .prefix("dcr-native-")
        .tempdir_in("/tmp")
        .unwrap();
    let socket_path = directory.path().join("host.sock");
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    let manifest = readiness_manifest(&socket_path, &lifecycle.fence);
    let refused = ManagedAttachBrokerResponse::refused(
        "hmux_managed_attach_unavailable",
        "managed session is not ready",
    );
    let prepared = ManagedAttachBrokerResponse::prepared(
        ManagedAttachReceipt::new(
            "txn-ready",
            &lifecycle.fence.session_id,
            &lifecycle.fence.workspace_id,
            manifest,
            "proof-ready",
        )
        .unwrap(),
    );
    let runtime =
        write_sequenced_attach_broker(directory.path(), &[refused.clone(), refused, prepared]);
    lifecycle.reporter = ManagedAgentStateReporter::new(&runtime, directory.path());
    let host = spawn_fake_report_host(
        socket_path,
        lifecycle.fence.clone(),
        vec![ProtocolOutcome::Applied],
    );

    let initialize = json!({"id": 1, "method": "initialize", "params": {}});
    lifecycle.client(1, &initialize).await.unwrap();
    let ready = json!({"id": 1, "result": {}});
    lifecycle
        .provider(1, &ready)
        .await
        .expect("readiness must retry while the Host transitions from Starting to Ready");

    assert_eq!(host.join().unwrap(), 1);
    assert_eq!(
        fs::read_to_string(directory.path().join("count.txt")).unwrap(),
        "3"
    );
}

#[tokio::test]
async fn readiness_report_waits_for_starting_manifest_to_publish_ready() {
    use hmux_host::local_discovery::{DiscoveryKey, DiscoveryRoot, StartingManifest};
    use hmux_runtime_contract::{ManagedAttachBrokerResponse, ManagedAttachReceipt};
    use hmux_session_protocol::AgentStateReportOutcome as ProtocolOutcome;

    let directory = tempfile::Builder::new()
        .prefix("dcr-native-")
        .tempdir_in("/tmp")
        .unwrap();
    let discovery_path = directory.path().join("discovery");
    let socket_path = directory.path().join("host.sock");
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    lifecycle.discovery_root = Some(discovery_path.clone());
    let manifest = readiness_manifest(&socket_path, &lifecycle.fence);
    let hmux_host::local_discovery::DiscoveryManifest::Ready(ready_manifest) = manifest.clone()
    else {
        unreachable!();
    };
    let root = DiscoveryRoot::create(&discovery_path).unwrap();
    let key = DiscoveryKey::new(
        &lifecycle.fence.workspace_id,
        &lifecycle.fence.session_id,
        &lifecycle.fence.runner_instance,
        lifecycle.fence.channel_epoch,
    )
    .unwrap();
    let discovery = root.session(key).unwrap();
    let lock = discovery.acquire_lifetime_lock().unwrap();
    discovery
        .publish_starting(
            &lock,
            StartingManifest {
                common: ready_manifest.common.clone(),
                starting_unix_ms: 1,
            },
        )
        .unwrap();

    let prepared = ManagedAttachBrokerResponse::prepared(
        ManagedAttachReceipt::new(
            "txn-starting",
            &lifecycle.fence.session_id,
            &lifecycle.fence.workspace_id,
            manifest,
            "proof-starting",
        )
        .unwrap(),
    );
    let runtime = write_sequenced_attach_broker(directory.path(), &[prepared]);
    lifecycle.reporter = ManagedAgentStateReporter::new(&runtime, directory.path())
        .with_discovery_root(&discovery_path);
    let host = spawn_fake_report_host(
        socket_path,
        lifecycle.fence.clone(),
        vec![ProtocolOutcome::Applied],
    );

    // Publish Ready shortly after initialize arrives, proving the driver waits
    // while the manifest is Starting instead of invoking the broker early.
    let publisher = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        discovery.publish_ready(&lock, ready_manifest).unwrap();
        lock
    });

    let initialize = json!({"id": 1, "method": "initialize", "params": {}});
    lifecycle.client(1, &initialize).await.unwrap();
    let ready = json!({"id": 1, "result": {}});
    lifecycle
        .provider(1, &ready)
        .await
        .expect("readiness must wait for Starting -> Ready before calling broker");

    let _lock = publisher.await.unwrap();
    assert_eq!(host.join().unwrap(), 1);
    assert_eq!(
        fs::read_to_string(directory.path().join("count.txt")).unwrap(),
        "1"
    );
}

#[tokio::test]
async fn readiness_report_still_fails_closed_after_retry_budget_expires() {
    use hmux_runtime_contract::{ManagedAttachBrokerResponse, ManagedAttachReceipt};
    use hmux_session_protocol::AgentStateReportOutcome as ProtocolOutcome;
    use std::sync::atomic::{AtomicBool, Ordering};

    let directory = tempfile::Builder::new()
        .prefix("dcr-native-")
        .tempdir_in("/tmp")
        .unwrap();
    let socket_path = directory.path().join("host.sock");
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    lifecycle.readiness_timeout = Duration::from_millis(600);
    let manifest = readiness_manifest(&socket_path, &lifecycle.fence);
    let prepared = ManagedAttachBrokerResponse::prepared(
        ManagedAttachReceipt::new(
            "txn-exited",
            &lifecycle.fence.session_id,
            &lifecycle.fence.workspace_id,
            manifest,
            "proof-exited",
        )
        .unwrap(),
    );
    let runtime = write_sequenced_attach_broker(directory.path(), &[prepared]);
    lifecycle.reporter = ManagedAgentStateReporter::new(&runtime, directory.path());
    let stop = Arc::new(AtomicBool::new(false));
    let host = {
        let listener = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let fence = lifecycle.fence.clone();
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut handled = 0usize;
            while let Ok((stream, _)) = listener.accept() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                serve_one_report_connection(stream, &fence, ProtocolOutcome::DroppedExited);
                handled += 1;
            }
            handled
        })
    };

    let initialize = json!({"id": 1, "method": "initialize", "params": {}});
    lifecycle.client(1, &initialize).await.unwrap();
    let ready = json!({"id": 1, "result": {}});
    let error = lifecycle
        .provider(1, &ready)
        .await
        .expect_err("persistent DroppedExited must still fail closed after the retry budget");
    assert_eq!(error.reason, "native_readiness_unavailable");
    stop.store(true, Ordering::SeqCst);
    let _ = std::os::unix::net::UnixStream::connect(&socket_path);
    assert!(host.join().unwrap() >= 2);
}
