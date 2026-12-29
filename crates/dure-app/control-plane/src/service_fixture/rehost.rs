//! Native runtime transitions, the evidence a host leaves and the requests
//! that resume a session or move it to a replacement host.

use super::*;
use dure_app::{AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1};

pub(crate) mod recorded;

// Keep the dispatcher future out of long scenarios' retained async state.
pub(crate) fn dispatch_on_heap<'a>(
    state: &'a ServiceState,
    request: &'a BackendRequest,
) -> impl std::future::Future<Output = Result<Value, BackendDispatchError>> + 'a {
    Box::pin(dispatch(state, request))
}

// The same for a change: six of them in one scenario held 700 KB of its 2 MiB stack.
pub(crate) fn apply_on_heap<'a>(
    state: &'a ServiceState,
    attempt_id: &'a str,
    body: agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
) -> impl std::future::Future<
    Output = Result<
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyReceiptV1,
        BackendDispatchError,
    >,
> + 'a {
    Box::pin(agent_runtime_transition_apply::apply(
        state, attempt_id, body,
    ))
}

pub(crate) fn runtime_transition_target_authority(
    agent_id: &AgentIdV1,
    session: &WorkflowSessionGenerationV1,
    binding_generation: i64,
    credential_reference_id: &str,
    updated_at_ms: i64,
) -> AgentCheckpointBindingAuthorityV1 {
    AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: session.session_id.clone(),
            provider_conversation_id: None,
            credential_reference_id: Some(credential_reference_id.into()),
            binding_generation,
            bound_at_ms: updated_at_ms,
        },
        runtime_workspace_id: session.workspace_id.clone(),
        runner_principal: session.runner_principal.clone(),
        runner_instance: session.runner_instance.clone(),
        channel_epoch: session.channel_epoch.clone(),
        host_instance_id: session.host_instance_id.clone(),
        terminal_epoch: session.terminal_epoch.clone(),
        updated_at_ms,
    }
}

pub(crate) fn write_hmux_rehost_evidence(
    root: &TempDir,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
    operation_id: &str,
) {
    let discovery_root = root.path().join("discovery");
    fs::write(
        discovery_root.join("current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": target.session_id,
            "workspace_id": target.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": target.provider_id,
            "runner_principal": target.runner_principal,
            "runner_instance": target.runner_instance,
            "channel_epoch": target.channel_epoch,
            "host_instance_id": target.host_instance_id,
            "terminal_epoch": target.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        discovery_root.join("rehost-resolution.json"),
        serde_json::to_vec(&json!({
            "schema": "hmux-managed-rehost-resolution-v1",
            "schemaVersion": 1,
            "state": "resolved",
            "operationIds": [operation_id],
            "sourceGeneration": source,
            "currentGeneration": target,
            "providerId": target.provider_id,
            "permissionMode": "default",
        }))
        .unwrap(),
    )
    .unwrap();
}

pub(crate) fn ready_hmux_session_json(
    session: &WorkflowSessionGenerationV1,
    conversation_id: &str,
    created_unix_ms: Option<u64>,
    idle_revision: Option<u64>,
) -> Value {
    let agent_runtime_state = idle_revision.map(|revision| {
        json!({
            "terminal_epoch": session.terminal_epoch,
            "revision": revision.to_string(),
            "observed_through_output_seq": "9",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "source": "provider_event",
            "turn_completed_count": "1",
        })
    });
    json!({
        "schema_version": 1,
        "session_id": session.session_id,
        "workspace_id": session.workspace_id,
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": session.provider_id,
        "runner_principal": session.runner_principal,
        "runner_instance": session.runner_instance,
        "channel_epoch": session.channel_epoch,
        "host_instance_id": session.host_instance_id,
        "terminal_epoch": session.terminal_epoch,
        "output_seq": if idle_revision.is_some() { "9" } else { "0" },
        "created_unix_ms": created_unix_ms.map(|ms| ms.to_string()),
        "health": "healthy",
        "agentRuntimeState": agent_runtime_state,
        "providerConversationIdentity": {
            "session_id": session.session_id,
            "workspace_id": session.workspace_id,
            "runner_principal": session.runner_principal,
            "runner_instance": session.runner_instance,
            "channel_epoch": session.channel_epoch,
            "host_instance_id": session.host_instance_id,
            "terminal_epoch": session.terminal_epoch,
            "provider_id": session.provider_id,
            "conversation_id": conversation_id,
        },
    })
}

pub(crate) fn write_ready_hmux_session_with_created_ms(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    conversation_id: &str,
    created_unix_ms: Option<u64>,
) {
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&ready_hmux_session_json(
            session,
            conversation_id,
            created_unix_ms,
            None,
        ))
        .unwrap(),
    )
    .unwrap();
}

pub(crate) fn write_ready_hmux_session(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    conversation_id: &str,
) {
    write_ready_hmux_session_with_created_ms(state, session, conversation_id, None);
}

#[derive(Clone, Copy)]
pub(crate) struct NativeTransitionFixture<'a> {
    pub(crate) operation: &'a str,
    pub(crate) target_workspace_id: &'a str,
    pub(crate) target_credential_reference_id: &'a str,
    pub(crate) binding_generation: i64,
    pub(crate) requested_at_ms: i64,
    pub(crate) resumed_conversation: Option<&'a str>,
}

pub(crate) async fn start_native_runtime_transition(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
    fixture: NativeTransitionFixture<'_>,
) -> (
    AgentRuntimeTransitionRecordV1,
    AgentCheckpointBindingAuthorityV1,
    WorkflowSessionGenerationV1,
) {
    let NativeTransitionFixture {
        operation,
        target_workspace_id,
        target_credential_reference_id,
        binding_generation,
        requested_at_ms,
        resumed_conversation,
    } = fixture;
    let operation_id = OperationIdV1::new(operation).unwrap();
    let launch_identity = dure_app::agent_runtime_native_launch_identity_v1(&operation_id);
    let target_session = WorkflowSessionGenerationV1 {
        session_id: launch_identity.session_id,
        workspace_id: target_workspace_id.into(),
        provider_id: source.provider_id.clone(),
        runner_principal: "transition-runner".into(),
        runner_instance: format!("transition-instance-{binding_generation}"),
        channel_epoch: binding_generation.to_string(),
        host_instance_id: format!("transition-host-{binding_generation}"),
        terminal_epoch: format!("transition-terminal-{binding_generation}"),
    };
    let mut target_authority = runtime_transition_target_authority(
        &source.agent_id,
        &target_session,
        binding_generation,
        target_credential_reference_id,
        requested_at_ms + 2,
    );
    target_authority.binding.provider_conversation_id = resumed_conversation.map(str::to_owned);
    let target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: target_credential_reference_id.into(),
        credential_generation: Some(format!("{target_credential_reference_id}-generation")),
    };
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: format!("{operation}-key"),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
                resumed_conversation.map(str::to_owned),
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: requested_at_ms + 1,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&target_authority)
        .await
        .unwrap();
    let started = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: Some(launch_identity.launch_idempotency_key),
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target_authority.clone(),
                }),
            },
            advanced_at_ms: requested_at_ms + 2,
        })
        .await
        .unwrap();
    (started, target_authority, target_session)
}

pub(crate) async fn commit_native_runtime_transition(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
    fixture: NativeTransitionFixture<'_>,
) -> (
    AgentRuntimeSelectionV1,
    AgentCheckpointBindingAuthorityV1,
    WorkflowSessionGenerationV1,
) {
    let (started, target_authority, target_session) =
        start_native_runtime_transition(state, source, source_authority, fixture).await;
    let committed = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: started.intent.operation_id.clone(),
            expected_journal_revision: started.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::Committed,
            advanced_at_ms: fixture.requested_at_ms + 3,
        })
        .await
        .unwrap();
    (
        committed
            .intent
            .target_selection_at(committed.updated_at_ms)
            .unwrap(),
        target_authority,
        target_session,
    )
}

pub(crate) fn native_rehost_request(state: &ServiceState, body: Value) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "runtime-native-rehost-request-1".into(),
        operation: "agent_runtime.native_rehost.reconcile".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            // The behavioral RED must reach the unsupported operation on the
            // pre-fix control plane. Capability advertisement is asserted by
            // the build-identity contract once the operation exists.
            required_capabilities: Vec::new(),
        },
        body,
        connection: None,
        input_origin: None,
    }
}

pub(crate) fn native_resume_request(state: &ServiceState, body: Value) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "runtime-native-resume-request-1".into(),
        operation: "agent_runtime.native_resume.publish".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities: Vec::new(),
        },
        body,
        connection: None,
        input_origin: None,
    }
}

pub(crate) fn generation_json(
    session_id: &str,
    runner_principal: &str,
    runner_instance: &str,
    channel_epoch: &str,
    host_instance_id: &str,
    terminal_epoch: &str,
) -> Value {
    json!({
        "sessionId": session_id,
        "workspaceId": "coordinator-workspace",
        "runnerPrincipal": runner_principal,
        "runnerInstance": runner_instance,
        "channelEpoch": channel_epoch,
        "hostInstanceId": host_instance_id,
        "terminalEpoch": terminal_epoch,
    })
}

fn rejected_state_body(agent_id: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": format!("native-rehost-{agent_id}"),
        "providerId": "codex",
        "targetCredential": { "kind": "provider_default" },
        "source": generation_json(
            "source-session",
            "source-runner",
            "source-instance",
            "1",
            "source-host",
            "source-terminal",
        ),
        "target": generation_json(
            "target-session",
            "target-runner",
            "target-instance",
            "2",
            "target-host",
            "target-terminal",
        ),
    })
}

pub(crate) async fn initialize_structured_agent(
    state: &ServiceState,
    agent_id: &str,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    let agent_id = AgentIdV1::new(agent_id).unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Rejected native rehost state".into(),
            created_at_ms: 1,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let identity_suffix = agent_id.as_str().to_string();
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new(format!(
            "interaction-{}",
            agent_id.as_str()
        ))
        .unwrap(),
        agent_id,
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some(format!("conversation-{identity_suffix}")),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: format!("runtime-{identity_suffix}"),
            provider_epoch: format!("provider-{identity_suffix}"),
        },
        timeline_epoch: AgentTimelineEpochV1::new(format!("timeline-{identity_suffix}")).unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    };
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    (selection, binding)
}

pub(crate) async fn stop_native_runtime(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    operation: &str,
) -> (AgentRuntimeSelectionV1, OperationIdV1) {
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    let close_operation = OperationIdV1::new(operation).unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: close_operation.clone(),
            idempotency_key: operation.into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            stopped_transition: None,
            requested_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    (source, close_operation)
}

pub(crate) async fn assert_rehost_state_rejected(state: &ServiceState, agent_id: &str) {
    let error = dispatch(
        state,
        &native_rehost_request(state, rejected_state_body(agent_id)),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_native_rehost_conflict");
}
