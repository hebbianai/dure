use super::*;
use crate::workflow_tests::child_result_delivery_tests::ChatConversation;

const KEY: &str = "dispatch-spawn-request";

async fn scheduled() -> (TempDir, ServiceState, DispatchStopSeed, ChatConversation) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let seed = seed_dispatch_stop(&state, &root, SpawnWorkspaceOwnership::DureOwned).await;
    install_runtime(&mut state, seed.provider_id.clone(), None);
    let request: SchedulePutRequestV1 = serde_json::from_value(json!({
        "schemaVersion":1,"scheduleId":"daily","expectedRevision":0,
        "idempotencyKey":"create","name":"Daily","enabled":true,
        "expression":"* * * * *","timezone":"UTC",
        "runTemplate":{"projectId":"dispatch-project","providerId":"codex","prompt":"Review"}
    }))
    .unwrap();
    state.store.put_schedule(&request, 0).await.unwrap();
    state
        .store
        .claim_schedule_occurrence(&request.schedule_id, 1, 60000, KEY, 60000)
        .await
        .unwrap()
        .unwrap();
    let operation = seed.spawn_operation_id.as_str();
    state
        .store
        .bind_schedule_spawn(KEY, operation)
        .await
        .unwrap();
    state
        .store
        .finish_schedule_launch(KEY, Some(operation), None, 60001)
        .await
        .unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&seed.agent_id)
        .await
        .unwrap()
        .unwrap();
    (
        root,
        state,
        seed,
        ChatConversation {
            binding,
            sequence: 0,
        },
    )
}

async fn read(state: &ServiceState, capabilities: &[String]) -> Value {
    schedule_runtime::invoke(
        state,
        schedule_runtime::ScheduleForm::of(capabilities),
        "schedule.occurrences",
        &json!({"schemaVersion":1,"scheduleId":"daily","includeRuntime":true,"maxItems":256}),
    )
    .await
    .unwrap()["occurrences"][0]
        .clone()
}

async fn cleanup(state: &ServiceState) -> Value {
    read(state, &["schedule.cleanup_v1".into()]).await["cleanup"].clone()
}

#[tokio::test]
async fn only_an_opted_in_reader_can_confirm_the_timed_agent_and_keep_its_history() {
    let (_root, state, seed, _) = scheduled().await;
    assert!(read(&state, &[]).await.get("cleanup").is_none());
    let proof = cleanup(&state).await;
    assert_eq!(proof["agentId"], seed.agent_id.as_str());
    assert!(proof["revision"].is_string());
    assert_eq!(runtime_close_count(&state, &seed.agent_id).await, 0);
    let preview = preview_stop_with_workspace_disposition(
        &state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let mut body = apply_body(&preview);
    body["cleanup"] = proof["revision"].clone();
    let result = call_dispatch_stop(&state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap();
    assert_eq!(result["receipt"]["state"]["status"], "workspace_preserved");
    assert!(seed.checkout.exists());
    assert_eq!(cleanup(&state).await["reason"], "removed");
    assert!(
        state
            .store
            .schedule_occurrence(KEY)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_turn_starting_after_preview_keeps_the_agent_even_on_the_same_binding() {
    let (_root, state, seed, mut chat) = scheduled().await;
    let proof = cleanup(&state).await;
    assert!(proof["revision"].is_string());
    let preview = preview_stop_with_workspace_disposition(
        &state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let mut body = apply_body(&preview);
    body["cleanup"] = proof["revision"].clone();
    chat.commit(
        &state,
        vec![chat.lifecycle(
            "start",
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
        )],
    )
    .await;
    assert_eq!(cleanup(&state).await["reason"], "working");
    let err = call_dispatch_stop(&state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_dispatch_stop_conflict");
    assert_eq!(runtime_close_count(&state, &seed.agent_id).await, 0);
}

#[tokio::test]
async fn an_unanswered_question_is_idle_but_answering_it_changes_the_revision() {
    use dure_app::{AgentPendingRequestKindV1, AgentTimelineLifecycleStateV1};
    let (_root, state, seed, mut chat) = scheduled().await;
    chat.commit(
        &state,
        vec![
            chat.lifecycle("start", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.ask("question", AgentPendingRequestKindV1::Question),
        ],
    )
    .await;
    let proof = cleanup(&state).await;
    assert!(proof["revision"].is_string());
    let preview = preview_stop_with_workspace_disposition(
        &state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let mut body = apply_body(&preview);
    body["cleanup"] = proof["revision"].clone();
    chat.commit(
        &state,
        vec![
            chat.answer("question"),
            chat.lifecycle("end", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let err = call_dispatch_stop(&state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_dispatch_stop_conflict");
    assert_eq!(runtime_close_count(&state, &seed.agent_id).await, 0);
}

#[tokio::test]
async fn a_later_message_counts_even_when_it_is_no_longer_queued() {
    let (_root, state, seed, mut chat) = scheduled().await;
    let mut initial = chat.message(
        "first",
        dure_app::AgentTimelineMessageRoleV1::User,
        "Review",
    );
    if let dure_app::AgentTimelineMutationV1::Append { item } = &mut initial {
        item.client_message_id = Some(
            dure_app::structured_prompt_identity(&seed.spawn_operation_id)
                .unwrap()
                .1,
        );
    }
    chat.commit(&state, vec![initial]).await;
    assert!(cleanup(&state).await["revision"].is_string());
    chat.commit(
        &state,
        vec![chat.message(
            "later",
            dure_app::AgentTimelineMessageRoleV1::User,
            "Review",
        )],
    )
    .await;
    assert_eq!(cleanup(&state).await["reason"], "input");
}

#[tokio::test]
async fn a_manager_keeps_its_children() {
    let (_root, state, seed, _) = scheduled().await;
    known_agent(&state, "worker", "worker-project").await;
    agent_manager_tests::choose(&state, &["worker"], json!({"agentId":seed.agent_id}))
        .await
        .unwrap();
    assert_eq!(cleanup(&state).await["reason"], "manager");
}

#[tokio::test]
async fn the_same_checkout_check_protects_untracked_files_and_unmerged_commits() {
    let (_root, state, seed, _) = scheduled().await;
    fs::write(seed.checkout.join("notes"), "new").unwrap();
    assert_eq!(cleanup(&state).await["reason"], "worktree");
    run_git(&seed.checkout, &["add", "notes"]);
    assert_eq!(cleanup(&state).await["reason"], "worktree");
    run_git(&seed.checkout, &["commit", "-m", "Only here"]);
    assert_eq!(cleanup(&state).await["reason"], "worktree");
}
