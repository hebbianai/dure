use super::*;

async fn policy(
    state: &ServiceState,
    ms: Value,
    caller: Value,
) -> Result<Value, BackendDispatchError> {
    crate::inbox_wake_policy::invoke(
        state,
        crate::inbox_wake_policy::PUT,
        &json!({
            "schemaVersion": 1, "agentId": "coordinator-1", "batchMs": ms, "caller": caller
        }),
        None,
    )
    .await
}

async fn status(state: &ServiceState) -> Value {
    crate::inbox_wake_policy::invoke(
        state,
        crate::inbox_wake_policy::GET,
        &json!({"schemaVersion":1,"agentId":"coordinator-1"}),
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn wake_policy_is_for_the_person_or_the_agent_itself() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_, body) = prepare_exact_session_message(&state).await;
    let session = &body["session"];
    let caller =
        json!({"session":{"sessionId":session["sessionId"], "workspaceId":session["workspaceId"]}});
    policy(&state, json!(30000), caller).await.unwrap();
    seed_native_owner(&state, "worker", "worker-session", "worker-workspace").await;
    for other in [
        json!({"agentId":"worker"}),
        json!({"session":{"sessionId":"worker-session","workspaceId":"worker-workspace"}}),
    ] {
        assert!(policy(&state, json!(7200000), other).await.is_err());
    }
    assert_eq!(status(&state).await["batchMs"], 30000);
    policy(&state, json!(60000), Value::Null).await.unwrap();
    assert_eq!(status(&state).await["batchMs"], 60000);
}

#[tokio::test]
async fn wake_digest_restarts_with_the_oldest_batch_and_includes_quiet_but_not_withdrawn() {
    let (root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, mut body) = prepare_exact_session_message(&state).await;
    policy(&state, json!(60000), Value::Null).await.unwrap();
    let now = crate::now_ms().unwrap();
    body["wakeUrgency"] = json!("quiet");
    send_update(&state, &body, 0, json!({"label":"quiet"}), now - HOUR_MS).await;
    retry_at(&state, now, &mut HashMap::new()).await;
    assert!(status(&state).await["digest"].is_null());
    body.as_object_mut().unwrap().remove("wakeUrgency");
    send_update(&state, &body, 1, json!({"label":"deleted"}), now - 5000).await;
    send_update(&state, &body, 2, json!({"label":"kept"}), now).await;
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    crate::agent_inbox::withdraw_all(
        &state,
        &agent,
        &crate::agent_inbox::InboxMessageIds {
            interaction_id: "backlog-1".into(),
            input_id: "deleted".into(),
        },
        true,
    )
    .await
    .unwrap();
    let due = now + 60002;
    let store = dure_app_sqlite::SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    assert_eq!(store.wake_digest(&agent).await.unwrap(), Some((2, due)));
    assert_eq!(
        status(&state).await["digest"],
        json!({"count":2,"dueAtMs":due})
    );
    assert_eq!(
        delivery_progress(&state, &context, 0).await["delivery"]["wake"]["reasonCode"],
        "quiet_until_next_wake"
    );
    assert_eq!(
        delivery_progress(&state, &context, 2).await["delivery"]["wake"]["reasonCode"],
        "batched_until_digest"
    );
    retry_at(&state, due - 1, &mut HashMap::new()).await;
    assert!(deliverer.requests().is_empty());
    retry_at(&state, due, &mut HashMap::new()).await;
    retry_at(&state, due + HOUR_MS, &mut HashMap::new()).await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].handoff.contains("2 unread messages"));
    assert!(!requests[0].handoff.contains("deleted"));
    for n in [0, 2] {
        assert_eq!(
            delivery_progress(&state, &context, n).await["delivery"]["wake"]["state"],
            "triggered"
        );
    }
    assert!(status(&state).await["digest"].is_null());
}

#[tokio::test]
async fn wake_digest_stops_on_read_and_flushes_one_normal_message_on_off() {
    let (_root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, body) = prepare_exact_session_message(&state).await;
    let now = crate::now_ms().unwrap();
    policy(&state, json!(60000), Value::Null).await.unwrap();
    send_update(&state, &body, 0, Value::Null, now).await;
    worker_read(&state, &context, "read-digest", &json!(0), 128, None).await;
    retry_at(&state, now + HOUR_MS, &mut HashMap::new()).await;
    assert!(deliverer.requests().is_empty());
    assert!(status(&state).await["digest"].is_null());
    send_update(&state, &body, 1, Value::Null, now).await;
    policy(&state, Value::Null, Value::Null).await.unwrap();
    assert_eq!(deliverer.requests().len(), 1);
    assert_eq!(
        InboxWake::read(&deliverer.requests()[0].handoff)
            .unwrap()
            .messages,
        1
    );
}

#[tokio::test]
async fn urgent_wake_never_consumes_a_pending_batch() {
    let (_root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (_, mut body) = prepare_exact_session_message(&state).await;
    policy(&state, json!(60000), Value::Null).await.unwrap();
    let now = crate::now_ms().unwrap();
    for n in 0..5 {
        send_update(&state, &body, n, Value::Null, now).await;
    }
    body["wakeUrgency"] = json!("urgent");
    send_update(&state, &body, 6, Value::Null, now).await;
    assert_eq!(deliverer.requests().len(), 1);
    assert_eq!(status(&state).await["digest"]["count"], 5);
}

#[tokio::test]
async fn wake_batch_starter_sets_a_parentless_plan_and_cannot_change_it_on_replay() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "send-delivery-project".into(),
        "Send delivery fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };

    let mut body = json!({"schemaVersion":1,"idempotencyKey":"batch-start","projectId":"send-delivery-project",
        "providerId":"codex","agentName":"lead","worktree":{"kind":"project_root"},"promptDigest":null,
        "interactionPreference":"native_cli","notifyBatchMs":30000});
    let preview = preview_agent_spawn(&state, &authority, &body)
        .await
        .unwrap();
    let id: AgentIdV1 =
        serde_json::from_value(preview["receipt"]["plan"]["agentId"].clone()).unwrap();
    assert_eq!(state.store.wake_batch(&id).await.unwrap(), Some(30000));
    body["notifyBatchMs"] = json!(7200000);
    assert!(
        preview_agent_spawn(&state, &authority, &body)
            .await
            .is_err()
    );
    assert_eq!(state.store.wake_batch(&id).await.unwrap(), Some(30000));
}

#[tokio::test]
async fn wake_owner_and_child_attention_reach_a_batching_agent_immediately() {
    use agent_orchestration::domain::{
        CHILD_REQUEST_KEY_PREFIX, ChannelOrigin, InteractionSender, SenderOrigin,
    };
    let (_root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed; 2]).await;
    let (_, mut body) = prepare_exact_session_message(&state).await;
    policy(&state, json!(60000), Value::Null).await.unwrap();
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let owner = InteractionSender::from_origin(SenderOrigin::Channel(ChannelOrigin {
        organization: "org".into(),
        conversation: "Work".into(),
        seq: 1,
        thread: 1,
        delivery: "dlv-1".into(),
        by_owner: true,
    }));
    let attention = InteractionSender {
        agent: Some(agent_orchestration::domain::SenderAgentRef::new("child").unwrap()),
        label: None,
        replace_key: Some(format!("{CHILD_REQUEST_KEY_PREFIX}run-1")),
        remote: None,
        origin: None,
    };
    for (n, from) in [owner, attention].into_iter().enumerate() {
        body["interactionId"] = json!(format!("message.child-result.{n}"));
        body["idempotencyKey"] = body["interactionId"].clone();
        let opened = crate::open_session_message(
            &state,
            serde_json::from_value(body.clone()).unwrap(),
            Some(from),
        )
        .await
        .unwrap();
        opened.wake.unwrap();
        assert_eq!(
            json!(opened.receipt.deliveries[0])["wake"]["state"],
            "triggered",
            "{:?}",
            opened.receipt.deliveries[0].wake
        );
        assert_eq!(deliverer.requests().len(), n + 1);
    }
    assert!(status(&state).await["digest"].is_null());
}

#[tokio::test]
async fn wake_batch_reports_the_window_to_send_and_wait_and_the_deadline_to_work() {
    let (_root, state, _, deliverer) = fixture(Vec::new()).await;
    let (context, mut body) = prepare_exact_session_message(&state).await;
    let now = crate::now_ms().unwrap();
    body["openedAtMs"] = json!(now);
    policy(&state, json!(600000), Value::Null).await.unwrap();
    let opened = invoke_orchestration(&state, "open-held", OPEN, body.clone()).await;
    assert_eq!(opened["receipt"]["batchMs"], 600000);
    let progress=invoke_orchestration(&state,"wait-held","interaction.progress",json!({
        "schemaVersion":1,"authority":context["target"]["authority"],"interactionId":body["interactionId"],
        "participant":context["coordinatorGrant"]["participant"],"readCapability":context["interactionCapability"]
    })).await;
    assert_eq!(progress["receipt"]["batchMs"], 600000);
    let load = crate::agent_compaction::read(
        &state,
        &json!({"schemaVersion":1,"agentId":"coordinator-1","dayStartMs":now}),
    )
    .await
    .unwrap();
    assert_eq!(
        load["load"]["digest"],
        json!({"count":1,"dueAtMs":now+600000})
    );
    assert!(deliverer.requests().is_empty());
}

#[tokio::test]
async fn wake_a_decision_addressed_to_the_worker_even_with_a_pending_digest() {
    let (_root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, body) = prepare_exact_session_message(&state).await;
    policy(&state, json!(60000), Value::Null).await.unwrap();
    let now = crate::now_ms().unwrap();
    send_update(&state, &body, 0, Value::Null, now).await;
    let session = serde_json::from_value(body["session"].clone()).unwrap();
    let exact = crate::exact_orchestration_context(&state, &session)
        .await
        .unwrap();
    let mut worker = crate::worker_audience_grant(&exact).unwrap();
    worker
        .capabilities
        .push(exact.coordinator_reply_capability.clone());
    let opened=invoke_orchestration(&state,"ask-now","interaction.open",json!({
        "schemaVersion":1,"idempotencyKey":"ask-now","writeCapability":context["interactionCapability"],
        "expectedDispatchRevision":context["dispatchRevision"],"openedAtMs":now+1,
        "interaction":{"kind":"decision","common":{"id":"ask-now","target":context["target"],
        "author":context["coordinatorGrant"]["participant"],"audience":{"grants":[worker]},
        "title":"Which scope?", "descriptionMarkdown":"Select the scope."},
        "response":{"kind":"select","options":[{"id":"a","label":"Local"},{"id":"b","label":"Remote"}],
        "minSelections":1,"maxSelections":1},"replyCapability":context["coordinatorReplyCapability"]}
    })).await;
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "triggered"
    );
    assert_eq!(deliverer.requests().len(), 1);
    assert_eq!(status(&state).await["digest"]["count"], 1);
}

#[cfg(unix)]
#[tokio::test]
async fn wake_policy_checks_the_process_on_the_request_socket() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    prepare_exact_session_message(&state).await;
    let state = std::sync::Arc::new(state);
    let mut body = json!({"schemaVersion":1,"agentId":"coordinator-1","batchMs":60000});
    let request = |body| {
        crate::service_fixture::request_over_test_connection(
            state.clone(),
            crate::inbox_wake_policy::PUT,
            "agent_runtime.inbox_wake_policy.v1",
            body,
        )
    };
    let response = request(body.clone()).await;
    assert_eq!(response["result"]["batchMs"], 60000, "{response}");
    body["caller"] = json!({"agentId":"worker"});
    body["batchMs"] = json!(7200000);
    let refused = request(body).await;
    assert_eq!(refused["error"]["code"], "not_the_agent", "{refused}");
    assert_eq!(status(&state).await["batchMs"], 60000);
}

#[cfg(unix)]
#[tokio::test]
async fn wake_policy_never_treats_a_stale_peer_as_the_person() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    prepare_exact_session_message(&state).await;
    let mut process = hmux_client::exact_local_process_generation(std::process::id()).unwrap();
    process.start_marker.push_str("-previous");
    let result = crate::inbox_wake_policy::invoke(
        &state,
        crate::inbox_wake_policy::PUT,
        &json!({"schemaVersion":1,"agentId":"coordinator-1","batchMs":7200000}),
        Some(&crate::agent_process::Peer(process)),
    )
    .await;
    assert_eq!(result.unwrap_err().code, "not_the_agent");
    assert!(status(&state).await["batchMs"].is_null());
}

#[tokio::test]
async fn wake_digest_skips_stopped_remote_link_and_wakes_for_local_message_behind_it() {
    let (_root, state, _, deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (context, body) = prepare_exact_session_message(&state).await;
    policy(&state, json!(60000), Value::Null).await.unwrap();
    let now = crate::now_ms().unwrap();

    // Oldest held message came from a remote backend whose link has since stopped
    // (no holding consent for tag `deadbeef`). With only this message waiting,
    // nothing wakes and no digest is scheduled.
    let mut stopped_remote = body.clone();
    let remote_id = "message.client-link.deadbeef.1";
    stopped_remote["idempotencyKey"] = json!(remote_id);
    stopped_remote["interactionId"] = json!(remote_id);
    stopped_remote["descriptionMarkdown"] = json!("Remote update from stopped link.");
    stopped_remote["openedAtMs"] = json!(now - 10_000);
    invoke_orchestration(&state, remote_id, OPEN, stopped_remote).await;

    assert!(status(&state).await["digest"].is_null());
    retry_at(&state, now + HOUR_MS, &mut HashMap::new()).await;
    assert!(
        deliverer.requests().is_empty(),
        "only a stopped link's held message must wake nothing"
    );

    // A local message arrives behind it. The digest uses the local message's
    // timestamp (due at `now + 60_000`, not `now - 10_000 + 60_000`) and wakes
    // once that local message is due.
    let local_at = now;
    send_update(&state, &body, 0, json!({"label": "local"}), local_at).await;
    let local_due = local_at + 60_000;
    assert_eq!(
        status(&state).await["digest"],
        json!({"count": 2, "dueAtMs": local_due})
    );
    retry_at(&state, local_due - 1, &mut HashMap::new()).await;
    assert!(
        deliverer.requests().is_empty(),
        "stopped link's earlier timestamp must not trigger the digest early"
    );
    retry_at(&state, local_due, &mut HashMap::new()).await;
    let requests = deliverer.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].handoff.contains("2 unread messages"));
    assert_eq!(
        delivery_progress(&state, &context, 0).await["delivery"]["wake"]["state"],
        "triggered"
    );
    assert!(status(&state).await["digest"].is_null());
}
