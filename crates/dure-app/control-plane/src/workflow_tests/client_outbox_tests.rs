//! The client outbox over the backend wire (#1799): an agent here leaves a
//! message, a computer reads it on its own link and settles it.
use tokio::time::{Duration, Instant};

use super::*;

const COMPUTER: &str = "computer-0123456789abcdef";

async fn outbox_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["client_outbox.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn read_body(wait_ms: u64) -> Value {
    json!({
        "schemaVersion": 1,
        "client": { "clientId": COMPUTER, "label": "a computer" },
        "afterSequence": 0,
        "waitMs": wait_ms,
        "accepts": ["message"]
    })
}

fn send_body(sender: Value, text: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "recipient": { "name": "claude-1" },
        "content": { "kind": "message", "text": text },
        "sender": sender
    })
}

/// An agent of this backend leaves a message, the one linked computer reads
/// it with the sender this backend names, and its settlement is what the
/// sender then sees.
#[tokio::test]
async fn a_message_is_left_read_and_settled() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    assert_eq!(
        refused(
            outbox_request(
                &state,
                "client_outbox.send",
                send_body(json!({ "agentId": "agent-work" }), "too early"),
            )
            .await
        ),
        "client_outbox_no_linked_client"
    );
    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    assert_eq!(page["entries"], json!([]));

    let sent = outbox_request(
        &state,
        "client_outbox.send",
        send_body(json!({ "agentId": "agent-work" }), "the build is green"),
    )
    .await
    .unwrap();
    assert_eq!(sent["state"], "queued");
    assert_eq!(sent["clientId"], COMPUTER);
    let entry_id = sent["entryId"].as_str().unwrap().to_owned();

    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    assert_eq!(page["entries"][0]["entryId"], entry_id);
    assert_eq!(
        page["entries"][0]["sender"],
        json!({ "agentId": "agent-work", "name": "agent-work" })
    );
    assert_eq!(
        page["entries"][0]["content"],
        json!({ "kind": "message", "text": "the build is green" })
    );

    let settled = outbox_request(
        &state,
        "client_outbox.settle",
        json!({
            "schemaVersion": 1,
            "clientId": COMPUTER,
            "settlements": [{ "entryId": entry_id, "outcome": "delivered" }]
        }),
    )
    .await
    .unwrap();
    assert_eq!(settled["settled"], 1);
    let status = outbox_request(
        &state,
        "client_outbox.status",
        json!({ "schemaVersion": 1, "entryId": entry_id }),
    )
    .await
    .unwrap();
    assert_eq!(status["state"], "delivered");
    let clients = outbox_request(
        &state,
        "client_outbox.clients",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(clients["clients"][0]["clientId"], COMPUTER);
}

/// Only an agent this backend has can leave a message, and the request
/// can't name a sender of its own.
#[tokio::test]
async fn a_process_that_is_no_agent_here_sends_nothing() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    for sender in [
        json!({}),
        json!({ "agentId": "agent-nobody" }),
        json!({ "session": { "sessionId": "session-none", "workspaceId": "workspace-none" } }),
    ] {
        assert_eq!(
            refused(
                outbox_request(
                    &state,
                    "client_outbox.send",
                    send_body(sender.clone(), "hi")
                )
                .await
            ),
            "client_outbox_sender_unknown",
            "{sender}"
        );
    }
    known_agent(&state, "agent-work", "project-one").await;
    let mut forged = send_body(json!({ "agentId": "agent-work" }), "hi");
    forged["senderName"] = json!("the person");
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", forged).await),
        "client_outbox_request_invalid"
    );
}

/// A read with nothing waiting answers as soon as a message is left, not
/// when its wait runs out.
#[tokio::test]
async fn a_waiting_read_answers_when_a_message_is_left() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let started = Instant::now();
    let (page, sent) = tokio::join!(
        outbox_request(&state, "client_outbox.read", read_body(20_000)),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            outbox_request(
                &state,
                "client_outbox.send",
                send_body(json!({ "agentId": "agent-work" }), "now"),
            )
            .await
        }
    );
    let sent = sent.unwrap();
    let page = page.unwrap();
    assert_eq!(page["entries"][0]["entryId"], sent["entryId"]);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

/// A read can't hold a request longer than its wait bound allows.
#[tokio::test]
async fn a_read_longer_than_its_bound_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.read", read_body(25_001)).await),
        "client_outbox_request_invalid"
    );
}
