use crate::driver::native::lifecycle::Lifecycle;
use crate::driver::native::*;
use crate::driver::*;
#[cfg(unix)]
use crate::fixture_stream::accepted;
use futures_util::{SinkExt, StreamExt};
use hmux_client::{ManagedAgentStateReporter, ManagedAttachRequest, ReportWait, SessionFence};
use serde_json::{Value, json};
use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
#[cfg(windows)]
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
#[cfg(unix)]
use {
    dure_backend_client::local_stream::LocalStream,
    std::{fs, os::unix::fs::PermissionsExt, process::Stdio},
    tokio::{
        process::{Child, Command},
        task::JoinSet,
    },
    tokio_tungstenite::accept_async_with_config,
};

#[cfg(unix)]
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

#[cfg(unix)]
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
                    let stream = accepted(&listener).await;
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

#[cfg(unix)]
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
                    let stream = accepted(&listener).await;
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
fn private_directory(mode: u32) -> tempfile::TempDir {
    // Under /tmp so a 64-hex socket name stays within the Unix path limit.
    let directory = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(mode)).unwrap();
    directory
}

// Tokio's socket2 wrapper lets the test separate bind from listen, unlike
// UnixListener::bind. The first poll must see a socket that refuses connects.
#[cfg(unix)]
fn bound_socket(path: &Path) -> tokio::net::UnixSocket {
    let socket = tokio::net::UnixSocket::new_stream().unwrap();
    socket.bind(path).unwrap();
    socket
}

#[cfg(unix)]
async fn listen_after_refusal(path: &Path, daemon: &Path, socket: tokio::net::UnixSocket) {
    let (mut child, input) = readiness_child();
    {
        let connection = connect_upstream_in(path, &mut child, daemon, MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        let first = futures_util::poll!(&mut connection);
        assert!(first.is_pending(), "bind alone is not readiness: {first:?}");
        let listener = socket.listen(1).unwrap();
        tokio::time::advance(UPSTREAM_READY_INTERVAL).await;
        let (accepted, connected) = tokio::join!(
            async {
                let (stream, _) = listener.accept().await.unwrap();
                accept_async_with_config(stream, Some(websocket_configuration())).await
            },
            connection
        );
        accepted.unwrap();
        connected.unwrap();
    }
    drop(input);
    child.wait().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn upstream_refusal_before_listen_retries_the_owned_socket() {
    let directory = private_directory(0o700);
    let path = directory.path().join("server.sock");
    listen_after_refusal(&path, directory.path(), bound_socket(&path)).await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn upstream_refusal_before_listen_retries_the_rendezvous_socket() {
    let directory = private_directory(0o700);
    let daemon = private_directory(0o700);
    let alias = directory.path().join("server.sock");
    let physical = codex_protected_socket_path(&alias, daemon.path()).unwrap();
    let socket = bound_socket(&physical);
    std::os::unix::fs::symlink(&physical, &alias).unwrap();
    listen_after_refusal(&alias, daemon.path(), socket).await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn upstream_refusal_rechecks_rendezvous_permissions() {
    let directory = private_directory(0o700);
    let daemon = private_directory(0o700);
    let alias = directory.path().join("server.sock");
    let physical = codex_protected_socket_path(&alias, daemon.path()).unwrap();
    let _socket = bound_socket(&physical);
    std::os::unix::fs::symlink(&physical, &alias).unwrap();
    let (mut child, input) = readiness_child();
    {
        let connection = connect_upstream_in(&alias, &mut child, daemon.path(), MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        assert!(futures_util::poll!(&mut connection).is_pending());
        fs::set_permissions(daemon.path(), fs::Permissions::from_mode(0o755)).unwrap();
        tokio::time::advance(UPSTREAM_READY_INTERVAL).await;
        assert_eq!(
            connection.await.unwrap_err().reason,
            "upstream_socket_unsafe"
        );
    }
    drop(input);
    child.wait().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn upstream_refusal_stops_at_the_original_deadline() {
    let directory = private_directory(0o700);
    let path = directory.path().join("server.sock");
    let _socket = bound_socket(&path);
    let (mut child, input) = readiness_child();
    {
        let connection = connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES);
        tokio::pin!(connection);
        assert!(futures_util::poll!(&mut connection).is_pending());
        tokio::time::advance(UPSTREAM_READY_TIMEOUT - UPSTREAM_READY_INTERVAL).await;
        assert!(futures_util::poll!(&mut connection).is_pending());
        tokio::time::advance(UPSTREAM_READY_INTERVAL).await;
        let std::task::Poll::Ready(result) = futures_util::poll!(&mut connection) else {
            panic!("refusals must not extend the readiness deadline");
        };
        assert_eq!(result.unwrap_err().reason, "upstream_readiness_failed");
    }
    drop(input);
    child.wait().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn upstream_refusal_stops_when_the_server_exits() {
    let directory = private_directory(0o700);
    let path = directory.path().join("server.sock");
    let _socket = bound_socket(&path);
    let (mut child, input) = readiness_child();
    let connection = connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES);
    tokio::pin!(connection);
    assert!(futures_util::poll!(&mut connection).is_pending());
    drop(input);
    let result = tokio::time::timeout(Duration::from_secs(5), connection)
        .await
        .unwrap();
    assert_eq!(result.unwrap_err().reason, "upstream_exited");
}

#[cfg(unix)]
#[tokio::test]
async fn upstream_refusal_of_the_websocket_handshake_is_final() {
    use tokio::io::AsyncWriteExt;

    let directory = private_directory(0o700);
    let path = directory.path().join("server.sock");
    let listener = bind_endpoint(&path).unwrap();
    let (mut child, input) = readiness_child();
    let ((), result) = tokio::join!(
        async {
            let mut stream = accepted(&listener).await;
            stream
                .write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n")
                .await
                .unwrap();
        },
        tokio::time::timeout(
            Duration::from_secs(5),
            connect_upstream(&path, &mut child, MAX_MESSAGE_BYTES)
        )
    );
    drop(input);
    child.wait().await.unwrap();
    assert_eq!(
        result.unwrap().unwrap_err().reason,
        "upstream_handshake_failed"
    );
}

#[cfg(unix)]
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
            let stream = accepted(&listener).await;
            accept_async_with_config(stream, Some(websocket_configuration())).await
        },
        connect_upstream_in(&alias, &mut child, daemon.path(), MAX_MESSAGE_BYTES)
    );
    accepted.unwrap();
    drop(input);
    child.wait().await.unwrap();
    connected.expect("the deterministic Codex alias must connect to its protected socket");
}

#[cfg(unix)]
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

#[cfg(unix)]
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
    // An absolute path names its drive on Windows.
    let [runtime, codex] = if cfg!(windows) {
        ["C:/fixture/runtime", "C:/fixture/codex"]
    } else {
        ["/fixture/runtime", "/fixture/codex"]
    };
    Options::parse(
        ["--runtime", runtime, "--", codex]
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
        cwd: directory.to_path_buf(),
        config_read_timeout: Duration::from_millis(500),
        guidance,
        resume_permissions: None,
        reporter: ManagedAgentStateReporter::new("/usr/bin/false", directory, ReportWait::OneTry)
            .with_discovery_root(directory.join("discovery")),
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

#[cfg(unix)]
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
                    let stream = accepted.unwrap().check().await.unwrap();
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
        let mut stalled = LocalStream::connect(&endpoint).await.unwrap();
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

async fn socket_pair() -> (Socket, Socket) {
    use tokio_tungstenite::tungstenite::protocol::Role;

    let (client, server) = crate::fixture_stream::pair().await;
    (
        Socket::from_raw_socket(client, Role::Client, None).await,
        Socket::from_raw_socket(server, Role::Server, None).await,
    )
}

async fn run_relay(
    lifecycle: ManagedLifecycle,
    exchange: impl AsyncFnOnce(Socket, Socket),
) -> Result<(), CodexConnectionDriverError> {
    let (client, downstream) = socket_pair().await;
    let (upstream, server) = socket_pair().await;
    let lifecycle = tokio::sync::Mutex::new(lifecycle);
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(
            relay(upstream, downstream, 1, &lifecycle),
            exchange(client, server),
        );
        result
    })
    .await
    .expect("the relay must make progress")
}

async fn receive(socket: &mut Socket) -> Message {
    socket.next().await.unwrap().unwrap()
}

async fn send_json(socket: &mut Socket, payload: &Value) {
    socket
        .send(Message::text(payload.to_string()))
        .await
        .unwrap();
}

async fn expect_config_read(server: &mut Socket, sequence: u64, cwd: &Path) -> String {
    let id = format!("dure/native-config/{sequence}");
    assert_eq!(
        message_json(receive(server).await).unwrap(),
        json!({"id": id, "method": "config/read", "params": {"cwd": cwd, "includeLayers": false}})
    );
    id
}

#[tokio::test]
async fn relay_reads_config_for_each_conversation_and_keeps_the_reply_private() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    lifecycle.resume_permissions = Some(json!({"sandbox": "workspace-write"}));
    let project = directory.path().join("project");
    run_relay(lifecycle, async |mut client, mut server| {
        for (sequence, method, params, cwd) in [
            (
                1,
                "thread/start",
                json!({"cwd": project}),
                project.as_path(),
            ),
            (
                2,
                "thread/resume",
                json!({"threadId": "t-1"}),
                directory.path(),
            ),
        ] {
            let mut request = thread_request(method, params);
            request["id"] = json!(sequence);
            client
                .send(Message::binary(request.to_string().into_bytes()))
                .await
                .unwrap();
            let id = expect_config_read(&mut server, sequence, cwd).await;
            // Notifications still flow while the client request waits for config.
            let event = Message::text(r#"{"method":"fixture/busy"}"#);
            server.send(event.clone()).await.unwrap();
            assert_eq!(receive(&mut client).await, event);
            let result = json!({"config": {"developer_instructions": "personal rules"}});
            send_json(&mut server, &json!({"id": id, "result": result})).await;
            let forwarded = receive(&mut server).await;
            assert!(forwarded.is_binary());
            request["params"]["developerInstructions"] = json!("personal rules\n\nkeep main");
            if method == "thread/resume" {
                request["params"]["sandbox"] = json!("workspace-write");
            }
            assert_eq!(message_json(forwarded).unwrap(), request);
            let notification = Message::text(r#"{"method":"fixture/ready"}"#);
            server.send(notification.clone()).await.unwrap();
            assert_eq!(receive(&mut client).await, notification);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn absent_null_and_empty_instructions_leave_no_leading_separator() {
    let directory = tempfile::tempdir().unwrap();
    let lifecycle = managed_lifecycle(directory.path(), Some("Use PowerShell.".into()));
    run_relay(lifecycle, async |mut client, mut server| {
        for (sequence, params, config) in [
            (1, json!({}), json!({})),
            (
                2,
                json!({"developerInstructions": null}),
                json!({"developer_instructions": null}),
            ),
            (
                3,
                json!({"developerInstructions": "", "cwd": ""}),
                json!({"developer_instructions": ""}),
            ),
        ] {
            let mut request = thread_request("thread/start", params);
            request["id"] = json!(sequence);
            send_json(&mut client, &request).await;
            let id = expect_config_read(&mut server, sequence, directory.path()).await;
            let reply = json!({"id": id, "result": {"config": config}});
            send_json(&mut server, &reply).await;
            request["params"]["developerInstructions"] = json!("Use PowerShell.");
            let forwarded = receive(&mut server).await;
            assert!(forwarded.is_text());
            assert_eq!(message_json(forwarded).unwrap(), request);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unanswered_config_preserves_fifo_and_permissions_and_late_replies_stay_private() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    lifecycle.config_read_timeout = Duration::from_millis(50);
    lifecycle.resume_permissions = Some(json!({"approvalPolicy": "never"}));
    run_relay(lifecycle, async |mut client, mut server| {
        let start = Message::text(r#"{ "id": 1, "method": "thread/start", "params": {} }"#);
        let mut resume = thread_request("thread/resume", json!({"threadId": "t-1"}));
        client.send(start.clone()).await.unwrap();
        send_json(&mut client, &resume).await;
        let first = expect_config_read(&mut server, 1, directory.path()).await;
        assert_eq!(receive(&mut server).await, start);
        let second = expect_config_read(&mut server, 2, directory.path()).await;
        let late =
            |id: String| Message::text(json!({"id": id, "result": {"config": {}}}).to_string());
        server.send(late(first)).await.unwrap();
        resume["params"]["approvalPolicy"] = json!("never");
        assert_eq!(message_json(receive(&mut server).await).unwrap(), resume);
        server.send(late(second)).await.unwrap();
        let notification = Message::text(r#"{"method":"fixture/ready"}"#);
        server.send(notification.clone()).await.unwrap();
        assert_eq!(receive(&mut client).await, notification);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn refused_and_malformed_config_skip_guidance_but_keep_resume_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    lifecycle.resume_permissions = Some(json!({"sandbox": "workspace-write"}));
    run_relay(lifecycle, async |mut client, mut server| {
        for (sequence, mut reply) in [
            (
                1,
                json!({"error": {"code": -32601, "message": "unavailable"}}),
            ),
            (2, json!({})),
            (3, json!({"result": {}})),
            (4, json!({"result": {"config": []}})),
            (
                5,
                json!({"result": {"config": {"developer_instructions": 42}}}),
            ),
        ] {
            let mut resume = thread_request("thread/resume", json!({"threadId": "t-1"}));
            resume["id"] = json!(sequence);
            send_json(&mut client, &resume).await;
            reply["id"] = json!(expect_config_read(&mut server, sequence, directory.path()).await);
            send_json(&mut server, &reply).await;
            resume["params"]["sandbox"] = json!("workspace-write");
            assert_eq!(message_json(receive(&mut server).await).unwrap(), resume);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn config_errors_preserve_original_frames_when_no_permissions_need_filling() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    lifecycle.resume_permissions = Some(json!({"sandbox": "workspace-write"}));
    run_relay(lifecycle, async |mut client, mut server| {
        let start = Message::text(r#"{ "id": 1, "method": "thread/start", "params": {} }"#);
        let resume = Message::binary(
            br#"{ "id": 2, "method": "thread/resume", "params": { "threadId": "t-1", "sandbox": "read-only" } }"#.to_vec(),
        );
        for (sequence, frame) in [(1, start), (2, resume)] {
            client.send(frame.clone()).await.unwrap();
            let id = expect_config_read(&mut server, sequence, directory.path()).await;
            let reply = json!({"id": id, "error": {"code": -32601, "message": "unavailable"}});
            send_json(&mut server, &reply).await;
            assert_eq!(receive(&mut server).await, frame);
        }
    }).await.unwrap();
}

#[tokio::test]
async fn explicit_client_instructions_compose_without_reading_config() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("Use PowerShell.".into()));
    lifecycle.resume_permissions = Some(json!({"approvalPolicy": "never"}));
    run_relay(lifecycle, async |mut client, mut server| {
        for (id, method) in [(1, "thread/start"), (2, "thread/resume")] {
            let mut request = thread_request(
                method,
                json!({"developerInstructions": "client rules\n\nkeep main"}),
            );
            request["id"] = json!(id);
            send_json(&mut client, &request).await;
            request["params"]["developerInstructions"] =
                json!("client rules\n\nkeep main\n\nUse PowerShell.");
            if method == "thread/resume" {
                request["params"]["approvalPolicy"] = json!("never");
            }
            assert_eq!(message_json(receive(&mut server).await).unwrap(), request);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn relay_skips_config_for_side_threads_and_unrelated_or_shapeless_requests() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), Some("keep main".into()));
    lifecycle.resume_permissions = Some(json!({"sandbox": "workspace-write"}));
    run_relay(lifecycle, async |mut client, mut server| {
        for (id, mut request) in [
            thread_request("thread/start", json!({"ephemeral": true})),
            thread_request("thread/start", json!({"threadSource": "system"})),
            thread_request("thread/resume", json!({"ephemeral": true})),
            thread_request("thread/resume", json!({"threadSource": "system"})),
            thread_request("turn/start", json!({})),
            thread_request("thread/start", json!(null)),
            thread_request("thread/resume", json!([])),
            thread_request("thread/start", json!({"developerInstructions": false})),
        ]
        .into_iter()
        .enumerate()
        {
            request["id"] = json!(id);
            let message = Message::text(request.to_string());
            client.send(message.clone()).await.unwrap();
            assert_eq!(receive(&mut server).await, message);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn relay_without_guidance_skips_config_and_still_applies_resume_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let mut lifecycle = managed_lifecycle(directory.path(), None);
    lifecycle.resume_permissions = Some(json!({"sandbox": "workspace-write"}));
    run_relay(lifecycle, async |mut client, mut server| {
        let mut resume = thread_request("thread/resume", json!({"threadId": "t-1"}));
        send_json(&mut client, &resume).await;
        resume["params"]["sandbox"] = json!("workspace-write");
        assert_eq!(message_json(receive(&mut server).await).unwrap(), resume);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn client_cannot_use_reserved_config_request_ids() {
    let directory = tempfile::tempdir().unwrap();
    let lifecycle = managed_lifecycle(directory.path(), None);
    let error = run_relay(lifecycle, async |mut client, mut server| {
        let request = json!({"id": "dure/native-config/1", "method": "config/read", "params": {}});
        send_json(&mut client, &request).await;
        assert!(!matches!(server.next().await, Some(Ok(_))));
    })
    .await
    .unwrap_err();
    assert_eq!(error.reason, "native_request_id_reserved");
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
    assert!(inject_thread_developer_guidance(
        &mut payload,
        "Use PowerShell."
    ));
    assert_eq!(
        payload["params"]["developerInstructions"],
        "user rules\n\nkeep main\n\nUse PowerShell."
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

#[cfg(unix)]
#[tokio::test]
async fn relay_forwards_thread_start_with_the_checkout_guidance() {
    let directory = tempfile::tempdir().unwrap();
    let upstream_path = directory.path().join("server.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let echo_server = tokio::spawn(async move {
        let stream = accepted(&listener).await;
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() {
                break;
            }
            let request = message_json(message.clone()).unwrap();
            let reply = if request["method"] == "config/read" {
                let config = if request["params"]["cwd"] == "/personal" {
                    json!({"developer_instructions": "personal rules"})
                } else {
                    json!({})
                };
                Message::text(
                    json!({"id": request["id"], "result": {"config": config}}).to_string(),
                )
            } else {
                message
            };
            if socket.send(reply).await.is_err() {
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
        let personal = thread_request("thread/start", json!({"cwd": "/personal"}));
        client
            .send(Message::text(personal.to_string()))
            .await
            .unwrap();
        let echoed = message_json(client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(
            echoed["params"]["developerInstructions"],
            "personal rules\n\nkeep main"
        );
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
