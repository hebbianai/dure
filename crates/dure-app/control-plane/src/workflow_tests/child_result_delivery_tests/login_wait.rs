//! A chat child whose runtime recovery could not reattach on its own login,
//! with input queued for it (#2662).
use super::*;

/// The child needs its parent's attention: the parent hears it once, as a
/// child that stopped on an error, and `agent_spawn.children` reads it so.
/// Nothing about the child is settled by it: its Run goes on, its input stays
/// queued, and once a runtime registers it reads as working on that input.
#[tokio::test]
async fn a_chat_child_waiting_on_its_login_needs_attention_and_settles_nothing() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.clone();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let mut deliveries = ChildResultDeliveries::new(&state);
    let binding = move_child_to_chat(&state, &agent).await;
    state
        .agent_conversations
        .deliver_input(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-queued").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("message-queued").unwrap(),
                input: "continue the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
    let state_of = async || {
        child_result_delivery::settlement(&state, &agent)
            .await
            .reading["state"]
            .clone()
    };
    let queued = async || {
        crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1)
            .await
            .unwrap()
            .unwrap()
            .queued_inputs
            .inputs
            .len()
    };
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());
    assert_eq!(state_of().await, "working");

    assert!(
        state
            .agent_conversation_runtimes
            .keep_login_failure(&binding, "claude_conversation_credential_unavailable")
    );
    state
        .agent_conversations
        .publish_recovery_change(&agent)
        .await
        .unwrap();
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    let marker = format!(
        "error:{}:login:{}",
        binding.interaction_session_id.as_str(),
        binding.runtime.runtime_generation
    );
    let id = child_result_delivery::interaction_id(&child.operation_id, &parent, &marker);
    assert_eq!(
        parent_message(&state, &context, &id).await["common"]["title"],
        "fix-12 stopped on an error"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    assert_eq!(state_of().await, "error");
    assert_eq!(queued().await, 1);

    // Signed in again, the next attach registers a runtime.
    state
        .agent_conversation_runtimes
        .register(binding.clone(), Arc::new(RecordingCommands::default()))
        .unwrap();
    assert_eq!(state_of().await, "working");
    assert_eq!(queued().await, 1);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}
