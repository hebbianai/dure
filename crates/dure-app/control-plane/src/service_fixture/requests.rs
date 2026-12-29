use dure_backend_client::{APP_ANSWERS_CAPABILITY, AppCheckV1, MAX_APP_CHECK_BYTES};

use super::*;

/// A start as a person's request makes it, launching also in a folder its
/// provider doesn't trust.
pub(crate) async fn apply_agent_spawn(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: agent_spawn_apply::AgentSpawnApplyBody,
) -> Result<Value, BackendDispatchError> {
    let cause = dure_app::AgentStartCauseV1::Request;
    let attendance = start_attendance::Attendance::Recorded;
    apply_agent_spawn_in(
        state,
        authority,
        body,
        UntrustedFolder::Launch,
        cause,
        attendance,
    )
    .await
}

pub(crate) fn request() -> DelegateOnceRequestV1 {
    DelegateOnceRequestV1 {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        contribution_id: ContributionIdV2::new("dure.core.delegate-once").unwrap(),
        coordinator: WorkflowCoordinatorBindingV1 {
            agent_id: AgentIdV1::new("coordinator-1").unwrap(),
            session_id: "coordinator-session".into(),
            binding_generation: 1,
        },
        task: DelegateOnceTaskSpecV1 {
            summary: "Review the bounded change".into(),
            instructions: "Inspect the requested change and return findings.".into(),
        },
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        target_reference: "backend-profile:local".into(),
        idempotency_key: "workflow-control-plane-1".into(),
        created_at_ms: 1_000,
    }
}

pub(crate) async fn request_over_test_connection(
    state: Arc<ServiceState>,
    operation: &str,
    capability: &str,
    body: Value,
) -> Value {
    let request = test_request(&state, operation, &[capability], body);
    serde_json::from_slice(&exchange_over_test_connection(state, &request).await).unwrap()
}

/// The request line for `operation` that requires `capabilities`, as the app
/// sends one that is kept for the person.
pub(crate) fn test_request(
    state: &ServiceState,
    operation: &str,
    capabilities: &[&str],
    body: Value,
) -> Value {
    let mut capabilities = capabilities.to_vec();
    if dure_backend_client::kept_for_the_person(operation).is_some() {
        capabilities.push(dure_backend_client::APP_ANSWERS_CAPABILITY);
    }
    json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": format!("wire-{}", operation.replace('.', "-")),
        "operation": operation,
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": capabilities
        },
        "body": body
    })
}

/// What the backend answers `request` with on a connection of its own:
/// nothing for a line it can't read. Asked for the app, it answers as the app.
pub(crate) async fn exchange_over_test_connection(
    state: Arc<ServiceState>,
    request: &Value,
) -> Vec<u8> {
    let (mut client, server) = crate::fixture_stream::pair().await;
    let handled = tokio::spawn(handle_connection(state, server.into()));
    let mut source = serde_json::to_vec(request).unwrap();
    source.push(b'\n');
    client.write_all(&source).await.unwrap();
    let mut response = Vec::new();
    let required = request["expected"]["requiredCapabilities"].as_array();
    if required.is_some_and(|names| names.contains(&json!(APP_ANSWERS_CAPABILITY))) {
        first_line(&mut client, &mut response, MAX_APP_CHECK_BYTES)
            .await
            .unwrap();
        let id = request["requestId"].as_str().unwrap();
        if let Some(asked) = AppCheckV1::asked_about(id, &response) {
            let answer = asked.answer().line().unwrap();
            client.write_all(&answer).await.unwrap();
            response.clear();
        }
    } else {
        // A named pipe has no half to close, and a backend that has answered may
        // have closed all of it by now.
        #[cfg(unix)]
        client.shutdown().await.unwrap();
    }
    client.read_to_end(&mut response).await.unwrap();
    handled.await.unwrap().unwrap();
    response
}
