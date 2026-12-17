use super::native_session_lookup_tests::seed_native_owner;
use super::*;
use agent_orchestration::contract::UNREAD_WAKE_REASON;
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
    let (context, body) = prepare_exact_session_message(state).await;
    let opened_at = crate::now_ms().unwrap();
    for (n, sender) in senders.into_iter().enumerate() {
        send_update(state, &body, n, sender, opened_at).await;
    }
    (context, opened_at)
}

/// Opens message `backlog-{n}`, "Update {n}.", from `sender` with `body`'s
/// destination.
async fn send_update(state: &ServiceState, body: &Value, n: usize, sender: Value, opened_at: i64) {
    let id = format!("backlog-{n}");
    let mut body = body.clone();
    body["idempotencyKey"] = json!(id);
    body["interactionId"] = json!(id);
    body["descriptionMarkdown"] = json!(format!("Update {n}."));
    body["openedAtMs"] = json!(opened_at + n as i64);
    body["sender"] = sender;
    invoke_orchestration(state, &id, OPEN, body).await;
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

/// A phone's chat names the messages behind a digest as the app's read does
/// (#2009), each with the name this backend has for its sender Agent, and no
/// more than the wake stands for. A reference no wake names, or one that is
/// only a prefix, names nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_names_a_wakes_messages_with_their_senders_names() {
    let outcomes = std::iter::repeat_with(held)
        .take(7)
        .chain([DeliveryOutcome::Succeed]);
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), outcomes.collect()).await;
    let lead = json!({
        "session": { "sessionId": "lead-session", "workspaceId": "lead-workspace" },
        "label": "dure lead",
    });
    let (_context, opened_at) = send_backlog(
        &state,
        vec![
            lead.clone(),
            lead,
            json!({ "label": "nightly" }),
            Value::Null,
            Value::Null,
        ],
    )
    .await;
    retry_at(&state, opened_at + HOUR_MS, &mut HashMap::new()).await;
    let digest = deliverer.requests().last().unwrap().handoff.clone();
    let wake = InboxWake::read(&digest).unwrap();
    assert_eq!(wake.messages, 5, "{digest}");

    let state = Arc::new(state);
    let inbox = crate::phone_hub::PhoneHubService::inbox_wakes(Arc::downgrade(&state));
    let told = tokio::task::spawn_blocking(move || {
        (
            inbox.told(&wake.reference, wake.messages),
            inbox.told(&wake.reference, 2),
            inbox.told("ffffffffffff", 1),
            inbox.told(&wake.reference[..4], 1),
        )
    })
    .await
    .unwrap();

    let (all, first_two, unknown, prefix) = told;
    assert_eq!(
        all.iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        [
            "Update 0.",
            "Update 1.",
            "Update 2.",
            "Update 3.",
            "Update 4."
        ]
    );
    assert_eq!(all[0].agent_id.as_deref(), Some("lead-agent"));
    assert_eq!(all[0].agent_name.as_deref(), Some("lead-agent"));
    assert_eq!(all[0].label.as_deref(), Some("dure lead"));
    assert!(!all[0].interaction_id.is_empty() && !all[0].framed);
    assert_eq!(
        (all[2].agent_id.as_deref(), all[2].label.as_deref()),
        (None, Some("nightly"))
    );
    assert_eq!(
        (all[4].agent_id.as_ref(), all[4].label.as_ref()),
        (None, None)
    );
    assert_eq!(first_two, all[..2]);
    assert!(unknown.is_empty());
    assert!(prefix.is_empty());
}

#[tokio::test]
async fn a_held_backlog_under_five_gets_one_wake_and_the_rest_wait_for_its_read() {
    // Four opens are held and the first retry is written; the fake deliverer
    // panics on any prompt after that.
    let outcomes = std::iter::repeat_with(held)
        .take(4)
        .chain([DeliveryOutcome::Succeed]);
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), outcomes.collect()).await;
    let (context, opened_at) = send_backlog(&state, vec![Value::Null; 4]).await;
    retry_at(&state, opened_at + HOUR_MS, &mut HashMap::new()).await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 5);
    let written = InboxWake::read(&requests[4].handoff).unwrap();
    assert_eq!(
        written.messages, 1,
        "below the threshold the wake names one message: {}",
        requests[4].handoff
    );
    let woken = woken_by(&state, "woken-first", &requests[4].handoff).await;
    assert_eq!(woken["messages"][0]["text"], "Update 0.");
    for n in 1..4 {
        let waiting = delivery_progress(&state, &context, n).await;
        assert_eq!(
            waiting["delivery"]["wake"]["reasonCode"], UNREAD_WAKE_REASON,
            "{n}"
        );
        assert_eq!(waiting["guidance"], "await_inbox_read", "{n}");
    }
}

/// The worker's in-order read of its inbox after `after`, up to `limit`
/// Events, acknowledging through `acknowledge` when given.
pub(super) async fn worker_read(
    state: &ServiceState,
    context: &Value,
    request_id: &str,
    after: &Value,
    limit: u64,
    acknowledge: Option<&Value>,
) -> Value {
    let mut body = json!({
        "schemaVersion": 1, "authority": context["target"]["authority"],
        "target": context["target"], "participant": context["participant"],
        "deliveryCapability": context["deliveryCapability"],
        "endpointFence": context["endpointFence"], "after": after, "limit": limit
    });
    if let Some(through) = acknowledge {
        body["acknowledgement"] = json!({
            "through": through, "idempotencyKey": request_id,
            "acknowledgementCapability": context["acknowledgementCapability"]
        });
    }
    invoke_orchestration(state, request_id, "events.read", body).await["receipt"].clone()
}

async fn queued_until_read(state: &ServiceState) -> usize {
    state
        .store
        .queued_orchestration_wakes(&[UNREAD_WAKE_REASON], i64::MAX, 0, 16)
        .await
        .unwrap()
        .len()
}

#[tokio::test]
async fn messages_sent_before_the_worker_reads_its_wake_take_no_wake_of_their_own() {
    // One wake is written; the fake deliverer panics on any prompt after it.
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, opened_at) = send_backlog(&state, vec![Value::Null; 3]).await;
    assert_eq!(
        deliverer.requests().len(),
        1,
        "the read the first wake starts returns the next two"
    );
    for n in 1..3 {
        let waiting = delivery_progress(&state, &context, n).await;
        assert_eq!(
            waiting["delivery"]["wake"]["state"], "queued_until_next_turn",
            "{n}"
        );
        assert_eq!(
            waiting["delivery"]["wake"]["reasonCode"], UNREAD_WAKE_REASON,
            "{n}"
        );
        assert_eq!(waiting["guidance"], "await_inbox_read", "{n}");
    }
    let mut attempted = HashMap::new();
    retry_at(&state, opened_at + 60_000, &mut attempted).await;
    assert_eq!(deliverer.requests().len(), 1, "the first wake is unread");

    // The worker reads all three and handles them for a while before it
    // acknowledges: the read returned them, so no wake interrupts it.
    let read = worker_read(&state, &context, "read-all", &json!(0), 128, None).await;
    assert!(read["events"].as_array().unwrap().len() >= 3);
    assert_eq!(queued_until_read(&state).await, 0);
    retry_at(&state, opened_at + HOUR_MS, &mut attempted).await;
    assert_eq!(deliverer.requests().len(), 1);
    let through = read["nextCursor"].clone();
    worker_read(&state, &context, "ack-all", &through, 128, Some(&through)).await;
    for n in 0..3 {
        let read = delivery_progress(&state, &context, n).await;
        assert_eq!(read["delivery"]["state"], "acknowledged", "{n}");
    }
}

#[tokio::test]
async fn a_message_the_last_read_did_not_return_gets_its_own_wake() {
    let outcomes = vec![DeliveryOutcome::Succeed; 3];
    let (_root, state, _launcher, deliverer) = fixture_with_delivery(Vec::new(), outcomes).await;
    let (context, body) = prepare_exact_session_message(&state).await;
    let opened_at = crate::now_ms().unwrap();
    send_update(&state, &body, 0, Value::Null, opened_at).await;
    let read = worker_read(&state, &context, "read-first", &json!(0), 128, None).await;
    let first = read["nextCursor"].clone();
    worker_read(&state, &context, "ack-first", &first, 128, Some(&first)).await;

    // The first wake was read, so the next message wakes the worker at once,
    // and the one after it waits for that wake's read.
    for n in [1, 2] {
        send_update(&state, &body, n, Value::Null, opened_at).await;
    }
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 2);
    let woken = woken_by(&state, "woken-second", &requests[1].handoff).await;
    assert_eq!(woken["messages"][0]["text"], "Update 1.");

    // A read of one Event leaves the third message unread, so its retry
    // writes a wake for it.
    worker_read(&state, &context, "read-one", &first, 1, None).await;
    assert_eq!(queued_until_read(&state).await, 1);
    retry_at(&state, opened_at + 60_000, &mut HashMap::new()).await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 3);
    let woken = woken_by(&state, "woken-third", &requests[2].handoff).await;
    assert_eq!(woken["messages"][0]["text"], "Update 2.");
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
