use super::*;
use crate::workflow_tests::inbox_digest_tests::worker_read;

async fn messages(state: &ServiceState, context: &Value) -> Vec<Value> {
    let read = worker_read(state, context, "read-requests", &json!(0), 128, None).await;
    let mut messages = Vec::new();
    for event in read["events"].as_array().unwrap() {
        if let Some(id) = event["kind"]["interactionId"].as_str() {
            messages.push(parent_message(state, context, id).await["common"].clone());
        }
    }
    messages
}

async fn pass(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
}

#[tokio::test]
async fn unread_requests_follow_each_child_across_restarts() {
    let (_root, state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 6],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let mut hosts = Vec::new();
    let mut runs = Vec::new();
    for name in ["alpha", "beta"] {
        let child = spawn_registered_child(
            &state,
            json!({
                "parent": {"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE},
                "agentName": name, "idempotencyKey": name,
            }),
        )
        .await;
        let host = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(
            &state,
            &host,
            "ready",
            "working",
            ("approval_required", Some("first")),
            "0",
        );
        hosts.push(host);
        runs.push(child);
    }
    pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(prompts.requests().len(), 1);
    report_child(
        &state,
        &hosts[0],
        "ready",
        "working",
        ("input_required", Some("second")),
        "0",
    );
    pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    let read = messages(&state, &context).await;
    let mut titles: Vec<_> = read.iter().map(|m| m["title"].as_str().unwrap()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["alpha needs input", "beta needs approval"]);
    // A lead moving into Chat checks the terminal read by outcome key.
    let key = child_result_delivery::interaction_id(
        &runs[0].operation_id,
        &ChildParent::of(&runs[0].plan.request).unwrap(),
        &format!("input_required:{}:0:second", hosts[0].terminal_epoch),
    );
    assert!(state.store.orchestration_message_read(&key).await.unwrap());
    pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(
        prompts.requests().len(),
        1,
        "reading a replacement survives a restart"
    );
}

#[tokio::test]
async fn a_restart_finishes_a_missing_wake_once_for_either_kind_of_request() {
    for kind in ["approval_required", "input_required"] {
        let (root, state, _, prompts) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed])
                .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let (child, _repository) = spawn_linked_child(&state).await;
        let host = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(
            &state,
            &host,
            "ready",
            "working",
            (kind, Some("first")),
            "0",
        );
        // Simulate a crash after the open committed but before the wake request.
        let db = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
        )
        .await
        .unwrap();
        sqlx::query(
            "CREATE TRIGGER refuse_wake BEFORE UPDATE ON workflow_interaction_deliveries
            WHEN json_extract(NEW.delivery_json, '$.receipt.wake') IS NOT NULL
            BEGIN SELECT RAISE(ABORT, 'wake unavailable'); END",
        )
        .execute(&db)
        .await
        .unwrap();
        pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        assert!(prompts.requests().is_empty());
        let id = child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::of(&child.plan.request).unwrap(),
            &format!("{kind}:{}:0:first", host.terminal_epoch),
        );
        assert_eq!(
            state
                .store
                .orchestration_message_progress(&id)
                .await
                .unwrap()
                .len(),
            1
        );
        sqlx::query("DROP TRIGGER refuse_wake")
            .execute(&db)
            .await
            .unwrap();
        for _ in 0..2 {
            pass(&state, &mut ChildResultDeliveries::new(&state)).await;
            assert_eq!(prompts.requests().len(), 1);
        }
        let read = messages(&state, &context).await;
        assert_eq!(read.len(), 1);
        assert!(read[0]["title"].as_str().unwrap().contains("needs"));
    }
}

#[tokio::test]
async fn a_held_wake_after_restart_only_fires_for_a_still_open_request() {
    for answered in [true, false] {
        let (_root, state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![
                DeliveryOutcome::Fail("hmux_input_draft_pending", false),
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let (child, _repository) = spawn_linked_child(&state).await;
        let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
        let mut chat = ChatConversation {
            binding,
            sequence: 0,
        };
        chat.commit(
            &state,
            vec![
                chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
                chat.ask("question", AgentPendingRequestKindV1::Question),
            ],
        )
        .await;
        pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        assert_eq!(prompts.requests().len(), 1);
        if answered {
            chat.commit(&state, vec![chat.answer("question")]).await;
        }
        pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        let later = crate::now_ms().unwrap() + 60_000;
        for _ in 0..2 {
            crate::interaction_wake::retry_queued_wakes(&state, later, &mut Default::default())
                .await;
        }
        assert_eq!(prompts.requests().len(), if answered { 1 } else { 2 });
        let read = messages(&state, &context).await;
        assert_eq!(read.len(), 1);
        assert_eq!(read[0]["title"] == "fix-12 needs input", !answered);
    }
}

#[tokio::test]
async fn an_unread_request_never_replaces_a_turn_failure_or_exit() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 5],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    for (lifecycle, activity, attention) in [
        ("ready", "waiting", ("none", None)),
        ("ready", "working", ("approval_required", Some("approval"))),
        ("ready", "waiting", ("error", Some("error"))),
        ("ready", "working", ("input_required", Some("question"))),
        ("exited", "waiting", ("none", None)),
    ] {
        report_child(&state, &host, lifecycle, activity, attention, "1");
        pass(&state, &mut deliveries).await;
    }
    let read = messages(&state, &context).await;
    assert_eq!(read.len(), 4);
    for outcome in [
        dure_app::ChildOutcomeV1::TurnCompleted,
        dure_app::ChildOutcomeV1::Error,
        dure_app::ChildOutcomeV1::Exited,
    ] {
        let title = format!("fix-12 {}", outcome.phrase());
        assert_eq!(
            read.iter().filter(|m| m["title"] == title).count(),
            1,
            "{title}"
        );
    }
    assert!(
        read.iter()
            .any(|m| m["title"].as_str().unwrap().contains("answered"))
    );
}

#[tokio::test]
async fn five_requests_answered_before_the_lead_reads_leave_one_quiet_update() {
    for kind in ["approval_required", "input_required"] {
        let (_root, state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed; 5],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let (child, _repository) = spawn_linked_child(&state).await;
        let host = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        let mut deliveries = ChildResultDeliveries::new(&state);
        for i in 0..5 {
            let id = format!("request-{i}");
            report_child(&state, &host, "ready", "working", (kind, Some(&id)), "0");
            pass(&state, &mut deliveries).await;
            assert_eq!(prompts.requests().len(), 1);
            report_child(&state, &host, "ready", "working", ("none", None), "0");
            // The last answer beats both the inbox read and the next pass.
            if i < 4 {
                pass(&state, &mut deliveries).await;
            }
        }
        let read = messages(&state, &context).await;
        assert_eq!(read.len(), 1);
        assert!(read[0]["title"].as_str().unwrap().contains("answered"));
        assert!(
            !read[0]["descriptionMarkdown"]
                .as_str()
                .unwrap()
                .contains("waiting")
        );
    }
}
