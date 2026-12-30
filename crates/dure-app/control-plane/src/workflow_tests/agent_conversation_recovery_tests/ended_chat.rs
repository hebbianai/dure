//! A backend start restores a Chat whose process ended only if work waits for
//! it (#3248).
use super::super::child_result_delivery_tests::ChatConversation;
use super::*;
use dure_app::{
    AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalWriter,
    AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
};

/// Starts the backend's runtime recovery, waits until it is done with the
/// Agent and ends it. True when it started the provider again.
async fn backend_start_restores(
    state: &Arc<ServiceState>,
    binding: &AgentInteractionBindingV1,
    runtime: &RelaunchingRuntime,
) -> bool {
    let before = runtime.relaunch_attempts.load(Ordering::SeqCst);
    let relaunched = || runtime.relaunch_attempts.load(Ordering::SeqCst) > before;
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(state)));
    eventually(async || relaunched() || newest_session_row(state, binding).await.is_some())
        .await
        .expect("the backend start never decided about the Chat");
    // Later scans leave it as the first one did.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    drop(state.agent_operations.acquire(&binding.agent_id).await);
    recovery.abort();
    relaunched()
}

/// A Chat whose provider ended while no backend ran.
async fn ended_chat() -> (
    TempDir,
    ServiceState,
    AgentInteractionBindingV1,
    Arc<RelaunchingRuntime>,
) {
    let (root, mut state, binding, _) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    let runtime = use_relaunching_runtime(&mut state, &binding, false);
    (root, state, binding, runtime)
}

/// Writes a turn to the Chat's conversation now, which ends as `end` says.
async fn turn_ends(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    end: AgentTimelineItemBodyV1,
) {
    let cursor = state
        .agent_conversations
        .service()
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap();
    let mut written = binding.clone();
    written.created_at_ms = crate::now_ms().unwrap();
    let mut conversation = ChatConversation {
        binding: written,
        sequence: cursor.committed_through_sequence,
    };
    let rows = vec![
        conversation.message("asked", AgentTimelineMessageRoleV1::User, "Fix it"),
        conversation.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
        conversation.row("ended", end),
    ];
    conversation.commit(state, rows).await;
}

async fn session_exits(state: &ServiceState, binding: &AgentInteractionBindingV1) -> usize {
    let page = crate::agent_conversation_outcome::read_tail(&state.store, binding, 128)
        .await
        .unwrap()
        .unwrap();
    page.rows
        .iter()
        .filter(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionExited,
                    ..
                }
            )
        })
        .count()
}

#[tokio::test]
async fn an_ended_chat_with_nothing_waiting_stays_ended_until_input_arrives() {
    let (_root, state, binding, runtime) = ended_chat().await;
    let state = Arc::new(state);
    turn_ends(
        &state,
        &binding,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCompleted,
            detail: None,
        },
    )
    .await;
    let settled = async || {
        crate::child_result_delivery::settlement(&state, &binding.agent_id)
            .await
            .outcome_id
            .expect("a finished turn is an outcome")
    };
    let heard = settled().await;

    // Its conversation says once that it ended, however often a backend starts.
    for _ in 0..2 {
        assert!(!backend_start_restores(&state, &binding, &runtime).await);
        assert_eq!(session_exits(&state, &binding).await, 1);
    }
    assert_eq!(
        newest_session_row(&state, &binding).await,
        Some((
            AgentTimelineLifecycleStateV1::SessionExited,
            Some(json!({ "reason": "ended_while_backend_was_down" }).to_string())
        ))
    );
    // Whoever started it already heard of its turn, and hears nothing more.
    assert_eq!(settled().await, heard);

    // A message still starts it on the same conversation.
    let loops = spawn_conversation_loops(&state);
    queue_input(&state, &binding, "continue the work").await;
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the message never reached the ended Chat");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(last_start(&state, &binding.agent_id).await.0, "message");
    for task in loops {
        task.abort();
    }
}

#[tokio::test]
async fn an_ended_chat_comes_back_for_a_queued_message() {
    let (_root, mut state, binding, runtime) = ended_chat().await;
    queue_input(&state, &binding, "continue the work").await;
    // The backend that took the message is gone, and what it asked for too.
    state.stable_runtime_requests = Default::default();

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

#[tokio::test]
async fn an_ended_chat_comes_back_for_the_turn_its_end_cut_off() {
    let (_root, state, binding, runtime) = ended_chat().await;
    state
        .store
        .record_agent_turn_intent(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-cut-off").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-cut-off")
                    .unwrap(),
                input: "do the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

/// The start that closed the cut turn may end before it told the agent.
#[tokio::test]
async fn an_ended_chat_comes_back_to_be_told_of_its_cut_off_turn() {
    let (_root, state, binding, runtime) = ended_chat().await;
    turn_ends(
        &state,
        &binding,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("runtime_replaced".into()),
        },
    )
    .await;

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

#[tokio::test]
async fn an_ended_chat_comes_back_for_its_active_goal() {
    let (_root, state, binding, runtime) = ended_chat().await;
    state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: binding.agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "goal-of-ended-chat".into(),
                objective: "Finish the release notes".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            crate::now_ms().unwrap(),
        )
        .await
        .unwrap();

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

/// Only the Chat's own process runs the prompts it scheduled (#2576).
#[tokio::test]
async fn an_ended_chat_comes_back_for_the_prompt_it_scheduled() {
    let (_root, mut state, agent, _) =
        super::super::schedule_runtime_tests::conversation::claude_chat_with_its_own_cron_job()
            .await;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent)
        .await
        .unwrap()
        .unwrap();
    let runtime = use_relaunching_runtime(&mut state, &binding, false);

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

#[tokio::test]
async fn a_chat_whose_end_is_not_proven_is_restored() {
    let (_root, state, binding, runtime) = ended_chat().await;
    runtime.end_unproven.store(true, Ordering::SeqCst);

    assert!(backend_start_restores(&Arc::new(state), &binding, &runtime).await);
}

#[tokio::test]
async fn an_ended_chat_whose_stop_fails_once_still_stays_ended() {
    let (_root, state, binding, runtime) = ended_chat().await;
    runtime.fail_next_stop.store(true, Ordering::SeqCst);

    assert!(!backend_start_restores(&Arc::new(state), &binding, &runtime).await);
    assert!(!runtime.fail_next_stop.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_stopped_held_chat_delivers_its_queued_message_once_after_resume() {
    let (root, mut state, binding, runtime) = ended_chat().await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        root.path().join("codex-fixture").to_str().unwrap(),
        true,
    ));
    let state = Arc::new(state);
    queue_input(&state, &binding, "deliver once after resume").await;

    crate::agent_runtime_close_apply::apply(
        &state,
        "stop-held-chat",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: dure_app::AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            agent_id: binding.agent_id.clone(),
        },
    )
    .await
    .unwrap();

    let loops = spawn_conversation_loops(&state);
    // Simulate a recovery ask against the stopped Chat: recovery inspects it,
    // leaves it stopped, and holds it with Retry::Resume instead of looping.
    crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
    eventually(async || {
        state
            .stable_runtime_requests
            .left_without_provider(&binding)
    })
    .await
    .expect("recovery did not hold the stopped Chat");
    crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
    assert!(
        !state.stable_runtime_requests.has_pending(&binding.agent_id),
        "a held stopped Chat must not re-schedule recovery asks"
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());

    // The person resumes the stopped Chat: the queued message is delivered once
    // without a second press.
    crate::agent_runtime_transition_apply::apply(
        &state,
        "resume-held-chat",
        crate::agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: binding.agent_id.clone(),
            expected_source_revision: Some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap();

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the queued message was not delivered after resume");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        vec!["deliver once after resume".to_owned()]
    );
    for task in loops {
        task.abort();
    }
}
