use super::*;
use crate::child_result_delivery::{self, ChildResultDeliveries};
use crate::workflow_tests::child_result_delivery_tests::{
    ChatConversation, PARENT_SESSION, PARENT_WORKSPACE, RecordingCommands, parent_message,
    stops::stop_via_api,
};
use crate::workflow_tests::inbox_digest_tests::worker_read;
use crate::workflow_tests::spawn_children_tests::listed_child;
use dure_app::AgentPendingRequestKindV1;

fn parent() -> Value {
    json!({"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE})
}

async fn linked() -> (Cloud, Value, FakePromptDeliverer) {
    let (root, state, _, wakes) =
        fixture_with_delivery(vec![], vec![DeliveryOutcome::Succeed; 2]).await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let chat = Cloud::launch(root, state, parent()).await;
    (chat, context, wakes)
}

async fn poll(chat: &Cloud) {
    child_result_delivery::tick(&chat.state, &mut ChildResultDeliveries::new(&chat.state))
        .await
        .unwrap();
}

async fn finish(chat: &Cloud) -> Value {
    chat.flag("finish");
    chat.lose().await;
    let turn = listed_child(&chat.state).await;
    assert_eq!(turn["settlement"]["state"], "turn_completed");
    turn
}

async fn conversation(chat: &Cloud) -> ChatConversation {
    let binding = chat.page().await.binding;
    let written = chat
        .state
        .store
        .agent_provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap();
    ChatConversation {
        sequence: written.committed_through_sequence,
        binding,
    }
}

async fn assert_notice(chat: &Cloud, context: &Value, wakes: &FakePromptDeliverer, title: &str) {
    poll(chat).await;
    assert_eq!(wakes.requests().len(), 1);
    let read = worker_read(&chat.state, context, "read", &json!(0), 128, None).await;
    let ids: Vec<_> = read["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["kind"]["interactionId"].as_str())
        .collect();
    assert_eq!(ids.len(), 1);
    let message = parent_message(&chat.state, context, ids[0]).await;
    assert_eq!(message["common"]["title"], title);
}

async fn close_by_parent(chat: &Cloud, operation: &str) {
    stop_via_api(
        &chat.state,
        "close-cloud",
        operation,
        json!({"schemaVersion": 1, "agentId": chat.binding.agent_id, "caller": {"session": parent()}}),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn removing_a_finished_cloud_child_keeps_the_stop_without_waking_its_parent_again() {
    let (chat, context, wakes) = linked().await;
    let turn = finish(&chat).await;
    let state = &chat.state;
    poll(&chat).await;
    assert_eq!(wakes.requests().len(), 1);
    let read = worker_read(state, &context, "read-turn", &json!(0), 128, None).await;

    close_by_parent(&chat, "agent_runtime.remove").await;
    let stopped = listed_child(state).await;
    assert_eq!(stopped["settlement"], json!({"state": "stopped"}));
    assert_ne!(
        stopped["outcomeId"].as_str().unwrap(),
        turn["outcomeId"].as_str().unwrap()
    );
    poll(&chat).await;
    assert_eq!(wakes.requests().len(), 1);
    let after = worker_read(state, &context, "read-stop", &read["nextCursor"], 128, None).await;
    assert_eq!(after["events"], json!([]));
}

#[tokio::test]
async fn a_parent_can_stop_or_remove_a_resting_cloud_child_before_hearing_its_turn() {
    for operation in ["agent_runtime.stop", "agent_runtime.remove"] {
        let (chat, context, wakes) = linked().await;
        let before = worker_read(&chat.state, &context, "before", &json!(0), 128, None).await;
        finish(&chat).await;
        close_by_parent(&chat, operation).await;
        poll(&chat).await;
        assert!(wakes.requests().is_empty());
        let read = worker_read(
            &chat.state,
            &context,
            "read",
            &before["nextCursor"],
            128,
            None,
        )
        .await;
        assert_eq!(read["events"], json!([]));
    }
}

#[tokio::test]
async fn another_callers_cloud_stop_is_quiet_only_after_the_parent_heard_the_turn() {
    for heard in [false, true] {
        let (chat, context, wakes) = linked().await;
        finish(&chat).await;
        if heard {
            assert_notice(&chat, &context, &wakes, "fix-12 finished a turn").await;
        }
        stop_via_api(
            &chat.state,
            "person-stop",
            "agent_runtime.stop",
            json!({"schemaVersion": 1, "agentId": chat.binding.agent_id}),
        )
        .await
        .unwrap();
        if heard {
            poll(&chat).await;
            assert_eq!(wakes.requests().len(), 1);
        } else {
            assert_notice(&chat, &context, &wakes, "fix-12 was stopped").await;
        }
    }
}

#[tokio::test]
async fn a_missing_cloud_runtime_cannot_attest_to_the_parents_stop() {
    let (chat, context, wakes) = linked().await;
    finish(&chat).await;
    let binding = &chat.binding;
    assert!(
        chat.state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    close_by_parent(&chat, "agent_runtime.stop").await;
    assert_notice(&chat, &context, &wakes, "fix-12 was stopped").await;
}

#[tokio::test]
async fn a_parent_hears_its_own_stop_during_a_cloud_turn() {
    let (chat, context, wakes) = linked().await;
    assert!(chat.page().await.active_turn.is_some());
    close_by_parent(&chat, "agent_runtime.stop").await;
    assert_notice(&chat, &context, &wakes, "fix-12 was stopped").await;
}

#[tokio::test]
async fn a_parent_hears_its_own_cloud_stop_with_an_open_question_or_approval() {
    use AgentPendingRequestKindV1::{Permission, Question};
    for kind in [Question, Permission] {
        let (chat, context, wakes) = linked().await;
        finish(&chat).await;
        let mut log = conversation(&chat).await;
        log.commit(&chat.state, vec![log.ask("open", kind)]).await;
        close_by_parent(&chat, "agent_runtime.stop").await;
        assert_notice(&chat, &context, &wakes, "fix-12 was stopped").await;
    }
}

#[tokio::test]
async fn a_parent_hears_a_cloud_stop_if_the_cursor_moves_on_the_same_turn() {
    let (chat, context, wakes) = linked().await;
    finish(&chat).await;
    let state = &chat.state;
    let binding = &chat.binding;
    let mut log = conversation(&chat).await;
    // A command already in flight adds to the answer during stop_client,
    // after the close read the completed turn but before it confirms it.
    let commands = Arc::new(RecordingCommands::default());
    let backend = Arc::downgrade(state);
    *commands.on_stop.lock().unwrap() = Some(Box::pin(async move {
        let state = backend.upgrade().unwrap();
        log.write_unannounced(&state, vec![log.message("late", Role::Assistant, "More")])
            .await;
        assert!(
            child_result_delivery::resting_chat(&state, &log.binding)
                .await
                .is_some()
        );
        Ok(Value::Null)
    }));
    state
        .agent_conversation_runtimes
        .register(binding.clone(), commands.clone())
        .unwrap();
    assert!(
        child_result_delivery::resting_chat(state, binding)
            .await
            .is_some()
    );
    close_by_parent(&chat, "agent_runtime.stop").await;
    assert!(commands.on_stop.lock().unwrap().is_none());
    let close = state
        .store
        .effective_agent_runtime_close(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        state
            .store
            .resting_turn_at_close(&close.intent.operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_notice(&chat, &context, &wakes, "fix-12 was stopped").await;
}

#[tokio::test]
async fn a_parent_hears_an_unrequested_cloud_session_exit() {
    let (chat, context, wakes) = linked().await;
    finish(&chat).await;
    let mut log = conversation(&chat).await;
    log.commit(
        &chat.state,
        vec![log.session_ended("exit", json!({"code":1}))],
    )
    .await;
    assert_notice(&chat, &context, &wakes, "fix-12 ended its session").await;
}

#[tokio::test]
async fn a_parent_hears_when_the_cloud_client_loses_contact() {
    let (chat, context, wakes) = linked().await;
    chat.lose_unasked().await;
    assert_notice(
        &chat,
        &context,
        &wakes,
        "Dure lost contact with fix-12 on Codex Cloud",
    )
    .await;
}
