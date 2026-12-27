//! Which Agents run in listed Sessions, answered for all of them at once (#4264).
use super::*;

async fn ask(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, "session-agents", "", Value::Null);
    request.operation = operation.into();
    request.expected.required_capabilities.clear();
    request.body = body;
    dispatch(state, &request).await
}

async fn listed(state: &ServiceState, sessions: Value) -> Result<Value, BackendDispatchError> {
    let body = json!({"schemaVersion": 1, "sessionIds": sessions});
    ask(state, "agent_runtime.native_session.list", body).await
}

/// One request says of every Session what the request about its Agent says.
#[tokio::test]
async fn every_listed_session_names_its_agent_as_its_runtime_does() {
    let (_root, _destination, state, _launcher) = setup_provider_running(
        Vec::new(),
        "claude",
        AgentInteractionProfileV1::NativeCli,
        None,
        CONVERSATION,
    )
    .await;
    let sessions = json!(["coordinator-session", "nobodys-session", "not a session"]);
    // An operation on the Agent can take minutes; the listing doesn't wait.
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let operation = state.agent_operations.acquire(&agent_id).await;
    let answer = listed(&state, sessions).await.unwrap();
    drop(operation);

    let body = json!({"schemaVersion": 1, "agentId": "coordinator-1"});
    let runtime = ask(&state, "agent_runtime.projection.inspect", body)
        .await
        .unwrap();
    let receipt = &runtime["receipt"];
    let authority = &receipt["authority"]["authority"];
    let agent = &answer["sessions"][0]["agents"][0];
    assert_eq!(agent["agentId"], "coordinator-1", "{answer}");
    assert_eq!(agent["workspaceId"], authority["runtimeWorkspaceId"]);
    assert_eq!(agent["executionProfile"], receipt["executionProfile"]);
    assert!(agent["executionProfile"].is_object());
    let account = &authority["binding"]["credentialReferenceId"];
    assert_eq!(&agent["credentialReferenceId"], account);
    let generation = agent["generation"].as_object().unwrap();
    assert_eq!(generation.len(), 5);
    for (field, value) in generation {
        assert!(value.is_string(), "{field}");
        assert_eq!(value, &authority[field], "{field}");
    }
    assert_eq!(
        answer["sessions"].as_array().unwrap()[1..],
        [json!({"sessionId": "nobodys-session", "agents": []})]
    );
}

#[tokio::test]
async fn a_listing_of_too_many_sessions_is_refused() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let error = listed(&state, json!(vec!["session-1"; 257])).await;
    assert_eq!(
        error.unwrap_err().code,
        "agent_runtime_native_session_resolve_request_invalid"
    );
}
