//! A backend start restores a Chat whose process ended only if work waits for
//! it (#3248).
use super::*;
use dure_app::{AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalWriter};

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
                dure_app::AgentTimelineItemBodyV1::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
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

    // Its conversation says once that it ended, however often a backend starts.
    for _ in 0..2 {
        assert!(!backend_start_restores(&state, &binding, &runtime).await);
        assert_eq!(session_exits(&state, &binding).await, 1);
    }
    assert_eq!(
        newest_session_row(&state, &binding).await,
        Some((
            dure_app::AgentTimelineLifecycleStateV1::SessionExited,
            Some(json!({ "reason": "ended_while_backend_was_down" }).to_string())
        ))
    );

    // A message still starts it on the same conversation.
    let loops = spawn_conversation_loops(&state);
    queue_input(&state, &binding, "continue the work").await;
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the message never reached the ended Chat");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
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
