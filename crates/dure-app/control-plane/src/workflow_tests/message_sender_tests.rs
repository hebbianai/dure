use super::native_session_lookup_tests::seed_native_owner;
use super::*;
use agent_orchestration::domain::{InteractionSender, SenderAgentRef};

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
        fixture_with_delivery(Vec::new(), vec![held()]).await;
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
        repeat["receipt"]["deliveries"][0]["wake"], first["receipt"]["deliveries"][0]["wake"],
        "the newest copy takes over the held wake as it is"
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
    assert_eq!(
        deliverer.requests().len(),
        1,
        "a repeat writes no wake of its own while the held one waits"
    );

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
async fn the_next_message_of_a_replace_key_takes_over_the_wake_of_the_one_it_replaces() {
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), vec![held()]).await;
    seed_native_owner(&state, "lead-agent", "lead-session", "lead-workspace").await;
    assert!(
        control_plane_capabilities()
            .contains(&"orchestration.interaction.replace_key_v1".to_string())
    );
    let (context, mut body) = prepare_exact_session_message(&state).await;
    body["descriptionMarkdown"] = json!("Building: 10%.");
    body["sender"] = json!({
        "session": { "sessionId": "lead-session", "workspaceId": "lead-workspace" },
        "replaceKey": "build-status",
    });
    let first = invoke_orchestration(&state, "replace-first", OPEN, body.clone()).await;
    assert_eq!(
        first["receipt"]["interaction"]["common"]["sender"],
        json!({ "agent": "lead-agent", "replaceKey": "build-status" })
    );

    let first_id = body["interactionId"].clone();
    body["idempotencyKey"] = json!("replace-next");
    body["interactionId"] = json!("assignment-existing-session-next");
    body["descriptionMarkdown"] = json!("Building: 60%.");
    body["openedAtMs"] = json!(1_200);
    let next = invoke_orchestration(&state, "replace-next", OPEN, body).await;
    assert_eq!(
        next["receipt"]["deliveries"][0]["wake"], first["receipt"]["deliveries"][0]["wake"],
        "the next status takes over the held wake as it is"
    );
    let older = invoke_orchestration(
        &state,
        "replace-older-progress",
        "interaction.progress",
        json!({
            "schemaVersion": 1, "authority": context["target"]["authority"],
            "interactionId": first_id,
            "participant": context["coordinatorGrant"]["participant"],
            "readCapability": context["interactionCapability"],
        }),
    )
    .await;
    assert_eq!(wake_of(&older)["state"], "queued_until_next_turn");
    assert_eq!(wake_of(&older)["reasonCode"], "superseded_by_replacement");
    assert_eq!(
        older["receipt"]["deliveries"][0]["guidance"],
        "await_inbox_read"
    );
    assert_eq!(deliverer.requests().len(), 1);
    let queued = state
        .store
        .queued_orchestration_wakes(&["hmux_input_draft_pending"], i64::MAX, 0, 16)
        .await
        .unwrap();
    assert_eq!(queued.len(), 1, "a retry pass finds only the newest status");
    assert_eq!(
        serde_json::to_value(&queued[0].delivery.receipt_id).unwrap(),
        next["receipt"]["deliveries"][0]["receiptId"]
    );
}

/// The lead's #1036 review case: a worker's wake is held by unsent text, a
/// repeat is opened and its own wake step never runs (the control plane
/// stops between the two), then the text is cleared. The held wake moved
/// with the open, so exactly one wake still reaches the worker.
#[tokio::test]
async fn a_repeat_whose_own_wake_step_never_runs_still_wakes_the_worker_once() {
    let (_root, state, _launcher, deliverer) =
        fixture_with_delivery(Vec::new(), vec![held(), DeliveryOutcome::Succeed]).await;
    seed_native_owner(&state, "lead-agent", "lead-session", "lead-workspace").await;
    let (context, mut body) = prepare_exact_session_message(&state).await;
    let opened_at = crate::now_ms().unwrap();
    body["openedAtMs"] = json!(opened_at);
    body["sender"] = json!({
        "session": { "sessionId": "lead-session", "workspaceId": "lead-workspace" },
        "label": "nightly",
    });
    invoke_orchestration(&state, "held-first", OPEN, body.clone()).await;
    assert_eq!(deliverer.requests().len(), 1);

    let context: DispatchContextReceipt = serde_json::from_value(context).unwrap();
    let repeat = state
        .store
        .interaction_service()
        .open(OpenInteractionRequest {
            schema_version: 1,
            idempotency_key: "held-repeat".into(),
            write_capability: context.interaction_capability.clone(),
            expected_dispatch_revision: context.dispatch_revision,
            opened_at_ms: opened_at + 1_000,
            interaction: InteractionDraft::Message {
                common: InteractionDraftCommon {
                    id: InteractionId::new("held-repeat").unwrap(),
                    target: context.target.clone(),
                    author: context.coordinator_grant.participant.clone(),
                    audience: Audience {
                        grants: vec![crate::worker_audience_grant(&context).unwrap()],
                    },
                    title: body["title"].as_str().unwrap().into(),
                    description_markdown: body["descriptionMarkdown"].as_str().unwrap().into(),
                },
                purpose: MessagePurpose::Update,
            },
            sender: Some(InteractionSender {
                agent: Some(SenderAgentRef::new("lead-agent").unwrap()),
                label: Some("nightly".into()),
                replace_key: None,
                remote: None,
                origin: None,
            }),
        })
        .await
        .unwrap();
    let repeat_receipt = repeat.deliveries[0].receipt_id.as_str().to_owned();

    let mut attempted = std::collections::HashMap::new();
    let cleared = opened_at + 60 * 60_000;
    crate::interaction_wake::retry_queued_wakes(&state, cleared, &mut attempted).await;
    let requests = deliverer.requests();
    assert_eq!(
        requests.len(),
        2,
        "the held wake fires once the text is gone"
    );
    assert!(
        requests[1]
            .handoff
            .contains(&repeat_receipt.strip_prefix("delivery-").unwrap()[..12]),
        "it names the newest copy"
    );
    for later in [cleared + 60 * 60_000, cleared + 2 * 60 * 60_000] {
        crate::interaction_wake::retry_queued_wakes(&state, later, &mut attempted).await;
    }
    assert_eq!(deliverer.requests().len(), 2, "and it fires exactly once");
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
        json!({ "replaceKey": "two\nlines" }),
        json!({ "replaceKey": "" }),
        json!({ "agent": "lead-agent" }),
    ] {
        assert_eq!(
            refused(sender.clone()).await.code,
            "orchestration_request_invalid",
            "{sender}"
        );
    }
}
