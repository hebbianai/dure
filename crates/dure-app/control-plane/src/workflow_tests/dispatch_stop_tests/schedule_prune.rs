use super::*;
use crate::workflow_tests::child_result_delivery_tests::ChatConversation;

const KEY: &str = "dispatch-spawn-request";

async fn scheduled() -> (TempDir, ServiceState, DispatchStopSeed, ChatConversation) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let seed = seed_dispatch_stop(&state, &root, SpawnWorkspaceOwnership::DureOwned).await;
    install_runtime(&mut state, seed.provider_id.clone(), None);
    register_run(&state, &seed, false).await;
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

async fn register_run(state: &ServiceState, seed: &DispatchStopSeed, manual: bool) {
    let request: SchedulePutRequestV1 = serde_json::from_value(json!({
        "schemaVersion":1,"scheduleId":"daily","expectedRevision":0,
        "idempotencyKey":"create","name":"Daily","enabled":true,
        "expression":"* * * * *","timezone":"UTC",
        "runTemplate":{"projectId":"dispatch-project","providerId":"codex","prompt":"Review"}
    }))
    .unwrap();
    state.store.put_schedule(&request, 0).await.unwrap();
    if manual {
        state
            .store
            .run_schedule_once(&request.schedule_id, 1, KEY, 60000)
            .await
            .unwrap();
    } else {
        state
            .store
            .claim_schedule_occurrence(&request.schedule_id, 1, 60000, KEY, 60000)
            .await
            .unwrap()
            .unwrap();
    }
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

async fn terminal() -> (TempDir, ServiceState, DispatchStopSeed, PathBuf, Value) {
    let (root, state, _, _) = fixture(Vec::new()).await;
    let seed = seed_native_dispatch_stop(&state, &root).await;
    register_run(&state, &seed, false).await;
    let path = state
        .hmux_identity
        .discovery_root
        .join("current-session.json");
    let host = runtime_native_rehost_tests::ready_hmux_session_json(
        seed.current_session.as_ref().unwrap(),
        "dispatch-conversation-current",
        None,
        Some(1),
    );
    fs::write(&path, host.to_string()).unwrap();
    (root, state, seed, path, host)
}

#[tokio::test]
async fn a_manual_start_has_a_name_but_no_revision() {
    let (root, state, _, _) = fixture(Vec::new()).await;
    let seed = seed_native_dispatch_stop(&state, &root).await;
    register_run(&state, &seed, true).await;
    let fact = cleanup(&state).await;
    assert_eq!(fact["name"], "dispatch-agent");
    assert_eq!(fact["reason"], "manual");
    assert!(fact.get("revision").is_none());
}

#[tokio::test]
async fn an_idle_terminal_is_bound_to_the_exact_host_revision() {
    let (_root, state, seed, path, mut host) = terminal().await;
    let proof = cleanup(&state).await;
    assert!(proof["revision"].is_string(), "{proof}");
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
    assert!(
        schedule_runtime::cleanup::confirm(
            &state,
            &seed.spawn_operation_id,
            proof["revision"].as_str().unwrap()
        )
        .await
        .is_some()
    );
    host["agentRuntimeState"]["revision"] = json!("2");
    fs::write(&path, host.to_string()).unwrap();
    assert_ne!(cleanup(&state).await["revision"], proof["revision"]);
    let err = call_dispatch_stop(&state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_dispatch_stop_conflict");
    assert_eq!(runtime_close_count(&state, &seed.agent_id).await, 0);
}

#[tokio::test]
async fn a_working_or_unreadable_terminal_stays() {
    let (_root, state, _, path, mut host) = terminal().await;
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(&path, host.to_string()).unwrap();
    assert_eq!(cleanup(&state).await["reason"], "working");
    fs::write(&path, "{}").unwrap();
    assert_eq!(cleanup(&state).await["reason"], "unreadable");
}

#[tokio::test]
async fn terminal_agents_keep_the_worktree_and_manager_protections() {
    let (_root, state, seed, _, _) = terminal().await;
    fs::write(seed.checkout.join("local"), "mine").unwrap();
    assert_eq!(cleanup(&state).await["reason"], "worktree");
    known_agent(&state, "worker", "worker-project").await;
    agent_manager_tests::choose(&state, &["worker"], json!({"agentId":seed.agent_id}))
        .await
        .unwrap();
    assert_eq!(cleanup(&state).await["reason"], "manager");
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
