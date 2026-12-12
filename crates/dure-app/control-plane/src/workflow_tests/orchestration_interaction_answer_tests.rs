use super::native_session_lookup_tests::seed_native_owner;
use super::*;

/// A Run whose worker asked its coordinator a Decision: the Decision and the
/// blocked Dispatch's context, as the coordinator reads them.
async fn open_blocking_decision(state: &ServiceState) -> (Value, Value) {
    let created = invoke_orchestration(
        state,
        "interaction-answer-schema-run",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let context = &created["receipt"]["context"];
    let opened = invoke_orchestration(
        state,
        "interaction-answer-decision",
        "interaction.open",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "interaction-answer-decision",
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "openedAtMs": 1_100,
            "interaction": {
                "kind": "decision",
                "common": {
                    "id": "interaction-answer-decision-1",
                    "target": context["target"],
                    "author": context["participant"],
                    "audience": { "grants": [context["coordinatorGrant"].clone()] },
                    "title": "Choose what to work on next",
                    "descriptionMarkdown": "Pick one recommendation or stop."
                },
                "response": {
                    "kind": "select",
                    "options": [
                        { "id": "local", "label": "Local" },
                        { "id": "stop", "label": "Stop here" }
                    ],
                    "minSelections": 1,
                    "maxSelections": 1
                },
                "replyCapability": context["coordinatorReplyCapability"]
            }
        }),
    )
    .await;
    assert_eq!(opened["receipt"]["dispatchState"], "blocked");
    let blocked = invoke_orchestration(
        state,
        "interaction-answer-blocked-context",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(blocked["receipt"]["dispatchState"], "blocked");
    (
        opened["receipt"]["interaction"].clone(),
        blocked["receipt"].clone(),
    )
}

/// The body published by the MCP schema and the dure-orchestration skill,
/// built from the Decision record and the blocked Dispatch's context.
fn documented_answer(interaction: &Value, blocked: &Value, idempotency_key: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": idempotency_key,
        "interactionId": interaction["common"]["id"],
        "target": blocked["target"],
        "expectedRevision": interaction["common"]["revision"],
        "expectedDispatchRevision": blocked["dispatchRevision"],
        "answeredBy": blocked["coordinatorGrant"]["participant"],
        "replyCapability": blocked["coordinatorReplyCapability"],
        "answer": { "kind": "select", "optionIds": ["local"] },
        "answeredAtMs": 1_200
    })
}

#[tokio::test]
async fn interaction_answer_shape_errors_are_terminal_and_documented_answer_commits() {
    let (_root, state, launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
    let (interaction, blocked) = open_blocking_decision(&state).await;

    // A flat body (decisionId, the worker participant, top-level optionIds and
    // no expected revisions) can never deserialize. Retrying is futile.
    let flat = json!({
        "schemaVersion": 1,
        "idempotencyKey": "interaction-answer-flat",
        "decisionId": interaction["common"]["id"],
        "target": blocked["target"],
        "participant": blocked["participant"],
        "interactionCapability": blocked["interactionCapability"],
        "optionIds": ["local"],
        "answeredAtMs": 1_200
    });
    let error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "interaction-answer-flat",
            "interaction.answer",
            flat,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "orchestration_request_invalid");
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);

    let answered = invoke_orchestration(
        &state,
        "interaction-answer-documented",
        "interaction.answer",
        documented_answer(&interaction, &blocked, "interaction-answer-documented"),
    )
    .await;
    let receipt = &answered["receipt"];
    assert_eq!(receipt["dispatchState"], "active");
    assert_eq!(receipt["interaction"]["state"]["state"], "answered");
    assert_eq!(
        receipt["interaction"]["state"]["receipt"].get("sender"),
        None,
        "an answer that names no Session records no sender"
    );
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn an_answer_records_the_agent_of_the_session_it_was_given_from() {
    assert!(
        control_plane_capabilities()
            .contains(&"orchestration.interaction.answer_sender_v1".to_string())
    );
    let session = |id: &str| json!({ "sessionId": id, "workspaceId": "lead-workspace" });
    for (claim, recorded) in [
        (
            json!({ "session": session("lead-session") }),
            Some(json!({ "agent": "lead-agent" })),
        ),
        (
            json!({ "session": session("lead-session"), "label": "nightly" }),
            Some(json!({ "agent": "lead-agent", "label": "nightly" })),
        ),
        // A Session no Agent is bound to names no one: still an answer.
        (json!({ "session": session("unbound-session") }), None),
    ] {
        let (_root, state, _launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
        seed_native_owner(&state, "lead-agent", "lead-session", "lead-workspace").await;
        let (interaction, blocked) = open_blocking_decision(&state).await;
        let mut body = documented_answer(&interaction, &blocked, "answer-from-lead");
        body["sender"] = claim.clone();
        let answered =
            invoke_orchestration(&state, "answer-from-lead", "interaction.answer", body).await;
        assert_eq!(
            answered["receipt"]["interaction"]["state"]["receipt"].get("sender"),
            recorded.as_ref(),
            "{claim}"
        );
        let stored = invoke_orchestration(
            &state,
            "answer-from-lead-stored",
            "interaction.get",
            json!({
                "schemaVersion": 1, "authority": blocked["target"]["authority"],
                "interactionId": interaction["common"]["id"],
                "participant": blocked["coordinatorGrant"]["participant"],
                "readCapability": blocked["coordinatorGrant"]["deliveryCapability"],
            }),
        )
        .await;
        assert_eq!(
            stored["receipt"]["state"]["receipt"].get("sender"),
            recorded.as_ref(),
            "the store keeps who answered with the answer: {claim}"
        );
    }
}

#[tokio::test]
async fn an_answer_refuses_a_replace_key_and_any_sender_field_but_the_claim() {
    let (_root, state, _launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
    seed_native_owner(&state, "lead-agent", "lead-session", "lead-workspace").await;
    let (interaction, blocked) = open_blocking_decision(&state).await;
    let session = json!({ "sessionId": "lead-session", "workspaceId": "lead-workspace" });
    for claim in [
        json!({ "session": session, "replaceKey": "build-status" }),
        json!({ "agent": "lead-agent" }),
        json!("lead-agent"),
    ] {
        let mut body = documented_answer(&interaction, &blocked, "answer-refused");
        body["sender"] = claim.clone();
        let error = dispatch(
            &state,
            &orchestration_backend_request(&state, "answer-refused", "interaction.answer", body),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_request_invalid", "{claim}");
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::Terminal,
            "{claim}"
        );
    }
    let blocked_still = invoke_orchestration(
        &state,
        "answer-refused-context",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(
        blocked_still["receipt"]["dispatchState"], "blocked",
        "a refused answer commits nothing"
    );
}
