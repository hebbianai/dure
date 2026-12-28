use crate::source::claude_sdk_host_client::*;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast;

#[tokio::test]
async fn live_compaction_frames_neither_use_nor_advance_replay() {
    let (client_stream, mut server) = crate::fixture_stream::pair().await;
    let (client, mut events, _) = ClaudeDch1Client::from_stream(client_stream, "host-1");
    let mut live = client.compactions();
    let identity = ClaudeDch1QueryIdentity {
        query_epoch: "query-1".into(),
        runtime_generation: "runtime-1".into(),
        relay_id: "relay-1".into(),
    };
    for (sequence, since) in [
        (1, serde_json::json!(123)),
        (2, Value::Null),
        (3, serde_json::json!(456)),
        (4, serde_json::json!("invalid")),
    ] {
        server
            .write_all(
                &encode_frame(serde_json::json!({
                    "hostGeneration":"host-1","serverSequence":sequence,"kind":"compaction",
                    "identity":identity,"compactingSinceMs":since
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), live.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.borrow().get(&identity).copied(), since.as_u64());
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }
}

#[tokio::test]
async fn shared_client_demultiplexes_ordered_responses_and_push_events() {
    let (client_stream, server_stream) = crate::fixture_stream::pair().await;
    let (client, mut events, mut terminal) =
        ClaudeDch1Client::from_stream(client_stream, "host-generation-1");
    let (mut server_reader, mut server_writer) = server_stream.into_split();
    let server = tokio::spawn(async move {
        let request = read_frame(&mut server_reader).await.unwrap();
        assert_eq!(request["action"], "snapshot");
        assert_eq!(request["requestSequence"], 1);
        server_writer
            .write_all(
                &encode_frame(serde_json::json!({
                    "hostGeneration": "host-generation-1",
                    "kind": "response",
                    "ok": true,
                    "requestSequence": 1,
                    "result": { "state": "ready" },
                    "serverSequence": 1
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        server_writer
            .write_all(
                &encode_frame(serde_json::json!({
                    "hostGeneration": "host-generation-1",
                    "identity": {
                        "queryEpoch": "query-1",
                        "relayId": "relay-1",
                        "runtimeGeneration": "runtime-1"
                    },
                    "kind": "event",
                    "event": {
                        "kind": "initialized",
                        "payload": {},
                        "sequence": 1
                    },
                    "serverSequence": 2
                }))
                .unwrap(),
            )
            .await
            .unwrap();
    });
    let response = client
        .request("snapshot", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(response["state"], "ready");
    let event = events.recv().await.unwrap();
    assert_eq!(event.identity.runtime_generation, "runtime-1");
    assert_eq!(event.event.sequence, 1);
    server.await.unwrap();
    if terminal.borrow().is_none() {
        terminal.changed().await.unwrap();
    }
    assert_eq!(terminal.borrow().as_ref().unwrap().reason(), "read_failed");
}

#[tokio::test]
async fn rejected_local_frame_does_not_burn_the_wire_request_sequence() {
    let (client_stream, server_stream) = crate::fixture_stream::pair().await;
    let (client, _events, _terminal) =
        ClaudeDch1Client::from_stream(client_stream, "host-generation-1");
    let oversized = client
        .request(
            "oversized",
            serde_json::json!({ "value": "x".repeat(MAX_FRAME_BYTES) }),
        )
        .await
        .unwrap_err();
    assert_eq!(oversized.reason(), "frame_size_invalid");

    let (mut server_reader, mut server_writer) = server_stream.into_split();
    let server = tokio::spawn(async move {
        let request = read_frame(&mut server_reader).await.unwrap();
        assert_eq!(request["requestSequence"], 1);
        server_writer
            .write_all(
                &encode_frame(serde_json::json!({
                    "hostGeneration": "host-generation-1",
                    "kind": "response",
                    "ok": true,
                    "requestSequence": 1,
                    "result": null,
                    "serverSequence": 1
                }))
                .unwrap(),
            )
            .await
            .unwrap();
    });
    client
        .request("snapshot", serde_json::json!({}))
        .await
        .unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn a_refusal_carries_the_hosts_line_for_the_person() {
    for (detail, expected) in [
        (serde_json::json!("No room here."), Some("No room here.")),
        (serde_json::json!("two\nlines"), None),
        (serde_json::json!(7), None),
        (Value::Null, None),
    ] {
        let (client_stream, server_stream) = crate::fixture_stream::pair().await;
        let (client, _events, _terminal) =
            ClaudeDch1Client::from_stream(client_stream, "host-generation-1");
        let server = tokio::spawn(async move {
            let (mut requests, mut replies) = server_stream.into_split();
            read_frame(&mut requests).await.unwrap();
            let refusal = encode_frame(serde_json::json!({
                "error": { "detail": detail, "reason": "runtime_provision_no_room" },
                "hostGeneration": "host-generation-1",
                "kind": "response",
                "ok": false,
                "requestSequence": 1,
                "serverSequence": 1
            }));
            replies.write_all(&refusal.unwrap()).await.unwrap();
        });

        let refused = client.request("bind", serde_json::json!({})).await;

        let refused = refused.unwrap_err();
        assert_eq!(refused.reason(), "remote_runtime_provision_no_room");
        assert_eq!(refused.detail(), expected);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn terminal_state_survives_when_the_initial_observer_detaches() {
    let (client_stream, server_stream) = crate::fixture_stream::pair().await;
    let (client, events, terminal) =
        ClaudeDch1Client::from_stream(client_stream, "host-generation-1");
    drop(events);
    drop(terminal);
    drop(server_stream);

    let mut reattached = client.terminal();
    if reattached.borrow().is_none() {
        reattached.changed().await.unwrap();
    }
    assert_eq!(
        reattached.borrow().as_ref().unwrap().reason(),
        "read_failed"
    );
}

/// Only a request that was written and got no response may have reached
/// the host (#4301).
#[tokio::test]
async fn a_request_the_host_never_answered_says_so() {
    let (client_stream, server_stream) = crate::fixture_stream::pair().await;
    let (client, _events, _terminal) =
        ClaudeDch1Client::from_stream(client_stream, "host-generation-1");
    let server = tokio::spawn(async move {
        let (mut requests, mut replies) = server_stream.into_split();
        read_frame(&mut requests).await.unwrap();
        let refusal = encode_frame(serde_json::json!({
            "error": { "reason": "turn_not_running" },
            "hostGeneration": "host-generation-1",
            "kind": "response",
            "ok": false,
            "requestSequence": 1,
            "serverSequence": 1
        }));
        replies.write_all(&refusal.unwrap()).await.unwrap();
        // The second request is read, and the host ends.
        read_frame(&mut requests).await.unwrap();
    });

    let steer = || client.request("steer_turn", serde_json::json!({}));
    let refused = steer().await.unwrap_err();
    assert_eq!(refused.reason(), "remote_turn_not_running");
    assert!(!refused.is_unanswered());

    let unanswered = steer().await.unwrap_err();
    server.await.unwrap();
    assert!(unanswered.is_unanswered(), "{unanswered:?}");
    assert!(!unanswered.is_remote_response());

    let not_sent = steer().await.unwrap_err();
    assert_eq!(not_sent.reason(), "transport_closed");
    assert!(!not_sent.is_unanswered());
}

#[test]
fn remote_query_busy_is_parsed_once_at_the_protocol_boundary() {
    let busy = ClaudeDch1Error::remote("query_busy");
    assert!(busy.is_remote_response());
    assert!(busy.is_query_busy());
    assert_eq!(busy.reason(), "remote_query_busy");

    let background = ClaudeDch1Error::remote("query_background_work");
    assert!(background.is_query_busy());
    assert_eq!(background.reason(), "remote_query_background_work");

    let conflict = ClaudeDch1Error::remote("query_identity_conflict");
    assert!(conflict.is_remote_response());
    assert!(!conflict.is_query_busy());

    for reason in ["query_exited", "stale_runtime_generation"] {
        assert!(ClaudeDch1Error::remote(reason).has_exact_retirement_candidate());
    }
}
