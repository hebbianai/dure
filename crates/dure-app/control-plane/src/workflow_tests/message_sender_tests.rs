use super::native_session_lookup_tests::seed_native_owner;
use super::*;

const OPEN: &str = "interaction.message.open.exact-session";

fn held() -> DeliveryOutcome {
    DeliveryOutcome::Fail("hmux_input_draft_pending", false)
}

fn wake_of(receipt: &Value) -> &Value {
    &receipt["receipt"]["deliveries"][0]["delivery"]["wake"]
}

#[tokio::test]
async fn a_tracked_message_records_its_resolved_sender_and_a_repeat_takes_over_its_wake() {
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), vec![held(), held()]).await;
    seed_native_owner(&state, "lead-agent", "lead-session", "lead-workspace").await;
    assert!(
        control_plane_capabilities().contains(&"orchestration.interaction.sender_v1".to_string())
    );
    let (context, mut body) = prepare_exact_session_message(&state).await;
    body["sender"] = json!({
        "session": { "sessionId": "lead-session", "workspaceId": "lead-workspace" },
        "label": "nightly",
    });
    let first = invoke_orchestration(&state, "sender-first", OPEN, body.clone()).await;
    assert_eq!(
        first["receipt"]["interaction"]["common"]["sender"],
        json!({ "agent": "lead-agent", "label": "nightly" })
    );
    assert_eq!(
        first["receipt"]["deliveries"][0]["wake"]["reasonCode"],
        "hmux_input_draft_pending"
    );

    let first_id = body["interactionId"].clone();
    body["idempotencyKey"] = json!("sender-repeat");
    body["interactionId"] = json!("assignment-existing-session-repeat");
    body["openedAtMs"] = json!(1_200);
    let repeat = invoke_orchestration(&state, "sender-repeat", OPEN, body.clone()).await;
    assert_eq!(
        repeat["receipt"]["deliveries"][0]["wake"]["reasonCode"], "hmux_input_draft_pending",
        "the newest copy carries the wake"
    );
    let progress = |label: &'static str, interaction_id: Value| {
        invoke_orchestration(
            &state,
            label,
            "interaction.progress",
            json!({
                "schemaVersion": 1, "authority": context["target"]["authority"],
                "interactionId": interaction_id,
                "participant": context["coordinatorGrant"]["participant"],
                "readCapability": context["interactionCapability"],
            }),
        )
    };
    let stored = invoke_orchestration(
        &state,
        "sender-stored",
        "interaction.get",
        json!({
            "schemaVersion": 1, "authority": context["target"]["authority"],
            "interactionId": first_id,
            "participant": context["coordinatorGrant"]["participant"],
            "readCapability": context["interactionCapability"],
        }),
    )
    .await;
    assert_eq!(
        stored["receipt"]["common"]["sender"],
        json!({ "agent": "lead-agent", "label": "nightly" }),
        "the store keeps the sender with the Message"
    );
    let older = progress("sender-older-progress", first_id).await;
    assert_eq!(wake_of(&older)["state"], "queued_until_next_turn");
    assert_eq!(wake_of(&older)["reasonCode"], "superseded_by_repeat");
    assert_eq!(
        older["receipt"]["deliveries"][0]["guidance"],
        "await_inbox_read"
    );
    assert_eq!(deliverer.requests().len(), 2);

    // A retry pass finds only the newest copy's wake.
    let queued = state
        .store
        .queued_orchestration_wakes(&["hmux_input_draft_pending"], i64::MAX, 0, 16)
        .await
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        serde_json::to_value(&queued[0].delivery.receipt_id).unwrap(),
        repeat["receipt"]["deliveries"][0]["receiptId"]
    );
}

#[tokio::test]
async fn a_sender_without_one_bound_agent_records_its_label_alone() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(Vec::new(), vec![held(), held(), held()]).await;
    let (_context, mut body) = prepare_exact_session_message(&state).await;
    let mut open = |label: &'static str, sender: Value| {
        body["idempotencyKey"] = json!(label);
        body["interactionId"] = json!(label);
        body["sender"] = sender;
        let body = body.clone();
        let state = &state;
        async move { invoke_orchestration(state, label, OPEN, body).await }
    };
    let unbound = open(
        "sender-unbound",
        json!({ "session": { "sessionId": "nobody-session", "workspaceId": "w" }, "label": "cron" }),
    )
    .await;
    assert_eq!(
        unbound["receipt"]["interaction"]["common"]["sender"],
        json!({ "label": "cron" })
    );
    let anonymous = open(
        "sender-anonymous",
        json!({ "session": { "sessionId": "nobody-session", "workspaceId": "w" } }),
    )
    .await;
    assert!(
        anonymous["receipt"]["interaction"]["common"]
            .get("sender")
            .is_none()
    );
    let refused = |sender: Value| {
        let mut body = body.clone();
        body["idempotencyKey"] = json!("sender-refused");
        body["interactionId"] = json!("sender-refused");
        body["sender"] = sender;
        let state = &state;
        async move {
            dispatch(
                state,
                &orchestration_backend_request(state, "sender-refused", OPEN, body),
            )
            .await
            .unwrap_err()
        }
    };
    for sender in [
        json!({ "session": { "sessionId": "bad session", "workspaceId": "w" } }),
        json!({ "label": "two\nlines" }),
        json!({ "agent": "lead-agent" }),
    ] {
        assert_eq!(
            refused(sender.clone()).await.code,
            "orchestration_request_invalid",
            "{sender}"
        );
    }
}
