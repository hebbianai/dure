use super::child_result_delivery_tests::chat_coordinator;
use super::native_session_lookup_tests::seed_native_owner;
use super::*;

const OPERATION: &str = "agent_runtime.conversation.resolve.v1";

async fn resolve(state: &Arc<ServiceState>, provider: &str, conversation: &str) -> Value {
    let body = json!({
        "schemaVersion": 1,
        "providerId": provider,
        "providerConversationRef": conversation,
    });
    let found = request_over_test_connection(Arc::clone(state), OPERATION, OPERATION, body).await;
    assert_eq!(found["kind"], BACKEND_RESPONSE_KIND, "{found}");
    found["result"].clone()
}

fn answer(agents: Value) -> Value {
    json!({ "schemaVersion": 1, "agents": agents, "complete": true })
}

#[tokio::test]
async fn a_conversation_names_every_agent_that_has_it_now() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    assert!(control_plane_capabilities().contains(&OPERATION.to_string()));
    seed_native_owner(&state, "agent-a", "session-a", "workspace-a").await;
    let state = Arc::new(state);
    let a = json!({ "agentId": "agent-a", "ended": false });
    assert_eq!(
        resolve(&state, "claude", "conversation-1").await,
        answer(json!([a]))
    );
    // The conversation is exactly one provider's and exactly that ID.
    for (provider, conversation) in [("codex", "conversation-1"), ("claude", "conversation-10")] {
        assert_eq!(
            resolve(&state, provider, conversation).await,
            answer(json!([]))
        );
    }
    // Two were started on it: the caller is told of both, and picks neither.
    seed_native_owner(&state, "agent-b", "session-b", "workspace-b").await;
    assert_eq!(
        resolve(&state, "claude", "conversation-1").await,
        answer(json!([a, { "agentId": "agent-b", "ended": false }]))
    );
    // More than a caller can use are said to be more.
    for index in 0..8 {
        let name = format!("agent-c{index}");
        seed_native_owner(&state, &name, &format!("session-{name}"), &name).await;
    }
    let many = resolve(&state, "claude", "conversation-1").await;
    assert_eq!(many["agents"].as_array().unwrap().len(), 8);
    assert_eq!(many["complete"], false);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_stopped_agent_still_has_its_conversation_and_a_removed_one_does_not() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    let conversation = "coordinator-conversation";
    let agent_id = chat.binding.agent_id.clone();
    let state = Arc::new(state);
    let found = |ended: bool| answer(json!([{ "agentId": agent_id, "ended": ended }]));
    assert_eq!(resolve(&state, "codex", conversation).await, found(false));
    let close = chat.stop(&state).await;
    assert_eq!(resolve(&state, "codex", conversation).await, found(true));

    let intent = state
        .store
        .agent_runtime_close(&close)
        .await
        .unwrap()
        .unwrap()
        .intent;
    state
        .store
        .admit_agent_runtime_removal(
            &intent,
            &dure_app::AgentRuntimeRemovalPlanV1 {
                checkout: None,
                managed_roots: Vec::new(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        resolve(&state, "codex", conversation).await,
        answer(json!([]))
    );
}

#[tokio::test]
async fn a_request_that_is_not_exact_is_refused() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let state = Arc::new(state);
    for body in [
        json!({ "schemaVersion": 2, "providerId": "claude", "providerConversationRef": "c-1" }),
        json!({ "schemaVersion": 1, "providerId": "claude", "providerConversationRef": "" }),
        json!({ "schemaVersion": 1, "providerId": "claude" }),
        json!({ "schemaVersion": 1, "providerId": "claude", "providerConversationRef": "c-1", "all": true }),
    ] {
        let refused =
            request_over_test_connection(Arc::clone(&state), OPERATION, OPERATION, body).await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{refused}");
        assert_eq!(
            refused["error"]["code"],
            "agent_runtime_conversation_resolve_request_invalid"
        );
    }
}
