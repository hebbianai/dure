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

/// The request line for `operation` that requires `capabilities`.
pub(crate) fn test_request(
    state: &ServiceState,
    operation: &str,
    capabilities: &[&str],
    body: Value,
) -> Value {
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
/// nothing for a line it can't read.
pub(crate) async fn exchange_over_test_connection(
    state: Arc<ServiceState>,
    request: &Value,
) -> Vec<u8> {
    let (mut client, server) = crate::fixture_stream::pair().await;
    let handled = tokio::spawn(handle_connection(state, server.into()));
    let mut source = serde_json::to_vec(request).unwrap();
    source.push(b'\n');
    client.write_all(&source).await.unwrap();
    // A named pipe has no half to close, and a backend that has answered may
    // have closed all of it by now.
    #[cfg(unix)]
    client.shutdown().await.unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).await.unwrap();
    handled.await.unwrap().unwrap();
    response
}
