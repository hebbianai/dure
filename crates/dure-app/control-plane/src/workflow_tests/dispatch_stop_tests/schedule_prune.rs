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
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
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

pub(in crate::workflow_tests) async fn cleanup(state: &ServiceState) -> Value {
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
    let mut host = crate::service_fixture::rehost::ready_hmux_session_json(
        seed.current_session.as_ref().unwrap(),
        "dispatch-conversation-current",
        None,
        Some(1),
    );
    host["agentRuntimeState"]["last_turn_by_person"] = json!(false);
    fs::write(&path, host.to_string()).unwrap();
    (root, state, seed, path, host)
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_working_or_unreadable_terminal_stays() {
    let (_root, state, _, path, mut host) = terminal().await;
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(&path, host.to_string()).unwrap();
    assert_eq!(cleanup(&state).await["reason"], "working");
    fs::write(&path, "{}").unwrap();
    assert_eq!(cleanup(&state).await["reason"], "unreadable");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_manager_keeps_its_children() {
    let (_root, state, seed, _) = scheduled().await;
    known_agent(&state, "worker", "worker-project").await;
    agent_manager_tests::choose(&state, &["worker"], json!({"agentId":seed.agent_id}))
        .await
        .unwrap();
    assert_eq!(cleanup(&state).await["reason"], "manager");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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

async fn guarded_stop(state: &ServiceState, seed: &DispatchStopSeed) -> Value {
    let proof = cleanup(state).await;
    assert!(proof["revision"].is_string(), "{proof}");
    let preview = preview_stop_with_workspace_disposition(
        state,
        "plan",
        &seed.spawn_operation_id,
        "preserve",
    )
    .await
    .unwrap();
    let mut body = apply_body(&preview);
    body["cleanup"] = proof["revision"].clone();
    body
}

async fn prune(state: &ServiceState, seed: &DispatchStopSeed) {
    let body = guarded_stop(state, seed).await;
    let result = call_dispatch_stop(state, "confirm", "dispatch.stop.apply", body)
        .await
        .unwrap();
    assert_eq!(result["receipt"]["state"]["status"], "workspace_preserved");
    assert_eq!(cleanup(state).await["reason"], "removed");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn recording_the_host_conversation_in_preview_does_not_change_the_terminal() {
    let (_root, state, seed, _, _) = terminal_with_conversation(None).await;
    retire_native_runtime(&state, seed.current_session.as_ref().unwrap());
    prune(&state, &seed).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_whose_last_turn_came_from_a_person_stays() {
    let (_root, state, _, path, mut host) = terminal().await;
    host["agentRuntimeState"]["turn_completed_count"] = json!("1");
    host["agentRuntimeState"]["last_turn_by_person"] = json!(true);
    fs::write(path, host.to_string()).unwrap();
    assert_eq!(cleanup(&state).await["reason"], "input");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_deleted_schedule_still_owns_its_retained_timed_runs() {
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
            120_000,
        )
        .await
        .unwrap();
    prune(&state, &seed).await;
    assert!(seed.checkout.is_dir());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_renamed_agent_stays_even_when_seen_under_its_new_name() {
    let (_root, state, seed, _) = scheduled().await;
    let renamed = dure_app::AgentNameInputV1::new("Keep this agent").unwrap();
    state
        .store
        .rename_agent(
            &seed.agent_id,
            Some(&renamed),
            dure_app::AgentNamedByV1::Person,
            false,
        )
        .await
        .unwrap();
    let fact = cleanup(&state).await;
    assert_eq!(fact["name"], "Keep this agent");
    assert_eq!(fact["reason"], "renamed");
    assert!(fact.get("revision").is_none());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_open_goal_stays_even_while_paused() {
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
                    idempotency_key: format!("prune-goal-{revision}"),
                    objective: "Finish the review".into(),
                    status,
                    detail: None,
                },
                AgentGoalWriter::Person,
                120,
            )
            .await
            .unwrap();
        let fact = cleanup(&state).await;
        if status == AgentGoalStatusV1::Complete {
            assert!(fact["revision"].is_string(), "{fact}");
        } else {
            assert_eq!(fact["reason"], "goal");
        }
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_with_an_inbox_message_stays_even_after_reading_it() {
    let (_root, state, seed, _, _) = terminal().await;
    let run = create_native_run(&state, &seed, "enroll", "enroll")
        .await
        .unwrap();
    let context = &run["receipt"]["context"];
    let body = guarded_stop(&state, &seed).await;
    invoke_orchestration(&state, "message", "interaction.message.open.exact-session", json!({
        "schemaVersion":1, "session":seed.current_session, "expectedEndpointRef":context["endpointFence"]["endpointRef"],
        "idempotencyKey":"message", "interactionId":"message", "title":"Please review",
        "descriptionMarkdown":"One more change", "openedAtMs":1100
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
    inbox_digest_tests::worker_read(&state, context, "read", &json!(0), 128, None).await;
    assert_eq!(
        state
            .store
            .unread_agent_messages(&seed.agent_id)
            .await
            .unwrap(),
        0
    );
    assert_eq!(cleanup(&state).await["reason"], "input");
    refused_stop(&state, &seed, body).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_runs_open_decision_keeps_its_terminal() {
    let (_root, state, seed, _, _) = terminal().await;
    let run = create_native_run(&state, &seed, "enroll", "enroll")
        .await
        .unwrap();
    let context = &run["receipt"]["context"];
    invoke_orchestration(&state, "ask", "interaction.open", json!({
        "schemaVersion":1, "idempotencyKey":"ask", "writeCapability":context["interactionCapability"],
        "expectedDispatchRevision":context["dispatchRevision"], "openedAtMs":1200,
        "interaction":{"kind":"decision", "common":{
            "id":"choose", "target":context["target"], "author":context["participant"],
            "audience":{"grants":[context["coordinatorGrant"].clone()]},
            "title":"Choose a scope", "descriptionMarkdown":"Select one."
        }, "response":{"kind":"select","minSelections":1,"maxSelections":1,
            "options":[{"id":"local","label":"Local"},{"id":"remote","label":"Remote"}]},
            "replyCapability":context["coordinatorReplyCapability"]}
    })).await;
    let row = read(&state, &["schedule.cleanup_v1".into()]).await;
    assert_eq!(row["run"]["blockedBy"], "choose", "{row}");
    assert_eq!(row["cleanup"]["reason"], "decision");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_with_provider_background_work_stays() {
    let (_root, mut state, _, chat) = scheduled().await;
    child_result_delivery_tests::run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(true)),
    );
    assert_eq!(cleanup(&state).await["reason"], "working");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_hung_provider_cannot_extend_the_observation_deadline() {
    let (_root, mut state, _, chat) = scheduled().await;
    child_result_delivery_tests::run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::Hangs,
    );
    let row = tokio::time::timeout(
        Duration::from_secs(10),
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

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_sleeping_chat_needs_a_completed_turn_and_can_lose_its_checkout_before_prune() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnStarted};
    for finished in [false, true] {
        let (_root, mut state, seed, mut chat) = scheduled().await;
        make_fixture_mutation_authority(&mut state);
        if finished {
            chat.commit(
                &state,
                vec![
                    chat.lifecycle("start", TurnStarted),
                    chat.lifecycle("end", TurnCompleted),
                ],
            )
            .await;
        }
        put_to_rest(&state, &seed.agent_id, "sleep").await;
        assert!(
            schedule_runtime::lifecycle::remove_checkout_if_disposable(
                &state,
                &state
                    .store
                    .agent_spawn_receipt(&seed.spawn_operation_id)
                    .await
                    .unwrap()
                    .unwrap(),
                seed.checkout.clone(),
            )
            .await
        );
        assert!(!seed.checkout.exists());
        assert_eq!(
            run_git(&seed.repository, &["rev-parse", "agent/dispatch-stop"]),
            run_git(&seed.repository, &["rev-parse", "main"])
        );
        let row = read(&state, &["schedule.cleanup_v1".into()]).await;
        assert_eq!(row["runtime"]["errorCode"], "schedule_runtime_sleeping");
        if finished {
            prune(&state, &seed).await;
            assert!(!seed.checkout.exists());
        } else {
            assert_eq!(row["cleanup"]["reason"], "asleep");
        }
    }
}

pub(in crate::workflow_tests) async fn register_chat(
    root: &TempDir,
    state: &ServiceState,
    agent: &AgentIdV1,
) {
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let seed = seed_dispatch_stop_with_runtime(
        state,
        root,
        SpawnWorkspaceOwnership::AdoptedProjectRoot,
        SpawnRuntime::ExistingChat(Box::new(binding)),
        SpawnOutcome::Succeeded,
    )
    .await;
    register_run(state, &seed, false).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_with_its_own_recurring_prompt_stays() {
    let (root, state, agent, _) =
        schedule_runtime_tests::conversation::claude_chat_with_its_own_cron_job().await;
    register_chat(&root, &state, &agent).await;
    assert_eq!(cleanup(&state).await["reason"], "working");
    fs::rename(
        root.path().join("accounts/claude-test/projects"),
        root.path().join("unavailable"),
    )
    .unwrap();
    assert_eq!(cleanup(&state).await["reason"], "unreadable");
}

async fn personal_run(terminal_run: bool) -> (TempDir, ServiceState, DispatchStopSeed) {
    if terminal_run {
        let (root, state, seed, _, _) = terminal().await;
        return (root, state, seed);
    }
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnStarted};
    let (root, mut state, seed, mut chat) = scheduled().await;
    make_fixture_mutation_authority(&mut state);
    chat.commit(
        &state,
        vec![
            chat.lifecycle("start", TurnStarted),
            chat.lifecycle("end", TurnCompleted),
        ],
    )
    .await;
    put_to_rest(&state, &seed.agent_id, "sleep").await;
    (root, state, seed)
}

async fn refused_stop(state: &ServiceState, seed: &DispatchStopSeed, body: Value) {
    let err = call_dispatch_stop(state, "refuse", "dispatch.stop.apply", body)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_dispatch_stop_conflict");
    assert_eq!(runtime_close_count(state, &seed.agent_id).await, 0);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_somebody_keeps_awake_stays_until_that_is_lifted() {
    for terminal_run in [false, true] {
        let (_root, state, seed) = personal_run(terminal_run).await;
        let body = guarded_stop(&state, &seed).await;
        let keep = async |keep| state.store.keep_agent_awake(&seed.agent_id, keep).await;
        keep(true).await.unwrap();
        assert_eq!(cleanup(&state).await["reason"], "awake");
        refused_stop(&state, &seed, body).await;
        keep(false).await.unwrap();
        assert!(cleanup(&state).await["revision"].is_string());
    }
}

async fn personal_question(terminal_run: bool) {
    use crate::phone_hub::notices::{self, Notices};
    let (root, mut state, seed) = personal_run(terminal_run).await;
    state.phone_hub.notices = Notices::new(root.path(), true);
    state.request_slots = Arc::new(tokio::sync::Semaphore::new(crate::MAX_ACTIVE_REQUESTS));
    let body = guarded_stop(&state, &seed).await;
    assert!(
        crate::phone_hub::personal_ops::existing(&state)
            .await
            .unwrap()
            .is_none()
    );
    let asking = kept_notice_tests::asking(seed.agent_id.as_str(), "Merge or wait?");
    let answer = notices::dispatch(&state, notices::NOTIFY, &asking)
        .await
        .unwrap();
    let question = &answer["kept"];
    assert!(question["seq"].is_u64(), "{answer}");
    let fact = cleanup(&state).await;
    assert_eq!(fact["reason"], "decision", "{fact}");
    assert!(fact.get("revision").is_none());
    refused_stop(&state, &seed, body).await;
    let choose = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post", "conversation": question["conversation"], "body": "", "clientId": "choose",
            "answers": { "seq": question["seq"], "value": { "kind": "select", "optionIds": ["2"] } },
        },
    });
    let posted = kept_notice_tests::personal(&state, "team.personal_command", choose)
        .await
        .unwrap();
    let messages = kept_notice_tests::timeline(&state, &question["conversation"]).await;
    let asked = messages
        .iter()
        .find(|it| it["seq"] == question["seq"])
        .unwrap();
    assert_eq!(asked["ask"]["state"], "answered");
    if terminal_run {
        let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
        let delivery = opened
            .message_deliveries(
                serde_json::from_value(question["conversation"].clone()).unwrap(),
                vec![posted["reply"]["seq"].as_u64().unwrap()],
            )
            .await
            .unwrap();
        assert_eq!(delivery.len(), 1);
        assert_eq!(cleanup(&state).await["reason"], "input");
    } else {
        prune(&state, &seed).await;
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_sleeping_chat_keeps_its_personal_question_until_answered() {
    personal_question(false).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_keeps_its_personal_question_and_the_answer_as_input() {
    personal_question(true).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_unreadable_personal_workspace_protects_chat_and_terminal_even_after_preview() {
    for terminal_run in [false, true] {
        let (_root, state, seed) = personal_run(terminal_run).await;
        let body = guarded_stop(&state, &seed).await;
        state.phone_hub.shutdown().await;
        assert_eq!(cleanup(&state).await["reason"], "unreadable");
        refused_stop(&state, &seed, body).await;
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_asleep_at_the_usage_limit_can_be_pruned_without_a_completed_turn() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnFailed, TurnStarted};
    let (_root, mut state, seed, mut chat) = scheduled().await;
    make_fixture_mutation_authority(&mut state);
    chat.commit(
        &state,
        vec![
            chat.lifecycle("start", TurnStarted),
            chat.lifecycle("failed", TurnFailed),
        ],
    )
    .await;
    record_limit(&state).await;
    put_to_rest(&state, &seed.agent_id, "sleep").await;
    prune(&state, &seed).await;
}

pub(in crate::workflow_tests) async fn record_limit(state: &ServiceState) {
    use dure_app::{ScheduleBlockReasonV1, ScheduleProgressV1};
    let (run, _) = state.store.schedule_occurrence(KEY).await.unwrap().unwrap();
    state
        .store
        .record_schedule_progress(
            &run,
            ScheduleProgressV1::Blocked {
                reason: ScheduleBlockReasonV1::UsageLimit,
                turn: 1,
            },
        )
        .await
        .unwrap();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_second_finished_terminal_turn_counts_as_input_even_when_dure_typed_it() {
    let (_root, state, seed, path, mut host) = terminal().await;
    let body = guarded_stop(&state, &seed).await;
    host["agentRuntimeState"]["turn_completed_count"] = json!("2");
    fs::write(path, host.to_string()).unwrap();
    assert_eq!(cleanup(&state).await["reason"], "input");
    refused_stop(&state, &seed, body).await;
}

async fn first_note(state: &ServiceState, seed: &DispatchStopSeed) -> dure_team::id::ResourceId {
    use crate::phone_hub::personal_ops;
    use dure_team::host::Settlement;
    let (opened, home) = personal_ops::opened(state, None).await.unwrap();
    let agent = dure_team::id::AgentRef::new(seed.agent_id.as_str()).unwrap();
    let client =
        team_personal_tests::client(&format!("start-{}", seed.spawn_operation_id.as_str()));
    let kept = opened
        .keep_start_note(
            &home,
            agent,
            "Reviewer".into(),
            "Review".into(),
            vec![],
            client.clone(),
        )
        .await
        .unwrap();
    let crate::team::Decided::Done((conversation, _)) = kept else {
        panic!("{kept:?}")
    };
    opened
        .finish_start_note(&home, client, Settlement::Taken)
        .await
        .unwrap();
    conversation
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_launch_prompt_alone_does_not_protect_a_terminal() {
    let (_root, state, seed, _, _) = terminal().await;
    first_note(&state, &seed).await;
    retire_native_runtime(&state, seed.current_session.as_ref().unwrap());
    prune(&state, &seed).await;
}

async fn terminal_followup(taken: bool) {
    use crate::phone_hub::personal_ops;
    use dure_team::{conversation::DeliveryState, host::Settlement};
    let (_root, state, seed, path, mut host) = terminal().await;
    let conversation = first_note(&state, &seed).await;
    if taken {
        host["agentRuntimeState"]["attention"] = json!("error");
        host["agentRuntimeState"]["attention_id"] = json!("limit");
        host["agentRuntimeState"]["turn_failure"] = json!("usage_limit");
        fs::write(path, host.to_string()).unwrap();
    }
    let body = guarded_stop(&state, &seed).await;
    let post = team_personal_tests::post(&conversation, "Review", "later");
    let reply = team_personal_tests::command(&state, None, &post)
        .await
        .unwrap();
    let seq = reply["reply"]["seq"].as_u64().unwrap();
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let mut deliveries = opened
        .message_deliveries(conversation, vec![seq])
        .await
        .unwrap();
    let delivery = deliveries.pop().unwrap();
    assert_eq!(delivery.state, DeliveryState::Pending);
    if taken {
        let plan = crate::team::Planned::of(vec![], vec![(delivery.id.clone(), Settlement::Taken)]);
        opened.keep(&home, plan).await.unwrap();
        assert_eq!(
            opened.delivery(&delivery.id).await.unwrap().state,
            DeliveryState::Taken
        );
    }
    assert_eq!(cleanup(&state).await["reason"], "input");
    refused_stop(&state, &seed, body).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_that_took_a_work_message_at_its_limit_stays() {
    terminal_followup(true).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_with_a_work_message_still_waiting_stays() {
    terminal_followup(false).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_provider_hanging_after_preview_cannot_hold_up_manager_choices() {
    let (_root, mut state, seed, chat) = scheduled().await;
    known_agent(&state, "worker", "worker-project").await;
    let body = guarded_stop(&state, &seed).await;
    child_result_delivery_tests::run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::Hangs,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        refused_stop(&state, &seed, body).await;
        agent_manager_tests::choose(&state, &["worker"], json!({"agentId":seed.agent_id}))
            .await
            .unwrap();
    })
    .await
    .expect("a failed confirmation must release the manager lock");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_work_channel_message_counts_only_for_the_addressed_terminal() {
    use team_personal_tests::{add, command, notes, post};
    let (_root, state, seed, _, _) = terminal().await;
    let channel = notes(&state).await;
    let principal = add(&state, seed.agent_id.as_str(), &channel).await;
    command(&state, None, &post(&channel, "News", "news"))
        .await
        .unwrap();
    let body = guarded_stop(&state, &seed).await;
    let mut mention = post(&channel, "Review please", "request");
    let dure_team::host::Command::Post { mentions, .. } = &mut mention else {
        unreachable!()
    };
    mentions.push(principal.clone());
    command(&state, None, &mention).await.unwrap();
    assert_eq!(cleanup(&state).await["reason"], "input");
    let leave = dure_team::host::Command::UnseatAgent {
        conversation: channel,
        agent: principal,
    };
    command(&state, None, &leave).await.unwrap();
    assert_eq!(cleanup(&state).await["reason"], "input");
    refused_stop(&state, &seed, body).await;
}
