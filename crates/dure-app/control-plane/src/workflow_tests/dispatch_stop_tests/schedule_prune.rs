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
    terminal_with_conversation(Some("dispatch-conversation-current")).await
}

async fn terminal_with_conversation(
    conversation: Option<&str>,
) -> (TempDir, ServiceState, DispatchStopSeed, PathBuf, Value) {
    let (root, state, _, _) = fixture(Vec::new()).await;
    let seed = seed_native_dispatch_stop_with_outcome(
        &state,
        &root,
        SpawnOutcome::Succeeded,
        conversation,
    )
    .await;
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
async fn learning_the_terminal_conversation_during_preview_preserves_the_revision() {
    let (_root, state, seed, path, mut host) = terminal_with_conversation(None).await;
    retire_native_runtime(&state, seed.current_session.as_ref().unwrap());
    host["lifecycle"] = json!("exited");
    host["health"] = json!("exited");
    fs::write(path, host.to_string()).unwrap();
    let proof = cleanup(&state).await;
    let preview = preview_stop_with_workspace_disposition(
        &state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&seed.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some("dispatch-conversation-current")
    );
    assert_eq!(cleanup(&state).await, proof);
    let mut body = apply_body(&preview);
    body["cleanup"] = proof["revision"].clone();
    let result = call_dispatch_stop(&state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap();
    assert_eq!(result["receipt"]["state"]["status"], "workspace_preserved");
}

#[tokio::test]
async fn a_persons_terminal_turn_protects_the_agent() {
    let (_root, state, _, path, mut host) = terminal().await;
    host["agentRuntimeState"]["last_turn_by_person"] = json!(true);
    fs::write(path, host.to_string()).unwrap();
    assert_eq!(cleanup(&state).await["reason"], "input");
}

#[tokio::test]
async fn a_renamed_agent_stays_under_its_new_name() {
    let (_root, state, seed, _) = scheduled().await;
    let name = dure_app::AgentNameInputV1::new("Keep this one").unwrap();
    state
        .store
        .rename_agent(
            &seed.agent_id,
            Some(&name),
            dure_app::AgentNamedByV1::Person,
            false,
        )
        .await
        .unwrap();
    let row = cleanup(&state).await;
    assert_eq!(row["name"], "Keep this one");
    assert_eq!(row["reason"], "renamed");
}

#[tokio::test]
async fn an_open_goal_keeps_a_chat_agent_even_while_paused() {
    use dure_app::{AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalWriter};
    let (_root, state, seed, _) = scheduled().await;
    for (revision, status) in [
        (0, AgentGoalStatusV1::Active),
        (1, AgentGoalStatusV1::Paused),
        (2, AgentGoalStatusV1::Complete),
    ] {
        state
            .store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    schema_version: 1,
                    agent_id: seed.agent_id.clone(),
                    expected_revision: revision,
                    idempotency_key: format!("goal-{revision}"),
                    objective: "Review".into(),
                    status,
                    detail: None,
                },
                AgentGoalWriter::Person,
                20,
            )
            .await
            .unwrap();
        let proof = cleanup(&state).await;
        if revision < 2 {
            assert_eq!(proof["reason"], "goal");
        } else {
            assert!(proof["revision"].is_string());
        }
    }
}

#[tokio::test]
async fn a_terminal_with_an_unread_message_stays() {
    let (_root, state, seed, _, _) = terminal().await;
    let mut body = existing_session_run_body();
    body["session"] = json!(seed.current_session);
    let enrolled = invoke_orchestration(&state, "enroll", "run.create", body).await;
    let context = &enrolled["receipt"]["context"];
    invoke_orchestration(&state, "new-message", "interaction.message.open.exact-session", json!({
        "schemaVersion": 1, "session": seed.current_session, "expectedEndpointRef": context["endpointFence"]["endpointRef"],
        "idempotencyKey": "new-message", "interactionId": "new-message", "title":"Follow up",
        "descriptionMarkdown":"Keep this one", "openedAtMs": 1100
    })).await;
    assert_eq!(
        state
            .store
            .unread_agent_messages(&seed.agent_id)
            .await
            .unwrap(),
        1
    );
    assert_eq!(cleanup(&state).await["reason"], "input");
}

#[tokio::test]
async fn a_chat_with_its_own_scheduled_prompt_is_working() {
    let (root, state, agent, _) =
        schedule_runtime_tests::conversation::claude_chat_with_its_own_cron_job().await;
    let source = state
        .store
        .agent_runtime_selection(&agent)
        .await
        .unwrap()
        .unwrap();
    let seed = seed_dispatch_stop_with_runtime(
        &state,
        &root,
        SpawnWorkspaceOwnership::DureOwned,
        SpawnRuntime::Structured(
            source.provider_id,
            source.execution_profile,
            "conversation-cron",
        ),
        SpawnOutcome::Succeeded,
    )
    .await;
    register_run(&state, &seed, false).await;
    assert_eq!(cleanup(&state).await["reason"], "working");
}

#[tokio::test]
async fn background_work_and_an_unresponsive_provider_both_prevent_pruning() {
    use crate::workflow_tests::child_result_delivery_tests::run_chat_provider;
    let (_root, mut state, _, chat) = scheduled().await;
    run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(true)),
    );
    assert_eq!(cleanup(&state).await["reason"], "working");
    run_chat_provider(&mut state, &chat.binding, ProviderActivity::Hangs);
    let row = tokio::time::timeout(
        Duration::from_secs(12),
        read(&state, &["schedule.cleanup_v1".into()]),
    )
    .await
    .unwrap();
    assert_eq!(
        row["runtime"]["errorCode"],
        "schedule_runtime_observation_timeout"
    );
    assert!(row.get("cleanup").is_none());
}

async fn database(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_chat_moved_to_another_account_stays() {
    let (_root, state, seed, mut chat) = scheduled().await;
    let db = database(&state).await;
    let mut selection = state
        .store
        .agent_runtime_selection(&seed.agent_id)
        .await
        .unwrap()
        .unwrap();
    selection.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "other".into(),
        credential_generation: Some("other-generation".into()),
    };
    chat.binding.execution_profile = selection.execution_profile.clone();
    sqlx::query("UPDATE agent_runtime_selections SET selection_json=?1 WHERE agent_id=?2")
        .bind(json!(selection).to_string())
        .bind(seed.agent_id.as_str())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE agent_interaction_sessions SET execution_profile_json=?1 WHERE agent_id=?2",
    )
    .bind(json!(chat.binding.execution_profile).to_string())
    .bind(seed.agent_id.as_str())
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(cleanup(&state).await["reason"], "history");
}

#[tokio::test]
async fn an_unfinished_recovery_holds_the_turn() {
    let (_root, state, seed, chat) = scheduled().await;
    let failure = dure_app::AgentTimelineFailureV1 {
        item_id: dure_app::AgentTimelineItemIdV1::new("failure").unwrap(),
        created_at_ms: 100,
        reason: dure_app::AgentTurnFailureReasonV1::UsageLimit,
        user_input: Some("Review".into()),
        held_until_ms: None,
    };
    let record = json!({"schemaVersion":1,"attemptId":"retry","source":chat.binding,"sourceSelectionRevision":1,
        "failure":failure,"input":"Review","isGoalContinuation":false,"policyRevision":1,"createdAtMs":100});
    sqlx::query(
        "INSERT INTO agent_recoveries (attempt_id,agent_id,record_json) VALUES ('retry',?1,?2)",
    )
    .bind(seed.agent_id.as_str())
    .bind(record.to_string())
    .execute(&database(&state).await)
    .await
    .unwrap();
    assert!(
        crate::agent_recovery::holds_turn(&state, &seed.agent_id)
            .await
            .unwrap()
    );
    assert_eq!(cleanup(&state).await["reason"], "working");
}

async fn reporting_chat(state: &ServiceState) -> Value {
    let created =
        invoke_orchestration(state, "enroll", "run.create", existing_session_run_body()).await;
    let context = &created["receipt"]["context"];
    // Link this fixture's reporting Dispatch to the scheduled Chat launch.
    sqlx::query("UPDATE schedule_occurrences SET dispatch_id=?1 WHERE idempotency_key=?2")
        .bind(context["target"]["dispatchId"].as_str().unwrap())
        .bind(KEY)
        .execute(&database(state).await)
        .await
        .unwrap();
    context.clone()
}

#[tokio::test]
async fn a_run_waiting_for_a_decision_stays() {
    let (_root, state, _, _) = scheduled().await;
    let context = reporting_chat(&state).await;
    sqlx::query(
        "UPDATE workflow_interaction_authorities SET blocked_by='decision' WHERE dispatch_id=?1",
    )
    .bind(context["target"]["dispatchId"].as_str().unwrap())
    .execute(&database(&state).await)
    .await
    .unwrap();
    let row = read(&state, &["schedule.cleanup_v1".into()]).await;
    assert_eq!(row["run"]["blockedBy"], "decision");
    assert_eq!(row["cleanup"]["reason"], "decision");
}

#[tokio::test]
async fn a_finished_sleeping_chat_can_be_pruned_after_checkout_reclamation() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let provider = ProviderIdV1::new("codex").unwrap();
    let seed = seed_dispatch_stop_with_runtime(
        &state,
        &root,
        SpawnWorkspaceOwnership::DureOwned,
        SpawnRuntime::Structured(
            provider.clone(),
            AgentExecutionProfileV1::ProviderDefault,
            "dispatch-conversation",
        ),
        SpawnOutcome::Succeeded,
    )
    .await;
    register_run(&state, &seed, false).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(provider, Arc::new(RepairableReplacementRuntime {
        store: Arc::clone(&state.store), stop_count: Arc::new(AtomicUsize::new(0)),
        open_count: Arc::new(AtomicUsize::new(0)),
        first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        second_failure_kind: None, succeed_on_retry: true,
    })).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    let context = reporting_chat(&state).await;
    schedule_runtime_tests::complete_report(&state, &context, "done", "Done").await;
    agent_runtime_transition_apply::deferred::hibernate(
        &state,
        "rest",
        serde_json::from_value(
            json!({"schemaVersion":1,"agentId":seed.agent_id,"expectedSourceRevision":1}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert!(
        schedule_runtime::lifecycle::remove_checkout_if_disposable(
            &state,
            &seed.spawn_operation_id,
            seed.checkout.clone(),
            "agent/dispatch-stop".into()
        )
        .await
    );
    assert!(!seed.checkout.exists());
    let row = read(&state, &["schedule.cleanup_v1".into()]).await;
    assert_eq!(row["runtime"]["errorCode"], "schedule_runtime_sleeping");
    assert_eq!(row["run"]["completed"], true);
    let revision = row["cleanup"]["revision"].as_str().unwrap();
    stop_with_revision(&state, &seed, revision).await;
    assert_eq!(
        state
            .store
            .schedule_occurrence(KEY)
            .await
            .unwrap()
            .unwrap()
            .1
            .as_deref(),
        Some("Done")
    );
    assert!(!seed.checkout.exists());
}

async fn stop_with_revision(state: &ServiceState, seed: &DispatchStopSeed, revision: &str) {
    let preview = preview_stop_with_workspace_disposition(
        state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let mut body = apply_body(&preview);
    body["cleanup"] = json!(revision);
    let result = call_dispatch_stop(state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap();
    assert_eq!(result["receipt"]["state"]["status"], "workspace_preserved");
    assert_eq!(cleanup(state).await["reason"], "removed");
}

#[tokio::test]
async fn a_deleted_schedule_still_has_its_timed_launch() {
    let (_root, state, seed, _) = scheduled().await;
    state
        .store
        .delete_schedule(
            &dure_app::ScheduleDeleteRequestV1 {
                schema_version: 1,
                schedule_id: dure_app::ScheduleIdV1::new("daily").unwrap(),
                expected_revision: 1,
                idempotency_key: "delete".into(),
            },
            70000,
        )
        .await
        .unwrap();
    let proof = cleanup(&state).await;
    stop_with_revision(&state, &seed, proof["revision"].as_str().unwrap()).await;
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
