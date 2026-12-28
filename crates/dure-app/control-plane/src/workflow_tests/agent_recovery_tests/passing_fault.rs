//! A Chat agent whose turn a passing fault cut off goes on by itself (#4529).
use super::super::native_passing_fault_tests::{answer_each, network_is_gone, new_network};
use super::*;
use crate::agent_recovery::{AgentRecoveryHoldV1, advance};

/// What a client is shown of the agent.
async fn shown(state: &ServiceState, agent_id: &AgentIdV1) -> &'static str {
    let runtimes = &state.agent_conversation_runtimes;
    crate::agent_conversation_activity::observe(&state.store, runtimes, agent_id)
        .await
        .unwrap()
        .unwrap()
        .attention
}

/// A Chat whose connection was just lost, with the attempt that waits.
async fn cut_off() -> (
    TempDir,
    Arc<ServiceState>,
    Arc<RecoveryRuntime>,
    AgentIdV1,
    Value,
) {
    let (root, state, runtime, agent_id) = recovery_fixture(false).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let input = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("cut-turn").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("cut-input").unwrap(),
        input: "Publish the draft".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .store
        .record_agent_turn_intent(&input, None)
        .await
        .unwrap();
    let row = |id: &str, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(id).unwrap(),
            turn_id: Some(input.turn_id.clone()),
            client_message_id: Some(input.client_message_id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: now_ms().unwrap(),
        },
    };
    let cause = dure_app::AgentTurnFailureCauseV1 {
        error: Some("server_error".into()),
        status: None,
        required_runtime_version: None,
    };
    AgentConversationService::new(Arc::clone(&state.store))
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id,
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime,
                sequence: 2,
            },
            source_fingerprint: "cut-off".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![
                row("cut-cause", cause.into_body("provider.claude")),
                row(
                    "cut-words",
                    dure_app::AgentTimelineItemBodyV1::Error {
                        code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
                        message: "Connection error.".into(),
                    },
                ),
                row(
                    "cut-failure",
                    dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                        detail: Some("provider_error".into()),
                    },
                ),
            ],
        })
        .await
        .unwrap();
    // No error, also before recovery took it up.
    assert_eq!(shown(&state, &agent_id).await, "none");
    let hold = advance(&state, &agent_id).await.unwrap();
    assert!(
        matches!(hold, AgentRecoveryHoldV1::WaitsUntil(_)),
        "{hold:?}"
    );
    assert_eq!(shown(&state, &agent_id).await, "none");
    let fault = fault(&state).await;
    (root, state, runtime, agent_id, fault)
}

/// The one fault the backend lists as repaired by itself.
async fn fault(state: &ServiceState) -> Value {
    let body = json!({ "schemaVersion": 1 });
    let listed = crate::provider_recovery_api::invoke(state, "agent_recovery.waits", &body)
        .await
        .unwrap();
    listed["faults"][0].clone()
}

/// It waits, asks whether the provider answers, and only then tells the agent
/// to go on, once. The turn's own message is not sent again.
#[tokio::test]
async fn a_cut_off_chat_goes_on_once_its_provider_answers() {
    let (_root, state, runtime, agent_id, listed) = cut_off().await;
    assert_eq!(listed["cause"], "connection_lost");
    assert_eq!(listed["unreached"], false);

    network_is_gone();
    let attempt_id = listed["attemptId"].as_str().unwrap();
    let settle = async |go_on| {
        let now_ms = now_ms().unwrap();
        crate::agent_recovery::passing_fault::settle(&state, &agent_id, attempt_id, go_on, now_ms)
            .await
            .unwrap()
    };
    assert!(settle(true).await);
    let hold = advance(&state, &agent_id).await.unwrap();
    assert!(
        matches!(hold, AgentRecoveryHoldV1::WaitsUntil(_)),
        "{hold:?}"
    );
    assert_eq!(fault(&state).await["unreached"], true);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());

    tokio::spawn(answer_each(new_network().await));
    for _ in 0..2 {
        advance(&state, &agent_id).await.unwrap();
    }
    let sent = runtime.commands.inputs.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].input, dure_app::CONTINUE_AFTER_FAULT_V1);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0, "the same runtime");
    assert!(!settle(false).await, "it went on");
}

/// The person leaves it stopped: it shows its error, and nothing is sent.
#[tokio::test]
async fn a_cut_off_chat_left_stopped_shows_its_error() {
    let (_root, state, runtime, agent_id, listed) = cut_off().await;
    let attempt_id = listed["attemptId"].as_str().unwrap();
    let now_ms = now_ms().unwrap();
    assert!(
        crate::agent_recovery::passing_fault::settle(&state, &agent_id, attempt_id, false, now_ms)
            .await
            .unwrap()
    );
    advance(&state, &agent_id).await.unwrap();
    assert_eq!(shown(&state, &agent_id).await, "error");
    assert!(fault(&state).await.is_null());
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}
