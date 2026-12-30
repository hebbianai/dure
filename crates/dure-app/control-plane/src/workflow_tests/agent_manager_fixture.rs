use super::*;

/// One request over the backend wire, as a client sends it.
async fn manager_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_manager.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

pub(super) async fn choose(
    state: &ServiceState,
    agent_ids: &[&str],
    choice: Value,
) -> Result<Value, BackendDispatchError> {
    manager_request(
        state,
        "agent_manager.choose",
        json!({ "schemaVersion": 1, "agentIds": agent_ids, "managerChoice": choice }),
    )
    .await
}
