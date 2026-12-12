use super::native_session_lookup_tests::seed_native_owner;
use super::*;
use dure_provider_profile::transcript::inbox_wake::InboxWake;
use std::collections::HashMap;

const OPEN: &str = "interaction.message.open.exact-session";
const HOUR_MS: i64 = 60 * 60_000;

fn held() -> DeliveryOutcome {
    DeliveryOutcome::Fail("hmux_input_draft_pending", false)
}

/// Opens one Message per sender claim to the same worker, each with its own
/// text, and returns the Dispatch context and when the first was opened. The
/// fake deliverer's outcomes decide whether unsent text holds each wake.
async fn send_backlog(state: &ServiceState, senders: Vec<Value>) -> (Value, i64) {
    seed_native_owner(state, "lead-agent", "lead-session", "lead-workspace").await;
    let (context, mut body) = prepare_exact_session_message(state).await;
    let opened_at = crate::now_ms().unwrap();
    for (n, sender) in senders.into_iter().enumerate() {
        let id = format!("backlog-{n}");
        body["idempotencyKey"] = json!(id);
        body["interactionId"] = json!(id);
        body["descriptionMarkdown"] = json!(format!("Update {n}."));
        body["openedAtMs"] = json!(opened_at + n as i64);
        body["sender"] = sender;
        invoke_orchestration(state, &id, OPEN, body.clone()).await;
    }
    (context, opened_at)
}

/// The sender's view of one backlog message's only delivery.
async fn delivery_progress(state: &ServiceState, context: &Value, n: usize) -> Value {
    let progress = invoke_orchestration(
        state,
        &format!("progress-{n}"),
        "interaction.progress",
        json!({
            "schemaVersion": 1, "authority": context["target"]["authority"],
            "interactionId": format!("backlog-{n}"),
            "participant": context["coordinatorGrant"]["participant"],
            "readCapability": context["interactionCapability"],
        }),
    )
    .await;
    progress["receipt"]["deliveries"][0].clone()
}

/// What a view reads for the wake whose prompt is `handoff`.
async fn woken_by(state: &ServiceState, request_id: &str, handoff: &str) -> Value {
    let wake = InboxWake::read(handoff).unwrap();
    invoke_orchestration(
        state,
        request_id,
        "interaction.wake.inspect",
        json!({ "schemaVersion": 1, "reference": wake.reference }),
    )
    .await["receipt"]
        .clone()
}

async fn retry_at(state: &ServiceState, now: i64, attempted: &mut HashMap<String, i64>) {
    crate::interaction_wake::retry_queued_wakes(state, now, attempted).await;
}

#[tokio::test]
async fn a_backlog_held_by_unsent_text_reaches_the_worker_as_one_digest() {
    // Five opens and two retries are held; the third retry is written. The
    // fake deliverer panics on any prompt after that.
    let outcomes = std::iter::repeat_with(held)
        .take(7)
        .chain([DeliveryOutcome::Succeed]);
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), outcomes.collect()).await;
    let lead = json!({
        "session": { "sessionId": "lead-session", "workspaceId": "lead-workspace" },
        "label": "dure lead",
    });
    let (context, opened_at) = send_backlog(
        &state,
        vec![
            lead.clone(),
            lead.clone(),
            lead,
            json!({ "label": "nightly" }),
            Value::Null,
        ],
    )
    .await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 5);
    assert!(
        requests[3].handoff.starts_with("Dure inbox message: "),
        "four messages keep a wake that names them"
    );
    let digest = requests[4].handoff.clone();
    let named = InboxWake::read(&digest).map(|wake| wake.reference);
    assert_eq!(
        named,
        InboxWake::read(&requests[0].handoff).map(|wake| wake.reference),
        "the digest names the oldest held message, as Codex progress reads it: {digest}"
    );
    assert!(
        digest.contains("\nThis wake stands for 5 unread messages since "),
        "{digest}"
    );
    assert!(
        digest.contains(r#"From: Agent lead-agent 3, "nightly" 1, unknown sender 1."#),
        "{digest}"
    );
    assert!(
        digest.contains("Read them oldest first"),
        "tools that do not declare event_read_selection_v1 are pointed at an in-order read: {digest}"
    );

    let mut attempted = HashMap::new();
    retry_at(&state, opened_at + HOUR_MS, &mut attempted).await;
    let requests = deliverer.requests();
    assert_eq!(
        requests.len(),
        8,
        "the text held two retries, the third was written and covered the rest"
    );
    assert!(
        requests[4..]
            .iter()
            .all(|request| request.handoff == digest),
        "every attempt for the same backlog reads the same, so the Host counts it once"
    );
    for later in [2 * HOUR_MS, 3 * HOUR_MS] {
        retry_at(&state, opened_at + later, &mut attempted).await;
    }
    assert_eq!(deliverer.requests().len(), 8, "no wake per message follows");
    let queued = state
        .store
        .queued_orchestration_wakes(&["hmux_input_draft_pending"], i64::MAX, 0, 16)
        .await
        .unwrap();
    assert!(queued.is_empty(), "the digest stands for every held wake");

    // A sender waiting for its message's turn follows the digest's turn: each
    // covered delivery reports the delivery the digest named.
    let first = delivery_progress(&state, &context, 0).await;
    assert!(first.get("wakeNamedReceiptId").is_none());
    let first_receipt = first["delivery"]["receiptId"].as_str().unwrap().to_owned();
    assert!(first_receipt.contains(&named.unwrap()));
    for n in 1..5 {
        let covered = delivery_progress(&state, &context, n).await;
        assert_eq!(covered["delivery"]["wake"]["state"], "triggered", "{n}");
        assert_eq!(covered["wakeNamedReceiptId"], first_receipt.as_str(), "{n}");
    }

    // A view showing the digest reads every message it brought, by sender.
    let woken = woken_by(&state, "woken-digest", &digest).await;
    assert_eq!(woken["total"], 5);
    let messages = woken["messages"].as_array().unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| message["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "Update 0.",
            "Update 1.",
            "Update 2.",
            "Update 3.",
            "Update 4."
        ]
    );
    assert_eq!(messages[0]["kind"], "message");
    assert_eq!(messages[0]["agentId"], "lead-agent");
    assert_eq!(messages[0]["label"], "dure lead");
    assert_eq!(messages[3].get("agentId"), None);
    assert_eq!(messages[3]["label"], "nightly");
    assert_eq!(messages[4].get("label"), None);
}

#[tokio::test]
async fn a_backlog_under_five_keeps_a_wake_per_message() {
    let outcomes = std::iter::repeat_with(held)
        .take(4)
        .chain(std::iter::repeat_n(DeliveryOutcome::Succeed, 4));
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), outcomes.collect()).await;
    let (_context, opened_at) = send_backlog(&state, vec![Value::Null; 4]).await;
    retry_at(&state, opened_at + HOUR_MS, &mut HashMap::new()).await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 8);
    assert!(
        requests
            .iter()
            .all(|request| request.handoff.starts_with("Dure inbox message: ")),
        "below the threshold nothing changes"
    );
    // The fake deliverer, like a real terminal, answers every prompt with the
    // same effect; each wake still reads as its own message first.
    for (n, request) in requests[4..].iter().enumerate() {
        let woken = woken_by(&state, &format!("woken-{n}"), &request.handoff).await;
        assert_eq!(woken["messages"][0]["text"], format!("Update {n}."));
        assert!(woken["messages"][0]["title"].is_string());
    }
}

#[tokio::test]
async fn a_wake_no_delivery_has_stands_for_nothing_here() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (_context, _opened_at) = send_backlog(&state, vec![Value::Null]).await;
    let unknown = InboxWake::for_message("ffffffffffff");
    let woken = woken_by(&state, "woken-unknown", &unknown).await;
    assert_eq!(woken["total"], 0);
    assert_eq!(woken["messages"], json!([]));
    // Only a reference a wake names is read: never a prefix that would
    // search the inbox.
    for reference in ["f", "ffff", "delivery-ff"] {
        let refused = dispatch(
            &state,
            &orchestration_backend_request(
                &state,
                &format!("woken-{reference}"),
                "interaction.wake.inspect",
                json!({ "schemaVersion": 1, "reference": reference }),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "orchestration_request_invalid", "{reference}");
    }
}
