//! A chat child whose runtime recovery could not reattach on its own login,
//! with input queued for it (#2662).
use super::*;

/// Queues `input` for the child, as a message to it is while no turn runs.
async fn queue(state: &ServiceState, binding: &AgentInteractionBindingV1, id: &str, input: &str) {
    state
        .agent_conversations
        .deliver_input(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
                client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
                input: input.into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
}

/// The child needs its parent's attention: the parent hears it once, that
/// sending more won't run, and `agent_spawn.children` reads it as an error.
/// Nothing about the child is settled by it: no limit stop is recorded, its
/// Run goes on, and its input stays queued. Once a runtime registers, the
/// queued input runs and the parent hears the turn it finishes. A login that
/// fails again on the same runtime is a new wait, which the parent hears of
/// too.
#[tokio::test]
async fn a_chat_child_waiting_on_its_login_needs_attention_and_settles_nothing() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.clone();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let message = |marker: String| {
        let id = child_result_delivery::interaction_id(&child.operation_id, &parent, &marker);
        let state = &state;
        let context = &context;
        async move { parent_message(state, context, &id).await }
    };
    let mut deliveries = ChildResultDeliveries::new(&state);
    let binding = move_child_to_chat(&state, &agent).await;
    let session = binding.interaction_session_id.as_str().to_owned();
    queue(&state, &binding, "message-queued", "continue the work").await;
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
    let fails_on_login = async || {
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
    };
    let tick = async |deliveries: &mut ChildResultDeliveries| {
        for _ in 0..2 {
            child_result_delivery::tick(&state, deliveries)
                .await
                .unwrap();
        }
    };
    tick(&mut deliveries).await;
    assert!(prompt_deliverer.requests().is_empty());
    assert_eq!(state_of().await, "working");

    fails_on_login().await;
    tick(&mut deliveries).await;
    let waits = message(format!(
        "error:{session}:login:claude_conversation_credential_unavailable:message-queued"
    ))
    .await;
    assert_eq!(
        waits["common"]["title"],
        "fix-12 is waiting for its account to be signed in again"
    );
    let body = waits["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("Sending it more won't run: what you send waits behind that prompt."),
        "{body}"
    );
    assert!(!body.contains("dure send"), "{body}");
    assert!(!body.contains("limit"), "{body}");
    assert_eq!(prompt_deliverer.requests().len(), 1);
    assert_eq!(state_of().await, "error");
    assert_eq!(queued().await, 1);
    let now = crate::now_ms().unwrap();
    assert!(
        crate::limit_stop::limit_stop(&state, &agent, None, now)
            .await
            .unwrap()
            .is_none(),
        "no limit stopped it"
    );
    // Told once.
    tick(&mut deliveries).await;
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-login-wait").await;

    // Signed in again, the next attach registers a runtime, which takes the
    // queued input, and the turn it runs is the parent's to hear.
    let commands = Arc::new(RecordingCommands::default());
    state
        .agent_conversation_runtimes
        .register(binding.clone(), commands.clone())
        .unwrap();
    assert_eq!(state_of().await, "working");
    assert_eq!(queued().await, 1);
    // The step the registration wakes starts it.
    crate::agent_conversation::continuation::advance(&state, &agent, None)
        .await
        .unwrap();
    assert_eq!(commands.inputs(), ["continue the work"]);
    assert_eq!(queued().await, 0);
    let mut chat = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Done."),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    tick(&mut deliveries).await;
    assert_eq!(
        message(format!("turn_completed:{session}:completed-1")).await["common"]["title"],
        "fix-12 finished a turn"
    );
    assert_eq!(prompt_deliverer.requests().len(), 2);
    parent_reads_inbox(&state, &context, "read-turn").await;

    // Its provider ends on the same runtime, and the login fails again with
    // the next message queued: a new wait, which the parent hears of.
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    queue(&state, &binding, "message-again", "and the next one").await;
    fails_on_login().await;
    tick(&mut deliveries).await;
    assert_eq!(
        message(format!(
            "error:{session}:login:claude_conversation_credential_unavailable:message-again"
        ))
        .await["common"]["title"],
        "fix-12 is waiting for its account to be signed in again"
    );
    assert_eq!(prompt_deliverer.requests().len(), 3);
    assert_eq!(state_of().await, "error");
}
