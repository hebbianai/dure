use super::*;

#[tokio::test]
async fn progress_tracks_runtime_change_read_ack_and_completion_across_sqlite_reopen() {
    let (root, state, _launcher, deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail(
            "hmux_agent_prompt_runtime_changed",
            false,
        )],
    )
    .await;
    let (context, body) = prepare_exact_session_message(&state).await;
    invoke_orchestration(
        &state,
        "progress-open",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    let query = json!({
        "schemaVersion": 1, "authority": context["target"]["authority"],
        "interactionId": body["interactionId"], "participant": context["participant"],
        "readCapability": context["deliveryCapability"], "endpointFence": context["endpointFence"]
    });
    let progress = invoke_orchestration(
        &state,
        "progress-queued",
        "interaction.progress",
        query.clone(),
    )
    .await;
    let entry = &progress["receipt"]["deliveries"][0];
    assert_eq!(entry["delivery"]["state"], "queued");
    assert_eq!(
        entry["delivery"]["wake"]["reasonCode"],
        "hmux_agent_prompt_runtime_changed"
    );
    assert_eq!(entry["guidance"], "resolve_exact_session_then_wait");
    assert_eq!(entry["observedAtMs"], Value::Null);
    assert_eq!(progress["receipt"]["workerTurnCorrelation"], "not_recorded");
    let author = invoke_orchestration(&state, "progress-author", "interaction.progress", json!({
        "schemaVersion": 1, "authority": context["target"]["authority"],
        "interactionId": body["interactionId"], "participant": context["coordinatorGrant"]["participant"],
        "readCapability": context["interactionCapability"]
    })).await;
    assert_eq!(author, progress);
    let unchanged = invoke_orchestration(
        &state,
        "progress-again",
        "interaction.progress",
        query.clone(),
    )
    .await;
    assert_eq!(progress, unchanged);
    assert_eq!(deliverer.requests().len(), 1);

    let mut read_body = json!({
        "schemaVersion": 1, "authority": context["target"]["authority"], "target": context["target"],
        "participant": context["participant"], "deliveryCapability": context["deliveryCapability"],
        "endpointFence": context["endpointFence"], "after": 0, "limit": 128
    });
    let read =
        invoke_orchestration(&state, "progress-read", "events.read", read_body.clone()).await;
    let observed = invoke_orchestration(
        &state,
        "progress-observed",
        "interaction.progress",
        query.clone(),
    )
    .await;
    assert_eq!(
        observed["receipt"]["deliveries"][0]["delivery"]["state"],
        "observed"
    );
    assert!(
        observed["receipt"]["deliveries"][0]["observedAtMs"]
            .as_i64()
            .is_some()
    );
    read_body["after"] = read["receipt"]["nextCursor"].clone();
    read_body["acknowledgement"] = json!({ "through": read["receipt"]["nextCursor"], "idempotencyKey": "progress-ack",
        "acknowledgementCapability": context["acknowledgementCapability"] });
    invoke_orchestration(&state, "progress-ack", "events.read", read_body).await;
    let acknowledged = invoke_orchestration(
        &state,
        "progress-acknowledged",
        "interaction.progress",
        query.clone(),
    )
    .await;
    assert_eq!(acknowledged["receipt"]["dispatchState"], "active");
    assert_eq!(acknowledged["receipt"]["completedAtMs"], Value::Null);
    assert_eq!(
        acknowledged["receipt"]["deliveries"][0]["guidance"],
        "await_completion"
    );
    let reopened = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let persisted = reopened
        .interaction_service()
        .progress(serde_json::from_value(query.clone()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(persisted).unwrap(),
        acknowledged["receipt"]
    );
    reopened.close().await;
    invoke_orchestration(&state, "progress-complete", "dispatch.complete", json!({
        "schemaVersion": 1, "idempotencyKey": "progress-complete", "messageId": "progress-completion",
        "target": context["target"], "expectedDispatchRevision": context["dispatchRevision"],
        "completedBy": context["participant"], "endpointFence": context["endpointFence"],
        "audience": { "grants": [context["coordinatorGrant"]] },
        "completionCapability": context["completionCapability"], "title": "Completed",
        "resultMarkdown": "Verified the work.", "completedAtMs": 2_000
    })).await;
    let completed =
        invoke_orchestration(&state, "progress-completed", "interaction.progress", query).await;
    assert_eq!(completed["receipt"]["dispatchState"], "completed");
    assert_eq!(completed["receipt"]["completedAtMs"], 2_000);
    assert_eq!(
        completed["receipt"]["deliveries"][0]["guidance"],
        "dispatch_completed"
    );
    assert_eq!(deliverer.requests().len(), 1);
}

#[tokio::test]
async fn a_worker_reads_a_post_completion_message_with_its_dispatch_context() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Succeed, DeliveryOutcome::Succeed],
    )
    .await;
    let (context, body) = prepare_exact_session_message(&state).await;
    invoke_orchestration(&state, "post-completion-complete", "dispatch.complete", json!({
        "schemaVersion": 1, "idempotencyKey": "post-completion-complete", "messageId": "post-completion-report",
        "target": context["target"], "expectedDispatchRevision": context["dispatchRevision"],
        "completedBy": context["participant"], "endpointFence": context["endpointFence"],
        "audience": { "grants": [context["coordinatorGrant"]] },
        "completionCapability": context["completionCapability"], "title": "Completed",
        "resultMarkdown": "Verified the work.", "completedAtMs": 1_050
    })).await;
    let opened = invoke_orchestration(
        &state,
        "post-completion-open",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(opened["receipt"]["dispatchState"], "completed");
    let read = |participant: &Value, read_capability: &Value, endpoint_fence: Option<&Value>| {
        let mut query = json!({
            "schemaVersion": 1, "authority": context["target"]["authority"],
            "interactionId": body["interactionId"], "participant": participant,
            "readCapability": read_capability
        });
        if let Some(fence) = endpoint_fence {
            query["endpointFence"] = fence.clone();
        }
        query
    };
    for (request_id, query) in [
        (
            "worker-inbox-read",
            read(
                &context["participant"],
                &context["deliveryCapability"],
                Some(&context["endpointFence"]),
            ),
        ),
        (
            "worker-dispatch-read",
            read(
                &context["participant"],
                &context["interactionCapability"],
                Some(&context["endpointFence"]),
            ),
        ),
        (
            "author-read",
            read(
                &context["coordinatorGrant"]["participant"],
                &context["interactionCapability"],
                None,
            ),
        ),
    ] {
        let message = invoke_orchestration(&state, request_id, "interaction.get", query).await;
        assert_eq!(message["receipt"]["kind"], "message");
        assert_eq!(message["receipt"]["common"]["id"], body["interactionId"]);
    }
    let error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "worker-unknown-read",
            "interaction.get",
            read(
                &context["participant"],
                &json!("capability-unknown"),
                Some(&context["endpointFence"]),
            ),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "orchestration_record_not_found");
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
}

#[tokio::test]
async fn events_read_idempotency_conflict_is_terminal() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Succeed, DeliveryOutcome::Succeed],
    )
    .await;
    let (context, first_message) = prepare_exact_session_message(&state).await;
    invoke_orchestration(
        &state,
        "ack-conflict-open-1",
        "interaction.message.open.exact-session",
        first_message.clone(),
    )
    .await;
    let mut second_message = first_message;
    second_message["idempotencyKey"] = json!("exact-message-2");
    second_message["interactionId"] = json!("exact-message-2");
    second_message["openedAtMs"] = json!(1_200);
    invoke_orchestration(
        &state,
        "ack-conflict-open-2",
        "interaction.message.open.exact-session",
        second_message,
    )
    .await;

    let base_read = |after: Value| {
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["participant"],
            "deliveryCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
            "after": after,
            "limit": 128
        })
    };
    let observed = invoke_orchestration(
        &state,
        "ack-conflict-read-all",
        "events.read",
        base_read(json!(0)),
    )
    .await;
    let events = observed["receipt"]["events"].as_array().unwrap();
    assert!(events.len() >= 2);
    let first_cursor = events[events.len() - 2]["cursor"].clone();
    let second_cursor = events[events.len() - 1]["cursor"].clone();

    let ack_request = |after: Value, through: Value, key: &str| {
        let mut body = base_read(after);
        body["acknowledgement"] = json!({
            "through": through,
            "idempotencyKey": key,
            "acknowledgementCapability": context["acknowledgementCapability"],
        });
        body
    };
    invoke_orchestration(
        &state,
        "ack-conflict-commit-1",
        "events.read",
        ack_request(first_cursor.clone(), first_cursor.clone(), "ack-1"),
    )
    .await;
    invoke_orchestration(
        &state,
        "ack-conflict-commit-2",
        "events.read",
        ack_request(second_cursor.clone(), second_cursor.clone(), "ack-2"),
    )
    .await;

    // Acknowledging the older cursor once `after` has advanced past it (either
    // reusing its original key or reusing the newer key) conflicts permanently.
    for (request_id, key) in [
        ("ack-conflict-older-key", "ack-1"),
        ("ack-conflict-newer-key", "ack-2"),
    ] {
        let conflicting = ack_request(second_cursor.clone(), first_cursor.clone(), key);
        let error = dispatch(
            &state,
            &orchestration_backend_request(&state, request_id, "events.read", conflicting.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_idempotency_conflict");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);

        let batch = invoke_orchestration(
            &state,
            &format!("{request_id}-batch"),
            "events.read.batch",
            json!({
                "schemaVersion": 1,
                "authority": context["target"]["authority"],
                "requests": [{ "correlationId": "worker", "request": conflicting }],
            }),
        )
        .await;
        assert_eq!(batch["receipt"]["results"][0]["outcome"], "failed");
        assert_eq!(
            batch["receipt"]["results"][0]["error"]["code"],
            "orchestration_idempotency_conflict"
        );
        assert_eq!(
            batch["receipt"]["results"][0]["error"]["details"]["disposition"],
            "terminal"
        );
    }

    assert_eq!(
        orchestration_service_error(ServiceError::IdempotencyConflict).disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert_eq!(
        orchestration_store_error(DomainStoreErrorV1::IdempotencyConflict {
            reason: "conflict".into(),
        })
        .disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert_eq!(
        orchestration_store_error(DomainStoreErrorV1::InvalidRecord {
            field: "session",
            reason: "invalid".into(),
        })
        .disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert_eq!(
        exact_decision_error(ServiceError::IdempotencyConflict).disposition,
        BackendFailureDispositionV1::Terminal
    );
}
