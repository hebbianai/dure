use super::*;

mod limit_stop_tests;
mod publication_observation_tests;
mod recorded_rehost_fixture;
mod resume_publication_failure_tests;
mod target_registration_fold_tests;

use crate::agent_change_feed::AgentChangeEvent;
use recorded_rehost_fixture::{
    ManagedReplacementEdge, record_completion, record_managed_replacement_completion,
};
use tokio::time::Duration;

// Keep the dispatcher future out of long scenarios' retained async state.
fn dispatch_on_heap<'a>(
    state: &'a ServiceState,
    request: &'a BackendRequest,
) -> impl std::future::Future<Output = Result<Value, BackendDispatchError>> + 'a {
    Box::pin(super::dispatch(state, request))
}

fn runtime_transition_target_authority(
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

fn write_hmux_rehost_evidence(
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

fn ready_hmux_session_json(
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

fn write_ready_hmux_session_with_created_ms(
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

fn write_ready_hmux_session(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    conversation_id: &str,
) {
    write_ready_hmux_session_with_created_ms(state, session, conversation_id, None);
}

#[derive(Clone, Copy)]
struct NativeTransitionFixture<'a> {
    operation: &'a str,
    target_workspace_id: &'a str,
    target_credential_reference_id: &'a str,
    binding_generation: i64,
    requested_at_ms: i64,
    resumed_conversation: Option<&'a str>,
}

async fn start_native_runtime_transition(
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

async fn commit_native_runtime_transition(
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

fn native_rehost_request(state: &ServiceState, body: Value) -> BackendRequest {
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

fn native_resume_request(state: &ServiceState, body: Value) -> BackendRequest {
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

fn generation_json(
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

async fn initialize_structured_agent(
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

async fn stop_native_runtime(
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

async fn assert_rehost_state_rejected(state: &ServiceState, agent_id: &str) {
    let error = dispatch(
        state,
        &native_rehost_request(state, rejected_state_body(agent_id)),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_native_rehost_conflict");
}

#[tokio::test]
async fn native_rehost_rejects_unmanaged_structured_transitioning_and_closed_states() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert_rehost_state_rejected(&state, "coordinator-1").await;

    initialize_structured_agent(&state, "structured-rehost-agent").await;
    assert_rehost_state_rejected(&state, "structured-rehost-agent").await;

    let (transitioning, transitioning_binding) =
        initialize_structured_agent(&state, "transitioning-rehost-agent").await;
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("other-runtime-transition").unwrap(),
            idempotency_key: "other-runtime-transition-key".into(),
            source: transitioning,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: transitioning_binding,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-transitioning-rehost-agent",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "other-account".into(),
                credential_generation: Some("other-generation".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_rehost_state_rejected(&state, "transitioning-rehost-agent").await;

    let (closed, closed_binding) = initialize_structured_agent(&state, "closed-rehost-agent").await;
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("other-runtime-close").unwrap(),
            idempotency_key: "other-runtime-close-key".into(),
            source: closed,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: closed_binding,
            },
            stopped_transition: None,
            requested_at_ms: 20,
        })
        .await
        .unwrap();
    assert_rehost_state_rejected(&state, "closed-rehost-agent").await;
}

#[tokio::test]
async fn native_resume_publishes_a_ready_target_without_retiring_repair_authority() {
    let agent_id = AgentIdV1::new("native-resume-repair-agent").unwrap();
    let (_root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source_selection = AgentRuntimeSelectionV1 {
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
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let failed_binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new(
            "interaction-native-resume-repair",
        )
        .unwrap(),
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-1".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-native-resume-repair".into(),
            provider_epoch: "provider-native-resume-repair".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-native-resume-repair").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 20,
        updated_at_ms: 20,
    };
    state
        .store
        .create_agent_interaction(&failed_binding)
        .await
        .unwrap();
    let failed_operation = OperationIdV1::new("failed-native-resume-transition").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: failed_operation.clone(),
            idempotency_key: "failed-native-resume-transition-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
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
            operation_id: failed_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: failed_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "structured_runtime_launch_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                            binding: failed_binding.clone(),
                        },
                    ))),
                },
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    write_ready_hmux_session(
        &state,
        &WorkflowSessionGenerationV1 {
            session_id: "native-resume-target".into(),
            workspace_id: "coordinator-workspace".into(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: "resume-runner".into(),
            runner_instance: "resume-instance".into(),
            channel_epoch: "2".into(),
            host_instance_id: "resume-host".into(),
            terminal_epoch: "resume-terminal".into(),
        },
        "conversation-1",
    );
    let response = dispatch(
        &state,
        &native_resume_request(
            &state,
            json!({
                "schemaVersion": 1,
                "agentId": agent_id,
                "operationId": "managed-resume-create-1",
                "providerId": "codex",
                "targetCredential": { "kind": "provider_default" },
                "providerConversationRef": "conversation-1",
                "permissionMode": "default",
                "launchIdempotencyKey": "managed-resume-create-1",
                "target": generation_json(
                    "native-resume-target",
                    "resume-runner",
                    "resume-instance",
                    "2",
                    "resume-host",
                    "resume-terminal",
                ),
            }),
        ),
    )
    .await
    .unwrap();

    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "native-resume-target",
    );
    assert_eq!(
        response["receipt"]["providerConversationRef"],
        "conversation-1"
    );
    let selected = state
        .store
        .agent_runtime_selection(&AgentIdV1::new("native-resume-repair-agent").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.revision, 2);
    assert_eq!(
        selected.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    let superseded = state
        .store
        .agent_runtime_transition(&failed_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(
        superseded.replacement_authority,
        Some(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: failed_binding,
            },
        )),
    );
}

#[tokio::test]
async fn native_resume_reopens_a_terminally_stopped_native_runtime() {
    let agent_id = AgentIdV1::new("native-resume-closed-agent").unwrap();
    let (_root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-closed".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let (_, close_operation) =
        stop_native_runtime(&state, &agent_id, "native-resume-closed-stop").await;

    write_ready_hmux_session(
        &state,
        &WorkflowSessionGenerationV1 {
            session_id: "native-resume-after-close".into(),
            workspace_id: "coordinator-workspace".into(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: "resume-runner".into(),
            runner_instance: "resume-instance".into(),
            channel_epoch: "2".into(),
            host_instance_id: "resume-host".into(),
            terminal_epoch: "resume-terminal".into(),
        },
        "conversation-closed",
    );

    let response = dispatch(
        &state,
        &native_resume_request(
            &state,
            json!({
                "schemaVersion": 1,
                "agentId": agent_id,
                "operationId": "native-resume-after-close",
                "providerId": "codex",
                "targetCredential": { "kind": "provider_default" },
                "providerConversationRef": "conversation-closed",
                "permissionMode": "default",
                "launchIdempotencyKey": "native-resume-after-close",
                "target": generation_json(
                    "native-resume-after-close",
                    "resume-runner",
                    "resume-instance",
                    "2",
                    "resume-host",
                    "resume-terminal",
                ),
            }),
        ),
    )
    .await
    .unwrap();

    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "native-resume-after-close",
    );
    assert!(
        state
            .store
            .effective_agent_runtime_close(&AgentIdV1::new("native-resume-closed-agent").unwrap())
            .await
            .unwrap()
            .is_none(),
    );
    let historical_close = state
        .store
        .agent_runtime_close(&close_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(historical_close.state, AgentRuntimeCloseStateV1::Stopped);
}

#[tokio::test]
async fn credential_transition_restarts_a_stopped_native_source_and_outlives_its_resumes() {
    let agent_id = AgentIdV1::new("native-transition-closed-agent").unwrap();
    let (root, state, launcher, _, _) = fixture_with_source_launch_authority(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-transition-closed".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let (_, close_operation) =
        stop_native_runtime(&state, &agent_id, "native-transition-closed-stop").await;
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let profile_directory = accounts.join("codex-account-b");
    fs::create_dir(&profile_directory).unwrap();
    fs::set_permissions(&profile_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let credential = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "codex-account-b".into(),
            },
        )
        .await
        .unwrap();
    let (transition_operation, _) = agent_runtime_transition_apply::runtime_transition_identity(
        "native-transition-after-close",
    )
    .unwrap();
    let target_identity = dure_app::agent_runtime_native_launch_identity_v1(&transition_operation);
    write_ready_hmux_session(
        &state,
        &WorkflowSessionGenerationV1 {
            session_id: target_identity.session_id,
            workspace_id: "workspace-1".into(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: "worker-runner".into(),
            runner_instance: "worker-instance".into(),
            channel_epoch: "2".into(),
            host_instance_id: "worker-host".into(),
            terminal_epoch: "worker-terminal".into(),
        },
        "conversation-transition-closed",
    );

    agent_runtime_transition_apply::apply(
        &state,
        "native-transition-after-close",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: None,
            expected_operation_id: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-b".into(),
                credential_generation: Some(credential.credential_generation),
            }),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2,
    );
    assert_eq!(launcher.requests().len(), 1);
    // Each resume replaces the selection without a transition, and only the
    // last one keeps a receipt. The conversation's move outlives them.
    for (revision, resume) in [(3, "resume-after-move-1"), (4, "resume-after-move-2")] {
        let generation = WorkflowSessionGenerationV1 {
            session_id: resume.into(),
            workspace_id: "workspace-1".into(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: "resume-runner".into(),
            runner_instance: format!("{resume}-instance"),
            channel_epoch: revision.to_string(),
            host_instance_id: format!("{resume}-host"),
            terminal_epoch: format!("{resume}-terminal"),
        };
        write_ready_hmux_session(&state, &generation, "conversation-transition-closed");
        let mut target = generation_json(
            resume,
            &generation.runner_principal,
            &generation.runner_instance,
            &generation.channel_epoch,
            &generation.host_instance_id,
            &generation.terminal_epoch,
        );
        target["workspaceId"] = json!(generation.workspace_id);
        let response = dispatch(
            &state,
            &native_resume_request(
                &state,
                json!({
                    "schemaVersion": 1,
                    "agentId": agent_id,
                    "operationId": resume,
                    "providerId": "codex",
                    "targetCredential": {
                        "kind": "credential_reference", "referenceId": "account-b",
                    },
                    "providerConversationRef": "conversation-transition-closed",
                    "permissionMode": "default",
                    "launchIdempotencyKey": resume,
                    "target": target,
                }),
            ),
        )
        .await
        .unwrap();
        assert_eq!(response["receipt"]["selectionRevision"], revision);
    }
    for (provider, conversation, moved) in [
        ("codex", "conversation-transition-closed", true),
        ("codex", "another-conversation", false),
        ("claude", "conversation-transition-closed", false),
    ] {
        let mut request = native_resume_request(
            &state,
            json!({
                "schemaVersion": 1, "providerId": provider, "conversationId": conversation,
            }),
        );
        request.operation = "agent_runtime.conversation_account.inspect".into();
        assert_eq!(
            dispatch(&state, &request).await.unwrap(),
            json!({ "schemaVersion": 1, "moved": moved }),
            "{provider} {conversation}"
        );
    }
    assert!(
        state
            .store
            .effective_agent_runtime_close(&agent_id)
            .await
            .unwrap()
            .is_none(),
    );
    assert_eq!(
        state
            .store
            .agent_runtime_close(&close_operation)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeCloseStateV1::Stopped,
    );
}

#[tokio::test]
async fn native_runtime_transition_commit_atomically_moves_the_hidden_reporting_dispatch() {
    let agent_id = AgentIdV1::new("native-transition-dispatch-agent").unwrap();
    let (root, state, launcher, prompt_deliverer, _activity_observer) =
        fixture_with_source_launch_authority(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed],
            vec![ActivityOutcome::Observed("9")],
            HmuxPermissionMode::Default,
            "coordinator-terminal",
            SourceLaunchAuthorityFixture {
                agent_id: agent_id.clone(),
                agent_provider_id: ProviderIdV1::new("codex").unwrap(),
                ..SourceLaunchAuthorityFixture::default()
            },
        )
        .await;
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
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
        })
        .await
        .unwrap();
    let created = invoke_orchestration(
        &state,
        "native-transition-hidden-dispatch-create",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let target: InteractionTarget =
        serde_json::from_value(created["receipt"]["context"]["target"].clone()).unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source.provider_id,
    );
    let parent_agent = AgentIdV1::new("native-transition-parent-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: parent_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Parent-owned PTY".into(),
            created_at_ms: 11,
            updated_at_ms: 11,
        })
        .await
        .unwrap();
    let parent_session = WorkflowSessionGenerationV1 {
        session_id: "native-transition-parent-session".into(),
        workspace_id: source_session.workspace_id.clone(),
        provider_id: source_session.provider_id.clone(),
        runner_principal: "native-transition-parent-runner".into(),
        runner_instance: "native-transition-parent-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "native-transition-parent-host".into(),
        terminal_epoch: "native-transition-parent-terminal".into(),
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&runtime_transition_target_authority(
            &parent_agent,
            &parent_session,
            1,
            "parent-account",
            11,
        ))
        .await
        .unwrap();
    let mut parent_request = request();
    parent_request.coordinator.agent_id = agent_id.clone();
    parent_request.coordinator.session_id = source_session.session_id.clone();
    parent_request.idempotency_key = "native-transition-parent-pty".into();
    let parent_pty = receipt(&delegate_once(&state, parent_request).await.unwrap());
    let co_located_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        UPDATE workflow_dispatch_launches
        SET session_id = ?1,
            workspace_id = ?2,
            provider_id = ?3,
            runner_principal = ?4,
            runner_instance = ?5,
            channel_epoch = ?6,
            host_instance_id = ?7,
            terminal_epoch = ?8
        WHERE dispatch_id = ?9
        "#,
    )
    .bind(&source_session.session_id)
    .bind(&source_session.workspace_id)
    .bind(source_session.provider_id.as_str())
    .bind(&source_session.runner_principal)
    .bind(&source_session.runner_instance)
    .bind(&source_session.channel_epoch)
    .bind(&source_session.host_instance_id)
    .bind(&source_session.terminal_epoch)
    .bind(parent_pty.dispatch_id.as_str())
    .execute(&co_located_pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        UPDATE workflow_runs
        SET coordinator_agent_id = ?1,
            coordinator_session_id = ?2,
            coordinator_binding_generation = 1
        WHERE run_id = (
            SELECT task.run_id
            FROM workflow_dispatches AS dispatch
            JOIN workflow_tasks AS task ON task.task_id = dispatch.task_id
            WHERE dispatch.dispatch_id = ?3
        )
        "#,
    )
    .bind(parent_agent.as_str())
    .bind(&parent_session.session_id)
    .bind(parent_pty.dispatch_id.as_str())
    .execute(&co_located_pool)
    .await
    .unwrap();
    co_located_pool.close().await;

    let (started, target_authority, target_session) = start_native_runtime_transition(
        &state,
        &source,
        &source_authority,
        NativeTransitionFixture {
            operation: "native-transition-dispatch-1",
            target_workspace_id: "agent-workspace:native-transition-dispatch-agent",
            target_credential_reference_id: "account-b",
            binding_generation: 2,
            requested_at_ms: 20,
            resumed_conversation: None,
        },
    )
    .await;
    state
        .store
        .converge_agent_checkpoint_provider_conversation(
            &target_authority,
            "native-transition-dispatch-conversation",
        )
        .await
        .unwrap();

    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_runtime_transition_dispatch_rebind
        BEFORE UPDATE OF session_id ON workflow_dispatch_launches
        WHEN OLD.session_id = 'coordinator-session'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected runtime transition Dispatch rebind');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let commit_request = AgentRuntimeTransitionAdvanceRequestV1 {
        schema_version: 1,
        operation_id: started.intent.operation_id.clone(),
        expected_journal_revision: started.journal_revision,
        advance: AgentRuntimeTransitionAdvanceV1::Committed,
        advanced_at_ms: 23,
    };
    assert!(
        state
            .store
            .advance_agent_runtime_transition(&commit_request)
            .await
            .is_err()
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&source.agent_id)
            .await
            .unwrap(),
        Some(source.clone())
    );
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&started.intent.operation_id)
            .await
            .unwrap(),
        Some(started.clone())
    );
    assert_eq!(
        state
            .store
            .orchestration_session_for_dispatch_target(
                &TaskIdV1::new(target.task_id.as_str()).unwrap(),
                &DispatchIdV1::new(target.dispatch_id.as_str()).unwrap(),
                i64::try_from(target.generation.get()).unwrap(),
            )
            .await
            .unwrap(),
        source_session
    );
    sqlx::query("DROP TRIGGER fail_runtime_transition_dispatch_rebind")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;
    state
        .store
        .advance_agent_runtime_transition(&commit_request)
        .await
        .unwrap();

    assert_eq!(
        state
            .store
            .orchestration_target_for_exact_session(&target_session)
            .await
            .unwrap(),
        target
    );
    let exact = OrchestrationDispatchGenerationV1 {
        task_id: TaskIdV1::new(target.task_id.as_str()).unwrap(),
        dispatch_id: DispatchIdV1::new(target.dispatch_id.as_str()).unwrap(),
        generation: i64::try_from(target.generation.get()).unwrap(),
    };
    let wrong_owner = AgentIdV1::new("native-transition-wrong-owner").unwrap();
    let owner_error = state
        .store
        .reconcile_orchestration_dispatch_runtime_transition(
            &wrong_owner,
            &exact,
            &source_session,
            &target_session,
            24,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        owner_error,
        dure_app::DomainStoreErrorV1::IdentityConflict { .. }
    ));
    let replay = state
        .store
        .reconcile_orchestration_dispatch_runtime_transition(
            &source.agent_id,
            &exact,
            &source_session,
            &target_session,
            24,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.target, target_session);
    assert_eq!(
        state
            .store
            .orchestration_session_for_dispatch_target(
                &parent_pty.task_id,
                &parent_pty.dispatch_id,
                parent_pty.generation,
            )
            .await
            .unwrap(),
        source_session
    );
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[tokio::test]
async fn committed_native_runtime_transition_chain_recovers_when_hmux_forgets_rehost() {
    let agent_id = AgentIdV1::new("native-transition-chain-agent").unwrap();
    let (root, state, launcher, prompt_deliverer, _activity_observer) =
        fixture_with_source_launch_authority(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HmuxPermissionMode::Default,
            "coordinator-terminal",
            SourceLaunchAuthorityFixture {
                agent_id: agent_id.clone(),
                agent_provider_id: ProviderIdV1::new("codex").unwrap(),
                ..SourceLaunchAuthorityFixture::default()
            },
        )
        .await;
    let source_session: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id,
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let created = invoke_orchestration(
        &state,
        "native-transition-chain-dispatch-create",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let context = created["receipt"]["context"].clone();
    let completed = invoke_orchestration(
        &state,
        "native-transition-chain-dispatch-complete",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "native-transition-chain-dispatch-complete",
            "messageId": "native-transition-chain-completion",
            "target": context["target"],
            "expectedDispatchRevision": 1,
            "completedBy": context["participant"],
            "endpointFence": context["endpointFence"],
            "audience": { "grants": [context["coordinatorGrant"].clone()] },
            "completionCapability": context["completionCapability"],
            "title": "Transition chain reporting complete",
            "resultMarkdown": "The original reporting cycle completed before both transitions.",
            "completedAtMs": 15
        }),
    )
    .await;
    assert_eq!(completed["receipt"]["dispatchState"], "completed");
    invoke_orchestration(
        &state,
        "native-transition-chain-events-observe",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["coordinatorGrant"]["participant"],
            "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 128
        }),
    )
    .await;
    let (intermediate, intermediate_authority, intermediate_session) =
        commit_native_runtime_transition(
            &state,
            &source,
            &source_authority,
            NativeTransitionFixture {
                operation: "native-transition-chain-1",
                target_workspace_id: "agent-workspace:native-transition-chain-agent",
                target_credential_reference_id: "account-b",
                binding_generation: 2,
                requested_at_ms: 20,
                resumed_conversation: None,
            },
        )
        .await;
    let (_selected, target_authority, target_session) = commit_native_runtime_transition(
        &state,
        &intermediate,
        &intermediate_authority,
        NativeTransitionFixture {
            operation: "native-transition-chain-2",
            target_workspace_id: &intermediate_session.workspace_id,
            target_credential_reference_id: "account-c",
            binding_generation: 3,
            requested_at_ms: 30,
            resumed_conversation: None,
        },
    )
    .await;
    let converged_authority = state
        .store
        .converge_agent_checkpoint_provider_conversation(
            &target_authority,
            "native-transition-chain-conversation",
        )
        .await
        .unwrap();
    assert_eq!(
        converged_authority
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("native-transition-chain-conversation")
    );
    let other_runtime_agent = AgentIdV1::new("native-transition-other-runtime-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: other_runtime_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Same generation in another runtime".into(),
            created_at_ms: 35,
            updated_at_ms: 35,
        })
        .await
        .unwrap();
    let mut other_runtime_authority = converged_authority.clone();
    other_runtime_authority.binding.agent_id = other_runtime_agent;
    other_runtime_authority.binding.runtime_kind_id =
        RuntimeKindIdV1::new("runtime.other").unwrap();
    other_runtime_authority.binding.binding_generation = 1;
    other_runtime_authority.binding.bound_at_ms = 35;
    other_runtime_authority.updated_at_ms = 35;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&other_runtime_authority)
        .await
        .unwrap();

    // A fully observed completed reporting Dispatch is intentionally absent
    // from the forward transition scan, reproducing the pre-fix durable state:
    // runtime selection is current while reporting remains on the source.
    fs::write(
        root.path().join("discovery/current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": target_session.session_id,
            "workspace_id": target_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": target_session.provider_id,
            "runner_principal": target_session.runner_principal,
            "runner_instance": target_session.runner_instance,
            "channel_epoch": target_session.channel_epoch,
            "host_instance_id": target_session.host_instance_id,
            "terminal_epoch": target_session.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.path().join("discovery/rehost-resolution.json"),
        serde_json::to_vec(&json!({ "state": "not_found" })).unwrap(),
    )
    .unwrap();

    let reconcile_body = json!({
        "schemaVersion": 1,
        "expected": {
            "taskId": context["target"]["taskId"],
            "dispatchId": context["target"]["dispatchId"],
            "generation": context["target"]["generation"],
        },
        "target": target_session,
        "reconciledAtMs": 50,
    });
    let fence_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.other'")
        .execute(&fence_pool)
        .await
        .unwrap();
    let runtime_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "native-transition-chain-runtime-kind-fence",
            "dispatch.session.reconcile-rehost",
            reconcile_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(runtime_error.code, "orchestration_generation_conflict");
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.hmux'")
        .execute(&fence_pool)
        .await
        .unwrap();
    sqlx::query("UPDATE workflow_runs SET coordinator_binding_generation = 4")
        .execute(&fence_pool)
        .await
        .unwrap();
    let authority_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "native-transition-chain-run-authority-fence",
            "dispatch.session.reconcile-rehost",
            reconcile_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(authority_error.code, "orchestration_generation_conflict");
    sqlx::query("UPDATE workflow_runs SET coordinator_binding_generation = 1")
        .execute(&fence_pool)
        .await
        .unwrap();
    fence_pool.close().await;

    let reconciled = invoke_orchestration(
        &state,
        "native-transition-chain-reconcile",
        "dispatch.session.reconcile-rehost",
        reconcile_body,
    )
    .await;
    assert_eq!(reconciled["receipt"]["outcome"], "rebound");
    assert_eq!(reconciled["receipt"]["target"], json!(target_session));
    let replay = invoke_orchestration(
        &state,
        "native-transition-chain-reconcile-replay",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": context["target"]["taskId"],
                "dispatchId": context["target"]["dispatchId"],
                "generation": context["target"]["generation"],
            },
            "target": target_session,
            "reconciledAtMs": 50,
        }),
    )
    .await;
    assert_eq!(replay["receipt"]["outcome"], "current");
    let rebound = invoke_orchestration(
        &state,
        "native-transition-chain-context",
        "dispatch.context.get",
        json!({ "schemaVersion": 1, "session": target_session }),
    )
    .await;
    assert_eq!(rebound["receipt"]["target"], context["target"]);
    assert!(launcher.requests().is_empty());
    assert!(prompt_deliverer.requests().is_empty());
    let read_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let run_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workflow_runs")
        .fetch_one(&read_pool)
        .await
        .unwrap();
    assert_eq!(run_count, 1);
    read_pool.close().await;
    assert_ne!(intermediate_session, source_session);
}

#[tokio::test]
async fn stale_hmux_proof_cannot_move_reporting_behind_current_agent_authority() {
    for scenario in 0..3 {
        let agent_id = AgentIdV1::new(match scenario {
            0 => "stale-reporting-newer-agent",
            1 => "stale-reporting-structured-agent",
            _ => "stale-reporting-credential-agent",
        })
        .unwrap();
        let (root, state, _, _, _) = fixture_with_source_launch_authority(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HmuxPermissionMode::Default,
            "coordinator-terminal",
            SourceLaunchAuthorityFixture {
                agent_id: agent_id.clone(),
                agent_provider_id: ProviderIdV1::new("codex").unwrap(),
                ..SourceLaunchAuthorityFixture::default()
            },
        )
        .await;
        let created = invoke_orchestration(
            &state,
            "stale-reporting-dispatch-create",
            "run.create",
            existing_session_run_body(),
        )
        .await;
        let dispatch_target: InteractionTarget =
            serde_json::from_value(created["receipt"]["context"]["target"].clone()).unwrap();
        let source: WorkflowSessionGenerationV1 =
            serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
        let target = WorkflowSessionGenerationV1 {
            session_id: "stale-reporting-target".into(),
            workspace_id: source.workspace_id.clone(),
            provider_id: source.provider_id.clone(),
            runner_principal: source.runner_principal.clone(),
            runner_instance: "stale-reporting-target-instance".into(),
            channel_epoch: "2".into(),
            host_instance_id: "stale-reporting-target-host".into(),
            terminal_epoch: "stale-reporting-target-terminal".into(),
        };
        write_hmux_rehost_evidence(&root, &source, &target, "stale-reporting-hmux-proof");
        let stale_operation_id = exact_hmux_rehost_operation_id(&state, &source, &target, None)
            .await
            .unwrap();

        let current = if scenario == 0 {
            WorkflowSessionGenerationV1 {
                session_id: "newer-reporting-target".into(),
                workspace_id: source.workspace_id.clone(),
                provider_id: source.provider_id.clone(),
                runner_principal: source.runner_principal.clone(),
                runner_instance: "newer-reporting-target-instance".into(),
                channel_epoch: "3".into(),
                host_instance_id: "newer-reporting-target-host".into(),
                terminal_epoch: "newer-reporting-target-terminal".into(),
            }
        } else {
            target.clone()
        };
        state
            .store
            .upsert_agent_checkpoint_binding_authority(&runtime_transition_target_authority(
                &agent_id,
                &current,
                2,
                "stale-reporting-account",
                20,
            ))
            .await
            .unwrap();
        if scenario != 0 {
            state
                .store
                .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    provider_id: ProviderIdV1::new("codex").unwrap(),
                    interaction_profile: if scenario == 1 {
                        AgentInteractionProfileV1::StructuredProtocol
                    } else {
                        AgentInteractionProfileV1::NativeCli
                    },
                    execution_profile: AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    revision: 1,
                    selected_by_operation_id: None,
                    updated_at_ms: 20,
                })
                .await
                .unwrap();
        }
        let error = state
            .store
            .reconcile_orchestration_dispatch_session(
                Some(&agent_id),
                &RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                &OrchestrationDispatchSessionRebindRequestV1 {
                    schema_version: 1,
                    operation_id: stale_operation_id,
                    source: source.clone(),
                    target: target.clone(),
                    rebound_at_ms: 30,
                },
                &OrchestrationDispatchGenerationV1 {
                    task_id: TaskIdV1::new(dispatch_target.task_id.as_str()).unwrap(),
                    dispatch_id: DispatchIdV1::new(dispatch_target.dispatch_id.as_str()).unwrap(),
                    generation: i64::try_from(dispatch_target.generation.get()).unwrap(),
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            dure_app::DomainStoreErrorV1::IdentityConflict { .. }
        ));
        assert_eq!(
            state
                .store
                .orchestration_session_for_dispatch_target(
                    &TaskIdV1::new(dispatch_target.task_id.as_str()).unwrap(),
                    &DispatchIdV1::new(dispatch_target.dispatch_id.as_str()).unwrap(),
                    i64::try_from(dispatch_target.generation.get()).unwrap(),
                )
                .await
                .unwrap(),
            source
        );
    }
}

#[tokio::test]
async fn pty_rehost_keeps_worker_ownership_but_requires_hmux_runtime() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let source = active.session.clone().unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-owned-rehost-target".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "worker-owned-rehost-instance".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-owned-rehost-host".into(),
        terminal_epoch: "worker-owned-rehost-terminal".into(),
    };
    write_hmux_rehost_evidence(&root, &source, &target, "worker-owned-rehost-proof");
    complete_fixture_managed_create(&state, &target, "worker-owned-rehost-create");
    let worker_agent = AgentIdV1::new("worker-owned-rehost-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: worker_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Worker-owned rehost target".into(),
            created_at_ms: 1_100,
            updated_at_ms: 1_100,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&runtime_transition_target_authority(
            &worker_agent,
            &target,
            1,
            "worker-owned-account",
            1_100,
        ))
        .await
        .unwrap();
    let reconcile_body = json!({
        "schemaVersion": 1,
        "expected": {
            "taskId": active.task_id,
            "dispatchId": active.dispatch_id,
            "generation": active.generation,
        },
        "target": target,
        "reconciledAtMs": 1_200,
    });
    let fence_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.other'")
        .execute(&fence_pool)
        .await
        .unwrap();
    let runtime_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "pty-rehost-runtime-kind-fence",
            "dispatch.session.reconcile-rehost",
            reconcile_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(runtime_error.code, "orchestration_generation_conflict");
    assert_eq!(
        state
            .store
            .delegate_once_receipt("workflow-control-plane-1")
            .await
            .unwrap()
            .unwrap()
            .session,
        Some(source)
    );
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.hmux'")
        .execute(&fence_pool)
        .await
        .unwrap();
    fence_pool.close().await;

    let reconciled = invoke_orchestration(
        &state,
        "pty-rehost-distinct-worker-owner",
        "dispatch.session.reconcile-rehost",
        reconcile_body.clone(),
    )
    .await;
    assert_eq!(reconciled["receipt"]["outcome"], "rebound");
    assert_eq!(reconciled["receipt"]["target"], json!(target));

    let current_fence_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.other'")
        .execute(&current_fence_pool)
        .await
        .unwrap();
    sqlx::query("UPDATE workflow_dispatch_launches SET effective_launch_idempotency_key = NULL")
        .execute(&current_fence_pool)
        .await
        .unwrap();
    let current_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "pty-current-runtime-kind-fence",
            "dispatch.session.reconcile-rehost",
            reconcile_body,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(current_error.code, "orchestration_generation_conflict");
    let effective_key: Option<String> = sqlx::query_scalar(
        "SELECT effective_launch_idempotency_key FROM workflow_dispatch_launches",
    )
    .fetch_one(&current_fence_pool)
    .await
    .unwrap();
    assert_eq!(effective_key, None);
    current_fence_pool.close().await;
}

#[tokio::test]
async fn native_rehost_adopts_a_verified_orphan_only_after_exact_source_stop() {
    let agent_id = AgentIdV1::new("native-rehost-orphan-agent").unwrap();
    let (_root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source_selection = AgentRuntimeSelectionV1 {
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
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();

    // A restarted pane can retain an older source identity while Hmux already
    // owns the unique healthy writer for the same workspace and conversation.
    let operation_id = "native-rehost-orphan-operation";
    let rehost_request = hmux_client::ManagedRehostRequest::new(
        operation_id,
        "stale-client-session",
        "coordinator-workspace",
        "stale-client-runner",
        "stale-client-instance",
        1,
        "stale-client-host",
        "stale-client-terminal",
        true,
    )
    .unwrap()
    .with_expected_provider_id("codex")
    .unwrap()
    .with_expected_conversation_id("conversation-1")
    .unwrap();
    let source_stop = hmux_client::ManagedStopReceipt::from_request(
        rehost_request.source(),
        hmux_client::ManagedStopOutcome::AlreadyExited,
        "stale client source already exited",
    )
    .unwrap();
    let replacement = hmux_client::ManagedCreateReceipt::new(
        "native-rehost-orphan-create",
        "native-rehost-orphan-target",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "orphan-runner",
            "orphan-instance",
            2,
            "orphan-host",
            "orphan-terminal",
        )
        .unwrap(),
    )
    .unwrap();
    let receipt = hmux_client::ManagedRehostReceipt::new(
        &rehost_request,
        source_stop.clone(),
        replacement.clone(),
        "conversation-1",
        None,
        true,
    )
    .unwrap();
    let resolution = hmux_client::ManagedRehostResolution::from_receipts(
        operation_id,
        &source_stop,
        &replacement,
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&resolution).unwrap(),
    )
    .unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "native-rehost-orphan-target".into(),
        workspace_id: "coordinator-workspace".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "orphan-runner".into(),
        runner_instance: "orphan-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "orphan-host".into(),
        terminal_epoch: "orphan-terminal".into(),
    };
    write_ready_hmux_session(&state, &target, "conversation-1");
    record_completion(
        &state.hmux_identity.discovery_root,
        &rehost_request,
        &receipt,
    );
    let body = json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": operation_id,
        "providerId": "codex",
        "targetCredential": { "kind": "provider_default" },
        "source": generation_json(
            "stale-client-session",
            "stale-client-runner",
            "stale-client-instance",
            "1",
            "stale-client-host",
            "stale-client-terminal",
        ),
        "target": generation_json(
            "native-rehost-orphan-target",
            "orphan-runner",
            "orphan-instance",
            "2",
            "orphan-host",
            "orphan-terminal",
        ),
    });

    let mut rejected_changes = state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let active_error = dispatch(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap_err();
    assert_eq!(
        active_error.code, "agent_runtime_native_rehost_conflict",
        "an active backend source must not adopt an unlineaged Hmux writer"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), rejected_changes.next())
            .await
            .is_err(),
        "a rejected publication announces nothing"
    );

    stop_native_runtime(&state, &agent_id, "native-rehost-orphan-close").await;
    let repair_operation = OperationIdV1::new("native-rehost-orphan-repair").unwrap();
    let repair = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            idempotency_key: "native-rehost-orphan-repair-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 40,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            expected_journal_revision: repair.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 50,
        })
        .await
        .unwrap();

    let inspection = serde_json::to_value(
        agent_runtime_transition_apply::inspect(
            &state,
            agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(inspection["state"], "transitioning");
    assert_eq!(inspection["stage"], "repair_required");
    assert_eq!(
        inspection["targetFailure"]["providerCode"],
        "hmux_managed_conversation_writer_conflict"
    );

    let mut published_changes = state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let response = dispatch(&state, &native_rehost_request(&state, body))
        .await
        .unwrap();
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    // Another client (the desktop) learns of the publication from the backend.
    assert_eq!(
        published_changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![agent_id.clone()])
    );
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "native-rehost-orphan-target"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&repair_operation)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::Superseded
    );
}

#[tokio::test]
async fn native_rehost_atomically_converges_the_exact_hmux_successor() {
    let agent_id = AgentIdV1::new("native-rehost-agent-1").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("account-b".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let profile_directory = accounts.join("codex-account-b");
    fs::create_dir(&profile_directory).unwrap();
    fs::set_permissions(&profile_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "codex-account-b".into(),
            },
        )
        .await
        .unwrap();
    let execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some(registered.credential_generation),
    };
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: execution_profile.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    // The Agent projection passed to native rehost intentionally carries no
    // Dispatch hint. Only the backend store knows this exact source generation
    // is enrolled, so the runtime transaction must discover and move it.
    let enrolled = invoke_orchestration(
        &state,
        "native-rehost-enroll-hidden-dispatch",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let enrolled_target: InteractionTarget =
        serde_json::from_value(enrolled["receipt"]["context"]["target"].clone()).unwrap();

    let first_operation_id = "native-rehost-operation-1";
    let operation_id = "native-rehost-operation-2";
    let first_request = hmux_client::ManagedRehostRequest::new(
        first_operation_id,
        "coordinator-session",
        "coordinator-workspace",
        "coordinator-runner",
        "coordinator-instance",
        1,
        "coordinator-host",
        "coordinator-terminal",
        true,
    )
    .unwrap()
    .with_expected_provider_id("codex")
    .unwrap()
    .with_expected_conversation_id("conversation-1")
    .unwrap()
    .with_expected_launch_reference("account-b")
    .unwrap();
    let source_stop = hmux_client::ManagedStopReceipt::from_request(
        first_request.source(),
        hmux_client::ManagedStopOutcome::AlreadyExited,
        "managed source already exited",
    )
    .unwrap();
    let intermediate = hmux_client::ManagedCreateReceipt::new(
        "replacement-create-1",
        "worker-session-intermediate",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "worker-runner",
            "worker-instance",
            2,
            "worker-host",
            "worker-terminal",
        )
        .unwrap(),
    )
    .unwrap();
    let first_receipt = hmux_client::ManagedRehostReceipt::new(
        &first_request,
        source_stop.clone(),
        intermediate.clone(),
        "conversation-1",
        Some("account-b".into()),
        true,
    )
    .unwrap();
    let final_request = hmux_client::ManagedRehostRequest::new(
        operation_id,
        "worker-session-intermediate",
        "coordinator-workspace",
        "worker-runner",
        "worker-instance",
        2,
        "worker-host",
        "worker-terminal",
        true,
    )
    .unwrap()
    .with_expected_provider_id("codex")
    .unwrap()
    .with_expected_conversation_id("conversation-1")
    .unwrap()
    .with_expected_launch_reference("codex-account-b")
    .unwrap();
    let intermediate_stop = hmux_client::ManagedStopReceipt::from_request(
        final_request.source(),
        hmux_client::ManagedStopOutcome::AlreadyExited,
        "intermediate managed source already exited",
    )
    .unwrap();
    let replacement = hmux_client::ManagedCreateReceipt::new(
        "replacement-create-2",
        "worker-session-rehosted",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::BypassApprovals,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "worker-runner-final",
            "worker-instance-final",
            3,
            "worker-host-final",
            "worker-terminal-final",
        )
        .unwrap(),
    )
    .unwrap();
    let final_receipt = hmux_client::ManagedRehostReceipt::new(
        &final_request,
        intermediate_stop.clone(),
        replacement.clone(),
        "conversation-1",
        Some("codex-account-b".into()),
        true,
    )
    .unwrap();
    let first_resolution = hmux_client::ManagedRehostResolution::from_receipts(
        first_operation_id,
        &source_stop,
        &intermediate,
    )
    .unwrap();
    let mut resolution = first_resolution.clone();
    resolution
        .append(operation_id, &intermediate_stop, &replacement)
        .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&resolution).unwrap(),
    )
    .unwrap();
    let final_session = json!({
        "schema_version": 1,
        "session_id": "worker-session-rehosted",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "codex",
        "runner_principal": "worker-runner-final",
        "runner_instance": "worker-instance-final",
        "channel_epoch": "3",
        "host_instance_id": "worker-host-final",
        "terminal_epoch": "worker-terminal-final",
        "output_seq": "0",
        "health": "healthy",
        "agentRuntimeState": null,
        "providerConversationIdentity": {
            "session_id": "worker-session-rehosted",
            "workspace_id": "coordinator-workspace",
            "runner_principal": "worker-runner-final",
            "runner_instance": "worker-instance-final",
            "channel_epoch": "3",
            "host_instance_id": "worker-host-final",
            "terminal_epoch": "worker-terminal-final",
            "provider_id": "codex",
            "conversation_id": "conversation-1"
        }
    });
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&final_session).unwrap(),
    )
    .unwrap();
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let first_record = record_completion(
        &state.hmux_identity.discovery_root,
        &first_request,
        &first_receipt,
    );
    let final_record = record_completion(
        &state.hmux_identity.discovery_root,
        &final_request,
        &final_receipt,
    );

    let source = generation_json(
        "coordinator-session",
        "coordinator-runner",
        "coordinator-instance",
        "1",
        "coordinator-host",
        "coordinator-terminal",
    );
    let target = generation_json(
        "worker-session-rehosted",
        "worker-runner-final",
        "worker-instance-final",
        "3",
        "worker-host-final",
        "worker-terminal-final",
    );
    let body = json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": operation_id,
        "providerId": "codex",
        "targetCredential": {
            "kind": "credential_reference",
            "referenceId": "account-b",
        },
        "source": source,
        "target": target,
    });

    let wrong_launch_request = hmux_client::ManagedRehostRequest::new(
        operation_id,
        "worker-session-intermediate",
        "coordinator-workspace",
        "worker-runner",
        "worker-instance",
        2,
        "worker-host",
        "worker-terminal",
        true,
    )
    .unwrap()
    .with_expected_provider_id("codex")
    .unwrap()
    .with_expected_conversation_id("conversation-1")
    .unwrap()
    .with_expected_launch_reference("codex-wrong")
    .unwrap();
    let wrong_launch_receipt = hmux_client::ManagedRehostReceipt::new(
        &wrong_launch_request,
        intermediate_stop.clone(),
        replacement.clone(),
        "conversation-1",
        Some("codex-wrong".into()),
        true,
    )
    .unwrap();
    final_record.replace(&wrong_launch_request, &wrong_launch_receipt);
    let wrong_launch_error = dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap_err();
    assert_eq!(
        wrong_launch_error.code,
        "agent_runtime_native_rehost_conflict"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&AgentIdV1::new("native-rehost-agent-1").unwrap())
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );

    final_record.restore();
    let selection_before_unavailable = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority_before_unavailable = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE provider_credential_profiles RENAME TO provider_credential_profiles_fault",
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let unavailable_error = dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap_err();
    assert_eq!(
        unavailable_error.code,
        "agent_runtime_native_rehost_unavailable"
    );
    assert_eq!(
        unavailable_error.disposition,
        BackendFailureDispositionV1::RetrySame
    );
    assert_eq!(
        unavailable_error.details,
        Some(json!({
            "stage": "credential_resolution",
            "cause": "provider_credential_profile_store_failed",
        })),
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap(),
        selection_before_unavailable
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap(),
        authority_before_unavailable
    );
    sqlx::query(
        "ALTER TABLE provider_credential_profiles_fault RENAME TO provider_credential_profiles",
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    fault_pool.close().await;

    // Persist the first Hmux edge, then lose the frontend response. The
    // frontend still owns the root request while both CP and Hmux advance.
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&first_resolution).unwrap(),
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": "worker-session-intermediate",
            "workspace_id": "coordinator-workspace",
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": "codex",
            "runner_principal": "worker-runner",
            "runner_instance": "worker-instance",
            "channel_epoch": "2",
            "host_instance_id": "worker-host",
            "terminal_epoch": "worker-terminal",
            "output_seq": "0",
            "health": "healthy",
            "agentRuntimeState": null,
            "providerConversationIdentity": {
                "session_id": "worker-session-intermediate",
                "workspace_id": "coordinator-workspace",
                "runner_principal": "worker-runner",
                "runner_instance": "worker-instance",
                "channel_epoch": "2",
                "host_instance_id": "worker-host",
                "terminal_epoch": "worker-terminal",
                "provider_id": "codex",
                "conversation_id": "conversation-1"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let hmux_executable = state.hmux_identity.executable_path.clone();
    let final_hmux_script = fs::read_to_string(&hmux_executable).unwrap();
    write_fixture_executable(
        &hmux_executable,
        final_hmux_script.replace("worker-session-rehosted ]", "worker-session-intermediate ]"),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux_executable,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let first_body = json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": first_operation_id,
        "providerId": "codex",
        "targetCredential": {
            "kind": "credential_reference",
            "referenceId": "account-b",
        },
        "source": body["source"].clone(),
        "target": generation_json(
            "worker-session-intermediate",
            "worker-runner",
            "worker-instance",
            "2",
            "worker-host",
            "worker-terminal",
        ),
    });
    let repair_operation_id = OperationIdV1::new("failed-native-credential-transition").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation_id.clone(),
            idempotency_key: "failed-native-credential-transition-key".into(),
            source: selection_before_unavailable.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: authority_before_unavailable.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::fresh(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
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
            operation_id: repair_operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    let repair_required = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation_id.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();
    assert_eq!(
        repair_required.state,
        AgentRuntimeTransitionStateV1::RepairRequired
    );
    let repair_fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_repair_native_rehost_dispatch_transfer
        BEFORE UPDATE OF session_id ON workflow_dispatch_launches
        WHEN OLD.session_id = 'coordinator-session'
          AND NEW.session_id = 'worker-session-intermediate'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected repair Dispatch transfer');
        END
        "#,
    )
    .execute(&repair_fault_pool)
    .await
    .unwrap();
    let repair_commit_error =
        dispatch_on_heap(&state, &native_rehost_request(&state, first_body.clone()))
            .await
            .unwrap_err();
    assert_eq!(
        repair_commit_error.code,
        "agent_runtime_native_rehost_store_failed"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&repair_operation_id)
            .await
            .unwrap()
            .unwrap(),
        repair_required
    );
    sqlx::query("DROP TRIGGER fail_repair_native_rehost_dispatch_transfer")
        .execute(&repair_fault_pool)
        .await
        .unwrap();
    repair_fault_pool.close().await;

    let first_response = dispatch_on_heap(&state, &native_rehost_request(&state, first_body))
        .await
        .unwrap();
    assert_eq!(first_response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        first_response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "worker-session-intermediate"
    );
    let superseded = state
        .store
        .agent_runtime_transition(&repair_operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(
        superseded
            .superseded_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
        Some(first_operation_id)
    );
    let intermediate_session = WorkflowSessionGenerationV1 {
        session_id: "worker-session-intermediate".into(),
        workspace_id: "coordinator-workspace".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    assert_eq!(
        state
            .store
            .orchestration_target_for_exact_session(&intermediate_session)
            .await
            .unwrap(),
        enrolled_target
    );
    let database_path = state.store.database_path().to_path_buf();
    state.store.close().await;
    state = reopen_fixture_service_state(&state, &database_path).await.0;

    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&resolution).unwrap(),
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&final_session).unwrap(),
    )
    .unwrap();
    write_fixture_executable(&hmux_executable, final_hmux_script);
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux_executable,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();

    let mismatched_intermediate = hmux_client::ManagedCreateReceipt::new(
        "replacement-create-unrelated",
        "worker-session-intermediate",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "worker-runner",
            "worker-instance",
            2,
            "worker-host",
            "worker-terminal",
        )
        .unwrap(),
    )
    .unwrap();
    let mismatched_prefix = hmux_client::ManagedRehostReceipt::new(
        &first_request,
        source_stop.clone(),
        mismatched_intermediate,
        "conversation-1",
        Some("account-b".into()),
        true,
    )
    .unwrap();
    first_record.replace(&first_request, &mismatched_prefix);
    let mismatched_prefix_error =
        dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
            .await
            .unwrap_err();
    assert_eq!(
        mismatched_prefix_error.code,
        "agent_runtime_native_rehost_conflict"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        "worker-session-intermediate"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_native_rehost_receipt(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .operation_id
            .as_str(),
        first_operation_id
    );
    first_record.restore();

    // Reproduce the pane incident exactly: Chat startup stopped the stale native
    // source, published one exact failed structured binding, and then Hmux proved
    // that a native successor was already alive for the same conversation.
    let repair_source = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let repair_source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let repair_requested_at = repair_source
        .updated_at_ms
        .max(repair_source_authority.updated_at_ms)
        .saturating_add(1);
    let failed_structured_binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new(
            "interaction-native-rehost-failed-chat",
        )
        .unwrap(),
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        execution_profile: repair_source.execution_profile.clone(),
        provider_conversation_ref: Some("conversation-1".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-failed-b".into(),
            provider_epoch: "provider-failed-b".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-failed-chat").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: repair_requested_at,
        updated_at_ms: repair_requested_at,
    };
    state
        .store
        .create_agent_interaction(&failed_structured_binding)
        .await
        .unwrap();
    let failed_chat_operation_id = OperationIdV1::new("failed-chat-transition").unwrap();
    let admitted_failed_chat = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: failed_chat_operation_id.clone(),
            idempotency_key: "failed-chat-transition-key".into(),
            source: repair_source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: repair_source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: failed_structured_binding.execution_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: repair_requested_at.saturating_add(1),
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let stopped_failed_chat = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: failed_chat_operation_id.clone(),
            expected_journal_revision: admitted_failed_chat.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: repair_requested_at.saturating_add(2),
        })
        .await
        .unwrap();
    let failed_chat = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: failed_chat_operation_id.clone(),
            expected_journal_revision: stopped_failed_chat.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "codex_app_server_recovery_required",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                            binding: failed_structured_binding,
                        },
                    ))),
                },
            },
            advanced_at_ms: repair_requested_at.saturating_add(3),
        })
        .await
        .unwrap();
    assert_eq!(
        failed_chat.state,
        AgentRuntimeTransitionStateV1::RepairRequired
    );
    let retire_count = Arc::new(AtomicUsize::new(0));
    let mut structured_runtimes =
        structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    structured_runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(ReplacementLineageRuntime {
                store: Arc::clone(&state.store),
                open_count: Arc::new(AtomicUsize::new(0)),
                retire_count: Arc::clone(&retire_count),
                observed_replacement_authorities: Arc::new(StdMutex::new(Vec::new())),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(structured_runtimes);

    // An operation-only publication must not inherit explicit repair's authority
    // to retire a different failed target, even when native completion is proven.
    let publication = json!({
        "schemaVersion": 1, "agentId": agent_id, "operationId": operation_id,
        "sourceSessionId": final_request.source().session_id(),
        "sourceWorkspaceId": final_request.source().workspace_id(),
    });
    let error = dispatch_on_heap(&state, &native_rehost_request(&state, publication))
        .await
        .unwrap_err();
    assert_eq!(
        error.code,
        "agent_runtime_native_rehost_explicit_recovery_required"
    );
    assert_eq!(retire_count.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&failed_chat_operation_id)
            .await
            .unwrap()
            .unwrap(),
        failed_chat
    );

    // A transient failure while moving the hidden Dispatch rolls the Agent
    // authority back too. Replaying the same backend-owned operation after the
    // store recovers converges both authorities without a frontend rebind.
    let lineage_fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_native_rehost_dispatch_transfer
        BEFORE UPDATE OF session_id ON workflow_dispatch_launches
        WHEN OLD.session_id = 'worker-session-intermediate'
          AND NEW.session_id = 'worker-session-rehosted'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected Dispatch transfer');
        END
        "#,
    )
    .execute(&lineage_fault_pool)
    .await
    .unwrap();
    let lineage_error = dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap_err();
    assert_eq!(
        lineage_error.code,
        "agent_runtime_native_rehost_store_failed"
    );
    assert_eq!(
        lineage_error.disposition,
        BackendFailureDispositionV1::RetrySame
    );
    assert_eq!(retire_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&failed_chat_operation_id)
            .await
            .unwrap()
            .unwrap(),
        failed_chat
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(
        state
            .store
            .orchestration_target_for_exact_session(&intermediate_session)
            .await
            .unwrap(),
        enrolled_target
    );
    sqlx::query("DROP TRIGGER fail_native_rehost_dispatch_transfer")
        .execute(&lineage_fault_pool)
        .await
        .unwrap();
    lineage_fault_pool.close().await;

    let detached_profile_directory = accounts.join("codex-account-b-detached");
    fs::rename(&profile_directory, &detached_profile_directory).unwrap();
    let response = dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap();
    assert_eq!(retire_count.load(Ordering::SeqCst), 2);

    assert_eq!(response["receipt"]["agentId"], "native-rehost-agent-1");
    assert_eq!(response["receipt"]["selectionRevision"], 3);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "worker-session-rehosted"
    );
    let selected = state
        .store
        .agent_runtime_selection(&AgentIdV1::new("native-rehost-agent-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("native-rehost-agent-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.revision, 3);
    assert_eq!(
        selected
            .selected_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
        Some(operation_id)
    );
    assert_eq!(authority.binding.session_id, "worker-session-rehosted");
    assert_eq!(authority.binding.binding_generation, 3);
    let superseded_failed_chat = state
        .store
        .agent_runtime_transition(&failed_chat_operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        superseded_failed_chat.state,
        AgentRuntimeTransitionStateV1::Superseded
    );
    assert!(superseded_failed_chat.replacement_authority.is_none());
    assert_eq!(
        authority.binding.credential_reference_id.as_deref(),
        Some("account-b")
    );
    let target_session = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: "coordinator-workspace".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "worker-runner-final".into(),
        runner_instance: "worker-instance-final".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-host-final".into(),
        terminal_epoch: "worker-terminal-final".into(),
    };
    assert_eq!(
        state
            .store
            .orchestration_target_for_exact_session(&target_session)
            .await
            .unwrap(),
        enrolled_target
    );
    let target_context = invoke_orchestration(
        &state,
        "native-rehost-hidden-dispatch-context",
        "dispatch.context.get",
        json!({ "schemaVersion": 1, "session": target_session }),
    )
    .await;
    assert_eq!(
        target_context["receipt"]["endpointFence"]["sessionIdentity"],
        orchestration_session_identity(&target_session)
            .unwrap()
            .as_str()
    );

    let database_path = state.store.database_path().to_path_buf();
    state.store.close().await;
    state = reopen_fixture_service_state(&state, &database_path).await.0;

    let detached_runtime = runtime.with_extension("detached");
    fs::rename(&runtime, &detached_runtime).unwrap();
    let detached_hmux_executable = hmux_executable.with_extension("detached");
    fs::rename(&hmux_executable, &detached_hmux_executable).unwrap();
    let replay = dispatch_on_heap(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap();
    assert_eq!(replay, response);
    fs::rename(&detached_runtime, &runtime).unwrap();
    fs::rename(&detached_hmux_executable, &hmux_executable).unwrap();
    fs::rename(&detached_profile_directory, &profile_directory).unwrap();
    let mut wrong_operation = body.clone();
    wrong_operation["operationId"] = json!("native-rehost-operation-other");
    let mut wrong_provider = body.clone();
    wrong_provider["providerId"] = json!("claude");
    let mut wrong_profile = body.clone();
    wrong_profile["targetCredential"] = json!({
        "kind": "credential_reference",
        "referenceId": "other-account",
    });
    let mut wrong_source = body.clone();
    wrong_source["source"]["terminalEpoch"] = json!("source-terminal-other");
    let mut wrong_target = body.clone();
    wrong_target["target"]["terminalEpoch"] = json!("worker-terminal-other");
    for conflicting in [
        wrong_operation,
        wrong_provider,
        wrong_profile,
        wrong_source,
        wrong_target,
    ] {
        let error = dispatch_on_heap(&state, &native_rehost_request(&state, conflicting))
            .await
            .unwrap_err();
        assert_eq!(error.code, "agent_runtime_native_rehost_conflict");
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&AgentIdV1::new("native-rehost-agent-1").unwrap())
                .await
                .unwrap()
                .unwrap(),
            selected
        );
        assert_eq!(
            state
                .store
                .agent_checkpoint_binding_authority(
                    &AgentIdV1::new("native-rehost-agent-1").unwrap(),
                )
                .await
                .unwrap()
                .unwrap(),
            authority
        );
    }
    let inspected = dispatch_on_heap(
        &state,
        &BackendRequest {
            schema_version: 1,
            api_version: BACKEND_PROTOCOL_API.into(),
            kind: BACKEND_REQUEST_KIND.into(),
            request_id: "runtime-native-rehost-inspect-1".into(),
            operation: "agent_runtime.inspect".into(),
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
            body: json!({
                "schemaVersion": 1,
                "agentId": "native-rehost-agent-1",
            }),
            connection: None,
            input_origin: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(inspected["state"], "stable");
    assert_eq!(
        inspected["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "worker-session-rehosted"
    );
    assert_eq!(
        inspected["receipt"]["launchIdempotencyKey"],
        "replacement-create-2"
    );

    let second_operation_id = "native-rehost-operation-3";
    let second_request = hmux_client::ManagedRehostRequest::new(
        second_operation_id,
        "worker-session-rehosted",
        "coordinator-workspace",
        "worker-runner-final",
        "worker-instance-final",
        3,
        "worker-host-final",
        "worker-terminal-final",
        true,
    )
    .unwrap()
    .with_expected_provider_id("codex")
    .unwrap()
    .with_expected_conversation_id("conversation-1")
    .unwrap()
    .with_expected_launch_reference("account-b")
    .unwrap();
    let second_stop = hmux_client::ManagedStopReceipt::from_request(
        second_request.source(),
        hmux_client::ManagedStopOutcome::AlreadyExited,
        "first successor already exited",
    )
    .unwrap();
    let second_replacement = hmux_client::ManagedCreateReceipt::new(
        "replacement-create-3",
        "worker-session-rehosted-again",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "worker-runner-next",
            "worker-instance-next",
            4,
            "worker-host-next",
            "worker-terminal-next",
        )
        .unwrap(),
    )
    .unwrap();
    let second_receipt = hmux_client::ManagedRehostReceipt::new(
        &second_request,
        second_stop.clone(),
        second_replacement.clone(),
        "conversation-1",
        Some("account-b".into()),
        true,
    )
    .unwrap();
    let second_resolution = hmux_client::ManagedRehostResolution::from_receipts(
        second_operation_id,
        &second_stop,
        &second_replacement,
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&second_resolution).unwrap(),
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": "worker-session-rehosted-again",
            "workspace_id": "coordinator-workspace",
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": "codex",
            "runner_principal": "worker-runner-next",
            "runner_instance": "worker-instance-next",
            "channel_epoch": "4",
            "host_instance_id": "worker-host-next",
            "terminal_epoch": "worker-terminal-next",
            "output_seq": "0",
            "health": "healthy",
            "agentRuntimeState": null,
            "providerConversationIdentity": {
                "session_id": "worker-session-rehosted-again",
                "workspace_id": "coordinator-workspace",
                "runner_principal": "worker-runner-next",
                "runner_instance": "worker-instance-next",
                "channel_epoch": "4",
                "host_instance_id": "worker-host-next",
                "terminal_epoch": "worker-terminal-next",
                "provider_id": "codex",
                "conversation_id": "conversation-1"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let second_record = record_completion(
        &state.hmux_identity.discovery_root,
        &second_request,
        &second_receipt,
    );
    let hmux_script = fs::read_to_string(&hmux_executable).unwrap().replace(
        "worker-session-rehosted ]",
        "worker-session-rehosted-again ]",
    );
    write_fixture_executable(&hmux_executable, hmux_script);
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux_executable,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let second_body = json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": second_operation_id,
        "providerId": "codex",
        "targetCredential": {
            "kind": "credential_reference",
            "referenceId": "account-b",
        },
        "source": target,
        "target": generation_json(
            "worker-session-rehosted-again",
            "worker-runner-next",
            "worker-instance-next",
            "4",
            "worker-host-next",
            "worker-terminal-next",
        ),
    });
    let second_response =
        dispatch_on_heap(&state, &native_rehost_request(&state, second_body.clone()))
            .await
            .unwrap();
    assert_eq!(second_response["receipt"]["selectionRevision"], 4);
    assert_eq!(
        second_response["receipt"]["launchIdempotencyKey"],
        "replacement-create-3"
    );

    // The second operation was committed from its direct predecessor, but a
    // restarted stale pane can still own the original root. Replaying that
    // root must read and prove the complete Hmux lineage without admitting a
    // new transition or stopping another Host.
    let mut root_to_second_resolution = resolution.clone();
    root_to_second_resolution
        .append(second_operation_id, &second_stop, &second_replacement)
        .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&root_to_second_resolution).unwrap(),
    )
    .unwrap();

    let cp_mismatch_replacement = hmux_client::ManagedCreateReceipt::new(
        "replacement-create-cp-mismatch",
        "worker-session-rehosted-again",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "worker-runner-next",
            "worker-instance-next",
            4,
            "worker-host-next",
            "worker-terminal-next",
        )
        .unwrap(),
    )
    .unwrap();
    let cp_mismatch_receipt = hmux_client::ManagedRehostReceipt::new(
        &second_request,
        second_stop.clone(),
        cp_mismatch_replacement,
        "conversation-1",
        Some("account-b".into()),
        true,
    )
    .unwrap();
    let mut root_replay_body = second_body.clone();
    root_replay_body["source"] = body["source"].clone();
    second_record.replace(&second_request, &cp_mismatch_receipt);
    let cp_mismatch_error = dispatch_on_heap(
        &state,
        &native_rehost_request(&state, root_replay_body.clone()),
    )
    .await
    .unwrap_err();
    assert_eq!(
        cp_mismatch_error.code,
        "agent_runtime_native_rehost_conflict"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        4
    );

    second_record.restore();
    let root_replay = dispatch_on_heap(
        &state,
        &native_rehost_request(&state, root_replay_body.clone()),
    )
    .await
    .unwrap();
    assert_eq!(root_replay, second_response);
    assert_eq!(root_replay["receipt"]["selectionRevision"], 4);

    let mut foreign_root_replay = root_replay_body;
    foreign_root_replay["source"]["terminalEpoch"] = json!("foreign-root-terminal");
    let foreign_root_error =
        dispatch_on_heap(&state, &native_rehost_request(&state, foreign_root_replay))
            .await
            .unwrap_err();
    assert_eq!(
        foreign_root_error.code,
        "agent_runtime_native_rehost_conflict"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        4
    );

    let database_path = state.store.database_path().to_path_buf();
    state.store.close().await;
    state = reopen_fixture_service_state(&state, &database_path).await.0;
    fs::remove_dir_all(&profile_directory).unwrap();
    let second_replay = dispatch_on_heap(&state, &native_rehost_request(&state, second_body))
        .await
        .unwrap();
    assert_eq!(second_replay, second_response);
    let inspected_again = dispatch_on_heap(
        &state,
        &BackendRequest {
            schema_version: 1,
            api_version: BACKEND_PROTOCOL_API.into(),
            kind: BACKEND_REQUEST_KIND.into(),
            request_id: "runtime-native-rehost-inspect-2".into(),
            operation: "agent_runtime.inspect".into(),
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
            body: json!({
                "schemaVersion": 1,
                "agentId": "native-rehost-agent-1",
            }),
            connection: None,
            input_origin: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        inspected_again["receipt"]["launchIdempotencyKey"],
        "replacement-create-3"
    );

    drop(root);
}

/// Claude may continue into a new conversation id right after an account
/// switch resumed one (#1347). The binding follows that verified successor
/// without a new selection, so every stable read of the Agent, which account
/// switch, `dure runs show` and Refresh run first, must still answer.
#[tokio::test]
async fn committed_native_transition_reads_stable_after_its_conversation_continues() {
    const RESUMED: &str = "account-switch-resumed-conversation";
    const CONTINUED: &str = "account-switch-continued-conversation";
    let agent_id = AgentIdV1::new("continued-after-switch-agent").unwrap();
    let (_root, state, _launcher, _prompt_deliverer, _activity_observer) =
        fixture_with_source_launch_authority(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HmuxPermissionMode::Default,
            "coordinator-terminal",
            SourceLaunchAuthorityFixture {
                agent_id: agent_id.clone(),
                agent_provider_id: ProviderIdV1::new("codex").unwrap(),
                conversation_id: Some(RESUMED.into()),
                ..SourceLaunchAuthorityFixture::default()
            },
        )
        .await;
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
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
        })
        .await
        .unwrap();
    let (_selected, target_authority, _target_session) = commit_native_runtime_transition(
        &state,
        &source,
        &source_authority,
        NativeTransitionFixture {
            operation: "continued-after-switch",
            target_workspace_id: "agent-workspace:continued-after-switch-agent",
            target_credential_reference_id: "account-b",
            binding_generation: 2,
            requested_at_ms: 20,
            resumed_conversation: Some(RESUMED),
        },
    )
    .await;
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&target_authority, CONTINUED)
        .await
        .unwrap();

    let observation = agent_runtime_transition_apply::inspect(
        &state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .expect("a stable read must follow the conversation its Host verified");
    let observation = serde_json::to_value(observation).unwrap();
    assert_eq!(observation["state"], "stable");
    assert_eq!(observation["receipt"]["providerConversationRef"], CONTINUED);
}

#[tokio::test]
async fn native_resume_supersedes_an_admitted_native_transition() {
    let agent_id = AgentIdV1::new("native-resume-admitted-agent").unwrap();
    let (_root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source_selection = AgentRuntimeSelectionV1 {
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
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let admitted_operation = OperationIdV1::new("admitted-native-switch").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-native-switch-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-next".into(),
                credential_generation: Some("gen-next".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let target = WorkflowSessionGenerationV1 {
        session_id: "session-exact-resume-1".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "resume-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "resume-host".into(),
        terminal_epoch: "resume-terminal".into(),
    };
    write_ready_hmux_session(&state, &target, "conversation-1");

    let mut target_json = generation_json(
        &target.session_id,
        &target.runner_principal,
        &target.runner_instance,
        &target.channel_epoch,
        &target.host_instance_id,
        &target.terminal_epoch,
    );
    target_json["workspaceId"] = json!(target.workspace_id);
    let response = dispatch(
        &state,
        &native_resume_request(
            &state,
            json!({
                "schemaVersion": 1,
                "agentId": agent_id.as_str(),
                "operationId": "resume-over-admitted-1",
                "providerId": "codex",
                "targetCredential": { "kind": "provider_default" },
                "providerConversationRef": "conversation-1",
                "permissionMode": "default",
                "launchIdempotencyKey": "create-exact-resume-1",
                "target": target_json,
            }),
        ),
    )
    .await
    .expect("exact resume must supersede an admitted transition instead of split-braining");
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "session-exact-resume-1"
    );

    let retired = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(retired.journal_revision, 2);
    assert_eq!(
        retired
            .superseded_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
        Some("resume-over-admitted-1")
    );
    assert!(retired.target_failure.is_none());
}

#[tokio::test]
async fn admitted_native_stop_retains_source_when_hmux_already_replaced_it() {
    let agent_id = AgentIdV1::new("admitted-replaced-source-agent").unwrap();
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let replacement_session = WorkflowSessionGenerationV1 {
        session_id: "session-replaced-live".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "replacement-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "replacement-host".into(),
        terminal_epoch: "replacement-terminal".into(),
    };
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-replaced-1",
            target: &replacement_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment:
                provider_credential_profile::native_provider_state_environment(
                    &ProviderIdV1::new("codex").unwrap(),
                    None,
                )
                .unwrap(),
        },
    );
    // Hmux now reports the old source session as exited.
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": source_session.session_id,
            "workspace_id": source_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "exited",
            "provider_id": "codex",
            "runner_principal": source_session.runner_principal,
            "runner_instance": source_session.runner_instance,
            "channel_epoch": source_session.channel_epoch,
            "host_instance_id": source_session.host_instance_id,
            "terminal_epoch": source_session.terminal_epoch,
            "output_seq": "10",
            "health": "exited",
            "agentRuntimeState": null,
            "providerConversationIdentity": null,
        }))
        .unwrap(),
    )
    .unwrap();

    let admitted_operation = OperationIdV1::new("admitted-stop-after-replace").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-stop-after-replace-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let _guard = state.agent_operations.acquire(&agent_id).await;
    let outcome = agent_runtime_transition_apply::drive_locked(&state, admitted)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)
    ));
    let recorded = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        recorded.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );
}

#[tokio::test]
async fn account_switch_self_heals_repair_required_writer_conflict_from_managed_replacement_chain()
{
    let agent_id = AgentIdV1::new("writer-conflict-self-heal-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("account-a".into()),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    for dir in ["claude-account-a", "claude-account-b"] {
        let path = accounts.join(dir);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let account_a = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let account_b = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "claude-account-b".into(),
            },
        )
        .await
        .unwrap();
    let account_a_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-a".into(),
        credential_generation: Some(account_a.credential_generation.clone()),
    };
    let account_b_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some(account_b.credential_generation.clone()),
    };
    let account_a_env = state
        .credential_profiles
        .prepare_for_launch(&ProviderIdV1::new("claude").unwrap(), &account_a_profile)
        .await
        .unwrap()
        .environment();

    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: account_a_profile.clone(),
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );

    // Park a RepairRequired transition with hmux_managed_conversation_writer_conflict
    // matching the split-brain caused by an unpublished exact Resume replacement.
    let repair_operation = OperationIdV1::new("stuck-writer-conflict-transition").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            idempotency_key: "stuck-writer-conflict-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: account_b_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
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
            operation_id: repair_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    // Record a 2-hop managed_replace_current_v1 chain in Hmux leading to live_session.
    let mid_session = WorkflowSessionGenerationV1 {
        session_id: "session-mid-hop".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "mid-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "mid-host".into(),
        terminal_epoch: "mid-terminal".into(),
    };
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-live-final".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-mid-1",
            target: &mid_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: account_a_env.clone(),
        },
    );
    let final_replacement_op = record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-mid-1",
            source: &mid_session,
            target_create_key: "create-live-2",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: account_a_env,
        },
    );
    let created_after_registration_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    write_ready_hmux_session_with_created_ms(
        &state,
        &live_session,
        "conversation-1",
        Some(created_after_registration_ms),
    );

    // Asking to stay on account-a (or switching accounts) converges the control
    // plane onto live_session and supersedes the stuck writer-conflict journal.
    let converged = agent_runtime_transition_apply::apply(
        &state,
        "self-heal-converge-1",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: Some(repair_operation.clone()),
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(account_a_profile),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .expect(
        "writer-conflict repair_required must self-heal from Hmux's completed replacement chain",
    );

    let receipt_json = serde_json::to_value(converged).unwrap();
    assert_eq!(receipt_json["selectionRevision"], 2);
    assert_eq!(
        receipt_json["authority"]["authority"]["binding"]["sessionId"],
        "session-live-final"
    );
    let superseded = state
        .store
        .agent_runtime_transition(&repair_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(
        superseded
            .superseded_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
        Some(final_replacement_op.as_str())
    );
    let live_binding = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live_binding.binding.session_id, "session-live-final");
}

#[tokio::test]
async fn admitted_native_transition_handles_old_host_without_managed_replacement_journal() {
    let agent_id = AgentIdV1::new("old-host-no-replacement-journal-agent").unwrap();
    let (_root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let admitted_operation = OperationIdV1::new("admitted-old-host-op").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-old-host-key".into(),
            source: source_selection.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-next".into(),
                credential_generation: Some("gen-next".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    // Old Host did not write any managed_replace_current_v1 journal or .recovery directory.
    assert!(
        !state
            .hmux_identity
            .discovery_root
            .join(".recovery")
            .exists()
    );
    {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        assert!(
            !agent_runtime_native_rehost::request::publish_completed_successor_locked(
                &state,
                &source_selection,
                &source_authority,
            )
            .await
            .expect("missing journal from an old Host must report NotFound, not error"),
            "missing journal must not invent a successor"
        );
    }

    // Applying a conflicting target fails cleanly with conflict and leaves the
    // Admitted transition intact at rev 1 (never advancing to RepairRequired).
    let error = agent_runtime_transition_apply::apply(
        &state,
        "old-host-different-target",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_transition_conflict", "{error:?}");
    let still_admitted = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        still_admitted.state,
        AgentRuntimeTransitionStateV1::Admitted
    );
    assert_eq!(still_admitted.journal_revision, 1);
    assert!(still_admitted.target_failure.is_none());

    // The same holds when parked in RepairRequired(hmux_managed_conversation_writer_conflict)
    // under an old Host that never wrote managed_replace_current_v1.
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            expected_journal_revision: still_admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();
    {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        assert!(
            !agent_runtime_native_rehost::request::publish_completed_successor_locked(
                &state,
                &source_selection,
                &source_authority,
            )
            .await
            .expect("missing journal during RepairRequired must report NotFound cleanly"),
        );
    }
}

#[tokio::test]
async fn admitted_native_transition_fails_closed_on_mismatched_managed_replacement_payload() {
    use sha2::{Digest, Sha256};

    let agent_id = AgentIdV1::new("mismatched-replacement-payload-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-tampered-live".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    let default_env = provider_credential_profile::native_provider_state_environment(
        &ProviderIdV1::new("claude").unwrap(),
        None,
    )
    .unwrap();
    let replacement_op = record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-tampered-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: default_env,
        },
    );
    let created_after_registration_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    write_ready_hmux_session_with_created_ms(
        &state,
        &live_session,
        "conversation-1",
        Some(created_after_registration_ms),
    );

    // Corrupt canonicalPayload in the Host's journal record while keeping the
    // successor index intact to simulate an incompatible/mismatched payload.
    let digest = format!("{:x}", Sha256::digest(replacement_op.as_bytes()));
    let record_path = state
        .hmux_identity
        .discovery_root
        .join(".recovery")
        .join(format!("operation_{}.json", &digest[..32]));
    let mut record: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
    record["operation_checkpoint"]["canonicalPayload"] =
        json!("{\"unexpected\":\"future-host-shape\"}");
    fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();

    let admitted_operation = OperationIdV1::new("admitted-mismatched-payload-op").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-mismatched-payload-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-next".into(),
                credential_generation: Some("gen-next".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let error = agent_runtime_transition_apply::apply(
        &state,
        "retry-on-mismatched-payload",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code, "agent_runtime_native_rehost_unavailable",
        "{error:?}"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::RetrySame);
    assert_eq!(
        error.details.as_ref().and_then(|d| d.get("stage")),
        Some(&json!("receipt_read")),
        "{error:?}"
    );
    // The Admitted transition stays untouched at rev 1 and never enters RepairRequired.
    let still_admitted = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        still_admitted.state,
        AgentRuntimeTransitionStateV1::Admitted
    );
    assert_eq!(still_admitted.journal_revision, 1);
    assert!(still_admitted.target_failure.is_none());
}

#[tokio::test]
async fn admitted_native_transition_refuses_empty_observed_environment_for_credential_provider() {
    let agent_id = AgentIdV1::new("empty-env-credential-refusal-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("account-a".into()),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let dir_a = accounts.join("claude-account-a");
    fs::create_dir(&dir_a).unwrap();
    fs::set_permissions(&dir_a, fs::Permissions::from_mode(0o700)).unwrap();
    let account_a = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let account_a_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-a".into(),
        credential_generation: Some(account_a.credential_generation.clone()),
    };
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: account_a_profile.clone(),
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-empty-env-live".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    // Record a replacement with an EMPTY ProviderStateEnvironment (neither
    // default state-root removals nor any registered profile's exact env).
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-empty-env-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: hmux_client::ProviderStateEnvironment::default(),
        },
    );
    let created_after_registration_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    write_ready_hmux_session_with_created_ms(
        &state,
        &live_session,
        "conversation-1",
        Some(created_after_registration_ms),
    );

    let admitted_operation = OperationIdV1::new("admitted-empty-env-op").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-empty-env-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: account_a_profile.clone(),
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(
                    dure_app::AgentSpawnModelSelectionV1::parse("claude-opus-4-6").unwrap(),
                ),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let error = agent_runtime_transition_apply::apply(
        &state,
        "refuse-empty-env-converge",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(account_a_profile.clone()),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code, "agent_runtime_native_rehost_conflict",
        "{error:?}"
    );
    assert_eq!(
        error.details.as_ref().and_then(|d| d.get("stage")),
        Some(&json!("credential_resolution")),
        "{error:?}"
    );
    assert_eq!(
        error.details.as_ref().and_then(|d| d.get("cause")),
        Some(&json!("provider_credential_profile_unavailable")),
        "{error:?}"
    );
    // Selection stays on account-a (never silently downgraded to ProviderDefault)
    // and the Admitted transition stays untouched at rev 1.
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 1);
    assert_eq!(selection.execution_profile, account_a_profile);
    let still_admitted = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        still_admitted.state,
        AgentRuntimeTransitionStateV1::Admitted
    );
    assert_eq!(still_admitted.journal_revision, 1);
}

#[tokio::test]
async fn converged_account_switch_apply_replays_idempotently_with_pre_convergence_fences() {
    use hmux_client::{
        MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
        ManagedStopBrokerResponse,
    };

    let agent_id = AgentIdV1::new("converged-apply-replay-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("account-a".into()),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let fake_provider = root.path().join("claude-fixture");
    write_fixture_executable(&fake_provider, "#!/bin/sh\nexit 0\n");
    let settings_file = root.path().join("managed-claude-settings.json");
    fs::write(&settings_file, b"{}\n").unwrap();
    fs::set_permissions(&settings_file, fs::Permissions::from_mode(0o600)).unwrap();
    state.agent_providers = Arc::new(provider_extension::test_integrated_provider_registry(
        "claude",
        fake_provider.to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: settings_file.to_str().unwrap().into(),
        },
        None,
    ));
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    for dir in ["claude-account-a", "claude-account-b"] {
        let path = accounts.join(dir);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let account_a = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let account_b = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "claude-account-b".into(),
            },
        )
        .await
        .unwrap();
    let account_a_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-a".into(),
        credential_generation: Some(account_a.credential_generation.clone()),
    };
    let account_b_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some(account_b.credential_generation.clone()),
    };
    let account_a_env = state
        .credential_profiles
        .prepare_for_launch(&ProviderIdV1::new("claude").unwrap(), &account_a_profile)
        .await
        .unwrap()
        .environment();

    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: account_a_profile.clone(),
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );

    let repair_operation = OperationIdV1::new("stuck-replay-writer-conflict").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            idempotency_key: "stuck-replay-writer-conflict-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: account_b_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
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
            operation_id: repair_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-live-replay".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-live-replay-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: account_a_env,
        },
    );
    let created_after_registration_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&ready_hmux_session_json(
            &live_session,
            "conversation-1",
            Some(created_after_registration_ms),
            Some(1),
        ))
        .unwrap(),
    )
    .unwrap();

    // Make stop_exact fail retryably so the first apply converges rev 1 -> 2,
    // admits the rev 2 -> 3 transition, and returns retryable before commit.
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let reconcile_refused = ManagedStopBrokerResponse::refused(
        "hmux_managed_stop_intent_not_found",
        "no prior stop intent",
    );
    let payload = serde_json::to_vec(&reconcile_refused).unwrap();
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend(payload);
    fs::write(format!("{}.reconcile", runtime.display()), frame).unwrap();
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\ncat >/dev/null\ncase \"$2\" in\n  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.reconcile\" ;;\n  {MANAGED_STOP_BROKER_SUBCOMMAND}) exit 75 ;;\n  *) exit 64 ;;\nesac\n"
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);

    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: Some(repair_operation.clone()),
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(account_b_profile.clone()),
        target_launch_selection: None,
        target_provider_id: None,
    };
    let first_error =
        agent_runtime_transition_apply::apply(&state, "converged-switch-attempt-1", body.clone())
            .await
            .unwrap_err();
    assert_eq!(
        first_error.code, "agent_runtime_stop_outcome_unknown",
        "{first_error:?}"
    );
    let admitted_after_converge = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .expect("apply must have converged to rev 2 and admitted the account-b transition");
    assert_eq!(admitted_after_converge.intent.source.revision, 2);
    assert_eq!(
        admitted_after_converge.state,
        AgentRuntimeTransitionStateV1::Admitted
    );

    // Replaying the exact same attempt_id + pre-convergence fences must pass
    // validate_replay and re-drive the admitted rev-2 transition (hitting stop
    // again, NOT failing with transition_conflict or idempotency_conflict).
    let replay_error =
        agent_runtime_transition_apply::apply(&state, "converged-switch-attempt-1", body.clone())
            .await
            .unwrap_err();
    assert_eq!(
        replay_error.code, "agent_runtime_stop_outcome_unknown",
        "exact replay after convergence must re-drive, not conflict: {replay_error:?}"
    );

    // Omitting expected_operation_id while keeping pre-convergence rev 1 also
    // validates cleanly against the native rehost receipt at rev 2.
    let mut no_op_body = body.clone();
    no_op_body.expected_operation_id = None;
    let no_op_replay =
        agent_runtime_transition_apply::apply(&state, "converged-switch-attempt-1", no_op_body)
            .await
            .unwrap_err();
    assert_eq!(
        no_op_replay.code, "agent_runtime_stop_outcome_unknown",
        "{no_op_replay:?}"
    );

    // Wrong source revision or wrong expected_operation_id must still fail.
    let mut wrong_rev = body.clone();
    wrong_rev.expected_source_revision = Some(99);
    let wrong_rev_error =
        agent_runtime_transition_apply::apply(&state, "converged-switch-attempt-1", wrong_rev)
            .await
            .unwrap_err();
    assert_eq!(
        wrong_rev_error.code, "agent_runtime_transition_conflict",
        "{wrong_rev_error:?}"
    );

    let mut wrong_op_old_rev = body.clone();
    wrong_op_old_rev.expected_operation_id =
        Some(OperationIdV1::new("unrelated-operation").unwrap());
    let wrong_op_old_rev_error = agent_runtime_transition_apply::apply(
        &state,
        "converged-switch-attempt-1",
        wrong_op_old_rev,
    )
    .await
    .unwrap_err();
    assert_eq!(
        wrong_op_old_rev_error.code, "agent_runtime_transition_conflict",
        "{wrong_op_old_rev_error:?}"
    );

    let mut wrong_op_new_rev = body;
    wrong_op_new_rev.expected_source_revision = Some(2);
    wrong_op_new_rev.expected_operation_id =
        Some(OperationIdV1::new("unrelated-operation").unwrap());
    let wrong_op_new_rev_error = agent_runtime_transition_apply::apply(
        &state,
        "converged-switch-attempt-1",
        wrong_op_new_rev,
    )
    .await
    .unwrap_err();
    assert_eq!(
        wrong_op_new_rev_error.code, "agent_runtime_transition_idempotency_conflict",
        "{wrong_op_new_rev_error:?}"
    );
}

#[tokio::test]
async fn hibernate_and_discard_do_not_bypass_source_fences_after_hmux_replacement() {
    let agent_id = AgentIdV1::new("hibernate-discard-fence-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-replaced-live".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    let default_env = provider_credential_profile::native_provider_state_environment(
        &ProviderIdV1::new("codex").unwrap(),
        None,
    )
    .unwrap();
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-live-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: default_env,
        },
    );
    // Source exited; live replacement session is Ready and idle.
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", source_session.session_id)),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": source_session.session_id,
            "workspace_id": source_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "exited",
            "provider_id": "codex",
            "runner_principal": source_session.runner_principal,
            "runner_instance": source_session.runner_instance,
            "channel_epoch": source_session.channel_epoch,
            "host_instance_id": source_session.host_instance_id,
            "terminal_epoch": source_session.terminal_epoch,
            "output_seq": "9",
            "health": "exited",
            "agentRuntimeState": null,
            "providerConversationIdentity": null,
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", live_session.session_id)),
        serde_json::to_vec(&ready_hmux_session_json(
            &live_session,
            "conversation-1",
            None,
            Some(1),
        ))
        .unwrap(),
    )
    .unwrap();

    // Deferred hibernation pinned to the exited gen-1 source must NOT converge
    // onto gen-2 or hibernate gen-2 under gen-1's ObservedIdleV1 fence.
    let hibernate_error = agent_runtime_transition_apply::deferred::hibernate(
        &state,
        "hibernate-after-replacement",
        agent_runtime_transition_apply::deferred::HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            expected_source_revision: 1,
            wake_after_stop: false,
            scheduled_work_holds: false,
            expected_idle: Some(agent_runtime_transition_apply::deferred::ObservedIdleV1 {
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: source_authority.clone(),
                },
                runtime_revision: 1,
                observed_through_output_seq: 9,
            }),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        hibernate_error.code, "agent_runtime_source_busy",
        "hibernate must refuse the exited replaced source rather than converging onto gen-2: {hibernate_error:?}"
    );
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none(),
        "hibernate must not admit a deferred transition for gen-2"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );

    // Discard with expected_source_revision=1 may heal the stale rev-1 binding
    // onto rev-2, but must then reject with agent_runtime_transition_conflict
    // instead of force-stopping the freshly replaced gen-2 session.
    let discard_error = agent_runtime_transition_apply::apply(
        &state,
        "discard-after-replacement",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        discard_error.code, "agent_runtime_transition_conflict",
        "{discard_error:?}"
    );
    let healed_selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(healed_selection.revision, 2);
    let healed_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(healed_authority.binding.session_id, live_session.session_id);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none(),
        "Discard must not admit a force-stop transition against the replaced rev-2 session"
    );
}

#[tokio::test]
async fn repair_required_writer_conflict_with_source_close_falls_through_to_replacement() {
    let agent_id = AgentIdV1::new("repair-with-source-close-agent").unwrap();
    let (root, mut state, launcher, _, _) = fixture_with_source_launch_authority(
        vec![LaunchOutcome::Fail("fixture_retryable_launch_failed")],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let (source_selection, _close_operation) =
        stop_native_runtime(&state, &agent_id, "closed-source-before-repair").await;
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );

    // Park a RepairRequired(writer_conflict) reopen transition while the
    // stopped-source close is still effective (source_close: Some(_)).
    let repair_operation = OperationIdV1::new("reopen-writer-conflict-repair").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            idempotency_key: "reopen-writer-conflict-repair-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 40,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    // Reopening a stopped source admits directly in SourceStopped state.
    assert_eq!(admitted.state, AgentRuntimeTransitionStateV1::SourceStopped);
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 60,
        })
        .await
        .unwrap();

    // Even when a completed managed replacement record exists for the old
    // closed source, apply must NOT attempt native rehost convergence (which
    // would fail with conflict because source_close is present). Instead it
    // must fall through to replacement::admit_replacement.
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-unrelated-replaced".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    let default_env = provider_credential_profile::native_provider_state_environment(
        &ProviderIdV1::new("codex").unwrap(),
        None,
    )
    .unwrap();
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-unrelated-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: default_env,
        },
    );
    write_ready_hmux_session(&state, &live_session, "conversation-1");

    let error = agent_runtime_transition_apply::apply(
        &state,
        "reopen-replacement-attempt-1",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: Some(repair_operation.clone()),
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code, "fixture_retryable_launch_failed",
        "stopped-source RepairRequired must fall through to replacement::admit_replacement and reach target launch: {error:?}"
    );
    assert_eq!(launcher.requests().len(), 1);
    let replacement = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .expect("replacement transition must have been admitted");
    assert_eq!(
        replacement.predecessor_operation_id.as_ref(),
        Some(&repair_operation)
    );
    let prior = state
        .store
        .agent_runtime_transition(&repair_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prior.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(
        prior.superseded_by_operation_id.as_ref(),
        Some(&replacement.intent.operation_id)
    );
}

#[tokio::test]
async fn rotated_credential_after_managed_replacement_stays_unclaimed_and_is_not_already_selected()
{
    let agent_id = AgentIdV1::new("rotated-cred-after-replace-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("account-a".into()),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let fake_provider = root.path().join("claude-fixture");
    write_fixture_executable(&fake_provider, "#!/bin/sh\nexit 0\n");
    let settings_file = root.path().join("managed-claude-settings.json");
    fs::write(&settings_file, b"{}\n").unwrap();
    fs::set_permissions(&settings_file, fs::Permissions::from_mode(0o600)).unwrap();
    state.agent_providers = Arc::new(provider_extension::test_integrated_provider_registry(
        "claude",
        fake_provider.to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: settings_file.to_str().unwrap().into(),
        },
        None,
    ));
    make_fixture_mutation_authority(&mut state);
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let dir_a = accounts.join("claude-account-a");
    fs::create_dir(&dir_a).unwrap();
    fs::set_permissions(&dir_a, fs::Permissions::from_mode(0o700)).unwrap();
    let account_a = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let account_a_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-a".into(),
        credential_generation: Some(account_a.credential_generation.clone()),
    };
    let account_a_env = state
        .credential_profiles
        .prepare_for_launch(&ProviderIdV1::new("claude").unwrap(), &account_a_profile)
        .await
        .unwrap()
        .environment();

    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: account_a_profile.clone(),
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let repair_operation = OperationIdV1::new("rotated-cred-writer-conflict").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            idempotency_key: "rotated-cred-writer-conflict-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: account_a_profile.clone(),
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(
                    dure_app::AgentSpawnModelSelectionV1::parse("claude-opus-4-6").unwrap(),
                ),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 20,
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
            operation_id: repair_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: repair_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-predating-rotation".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-predating-rotation-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: account_a_env,
        },
    );
    // Replacement Host was created BEFORE account-a's current registration/rotation
    // timestamp, so it cannot prove account-a's current credential_generation.
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&ready_hmux_session_json(
            &live_session,
            "conversation-1",
            Some(1),
            Some(1),
        ))
        .unwrap(),
    )
    .unwrap();

    let result = agent_runtime_transition_apply::apply(
        &state,
        "apply-rotated-account-a",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: Some(repair_operation),
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: Some(account_a_profile.clone()),
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await;
    assert!(
        result.is_err(),
        "must not treat an older pre-rotation replacement as AlreadySelected for the rotated credential"
    );
    // The converged rev-2 selection must keep credential_generation = None, and
    // apply must have admitted a rev-2 -> rev-3 transition targeting Some(gen).
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 2);
    assert_eq!(
        selection.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-a".into(),
            credential_generation: None,
        }
    );
    let active = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .expect("rotated credential request must admit a transition instead of AlreadySelected");
    assert_eq!(active.intent.source.revision, 2);
    assert_eq!(active.intent.target_execution_profile, account_a_profile);
}

#[tokio::test]
async fn stop_source_retains_source_when_replacement_completes_during_stop_exact() {
    use hmux_client::{
        MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
        ManagedStopBrokerResponse, ManagedStopConversationFence, ManagedStopOutcome,
        ManagedStopQuiescenceFence, ManagedStopReceipt, ManagedStopRequest,
    };
    use sha2::{Digest, Sha256};

    let agent_id = AgentIdV1::new("stop-source-toctou-agent").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source_selection.provider_id,
    );
    let live_session = WorkflowSessionGenerationV1 {
        session_id: "session-replaced-during-stop".into(),
        workspace_id: source_authority.runtime_workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "live-runner".into(),
        channel_epoch: "1".into(),
        host_instance_id: "live-host".into(),
        terminal_epoch: "live-terminal".into(),
    };
    let default_env = provider_credential_profile::native_provider_state_environment(
        &ProviderIdV1::new("codex").unwrap(),
        None,
    )
    .unwrap();
    record_managed_replacement_completion(
        &state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "create-source-0",
            source: &source_session,
            target_create_key: "create-toctou-1",
            target: &live_session,
            conversation_id: "conversation-1",
            provider_cwd: root.path(),
            permission_mode: HmuxPermissionMode::BypassApprovals,
            provider_state_environment: default_env,
        },
    );

    // Inspection observes source_session as Ready/idle before replacement,
    // while stop_exact returns AlreadyExited because Hmux replaced it in flight.
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&ready_hmux_session_json(
            &source_session,
            "conversation-1",
            None,
            Some(1),
        ))
        .unwrap(),
    )
    .unwrap();

    let admitted_operation = OperationIdV1::new("admitted-toctou-stop").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "admitted-toctou-stop-key".into(),
            source: source_selection.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let stop_digest = Sha256::digest(
        format!(
            "dure-agent-runtime-quiescent-stop/v1\0{}\01\09",
            admitted_operation.as_str()
        )
        .as_bytes(),
    );
    let stop_id = format!("runtime-stop-{stop_digest:x}");
    let stop_request = ManagedStopRequest::new(
        stop_id,
        &source_authority.binding.session_id,
        &source_authority.runtime_workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &source_authority.runner_principal,
            &source_authority.runner_instance,
            source_authority.channel_epoch.parse().unwrap(),
            &source_authority.host_instance_id,
            &source_authority.terminal_epoch,
        )
    })
    .and_then(|request| {
        request.with_expected_conversation(
            ManagedStopConversationFence::new("codex", Some("conversation-1".into())).unwrap(),
        )
    })
    .and_then(|request| {
        request.with_expected_quiescence(
            ManagedStopQuiescenceFence::new(&source_authority.terminal_epoch, 1, 9).unwrap(),
        )
    })
    .unwrap();
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let calls_file = root.path().join("stop-toctou.calls");
    for (suffix, response) in [
        (
            "reconcile",
            ManagedStopBrokerResponse::refused(
                "hmux_managed_stop_intent_not_found",
                "no prior stop intent",
            ),
        ),
        (
            "stop",
            ManagedStopBrokerResponse::Completed(Box::new(
                ManagedStopReceipt::from_request(
                    &stop_request,
                    ManagedStopOutcome::AlreadyExited,
                    "replaced-during-stop",
                )
                .unwrap(),
            )),
        ),
    ] {
        let payload = serde_json::to_vec(&response).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        fs::write(format!("{}.{}", runtime.display(), suffix), frame).unwrap();
    }
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$2\" >> '{}'\ncase \"$2\" in\n  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.reconcile\" ;;\n  {MANAGED_STOP_BROKER_SUBCOMMAND}) exec cat \"$0.stop\" ;;\n  *) exit 64 ;;\nesac\n",
            calls_file.display(),
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);

    {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        let outcome = agent_runtime_transition_apply::drive_locked(&state, admitted)
            .await
            .unwrap();
        assert!(
            matches!(
                outcome,
                agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)
            ),
            "stop_exact returning AlreadyExited after concurrent replacement must retain source, got {outcome:?}"
        );
    }
    let calls = fs::read_to_string(&calls_file).unwrap();
    assert!(
        calls.contains(MANAGED_STOP_BROKER_SUBCOMMAND),
        "test must exercise stop_exact path: {calls}"
    );
    let recorded = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        recorded.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );

    // If the source manifest is also gone (DescriptorUnavailable after
    // tombstone cleanup) while .recovery records the replacement, stop_source
    // must likewise return SourceRetained instead of retrying indefinitely.
    let hmux_missing = root.path().join("hmux-descriptor-unavailable");
    write_fixture_executable(&hmux_missing, "#!/bin/sh\nexit 1\n");
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux_missing,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let second_operation = OperationIdV1::new("admitted-missing-tombstone").unwrap();
    let second = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: second_operation.clone(),
            idempotency_key: "admitted-missing-tombstone-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 30,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        let outcome = agent_runtime_transition_apply::drive_locked(&state, second)
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)
        ));
    }
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&second_operation)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );
}
