use std::path::Path;

use crate::client::*;
use dure_backend_client::local_stream::LocalListener;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn correlates_responses_and_delivers_server_requests() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let request = socket.next().await.expect("request").expect("frame");
        let request: Value =
            serde_json::from_str(request.to_text().expect("text")).expect("request json");
        socket
            .send(Message::Text(
                json!({ "id": request["id"], "result": { "ok": true } })
                    .to_string()
                    .into(),
            ))
            .await
            .expect("response");
        socket
            .send(Message::Text(
                json!({
                    "id": "approval-1",
                    "method": "item/commandExecution/requestApproval",
                    "params": { "threadId": "thread-1" },
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("server request");
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    assert_eq!(
        client
            .request("fixture/read", json!({}))
            .await
            .expect("response"),
        json!({ "ok": true })
    );
    let request = incoming.recv().await.expect("incoming request");
    assert_eq!(request.id, Some(json!("approval-1")));
    assert_eq!(request.method, "item/commandExecution/requestApproval");
    fixture.await.expect("fixture task");
    assert!(incoming.recv().await.is_none());
}

/// A reply says how many incoming messages arrived before it, in the
/// order each incoming message carries.
#[tokio::test]
async fn a_reply_names_the_incoming_messages_that_arrived_before_it() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let request = socket.next().await.expect("request").expect("frame");
        let request: Value =
            serde_json::from_str(request.to_text().expect("text")).expect("request json");
        for message in [
            json!({ "method": "item/agentMessage/delta", "params": { "delta": "before" } }),
            json!({ "id": request["id"], "result": { "ok": true } }),
            json!({ "method": "item/agentMessage/delta", "params": { "delta": "after" } }),
        ] {
            socket
                .send(Message::Text(message.to_string().into()))
                .await
                .expect("send");
        }
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let reply = client
        .request_ordered("fixture/read", json!({}))
        .await
        .expect("reply");
    assert_eq!(
        (reply.result, reply.incoming_before),
        (json!({ "ok": true }), 1)
    );
    let before = incoming.recv().await.expect("before");
    let after = incoming.recv().await.expect("after");
    assert_eq!(
        [
            (before.sequence, before.params),
            (after.sequence, after.params)
        ],
        [
            (1, json!({ "delta": "before" })),
            (2, json!({ "delta": "after" }))
        ]
    );
    fixture.await.expect("fixture task");
}

/// A client that lets go sends a Close and nothing after it, and still
/// delivers what the peer sent before it took the Close; the connection
/// then ends as detached (#2467). The peer here lets go as the Codex
/// connection driver does: it drops the connection without a Close.
#[tokio::test]
async fn a_client_that_lets_go_delivers_what_came_before_the_peer_took_its_close() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        for index in 1..=50 {
            let message =
                json!({ "method": "item/agentMessage/delta", "params": { "delta": index } });
            socket
                .send(Message::Text(message.to_string().into()))
                .await
                .expect("send");
        }
        // Only now does the peer read, and the client's Close is first.
        let close = socket.next().await.expect("close").expect("frame");
        assert!(close.is_close(), "{close:?}");
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let first = incoming.recv().await.expect("first");
    client.detach();
    assert!(!client.is_connected());
    let refused = client
        .request("fixture/read", json!({}))
        .await
        .expect_err("nothing follows the Close");
    assert_eq!(refused.code, "connection_detached");
    // Such a request never left (#4301).
    let lost = client
        .request_once("fixture/read", json!({}))
        .await
        .expect_err("nothing follows the Close");
    assert!(!lost.unanswered, "{lost:?}");
    let mut deltas = vec![first.params["delta"].clone()];
    while let Some(event) = incoming.recv().await {
        deltas.push(event.params["delta"].clone());
    }
    assert_eq!(
        deltas,
        (1..=50).map(|index| json!(index)).collect::<Vec<_>>()
    );
    assert_eq!(client.ended().await, ConnectionEnd::Detached);
    assert_eq!(client.delivered(), 50);
    fixture.await.expect("fixture task");
}

/// A connection that ended before its client let go ended as closed,
/// however soon the client lets go after.
#[tokio::test]
async fn a_connection_that_ends_before_its_client_lets_go_ends_closed() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        drop(accept_async(stream).await.expect("websocket"));
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    assert!(incoming.recv().await.is_none());
    client.detach();
    assert_eq!(client.ended().await, ConnectionEnd::Closed);
    fixture.await.expect("fixture task");
}

/// A fixture that answers one request after `before` notifications with
/// a server request among them, then sends one more notification.
fn backlog_fixture(socket_path: &Path, before: usize) -> tokio::task::JoinHandle<()> {
    let listener = LocalListener::bind(socket_path).expect("bind fixture");
    tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let request = socket.next().await.expect("request").expect("frame");
        let request: Value =
            serde_json::from_str(request.to_text().expect("text")).expect("request json");
        for index in 0..before {
            let message = if index == before / 2 {
                json!({ "id": "approval-1", "method": "item/commandExecution/requestApproval",
                    "params": { "index": index } })
            } else {
                json!({ "method": "item/agentMessage/delta", "params": { "index": index } })
            };
            if socket
                .send(Message::Text(message.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
        for message in [
            json!({ "id": request["id"], "result": { "ok": true } }),
            json!({ "method": "item/agentMessage/delta", "params": { "index": before } }),
        ] {
            if socket
                .send(Message::Text(message.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    })
}

/// Messages taken out while a request waits never hold up its reply, and
/// are handed over once, in order, before the ones after them (#2501).
#[tokio::test]
async fn early_messages_are_taken_out_while_a_request_waits() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let fixture = backlog_fixture(&socket_path, 1000);
    let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let early = incoming.collect_early(&client, usize::MAX);

    let reply = client.request("fixture/read", json!({})).await;

    assert_eq!(reply, Ok(json!({ "ok": true })));
    let HandedOverIncoming {
        early,
        mut incoming,
    } = early.hand_over().await.expect("hand over");
    let mut indexes = early
        .iter()
        .map(|event| event.params["index"].as_u64().expect("index"))
        .collect::<Vec<_>>();
    while indexes.len() < 1001 {
        let event = incoming.recv().await.expect("after");
        indexes.push(event.params["index"].as_u64().expect("index"));
    }
    assert_eq!(indexes, (0..=1000).collect::<Vec<_>>());
    assert_eq!(early[500].id, Some(json!("approval-1")));
    fixture.await.expect("fixture task");
}

/// Past its bound the collection fails the waiting request at once and
/// says so, instead of dropping a message.
#[tokio::test]
async fn an_early_backlog_past_its_bound_fails_the_waiting_request() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let fixture = backlog_fixture(&socket_path, 1000);
    let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let early = incoming.collect_early(&client, 10_000);

    let started = std::time::Instant::now();
    let reply = client.request("fixture/read", json!({})).await;

    assert_eq!(
        reply.map_err(|error| error.code),
        Err("connection_closed".to_owned())
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(early.overflowed());
    assert_eq!(
        early.hand_over().await.err().map(|error| error.code),
        Some("incoming_backlog_exceeded".to_owned())
    );
    fixture.await.expect("fixture task");
}

#[tokio::test]
async fn accepts_a_large_single_frame_thread_snapshot() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let request = socket.next().await.expect("request").expect("frame");
        let request: Value =
            serde_json::from_str(request.to_text().expect("text")).expect("request json");
        socket
            .send(Message::Text(
                json!({
                    "id": request["id"],
                    "result": { "snapshot": "x".repeat(5 * 1024 * 1024) },
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("large response");
    });

    let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let response = client
        .request("thread/resume", json!({ "threadId": "thread-1" }))
        .await
        .expect("large snapshot");
    assert_eq!(
        response
            .get("snapshot")
            .and_then(Value::as_str)
            .map(str::len),
        Some(5 * 1024 * 1024)
    );
    fixture.await.expect("fixture task");
}

/// Only a request that was written to the connection and got no reply
/// may have reached the app server (#4301).
#[tokio::test]
async fn a_request_the_app_server_never_answered_says_so() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let request = socket.next().await.expect("request").expect("frame");
        let request: Value =
            serde_json::from_str(request.to_text().expect("text")).expect("request json");
        let refusal = json!({
            "id": request["id"],
            "error": { "code": -32000, "message": "turn changed" },
        });
        socket
            .send(Message::Text(refusal.to_string().into()))
            .await
            .expect("refusal");
        // The second request is read, and the app server ends.
        let _unanswered = socket.next().await.expect("request").expect("frame");
    });
    let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");

    let refused = client
        .request_once("turn/steer", json!({}))
        .await
        .expect_err("refused");
    assert_eq!(refused.error.code, "request_failed_-32000");
    assert!(!refused.unanswered);

    let unanswered = client
        .request_once("turn/steer", json!({}))
        .await
        .expect_err("unanswered");
    fixture.await.expect("fixture task");
    assert_eq!(unanswered.error.code, "connection_closed");
    assert!(unanswered.unanswered);

    let not_sent = client
        .request_once("turn/steer", json!({}))
        .await
        .expect_err("not sent");
    assert_eq!(not_sent.error.code, "connection_closed");
    assert!(!not_sent.unanswered);
}

/// A request that timed out after it was written to the connection may
/// have reached the app server too.
#[tokio::test]
async fn a_request_that_timed_out_after_it_left_says_so() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let _request = socket.next().await.expect("request").expect("frame");
        socket.next().await
    });
    let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");

    let lost = client
        .request_tracked(
            "turn/steer".into(),
            json!({}),
            Duration::from_millis(300),
            false,
        )
        .await
        .expect_err("request must time out");

    assert_eq!(lost.error.code, "request_timeout");
    assert!(lost.unanswered);
    assert!(client.is_connected());
    drop(client);
    fixture.await.expect("fixture task");
}

#[tokio::test(start_paused = true)]
async fn unanswered_requests_are_bounded_before_writing_any_more() {
    let root = tempfile::tempdir().unwrap();
    let path = crate::fixture_stream::endpoint(root.path(), "rpc.sock");
    let listener = LocalListener::bind(&path).unwrap();
    let (read, mut reads) = mpsc::unbounded_channel();
    let peer = tokio::spawn(async move {
        let mut socket = accept_async(crate::fixture_stream::accepted(&listener).await)
            .await
            .unwrap();
        while let Some(Ok(Message::Text(_))) = socket.next().await {
            read.send(()).unwrap();
        }
    });
    let (client, _incoming) = JsonRpcSocketClient::connect(&path, Default::default())
        .await
        .unwrap();
    let mut tasks = Vec::new();
    for _ in 0..COMMAND_CAPACITY {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            client.request_once("turn/steer", Value::Null).await
        }));
        reads.recv().await.unwrap();
    }
    let full = client.request_once("extra", Value::Null).await.unwrap_err();
    assert!(!full.unanswered);
    assert!(client.is_connected());
    client.disconnect();
    for task in tasks {
        assert!(task.await.unwrap().unwrap_err().unanswered);
    }
    peer.await.unwrap();
    assert!(reads.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn late_and_unknown_ids_cannot_answer_the_next_request() {
    let root = tempfile::tempdir().unwrap();
    let socket_path = crate::fixture_stream::endpoint(root.path(), "rpc.sock");
    let listener = LocalListener::bind(&socket_path).unwrap();
    let peer = tokio::spawn(async move {
        let mut socket = accept_async(crate::fixture_stream::accepted(&listener).await)
            .await
            .unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let frame = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            ids.push(request["id"].clone());
        }
        for id in [json!(999), ids[0].clone(), ids[2].clone(), ids[1].clone()] {
            socket
                .send(Message::Text(
                    json!({"id":id,"result":id}).to_string().into(),
                ))
                .await
                .unwrap();
        }
        socket.next().await
    });
    let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .unwrap();
    assert_eq!(
        client.request("first", Value::Null).await.unwrap_err().code,
        "request_timeout"
    );
    assert!(client.is_connected());
    {
        let pending = client.request_once("turn/start", Value::Null);
        tokio::pin!(pending);
        assert!(
            timeout(Duration::from_secs(31), &mut pending)
                .await
                .is_err()
        );
        assert_eq!(
            client.request("second", Value::Null).await.unwrap(),
            json!(3)
        );
        assert_eq!(pending.await.unwrap(), json!(2));
    }
    drop(client);
    peer.await.unwrap();
}

#[tokio::test]
async fn an_explicit_long_request_limit_still_retires_the_connection() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let _request = socket.next().await.expect("request").expect("frame");
        socket.next().await
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let error = client
        .request_with_timeout("fixture/hang", json!({}), Duration::from_millis(20))
        .await
        .expect_err("request must time out");
    assert_eq!(error.code, "request_timeout");
    assert!(!client.is_connected());
    assert!(incoming.recv().await.is_none());
    fixture.await.expect("fixture task");
}

/// A request nothing depends on is given up alone: the connection goes on,
/// and the late reply to it reaches nobody else.
#[tokio::test]
async fn an_unanswered_question_leaves_the_connection_as_it_is() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        let mut ids = Vec::new();
        while let Some(Ok(Message::Text(request))) = socket.next().await {
            let request: Value = serde_json::from_str(&request).expect("request");
            ids.push(request["id"].clone());
            // Both answers come once the second request is there.
            if ids.len() < 2 {
                continue;
            }
            for (id, result) in ids.drain(..).zip(["late", "in time"]) {
                let reply = json!({ "id": id, "result": result }).to_string();
                socket
                    .send(Message::Text(reply.into()))
                    .await
                    .expect("reply");
            }
        }
    });

    let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let unanswered = client
        .request_if_answered("fixture/hang", json!({}), Duration::from_millis(20))
        .await;
    assert_eq!(unanswered, None);
    assert!(client.is_connected());
    let answered = client
        .request_if_answered("fixture/next", json!({}), REQUEST_TIMEOUT)
        .await;
    assert_eq!(answered, Some(json!("in time")));
    assert!(client.is_connected());
    drop(client);
    fixture.await.expect("fixture task");
}

/// A patient connection's requests wait until its moment, and once that
/// is near or past, as long as any other's.
#[tokio::test(start_paused = true)]
async fn a_patient_connection_waits_until_its_moment() {
    for (patience, waits) in [(90, 90), (10, 30), (0, 30)] {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            while let Some(Ok(_)) = socket.next().await {}
        });
        let asked = tokio::time::Instant::now();
        let until = asked + Duration::from_secs(patience);
        let (client, _incoming) =
            JsonRpcSocketClient::connect(&socket_path, RequestPatience::until(until))
                .await
                .expect("connect");

        let error = client.request("fixture/hang", json!({})).await.unwrap_err();

        assert_eq!(error.code, "request_timeout");
        assert_eq!(asked.elapsed().as_secs(), waits, "{patience} s");
        drop(client);
        fixture.await.expect("fixture task");
    }
}

#[tokio::test]
async fn responding_to_a_server_request_waits_for_the_socket_write() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        socket
            .send(Message::Text(
                json!({
                    "id": "approval-1",
                    "method": "item/commandExecution/requestApproval",
                    "params": { "threadId": "thread-1" },
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("server request");
        let response = socket.next().await.expect("response").expect("frame");
        serde_json::from_str::<Value>(response.to_text().expect("text")).expect("response json")
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    let request = incoming.recv().await.expect("incoming request");
    client
        .respond(
            request.id.expect("request id"),
            Ok(json!({ "decision": "accept" })),
        )
        .await
        .expect("written response");
    let response = fixture.await.expect("fixture task");
    assert_eq!(response["id"], "approval-1");
    assert_eq!(response["result"]["decision"], "accept");
}

/// A handler's own reply to a server request never deadlocks behind a full
/// incoming channel (#2511), and every queued notification still arrives
/// once and in order.
#[tokio::test]
async fn responding_to_a_server_request_does_not_wait_behind_a_full_incoming_channel() {
    let root = tempfile::tempdir().expect("tempdir");
    let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
    let listener = LocalListener::bind(&socket_path).expect("bind fixture");
    let backlog = INCOMING_CAPACITY + 64;
    let fixture = tokio::spawn(async move {
        let stream = crate::fixture_stream::accepted(&listener).await;
        let mut socket = accept_async(stream).await.expect("websocket");
        socket
            .send(Message::Text(
                json!({
                    "id": "stale-1",
                    "method": "unsupported/request",
                    "params": {},
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("server request");
        for index in 0..backlog {
            socket
                .send(Message::Text(
                    json!({
                        "method": "item/agentMessage/delta",
                        "params": { "index": index },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("notification");
        }
        let response = timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("response before timeout")
            .expect("response")
            .expect("frame");
        serde_json::from_str::<Value>(response.to_text().expect("text")).expect("response json")
    });

    let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
        .await
        .expect("connect");
    // Wait until the incoming channel has filled completely.
    let filled = tokio::time::Instant::now() + Duration::from_secs(5);
    while client.delivered() < INCOMING_CAPACITY as u64 {
        assert!(
            tokio::time::Instant::now() < filled,
            "incoming channel never filled: {}",
            client.delivered()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let request = incoming.recv().await.expect("server request");
    assert_eq!(request.id, Some(json!("stale-1")));
    // Give the connection task a moment to refill the freed slot and park
    // the next incoming notification.
    let refilled = tokio::time::Instant::now() + Duration::from_secs(5);
    while client.delivered() <= INCOMING_CAPACITY as u64 {
        assert!(
            tokio::time::Instant::now() < refilled,
            "incoming channel never refilled"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    timeout(
        Duration::from_secs(2),
        client.respond(
            request.id.expect("request id"),
            Err(JsonRpcSocketClientError {
                code: "unsupported_server_request".into(),
                detail: "unsupported".into(),
            }),
        ),
    )
    .await
    .expect("response must not wait behind a full incoming channel")
    .expect("written response");

    let response = fixture.await.expect("fixture task");
    assert_eq!(response["id"], "stale-1");
    assert_eq!(response["error"]["message"], "unsupported");

    let mut seen = Vec::with_capacity(backlog);
    while let Some(event) = incoming.recv().await {
        seen.push((
            event.sequence,
            event.params["index"].as_u64().expect("index"),
        ));
    }
    let expected: Vec<(u64, u64)> = (0..backlog as u64).map(|i| (i + 2, i)).collect();
    assert_eq!(seen, expected);
}
