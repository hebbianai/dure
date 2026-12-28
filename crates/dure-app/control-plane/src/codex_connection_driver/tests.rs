use super::*;

use crate::fixture_stream::accepted;

#[test]
fn only_known_driver_codes_can_reach_the_launch_detail() {
    use hmux_session_protocol::exit::ProviderExitDiagnostic;

    let diagnostic =
        |text| ProviderExitDiagnostic::from_stderr_tail(None, None, text, false, str::to_owned);
    let mut known = diagnostic("upstream_connect_failed");
    assert_eq!(
        CodexConnectionDriverError::launch_detail(&known).as_deref(),
        Some("dure_codex_connection_driver_upstream_connect_failed")
    );
    known.stderr_truncated = true;
    assert_eq!(CodexConnectionDriverError::launch_detail(&known), None);
    for text in [
        "upstream_unknown",
        "upstream_connect_failed\nPRIVATE",
        "/private/socket",
    ] {
        assert_eq!(
            CodexConnectionDriverError::launch_detail(&diagnostic(text)),
            None
        );
    }
}

#[test]
fn large_provider_messages_keep_read_work_bounded_under_partial_reads() {
    use std::io::{self, Cursor, Read, Write};
    use tokio_tungstenite::tungstenite::{WebSocket, protocol::Role};

    struct PartialReads {
        source: Cursor<Vec<u8>>,
        largest_read_buffer: usize,
        offered_bytes: usize,
    }
    impl Read for PartialReads {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.largest_read_buffer = self.largest_read_buffer.max(buffer.len());
            self.offered_bytes += buffer.len();
            let chunk = buffer.len().min(4096);
            self.source.read(&mut buffer[..chunk])
        }
    }
    impl Write for PartialReads {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // A large unmasked provider frame arrives in socket-sized chunks. Count
    // the memory prepared for Read instead of asserting a flaky time limit.
    let payload = vec![b'x'; 8 * 1024 * 1024];
    let mut wire = vec![0x82, 127];
    wire.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    wire.extend_from_slice(&payload);
    // The following small message must also survive the large transfer.
    wire.extend_from_slice(&[0x81, 2, b'o', b'k']);
    let configuration = websocket_configuration();
    let mut socket = WebSocket::from_raw_socket(
        PartialReads {
            source: Cursor::new(wire),
            largest_read_buffer: 0,
            offered_bytes: 0,
        },
        Role::Client,
        Some(configuration),
    );
    let started = std::time::Instant::now();
    assert_eq!(
        socket.read().unwrap(),
        Message::Binary(payload.clone().into())
    );
    assert_eq!(socket.read().unwrap(), Message::Text("ok".into()));
    let observed = socket.get_ref();
    eprintln!(
        "large provider read: payload={} offered={} largest={} elapsed_ms={}",
        payload.len(),
        observed.offered_bytes,
        observed.largest_read_buffer,
        started.elapsed().as_millis(),
    );
    assert!(
        observed.largest_read_buffer <= configuration.read_buffer_size,
        "partial reads must not repeatedly initialize the entire large message allocation: {}",
        observed.largest_read_buffer,
    );
}

async fn request(socket: &mut Socket, id: u64, method: &str) -> Value {
    socket
        .send(Message::Text(
            json!({"id": id, "method": method, "params": {}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply = message_json(reply).unwrap();
    assert_eq!(reply["id"], id);
    assert!(reply.get("error").is_none(), "{reply}");
    reply["result"].clone()
}

async fn initialized_client(endpoint: &Path) -> Socket {
    let mut socket = tokio::time::timeout(Duration::from_secs(5), open_upstream(endpoint))
        .await
        .expect("the existing driver must accept the next client")
        .expect("an abandoned auxiliary client must not terminate the driver");
    request(&mut socket, 1, "initialize").await;
    socket
        .send(Message::Text(
            json!({"method": "initialized"}).to_string().into(),
        ))
        .await
        .unwrap();
    socket
}

#[tokio::test]
async fn abandoned_queued_handshake_preserves_provider_and_next_ui_connection() {
    let directory = tempfile::tempdir().unwrap();
    let upstream_path = crate::fixture_stream::endpoint(directory.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(directory.path(), "app.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let server = tokio::spawn(async move {
        let stream = accepted(&listener).await;
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        let mut calls = 0;
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() {
                break;
            }
            let message = message_json(message).unwrap();
            let Some(id) = message.get("id") else {
                continue;
            };
            let result = if message["method"] == "initialize" {
                json!({"userAgent": "structured-driver-fixture"})
            } else {
                calls += 1;
                json!({"calls": calls})
            };
            socket
                .send(Message::Text(
                    json!({"id": id, "result": result}).to_string().into(),
                ))
                .await
                .unwrap();
        }
    });
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from("/bin/cat"),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let mut first = initialized_client(&endpoint).await;
    assert_eq!(request(&mut first, 2, "fixture/probe").await["calls"], 1);

    // This peer is queued behind the still-connected UI and never initializes.
    drop(LocalStream::connect(&endpoint).await.unwrap());
    assert_eq!(request(&mut first, 3, "fixture/probe").await["calls"], 2);
    first.close(None).await.unwrap();
    drop(first);

    let mut next = initialized_client(&endpoint).await;
    assert_eq!(request(&mut next, 2, "fixture/probe").await["calls"], 3);
    assert!(!driver.is_finished());
    next.close(None).await.unwrap();
    drop(next);
    drop(input);
    let exit = tokio::time::timeout(Duration::from_secs(5), driver)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(exit.reason, "upstream_exited");
    server.abort();
    if let Err(error) = server.await {
        assert!(error.is_cancelled());
    }
}

/// A backend that lets go of the driver's connection loses no word of an
/// answer that streams on (#2467): what the driver sent before it took the
/// backend's Close reaches that backend, and the driver keeps the rest for
/// the next one, which gets each word once. A backend that ended without
/// letting go lost the words in flight to it.
#[tokio::test]
async fn a_backend_that_lets_go_loses_no_word_between_it_and_the_next() {
    use crate::json_rpc_socket_client::{ConnectionEnd, JsonRpcSocketClient};

    const WORDS: usize = 2000;
    let directory = tempfile::tempdir().unwrap();
    let upstream_path = crate::fixture_stream::endpoint(directory.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(directory.path(), "app.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let server = tokio::spawn(async move {
        let stream = accepted(&listener).await;
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        while let Some(Ok(message)) = socket.next().await {
            let message = message_json(message).unwrap();
            let Some(id) = message.get("id") else {
                continue;
            };
            let start = message["method"] == "fixture/start";
            let result = if start {
                json!({})
            } else {
                json!({"userAgent": "structured-driver-fixture"})
            };
            socket
                .send(Message::Text(
                    json!({"id": id, "result": result}).to_string().into(),
                ))
                .await
                .unwrap();
            if start {
                break;
            }
        }
        for index in 1..=WORDS {
            let delta = json!({"method": "item/agentMessage/delta", "params": {"delta": index}});
            socket
                .send(Message::Text(delta.to_string().into()))
                .await
                .unwrap();
        }
        std::future::pending::<()>().await;
    });
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from("/bin/cat"),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let initialized = async |endpoint: &Path| {
        let (client, incoming) = JsonRpcSocketClient::connect(endpoint, Default::default())
            .await
            .unwrap();
        client.request("initialize", json!({})).await.unwrap();
        client.notify("initialized", json!({})).await.unwrap();
        (client, incoming)
    };

    let (first, mut incoming) = initialized(&endpoint).await;
    first.request("fixture/start", json!({})).await.unwrap();
    let mut words = Vec::new();
    while words.len() < 100 {
        words.push(incoming.recv().await.unwrap().params["delta"].clone());
    }
    first.detach();
    while let Some(event) = incoming.recv().await {
        words.push(event.params["delta"].clone());
    }
    assert_eq!(first.ended().await, ConnectionEnd::Detached);
    assert!(
        words.len() < WORDS,
        "the answer must still stream at the hand-over"
    );

    let (next, mut incoming) = initialized(&endpoint).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while words.last() != Some(&json!(WORDS)) {
            words.push(incoming.recv().await.unwrap().params["delta"].clone());
        }
    })
    .await
    .expect("the next backend gets the rest of the answer");
    assert_eq!(
        words,
        (1..=WORDS).map(|index| json!(index)).collect::<Vec<_>>()
    );
    drop((next, incoming));
    drop(input);
    driver.abort();
    server.abort();
}

/// A message from Codex larger than a client reads ended the driver and its
/// Codex, cutting the turn in it (#3099: a whole history in one reply). The
/// driver refuses such a reply to its request, refuses such a request of
/// Codex's to Codex, drops such a notification, tells the backend of each,
/// and runs on.
#[tokio::test]
async fn a_message_from_codex_too_large_to_pass_on_is_refused_and_the_driver_runs_on() {
    use crate::json_rpc_socket_client::JsonRpcSocketClient;

    let directory = tempfile::tempdir().unwrap();
    let upstream_path = crate::fixture_stream::endpoint(directory.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(directory.path(), "app.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let (refused, mut refusal) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let stream = accepted(&listener).await;
        // After each write tungstenite moves what it has left to send to the
        // front of its buffer, and a Unix socket on macOS takes 8 KiB a
        // write: the three messages here moved some 768 GiB, past the
        // request's 30 s on a hosted Mac (#2862). Share the driver's larger
        // send buffer so large fixture messages write in MiB chunks (#3442).
        enlarge_send_buffer(&stream);
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        let large = "x".repeat(MAX_MESSAGE_BYTES + 1);
        while let Some(Ok(message)) = socket.next().await {
            let message = message_json(message).unwrap();
            if message["id"] == 900 {
                refused.send(message).unwrap();
                continue;
            }
            let Some(id) = message.get("id") else {
                continue;
            };
            let reply = match message["method"].as_str() {
                Some("fixture/large") => {
                    for asked in [
                        json!({"method": "item/completed", "params": {"text": large}}),
                        json!({"id": 900, "method": "item/tool/call", "params": {"text": large}}),
                    ] {
                        socket
                            .send(Message::Text(asked.to_string().into()))
                            .await
                            .unwrap();
                    }
                    json!({"id": id, "result": {"text": large}})
                }
                _ => json!({"id": id, "result": {"userAgent": "structured-driver-fixture"}}),
            };
            socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
        }
    });
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from("/bin/cat"),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let (client, mut incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
        .await
        .unwrap();
    client.request("initialize", json!({})).await.unwrap();
    client.notify("initialized", json!({})).await.unwrap();

    let error = client
        .request("fixture/large", json!({}))
        .await
        .unwrap_err();

    assert_eq!(error.code, "request_failed_-32603", "{error:?}");
    assert_eq!(error.detail, TOO_LARGE);
    let answered = tokio::time::timeout(Duration::from_secs(10), refusal.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answered["error"]["message"], TOO_LARGE, "{answered}");
    // The backend is told what was refused, by kind, method and size, and
    // is passed on nothing it held.
    let mut told = Vec::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_millis(500), incoming.recv()).await
    {
        told.push((
            event.method,
            event.params["kind"].clone(),
            event.params["method"].clone(),
            event.params["bytes"].as_u64() > Some(MAX_MESSAGE_BYTES as u64),
        ));
    }
    let refused = |kind: &str, method: Value| {
        (
            UPSTREAM_REFUSED_METHOD.to_owned(),
            json!(kind),
            method,
            true,
        )
    };
    assert_eq!(
        told,
        vec![
            refused("notification", json!("item/completed")),
            refused("request", json!("item/tool/call")),
            refused("reply", Value::Null),
        ],
    );
    client.request("fixture/next", json!({})).await.unwrap();
    assert!(!driver.is_finished());
    drop((client, incoming, input));
    driver.abort();
    server.abort();
}

/// A large reply under the 64 MiB limit passes through the driver intact and
/// promptly on macOS without hitting tungstenite's O(N^2) 8 KiB send-buffer
/// drain stall (#3442).
#[tokio::test]
async fn a_large_message_under_the_limit_passes_through_the_driver_intact() {
    use crate::json_rpc_socket_client::JsonRpcSocketClient;

    const LARGE_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let upstream_path = crate::fixture_stream::endpoint(directory.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(directory.path(), "app.sock");
    let listener = bind_endpoint(&upstream_path).unwrap();
    let expected = "a".repeat(LARGE_PAYLOAD_BYTES);
    let server_payload = expected.clone();
    let server = tokio::spawn(async move {
        let stream = accepted(&listener).await;
        enlarge_send_buffer(&stream);
        let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .unwrap();
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() {
                break;
            }
            let message = message_json(message).unwrap();
            let Some(id) = message.get("id") else {
                continue;
            };
            let reply = match message["method"].as_str() {
                Some("fixture/large-under-limit") => {
                    json!({"id": id, "result": {"text": server_payload}})
                }
                Some("fixture/next") => json!({"id": id, "result": {"ok": true}}),
                _ => json!({"id": id, "result": {"userAgent": "structured-driver-fixture"}}),
            };
            socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
        }
    });
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from("/bin/cat"),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let (client, incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
        .await
        .unwrap();
    client.request("initialize", json!({})).await.unwrap();
    client.notify("initialized", json!({})).await.unwrap();

    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        client.request("fixture/large-under-limit", json!({})),
    )
    .await
    .expect("large reply under the limit should pass through without stalling")
    .unwrap();
    assert_eq!(reply["text"].as_str().unwrap().len(), LARGE_PAYLOAD_BYTES);
    assert_eq!(reply["text"].as_str().unwrap(), expected);

    let next = client.request("fixture/next", json!({})).await.unwrap();
    assert_eq!(next["ok"], true);
    assert!(!driver.is_finished());
    drop((client, incoming, input));
    driver.abort();
    server.abort();
}

/// A backend update reattaches a Chat whose Codex started its thread. The
/// backend reopens the thread with its history left to pages, which Codex
/// answers for a thread it runs. The driver's attach refreshed such a thread
/// with every turn in one message, which a long thread carried past what the
/// driver reads: the driver ended, and its Codex with it, in the middle of a
/// turn (#3099). Before the thread's first turn Codex has nothing to resume,
/// and the driver answers with the start it holds. Any other refusal fails
/// the attach rather than going through the driver.
#[tokio::test]
async fn a_reattached_chat_leaves_its_started_threads_history_to_pages() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::codex_connection_driver_protocol::thread_attach_params;
    use crate::json_rpc_socket_client::JsonRpcSocketClient;
    use crate::managed_provider_connection::AttachLogin;
    use crate::provider_turn_settings::ProviderTurnSettings;
    use crate::timeline_bridge_test_support::conversation_fixture;

    let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
    let upstream_path = crate::fixture_stream::endpoint(temporary.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
    let cwd = temporary.path().to_string_lossy().into_owned();
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let refusing = Arc::new(AtomicBool::new(false));
    let listener = bind_endpoint(&upstream_path).unwrap();
    let server = {
        let (asked, refusing, cwd) = (Arc::clone(&asked), Arc::clone(&refusing), cwd.clone());
        tokio::spawn(async move {
            let stream = accepted(&listener).await;
            let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
                .await
                .unwrap();
            let mut saved = false;
            while let Some(Ok(message)) = socket.next().await {
                let message = message_json(message).unwrap();
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let method = message["method"].as_str().unwrap_or_default();
                let params = &message["params"];
                let thread = json!({ "id": "thread-history", "turns": [] });
                let result = match method {
                    "initialize" => json!({ "userAgent": "structured-driver-fixture" }),
                    "account/read" => json!({ "account": { "type": "apiKey" } }),
                    "config/read" => json!({ "config": {} }),
                    "thread/start" => json!({ "thread": thread, "cwd": cwd }),
                    "thread/resume" if refusing.load(Ordering::SeqCst) => json!(null),
                    "thread/resume" if saved => json!({
                        "thread": thread,
                        "cwd": cwd,
                        "turnsBackwardsCursor": "turn-1",
                    }),
                    "thread/resume" => json!(null),
                    "thread/read" => json!({ "thread": thread }),
                    "thread/turns/list" => json!({ "data": [], "nextCursor": null }),
                    "turn/start" => {
                        saved = true;
                        json!({ "turn": { "id": "turn-1", "status": "inProgress", "items": [] } })
                    }
                    _ => json!(null),
                };
                if matches!(method, "thread/start" | "thread/resume" | "thread/read") {
                    asked.lock().unwrap().push(format!(
                        "{method} excludeTurns={} includeTurns={}",
                        params["excludeTurns"], params["includeTurns"],
                    ));
                }
                let reply = if result.is_null() {
                    let refused = match method {
                        "thread/resume" if refusing.load(Ordering::SeqCst) => {
                            "thread-history is being archived"
                        }
                        "thread/resume" => "no rollout found for thread id thread-history",
                        _ => "unavailable",
                    };
                    json!({ "id": id, "error": { "code": -32600, "message": refused } })
                } else {
                    json!({ "id": id, "result": result })
                };
                socket
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
        })
    };
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from("/bin/cat"),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // As an earlier backend: it starts the thread through the driver.
    let earlier = async |method: &str, params: Value| {
        let (client, incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
            .await
            .unwrap();
        client.request("initialize", json!({})).await.unwrap();
        client.notify("initialized", json!({})).await.unwrap();
        client.request(method, params).await.unwrap();
        client.detach();
        drop((client, incoming));
    };
    earlier(
        THREAD_ATTACH_METHOD,
        thread_attach_params("thread/start", json!({ "cwd": cwd })),
    )
    .await;
    let settings =
        ProviderTurnSettings::new(dure_app::ProviderPermissionModeV1::Default, None, None);
    let reattach = async || {
        let attached = crate::codex_structured_connection::attach(
            &binding,
            &endpoint,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: true,
            },
            &settings,
            Arc::clone(&service),
        )
        .await?;
        if let Some(detach) = attached.connection.detach() {
            detach.await;
        }
        attached.handler.abort();
        Ok::<_, crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1>(())
    };

    reattach().await.unwrap();
    earlier(
        "turn/start",
        json!({ "threadId": "thread-history", "input": [] }),
    )
    .await;
    reattach().await.unwrap();
    refusing.store(true, Ordering::SeqCst);
    let refused = reattach().await.unwrap_err();

    assert!(!driver.is_finished(), "the driver keeps running");
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "thread/start excludeTurns=null includeTurns=null",
            // Before its first turn: nothing to resume, and the driver
            // answers with the start it holds.
            "thread/resume excludeTurns=true includeTurns=null",
            "thread/resume excludeTurns=true includeTurns=null",
            // Refused for another reason: no second ask through the driver,
            // which would read the whole thread.
            "thread/resume excludeTurns=true includeTurns=null",
        ],
    );
    assert_eq!(
        refused.detail.as_deref(),
        Some("thread/resume: thread-history is being archived"),
    );
    drop(input);
    driver.abort();
    server.abort();
}
