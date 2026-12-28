use super::super::inbox_digest_tests::worker_read;
use super::stops::{finish_chat_turn, stop, stop_via_api};
use super::*;

async fn spawn_for_session(
    state: &ServiceState,
    name: &str,
) -> (
    AgentSpawnJournalReceiptV1,
    AgentCheckpointBindingAuthorityV1,
) {
    let child = spawn_registered_child(
        state,
        json!({
            "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE },
            "agentName": name,
            "idempotencyKey": format!("ending-{name}"),
        }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    (child, authority)
}

async fn opened_interaction_ids(
    state: &ServiceState,
    context: &Value,
    request_id: &str,
    cursor: &Value,
) -> (Vec<String>, Value) {
    let read = worker_read(state, context, request_id, cursor, 128, None).await;
    let ids = read["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| {
            let kind = &event["kind"];
            (kind["kind"] == "interaction_opened")
                .then(|| kind["interactionId"].as_str().map(str::to_owned))
                .flatten()
        })
        .collect();
    (ids, read["nextCursor"].clone())
}

/// Point 4 of #4626: when several children of a terminal lead end in the same
/// pass, one Message lists all of them and wakes the lead once; a restarted
/// control plane sends no duplicate.
#[tokio::test]
async fn several_children_ending_together_send_one_message_and_one_wake_to_terminal_lead() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 3],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (a, auth_a) = spawn_for_session(&state, "worker-a").await;
    let (b, auth_b) = spawn_for_session(&state, "worker-b").await;
    let (_c, auth_c) = spawn_for_session(&state, "worker-c").await;

    // Mix of Stopped (a, b) and Exited (c) ending together.
    report_child(&state, &auth_a, "ready", "working", ("none", None), "0");
    report_child(&state, &auth_b, "ready", "working", ("none", None), "0");
    stop(&state, &a.plan.agent_id).await;
    stop(&state, &b.plan.agent_id).await;
    report_child(&state, &auth_c, "exited", "waiting", ("none", None), "1");

    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();

    assert_eq!(wakes.requests().len(), 1);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert_eq!(ids.len(), 1, "expected one combined Message: {ids:?}");
    assert!(
        ids[0].starts_with("message.child-results."),
        "unexpected id: {}",
        ids[0]
    );
    let message = parent_message(&state, &context, &ids[0]).await;
    let title = message["common"]["title"].as_str().unwrap();
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert_eq!(
        title,
        "3 runs need a look: worker-a, worker-b was stopped · worker-c exited"
    );
    assert!(
        body.contains("Your child Run **worker-a** was stopped."),
        "{body}"
    );
    assert!(
        body.contains("Your child Run **worker-b** was stopped."),
        "{body}"
    );
    assert!(
        body.contains("Your child Run **worker-c** exited."),
        "{body}"
    );

    // Restarted control plane sees the same ended set and neither opens a
    // second Message nor wakes the lead again.
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let (after_restart, _) = opened_interaction_ids(&state, &context, "read-2", &cursor).await;
    assert!(after_restart.is_empty(), "{after_restart:?}");
}

/// Children ending shortly apart while another sibling still works are held
/// during the coalescing window and flushed together in one Message once the
/// window elapses; the last child flushes immediately with its single-child
/// Message when no sibling remains.
#[tokio::test]
async fn children_ending_shortly_apart_while_a_sibling_works_coalesce_after_the_window() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 3],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (alpha, auth_alpha) = spawn_for_session(&state, "alpha").await;
    let (_beta, auth_beta) = spawn_for_session(&state, "beta").await;
    let (gamma, auth_gamma) = spawn_for_session(&state, "gamma").await;

    report_child(&state, &auth_alpha, "ready", "working", ("none", None), "0");
    report_child(&state, &auth_beta, "ready", "working", ("none", None), "0");
    report_child(&state, &auth_gamma, "ready", "working", ("none", None), "0");

    let mut deliveries = ChildResultDeliveries::new(&state);
    let mut pass = HostPass::default();

    // Tick 1: alpha stops while beta and gamma still work -> held.
    stop(&state, &alpha.plan.agent_id).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert!(ids.is_empty(), "{ids:?}");

    // Tick 2: beta exits within the window while gamma still works -> still held.
    report_child(&state, &auth_beta, "exited", "waiting", ("none", None), "0");
    host_pass_reads_child(&state, &mut pass, &auth_beta, true).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-2", &cursor).await;
    assert!(ids.is_empty(), "{ids:?}");

    // Window elapses -> Tick 3 flushes alpha and beta together in one Message.
    deliveries.advance_ending_coalesce();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-3", &cursor).await;
    assert_eq!(ids.len(), 1, "{ids:?}");
    let batch = parent_message(&state, &context, &ids[0]).await;
    assert_eq!(
        batch["common"]["title"],
        "2 runs need a look: alpha was stopped · beta exited"
    );
    let body = batch["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains("**alpha**"));
    assert!(body.contains("**beta**"));
    assert!(!body.contains("**gamma**"));

    // Tick 4: gamma (last active child) exits -> flushes immediately as a
    // single-child Message with the stable single-child ID.
    report_child(
        &state,
        &auth_gamma,
        "exited",
        "waiting",
        ("none", None),
        "0",
    );
    host_pass_reads_child(&state, &mut pass, &auth_gamma, true).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 2);
    let (ids, _) = opened_interaction_ids(&state, &context, "read-4", &cursor).await;
    let expected_gamma_id = child_result_delivery::interaction_id(
        &gamma.operation_id,
        &ChildParent::Session(AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        }),
        &format!("exited:{}", auth_gamma.terminal_epoch),
    );
    assert_eq!(ids, vec![expected_gamma_id.clone()]);
    let solo = parent_message(&state, &context, &expected_gamma_id).await;
    assert_eq!(solo["common"]["title"], "gamma exited");
}

/// A quiet stop (the parent's own stop of a resting child) neither joins an
/// ending batch nor delays its sibling's ending.
#[tokio::test]
async fn a_quiet_stop_does_not_join_or_delay_a_siblings_ending() {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (quiet, _) = spawn_for_session(&state, "quiet-child").await;
    let (real, auth_real) = spawn_for_session(&state, "real-child").await;

    // quiet-child rests in Chat and is stopped by its parent session.
    finish_chat_turn(&mut state, &quiet.plan.agent_id).await;
    stop_via_api(
        &state,
        "stop-quiet-sibling",
        "agent_runtime.stop",
        json!({
            "schemaVersion": 1,
            "agentId": quiet.plan.agent_id,
            "caller": {
                "session": {
                    "sessionId": PARENT_SESSION,
                    "workspaceId": PARENT_WORKSPACE,
                }
            },
        }),
    )
    .await
    .unwrap();

    // real-child exits.
    report_child(&state, &auth_real, "exited", "waiting", ("none", None), "0");

    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();

    assert_eq!(wakes.requests().len(), 1);
    let (ids, _) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert_eq!(ids.len(), 1, "{ids:?}");
    let expected_real_id = child_result_delivery::interaction_id(
        &real.operation_id,
        &ChildParent::Session(AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        }),
        &format!("exited:{}", auth_real.terminal_epoch),
    );
    assert_eq!(ids, vec![expected_real_id.clone()]);
    let message = parent_message(&state, &context, &expected_real_id).await;
    assert_eq!(message["common"]["title"], "real-child exited");
    assert!(
        !message["common"]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains("quiet-child")
    );
}

/// An ending already delivered alone before a control-plane restart is not
/// re-announced when a sibling ends after the restart.
#[tokio::test]
async fn a_previously_delivered_single_ending_is_not_reannounced_with_a_later_sibling() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (_first, auth_first) = spawn_for_session(&state, "first").await;
    let (second, auth_second) = spawn_for_session(&state, "second").await;

    report_child(
        &state,
        &auth_first,
        "exited",
        "waiting",
        ("none", None),
        "0",
    );
    report_child(
        &state,
        &auth_second,
        "ready",
        "working",
        ("none", None),
        "0",
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    deliveries.advance_ending_coalesce();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert_eq!(ids.len(), 1);

    // Control plane restarts, and `second` has also exited.
    report_child(
        &state,
        &auth_second,
        "exited",
        "waiting",
        ("none", None),
        "0",
    );
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 2);
    let (ids, _) = opened_interaction_ids(&state, &context, "read-2", &cursor).await;
    let expected_second_id = child_result_delivery::interaction_id(
        &second.operation_id,
        &ChildParent::Session(AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        }),
        &format!("exited:{}", auth_second.terminal_epoch),
    );
    assert_eq!(ids, vec![expected_second_id.clone()]);
    let message = parent_message(&state, &context, &expected_second_id).await;
    assert_eq!(message["common"]["title"], "second exited");
    assert!(
        !message["common"]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains("first")
    );
}

/// Open requests (`InputRequired`) are delivered immediately with their
/// individual replace key and are never held back by or merged into an ending
/// batch.
#[tokio::test]
async fn an_open_request_is_not_delayed_or_merged_into_an_ending_batch() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (ended, auth_ended) = spawn_for_session(&state, "ended").await;
    let (asking, auth_asking) = spawn_for_session(&state, "asking").await;

    report_child(&state, &auth_ended, "ready", "working", ("none", None), "0");
    stop(&state, &ended.plan.agent_id).await;
    report_child(
        &state,
        &auth_asking,
        "ready",
        "waiting",
        ("input_required", Some("req-1")),
        "0",
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();

    // Asking's request arrives immediately while ended waits for the window.
    assert_eq!(wakes.requests().len(), 1);
    let (ids, cursor) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert_eq!(ids.len(), 1);
    let request_msg = parent_message(&state, &context, &ids[0]).await;
    assert_eq!(request_msg["common"]["title"], "asking needs input");
    assert_eq!(
        request_msg["common"]["sender"]["replaceKey"],
        format!(
            "{}{}",
            agent_orchestration::domain::CHILD_REQUEST_KEY_PREFIX,
            asking.operation_id
        )
    );

    // After the coalesce window, ended flushes cleanly on its own.
    deliveries.advance_ending_coalesce();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 2);
    let (ids, _) = opened_interaction_ids(&state, &context, "read-2", &cursor).await;
    assert_eq!(ids.len(), 1);
    let ended_msg = parent_message(&state, &context, &ids[0]).await;
    assert_eq!(ended_msg["common"]["title"], "ended was stopped");
}

/// A chat child whose session ended (`SessionEnded`) and is then resumed before
/// the coalesce window expires leaves the window without sending a stale ending.
#[tokio::test]
async fn a_chat_child_that_resumes_during_the_ending_window_sends_no_stale_ending() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let (_, cursor) = opened_interaction_ids(&state, &context, "read-0", &json!(0)).await;

    let (chat_a, _) = spawn_for_session(&state, "chat-a").await;
    let (_chat_b, auth_b) = spawn_for_session(&state, "chat-b").await;

    let mut conv_a = ChatConversation {
        binding: move_child_to_chat(&state, &chat_a.plan.agent_id).await,
        sequence: 0,
    };
    conv_a
        .commit(
            &state,
            vec![
                conv_a.lifecycle("start-1", AgentTimelineLifecycleStateV1::TurnStarted),
                conv_a.session_ended("exit-1", json!({ "exitCode": 1 })),
            ],
        )
        .await;
    report_child(&state, &auth_b, "ready", "working", ("none", None), "0");

    let mut deliveries = ChildResultDeliveries::new(&state);
    // Tick 1: chat-a's SessionEnded is held while chat-b works.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);

    // Before flush, chat-a resumes with a new running turn.
    conv_a
        .commit(
            &state,
            vec![
                conv_a.lifecycle("ready-2", AgentTimelineLifecycleStateV1::SessionReady),
                conv_a.lifecycle("start-2", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    deliveries.advance_ending_coalesce();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let (ids, _) = opened_interaction_ids(&state, &context, "read-1", &cursor).await;
    assert!(ids.is_empty(), "{ids:?}");
}
