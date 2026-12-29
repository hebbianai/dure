use super::*;

/// A start as a person's request makes it, launching also in a folder its
/// provider doesn't trust.
#[cfg(test)]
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

pub fn request() -> DelegateOnceRequestV1 {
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

#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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

pub fn receipt(value: &Value) -> DelegateOnceReceiptV1 {
    serde_json::from_value(value["receipt"].clone()).unwrap()
}

pub(crate) fn orchestration_backend_request(
    state: &ServiceState,
    request_id: &str,
    method: &str,
    body: Value,
) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: request_id.into(),
        operation: "orchestration.invoke".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities: vec!["orchestration.invoke".into()],
        },
        body: json!({
            "apiVersion": "dure.orchestration/v1",
            "method": method,
            "body": body,
        }),
        connection: None,
        input_origin: None,
    }
}

pub(crate) async fn invoke_fixture_orchestration(
    state: &ServiceState,
    request_id: &str,
    method: &str,
    body: Value,
) -> Value {
    dispatch(
        state,
        &orchestration_backend_request(state, request_id, method, body),
    )
    .await
    .unwrap_or_else(|error| panic!("orchestration method {method} failed: {error:?}"))
}

pub(crate) async fn bind_fixture_worker_context(
    state: &ServiceState,
    active: &DelegateOnceReceiptV1,
) -> Value {
    let target = json!({
        "authority": { "workspaceId": "workspace-1" },
        "runId": active.run_id,
        "taskId": active.task_id,
        "dispatchId": active.dispatch_id,
        "generation": active.generation,
    });
    invoke_fixture_orchestration(
        state,
        "orchestration-context-worker",
        "dispatch.context",
        json!({
            "schemaVersion": 1,
            "target": target,
            "session": active.session,
            "integrationReceipt": {
                "installRootRef": "install-root-fixture",
                "version": "fixture-v1",
                "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "channel": "test",
                "capabilities": [
                    "event_cursor_v1",
                    "idempotent_delivery_receipt_v1",
                    "interaction_message_v1",
                    "interaction_decision_v1",
                    "mcp_stdio_v1"
                ]
            },
            "idempotencyKey": "bind-worker-context-1",
            "resolvedAtMs": 1_100
        }),
    )
    .await
}

pub fn existing_session_run_body() -> Value {
    json!({
        "schemaVersion": 1,
        "workflowKindRef": "workflow.existing-session-reporting",
        "task": {
            "summary": "Report the current managed session",
            "instructions": "Publish durable Markdown updates and decisions through the orchestration service."
        },
        "session": {
            "sessionId": "coordinator-session",
            "workspaceId": "coordinator-workspace",
            "providerId": "codex",
            "runnerPrincipal": "coordinator-runner",
            "runnerInstance": "coordinator-instance",
            "channelEpoch": "1",
            "hostInstanceId": "coordinator-host",
            "terminalEpoch": "coordinator-terminal"
        },
        "integrationReceipt": {
            "installRootRef": "install-codex-fixture",
            "version": "fixture-v1",
            "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "channel": "test",
            "capabilities": [
                "event_cursor_v1",
                "idempotent_delivery_receipt_v1",
                "interaction_message_v1",
                "interaction_decision_v1",
                "mcp_stdio_v1"
            ]
        },
        "runtimeRef": "runtime.hmux",
        "targetReference": "orchestration.current-session",
        "idempotencyKey": "run-create-existing-session-1",
        "createdAtMs": 1_050
    })
}
