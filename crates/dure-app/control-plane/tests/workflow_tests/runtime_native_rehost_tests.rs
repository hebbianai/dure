use std::fs;

use agent_orchestration::domain::InteractionTarget;
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseIntentV1, AgentRuntimeCloseStateV1, AgentRuntimeCloseStore,
    AgentRuntimeReplacementAuthorityUpdateV1, AgentRuntimeReplacementAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentTimelineEpochV1, AgentTimelineStore, DispatchIdV1, DomainStore, OperationIdV1,
    ProviderIdV1, ProviderPermissionModeV1, RuntimeKindIdV1, TaskIdV1, WorkflowSessionGenerationV1,
    WorkflowStore, WorkspaceIdV1,
};
use dure_app_sqlite::{
    OrchestrationDispatchGenerationV1, OrchestrationDispatchSessionRebindRequestV1,
};
use dure_control_plane::test_support::*;
use hmux_client::PermissionMode as HmuxPermissionMode;
use serde_json::{Value, json};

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

async fn assert_rehost_state_rejected(state: &Service, agent_id: &str) {
    let error = try_native_rehost(state, rejected_state_body(agent_id))
        .await
        .unwrap_err();
    assert_eq!(error, "agent_runtime_native_rehost_conflict");
}

async fn initialize_structured_agent(
    state: &Service,
    agent_id: &str,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    let agent_id = AgentIdV1::new(agent_id).unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store()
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
        .store()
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
        .store()
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    (selection, binding)
}

async fn commit_native_runtime_transition(
    state: &Service,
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
        .store()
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

#[tokio::test]
async fn native_rehost_rejects_unmanaged_structured_transitioning_and_closed_states() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert_rehost_state_rejected(&state, "coordinator-1").await;

    initialize_structured_agent(&state, "structured-rehost-agent").await;
    assert_rehost_state_rejected(&state, "structured-rehost-agent").await;

    let (transitioning, transitioning_binding) =
        initialize_structured_agent(&state, "transitioning-rehost-agent").await;
    state
        .store()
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
        .store()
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
    let (_root, state, _, _) = fixture_with_source_launch_authority(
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
        .store()
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store()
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
        .store()
        .create_agent_interaction(&failed_binding)
        .await
        .unwrap();
    let failed_operation = OperationIdV1::new("failed-native-resume-transition").unwrap();
    let admitted = state
        .store()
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
        .store()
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
        .store()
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
    let response = resume_native(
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
        .store()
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
        .store()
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
    let (_root, state, _, _) = fixture_with_source_launch_authority(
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

    let response = resume_native(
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
    )
    .await
    .unwrap();

    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "native-resume-after-close",
    );
    assert!(
        state
            .store()
            .effective_agent_runtime_close(&AgentIdV1::new("native-resume-closed-agent").unwrap())
            .await
            .unwrap()
            .is_none(),
    );
    let historical_close = state
        .store()
        .agent_runtime_close(&close_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(historical_close.state, AgentRuntimeCloseStateV1::Stopped);
}

#[tokio::test]
async fn native_runtime_transition_commit_atomically_moves_the_hidden_reporting_dispatch() {
    let agent_id = AgentIdV1::new("native-transition-dispatch-agent").unwrap();
    let (root, state, launcher, prompt_deliverer) = fixture_with_source_launch_authority(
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
        .store()
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store()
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
        .store()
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
        .store()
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
        .store()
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
            .store()
            .advance_agent_runtime_transition(&commit_request)
            .await
            .is_err()
    );
    assert_eq!(
        state
            .store()
            .agent_runtime_selection(&source.agent_id)
            .await
            .unwrap(),
        Some(source.clone())
    );
    assert_eq!(
        state
            .store()
            .agent_runtime_transition(&started.intent.operation_id)
            .await
            .unwrap(),
        Some(started.clone())
    );
    assert_eq!(
        state
            .store()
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
        .store()
        .advance_agent_runtime_transition(&commit_request)
        .await
        .unwrap();

    assert_eq!(
        state
            .store()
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
        .store()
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
        .store()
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
            .store()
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
    let (root, state, launcher, prompt_deliverer) = fixture_with_source_launch_authority(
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
        .store()
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store()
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
        .store()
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
        .store()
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
        .store()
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
    let runtime_error = try_invoke_orchestration(
        &state,
        "native-transition-chain-runtime-kind-fence",
        "dispatch.session.reconcile-rehost",
        reconcile_body.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(runtime_error, "orchestration_generation_conflict");
    sqlx::query("UPDATE workflow_dispatches SET runtime_kind_id = 'runtime.hmux'")
        .execute(&fence_pool)
        .await
        .unwrap();
    sqlx::query("UPDATE workflow_runs SET coordinator_binding_generation = 4")
        .execute(&fence_pool)
        .await
        .unwrap();
    let authority_error = try_invoke_orchestration(
        &state,
        "native-transition-chain-run-authority-fence",
        "dispatch.session.reconcile-rehost",
        reconcile_body.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(authority_error, "orchestration_generation_conflict");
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
        let (root, state, _, _) = fixture_with_source_launch_authority(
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
        let stale_operation_id = exact_hmux_rehost_operation_id(&state, &source, &target)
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
            .store()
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
                .store()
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
            .store()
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
                .store()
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
        .store()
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
        .store()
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
    let runtime_error = try_invoke_orchestration(
        &state,
        "pty-rehost-runtime-kind-fence",
        "dispatch.session.reconcile-rehost",
        reconcile_body.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(runtime_error, "orchestration_generation_conflict");
    assert_eq!(
        state
            .store()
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
    let current_error = try_invoke_orchestration(
        &state,
        "pty-current-runtime-kind-fence",
        "dispatch.session.reconcile-rehost",
        reconcile_body,
    )
    .await
    .unwrap_err();
    assert_eq!(current_error, "orchestration_generation_conflict");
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
async fn committed_native_transition_reads_stable_after_its_conversation_continues() {
    const RESUMED: &str = "account-switch-resumed-conversation";
    const CONTINUED: &str = "account-switch-continued-conversation";
    let agent_id = AgentIdV1::new("continued-after-switch-agent").unwrap();
    let (_root, state, _launcher, _prompt_deliverer) = fixture_with_source_launch_authority(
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
        .store()
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store()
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
        .store()
        .converge_agent_checkpoint_provider_conversation(&target_authority, CONTINUED)
        .await
        .unwrap();

    let observation = inspect_runtime(&state, agent_id)
        .await
        .expect("a stable read must follow the conversation its Host verified");
    let observation = serde_json::to_value(observation).unwrap();
    assert_eq!(observation["state"], "stable");
    assert_eq!(observation["receipt"]["providerConversationRef"], CONTINUED);
}

#[tokio::test]
async fn native_resume_supersedes_an_admitted_native_transition() {
    let agent_id = AgentIdV1::new("native-resume-admitted-agent").unwrap();
    let (_root, state, _, _) = fixture_with_source_launch_authority(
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
        .store()
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();
    let source_authority = state
        .store()
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let admitted_operation = OperationIdV1::new("admitted-native-switch").unwrap();
    state
        .store()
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
    let response = resume_native(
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
    )
    .await
    .expect("exact resume must supersede an admitted transition instead of split-braining");
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        "session-exact-resume-1"
    );

    let retired = state
        .store()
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
