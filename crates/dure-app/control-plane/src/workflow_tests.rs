#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod interaction_progress;
pub(crate) mod new_agent_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod phone_new_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[path = "project_accounts_tests.rs"]
mod project_accounts_tests;
mod project_move_tests;
pub(crate) mod provider_move_tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use agent_orchestration::domain::{DecisionState, InteractionRecord, InteractionTarget};
use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1,
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStateV1, AgentRuntimeCloseStoppedTransitionV1, AgentRuntimeCloseStore,
    AgentRuntimeReplacementAuthorityUpdateV1, AgentRuntimeReplacementAuthorityV1,
    AgentRuntimeReplacementV1, AgentRuntimeSelectionV1, AgentRuntimeTargetFailureKindV1,
    AgentRuntimeTargetFailureV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentSpawnPermissionModeV1, AgentTimelineEpochV1, AgentTimelineStore,
    DELEGATE_ONCE_SCHEMA_VERSION_V1, DelegateOnceReceiptV1, DelegateOnceRequestV1, DomainStore,
    OperationIdV1, PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
    PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1, ProjectIdV1, ProjectRecordV1, ProviderIdV1,
    ProviderLaunchDefaultV1, ProviderLaunchDefaultsPutRequestV1, ProviderLaunchPermissionModeV1,
    ProviderPermissionModeV1, RuntimeKindIdV1, SCHEDULE_SCHEMA_VERSION_V1, ScheduleIdV1,
    SchedulePutRequestV1, ScheduleRunTemplateV1, SessionBindingRecordV1, WorkflowDispatchStateV1,
    WorkflowLimitMenuDismissOutcomeV1, WorkflowPromptActivityReceiptV1,
    WorkflowPromptActivityStateV1, WorkflowPromptDeliverer, WorkflowPromptDeliveryEvidenceV1,
    WorkflowPromptDeliveryFailureV1, WorkflowPromptDeliveryFutureV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowPromptDeliveryStateV1,
    WorkflowSessionGenerationV1, WorkflowSessionLaunchFailureV1, WorkflowSessionLaunchFutureV1,
    WorkflowSessionLaunchRequestV1, WorkflowStore, WorkspaceIdV1, WorkspaceRecordV1,
};
use hmux_client::{
    MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt,
    ManagedStopBrokerResponse, ManagedStopConversationFence, ManagedStopOutcome,
    ManagedStopQuiescenceFence, ManagedStopReceipt, ManagedStopRequest,
    PermissionMode as HmuxPermissionMode, ProcessDescriptor, ProviderStateEnvironment,
    recovery_journal::managed_create_ledger::{ManagedCreateLedgerState, reserve},
};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::sync::{Notify, Semaphore};

use super::*;
use crate::fixture_executable::write_fixture_executable;
use crate::service_fixture::{invoke_fixture_orchestration as invoke_orchestration, *};
use convergence::{HANG_DEADLINE, clock_advances, eventually};

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod admitted_login_check_tests;
mod agent_conversation_activity_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_conversation_history_tests;
mod agent_conversation_recovery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_goal_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_lifecycle_tests;
mod agent_manager_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_mute_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_name_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod agent_read_tests;
pub(crate) mod agent_recovery_tests;
mod agent_stake_tests;
mod child_limit_stop_tests;
pub(crate) mod child_result_delivery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod child_result_policy_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod claude_goal_smoke;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod client_link_delivery_tests;
mod client_link_tests;
mod client_outbox_tests;
mod convergence;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod conversation_lookup_tests;
mod conversation_resume_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod deliver_input_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod desktop_operations_tests;
mod dispatch_stop_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod event_canary_tests;
mod first_prompt_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod gateway_relay_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod graph_runtime_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod heavy_turn_tests;
pub(super) mod hmux_query;
mod inbox_digest_tests;
mod kept_notice_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod lead_limit_notice_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod mail_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod managed_create_reconcile_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod managed_rehost_sweep_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod message_sender_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod native_default_profile_tests;
mod native_group_limit_tests;
mod native_limit_dialog_tests;
mod native_passing_fault_tests;
mod native_session_lookup_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod notice_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod notice_versions_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod orchestration_completion_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod orchestration_interaction_answer_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod orchestration_interaction_open_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod orchestration_observation_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod phone_hub_authority_tests;
mod phone_hub_chat_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod phone_hub_seat_tests;
mod phone_resume_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod prompt_recovery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod pull_request_claim_tests;
mod real_hmux;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod refused_start_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod reread_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod run_conversation_observation_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_close_recovery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_close_retirement_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_close_successor_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_idle_policy_tests;
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
mod runtime_native_rehost_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_preflight_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_recovery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_stop_disposition_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_conversation_tests;
mod runtime_transition_deferred_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_fresh_tests;
mod runtime_transition_hmux_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_in_place_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_noop_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_repair_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod runtime_transition_resume_tests;
pub(crate) mod schedule_runtime_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod secret_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_children_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_destination_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_host_check_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_parent_agent_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_parent_claim_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod spawn_send_delivery_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod storage_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod storage_warning_tests;
mod team_personal_files_tests;
mod team_personal_phone_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod team_personal_route_tests;
mod team_personal_tests;
mod terminal_inbox_tests;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod work_claim_tests;
mod worktree_trust;

/// What the backend answers for the start of the runtime the Agent is on
/// (#3249): its cause and its time. It is written beside the start, so this
/// waits for it.
async fn last_start(state: &ServiceState, agent_id: &AgentIdV1) -> (String, i64) {
    let read = async || {
        let observed = agent_runtime_projection::read_from(&state.store, agent_id).await;
        let Ok(agent_runtime_projection::AgentRuntimeObservedV1::Stable { authority, .. }) =
            observed
        else {
            return None;
        };
        agent_last_start::read(&state.store, agent_id, &authority).await
    };
    eventually(async || read().await.is_some())
        .await
        .expect("nothing says what started the Agent");
    let start = serde_json::to_value(read().await.unwrap()).unwrap();
    let cause = start["cause"].as_str().unwrap().to_owned();
    (cause, start["atMs"].as_i64().unwrap())
}

const LEGACY_EXACT_CONVERSATION: &str = "conversation-legacy-exact";

fn legacy_source_authority_fixture() -> SourceLaunchAuthorityFixture {
    SourceLaunchAuthorityFixture {
        include_rehost_recipe: true,
        launch_reference: Some("codex-test".into()),
        launch_profile_directory_name: Some("codex-test".into()),
        conversation_id: Some(LEGACY_EXACT_CONVERSATION.into()),
        agent_provider_id: ProviderIdV1::new("codex").unwrap(),
        ..SourceLaunchAuthorityFixture::default()
    }
}

async fn register_legacy_test_credential(root: &TempDir, state: &ServiceState) {
    let accounts = root.path().join("accounts");
    dure_private_files::create_private_folders(&accounts).unwrap();
    let profile_directory = accounts.join("codex-test");
    dure_private_files::create_private_folders(&profile_directory).unwrap();
    let _profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "acc-test".into(),
                profile_directory_name: "codex-test".into(),
            },
        )
        .await
        .unwrap();
}

fn legacy_binding_body(root: &TempDir) -> BindingEnsureBody {
    BindingEnsureBody {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        session_id: "coordinator-session".into(),
        workspace_id: "coordinator-workspace".into(),
        display_name: "Coordinator".into(),
        worktree_path: root.path().to_string_lossy().into_owned(),
        stop_fence: HmuxStopFence {
            runner_principal: "coordinator-runner".into(),
            runner_instance: "coordinator-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "coordinator-host".into(),
            terminal_epoch: "coordinator-terminal".into(),
        },
    }
}

fn binding_ensure_request(
    state: &ServiceState,
    request_id: &str,
    body: &BindingEnsureBody,
) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: request_id.into(),
        operation: "agent_checkpoint.binding.ensure".into(),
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
            "schemaVersion": body.schema_version,
            "agentId": body.agent_id,
            "sessionId": body.session_id,
            "workspaceId": body.workspace_id,
            "displayName": body.display_name,
            "worktreePath": body.worktree_path,
            "stopFence": {
                "runnerPrincipal": body.stop_fence.runner_principal,
                "runnerInstance": body.stop_fence.runner_instance,
                "channelEpoch": body.stop_fence.channel_epoch,
                "hostInstanceId": body.stop_fence.host_instance_id,
                "terminalEpoch": body.stop_fence.terminal_epoch,
            },
        }),
        connection: None,
        input_origin: None,
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_exact_native_binding_recovers_without_inventing_credential_generation() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        legacy_source_authority_fixture(),
    )
    .await;
    register_legacy_test_credential(&root, &state).await;
    let binding = legacy_binding_body(&root);
    let agent_id = binding.agent_id.clone();

    let first = ensure_binding(&state, binding.clone()).await.unwrap();
    assert_eq!(first["identity"]["bindingGeneration"], 2);
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .expect("an exact legacy Hmux authority must become backend-managed");
    assert_eq!(
        selection.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert_eq!(
        selection.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-test".into(),
            credential_generation: None,
        }
    );
    assert_eq!(
        selection.permission_mode,
        ProviderPermissionModeV1::SkipPermissions
    );
    assert_eq!(selection.revision, 1);
    assert_eq!(selection.selected_by_operation_id, None);

    let second = ensure_binding(&state, binding.clone()).await.unwrap();
    assert_eq!(second, first);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap(),
        selection
    );
    let observation = agent_runtime_transition_apply::inspect(
        &state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
    let observation = serde_json::to_value(observation).unwrap();
    assert_eq!(observation["state"], "stable");
    assert_eq!(observation["receipt"]["selectionRevision"], 1);
    assert_eq!(
        observation["receipt"]["providerConversationRef"],
        LEGACY_EXACT_CONVERSATION
    );
    assert_eq!(
        observation["receipt"]["authority"]["authority"]["binding"]["providerConversationId"],
        LEGACY_EXACT_CONVERSATION
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.credential_reference_id.as_deref(),
        Some("acc-test")
    );
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some(LEGACY_EXACT_CONVERSATION)
    );
    assert_eq!(authority.binding.binding_generation, 2);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_rehost_binding_moves_the_hidden_dispatch_without_a_second_run() {
    let (root, state, launcher, prompt_deliverer, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        legacy_source_authority_fixture(),
    )
    .await;
    register_legacy_test_credential(&root, &state).await;
    let created = invoke_orchestration(
        &state,
        "run-create-before-legacy-rehost-adoption",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let source: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "coordinator-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "coordinator-instance-rehosted".into(),
        channel_epoch: "2".into(),
        host_instance_id: "coordinator-host-rehosted".into(),
        terminal_epoch: "coordinator-terminal-rehosted".into(),
    };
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
            "providerConversationIdentity": {
                "session_id": target.session_id,
                "workspace_id": target.workspace_id,
                "runner_principal": target.runner_principal,
                "runner_instance": target.runner_instance,
                "channel_epoch": target.channel_epoch,
                "host_instance_id": target.host_instance_id,
                "terminal_epoch": target.terminal_epoch,
                "provider_id": target.provider_id,
                "conversation_id": LEGACY_EXACT_CONVERSATION,
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let rehost_resolution_path = discovery_root.join("rehost-resolution.json");
    let rehost_resolution = json!({
        "schema": "hmux-managed-rehost-resolution-v1",
        "schemaVersion": 1,
        "state": "resolved",
        "operationIds": ["legacy-rehost-operation-1"],
        "sourceGeneration": source,
        "currentGeneration": target,
        "providerId": "codex",
        "permissionMode": "bypass_approvals",
    });
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&rehost_resolution).unwrap(),
    )
    .unwrap();
    let target_binding = BindingEnsureBody {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        session_id: target.session_id.clone(),
        workspace_id: target.workspace_id.clone(),
        display_name: "Coordinator".into(),
        worktree_path: root.path().to_string_lossy().into_owned(),
        stop_fence: HmuxStopFence {
            runner_principal: target.runner_principal.clone(),
            runner_instance: target.runner_instance.clone(),
            channel_epoch: target.channel_epoch.clone(),
            host_instance_id: target.host_instance_id.clone(),
            terminal_epoch: target.terminal_epoch.clone(),
        },
    };

    let binding_request =
        binding_ensure_request(&state, "legacy-rehost-binding-ensure", &target_binding);
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&target_binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let launch_count = launcher.requests().len();
    let delivery_count = prompt_deliverer.requests().len();
    let missing_launch_evidence = dispatch(&state, &binding_request).await.unwrap_err();
    assert_eq!(
        missing_launch_evidence.code,
        "agent_checkpoint_binding_launch_authority_unavailable"
    );
    assert_eq!(
        missing_launch_evidence.disposition,
        BackendFailureDispositionV1::RetrySame
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&target_binding.agent_id)
            .await
            .unwrap(),
        Some(source_authority.clone())
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&target_binding.agent_id)
            .await
            .unwrap(),
        None
    );
    complete_fixture_managed_rehost_create(
        &state,
        &source,
        &target,
        "coordinator-create-rehosted",
        HmuxPermissionMode::BypassApprovals,
    );
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&json!({
            "schema": "hmux-managed-rehost-resolution-v1",
            "schemaVersion": 1,
            "state": "not_found",
            "source": {
                "sessionId": source.session_id,
                "workspaceId": source.workspace_id,
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let unrelated_lineage = dispatch(&state, &binding_request).await.unwrap_err();
    assert_eq!(
        unrelated_lineage.code,
        "agent_checkpoint_binding_launch_authority_stale"
    );
    assert_eq!(
        unrelated_lineage.disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&target_binding.agent_id)
            .await
            .unwrap(),
        Some(source_authority.clone())
    );
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&json!({
            "schema": "hmux-managed-rehost-resolution-v1",
            "schemaVersion": 1,
            "state": "retry_required",
            "code": "hmux_managed_rehost_retry_required",
            "operationId": "legacy-rehost-operation-1",
            "source": {
                "sessionId": source.session_id,
                "workspaceId": source.workspace_id,
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let retry_required = dispatch(&state, &binding_request).await.unwrap_err();
    assert_eq!(
        retry_required.code,
        "agent_checkpoint_binding_launch_authority_unavailable"
    );
    assert_eq!(
        retry_required.disposition,
        BackendFailureDispositionV1::RetrySame
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&target_binding.agent_id)
            .await
            .unwrap(),
        Some(source_authority.clone())
    );
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&rehost_resolution).unwrap(),
    )
    .unwrap();
    let mut mismatched_resolution = rehost_resolution.clone();
    mismatched_resolution["permissionMode"] = json!("default");
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&mismatched_resolution).unwrap(),
    )
    .unwrap();
    let mismatch = dispatch(&state, &binding_request).await.unwrap_err();
    assert_eq!(
        mismatch.code,
        "agent_checkpoint_binding_launch_authority_stale"
    );
    assert_eq!(mismatch.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&target_binding.agent_id)
            .await
            .unwrap(),
        Some(source_authority.clone())
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&target_binding.agent_id)
            .await
            .unwrap(),
        None
    );
    fs::write(
        &rehost_resolution_path,
        serde_json::to_vec(&rehost_resolution).unwrap(),
    )
    .unwrap();
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_legacy_native_adoption_selection
        BEFORE INSERT ON agent_runtime_selections
        WHEN NEW.agent_id = 'coordinator-1'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected initial native selection');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let fault = dispatch(&state, &binding_request).await.unwrap_err();
    assert_eq!(fault.code, "agent_checkpoint_binding_store_failed");
    assert_eq!(fault.disposition, BackendFailureDispositionV1::RetrySame);
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&target_binding.agent_id)
            .await
            .unwrap(),
        Some(source_authority)
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&target_binding.agent_id)
            .await
            .unwrap(),
        None
    );
    let rolled_back = invoke_orchestration(
        &state,
        "legacy-rehost-context-after-rollback",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [source.clone(), target.clone()] }),
    )
    .await;
    assert_eq!(rolled_back["receipt"]["results"][0]["outcome"], "found");
    assert_eq!(
        rolled_back["receipt"]["results"][0]["context"],
        created["receipt"]["context"]
    );
    assert_eq!(rolled_back["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        rolled_back["receipt"]["results"][1]["error"]["details"]["disposition"],
        "unassigned"
    );
    sqlx::query("DROP TRIGGER fail_legacy_native_adoption_selection")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;

    let binding = dispatch(&state, &binding_request).await.unwrap();
    assert_eq!(binding["identity"]["bindingGeneration"], 2);
    let mut expected_context = created["receipt"]["context"].clone();
    expected_context["endpointFence"]["sessionIdentity"] =
        serde_json::to_value(orchestration_session_identity(&target).unwrap()).unwrap();
    let mut first_context = None;
    for attempt in 0..2 {
        let batch = invoke_orchestration(
            &state,
            &format!("legacy-rehost-context-batch-{attempt}"),
            "dispatch.context.get.batch",
            json!({ "schemaVersion": 1, "sessions": [target.clone()] }),
        )
        .await;
        assert_eq!(batch["receipt"]["results"][0]["outcome"], "found");
        assert_eq!(
            batch["receipt"]["results"][0]["context"]["target"],
            created["receipt"]["context"]["target"]
        );
        assert_eq!(
            batch["receipt"]["results"][0]["session"],
            serde_json::to_value(&target).unwrap()
        );
        let context = batch["receipt"]["results"][0]["context"].clone();
        assert_eq!(context, expected_context);
        assert_eq!(
            context["endpointFence"]["sessionIdentity"],
            serde_json::to_value(orchestration_session_identity(&target).unwrap()).unwrap()
        );
        match &first_context {
            Some(first) => assert_eq!(&context, first),
            None => first_context = Some(context),
        }
    }
    let selection = state
        .store
        .agent_runtime_selection(&target_binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let target_authority = state
        .store
        .agent_checkpoint_binding_authority(&target_binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 1);
    assert_eq!(selection.selected_by_operation_id, None);
    assert_eq!(target_authority.binding.binding_generation, 2);
    assert_eq!(
        WorkflowSessionGenerationV1::from_checkpoint_authority(
            &target_authority,
            &selection.provider_id,
        ),
        target
    );
    let opened = invoke_orchestration(
        &state,
        "legacy-rehost-open-message",
        "interaction.message.open.exact-session",
        json!({
            "schemaVersion": 1,
            "session": target.clone(),
            "expectedEndpointRef": expected_context["endpointFence"]["endpointRef"],
            "idempotencyKey": "legacy-rehost-open-message",
            "interactionId": "legacy-rehost-message-1",
            "title": "Report the rebound context",
            "descriptionMarkdown": "The rebound worker can report through its durable context.",
            "openedAtMs": 1_100,
        }),
    )
    .await;
    assert_eq!(opened["receipt"]["interaction"]["kind"], "message");
    assert_eq!(opened["receipt"]["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(
        opened["receipt"]["deliveries"][0]["endpoint"]["sessionIdentity"],
        expected_context["endpointFence"]["sessionIdentity"]
    );
    let after_message = invoke_orchestration(
        &state,
        "legacy-rehost-context-before-completion",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [target.clone()] }),
    )
    .await;
    let completion_context = &after_message["receipt"]["results"][0]["context"];
    let completion = invoke_orchestration(
        &state,
        "legacy-rehost-complete",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "legacy-rehost-complete",
            "messageId": "legacy-rehost-completion-message",
            "target": completion_context["target"],
            "expectedDispatchRevision": completion_context["dispatchRevision"],
            "completedBy": completion_context["participant"],
            "endpointFence": completion_context["endpointFence"],
            "audience": { "grants": [completion_context["coordinatorGrant"].clone()] },
            "completionCapability": completion_context["completionCapability"],
            "title": "Rebound reporting complete",
            "resultMarkdown": "The worker reported through the rebound context.",
            "completedAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(completion["receipt"]["dispatchState"], "completed");
    let stale_source = invoke_orchestration(
        &state,
        "legacy-rehost-stale-source-context",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [source] }),
    )
    .await;
    assert_eq!(stale_source["receipt"]["results"][0]["outcome"], "failed");
    assert_eq!(
        stale_source["receipt"]["results"][0]["error"]["details"]["disposition"],
        "stale_generation"
    );
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(root.path().join("domain.sqlite"))
            .read_only(true),
    )
    .await
    .unwrap();
    let run_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_runs WHERE contribution_id = 'workflow.existing-session-reporting'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(run_count, 1);
    pool.close().await;
    assert_eq!(launcher.requests().len(), launch_count);
    assert_eq!(prompt_deliverer.requests().len(), delivery_count + 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn fresh_backend_adopts_one_exact_legacy_runtime_with_its_bootstrap_identity() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        legacy_source_authority_fixture(),
    )
    .await;
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    for table in [
        "agent_checkpoint_binding_authorities",
        "session_bindings",
        "agents",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE agent_id = ?1"
        )))
        .bind(agent_id.as_str())
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
    // One Hmux runtime workspace may contain Agent worktrees below a different
    // project root; those paths describe layout, not checkpoint identity.
    let shared_project_root = root.path().join("shared-project-root");
    fs::create_dir_all(&shared_project_root).unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("hmux-project:coordinator-workspace").unwrap(),
            root_path: shared_project_root.to_string_lossy().into_owned(),
            display_name: "Shared runtime workspace".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    register_legacy_test_credential(&root, &state).await;
    let body = legacy_binding_body(&root);

    let first = ensure_binding(&state, body.clone()).await.unwrap();
    assert_eq!(first["identity"]["bindingGeneration"], 1);
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 1);
    assert_eq!(selection.selected_by_operation_id, None);
    assert_eq!(
        selection.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-test".into(),
            credential_generation: None,
        }
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.binding_generation, 1);
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some(LEGACY_EXACT_CONVERSATION)
    );
    assert_eq!(
        authority.binding.credential_reference_id.as_deref(),
        Some("acc-test")
    );
    let observation = serde_json::to_value(
        agent_runtime_transition_apply::inspect_projection(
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
    assert_eq!(
        observation["projectionContext"]["identity"],
        json!({
            "kind": "checkpoint_bootstrap",
            "runtimeWorkspaceId": "coordinator-workspace",
        })
    );
    assert_eq!(
        agent_runtime_transition_apply::runtime_workspace(&state, &selection)
            .await
            .unwrap(),
        ("coordinator-workspace".into(), root.path().to_path_buf())
    );

    assert_eq!(ensure_binding(&state, body).await.unwrap(), first);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap(),
        selection
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_native_selection_recovers_after_binding_only_crash() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        legacy_source_authority_fixture(),
    )
    .await;
    register_legacy_test_credential(&root, &state).await;
    let binding = legacy_binding_body(&root);
    let agent_id = binding.agent_id.clone();
    let mut binding_only_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    binding_only_authority.binding.credential_reference_id = Some("acc-test".into());
    binding_only_authority.binding.provider_conversation_id =
        Some(LEGACY_EXACT_CONVERSATION.into());
    binding_only_authority.binding.binding_generation = 2;
    binding_only_authority.binding.bound_at_ms = 3;
    binding_only_authority.updated_at_ms = 3;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&binding_only_authority)
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap(),
        None
    );

    let recovered = ensure_binding(&state, binding).await.unwrap();
    assert_eq!(recovered["identity"]["bindingGeneration"], 2);
    let recovered_selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered_selection.revision, 1);
    assert_eq!(
        recovered_selection.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-test".into(),
            credential_generation: None,
        }
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .binding_generation,
        2
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_empty_provider_state_does_not_claim_provider_default() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            include_rehost_recipe: true,
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let body = legacy_binding_body(&root);
    let agent_id = body.agent_id.clone();

    let error = dispatch(
        &state,
        &binding_ensure_request(&state, "legacy-unclaimed-provider-default", &body),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code,
        "agent_checkpoint_binding_credential_authority_unsupported"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap(),
        None
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn explicit_provider_state_removal_proves_provider_default() {
    let provider_state_environment = ProviderStateEnvironment::from_mutations(
        BTreeMap::new(),
        BTreeSet::from(["CODEX_HOME".into(), "CODEX_SQLITE_HOME".into()]),
    )
    .unwrap();
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            include_rehost_recipe: true,
            provider_state_environment,
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let body = legacy_binding_body(&root);
    let agent_id = body.agent_id.clone();

    ensure_binding(&state, body).await.unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_private_provider_state_without_launch_reference_stays_unmanaged() {
    let provider_state_environment = ProviderStateEnvironment::new(BTreeMap::from([(
        "CODEX_HOME".into(),
        crate::fixture_programs::absolute("/tmp/legacy-codex-profile"),
    )]))
    .unwrap();
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            include_rehost_recipe: true,
            provider_state_environment,
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();

    let body = legacy_binding_body(&root);
    let error = dispatch(
        &state,
        &binding_ensure_request(&state, "legacy-private-state", &body),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code,
        "agent_checkpoint_binding_credential_authority_unsupported"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .binding_generation,
        1
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_launch_reference_without_its_provider_environment_stays_unmanaged() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            include_rehost_recipe: true,
            launch_reference: Some("codex-test".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    register_legacy_test_credential(&root, &state).await;
    let body = legacy_binding_body(&root);
    let agent_id = body.agent_id.clone();

    let error = dispatch(
        &state,
        &binding_ensure_request(&state, "legacy-environment-mismatch", &body),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.code,
        "agent_checkpoint_binding_credential_authority_unsupported"
    );
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap(),
        None
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_duplicate_runtime_owner_is_a_terminal_binding_conflict() {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let duplicate_agent_id = AgentIdV1::new("legacy-duplicate-owner").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: duplicate_agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Legacy duplicate".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let mut duplicate = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    duplicate.binding.agent_id = duplicate_agent_id;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO session_bindings (
            agent_id, runtime_kind_id, session_id, provider_conversation_id,
            credential_reference_id, binding_generation, bound_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(duplicate.binding.agent_id.as_str())
    .bind(duplicate.binding.runtime_kind_id.as_str())
    .bind(&duplicate.binding.session_id)
    .bind(&duplicate.binding.provider_conversation_id)
    .bind(&duplicate.binding.credential_reference_id)
    .bind(duplicate.binding.binding_generation)
    .bind(duplicate.binding.bound_at_ms)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO agent_checkpoint_binding_authorities (
            agent_id, schema_version, session_id, runtime_workspace_id,
            runner_principal, runner_instance, channel_epoch, host_instance_id,
            terminal_epoch, binding_generation, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
        "#,
    )
    .bind(duplicate.binding.agent_id.as_str())
    .bind(i64::from(duplicate.schema_version))
    .bind(&duplicate.binding.session_id)
    .bind(&duplicate.runtime_workspace_id)
    .bind(&duplicate.runner_principal)
    .bind(&duplicate.runner_instance)
    .bind(&duplicate.channel_epoch)
    .bind(&duplicate.host_instance_id)
    .bind(&duplicate.terminal_epoch)
    .bind(duplicate.binding.binding_generation)
    .bind(duplicate.updated_at_ms)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let body = legacy_binding_body(&root);
    let error = dispatch(
        &state,
        &binding_ensure_request(&state, "legacy-duplicate-owner", &body),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_checkpoint_binding_runtime_owned");
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&body.agent_id)
            .await
            .unwrap(),
        None
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn selected_native_runtime_binding_only_accepts_its_current_authority() {
    let agent_id = AgentIdV1::new("selected-runtime-agent").unwrap();
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            credential_reference_id: Some("hebbian98".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "hebbian98".into(),
                credential_generation: Some("credential-hebbian98-1".into()),
            },
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let current = BindingEnsureBody {
        schema_version: 1,
        agent_id: agent_id.clone(),
        session_id: "coordinator-session".into(),
        workspace_id: "coordinator-workspace".into(),
        display_name: "Coordinator".into(),
        worktree_path: root.path().to_string_lossy().into_owned(),
        stop_fence: HmuxStopFence {
            runner_principal: "coordinator-runner".into(),
            runner_instance: "coordinator-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "coordinator-host".into(),
            terminal_epoch: "coordinator-terminal".into(),
        },
    };

    let identity = ensure_binding(&state, current.clone()).await.unwrap();
    assert_eq!(identity["identity"]["sessionId"], "coordinator-session");
    assert_eq!(identity["identity"]["bindingGeneration"], 1);

    let mut rogue = current;
    rogue.session_id = "managed-rehost-rogue".into();
    assert_eq!(
        ensure_binding(&state, rogue).await.unwrap_err(),
        "agent_checkpoint_binding_runtime_owned"
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.session_id, "coordinator-session");
    assert_eq!(authority.binding.binding_generation, 1);
}

/// An executable over the bound is refused for its size, not as one that
/// cannot run: a debug control plane resolves its own executable (#1246).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn an_oversized_executable_is_refused_for_its_size() {
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("oversized");
    let file = fs::File::create(&executable).unwrap();
    file.set_len(MAX_LOCAL_EXECUTABLE_BYTES + 1).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

    let refused = resolve_executable_identity(&executable).err().unwrap();

    assert_eq!(
        refused.to_string(),
        "executable identities must not exceed 256 MiB"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn the_fake_stop_runtime_reads_each_request_before_it_answers() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let root = tempfile::tempdir().unwrap();
    let reconcile = root.path().join("reconcile");
    let stop_calls = root.path().join("stop-calls");
    let stopped = root.path().join("stopped");
    fs::write(&reconcile, b"reconciled").unwrap();
    fs::write(&stopped, b"stopped").unwrap();
    let runtime = root.path().join("hmux-runtime");
    write_fixture_executable(
        &runtime,
        fake_stop_runtime_script(&reconcile, &stop_calls, &stopped),
    );
    for (subcommand, answer) in [
        (MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND, &b"reconciled"[..]),
        (MANAGED_STOP_BROKER_SUBCOMMAND, &b"stopped"[..]),
    ] {
        let mut broker = Command::new(&runtime)
            .args(["--no-autostart", subcommand])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // The client writes its request after a pause here under load.
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(
            broker.try_wait().unwrap().is_none(),
            "{subcommand} answered before it read its request"
        );
        broker.stdin.take().unwrap().write_all(b"request").unwrap();
        let output = broker.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, answer);
    }
    assert_eq!(fs::read(&stop_calls).unwrap(), b"x");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn native_credential_replacement_persists_the_advanced_successor_and_journaled_target() {
    let (root, mut state, launcher, _) =
        fixture(vec![LaunchOutcome::AdvancedAfterProviderPathExists {
            session_id: "advanced-native-session",
            launch_idempotency_key: "advanced-native-create-key",
            relative_path: "packages/standalone/current/codex",
        }])
        .await;
    let canonical_codex_home = root.path().join(".codex");
    let canonical_standalone = canonical_codex_home.join("packages/standalone/current");
    fs::create_dir_all(&canonical_standalone).unwrap();
    fs::write(canonical_standalone.join("codex"), b"fixture codex").unwrap();
    let accounts = root.path().join("accounts");
    dure_private_files::create_private_directory(&accounts).unwrap();
    let profile_directory = accounts.join("codex-account-b");
    dure_private_files::create_private_directory(&profile_directory).unwrap();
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

    let agent_id = AgentIdV1::new("native-credential-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Native credential agent".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "native-account-a-session".into(),
            provider_conversation_id: Some("native-account-conversation".into()),
            credential_reference_id: Some("account-a".into()),
            binding_generation: 1,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "workspace-1".into(),
        runner_principal: "account-a-runner".into(),
        runner_instance: "account-a-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "account-a-host".into(),
        terminal_epoch: "account-a-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-a".into(),
            credential_generation: Some("account-a-generation".into()),
        },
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
    let attempt_id = "native-credential-a-to-b";
    let (operation_id, _) =
        agent_runtime_transition_apply::runtime_transition_identity(attempt_id).unwrap();

    let digest = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "dure-agent-runtime-native-target/v1\0{}",
                operation_id.as_str()
            )
            .as_bytes()
        )
    );
    let requested_target_session_id = format!("runtime-native-{}", &digest[..32]);
    let advanced_target_session_id = "advanced-native-session";
    let source_inspection = json!({
        "schema_version": 1,
        "session_id": "native-account-a-session",
        "workspace_id": "workspace-1",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "codex",
        "runner_principal": "account-a-runner",
        "runner_instance": "account-a-instance",
        "channel_epoch": "1",
        "host_instance_id": "account-a-host",
        "terminal_epoch": "account-a-terminal",
        "output_seq": "0",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "account-a-terminal",
            "revision": "1",
            "observed_through_output_seq": "0",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null
        },
        "providerConversationIdentity": {
            "session_id": "native-account-a-session",
            "workspace_id": "workspace-1",
            "runner_principal": "account-a-runner",
            "runner_instance": "account-a-instance",
            "channel_epoch": "1",
            "host_instance_id": "account-a-host",
            "terminal_epoch": "account-a-terminal",
            "provider_id": "codex",
            "conversation_id": "native-account-conversation"
        }
    });
    let target_inspection = json!({
        "schema_version": 1,
        "session_id": advanced_target_session_id,
        "workspace_id": "workspace-1",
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
        "providerConversationIdentity": {
            "session_id": advanced_target_session_id,
            "workspace_id": "workspace-1",
            "runner_principal": "worker-runner",
            "runner_instance": "worker-instance",
            "channel_epoch": "2",
            "host_instance_id": "worker-host",
            "terminal_epoch": "worker-terminal",
            "provider_id": "codex",
            "conversation_id": "native-account-conversation"
        }
    });
    let hmux = state.hmux_identity.executable_path.clone();
    write_fixture_executable(
        &hmux,
        format!(
            "#!/bin/sh\nif [ \"${{6:-}}\" = \"native-account-a-session\" ]; then printf '%s' '{}'; else printf '%s' '{}'; fi\n",
            source_inspection, target_inspection
        ),
    );

    let stop_request = ManagedStopRequest::new(
        agent_runtime_transition_apply::quiescent_stop_identity(&operation_id, 1, 0),
        "native-account-a-session",
        "workspace-1",
    )
    .unwrap()
    .with_expected_fence(
        "account-a-runner",
        "account-a-instance",
        1,
        "account-a-host",
        "account-a-terminal",
    )
    .unwrap()
    .with_expected_conversation(
        ManagedStopConversationFence::new("codex", Some("native-account-conversation".into()))
            .unwrap(),
    )
    .unwrap()
    .with_expected_quiescence(ManagedStopQuiescenceFence::new("account-a-terminal", 1, 0).unwrap())
    .unwrap();
    let stop_receipt = ManagedStopReceipt::from_request(
        &stop_request,
        ManagedStopOutcome::Stopped,
        "fixture exact source stopped",
    )
    .unwrap();
    let reconcile_response = ManagedStopBrokerResponse::refused(
        "hmux_managed_stop_intent_not_found",
        "fixture has no prior stop",
    );
    let completed_response = ManagedStopBrokerResponse::Completed(Box::new(stop_receipt));
    let reconcile_response_path = root.path().join("stop-reconcile-response.bin");
    fs::write(&reconcile_response_path, framed(&reconcile_response)).unwrap();
    let completed_response_path = root.path().join("stop-completed-response.bin");
    fs::write(&completed_response_path, framed(&completed_response)).unwrap();
    let stop_calls_path = root.path().join("stop-calls");
    let hmux_runtime = state.hmux_identity.runtime_executable_path.clone();
    write_fixture_executable(
        &hmux_runtime,
        fake_stop_runtime_script(
            &reconcile_response_path,
            &stop_calls_path,
            &completed_response_path,
        ),
    );
    state.hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &state.hmux_identity.discovery_root)
            .unwrap();

    let preparation_attempts = Arc::new(AtomicUsize::new(0));
    let carried = Arc::<StdMutex<Vec<AccountTrustCarry>>>::default();
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            root.path().to_path_buf(),
            Arc::clone(&state.store),
            Arc::new(CountingProfilePreparer {
                carried: Arc::clone(&carried),
                launcher: launcher.clone(),
                attempts: Arc::clone(&preparation_attempts),
                delegate:
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        root.path().to_path_buf(),
                        Some(root.path().to_path_buf()),
                    ),
            }),
        ),
    );

    let apply_body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: None,
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id.clone(),
            credential_generation: Some(registered.credential_generation.clone()),
        }),
        target_launch_selection: None,
        target_provider_id: None,
    };

    // Account B's folder holds a skills folder of its own, where the launch
    // links the shared one: its preparation refuses the switch, which names
    // that folder and what to do as a start would (#2733).
    let own_skills = profile_directory.join("skills");
    fs::create_dir_all(own_skills.join("own")).unwrap();
    fs::write(own_skills.join("own/SKILL.md"), b"kept by hand").unwrap();
    let preparation_error =
        agent_runtime_transition_apply::apply(&state, attempt_id, apply_body.clone())
            .await
            .unwrap_err();
    assert_eq!(
        preparation_error.code,
        provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code()
    );
    assert_eq!(
        preparation_error.message,
        "credential_overlay_wrong_type: the account folder has its own skills where Dure \
         links the shared ones from the provider's home; leave them intact; use another \
         account or add a new one"
    );
    // Beside the registry's code, the check from the closed list the
    // clients word (#2662).
    assert_eq!(
        preparation_error.details,
        Some(json!({ "reasonCheck": "credential_overlay_wrong_type" }))
    );
    // The CLI and the desktop app read the folder's entries from these words.
    let contract = include_str!("../../../../cli/lib/contracts/account-preparation-check.mjs");
    let (_, check) = preparation_error.message.split_once(": ").unwrap();
    let (own, rest) = check.split_once("skills").unwrap();
    for words in [own, rest] {
        assert!(contract.contains(&format!("\"{words}\"")), "{words}");
    }
    assert!(launcher.requests().is_empty());
    assert!(!stop_calls_path.exists());
    // The target login is prepared before the switch is admitted, so its
    // refusal journals nothing: an admitted switch would wait for the login
    // and then go on by itself (#2662).
    assert!(
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_none()
    );

    fs::rename(&own_skills, root.path().join("moved-skills")).unwrap();
    let applied = agent_runtime_transition_apply::apply(&state, attempt_id, apply_body)
        .await
        .unwrap();
    assert_eq!(preparation_attempts.load(Ordering::SeqCst), 2);
    let launch_folder = PathBuf::from(&launcher.requests()[0].working_directory);
    assert_eq!(
        *carried.lock().unwrap(),
        [(
            Some(dunce::canonicalize(&profile_directory).unwrap()),
            launch_folder
        )],
        "the account switched to takes on the trust"
    );
    let applied_value = serde_json::to_value(&applied).unwrap();
    assert_eq!(
        applied_value["launchIdempotencyKey"],
        "advanced-native-create-key"
    );
    let transition = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.target_launch_idempotency_key.as_deref(),
        Some("advanced-native-create-key")
    );
    let selected = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selected.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id,
            credential_generation: Some(registered.credential_generation),
        }
    );
    let launch_requests = launcher.requests();
    assert_eq!(launch_requests.len(), 1);
    assert_eq!(launch_requests[0].session_id, requested_target_session_id);
    assert_ne!(launch_requests[0].session_id, advanced_target_session_id);
    let presentation_predecessors = launcher.presentation_predecessors();
    let presentation_predecessor = presentation_predecessors[0]
        .as_ref()
        .expect("native replacement must retain the source presentation");
    assert_eq!(
        presentation_predecessor.session_id(),
        source_authority.binding.session_id
    );
    assert_eq!(
        presentation_predecessor.runner_principal(),
        source_authority.runner_principal
    );
    assert_eq!(
        presentation_predecessor.runner_instance(),
        source_authority.runner_instance
    );
    assert_eq!(presentation_predecessor.channel_epoch(), 1);
    assert_eq!(
        presentation_predecessor.host_instance_id(),
        source_authority.host_instance_id
    );
    assert_eq!(
        presentation_predecessor.terminal_epoch(),
        source_authority.terminal_epoch
    );
    assert_eq!(fs::read(&stop_calls_path).unwrap(), b"x");
    let environments = launcher.provider_state_environments();
    assert_eq!(environments.len(), 1);
    assert_eq!(
        environments[0].values().get("CODEX_HOME"),
        Some(
            &dunce::canonicalize(&profile_directory)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.session_id, advanced_target_session_id);
    assert_eq!(
        authority.binding.credential_reference_id.as_deref(),
        Some("account-b")
    );
}

// A CLI from before #2455 drops the replacement intent once the source went
// silent, and one that acknowledged the stop and then hung is silent too
// (#1995). So the backend that took its place sees for itself that it is gone.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_backend_takes_authority_only_once_the_one_it_replaced_is_gone() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let root = state
        .canonical_descriptor_path
        .parent()
        .unwrap()
        .to_path_buf();
    let source = "local-v1-22222222222222222222222222222222";
    let running = generation_lock::acquire(&root, source).unwrap();
    state.descriptor.activation_source_generation = Some(source.into());
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    assert!(!state.is_mutation_authority());

    drop(running);
    // A test that starts a process now holds the lock on for a moment.
    tokio::time::timeout(Duration::from_secs(10), state.wait_for_mutation_authority())
        .await
        .expect("the one it replaced is gone");
    // That is settled: nothing serves a generation again that was replaced.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let _again = loop {
        match generation_lock::acquire(&root, source) {
            Ok(again) => break again,
            Err(error) => assert!(std::time::Instant::now() < deadline, "{error}"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert!(state.is_mutation_authority());
}

// Work that never ends may hold every request slot. Without one of its own, a
// stop would be refused for good, and no newer backend could take over (#1995).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_busy_backend_can_still_be_stopped_and_one_without_authority_says_whose_data_it_has() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    assert!(!state.is_mutation_authority());
    let admit = |operation| state.admit_request(operation, state.slots_for(operation));
    let busy = admit("backend.scope").unwrap();
    assert_eq!(admit("backend.ping").unwrap_err().code, "backend_busy");
    assert!(admit("backend.shutdown").is_ok());
    drop(busy);
    assert_eq!(
        admit("agent_checkpoint.binding.ensure").unwrap_err().code,
        "recovering"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn replaced_backend_still_serves_durable_observations_but_rejects_mutations() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let mut replacement = state.descriptor.clone();
    replacement.generation = "local-v1-11111111111111111111111111111111".into();
    write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    assert!(!state.is_mutation_authority());
    let state = Arc::new(state);

    let observation = request_over_test_connection(
        Arc::clone(&state),
        "agent_conversation.inspect",
        "agent_conversation.inspect",
        json!({ "schemaVersion": 1, "agentId": "coordinator-1" }),
    )
    .await;
    assert_eq!(observation["kind"], BACKEND_RESPONSE_KIND);
    assert_eq!(observation["result"]["binding"], Value::Null);

    let mutation = request_over_test_connection(
        state,
        "agent_runtime.transition",
        "agent_runtime.transition",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(mutation["kind"], BACKEND_ERROR_KIND);
    assert_eq!(mutation["error"]["code"], "recovering");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_transition_converges_a_missing_conversation_from_exact_hmux_identity() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let hmux = state.hmux_identity.executable_path.clone();
    let ready = json!({
        "schema_version": 1,
        "session_id": "codex-convergence-session",
        "workspace_id": "codex-convergence-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "codex",
        "runner_principal": "codex-convergence-runner",
        "runner_instance": "codex-convergence-instance",
        "channel_epoch": "7",
        "host_instance_id": "codex-convergence-host",
        "terminal_epoch": "codex-convergence-terminal",
        "output_seq": "19",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "codex-convergence-terminal",
            "revision": "4",
            "observed_through_output_seq": "19",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null
        },
        "providerConversationIdentity": {
            "session_id": "codex-convergence-session",
            "workspace_id": "codex-convergence-workspace",
            "runner_principal": "codex-convergence-runner",
            "runner_instance": "codex-convergence-instance",
            "channel_epoch": "7",
            "host_instance_id": "codex-convergence-host",
            "terminal_epoch": "codex-convergence-terminal",
            "provider_id": "codex",
            "conversation_id": "conversation-codex-converged"
        }
    });
    let mut exited = ready.clone();
    exited["lifecycle"] = json!("exited");
    exited["health"] = json!("exited");
    exited["agentRuntimeState"] = Value::Null;
    fs::write(hmux.with_extension("inspection-ready"), ready.to_string()).unwrap();
    fs::write(hmux.with_extension("inspection-exited"), exited.to_string()).unwrap();
    write_fixture_executable(
        &hmux,
        "#!/bin/sh\ncount=0\nif [ -f \"$0.inspect-count\" ]; then count=$(cat \"$0.inspect-count\"); fi\ncount=$((count + 1))\nprintf '%s' \"$count\" > \"$0.inspect-count\"\nif [ \"$count\" -eq 1 ]; then exec cat \"$0.inspection-ready\"; fi\nexec cat \"$0.inspection-exited\"\n",
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    runtimes
        .register(
            provider_id.clone(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: true,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let agent_id = AgentIdV1::new("codex-convergence-agent").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Codex convergence".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "codex-convergence-session".into(),
            provider_conversation_id: None,
            credential_reference_id: None,
            binding_generation: 7,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "codex-convergence-workspace".into(),
        runner_principal: "codex-convergence-runner".into(),
        runner_instance: "codex-convergence-instance".into(),
        channel_epoch: "7".into(),
        host_instance_id: "codex-convergence-host".into(),
        terminal_epoch: "codex-convergence-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id,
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

    let error = agent_runtime_transition_apply::apply(
        &state,
        "codex-convergence-attempt",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            expected_source_revision: None,
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(error.code, "counting_structured_runtime_unavailable");
    let mut expected_authority = source_authority;
    expected_authority.binding.provider_conversation_id =
        Some("conversation-codex-converged".into());
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap(),
        Some(expected_authority.clone()),
        "exact Hmux identity must fill only the missing conversation field"
    );
    let transition = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.state,
        AgentRuntimeTransitionStateV1::SourceStopped
    );
    assert_eq!(
        transition.intent.provider_conversation_ref.as_option(),
        Some("conversation-codex-converged")
    );
    assert_eq!(
        transition.intent.source_authority,
        AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: expected_authority,
        }
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_transition_refreshes_quiescence_after_an_idle_redraw_refuses_stop() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let hmux = state.hmux_identity.executable_path.clone();
    let hmux_runtime = state.hmux_identity.runtime_executable_path.clone();
    let first_inspection = json!({
        "schema_version": 1,
        "session_id": "coordinator-session",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "provider.codex",
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "output_seq": "80",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "coordinator-terminal",
            "revision": "3",
            "observed_through_output_seq": "80",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null
        },
        "providerConversationIdentity": {
            "session_id": "coordinator-session",
            "workspace_id": "coordinator-workspace",
            "runner_principal": "coordinator-runner",
            "runner_instance": "coordinator-instance",
            "channel_epoch": "1",
            "host_instance_id": "coordinator-host",
            "terminal_epoch": "coordinator-terminal",
            "provider_id": "provider.codex",
            "conversation_id": "conversation-redraw"
        }
    });
    let mut second_inspection = first_inspection.clone();
    second_inspection["output_seq"] = json!("82");
    second_inspection["agentRuntimeState"]["observed_through_output_seq"] = json!("82");
    fs::write(
        hmux.with_extension("inspection-1"),
        first_inspection.to_string(),
    )
    .unwrap();
    fs::write(
        hmux.with_extension("inspection-2"),
        second_inspection.to_string(),
    )
    .unwrap();
    write_fixture_executable(
        &hmux,
        "#!/bin/sh\ncount=0\nif [ -f \"$0.inspect-count\" ]; then count=$(cat \"$0.inspect-count\"); fi\ncount=$((count + 1))\nprintf '%s' \"$count\" > \"$0.inspect-count\"\nif [ \"$count\" -eq 1 ]; then exec cat \"$0.inspection-1\"; fi\nexec cat \"$0.inspection-2\"\n",
    );

    write_fixture_executable(
        &hmux_runtime,
        format!(
            "#!/bin/sh\ncase \"$2\" in\n  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND})\n    cat > /dev/null\n    exec cat \"$0.reconcile\"\n    ;;\n  {MANAGED_STOP_BROKER_SUBCOMMAND})\n    count=0\n    if [ -f \"$0.stop-count\" ]; then count=$(cat \"$0.stop-count\"); fi\n    count=$((count + 1))\n    printf '%s' \"$count\" > \"$0.stop-count\"\n    cat > \"$0.stop-request-$count\"\n    exec cat \"$0.stop-$count\"\n    ;;\n  *) exit 64 ;;\nesac\n"
        ),
    );

    let write_broker_frame = |path: &std::path::Path, response: &ManagedStopBrokerResponse| {
        let payload = serde_json::to_vec(response).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        fs::write(path, frame).unwrap();
    };
    write_broker_frame(
        &hmux_runtime.with_extension("reconcile"),
        &ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_intent_not_found",
            "no prior stop intent",
        ),
    );
    write_broker_frame(
        &hmux_runtime.with_extension("stop-1"),
        &ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_fence_mismatch",
            "idle redraw advanced output",
        ),
    );

    let operation_id = OperationIdV1::new("transition-native-idle-redraw").unwrap();
    let second_stop_request = ManagedStopRequest::new(
        agent_runtime_transition_apply::quiescent_stop_identity(&operation_id, 3, 82),
        "coordinator-session",
        "coordinator-workspace",
    )
    .and_then(|request| {
        request.with_expected_fence(
            "coordinator-runner",
            "coordinator-instance",
            1,
            "coordinator-host",
            "coordinator-terminal",
        )
    })
    .and_then(|request| {
        request.with_expected_quiescence(ManagedStopQuiescenceFence::new(
            "coordinator-terminal",
            3,
            82,
        )?)
    })
    .unwrap();
    write_broker_frame(
        &hmux_runtime.with_extension("stop-2"),
        &ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(
                &second_stop_request,
                ManagedStopOutcome::Stopped,
                "test source stopped",
            )
            .unwrap(),
        )),
    );
    state.hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &state.hmux_identity.discovery_root)
            .unwrap();

    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "coordinator-session".into(),
            provider_conversation_id: Some("conversation-redraw".into()),
            credential_reference_id: None,
            binding_generation: 2,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "coordinator-workspace".into(),
        runner_principal: "coordinator-runner".into(),
        runner_instance: "coordinator-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "coordinator-host".into(),
        terminal_epoch: "coordinator-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id,
        provider_id: ProviderIdV1::new("provider.codex").unwrap(),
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
    let transition = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id,
            idempotency_key: "transition-native-idle-redraw-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-redraw",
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

    let drive_error = match agent_runtime_transition_apply::drive_locked(&state, transition, None)
        .await
    {
        Ok(_) => panic!("the absent structured target must leave the stopped transition pending"),
        Err(error) => error,
    };
    assert_eq!(drive_error, "agent_runtime_structured_profile_unavailable");
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&AgentIdV1::new("coordinator-1").unwrap(),)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::SourceStopped,
        "an idle redraw must refresh quiescence instead of retaining the source"
    );
    assert_eq!(
        fs::read_to_string(hmux.with_extension("inspect-count")).unwrap(),
        "2"
    );
    assert_eq!(
        fs::read_to_string(hmux_runtime.with_extension("stop-count")).unwrap(),
        "2"
    );
    let read_stop_request = |path: &std::path::Path| {
        let frame = fs::read(path).unwrap();
        let payload_len = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
        assert_eq!(payload_len, frame.len() - 4);
        serde_json::from_slice::<ManagedStopRequest>(&frame[4..]).unwrap()
    };
    let first_request = read_stop_request(&hmux_runtime.with_extension("stop-request-1"));
    let second_request = read_stop_request(&hmux_runtime.with_extension("stop-request-2"));
    assert_eq!(
        first_request
            .expected_quiescence()
            .unwrap()
            .observed_through_output_seq(),
        80
    );
    assert_eq!(
        second_request
            .expected_quiescence()
            .unwrap()
            .observed_through_output_seq(),
        82
    );
    assert_ne!(first_request.stop_id(), second_request.stop_id());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_transition_same_quiescence_refusal_is_not_replayed() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let hmux = state.hmux_identity.executable_path.clone();
    let hmux_runtime = state.hmux_identity.runtime_executable_path.clone();
    let inspection = json!({
        "schema_version": 1,
        "session_id": "coordinator-session",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "provider.codex",
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "output_seq": "80",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "coordinator-terminal",
            "revision": "3",
            "observed_through_output_seq": "80",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null
        },
        "providerConversationIdentity": {
            "session_id": "coordinator-session",
            "workspace_id": "coordinator-workspace",
            "runner_principal": "coordinator-runner",
            "runner_instance": "coordinator-instance",
            "channel_epoch": "1",
            "host_instance_id": "coordinator-host",
            "terminal_epoch": "coordinator-terminal",
            "provider_id": "provider.codex",
            "conversation_id": "conversation-retained-input"
        }
    });
    fs::write(hmux.with_extension("inspection"), inspection.to_string()).unwrap();
    write_fixture_executable(&hmux, "#!/bin/sh\nexec cat \"$0.inspection\"\n");

    write_fixture_executable(
        &hmux_runtime,
        "#!/bin/sh\ncount=0\nif [ -f \"$0.stop-count\" ]; then count=$(cat \"$0.stop-count\"); fi\ncount=$((count + 1))\nprintf '%s' \"$count\" > \"$0.stop-count\"\ncat > /dev/null\nif [ \"$count\" -eq 1 ]; then exec cat \"$0.refused\"; fi\nexec cat \"$0.completed\"\n",
    );
    let write_broker_frame = |path: &std::path::Path, response: &ManagedStopBrokerResponse| {
        let payload = serde_json::to_vec(response).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        fs::write(path, frame).unwrap();
    };
    let response = ManagedStopBrokerResponse::refused(
        "hmux_managed_stop_fence_mismatch",
        "source retained controller input",
    );
    write_broker_frame(&hmux_runtime.with_extension("refused"), &response);
    let preserve_operation = OperationIdV1::new("transition-native-retained-input").unwrap();
    let preserve_request = ManagedStopRequest::new(
        agent_runtime_transition_apply::quiescent_stop_identity(&preserve_operation, 3, 80),
        "coordinator-session",
        "coordinator-workspace",
    )
    .and_then(|request| {
        request.with_expected_fence(
            "coordinator-runner",
            "coordinator-instance",
            1,
            "coordinator-host",
            "coordinator-terminal",
        )
    })
    .and_then(|request| {
        request.with_expected_quiescence(ManagedStopQuiescenceFence::new(
            "coordinator-terminal",
            3,
            80,
        )?)
    })
    .unwrap();
    write_broker_frame(
        &hmux_runtime.with_extension("completed"),
        &ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(
                &preserve_request,
                ManagedStopOutcome::Stopped,
                "a replay would incorrectly stop the retained source",
            )
            .unwrap(),
        )),
    );
    state.hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &state.hmux_identity.discovery_root)
            .unwrap();

    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "coordinator-session".into(),
            provider_conversation_id: Some("conversation-retained-input".into()),
            credential_reference_id: None,
            binding_generation: 2,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "coordinator-workspace".into(),
        runner_principal: "coordinator-runner".into(),
        runner_instance: "coordinator-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "coordinator-host".into(),
        terminal_epoch: "coordinator-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("provider.codex").unwrap(),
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
    let transition = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: preserve_operation,
            idempotency_key: "transition-native-retained-input-key".into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-retained-input",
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

    let outcome = agent_runtime_transition_apply::drive_locked(&state, transition, None)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)
    ));
    assert_eq!(
        fs::read_to_string(hmux_runtime.with_extension("stop-count")).unwrap(),
        "1",
        "the same definitive refusal must not be replayed"
    );

    write_fixture_executable(
        &hmux_runtime,
        format!(
            "#!/bin/sh\ncase \"$2\" in\n  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND})\n    cat > /dev/null\n    exec cat \"$0.discard-reconcile\"\n    ;;\n  {MANAGED_STOP_BROKER_SUBCOMMAND})\n    count=0\n    if [ -f \"$0.discard-stop-count\" ]; then count=$(cat \"$0.discard-stop-count\"); fi\n    count=$((count + 1))\n    printf '%s' \"$count\" > \"$0.discard-stop-count\"\n    cat > \"$0.discard-stop-request\"\n    exec cat \"$0.discard-stop\"\n    ;;\n  *) exit 64 ;;\nesac\n"
        ),
    );
    state.hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &state.hmux_identity.discovery_root)
            .unwrap();
    write_broker_frame(
        &hmux_runtime.with_extension("discard-reconcile"),
        &ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_intent_not_found",
            "no prior discard stop intent",
        ),
    );
    let discard_operation = OperationIdV1::new("transition-native-discard-input").unwrap();
    let discard_request = ManagedStopRequest::new(
        agent_runtime_transition_apply::stop_identity(&discard_operation, 0),
        "coordinator-session",
        "coordinator-workspace",
    )
    .and_then(|request| {
        request.with_expected_fence(
            "coordinator-runner",
            "coordinator-instance",
            1,
            "coordinator-host",
            "coordinator-terminal",
        )
    })
    .and_then(|request| {
        request.with_expected_conversation(
            ManagedStopConversationFence::new(
                "provider.codex",
                Some("conversation-retained-input".into()),
            )
            .unwrap(),
        )
    })
    .unwrap();
    write_broker_frame(
        &hmux_runtime.with_extension("discard-stop"),
        &ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(
                &discard_request,
                ManagedStopOutcome::Stopped,
                "test explicitly discarded source",
            )
            .unwrap(),
        )),
    );
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap(),
        Some(source_authority.clone())
    );
    let discard_transition = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: discard_operation.clone(),
            idempotency_key: "transition-native-discard-input-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-retained-input",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 21,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("provider.codex").unwrap(),
            Arc::new(RepairableReplacementRuntime {
                store: Arc::clone(&state.store),
                stop_count: Arc::new(AtomicUsize::new(0)),
                open_count: Arc::clone(&open_count),
                first_failure_kind:
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                second_failure_kind: None,
                succeed_on_retry: false,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let discard_result =
        agent_runtime_transition_apply::drive_locked(&state, discard_transition, None).await;
    assert!(
        hmux_runtime.with_extension("discard-stop-count").exists(),
        "explicit discard must reach the exact Hmux stop boundary"
    );
    match discard_result {
        Ok(agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_)) => {
            panic!("explicit discard unexpectedly retained the exact source")
        }
        Ok(agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)) => {
            panic!("the fixture unexpectedly supplied a structured target")
        }
        Ok(agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired) => {}
        Ok(agent_runtime_transition_apply::TransitionDriveOutcome::Superseded) => {
            panic!("a fresh transition cannot already be superseded")
        }
        Ok(agent_runtime_transition_apply::TransitionDriveOutcome::Deferred) => {
            panic!("an immediate discard transition cannot defer its target")
        }
        Err(error) => panic!("target failure was not durably parked: {error}"),
    }
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::RepairRequired
    );
    assert_eq!(
        fs::read_to_string(hmux_runtime.with_extension("discard-stop-count")).unwrap(),
        "1"
    );
    assert_eq!(
        open_count.load(Ordering::SeqCst),
        1,
        "the stopped transition must start its target exactly once"
    );
    let frame = fs::read(hmux_runtime.with_extension("discard-stop-request")).unwrap();
    let payload_len = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
    let actual_request: ManagedStopRequest = serde_json::from_slice(&frame[4..]).unwrap();
    assert_eq!(payload_len, frame.len() - 4);
    assert_eq!(actual_request, discard_request);
    assert!(actual_request.expected_quiescence().is_none());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn runtime_recovery_attaches_each_stable_runtime_once_then_sleeps() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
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
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-stable").unwrap(),
        agent_id,
        provider_id: provider_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-stable".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-stable".into(),
            provider_epoch: "provider-stable".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-stable").unwrap(),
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
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::clone(&attach_count),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));

    eventually(async || attach_count.load(Ordering::SeqCst) > 0)
        .await
        .expect("startup recovery must attach the selected structured runtime");
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        1,
        "a wake without an incomplete lifecycle operation must not reattach a converged runtime"
    );

    recovery.abort();
    let _ = recovery.await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn runtime_recovery_authority_waits_for_operations_admitted_after_startup() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    assert!(
        state
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .is_empty()
    );
    let state = Arc::new(state);
    let mut recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));

    let completed =
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut recovery).await;
    assert!(
        completed.is_err(),
        "runtime recovery exited before a live service could admit later work"
    );

    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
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
    let native_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "coordinator-session".into(),
            provider_conversation_id: Some("conversation-late".into()),
            credential_reference_id: None,
            binding_generation: 2,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "coordinator-workspace".into(),
        runner_principal: "coordinator-runner".into(),
        runner_instance: "coordinator-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "coordinator-host".into(),
        terminal_epoch: "coordinator-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&native_authority)
        .await
        .unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new("transition-admitted-late").unwrap(),
        idempotency_key: "transition-admitted-late-key".into(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: native_authority,
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
            "conversation-late",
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
    };
    // As in production, the Agent's lock keeps recovery, which rescans on its
    // own interval, off the journal until the target is recorded.
    let agent_guard = state.agent_operations.acquire(&agent_id).await;
    let admitted = state
        .store
        .admit_agent_runtime_transition(&intent)
        .await
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    let target_binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-late").unwrap(),
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-late".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-late".into(),
            provider_epoch: "provider-late".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-late").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 40,
        updated_at_ms: 40,
    };
    state
        .store
        .create_agent_interaction(&target_binding)
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: intent.operation_id.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: target_binding,
                }),
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();
    drop(agent_guard);
    state.agent_runtime_recovery_wake.notify_one();

    eventually(async || {
        state
            .store
            .agent_runtime_transition(&intent.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state
            == AgentRuntimeTransitionStateV1::Committed
    })
    .await
    .expect("a post-startup wake must commit the durable transition");

    recovery.abort();
    let _ = recovery.await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn spawn_preview_can_project_the_canonical_root_without_persisting_it_in_the_plan() {
    assert_spawn_preview_can_project_root(true).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn spawn_preview_can_project_a_plain_folder_without_git() {
    assert_spawn_preview_can_project_root(false).await;
}

async fn assert_spawn_preview_can_project_root(with_git: bool) {
    let (root, state, _, _) = fixture(vec![]).await;
    if with_git {
        fs::create_dir(root.path().join(".git")).unwrap();
    }
    let project_root = dunce::canonicalize(root.path()).unwrap();
    let registered = register_project(
        &state.projects_catalog_path,
        "dure-internal".into(),
        "HebbianIDE".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();

    let preview = preview_agent_spawn(
        &state,
        &BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        },
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "presentation-project-root-1",
            "includePresentationProject": true,
            "projectId": "dure-internal",
            "providerId": "codex",
            "agentName": "presentation-root",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "interactionPreference": "native_cli",
        }),
    )
    .await
    .unwrap();

    assert_eq!(preview["presentationProject"]["projectId"], "dure-internal");
    assert_eq!(preview["presentationProject"]["rootId"], registered.root_id);
    assert_eq!(
        preview["presentationProject"]["repositoryId"],
        registered.repository_id
    );
    assert_eq!(
        preview["presentationProject"]["root"],
        project_root.to_string_lossy().as_ref()
    );
    assert!(
        preview["receipt"]["plan"]
            .get("presentationProject")
            .is_none()
    );
    assert!(
        preview["receipt"]["plan"]["request"]
            .get("includePresentationProject")
            .is_none()
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn initial_native_spawn_prepares_the_selected_provider_profile_before_launch() {
    let (root, state, launcher, _) =
        fixture(vec![LaunchOutcome::AdvancedAfterProviderPathExists {
            session_id: "initial-native-session",
            launch_idempotency_key: "initial-native-create-key",
            relative_path: "packages/standalone/current/codex",
        }])
        .await;
    let repository = crate::workspace_git::tests::repository().await;
    let project_root = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "project-1".into(),
        "Fixture project".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();

    let accounts = root.path().join("accounts");
    dure_private_files::create_private_directory(&accounts).unwrap();
    let profile_directory = accounts.join("codex-initial");
    dure_private_files::create_private_directory(&profile_directory).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "account-initial".into(),
                profile_directory_name: "codex-initial".into(),
            },
        )
        .await
        .unwrap();
    let standalone = root.path().join(".codex/packages/standalone/current");
    fs::create_dir_all(&standalone).unwrap();
    fs::write(standalone.join("codex"), b"fixture codex").unwrap();
    assert!(!profile_directory.join("packages").exists());

    let preview = preview_agent_spawn(
        &state,
        &BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        },
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "initial-native-credential-spawn",
            "projectId": "project-1",
            "providerId": "codex",
            "executionProfile": {
                "kind": "credential_reference",
                "reference_id": registered.reference_id,
                "credential_generation": registered.credential_generation,
            },
            "agentName": "credential-initial",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "interactionPreference": "native_cli",
        }),
    )
    .await
    .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let applied = apply_agent_spawn(
        &state,
        &BackendRequestAuthority {
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
        },
        agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
            operation_id: planned.operation_id.clone(),
            plan_token: planned.plan.plan_token.clone(),
            expected_last_sequence: planned.last_sequence,
            prompt: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    assert_eq!(launcher.requests().len(), 1);
    assert!(
        profile_directory
            .join("packages/standalone/current/codex")
            .exists()
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn one_dispatch_binds_one_exact_session_and_replay_does_not_launch_again() {
    let (_root, state, launcher, prompt_deliverer, activity_observer) = fixture_with_observation(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
    )
    .await;
    let first = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(first.status, WorkflowDispatchStateV1::Active);
    assert_eq!(
        first.session.as_ref().unwrap().terminal_epoch,
        "worker-terminal"
    );
    assert_eq!(
        first.prompt_delivery.as_ref().unwrap().state,
        WorkflowPromptDeliveryStateV1::WrittenToPty
    );
    assert_eq!(
        first
            .prompt_delivery
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .activity()
            .unwrap()
            .state,
        WorkflowPromptActivityStateV1::Observed
    );

    let replay = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(replay, first);
    let launch_requests = launcher.requests();
    assert_eq!(launch_requests.len(), 1);
    assert_eq!(
        launch_requests[0].permission_mode,
        ProviderPermissionModeV1::Default
    );
    assert_eq!(
        launch_requests[0].provider_arguments,
        crate::provider_extension::test_codex_provider_arguments(ProviderPermissionModeV1::Default,)
    );
    assert_eq!(
        launcher.provider_state_environments(),
        [ProviderStateEnvironment::from_mutations(
            BTreeMap::new(),
            BTreeSet::from(["CODEX_HOME".into(), "CODEX_SQLITE_HOME".into()]),
        )
        .unwrap()],
        "delegate_once must remove inherited credential selectors before launching provider-default Codex",
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    let activity_requests = activity_observer.requests();
    assert_eq!(activity_requests.len(), 1);
    assert_eq!(activity_requests[0].input_baseline_output_sequence, "8");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn bound_prompt_recovery_does_not_reconstruct_launch_only_inputs() {
    let (root, state, _launcher, _prompt_deliverer, _activity_observer) =
        fixture_with_observation(Vec::new(), Vec::new(), Vec::new()).await;
    let request = request();
    let created = state.store.create_delegate_once(&request).await.unwrap();
    let session = WorkflowSessionGenerationV1 {
        session_id: dure_app::workflow_prepared_session_id(&created.dispatch_id).unwrap(),
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    let active = state
        .store
        .bind_delegate_once_session(&DelegateOnceSessionBindingRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: created.task_id.clone(),
            dispatch_id: created.dispatch_id.clone(),
            generation: created.generation,
            launch_idempotency_key: created.launch_idempotency_key.clone(),
            effective_launch_idempotency_key: created.launch_idempotency_key.clone(),
            session: session.clone(),
            bound_at_ms: 1_100,
        })
        .await
        .unwrap();
    let prompt = active.prompt_delivery.as_ref().unwrap();
    let claimed = state
        .store
        .claim_delegate_once_prompt(&DelegateOncePromptClaimRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: active.task_id.clone(),
            dispatch_id: active.dispatch_id.clone(),
            generation: active.generation,
            delivery_idempotency_key: prompt.idempotency_key.clone(),
            session: session.clone(),
            claimed_at_ms: 1_200,
        })
        .await
        .unwrap()
        .receipt;
    let written = state
        .store
        .record_delegate_once_prompt_outcome(&DelegateOncePromptOutcomeRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: claimed.task_id.clone(),
            dispatch_id: claimed.dispatch_id.clone(),
            generation: claimed.generation,
            delivery_idempotency_key: prompt.idempotency_key.clone(),
            session,
            outcome: WorkflowPromptDeliveryOutcomeV1::WrittenToPty(
                WorkflowPromptDeliveryEvidenceV1::agent_prompt(
                    "worker-terminal",
                    "41",
                    "8",
                    Some("7".into()),
                ),
            ),
            recorded_at_ms: 1_300,
        })
        .await
        .unwrap();
    assert!(
        written
            .prompt_delivery
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .activity()
            .is_none()
    );

    fs::remove_file(root.path().join("codex-fixture")).unwrap();
    let (reopened, launcher, prompt_deliverer, activity_observer) =
        reopen_fixture_service_state_with_prompt_observation(
            &state,
            &state.descriptor.database_path,
        )
        .await;
    let recovered = receipt(&delegate_once(&reopened, request).await.unwrap());

    assert_eq!(recovered.status, WorkflowDispatchStateV1::Active);
    assert_eq!(launcher.requests().len(), 0);
    assert_eq!(prompt_deliverer.requests().len(), 0);
    assert_eq!(activity_observer.requests().len(), 1);
    assert_eq!(
        recovered
            .prompt_delivery
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .activity()
            .unwrap()
            .state,
        WorkflowPromptActivityStateV1::Observed
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn one_dispatch_persists_the_advanced_successor_generation() {
    let (_root, state, launcher, _prompt_deliverer, _activity_observer) = fixture_with_observation(
        vec![LaunchOutcome::Advanced {
            session_id: "worker-session-advanced",
            launch_idempotency_key: "worker-create-advanced",
        }],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
    )
    .await;

    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(active.status, WorkflowDispatchStateV1::Active);
    let launch_requests = launcher.requests();
    assert_eq!(launch_requests.len(), 1);
    assert_ne!(launch_requests[0].session_id, "worker-session-advanced");
    assert_eq!(
        active.launch_idempotency_key,
        launch_requests[0].launch_idempotency_key
    );
    assert_eq!(
        active.effective_launch_idempotency_key.as_deref(),
        Some("worker-create-advanced")
    );
    assert_eq!(
        active.session,
        Some(WorkflowSessionGenerationV1 {
            session_id: "worker-session-advanced".into(),
            workspace_id: launch_requests[0].workspace_id.clone(),
            provider_id: launch_requests[0].provider_id.clone(),
            runner_principal: "worker-runner".into(),
            runner_instance: "worker-instance".into(),
            channel_epoch: "2".into(),
            host_instance_id: "worker-host".into(),
            terminal_epoch: "worker-terminal".into(),
        })
    );
    let persisted = state
        .store
        .delegate_once_receipt("workflow-control-plane-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.session, active.session);
    assert_eq!(
        persisted.launch_idempotency_key,
        active.launch_idempotency_key
    );
    assert_eq!(
        persisted.effective_launch_idempotency_key,
        active.effective_launch_idempotency_key
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_successor_effective_launch_self_heals_from_the_exact_hmux_receipt() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Advanced {
        session_id: "worker-session-advanced",
        launch_idempotency_key: "worker-create-advanced",
    }])
    .await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let session = active.session.clone().unwrap();
    complete_fixture_managed_create(&state, &session, "worker-create-advanced");
    set_fixture_effective_launch(&state, &active.dispatch_id, None).await;

    let raw = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(raw.effective_launch_idempotency_key, None);
    let repaired = receipt(
        &show_delegate_once(
            &state,
            DelegateOnceShowBody {
                schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                task_id: active.task_id.clone(),
                dispatch_id: active.dispatch_id.clone(),
                generation: active.generation,
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        repaired.effective_launch_idempotency_key.as_deref(),
        Some("worker-create-advanced")
    );
    assert_eq!(
        repaired.launch_idempotency_key,
        active.launch_idempotency_key
    );
    assert_eq!(repaired.session.as_ref(), Some(&session));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_successor_effective_launch_requires_an_exact_hmux_receipt() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Advanced {
        session_id: "worker-session-advanced",
        launch_idempotency_key: "worker-create-advanced",
    }])
    .await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    set_fixture_effective_launch(&state, &active.dispatch_id, None).await;

    let error = show_delegate_once(
        &state,
        DelegateOnceShowBody {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: active.task_id.clone(),
            dispatch_id: active.dispatch_id.clone(),
            generation: active.generation,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "orchestration_generation_conflict");
    let raw = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(raw.effective_launch_idempotency_key, None);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn legacy_successor_effective_launch_rejects_a_prepared_root_key_before_writing() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Advanced {
        session_id: "worker-session-advanced",
        launch_idempotency_key: "worker-create-advanced",
    }])
    .await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let session = active.session.clone().unwrap();
    complete_fixture_managed_create(&state, &session, &active.launch_idempotency_key);
    set_fixture_effective_launch(&state, &active.dispatch_id, None).await;

    let error = show_delegate_once(
        &state,
        DelegateOnceShowBody {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: active.task_id.clone(),
            dispatch_id: active.dispatch_id.clone(),
            generation: active.generation,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "workflow_request_invalid");
    let raw = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(raw.effective_launch_idempotency_key, None);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn explicit_source_permission_overrides_provider_default_and_replays_once() {
    let (_root, state, launcher, _prompt_deliverer, _activity_observer) =
        fixture_with_source_authority(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed],
            vec![ActivityOutcome::Observed("9")],
            HmuxPermissionMode::BypassApprovals,
            "coordinator-terminal",
        )
        .await;
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                idempotency_key: "workflow-provider-defaults-1".into(),
                expected_revision: 0,
                defaults: BTreeMap::from([(
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]),
            },
            999,
        )
        .await
        .unwrap();

    let first = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(first.status, WorkflowDispatchStateV1::Active);
    assert_eq!(
        receipt(&delegate_once(&state, request()).await.unwrap()),
        first
    );

    let requests = launcher.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].permission_mode,
        ProviderPermissionModeV1::SkipPermissions
    );
    assert_eq!(
        requests[0].provider_arguments,
        crate::provider_extension::test_codex_provider_arguments(
            ProviderPermissionModeV1::SkipPermissions,
        )
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn source_permission_generation_mismatch_fails_before_launch_or_persistence() {
    let (_root, state, launcher, _prompt_deliverer, _activity_observer) =
        fixture_with_source_authority(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed],
            vec![ActivityOutcome::Observed("9")],
            HmuxPermissionMode::BypassApprovals,
            "replacement-terminal",
        )
        .await;

    let error = delegate_once(&state, request()).await.unwrap_err();
    assert_eq!(error.code, "workflow_coordinator_permission_mismatch");
    assert!(
        state
            .store
            .delegate_once_receipt("workflow-control-plane-1")
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn workflow_show_reads_only_the_exact_active_receipt() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let body = DelegateOnceShowBody {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        task_id: active.task_id.clone(),
        dispatch_id: active.dispatch_id.clone(),
        generation: active.generation,
    };
    let backend_request = BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "workflow-show-1".into(),
        operation: "workflow.delegate_once.show".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities: vec!["workflow.delegate_once.show".into()],
        },
        body: serde_json::to_value(&body).unwrap(),
        connection: None,
        input_origin: None,
    };
    assert_eq!(
        receipt(&dispatch(&state, &backend_request).await.unwrap()),
        active
    );
    assert_eq!(
        receipt(&dispatch(&state, &backend_request).await.unwrap()),
        active
    );

    let error = show_delegate_once(
        &state,
        DelegateOnceShowBody {
            generation: active.generation + 1,
            ..body
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "workflow_identity_conflict");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn worker_done_requires_the_exact_session_and_replays_one_completion() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let mut body = DelegateOnceCompleteBody {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        task_id: active.task_id.clone(),
        dispatch_id: active.dispatch_id.clone(),
        generation: active.generation,
        session: active.session.clone().unwrap(),
        result: Some("Implemented the requested change.".into()),
    };
    body.session.terminal_epoch = "replacement-terminal".into();
    let error = complete_delegate_once(&state, body).await.unwrap_err();
    assert_eq!(error.code, "orchestration_generation_conflict");

    let body = DelegateOnceCompleteBody {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        task_id: active.task_id,
        dispatch_id: active.dispatch_id,
        generation: active.generation,
        session: active.session.unwrap(),
        result: Some("Implemented the requested change.".into()),
    };
    let backend_request = BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "worker-done-1".into(),
        operation: "workflow.delegate_once.complete".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities: vec!["workflow.delegate_once.complete".into()],
        },
        body: serde_json::to_value(body).unwrap(),
        connection: None,
        input_origin: None,
    };
    let completed = receipt(&dispatch(&state, &backend_request).await.unwrap());
    assert_eq!(completed.status, WorkflowDispatchStateV1::Completed);
    assert_eq!(
        completed.result.as_deref(),
        Some("Implemented the requested change.")
    );
    assert_eq!(
        receipt(&dispatch(&state, &backend_request).await.unwrap()),
        completed
    );
    let mut conflicting_request = backend_request.clone();
    conflicting_request.request_id = "worker-done-conflict".into();
    conflicting_request.body["result"] = serde_json::json!("A different result.");
    assert_eq!(
        dispatch(&state, &conflicting_request)
            .await
            .unwrap_err()
            .code,
        "orchestration_idempotency_conflict"
    );
    assert_eq!(
        receipt(
            &show_delegate_once(
                &state,
                DelegateOnceShowBody {
                    schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                    task_id: completed.task_id.clone(),
                    dispatch_id: completed.dispatch_id.clone(),
                    generation: completed.generation,
                },
            )
            .await
            .unwrap()
        ),
        completed
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn dispatch_context_batch_resolves_the_same_exact_context() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let session = active.session.clone().unwrap();
    let unassigned = WorkflowSessionGenerationV1 {
        session_id: "coordinator-session".into(),
        workspace_id: "coordinator-workspace".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "coordinator-runner".into(),
        runner_instance: "coordinator-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "coordinator-host".into(),
        terminal_epoch: "coordinator-terminal".into(),
    };
    let mut stale = unassigned.clone();
    stale.terminal_epoch = "coordinator-terminal-stale".into();

    let scalar = invoke_orchestration(
        &state,
        "dispatch-context-scalar",
        "dispatch.context.get",
        json!({ "schemaVersion": 1, "session": session }),
    )
    .await;
    let batch = invoke_orchestration(
        &state,
        "dispatch-context-batch",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [session, unassigned, stale] }),
    )
    .await;

    assert_eq!(batch["receipt"]["schemaVersion"], 1);
    assert_eq!(batch["receipt"]["results"][0]["outcome"], "found");
    assert_eq!(
        batch["receipt"]["results"][0]["session"],
        serde_json::to_value(&session).unwrap()
    );
    assert_eq!(batch["receipt"]["results"][0]["context"], scalar["receipt"]);
    assert_eq!(batch["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        batch["receipt"]["results"][1]["error"]["details"]["disposition"],
        "unassigned"
    );
    assert_eq!(batch["receipt"]["results"][2]["outcome"], "failed");
    assert_eq!(
        batch["receipt"]["results"][2]["error"]["details"]["disposition"],
        "stale_generation"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn closed_reporting_agent_candidate_is_terminal_without_mutating_dispatch() {
    for (label, advance, expected_code, expected_disposition) in [
        (
            "stopped",
            Some(AgentRuntimeCloseAdvanceV1::Stopped),
            "orchestration_reporting_unavailable",
            "terminal",
        ),
        (
            "admitted",
            None,
            "orchestration_reporting_unavailable",
            "terminal",
        ),
        (
            "source-retained",
            Some(AgentRuntimeCloseAdvanceV1::source_retained(None)),
            "orchestration_generation_conflict",
            "unassigned",
        ),
    ] {
        let agent_id = AgentIdV1::new(format!("closed-reporting-agent-{label}")).unwrap();
        let (root, state, launcher, prompt_deliverer, _) = fixture_with_source_launch_authority(
            Vec::new(),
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
            updated_at_ms: 2,
        };
        state
            .store
            .initialize_agent_runtime_selection(&source)
            .await
            .unwrap();
        let created = invoke_orchestration(
            &state,
            &format!("closed-reporting-run-{label}"),
            "run.create",
            existing_session_run_body(),
        )
        .await;
        let old_session: WorkflowSessionGenerationV1 =
            serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
        let old_context = created["receipt"]["context"].clone();
        let expected_dispatch = json!({
            "taskId": old_context["target"]["taskId"],
            "dispatchId": old_context["target"]["dispatchId"],
            "generation": old_context["target"]["generation"],
        });
        let source_authority = state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let close_operation_id =
            OperationIdV1::new(format!("closed-reporting-close-{label}")).unwrap();
        let admitted = state
            .store
            .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: close_operation_id.clone(),
                idempotency_key: format!("closed-reporting-close-key-{label}"),
                requested_at_ms: 1_100,
                source,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: source_authority,
                },
                stopped_transition: None,
            })
            .await
            .unwrap();
        let expected_close = match advance {
            Some(advance) => state
                .store
                .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
                    schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                    operation_id: close_operation_id.clone(),
                    expected_journal_revision: admitted.journal_revision,
                    advance,
                    advanced_at_ms: 1_101,
                })
                .await
                .unwrap(),
            None => admitted,
        };
        let fresh_session = WorkflowSessionGenerationV1 {
            session_id: format!("fresh-session-{label}"),
            workspace_id: "coordinator-workspace".into(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: "fresh-runner".into(),
            runner_instance: format!("fresh-instance-{label}"),
            channel_epoch: "2".into(),
            host_instance_id: format!("fresh-host-{label}"),
            terminal_epoch: format!("fresh-terminal-{label}"),
        };
        fs::write(
            state
                .hmux_identity
                .discovery_root
                .join("current-session.json"),
            serde_json::to_vec(&json!({
                "schema_version": 1,
                "session_id": fresh_session.session_id,
                "workspace_id": fresh_session.workspace_id,
                "session_class": "managed",
                "lifecycle": "ready",
                "provider_id": fresh_session.provider_id,
                "runner_principal": fresh_session.runner_principal,
                "runner_instance": fresh_session.runner_instance,
                "channel_epoch": fresh_session.channel_epoch,
                "host_instance_id": fresh_session.host_instance_id,
                "terminal_epoch": fresh_session.terminal_epoch,
                "health": "healthy",
            }))
            .unwrap(),
        )
        .unwrap();
        complete_fixture_managed_create(&state, &fresh_session, &format!("fresh-create-{label}"));
        let candidates = json!([
            {
                "agentId": agent_id,
                "session": old_session,
                "expectedDispatch": expected_dispatch,
            },
            {
                "agentId": agent_id,
                "session": fresh_session,
                "expectedDispatch": expected_dispatch,
            }
        ]);

        for attempt in 0..2 {
            let batch = invoke_orchestration(
                &state,
                &format!("closed-reporting-context-{label}-{attempt}"),
                "dispatch.context.get.batch",
                json!({ "schemaVersion": 1, "candidates": candidates }),
            )
            .await;
            assert_eq!(batch["receipt"]["results"][0]["outcome"], "found");
            assert_eq!(batch["receipt"]["results"][0]["context"], old_context);
            assert_eq!(batch["receipt"]["results"][1]["candidate"], candidates[1]);
            assert_eq!(
                batch["receipt"]["results"][1]["error"]["code"], expected_code,
                "unexpected candidate error for {label}"
            );
            assert_eq!(
                batch["receipt"]["results"][1]["error"]["details"]["disposition"],
                expected_disposition,
                "unexpected candidate disposition for {label}"
            );
        }

        let legacy = invoke_orchestration(
            &state,
            &format!("closed-reporting-legacy-{label}"),
            "dispatch.context.get.batch",
            json!({ "schemaVersion": 1, "sessions": [fresh_session] }),
        )
        .await;
        assert_eq!(
            legacy["receipt"]["results"][0]["error"]["details"]["disposition"],
            "unassigned"
        );
        if label == "stopped" {
            let uncorrelated = invoke_orchestration(
                &state,
                "closed-reporting-without-dispatch",
                "dispatch.context.get.batch",
                json!({
                    "schemaVersion": 1,
                    "candidates": [{
                        "agentId": agent_id,
                        "session": fresh_session,
                    }]
                }),
            )
            .await;
            assert_eq!(
                uncorrelated["receipt"]["results"][0]["error"]["details"]["disposition"],
                "unassigned"
            );
            let mismatched = invoke_orchestration(
                &state,
                "closed-reporting-wrong-agent",
                "dispatch.context.get.batch",
                json!({
                    "schemaVersion": 1,
                    "candidates": [{
                        "agentId": "different-agent",
                        "session": fresh_session,
                        "expectedDispatch": expected_dispatch,
                    }]
                }),
            )
            .await;
            assert_eq!(
                mismatched["receipt"]["results"][0]["error"]["code"],
                "orchestration_request_invalid"
            );
            assert_eq!(
                mismatched["receipt"]["results"][0]["error"]["details"]["disposition"],
                "terminal"
            );
        }
        assert_eq!(
            state
                .store
                .agent_runtime_close(&close_operation_id)
                .await
                .unwrap(),
            Some(expected_close)
        );
        assert_eq!(
            state
                .store
                .active_agent_runtime_transition(&agent_id)
                .await
                .unwrap(),
            None
        );
        assert!(launcher.requests().is_empty());
        assert!(prompt_deliverer.requests().is_empty());
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(root.path().join("domain.sqlite"))
                .read_only(true),
        )
        .await
        .unwrap();
        let run_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_runs WHERE contribution_id = 'workflow.existing-session-reporting'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(run_count, 1);
        pool.close().await;
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn dispatch_context_batch_rejects_invalid_bounds_and_duplicates() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let session = active.session.clone().unwrap();
    let invalid_requests = vec![
        json!({ "schemaVersion": 1, "sessions": [] }),
        json!({ "schemaVersion": 1, "sessions": [session, session] }),
        json!({ "schemaVersion": 1, "candidates": [] }),
        json!({
            "schemaVersion": 1,
            "candidates": [{
                "agentId": "agent-1",
                "session": session,
                "expectedDispatch": {
                    "taskId": "task-1",
                    "dispatchId": "dispatch-1",
                    "generation": 0
                }
            }]
        }),
        json!({
            "schemaVersion": 1,
            "sessions": [session],
            "candidates": [{ "agentId": "agent-1", "session": session }]
        }),
        json!({
            "schemaVersion": 1,
            "candidates": [
                { "agentId": "agent-1", "session": session },
                { "agentId": "agent-1", "session": session }
            ]
        }),
        json!({
            "schemaVersion": 1,
            "sessions": (0..33)
                .map(|index| WorkflowSessionGenerationV1 {
                    session_id: format!("session-{index}"),
                    workspace_id: format!("workspace-{index}"),
                    provider_id: session.provider_id.clone(),
                    runner_principal: "runner".into(),
                    runner_instance: format!("instance-{index}"),
                    channel_epoch: "1".into(),
                    host_instance_id: format!("host-{index}"),
                    terminal_epoch: format!("terminal-{index}"),
                })
                .collect::<Vec<_>>()
        }),
        json!({
            "schemaVersion": 1,
            "candidates": (0..33)
                .map(|index| json!({
                    "agentId": format!("agent-{index}"),
                    "session": WorkflowSessionGenerationV1 {
                        session_id: format!("candidate-session-{index}"),
                        workspace_id: format!("candidate-workspace-{index}"),
                        provider_id: session.provider_id.clone(),
                        runner_principal: "runner".into(),
                        runner_instance: format!("candidate-instance-{index}"),
                        channel_epoch: "1".into(),
                        host_instance_id: format!("candidate-host-{index}"),
                        terminal_epoch: format!("candidate-terminal-{index}"),
                    }
                }))
                .collect::<Vec<_>>()
        }),
    ];

    for (index, body) in invalid_requests.into_iter().enumerate() {
        let error = dispatch(
            &state,
            &orchestration_backend_request(
                &state,
                &format!("dispatch-context-invalid-{index}"),
                "dispatch.context.get.batch",
                body,
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_request_invalid");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn event_read_batch_matches_the_scalar_receipt() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (context, _session) = prepare_exact_session_run(&state).await;
    let target = context["target"].clone();
    let read_body = json!({
        "schemaVersion": 1,
        "authority": target["authority"],
        "target": target,
        "participant": context["coordinatorGrant"]["participant"],
        "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
        "after": 0,
        "limit": 128
    });
    let mut denied_body = json!({
        "schemaVersion": 1,
        "authority": target["authority"],
        "target": target,
        "participant": context["participant"],
        "deliveryCapability": context["deliveryCapability"],
        "endpointFence": context["endpointFence"],
        "after": 0,
        "limit": 128
    });
    denied_body["deliveryCapability"] = json!("capability-wrong");
    denied_body["endpointFence"]["deliveryCapability"] = json!("capability-wrong");
    let batch = invoke_orchestration(
        &state,
        "event-read-batch",
        "events.read.batch",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "requests": [
                {
                    "correlationId": "subscription-1",
                    "request": read_body
                },
                {
                    "correlationId": "subscription-denied",
                    "request": denied_body
                },
                {
                    "correlationId": "subscription-2",
                    "request": read_body
                }
            ]
        }),
    )
    .await;
    let scalar = invoke_orchestration(
        &state,
        "event-read-scalar",
        "events.read",
        read_body.clone(),
    )
    .await;

    assert_eq!(batch["receipt"]["schemaVersion"], 1);
    assert_eq!(batch["receipt"]["results"][0]["outcome"], "read");
    assert_eq!(
        batch["receipt"]["results"][0]["correlationId"],
        "subscription-1"
    );
    assert_eq!(
        batch["receipt"]["results"][0]["receipt"]["deliveries"][0]["state"],
        "observed"
    );
    assert_eq!(batch["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        batch["receipt"]["results"][1]["error"]["code"],
        "orchestration_capability_denied"
    );
    assert_eq!(batch["receipt"]["results"][2]["outcome"], "read");
    assert_eq!(
        batch["receipt"]["results"][2]["receipt"],
        batch["receipt"]["results"][0]["receipt"]
    );
    assert_eq!(batch["receipt"]["results"][0]["receipt"], scalar["receipt"]);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn event_read_batch_rejects_invalid_bounds_and_correlations_as_terminal() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (context, _session) = prepare_exact_session_run(&state).await;
    let item = json!({
        "correlationId": "subscription-1",
        "request": {
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["coordinatorGrant"]["participant"],
            "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 128
        }
    });
    let invalid_requests = vec![
        Vec::new(),
        vec![item.clone(), item.clone()],
        vec![json!({
            "correlationId": "subscription/invalid",
            "request": item["request"].clone()
        })],
        (0..33)
            .map(|index| {
                json!({
                    "correlationId": format!("subscription-{index}"),
                    "request": item["request"].clone()
                })
            })
            .collect(),
    ];

    for (index, requests) in invalid_requests.into_iter().enumerate() {
        let error = dispatch(
            &state,
            &orchestration_backend_request(
                &state,
                &format!("event-read-batch-invalid-{index}"),
                "events.read.batch",
                json!({
                    "schemaVersion": 1,
                    "authority": context["target"]["authority"],
                    "requests": requests
                }),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_request_invalid");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn event_read_route_batch_preserves_order_and_isolates_authority_failures() {
    let (root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let mut contexts = Vec::new();
    for index in 0..3 {
        let workspace_id = WorkspaceIdV1::new(format!("route-workspace-{index}")).unwrap();
        let agent_id = AgentIdV1::new(format!("route-agent-{index}")).unwrap();
        let session_id = format!("route-session-{index}");
        let runtime_workspace_id = format!("route-runtime-workspace-{index}");
        let runner_instance = format!("route-instance-{index}");
        let host_instance_id = format!("route-host-{index}");
        let terminal_epoch = format!("route-terminal-{index}");
        state
            .store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: root
                    .path()
                    .join(format!("route-workspace-{index}"))
                    .to_string_lossy()
                    .into_owned(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        state
            .store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: workspace_id.clone(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: format!("Route agent {index}"),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        state
            .store
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding: SessionBindingRecordV1 {
                    agent_id,
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    session_id: session_id.clone(),
                    provider_conversation_id: None,
                    credential_reference_id: None,
                    binding_generation: 1,
                    bound_at_ms: 1,
                },
                runtime_workspace_id: runtime_workspace_id.clone(),
                runner_principal: "route-runner".into(),
                runner_instance: runner_instance.clone(),
                channel_epoch: "1".into(),
                host_instance_id: host_instance_id.clone(),
                terminal_epoch: terminal_epoch.clone(),
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let body = existing_session_run_body();
        let request: CreateRunRequest = serde_json::from_value(json!({
            "schemaVersion": 1,
            "authority": { "workspaceId": workspace_id.as_str() },
            "workflowKindRef": body["workflowKindRef"],
            "task": body["task"],
            "session": {
                "sessionId": session_id,
                "workspaceId": runtime_workspace_id,
                "providerId": "codex",
                "runnerPrincipal": "route-runner",
                "runnerInstance": runner_instance,
                "channelEpoch": "1",
                "hostInstanceId": host_instance_id,
                "terminalEpoch": terminal_epoch
            },
            "integrationReceipt": body["integrationReceipt"],
            "runtimeRef": body["runtimeRef"],
            "targetReference": body["targetReference"],
            "idempotencyKey": format!("route-batch-run-{index}"),
            "createdAtMs": 1_100 + index
        }))
        .unwrap();
        let target = create_run_target(&request).unwrap();
        let proposal = orchestration_context_proposal(
            &target,
            worker_session_identity(&request.session).unwrap(),
            &request.integration_receipt,
        )
        .unwrap();
        let created = state
            .store
            .interaction_service()
            .create_run(request, proposal)
            .await
            .unwrap();
        contexts.push(serde_json::to_value(created.context).unwrap());
    }

    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let failed_dispatch = contexts[1]["target"]["dispatchId"].as_str().unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        r#"
        CREATE TRIGGER fail_middle_route_batch_delivery
        BEFORE UPDATE ON workflow_interaction_deliveries
        WHEN OLD.authority_key = (
            SELECT authority_key FROM workflow_interaction_authorities
            WHERE dispatch_id = '{failed_dispatch}'
        )
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected routed Event batch delivery write');
        END
        "#,
    )))
    .execute(&fault_pool)
    .await
    .unwrap();

    let mut batches = contexts
        .iter()
        .enumerate()
        .map(|(index, context)| {
            json!({
                "correlationId": format!("authority-{index}"),
                "request": {
                    "schemaVersion": 1,
                    "authority": context["target"]["authority"],
                    "requests": [{
                        "correlationId": format!("subscription-{index}"),
                        "request": {
                            "schemaVersion": 1,
                            "authority": context["target"]["authority"],
                            "target": context["target"],
                            "participant": context["coordinatorGrant"]["participant"],
                            "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
                            "after": 0,
                            "limit": 10
                        }
                    }]
                }
            })
        })
        .collect::<Vec<_>>();
    let routed = invoke_orchestration(
        &state,
        "event-read-route-batch",
        "events.read.route.batch",
        json!({ "schemaVersion": 1, "batches": batches.clone() }),
    )
    .await;

    assert_eq!(routed["receipt"]["schemaVersion"], 1);
    assert_eq!(routed["receipt"]["results"][0]["outcome"], "read");
    assert_eq!(
        routed["receipt"]["results"][0]["correlationId"],
        "authority-0"
    );
    assert_eq!(
        routed["receipt"]["results"][0]["receipt"]["results"][0]["outcome"],
        "read"
    );
    assert_eq!(routed["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        routed["receipt"]["results"][1]["correlationId"],
        "authority-1"
    );
    assert_eq!(
        routed["receipt"]["results"][1]["authority"],
        contexts[1]["target"]["authority"]
    );
    assert_eq!(
        routed["receipt"]["results"][1]["error"]["code"],
        "orchestration_store_unavailable"
    );
    assert_eq!(routed["receipt"]["results"][2]["outcome"], "read");
    assert_eq!(
        routed["receipt"]["results"][2]["correlationId"],
        "authority-2"
    );
    assert_eq!(
        routed["receipt"]["results"][2]["receipt"]["results"][0]["outcome"],
        "read"
    );
    for (context, expected_state) in contexts.iter().zip(["observed", "queued", "observed"]) {
        let delivery_json: String = sqlx::query_scalar(
            r#"
            SELECT delivery.delivery_json
            FROM workflow_interaction_deliveries AS delivery
            JOIN workflow_interaction_authorities AS authority
              ON authority.authority_key = delivery.authority_key
            WHERE authority.dispatch_id = ?1
              AND delivery.event_cursor = 1
              AND json_extract(delivery.delivery_json, '$.receipt.participant') = ?2
            "#,
        )
        .bind(context["target"]["dispatchId"].as_str().unwrap())
        .bind(context["coordinatorGrant"]["participant"].as_str().unwrap())
        .fetch_one(&fault_pool)
        .await
        .unwrap();
        let delivery: Value = serde_json::from_str(&delivery_json).unwrap();
        assert_eq!(delivery["receipt"]["state"], expected_state);
    }

    sqlx::query("DROP TRIGGER fail_middle_route_batch_delivery")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;

    batches[1]["request"]["schemaVersion"] = json!(2);
    let invalid_nested = invoke_orchestration(
        &state,
        "event-read-route-batch-invalid-nested",
        "events.read.route.batch",
        json!({ "schemaVersion": 1, "batches": batches }),
    )
    .await;
    assert_eq!(invalid_nested["receipt"]["results"][0]["outcome"], "read");
    assert_eq!(invalid_nested["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        invalid_nested["receipt"]["results"][1]["error"]["code"],
        "orchestration_request_invalid"
    );
    assert_eq!(
        invalid_nested["receipt"]["results"][1]["error"]["details"]["disposition"],
        "terminal"
    );
    assert_eq!(invalid_nested["receipt"]["results"][2]["outcome"], "read");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn event_read_route_batch_rejects_the_whole_envelope_before_service_calls() {
    let (root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (context, _session) = prepare_exact_session_run(&state).await;
    let item = json!({
        "correlationId": "subscription-valid",
        "request": {
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["coordinatorGrant"]["participant"],
            "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 10
        }
    });
    let valid_batch = json!({
        "correlationId": "authority-valid",
        "request": {
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "requests": [item]
        }
    });
    let mut invalid_later_batch = valid_batch.clone();
    invalid_later_batch["correlationId"] = json!("authority-malformed-later");
    let error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "event-read-route-batch-invalid-later",
            "events.read.route.batch",
            json!({
                "schemaVersion": 1,
                "batches": [valid_batch, invalid_later_batch]
            }),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "orchestration_request_invalid");
    assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);

    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let authority_key: String = sqlx::query_scalar(
        "SELECT authority_key FROM workflow_interaction_authorities WHERE dispatch_id = ?1",
    )
    .bind(context["target"]["dispatchId"].as_str().unwrap())
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    let delivery_json: String = sqlx::query_scalar(
        "SELECT delivery_json FROM workflow_interaction_deliveries WHERE authority_key = ?1 AND event_cursor = 1",
    )
    .bind(authority_key)
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    let delivery: Value = serde_json::from_str(&delivery_json).unwrap();
    assert_eq!(delivery["receipt"]["state"], "queued");
    fault_pool.close().await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn dispatch_context_batch_isolates_an_invalid_session_item() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let session = active.session.clone().unwrap();
    let mut invalid_session = session.clone();
    invalid_session.session_id.clear();

    let batch = invoke_orchestration(
        &state,
        "dispatch-context-invalid-item",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [invalid_session, session] }),
    )
    .await;

    assert_eq!(batch["receipt"]["results"][0]["outcome"], "failed");
    assert_eq!(
        batch["receipt"]["results"][0]["error"]["details"]["disposition"],
        "terminal"
    );
    assert_eq!(batch["receipt"]["results"][1]["outcome"], "found");
    assert_eq!(
        batch["receipt"]["results"][1]["session"],
        serde_json::to_value(&session).unwrap()
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn active_dispatch_rebinds_to_one_rehost_successor_and_replays() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let source = active.session.clone().unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "worker-instance-rehosted".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-host-rehosted".into(),
        terminal_epoch: "worker-terminal-rehosted".into(),
    };
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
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
    complete_fixture_managed_create(&state, &target, "worker-create-rehosted");
    let body = json!({
        "schemaVersion": 1,
        "operationId": "permission-mode-relaunch-1",
        "source": source,
        "target": target,
        "reboundAtMs": 1_200,
    });
    let inspection = invoke_orchestration(
        &state,
        "dispatch-session-inspect-source",
        "dispatch.session.inspect",
        json!({ "schemaVersion": 1, "session": source }),
    )
    .await;
    assert_eq!(inspection["receipt"]["outcome"], "active_dispatch");
    assert_eq!(
        inspection["receipt"]["target"]["dispatchId"],
        active.dispatch_id.as_str()
    );

    let first = invoke_orchestration(
        &state,
        "dispatch-session-rebind-1",
        "dispatch.session.rebind",
        body.clone(),
    )
    .await;
    assert_eq!(first["receipt"]["outcome"], "rebound");
    assert_eq!(first["receipt"]["taskId"], active.task_id.as_str());
    assert_eq!(first["receipt"]["dispatchId"], active.dispatch_id.as_str());
    assert_eq!(first["receipt"]["generation"], active.generation);
    assert_eq!(first["receipt"]["source"], body["source"]);
    assert_eq!(first["receipt"]["target"], body["target"]);

    let replay = invoke_orchestration(
        &state,
        "dispatch-session-rebind-replay",
        "dispatch.session.rebind",
        body.clone(),
    )
    .await;
    assert_eq!(replay["receipt"], first["receipt"]);

    let rebound = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(rebound.session.as_ref().unwrap(), &target);
    assert_eq!(
        rebound.effective_launch_idempotency_key.as_deref(),
        Some("worker-create-rehosted")
    );
    assert_eq!(
        rebound.launch_idempotency_key,
        active.launch_idempotency_key
    );
    let context = invoke_orchestration(
        &state,
        "dispatch-session-rebind-context",
        "dispatch.context.get",
        json!({ "schemaVersion": 1, "session": target }),
    )
    .await;
    assert_eq!(
        context["receipt"]["target"]["taskId"],
        active.task_id.as_str()
    );

    let stale = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "dispatch-session-rebind-stale-source",
            "dispatch.context.get",
            json!({ "schemaVersion": 1, "session": source }),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale.code, "orchestration_generation_conflict");
    assert_eq!(
        stale.disposition,
        BackendFailureDispositionV1::StaleGeneration
    );

    let batch = invoke_orchestration(
        &state,
        "dispatch-session-rebind-context-batch",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [target, source] }),
    )
    .await;
    assert_eq!(batch["receipt"]["results"][0]["outcome"], "found");
    assert_eq!(
        batch["receipt"]["results"][0]["context"],
        context["receipt"]
    );
    assert_eq!(batch["receipt"]["results"][1]["outcome"], "failed");
    assert_eq!(
        batch["receipt"]["results"][1]["error"]["details"]["disposition"],
        "stale_generation"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn active_dispatch_rebinds_after_idempotency_schema_defaults_evolve() {
    let (root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let active = invoke_orchestration(
        &state,
        "run-create-before-idempotency-schema-evolution",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let legacy_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let rewritten = sqlx::query(
        r#"
        UPDATE workflow_interaction_idempotency
        SET entry_json = json_remove(
            entry_json,
            '$.receipt.receipt.context.dispatchState',
            '$.receipt.receipt.context.successorRequired'
        )
        "#,
    )
    .execute(&legacy_pool)
    .await
    .unwrap();
    assert_eq!(rewritten.rows_affected(), 1);
    legacy_pool.close().await;

    let source: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted-after-schema-evolution".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "worker-instance-rehosted-after-schema-evolution".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-host-rehosted-after-schema-evolution".into(),
        terminal_epoch: "worker-terminal-rehosted-after-schema-evolution".into(),
    };
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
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
    let rebound = invoke_orchestration(
        &state,
        "dispatch-session-rebind-after-schema-evolution",
        "dispatch.session.rebind",
        json!({
            "schemaVersion": 1,
            "operationId": "rehost-after-idempotency-schema-evolution",
            "source": source,
            "target": target,
            "reboundAtMs": 1_200,
        }),
    )
    .await;

    assert_eq!(rebound["receipt"]["outcome"], "rebound");
    assert_eq!(
        rebound["receipt"]["dispatchId"],
        active["receipt"]["context"]["target"]["dispatchId"]
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn pty_rebind_rejects_a_successor_paired_with_the_prepared_root_before_writing() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let source = active.session.clone().unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "worker-instance-rehosted".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-host-rehosted".into(),
        terminal_epoch: "worker-terminal-rehosted".into(),
    };
    let error = state
        .store
        .rebind_orchestration_dispatch_session(
            &dure_app_sqlite::OrchestrationDispatchSessionRebindRequestV1 {
                schema_version: 1,
                operation_id: "invalid-successor-root-pair".into(),
                source: source.clone(),
                target,
                rebound_at_ms: 1_200,
            },
            Some(&active.launch_idempotency_key),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        dure_app::DomainStoreErrorV1::InvalidRecord {
            field: "effectiveLaunchIdempotencyKey",
            ..
        }
    ));
    let persisted = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(persisted.session.as_ref(), Some(&source));
    assert_eq!(
        persisted.effective_launch_idempotency_key,
        active.effective_launch_idempotency_key
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn current_pty_dispatch_with_an_effective_key_does_not_require_the_hmux_ledger() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Advanced {
        session_id: "worker-session-rehosted",
        launch_idempotency_key: "worker-create-rehosted",
    }])
    .await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    let target = active.session.clone().unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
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

    let reconciled = invoke_orchestration(
        &state,
        "current-pty-without-create-ledger",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": active.task_id,
                "dispatchId": active.dispatch_id,
                "generation": active.generation,
            },
            "target": target,
            "reconciledAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(reconciled["receipt"]["outcome"], "current");
    let persisted = state
        .store
        .delegate_once_receipt("workflow-control-plane-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        persisted.effective_launch_idempotency_key.as_deref(),
        Some("worker-create-rehosted")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn projected_dispatch_reconciles_from_durable_rehost_lineage() {
    let (root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let source = active.session.clone().unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "worker-instance-rehosted".into(),
        channel_epoch: "3".into(),
        host_instance_id: "worker-host-rehosted".into(),
        terminal_epoch: "worker-terminal-rehosted".into(),
    };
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
    complete_fixture_managed_create(&state, &target, "worker-create-rehosted");
    fs::write(
        discovery_root.join("rehost-resolution.json"),
        serde_json::to_vec(&json!({
            "schema": "hmux-managed-rehost-resolution-v1",
            "schemaVersion": 1,
            "state": "resolved",
            "operationIds": ["rehost-operation-1"],
            "sourceGeneration": source,
            "currentGeneration": target,
            "providerId": "codex",
            "permissionMode": "default",
        }))
        .unwrap(),
    )
    .unwrap();

    let reconciled = invoke_orchestration(
        &state,
        "dispatch-session-reconcile-rehost",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": active.task_id,
                "dispatchId": active.dispatch_id,
                "generation": active.generation,
            },
            "target": target,
            "reconciledAtMs": 1_200,
        }),
    )
    .await;

    assert_eq!(reconciled["receipt"]["outcome"], "rebound");
    assert_eq!(
        reconciled["receipt"]["dispatchId"],
        active.dispatch_id.as_str()
    );
    assert_eq!(reconciled["receipt"]["target"], json!(target));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn completed_projected_dispatch_reconciles_before_one_successor_enrollment() {
    let (root, state, launcher, prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let created = invoke_orchestration(
        &state,
        "run-create-completed-rehost-source",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let completed_context = created["receipt"]["context"].clone();
    let completed = invoke_orchestration(
        &state,
        "run-complete-before-rehost",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "run-complete-before-rehost",
            "messageId": "completion-before-rehost",
            "target": completed_context["target"],
            "expectedDispatchRevision": 1,
            "completedBy": completed_context["participant"],
            "endpointFence": completed_context["endpointFence"],
            "audience": { "grants": [completed_context["coordinatorGrant"].clone()] },
            "completionCapability": completed_context["completionCapability"],
            "title": "Reporting cycle complete",
            "resultMarkdown": "The reporting cycle completed before rehost.",
            "completedAtMs": 1_100
        }),
    )
    .await;
    assert_eq!(completed["receipt"]["dispatchState"], "completed");
    invoke_orchestration(
        &state,
        "run-events-observe-completed-before-rehost",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": completed_context["target"]["authority"],
            "target": completed_context["target"],
            "participant": completed_context["coordinatorGrant"]["participant"],
            "deliveryCapability": completed_context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 128
        }),
    )
    .await;
    let observed_source = invoke_orchestration(
        &state,
        "run-context-observed-completed-before-rehost",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(observed_source["receipt"]["dispatchState"], "completed");
    assert_eq!(observed_source["receipt"]["successorRequired"], true);

    let source: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "coordinator-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "coordinator-instance-rehosted".into(),
        channel_epoch: "2".into(),
        host_instance_id: "coordinator-host-rehosted".into(),
        terminal_epoch: "coordinator-terminal-rehosted".into(),
    };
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
            "operationIds": ["completed-reporting-rehost-1"],
            "sourceGeneration": source,
            "currentGeneration": target,
            "providerId": "codex",
            "permissionMode": "default",
        }))
        .unwrap(),
    )
    .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: AgentIdV1::new("coordinator-1").unwrap(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: target.session_id.clone(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 2,
                bound_at_ms: 1_150,
            },
            runtime_workspace_id: target.workspace_id.clone(),
            runner_principal: target.runner_principal.clone(),
            runner_instance: target.runner_instance.clone(),
            channel_epoch: target.channel_epoch.clone(),
            host_instance_id: target.host_instance_id.clone(),
            terminal_epoch: target.terminal_epoch.clone(),
            updated_at_ms: 1_150,
        })
        .await
        .unwrap();

    let reconciled = invoke_orchestration(
        &state,
        "dispatch-session-reconcile-completed-rehost",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": completed_context["target"]["taskId"],
                "dispatchId": completed_context["target"]["dispatchId"],
                "generation": completed_context["target"]["generation"],
            },
            "target": target,
            "reconciledAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(reconciled["receipt"]["outcome"], "rebound");
    assert_eq!(
        reconciled["receipt"]["dispatchId"],
        completed_context["target"]["dispatchId"]
    );
    assert_eq!(reconciled["receipt"]["target"], json!(target));
    let reconcile_replay = invoke_orchestration(
        &state,
        "dispatch-session-reconcile-completed-rehost-replay",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": completed_context["target"]["taskId"],
                "dispatchId": completed_context["target"]["dispatchId"],
                "generation": completed_context["target"]["generation"],
            },
            "target": target,
            "reconciledAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(reconcile_replay["receipt"]["outcome"], "current");
    assert_eq!(
        reconcile_replay["receipt"]["dispatchId"],
        completed_context["target"]["dispatchId"]
    );

    let rebound = invoke_orchestration(
        &state,
        "run-context-completed-after-rehost",
        "dispatch.context.get",
        json!({ "schemaVersion": 1, "session": target }),
    )
    .await;
    assert_eq!(rebound["receipt"]["target"], completed_context["target"]);
    assert_eq!(rebound["receipt"]["dispatchState"], "completed");
    assert_eq!(rebound["receipt"]["successorRequired"], true);
    assert_eq!(
        rebound["receipt"]["endpointFence"]["sessionIdentity"],
        serde_json::to_value(orchestration_session_identity(&target).unwrap()).unwrap()
    );

    let mut successor_body = existing_session_run_body();
    successor_body["session"] = serde_json::to_value(&target).unwrap();
    successor_body["idempotencyKey"] = json!("run-create-completed-rehost-successor");
    successor_body["createdAtMs"] = json!(1_300);
    let successor = invoke_orchestration(
        &state,
        "run-create-completed-rehost-successor",
        "run.create",
        successor_body.clone(),
    )
    .await;
    let replay = invoke_orchestration(
        &state,
        "run-create-completed-rehost-successor-replay",
        "run.create",
        successor_body,
    )
    .await;
    assert_eq!(replay["receipt"]["idempotent"], true);
    assert_eq!(
        replay["receipt"]["context"],
        successor["receipt"]["context"]
    );
    assert_ne!(
        successor["receipt"]["context"]["target"],
        completed_context["target"]
    );

    let verification_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(root.path().join("domain.sqlite"))
            .read_only(true),
    )
    .await
    .unwrap();
    let run_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_runs WHERE contribution_id = 'workflow.existing-session-reporting'",
    )
    .fetch_one(&verification_pool)
    .await
    .unwrap();
    let active_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_dispatches WHERE state = 'starting'")
            .fetch_one(&verification_pool)
            .await
            .unwrap();
    assert_eq!((run_count, active_count), (2, 1));
    verification_pool.close().await;
    assert!(launcher.requests().is_empty());
    assert!(prompt_deliverer.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn stalled_or_failed_activity_is_durable_and_never_resends_the_prompt() {
    for (outcome, expected_state, expected_code) in [
        (
            ActivityOutcome::Stalled("8"),
            WorkflowPromptActivityStateV1::Stalled,
            "workflow_prompt_stalled",
        ),
        (
            ActivityOutcome::Fail("workflow_prompt_activity_replay_gap", "10"),
            WorkflowPromptActivityStateV1::Failed,
            "workflow_prompt_activity_replay_gap",
        ),
    ] {
        let (_root, state, launcher, prompt_deliverer, activity_observer) =
            fixture_with_observation(
                vec![LaunchOutcome::Succeed],
                vec![DeliveryOutcome::Succeed],
                vec![outcome],
            )
            .await;
        let first = receipt(&delegate_once(&state, request()).await.unwrap());
        let activity = first
            .prompt_delivery
            .as_ref()
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .activity()
            .unwrap();
        assert_eq!(activity.state, expected_state);
        assert_eq!(activity.error_code.as_deref(), Some(expected_code));

        assert_eq!(
            receipt(&delegate_once(&state, request()).await.unwrap()),
            first
        );
        assert_eq!(launcher.requests().len(), 1);
        assert_eq!(prompt_deliverer.requests().len(), 1);
        assert_eq!(activity_observer.requests().len(), 1);
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn uncertain_response_stays_starting_and_replays_the_same_hmux_identity() {
    let (_root, state, launcher, prompt_deliverer) = fixture(vec![
        LaunchOutcome::Fail("hmux_managed_runtime_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let error = delegate_once(&state, request()).await.unwrap_err();
    assert_eq!(error.code, "hmux_managed_runtime_failed");
    assert_eq!(
        state
            .store
            .delegate_once_receipt("workflow-control-plane-1")
            .await
            .unwrap()
            .unwrap()
            .status,
        WorkflowDispatchStateV1::Starting
    );

    let replay = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(replay.status, WorkflowDispatchStateV1::Active);
    let requests = launcher.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].launch_idempotency_key,
        requests[1].launch_idempotency_key
    );
    assert_eq!(requests[0].session_id, requests[1].session_id);
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn coordinator_mismatch_fails_before_workflow_or_hmux_mutation() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let mut mismatched = request();
    mismatched.coordinator.binding_generation = 2;
    let error = delegate_once(&state, mismatched).await.unwrap_err();
    assert_eq!(error.code, "workflow_coordinator_binding_mismatch");
    assert!(
        state
            .store
            .delegate_once_receipt("workflow-control-plane-1")
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn target_runtime_and_provider_preflight_fail_before_persistence() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let mut cases = Vec::new();

    let mut target = request();
    target.idempotency_key = "workflow-invalid-target".into();
    target.target_reference = "backend-profile:remote".into();
    cases.push((target, "workflow_target_unavailable"));

    let mut runtime = request();
    runtime.idempotency_key = "workflow-invalid-runtime".into();
    runtime.runtime_kind_id = RuntimeKindIdV1::new("runtime.missing").unwrap();
    cases.push((runtime, "workflow_runtime_unavailable"));

    let mut provider = request();
    provider.idempotency_key = "workflow-invalid-provider".into();
    provider.provider_id = ProviderIdV1::new("gemini").unwrap();
    cases.push((provider, "workflow_provider_unavailable"));

    for (invalid, expected_code) in cases {
        let key = invalid.idempotency_key.clone();
        let error = delegate_once(&state, invalid).await.unwrap_err();
        assert_eq!(error.code, expected_code);
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
        assert!(
            state
                .store
                .delegate_once_receipt(&key)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(launcher.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn definitive_hmux_refusal_is_durable_and_recoverable_without_relaunch() {
    let (_root, state, launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Reject("hmux_managed_create_refused")]).await;
    let failed = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(failed.status, WorkflowDispatchStateV1::StartFailed);
    assert_eq!(
        failed.start_error_code.as_deref(),
        Some("hmux_managed_create_refused")
    );
    assert_eq!(
        receipt(&delegate_once(&state, request()).await.unwrap()),
        failed
    );
    assert_eq!(launcher.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn uncertain_prompt_write_is_never_replayed() {
    let (_root, state, launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Fail("hmux_input_receipt_timeout", true)],
    )
    .await;
    let error = delegate_once(&state, request()).await.unwrap_err();
    assert_eq!(error.code, "hmux_input_receipt_timeout");
    let uncertain = state
        .store
        .delegate_once_receipt("workflow-control-plane-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        uncertain.prompt_delivery.as_ref().unwrap().state,
        WorkflowPromptDeliveryStateV1::Uncertain
    );

    let replay = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(replay, uncertain);
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn definitive_prompt_refusal_is_recorded_without_replay() {
    let (_root, state, launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Fail(
            "workflow_prompt_provider_blocked",
            false,
        )],
    )
    .await;
    let failed = receipt(&delegate_once(&state, request()).await.unwrap());
    let prompt = failed.prompt_delivery.as_ref().unwrap();
    assert_eq!(prompt.state, WorkflowPromptDeliveryStateV1::Failed);
    assert_eq!(
        prompt.error_code.as_deref(),
        Some("workflow_prompt_provider_blocked")
    );

    assert_eq!(
        receipt(&delegate_once(&state, request()).await.unwrap()),
        failed
    );
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn existing_exact_session_creates_one_durable_reporting_run_without_pty_delivery() {
    let (root, state, launcher, prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;

    let unassigned = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "run-context-unassigned-session",
            "dispatch.context.get",
            json!({
                "schemaVersion": 1,
                "session": existing_session_run_body()["session"].clone()
            }),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(unassigned.code, "orchestration_generation_conflict");
    assert_eq!(
        unassigned.disposition,
        BackendFailureDispositionV1::Unassigned
    );
    let wire_error = backend_error_body(unassigned);
    assert_eq!(wire_error["code"], "orchestration_generation_conflict");
    assert_eq!(wire_error["details"]["disposition"], "unassigned");

    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_run_created_event
        BEFORE INSERT ON workflow_interaction_events
        WHEN json_extract(NEW.event_json, '$.kind.kind') = 'run_created'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected run Event');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let transaction_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "run-create-existing-session-fault",
            "run.create",
            existing_session_run_body(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(transaction_error.code, "orchestration_store_unavailable");
    let canonical_runs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_runs WHERE contribution_id = 'workflow.existing-session-reporting'",
    )
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    let audit_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_interaction_events WHERE json_extract(event_json, '$.kind.kind') = 'run_created'",
    )
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    assert_eq!((canonical_runs, audit_events), (0, 0));
    sqlx::query("DROP TRIGGER fail_run_created_event")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;

    let created = invoke_orchestration(
        &state,
        "run-create-existing-session",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let context = &created["receipt"]["context"];
    assert_eq!(created["method"], "run.create");
    assert_eq!(created["receipt"]["idempotent"], false);
    assert_eq!(created["receipt"]["event"]["kind"]["kind"], "run_created");
    assert_eq!(context["endpointFence"]["generation"], 1);
    assert_eq!(launcher.requests().len(), 0);
    assert_eq!(prompt_deliverer.requests().len(), 0);

    let events = invoke_orchestration(
        &state,
        "run-events-existing-session",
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
    assert_eq!(
        events["receipt"]["events"][0]["kind"]["kind"],
        "run_created"
    );
    assert_eq!(events["receipt"]["nextCursor"], 1);
    assert_eq!(events["receipt"]["deliveries"][0]["state"], "observed");

    let reopened = invoke_orchestration(
        &state,
        "run-context-existing-session",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(reopened["receipt"], *context);

    let mut retry_body = existing_session_run_body();
    retry_body["createdAtMs"] = json!(1_075);
    let replay = invoke_orchestration(
        &state,
        "run-create-existing-session-replay",
        "run.create",
        retry_body,
    )
    .await;
    assert_eq!(replay["receipt"]["context"], *context);
    assert_eq!(replay["receipt"]["idempotent"], true);
    assert_eq!(launcher.requests().len(), 0);
    assert_eq!(prompt_deliverer.requests().len(), 0);

    let mut replaced_session = existing_session_run_body();
    replaced_session["idempotencyKey"] = json!("run-create-existing-session-replaced");
    replaced_session["session"]["terminalEpoch"] = json!("replacement-terminal");
    let generation_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "run-create-existing-session-replaced",
            "run.create",
            replaced_session,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(generation_error.code, "orchestration_generation_conflict");

    let mut replaced_capability = existing_session_run_body();
    replaced_capability["integrationReceipt"]["digest"] = json!("b".repeat(64));
    let idempotency_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "run-create-existing-session-capability-conflict",
            "run.create",
            replaced_capability,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(idempotency_error.code, "orchestration_idempotency_conflict");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn durable_inbox_current_reconcile_ignores_a_shared_pty_create_authority() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let created = invoke_orchestration(
        &state,
        "run-create-durable-current-reconcile",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let context = created["receipt"]["context"].clone();
    let source: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let pty = receipt(&delegate_once(&state, request()).await.unwrap());
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&state.descriptor.database_path),
    )
    .await
    .unwrap();
    let updated = sqlx::query(
        r#"
        UPDATE workflow_dispatch_launches
        SET session_id = ?1,
            workspace_id = ?2,
            provider_id = ?3,
            runner_principal = ?4,
            runner_instance = ?5,
            channel_epoch = ?6,
            host_instance_id = ?7,
            terminal_epoch = ?8,
            effective_launch_idempotency_key = 'shared-pty-effective'
        WHERE dispatch_id = ?9
        "#,
    )
    .bind(&source.session_id)
    .bind(&source.workspace_id)
    .bind(source.provider_id.as_str())
    .bind(&source.runner_principal)
    .bind(&source.runner_instance)
    .bind(&source.channel_epoch)
    .bind(&source.host_instance_id)
    .bind(&source.terminal_epoch)
    .bind(pty.dispatch_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    pool.close().await;

    let reconciled = invoke_orchestration(
        &state,
        "run-durable-current-reconcile",
        "dispatch.session.reconcile-rehost",
        json!({
            "schemaVersion": 1,
            "expected": {
                "taskId": context["target"]["taskId"],
                "dispatchId": context["target"]["dispatchId"],
                "generation": context["target"]["generation"],
            },
            "target": source,
            "reconciledAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(reconciled["receipt"]["outcome"], "current");
    assert_eq!(
        fixture_effective_launch(&state, context["target"]["dispatchId"].as_str().unwrap()).await,
        None
    );
    assert_eq!(
        fixture_effective_launch(&state, pty.dispatch_id.as_str()).await,
        Some("shared-pty-effective".into())
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn durable_inbox_rebind_moves_only_the_session_without_a_create_receipt() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let created = invoke_orchestration(
        &state,
        "run-create-durable-rebind",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let context = created["receipt"]["context"].clone();
    let source: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let target = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "durable-rehosted-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "durable-rehosted-host".into(),
        terminal_epoch: "durable-rehosted-terminal".into(),
    };
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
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

    let rebound = invoke_orchestration(
        &state,
        "run-durable-rebind",
        "dispatch.session.rebind",
        json!({
            "schemaVersion": 1,
            "operationId": "durable-inbox-rebind-1",
            "source": source,
            "target": target,
            "reboundAtMs": 1_200,
        }),
    )
    .await;
    assert_eq!(rebound["receipt"]["outcome"], "rebound");
    assert_eq!(rebound["receipt"]["target"], json!(target));
    assert_eq!(
        fixture_effective_launch(&state, context["target"]["dispatchId"].as_str().unwrap()).await,
        None
    );
    let persisted = state
        .store
        .orchestration_session_for_dispatch_target(
            &TaskIdV1::new(context["target"]["taskId"].as_str().unwrap()).unwrap(),
            &DispatchIdV1::new(context["target"]["dispatchId"].as_str().unwrap()).unwrap(),
            context["target"]["generation"].as_i64().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(persisted, target);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn mixed_durable_and_drainable_pty_rebind_uses_the_exact_target_create_key() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    bind_fixture_worker_context(&state, &active).await;
    let source = active.session.clone().unwrap();
    let completed = receipt(
        &complete_delegate_once(
            &state,
            DelegateOnceCompleteBody {
                schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                task_id: active.task_id.clone(),
                dispatch_id: active.dispatch_id.clone(),
                generation: active.generation,
                session: source.clone(),
                result: Some("PTY work completed.".into()),
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(completed.status, WorkflowDispatchStateV1::Completed);

    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: AgentIdV1::new("coordinator-1").unwrap(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: source.session_id.clone(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 2,
                bound_at_ms: 1_250,
            },
            runtime_workspace_id: source.workspace_id.clone(),
            runner_principal: source.runner_principal.clone(),
            runner_instance: source.runner_instance.clone(),
            channel_epoch: source.channel_epoch.clone(),
            host_instance_id: source.host_instance_id.clone(),
            terminal_epoch: source.terminal_epoch.clone(),
            updated_at_ms: 1_250,
        })
        .await
        .unwrap();
    let current_session_path = state
        .hmux_identity
        .discovery_root
        .join("current-session.json");
    write_fixture_executable(
        &state.hmux_identity.executable_path,
        format!("#!/bin/sh\ncat '{}'\n", current_session_path.display()),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    fs::write(
        &current_session_path,
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": source.session_id,
            "workspace_id": source.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": source.provider_id,
            "runner_principal": source.runner_principal,
            "runner_instance": source.runner_instance,
            "channel_epoch": source.channel_epoch,
            "host_instance_id": source.host_instance_id,
            "terminal_epoch": source.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    let mut durable_body = existing_session_run_body();
    durable_body["session"] = serde_json::to_value(&source).unwrap();
    durable_body["idempotencyKey"] = json!("run-create-mixed-rebind");
    durable_body["createdAtMs"] = json!(1_300);
    let durable = invoke_orchestration(
        &state,
        "run-create-mixed-rebind",
        "run.create",
        durable_body,
    )
    .await;
    let durable_context = durable["receipt"]["context"].clone();

    let target = WorkflowSessionGenerationV1 {
        session_id: "mixed-worker-successor".into(),
        workspace_id: source.workspace_id.clone(),
        provider_id: source.provider_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: "mixed-successor-instance".into(),
        channel_epoch: "3".into(),
        host_instance_id: "mixed-successor-host".into(),
        terminal_epoch: "mixed-successor-terminal".into(),
    };
    fs::write(
        &current_session_path,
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
    complete_fixture_managed_create(&state, &target, "mixed-target-create");

    let rebound = invoke_orchestration(
        &state,
        "run-mixed-rebind",
        "dispatch.session.rebind",
        json!({
            "schemaVersion": 1,
            "operationId": "mixed-delivery-rebind-1",
            "source": source,
            "target": target,
            "reboundAtMs": 1_400,
        }),
    )
    .await;
    assert_eq!(rebound["receipt"]["outcome"], "rebound");
    assert_eq!(rebound["receipt"]["target"], json!(target));
    assert_eq!(
        fixture_effective_launch(
            &state,
            durable_context["target"]["dispatchId"].as_str().unwrap(),
        )
        .await,
        None
    );
    assert_eq!(
        fixture_effective_launch(&state, completed.dispatch_id.as_str()).await,
        Some("mixed-target-create".into())
    );
    let rebound_pty = state
        .store
        .delegate_once_receipt_for_dispatch(
            &completed.task_id,
            &completed.dispatch_id,
            completed.generation,
        )
        .await
        .unwrap();
    assert_eq!(rebound_pty.session.as_ref(), Some(&target));
    assert_eq!(
        rebound_pty.effective_launch_idempotency_key.as_deref(),
        Some("mixed-target-create")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn completed_reporting_dispatch_drains_before_returning_one_successor() {
    let (root, state, launcher, prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let first = invoke_orchestration(
        &state,
        "run-create-completed-session-first",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let first_context = first["receipt"]["context"].clone();

    let completion = invoke_orchestration(
        &state,
        "run-complete-existing-session-first",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "run-complete-existing-session-first",
            "messageId": "completion-existing-session-first",
            "target": first_context["target"],
            "expectedDispatchRevision": 1,
            "completedBy": first_context["participant"],
            "endpointFence": first_context["endpointFence"],
            "audience": { "grants": [first_context["coordinatorGrant"].clone()] },
            "completionCapability": first_context["completionCapability"],
            "title": "Reporting cycle complete",
            "resultMarkdown": "The first reporting cycle is complete.",
            "completedAtMs": 1_100
        }),
    )
    .await;
    assert_eq!(completion["receipt"]["dispatchState"], "completed");

    let completed_context = invoke_orchestration(
        &state,
        "run-context-completed-session",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(completed_context["receipt"]["dispatchState"], "completed");
    assert_eq!(completed_context["receipt"]["successorRequired"], false);

    let inspection = invoke_orchestration(
        &state,
        "run-inspect-completed-session",
        "dispatch.session.inspect",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(inspection["receipt"]["outcome"], "unassigned");

    let mut successor_body = existing_session_run_body();
    successor_body["integrationReceipt"]["version"] = json!("fixture-v2");
    successor_body["idempotencyKey"] = json!("run-create-existing-session-2");
    successor_body["createdAtMs"] = json!(1_200);
    let successor = invoke_orchestration(
        &state,
        "run-create-completed-session-successor",
        "run.create",
        successor_body.clone(),
    )
    .await;
    assert_eq!(successor["receipt"]["idempotent"], false);
    assert_ne!(
        successor["receipt"]["context"]["target"],
        first_context["target"]
    );
    assert_eq!(
        successor["receipt"]["context"]["endpointFence"]["sessionIdentity"],
        first_context["endpointFence"]["sessionIdentity"]
    );

    let session: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    let rehosted_session = WorkflowSessionGenerationV1 {
        session_id: "worker-session-rehosted".into(),
        workspace_id: session.workspace_id.clone(),
        provider_id: session.provider_id.clone(),
        runner_principal: session.runner_principal.clone(),
        runner_instance: "existing-runner-rehosted".into(),
        channel_epoch: "2".into(),
        host_instance_id: "existing-host-rehosted".into(),
        terminal_epoch: "existing-terminal-rehosted".into(),
    };
    fs::write(
        root.path().join("discovery/current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": rehosted_session.session_id,
            "workspace_id": rehosted_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": rehosted_session.provider_id,
            "runner_principal": rehosted_session.runner_principal,
            "runner_instance": rehosted_session.runner_instance,
            "channel_epoch": rehosted_session.channel_epoch,
            "host_instance_id": rehosted_session.host_instance_id,
            "terminal_epoch": rehosted_session.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: AgentIdV1::new("coordinator-1").unwrap(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: rehosted_session.session_id.clone(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 2,
                bound_at_ms: 1_225,
            },
            runtime_workspace_id: rehosted_session.workspace_id.clone(),
            runner_principal: rehosted_session.runner_principal.clone(),
            runner_instance: rehosted_session.runner_instance.clone(),
            channel_epoch: rehosted_session.channel_epoch.clone(),
            host_instance_id: rehosted_session.host_instance_id.clone(),
            terminal_epoch: rehosted_session.terminal_epoch.clone(),
            updated_at_ms: 1_225,
        })
        .await
        .unwrap();
    let mut enrolled_successor_body = existing_session_run_body();
    enrolled_successor_body["session"] = serde_json::to_value(&rehosted_session).unwrap();
    enrolled_successor_body["integrationReceipt"]["version"] = json!("fixture-v3");
    enrolled_successor_body["idempotencyKey"] = json!("run-create-rehosted-session-successor");
    enrolled_successor_body["createdAtMs"] = json!(1_250);
    let enrolled_successor = invoke_orchestration(
        &state,
        "run-create-rehosted-session-successor",
        "run.create",
        enrolled_successor_body,
    )
    .await;
    let rebound = invoke_orchestration(
        &state,
        "run-rebind-completed-session-lineage",
        "dispatch.session.rebind",
        json!({
            "schemaVersion": 1,
            "operationId": "existing-session-rehost-1",
            "source": session,
            "target": rehosted_session,
            "reboundAtMs": 1_300,
        }),
    )
    .await;
    assert_eq!(rebound["receipt"]["outcome"], "rebound");
    assert_eq!(
        rebound["receipt"]["dispatchId"],
        enrolled_successor["receipt"]["context"]["target"]["dispatchId"]
    );

    let first_target: InteractionTarget =
        serde_json::from_value(first_context["target"].clone()).unwrap();
    let reopened_store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        reopened_store
            .orchestration_target_for_exact_session(&rehosted_session)
            .await
            .unwrap(),
        first_target
    );
    reopened_store.close().await;

    let drainable = invoke_orchestration(
        &state,
        "run-context-drain-completed-session",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": rehosted_session
        }),
    )
    .await;
    assert_eq!(drainable["receipt"]["target"], first_context["target"]);
    assert_eq!(
        drainable["receipt"]["coordinatorGrant"],
        first_context["coordinatorGrant"]
    );
    assert_eq!(drainable["receipt"]["dispatchRevision"], 2);
    let drainable_batch = invoke_orchestration(
        &state,
        "run-context-drain-completed-session-batch",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [rehosted_session] }),
    )
    .await;
    assert_eq!(
        drainable_batch["receipt"]["results"][0]["context"],
        drainable["receipt"]
    );
    let drained = invoke_orchestration(
        &state,
        "run-events-drain-completed-session",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": first_context["target"]["authority"],
            "target": first_context["target"],
            "participant": first_context["coordinatorGrant"]["participant"],
            "deliveryCapability": first_context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 128
        }),
    )
    .await;
    assert!(
        drained["receipt"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"]["kind"] == "dispatch_completed")
    );
    assert!(
        drained["receipt"]["deliveries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|delivery| delivery["state"] == "observed")
    );

    let current = invoke_orchestration(
        &state,
        "run-context-after-completed-session-drain",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": rehosted_session
        }),
    )
    .await;
    assert_eq!(
        current["receipt"]["target"],
        enrolled_successor["receipt"]["context"]["target"]
    );
    assert_eq!(
        current["receipt"]["endpointFence"]["sessionIdentity"],
        drainable["receipt"]["endpointFence"]["sessionIdentity"]
    );
    assert_ne!(
        current["receipt"]["endpointFence"]["sessionIdentity"],
        successor["receipt"]["context"]["endpointFence"]["sessionIdentity"]
    );
    let current_batch = invoke_orchestration(
        &state,
        "run-context-after-completed-session-drain-batch",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [rehosted_session] }),
    )
    .await;
    assert_eq!(
        current_batch["receipt"]["results"][0]["context"],
        current["receipt"]
    );

    let stale_source = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "run-create-completed-session-successor-stale-source",
            "run.create",
            successor_body,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale_source.code, "orchestration_generation_conflict");
    let active = invoke_orchestration(
        &state,
        "run-inspect-successor-session",
        "dispatch.session.inspect",
        json!({
            "schemaVersion": 1,
            "session": rehosted_session
        }),
    )
    .await;
    assert_eq!(active["receipt"]["outcome"], "active_dispatch");
    assert_eq!(
        active["receipt"]["target"],
        enrolled_successor["receipt"]["context"]["target"]
    );
    let verification_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(root.path().join("domain.sqlite"))
            .read_only(true),
    )
    .await
    .unwrap();
    let run_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_runs WHERE contribution_id = 'workflow.existing-session-reporting'",
    )
    .fetch_one(&verification_pool)
    .await
    .unwrap();
    let completed_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_dispatches WHERE state = 'completed'")
            .fetch_one(&verification_pool)
            .await
            .unwrap();
    let active_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_dispatches WHERE state = 'starting'")
            .fetch_one(&verification_pool)
            .await
            .unwrap();
    let audit_event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_interaction_events WHERE json_extract(event_json, '$.kind.kind') IN ('run_created', 'dispatch_completed')",
    )
    .fetch_one(&verification_pool)
    .await
    .unwrap();
    assert_eq!(
        (run_count, completed_count, active_count, audit_event_count),
        (3, 1, 2, 4)
    );
    verification_pool.close().await;
    assert!(launcher.requests().is_empty());
    assert!(prompt_deliverer.requests().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn observed_completed_dispatch_remains_available_for_successor_enrollment() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let first = invoke_orchestration(
        &state,
        "run-create-observed-completed-session",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let first_context = first["receipt"]["context"].clone();
    invoke_orchestration(
        &state,
        "run-complete-observed-completed-session",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "run-complete-observed-completed-session",
            "messageId": "completion-observed-completed-session",
            "target": first_context["target"],
            "expectedDispatchRevision": 1,
            "completedBy": first_context["participant"],
            "endpointFence": first_context["endpointFence"],
            "audience": { "grants": [first_context["coordinatorGrant"].clone()] },
            "completionCapability": first_context["completionCapability"],
            "title": "Reporting cycle complete",
            "resultMarkdown": "The reporting cycle is complete.",
            "completedAtMs": 1_100
        }),
    )
    .await;
    invoke_orchestration(
        &state,
        "run-events-observe-completed-session",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": first_context["target"]["authority"],
            "target": first_context["target"],
            "participant": first_context["coordinatorGrant"]["participant"],
            "deliveryCapability": first_context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 128
        }),
    )
    .await;

    let completed = invoke_orchestration(
        &state,
        "run-context-observed-completed-session",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(completed["receipt"]["target"], first_context["target"]);
    assert_eq!(completed["receipt"]["dispatchState"], "completed");
    assert_eq!(completed["receipt"]["successorRequired"], true);
    let completed_batch = invoke_orchestration(
        &state,
        "run-context-observed-completed-session-batch",
        "dispatch.context.get.batch",
        json!({
            "schemaVersion": 1,
            "sessions": [existing_session_run_body()["session"].clone()]
        }),
    )
    .await;
    assert_eq!(
        completed_batch["receipt"]["results"][0]["context"],
        completed["receipt"]
    );

    let mut successor_body = existing_session_run_body();
    successor_body["idempotencyKey"] = json!("run-create-observed-completed-successor");
    successor_body["createdAtMs"] = json!(1_200);
    let successor = invoke_orchestration(
        &state,
        "run-create-observed-completed-successor",
        "run.create",
        successor_body.clone(),
    )
    .await;
    let replay = invoke_orchestration(
        &state,
        "run-create-observed-completed-successor-replay",
        "run.create",
        successor_body,
    )
    .await;
    assert_eq!(replay["receipt"]["idempotent"], true);
    assert_eq!(
        replay["receipt"]["context"],
        successor["receipt"]["context"]
    );

    let current = invoke_orchestration(
        &state,
        "run-context-observed-completed-successor",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    assert_eq!(current["receipt"], successor["receipt"]["context"]);
    assert_eq!(current["receipt"]["dispatchState"], "active");
    assert_eq!(current["receipt"]["successorRequired"], false);
}

async fn prepare_exact_session_run(state: &ServiceState) -> (Value, Value) {
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "coordinator-conversation")
        .await
        .unwrap();
    let run_body = existing_session_run_body();
    let created = invoke_orchestration(
        state,
        "assignment-create-existing-session",
        "run.create",
        run_body.clone(),
    )
    .await;
    let context = created["receipt"]["context"].clone();
    let preview = invoke_orchestration(
        state,
        "assignment-preview-existing-session",
        "dispatch.context.get.exact-session",
        json!({
            "schemaVersion": 1,
            "session": run_body["session"].clone()
        }),
    )
    .await;
    assert_eq!(preview["receipt"], context);
    (context, run_body["session"].clone())
}

async fn prepare_exact_session_message(state: &ServiceState) -> (Value, Value) {
    let (context, session) = prepare_exact_session_run(state).await;
    let body = json!({
        "schemaVersion": 1,
        "session": session,
        "expectedEndpointRef": context["endpointFence"]["endpointRef"].clone(),
        "idempotencyKey": "assignment-open-existing-session-1",
        "interactionId": "assignment-existing-session-1",
        "title": "Review the bounded change",
        "descriptionMarkdown": "Inspect the requested change and report through the durable inbox.",
        "openedAtMs": 1_100
    });
    (context, body)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn empty_event_read_does_not_persist_unchanged_orchestration_state() {
    let (root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (context, _session) = prepare_exact_session_run(&state).await;
    let target = context["target"].clone();
    let read_body = json!({
        "schemaVersion": 1,
        "authority": target["authority"],
        "target": target,
        "participant": context["coordinatorGrant"]["participant"],
        "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
        "after": 0,
        "limit": 10
    });
    let initial = invoke_orchestration(
        &state,
        "empty-event-read-initial",
        "events.read",
        read_body.clone(),
    )
    .await;
    assert_eq!(initial["receipt"]["events"].as_array().unwrap().len(), 1);
    let cursor = initial["receipt"]["nextCursor"].clone();

    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_event_read_delivery_write
        BEFORE UPDATE ON workflow_interaction_deliveries
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected event read delivery write');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();

    let replayed = invoke_orchestration(
        &state,
        "observed-event-read-replayed",
        "events.read",
        read_body.clone(),
    )
    .await;
    assert_eq!(replayed["receipt"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(replayed["receipt"]["deliveries"][0]["state"], "observed");
    assert_eq!(replayed["receipt"]["nextCursor"], cursor);

    let mut repeated_body = read_body.clone();
    repeated_body["after"] = cursor.clone();
    let repeated = invoke_orchestration(
        &state,
        "empty-event-read-repeated",
        "events.read",
        repeated_body.clone(),
    )
    .await;
    assert!(repeated["receipt"]["events"].as_array().unwrap().is_empty());
    assert_eq!(repeated["receipt"]["nextCursor"], cursor);

    sqlx::query("DROP TRIGGER fail_event_read_delivery_write")
        .execute(&fault_pool)
        .await
        .unwrap();
    invoke_orchestration(
        &state,
        "empty-event-read-open-message",
        "interaction.open",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "empty-event-read-open-message-1",
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "openedAtMs": 1_200,
            "interaction": {
                "kind": "message",
                "common": {
                    "id": "empty-event-read-message-1",
                    "target": context["target"],
                    "author": context["participant"],
                    "audience": { "grants": [context["coordinatorGrant"].clone()] },
                    "title": "A new durable update",
                    "descriptionMarkdown": "This update must make its delivery observable."
                },
                "purpose": "update"
            }
        }),
    )
    .await;
    sqlx::query(
        r#"
        CREATE TRIGGER fail_event_read_delivery_write
        BEFORE UPDATE ON workflow_interaction_deliveries
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected event read delivery write');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();

    let changed = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "changed-event-read",
            "events.read",
            repeated_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(changed.code, "orchestration_store_unavailable");
    // The store's reason travels with the refusal, so a failed write is not
    // reported the same way as a busy one.
    assert_eq!(
        changed
            .details
            .as_ref()
            .map(|details| &details["reasonCode"]),
        Some(&json!("adapter_unavailable"))
    );

    sqlx::query("DROP TRIGGER fail_event_read_delivery_write")
        .execute(&fault_pool)
        .await
        .unwrap();
    let delivered = invoke_orchestration(
        &state,
        "changed-event-read-retry",
        "events.read",
        repeated_body,
    )
    .await;
    assert_eq!(delivered["receipt"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(delivered["receipt"]["deliveries"][0]["state"], "observed");
    fault_pool.close().await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn event_read_batch_persists_once_and_rolls_back_observation_and_acknowledgement_together() {
    let (root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (context, _session) = prepare_exact_session_run(&state).await;
    let target = context["target"].clone();
    let batch_body = json!({
        "schemaVersion": 1,
        "authority": target["authority"],
        "requests": [
            {
                "correlationId": "observe-run-created",
                "request": {
                    "schemaVersion": 1,
                    "authority": target["authority"],
                    "target": target,
                    "participant": context["coordinatorGrant"]["participant"],
                    "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
                    "after": 0,
                    "limit": 10
                }
            },
            {
                "correlationId": "ack-run-created",
                "request": {
                    "schemaVersion": 1,
                    "authority": target["authority"],
                    "target": target,
                    "participant": context["coordinatorGrant"]["participant"],
                    "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
                    "after": 1,
                    "acknowledgement": {
                        "through": 1,
                        "idempotencyKey": "ack-event-batch-rollback-1",
                        "acknowledgementCapability": context["coordinatorGrant"]["deliveryCapability"]
                    },
                    "limit": 10
                }
            }
        ]
    });
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_event_read_batch_acknowledgement_write
        BEFORE INSERT ON workflow_interaction_acknowledgements
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected Event batch acknowledgement write');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();

    let failed = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "event-read-batch-failed-persist",
            "events.read.batch",
            batch_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(failed.code, "orchestration_store_unavailable");

    let authority_key: String = sqlx::query_scalar(
        "SELECT authority_key FROM workflow_interaction_authorities WHERE dispatch_id = ?1",
    )
    .bind(target["dispatchId"].as_str().unwrap())
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    let delivery_json: serde_json::Value = serde_json::from_str(
        &sqlx::query_scalar::<_, String>(
            "SELECT delivery_json FROM workflow_interaction_deliveries WHERE authority_key = ?1 AND event_cursor = 1",
        )
        .bind(&authority_key)
        .fetch_one(&fault_pool)
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(delivery_json["receipt"]["state"], "queued");
    let acknowledgement_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workflow_interaction_acknowledgements WHERE authority_key = ?1",
    )
    .bind(&authority_key)
    .fetch_one(&fault_pool)
    .await
    .unwrap();
    assert_eq!(acknowledgement_count, 0);

    sqlx::query("DROP TRIGGER fail_event_read_batch_acknowledgement_write")
        .execute(&fault_pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE event_read_batch_write_count (count INTEGER NOT NULL)")
        .execute(&fault_pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO event_read_batch_write_count (count) VALUES (0)")
        .execute(&fault_pool)
        .await
        .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER count_event_read_batch_delivery_write
        AFTER UPDATE ON workflow_interaction_deliveries
        BEGIN
            UPDATE event_read_batch_write_count SET count = count + 1;
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();

    let committed = invoke_orchestration(
        &state,
        "event-read-batch-committed",
        "events.read.batch",
        batch_body.clone(),
    )
    .await;
    assert_eq!(
        committed["receipt"]["results"][0]["receipt"]["deliveries"][0]["state"],
        "observed"
    );
    assert_eq!(
        committed["receipt"]["results"][1]["receipt"]["acknowledgement"]["delivery"]["state"],
        "acknowledged"
    );
    assert_eq!(
        committed["receipt"]["results"][1]["receipt"]["acknowledgement"]["idempotent"],
        false
    );
    let write_count: i64 = sqlx::query_scalar("SELECT count FROM event_read_batch_write_count")
        .fetch_one(&fault_pool)
        .await
        .unwrap();
    assert_eq!(write_count, 1);

    let replayed = invoke_orchestration(
        &state,
        "event-read-batch-replayed",
        "events.read.batch",
        batch_body,
    )
    .await;
    assert_eq!(
        replayed["receipt"]["results"][1]["receipt"]["acknowledgement"]["idempotent"],
        true
    );
    let replay_write_count: i64 =
        sqlx::query_scalar("SELECT count FROM event_read_batch_write_count")
            .fetch_one(&fault_pool)
            .await
            .unwrap();
    assert_eq!(replay_write_count, 1);
    fault_pool.close().await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn exact_session_decision_answer_derives_authority_after_validating_opaque_fences() {
    let (_root, state, _launcher, prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (context, session) = prepare_exact_session_run(&state).await;
    state
        .store
        .put_wake_batch(&AgentIdV1::new("coordinator-1").unwrap(), Some(60_000))
        .await
        .unwrap();
    let target = context["target"].clone();
    let opened = invoke_orchestration(
        &state,
        "exact-decision-open",
        "interaction.open",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "exact-decision-open-1",
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "openedAtMs": 1_200,
            "interaction": {
                "kind": "decision",
                "common": {
                    "id": "exact-decision-1",
                    "target": target,
                    "author": context["participant"],
                    "audience": { "grants": [context["coordinatorGrant"].clone()] },
                    "title": "Choose the deployment scope",
                    "descriptionMarkdown": "Select one scope for this generation."
                },
                "response": {
                    "kind": "select",
                    "options": [
                        { "id": "local", "label": "Local" },
                        { "id": "remote", "label": "Remote" }
                    ],
                    "minSelections": 1,
                    "maxSelections": 1
                },
                "replyCapability": context["coordinatorReplyCapability"]
            }
        }),
    )
    .await;
    assert_eq!(opened["receipt"]["dispatchState"], "blocked");
    assert!(
        opened["receipt"]["deliveries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["wake"]["reasonCode"] != "batched_until_digest")
    );

    let answer_body = json!({
        "schemaVersion": 1,
        "session": session,
        "expectedDispatchRevision": 2,
        "expectedReplyCapability": context["coordinatorReplyCapability"],
        "idempotencyKey": "exact-decision-answer-1",
        "interactionId": "exact-decision-1",
        "expectedRevision": 1,
        "answer": { "kind": "select", "optionIds": ["local"] },
        "answeredAtMs": 1_300
    });
    let mut stale_capability = answer_body.clone();
    stale_capability["expectedReplyCapability"] = json!("capability-stale-reply");
    stale_capability["idempotencyKey"] = json!("exact-decision-stale-capability");
    let stale_capability_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "exact-decision-stale-capability",
            "interaction.decision.answer.exact-session",
            stale_capability,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        stale_capability_error.code,
        "orchestration_generation_conflict"
    );
    assert_eq!(
        stale_capability_error.disposition,
        BackendFailureDispositionV1::StaleGeneration
    );

    let mut stale_dispatch_revision = answer_body.clone();
    stale_dispatch_revision["expectedDispatchRevision"] = json!(1);
    stale_dispatch_revision["idempotencyKey"] = json!("exact-decision-stale-dispatch");
    let stale_dispatch_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "exact-decision-stale-dispatch",
            "interaction.decision.answer.exact-session",
            stale_dispatch_revision,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale_dispatch_error.code, "orchestration_revision_conflict");
    assert_eq!(
        stale_dispatch_error.disposition,
        BackendFailureDispositionV1::StaleGeneration
    );

    let mut stale_session = answer_body.clone();
    stale_session["session"]["terminalEpoch"] = json!("terminal-stale");
    stale_session["idempotencyKey"] = json!("exact-decision-stale-session");
    let stale_session_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "exact-decision-stale-session",
            "interaction.decision.answer.exact-session",
            stale_session,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        stale_session_error.code,
        "orchestration_generation_conflict"
    );
    assert_eq!(
        stale_session_error.disposition,
        BackendFailureDispositionV1::StaleGeneration
    );

    let still_open = invoke_orchestration(
        &state,
        "exact-decision-read-after-stale-answers",
        "interaction.get",
        json!({
            "schemaVersion": 1,
            "authority": target["authority"],
            "interactionId": "exact-decision-1",
            "participant": context["coordinatorGrant"]["participant"],
            "readCapability": context["coordinatorGrant"]["deliveryCapability"]
        }),
    )
    .await;
    assert_eq!(still_open["receipt"]["state"]["state"], "open");
    assert_eq!(still_open["receipt"]["common"]["revision"], 1);

    let answered = invoke_orchestration(
        &state,
        "exact-decision-answer",
        "interaction.decision.answer.exact-session",
        answer_body.clone(),
    )
    .await;
    assert_eq!(answered["receipt"]["dispatchState"], "active");
    let worker_delivery = answered["receipt"]["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|delivery| {
            delivery["endpoint"]["sessionIdentity"] == context["endpointFence"]["sessionIdentity"]
        })
        .unwrap();
    assert_eq!(worker_delivery["wake"]["state"], "triggered");
    let wake_requests = prompt_deliverer.requests();
    assert_eq!(wake_requests.len(), 1);
    assert_eq!(
        wake_requests[0].handoff,
        format!(
            "Dure inbox message: {}\nRead and acknowledge it with the installed dure-orchestration tools.",
            &worker_delivery["receiptId"]
                .as_str()
                .unwrap()
                .strip_prefix("delivery-")
                .unwrap()[..12]
        )
    );
    // A view showing this wake reads the Decision's title and the answer.
    let woken = invoke_orchestration(
        &state,
        "exact-decision-answer-woken",
        "interaction.wake.inspect",
        json!({ "schemaVersion": 1, "reference": worker_delivery["receiptId"] }),
    )
    .await;
    assert_eq!(woken["receipt"]["total"], 1);
    let message = &woken["receipt"]["messages"][0];
    assert_eq!(message["kind"], "answer");
    assert_eq!(message["title"], "Choose the deployment scope");
    assert_eq!(message["text"], "Local");
    let exact_replay = invoke_orchestration(
        &state,
        "exact-decision-answer-replay",
        "interaction.decision.answer.exact-session",
        answer_body,
    )
    .await;
    assert_eq!(exact_replay["receipt"]["idempotent"], true);
    assert!(
        exact_replay["receipt"]["deliveries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|delivery| delivery["wake"]["state"] == "triggered")
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);

    let generic_replay = invoke_orchestration(
        &state,
        "exact-decision-generic-replay",
        "interaction.answer",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "exact-decision-answer-1",
            "interactionId": "exact-decision-1",
            "target": target,
            "expectedRevision": 1,
            "expectedDispatchRevision": 2,
            "answeredBy": context["coordinatorGrant"]["participant"],
            "replyCapability": context["coordinatorReplyCapability"],
            "answer": { "kind": "select", "optionIds": ["local"] },
            "answeredAtMs": 1_300
        }),
    )
    .await;
    assert_eq!(generic_replay["receipt"]["idempotent"], true);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn exact_existing_session_persists_then_wakes_once_without_replaying_message_content() {
    let (root, state, launcher, prompt_deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    let (created_context, body) = prepare_exact_session_message(&state).await;
    let legacy_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE workflow_interaction_authorities SET worker_endpoint_json = json_remove(worker_endpoint_json, '$.wakeCapability')",
    )
    .execute(&legacy_pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE workflow_interaction_deliveries SET delivery_json = json_remove(delivery_json, '$.wake_capability')",
    )
    .execute(&legacy_pool)
    .await
    .unwrap();
    legacy_pool.close().await;
    let restored = invoke_orchestration(
        &state,
        "assignment-preview-legacy-existing-session",
        "dispatch.context.get.exact-session",
        json!({
            "schemaVersion": 1,
            "session": existing_session_run_body()["session"].clone()
        }),
    )
    .await;
    let context = restored["receipt"].clone();
    assert!(context["wakeCapability"].as_str().is_some());
    assert_ne!(context["wakeCapability"], created_context["wakeCapability"]);
    let opened = invoke_orchestration(
        &state,
        "assignment-open-existing-session",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(opened["receipt"]["interaction"]["kind"], "message");
    assert_eq!(opened["receipt"]["interaction"]["purpose"], "update");
    assert_eq!(opened["receipt"]["idempotent"], false);
    assert_eq!(opened["receipt"]["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(
        opened["receipt"]["deliveries"][0]["endpoint"]["sessionIdentity"],
        context["endpointFence"]["sessionIdentity"]
    );
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "triggered"
    );
    assert_eq!(launcher.requests().len(), 0);
    let wake_requests = prompt_deliverer.requests();
    assert_eq!(wake_requests.len(), 1);
    assert_eq!(
        wake_requests[0].intent,
        WorkflowPromptDeliveryIntentV1::AgentMessage {
            work_message: false,
            provider_conversation_id: "coordinator-conversation".into(),
            limit_resets_at_ms: None,
            // The one message waits, from no recorded sender.
            held_messages: Some(dure_app::HeldMessagesV1 {
                count: 1,
                senders: vec![dure_app::HeldMessagesSenderV1 {
                    agent_id: None,
                    label: None,
                    decision_answer: false,
                    messages: 1,
                }],
            }),
        }
    );
    assert_eq!(
        wake_requests[0].handoff,
        format!(
            "Dure inbox message: {}\nRead and acknowledge it with the installed dure-orchestration tools.",
            &opened["receipt"]["deliveries"][0]["receiptId"]
                .as_str()
                .unwrap()
                .strip_prefix("delivery-")
                .unwrap()[..12]
        )
    );
    assert!(
        !wake_requests[0]
            .handoff
            .contains("Inspect the requested change")
    );

    let replay = invoke_orchestration(
        &state,
        "assignment-open-existing-session-replay",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(
        replay["receipt"]["interaction"],
        opened["receipt"]["interaction"]
    );
    assert_eq!(replay["receipt"]["idempotent"], true);
    assert_eq!(prompt_deliverer.requests().len(), 1);

    let persisted_context: DispatchContextReceipt =
        serde_json::from_value(context.clone()).unwrap();
    let reopened_store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let persisted_wake = reopened_store
        .interaction_service()
        .transition_delivery_wake(
            agent_orchestration::contract::TransitionDeliveryWakeRequest {
                schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
                authority: persisted_context.target.authority,
                receipt_id: serde_json::from_value(
                    opened["receipt"]["deliveries"][0]["receiptId"].clone(),
                )
                .unwrap(),
                endpoint_fence: persisted_context.endpoint_fence,
                wake_capability: persisted_context.wake_capability,
                transition: agent_orchestration::contract::DeliveryWakeTransition::Request,
                transitioned_at_ms: 1_101,
            },
        )
        .await
        .unwrap();
    assert!(!persisted_wake.applied);
    assert_eq!(
        persisted_wake.delivery.wake.unwrap().state,
        agent_orchestration::contract::DeliveryWakeState::Triggered
    );
    reopened_store.close().await;

    let mut stale_endpoint = body.clone();
    stale_endpoint["expectedEndpointRef"] = json!("endpoint-stale-assignment");
    stale_endpoint["idempotencyKey"] = json!("assignment-open-stale-endpoint");
    stale_endpoint["interactionId"] = json!("assignment-stale-endpoint");
    let endpoint_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "assignment-open-stale-endpoint",
            "interaction.message.open.exact-session",
            stale_endpoint,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(endpoint_error.code, "orchestration_generation_conflict");
    assert_eq!(
        endpoint_error.disposition,
        BackendFailureDispositionV1::Terminal
    );

    let mut replacement = body;
    replacement["session"]["terminalEpoch"] = json!("replacement-terminal");
    replacement["idempotencyKey"] = json!("assignment-open-replacement");
    replacement["interactionId"] = json!("assignment-replacement");
    let generation_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "assignment-open-replacement",
            "interaction.message.open.exact-session",
            replacement,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(generation_error.code, "orchestration_generation_conflict");
    assert_eq!(
        generation_error.disposition,
        BackendFailureDispositionV1::Terminal
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_wake_refused_by_a_busy_worker_is_delivered_once_the_worker_can_take_it() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false),
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (_context, mut body) = prepare_exact_session_message(&state).await;
    let opened_at = crate::now_ms().unwrap();
    body["openedAtMs"] = json!(opened_at);
    let opened = invoke_orchestration(
        &state,
        "open-while-worker-busy",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "queued_until_next_turn"
    );
    let wake_state = |label: &'static str| {
        let state = &state;
        let body = body.clone();
        async move {
            invoke_orchestration(state, label, "interaction.message.open.exact-session", body).await
                ["receipt"]["deliveries"][0]["wake"]["state"]
                .clone()
        }
    };

    let mut attempted = std::collections::HashMap::new();
    crate::interaction_wake::retry_queued_wakes(&state, opened_at + 1_000, &mut attempted).await;
    assert_eq!(
        prompt_deliverer.requests().len(),
        1,
        "a just-queued wake waits for its retry interval"
    );

    let later = opened_at + 60 * 60_000;
    crate::interaction_wake::retry_queued_wakes(&state, later, &mut attempted).await;
    assert_eq!(prompt_deliverer.requests().len(), 2);
    assert_eq!(
        wake_state("replay-still-busy").await,
        "queued_until_next_turn"
    );
    crate::interaction_wake::retry_queued_wakes(&state, later + 1_000, &mut attempted).await;
    assert_eq!(
        prompt_deliverer.requests().len(),
        2,
        "a refused retry waits for the next interval"
    );

    let idle = later + 2 * 60 * 60_000;
    crate::interaction_wake::retry_queued_wakes(&state, idle, &mut attempted).await;
    let requests = prompt_deliverer.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].handoff, requests[0].handoff);
    assert_eq!(wake_state("replay-woken").await, "triggered");
    crate::interaction_wake::retry_queued_wakes(&state, idle + 60 * 60_000, &mut attempted).await;
    assert_eq!(prompt_deliverer.requests().len(), 3);
}

/// A worker stopped at a provider limit holds the wake without writing it.
/// The wake waits with that reason, so `dure send` can say why, and time
/// spent held does not count against its 24-hour retry window: a message
/// opened more than a day ago is still delivered once the hold ends, while
/// one that waited as long for any other reason is not retried again.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_wake_held_at_a_provider_limit_keeps_its_retry_window() {
    for (refusal, retried) in [
        ("hmux_input_held_at_limit", true),
        ("hmux_agent_prompt_runtime_changed", false),
    ] {
        let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
            Vec::new(),
            vec![
                DeliveryOutcome::Fail(refusal, false),
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        let (_context, mut body) = prepare_exact_session_message(&state).await;
        let now = crate::now_ms().unwrap();
        body["openedAtMs"] = json!(now - 30 * 60 * 60_000);
        let opened = invoke_orchestration(
            &state,
            "open-a-day-ago",
            "interaction.message.open.exact-session",
            body.clone(),
        )
        .await;
        let wake = &opened["receipt"]["deliveries"][0]["wake"];
        assert_eq!(wake["state"], "queued_until_next_turn", "{refusal}");
        assert_eq!(wake["reasonCode"], refusal);

        let mut attempted = std::collections::HashMap::new();
        crate::interaction_wake::retry_queued_wakes(&state, now + 60 * 60_000, &mut attempted)
            .await;
        let requests = prompt_deliverer.requests();
        assert_eq!(requests.len(), if retried { 2 } else { 1 }, "{refusal}");
        if retried {
            assert!(matches!(
                requests[1].intent,
                WorkflowPromptDeliveryIntentV1::AgentMessage { .. }
            ));
            let replayed = invoke_orchestration(
                &state,
                "replay-after-limit",
                "interaction.message.open.exact-session",
                body,
            )
            .await;
            assert_eq!(
                replayed["receipt"]["deliveries"][0]["wake"]["state"],
                "triggered"
            );
        }
    }
}

/// A worker's acknowledgement also reads the Events after its cursor. A
/// message that arrived while the worker was finishing that turn is then read
/// but not handled, and nothing else wakes the idle worker for it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_deferred_wake_retries_until_the_worker_acknowledges_its_message() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false),
        ],
    )
    .await;
    let (context, body) = prepare_exact_session_message(&state).await;
    let opened_at = crate::now_ms().unwrap();
    let open = |interaction_id: &'static str| {
        let state = &state;
        let mut body = body.clone();
        body["idempotencyKey"] = json!(format!("open-{interaction_id}"));
        body["interactionId"] = json!(interaction_id);
        body["openedAtMs"] = json!(opened_at);
        async move {
            invoke_orchestration(
                state,
                interaction_id,
                "interaction.message.open.exact-session",
                body,
            )
            .await["receipt"]["deliveries"][0]
                .clone()
        }
    };
    let read = |label: &'static str, after: &Value, acknowledge: bool| {
        let state = &state;
        let mut request = json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["participant"],
            "deliveryCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
            "after": after,
            "limit": 10
        });
        if acknowledge {
            request["acknowledgement"] = json!({
                "through": after,
                "idempotencyKey": label,
                "acknowledgementCapability": context["acknowledgementCapability"]
            });
        }
        async move {
            invoke_orchestration(state, label, "events.read", request).await["receipt"].clone()
        }
    };

    let handled = open("handled-message").await;
    assert_eq!(handled["wake"]["state"], "triggered");
    read("worker-turn-reads-inbox", &json!(0), false).await;
    let arrived = open("arrived-while-turn-ends").await;
    assert_eq!(arrived["wake"]["state"], "queued_until_next_turn");
    let acknowledged = read("worker-acknowledges-handled", &handled["eventCursor"], true).await;
    assert_eq!(
        acknowledged["deliveries"][0]["receiptId"],
        arrived["receiptId"]
    );
    assert_eq!(
        acknowledged["deliveries"][0]["state"], "observed",
        "the acknowledgement read the message that arrived during the turn"
    );

    let mut attempted = std::collections::HashMap::new();
    crate::interaction_wake::retry_queued_wakes(&state, opened_at + 60 * 60_000, &mut attempted)
        .await;
    let requests = prompt_deliverer.requests();
    assert_eq!(
        requests.len(),
        3,
        "the idle worker is woken for the message"
    );
    assert_eq!(requests[2].handoff, requests[1].handoff);
    assert_eq!(
        open("arrived-while-turn-ends").await["wake"]["state"],
        "triggered"
    );

    let ignored = open("acknowledged-before-retry").await;
    assert_eq!(ignored["wake"]["state"], "queued_until_next_turn");
    read("worker-reads-next", &arrived["eventCursor"], false).await;
    read("worker-acknowledges-all", &ignored["eventCursor"], true).await;
    crate::interaction_wake::retry_queued_wakes(
        &state,
        opened_at + 2 * 60 * 60_000,
        &mut attempted,
    )
    .await;
    assert_eq!(
        prompt_deliverer.requests().len(),
        4,
        "an acknowledged message needs no wake"
    );
}

/// Claude can continue a conversation under a new id, or start a new one with
/// /clear, without leaving its exact Session generation. The Host then admits
/// prompts only for that current conversation, so a wake aimed at the id the
/// Agent was bound with would be refused on every retry while the worker sits
/// idle.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_wake_targets_the_conversation_its_session_runs_now() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (_context, mut body) = prepare_exact_session_message(&state).await;
    let opened_at = crate::now_ms().unwrap();
    body["openedAtMs"] = json!(opened_at);
    let opened = invoke_orchestration(
        &state,
        "open-before-continuation",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "queued_until_next_turn"
    );
    let conversation = |request: &WorkflowPromptDeliveryRequestV1| match &request.intent {
        WorkflowPromptDeliveryIntentV1::AgentMessage {
            provider_conversation_id,
            ..
        } => provider_conversation_id.clone(),
        intent => panic!("a wake is an agent message to its conversation, not {intent:?}"),
    };
    assert_eq!(
        conversation(&prompt_deliverer.requests()[0]),
        "coordinator-conversation",
        "without a Host identity the wake keeps the bound conversation"
    );

    let session = &body["session"];
    let fence = |extra: Value| {
        let mut value = json!({
            "session_id": session["sessionId"],
            "workspace_id": session["workspaceId"],
            "runner_principal": session["runnerPrincipal"],
            "runner_instance": session["runnerInstance"],
            "channel_epoch": session["channelEpoch"],
            "host_instance_id": session["hostInstanceId"],
            "terminal_epoch": session["terminalEpoch"],
            "provider_id": session["providerId"],
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    };
    fs::write(
        state.hmux_identity.discovery_root.join(format!(
            "session-{}.json",
            session["sessionId"].as_str().unwrap()
        )),
        serde_json::to_vec(&fence(json!({
            "schema_version": 1,
            "session_class": "managed",
            "lifecycle": "ready",
            "health": "healthy",
            "providerConversationIdentity": fence(json!({
                "conversation_id": "coordinator-continued",
            })),
        })))
        .unwrap(),
    )
    .unwrap();

    let mut attempted = std::collections::HashMap::new();
    crate::interaction_wake::retry_queued_wakes(&state, opened_at + 60 * 60_000, &mut attempted)
        .await;
    let requests = prompt_deliverer.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(conversation(&requests[1]), "coordinator-continued");
    assert_eq!(requests[1].handoff, requests[0].handoff);
    let replay = invoke_orchestration(
        &state,
        "replay-after-continuation",
        "interaction.message.open.exact-session",
        body,
    )
    .await;
    assert_eq!(
        replay["receipt"]["deliveries"][0]["wake"]["state"],
        "triggered"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn completed_exact_session_receives_updates_without_reopening_its_dispatch() {
    let (root, state, launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail(
            "workflow_prompt_provider_busy",
            false,
        )],
    )
    .await;
    let (context, mut body) = prepare_exact_session_message(&state).await;
    let session = body["session"].clone();
    let completed = invoke_orchestration(
        &state,
        "complete-before-handoff",
        "dispatch.complete",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "complete-before-handoff",
            "messageId": "completion-before-handoff",
            "target": context["target"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "completedBy": context["participant"],
            "endpointFence": context["endpointFence"],
            "audience": { "grants": [context["coordinatorGrant"]] },
            "completionCapability": context["completionCapability"],
            "title": "Previous work completed",
            "resultMarkdown": "Preserve this result.",
            "completedAtMs": 1_100
        }),
    )
    .await;
    body["openedAtMs"] = json!(1_200);
    let opened = invoke_orchestration(
        &state,
        "handoff-after-completion",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(opened["receipt"]["dispatchState"], "completed");
    assert_eq!(opened["receipt"]["interaction"]["purpose"], "update");
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "queued_until_next_turn"
    );
    let replay = invoke_orchestration(
        &state,
        "handoff-after-completion-replay",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(replay["receipt"]["idempotent"], true);
    assert_eq!(
        replay["receipt"]["interaction"],
        opened["receipt"]["interaction"]
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    assert!(launcher.requests().is_empty());

    let mut successor_body = existing_session_run_body();
    successor_body["idempotencyKey"] = json!("reporting-successor-after-handoff");
    successor_body["createdAtMs"] = json!(1_300);
    let successor = invoke_orchestration(
        &state,
        "reporting-successor-after-handoff",
        "run.create",
        successor_body,
    )
    .await;
    invoke_orchestration(
        &state,
        "observe-prior-coordinator-completion",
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
    let pending = invoke_orchestration(
        &state,
        "context-with-pending-worker-handoff",
        "dispatch.context.get.exact-session",
        json!({ "schemaVersion": 1, "session": session }),
    )
    .await;
    assert_eq!(pending["receipt"]["target"], context["target"]);
    assert_eq!(pending["receipt"]["dispatchRevision"], 2);
    assert_eq!(pending["receipt"]["dispatchState"], "completed");
    assert_eq!(pending["receipt"]["successorRequired"], false);
    let batch = invoke_orchestration(
        &state,
        "batch-context-with-pending-worker-handoff",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [session] }),
    )
    .await;
    assert_eq!(
        batch["receipt"]["results"][0]["context"],
        pending["receipt"]
    );
    let completion_message = invoke_orchestration(
        &state,
        "read-preserved-completion-after-handoff",
        "interaction.get",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "interactionId": "completion-before-handoff",
            "participant": context["coordinatorGrant"]["participant"],
            "readCapability": context["coordinatorGrant"]["deliveryCapability"]
        }),
    )
    .await;
    assert_eq!(
        completion_message["receipt"],
        completed["receipt"]["message"]
    );

    let fixture_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let message_cursor = opened["receipt"]["events"][0]["cursor"].as_i64().unwrap();
    let event_json: String =
        sqlx::query_scalar("SELECT event_json FROM workflow_interaction_events WHERE cursor = ?1")
            .bind(message_cursor)
            .fetch_one(&fixture_pool)
            .await
            .unwrap();
    sqlx::query(
        "UPDATE workflow_interaction_events SET event_json = 'invalid-json' WHERE cursor = ?1",
    )
    .bind(message_cursor)
    .execute(&fixture_pool)
    .await
    .unwrap();
    let corrupt = invoke_orchestration(
        &state,
        "batch-context-with-corrupt-worker-handoff",
        "dispatch.context.get.batch",
        json!({ "schemaVersion": 1, "sessions": [session] }),
    )
    .await;
    sqlx::query("UPDATE workflow_interaction_events SET event_json = ?1 WHERE cursor = ?2")
        .bind(event_json)
        .bind(message_cursor)
        .execute(&fixture_pool)
        .await
        .unwrap();
    fixture_pool.close().await;
    assert_eq!(corrupt["receipt"]["results"][0]["outcome"], "failed");

    let reopened = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        reopened
            .orchestration_target_for_exact_session(
                &serde_json::from_value(session.clone()).unwrap()
            )
            .await
            .unwrap(),
        serde_json::from_value(context["target"].clone()).unwrap()
    );
    reopened.close().await;
    let read = invoke_orchestration(
        &state,
        "read-worker-handoff-after-completion",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "target": context["target"],
            "participant": context["participant"],
            "deliveryCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
            "after": 0,
            "limit": 128
        }),
    )
    .await;
    assert!(
        read["receipt"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| { event["kind"]["interactionId"] == body["interactionId"] })
    );
    let message = invoke_orchestration(
        &state,
        "get-worker-handoff-after-completion",
        "interaction.get",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "interactionId": body["interactionId"],
            "participant": context["participant"],
            "readCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"]
        }),
    )
    .await;
    assert_eq!(message["receipt"], opened["receipt"]["interaction"]);
    let current = invoke_orchestration(
        &state,
        "context-after-worker-handoff-read",
        "dispatch.context.get.exact-session",
        json!({ "schemaVersion": 1, "session": session }),
    )
    .await;
    assert_eq!(
        current["receipt"]["target"],
        successor["receipt"]["context"]["target"]
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn uncertain_exact_session_wake_is_never_replayed() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail("hmux_input_receipt_timeout", true)],
    )
    .await;
    let (_context, body) = prepare_exact_session_message(&state).await;
    let opened = invoke_orchestration(
        &state,
        "assignment-open-existing-session",
        "interaction.message.open.exact-session",
        body.clone(),
    )
    .await;
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["state"],
        "uncertain"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);

    let replay = invoke_orchestration(
        &state,
        "assignment-open-existing-session-replay",
        "interaction.message.open.exact-session",
        body,
    )
    .await;
    assert_eq!(
        replay["receipt"]["deliveries"][0]["wake"]["state"],
        "uncertain"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn busy_exact_session_keeps_the_durable_message_queued_without_input() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail(
            "workflow_prompt_provider_busy",
            false,
        )],
    )
    .await;
    let (_context, body) = prepare_exact_session_message(&state).await;
    let opened = invoke_orchestration(
        &state,
        "assignment-open-existing-session",
        "interaction.message.open.exact-session",
        body,
    )
    .await;
    let wake = &opened["receipt"]["deliveries"][0]["wake"];
    assert_eq!(wake["state"], "queued_until_next_turn");
    assert_eq!(wake["reasonCode"], "workflow_prompt_provider_busy");
    assert_eq!(opened["receipt"]["interaction"]["kind"], "message");
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn production_sqlite_orchestration_store_conforms_to_the_human_decision_loop_without_pty_delivery()
 {
    let (root, state, _launcher, prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let active = receipt(&delegate_once(&state, request()).await.unwrap());
    assert_eq!(prompt_deliverer.requests().len(), 1);
    let target = json!({
        "authority": { "workspaceId": "workspace-1" },
        "runId": active.run_id,
        "taskId": active.task_id,
        "dispatchId": active.dispatch_id,
        "generation": active.generation,
    });
    let worker_context = bind_fixture_worker_context(&state, &active).await;
    let context = &worker_context["receipt"];
    assert_eq!(worker_context["apiVersion"], "dure.orchestration/v1");
    assert_eq!(worker_context["method"], "dispatch.context");
    assert_eq!(context["dispatchRevision"], 1);

    let desktop_context = invoke_orchestration(
        &state,
        "orchestration-context-desktop-read",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": active.session.clone(),
        }),
    )
    .await;
    assert_eq!(desktop_context["schemaVersion"], 1);
    assert_eq!(desktop_context["receipt"], worker_context["receipt"]);

    let decision = invoke_orchestration(
        &state,
        "orchestration-open-decision",
        "interaction.open",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "open-decision-control-plane-1",
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "openedAtMs": 1_200,
            "interaction": {
                "kind": "decision",
                "common": {
                    "id": "decision-control-plane-1",
                    "target": target,
                    "author": context["participant"],
                    "audience": { "grants": [context["coordinatorGrant"].clone()] },
                    "title": "배포 범위를 선택하세요",
                    "descriptionMarkdown": "현재 세대에 적용할 **범위**를 선택하세요."
                },
                "response": {
                    "kind": "select",
                    "options": [
                        { "id": "local", "label": "로컬" },
                        { "id": "remote", "label": "원격" }
                    ],
                    "minSelections": 1,
                    "maxSelections": 1
                },
                "replyCapability": context["coordinatorReplyCapability"]
            }
        }),
    )
    .await;
    assert_eq!(decision["receipt"]["dispatchState"], "blocked");
    assert_eq!(decision["receipt"]["events"].as_array().unwrap().len(), 2);
    let blocked_scalar = invoke_orchestration(
        &state,
        "orchestration-context-blocked-scalar",
        "dispatch.context.get",
        json!({
            "schemaVersion": 1,
            "session": active.session.clone(),
        }),
    )
    .await;
    let blocked_batch = invoke_orchestration(
        &state,
        "orchestration-context-blocked-batch",
        "dispatch.context.get.batch",
        json!({
            "schemaVersion": 1,
            "sessions": [active.session.clone()],
        }),
    )
    .await;
    assert_eq!(blocked_scalar["receipt"]["dispatchState"], "blocked");
    assert_eq!(
        blocked_batch["receipt"]["results"][0]["context"],
        blocked_scalar["receipt"]
    );

    let reopened_store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let persisted = reopened_store
        .interaction_service()
        .get(
            serde_json::from_value(json!({
                "schemaVersion": 1,
                "authority": target["authority"],
                "interactionId": "decision-control-plane-1",
                "participant": context["coordinatorGrant"]["participant"],
                "readCapability": context["coordinatorGrant"]["deliveryCapability"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        persisted,
        InteractionRecord::Decision {
            state: DecisionState::Open,
            ..
        }
    ));
    reopened_store.close().await;

    let human_delivery = invoke_orchestration(
        &state,
        "orchestration-read-human",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": target["authority"],
            "target": target,
            "participant": context["coordinatorGrant"]["participant"],
            "deliveryCapability": context["coordinatorGrant"]["deliveryCapability"],
            "after": 0,
            "limit": 10
        }),
    )
    .await;
    assert_eq!(
        human_delivery["receipt"]["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let answer_body = json!({
        "schemaVersion": 1,
        "idempotencyKey": "answer-decision-control-plane-1",
        "interactionId": "decision-control-plane-1",
        "target": target,
        "expectedRevision": 1,
        "expectedDispatchRevision": 2,
        "answeredBy": context["coordinatorGrant"]["participant"],
        "replyCapability": context["coordinatorReplyCapability"],
        "answer": { "kind": "select", "optionIds": ["local"] },
        "answeredAtMs": 1_300
    });
    let answered = invoke_orchestration(
        &state,
        "orchestration-answer-decision",
        "interaction.answer",
        answer_body.clone(),
    )
    .await;
    assert_eq!(answered["receipt"]["dispatchState"], "active");
    let answer_replay = invoke_orchestration(
        &state,
        "orchestration-answer-decision-replay",
        "interaction.answer",
        answer_body,
    )
    .await;
    assert_eq!(answer_replay["receipt"]["idempotent"], true);

    let worker_read_body = json!({
        "schemaVersion": 1,
        "authority": target["authority"],
        "target": target,
        "participant": context["participant"],
        "deliveryCapability": context["deliveryCapability"],
        "endpointFence": context["endpointFence"],
        "after": 0,
        "limit": 10
    });
    let mut stale_worker_read = worker_read_body.clone();
    stale_worker_read["endpointFence"]["generation"] = json!(active.generation + 1);
    let stale_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "orchestration-read-worker-stale",
            "events.read",
            stale_worker_read,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale_error.code, "orchestration_capability_denied");

    let first_worker_delivery = invoke_orchestration(
        &state,
        "orchestration-read-worker-first",
        "events.read",
        worker_read_body.clone(),
    )
    .await;
    let retried_worker_delivery = invoke_orchestration(
        &state,
        "orchestration-read-worker-retry",
        "events.read",
        worker_read_body,
    )
    .await;
    assert_eq!(
        retried_worker_delivery["receipt"],
        first_worker_delivery["receipt"]
    );
    let cursor = first_worker_delivery["receipt"]["nextCursor"].clone();
    let delivery_receipt = first_worker_delivery["receipt"]["deliveries"][0]["receiptId"].clone();
    let acknowledged = invoke_orchestration(
        &state,
        "orchestration-ack-worker",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": target["authority"],
            "target": target,
            "participant": context["participant"],
            "deliveryCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
            "after": cursor,
            "acknowledgement": {
                "through": cursor,
                "idempotencyKey": "ack-worker-control-plane-1",
                "acknowledgementCapability": context["acknowledgementCapability"]
            },
            "limit": 10
        }),
    )
    .await;
    assert!(
        acknowledged["receipt"]["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        acknowledged["receipt"]["acknowledgement"]["delivery"]["receiptId"],
        delivery_receipt
    );
    assert_eq!(
        acknowledged["receipt"]["acknowledgement"]["delivery"]["state"],
        "acknowledged"
    );
    assert_eq!(
        first_worker_delivery["receipt"]["deliveries"][0]["receiptId"],
        delivery_receipt
    );

    let completion_body = json!({
        "schemaVersion": 1,
        "idempotencyKey": "complete-control-plane-1",
        "messageId": "completion-control-plane-1",
        "target": target,
        "expectedDispatchRevision": 3,
        "completedBy": context["participant"],
        "endpointFence": context["endpointFence"],
        "audience": { "grants": [context["coordinatorGrant"].clone()] },
        "completionCapability": context["completionCapability"],
        "title": "검토 완료",
        "resultMarkdown": "선택된 범위는 **로컬**입니다.",
        "completedAtMs": 1_400
    });
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await;
    let fault_pool = fault_pool.unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_orchestration_completion_event
        BEFORE INSERT ON workflow_interaction_events
        WHEN json_extract(NEW.event_json, '$.kind.kind') = 'dispatch_completed'
        BEGIN
            SELECT RAISE(ABORT, 'fault-injected completion Event');
        END
        "#,
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let completion_error = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "orchestration-complete-worker-fault",
            "dispatch.complete",
            completion_body.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(completion_error.code, "orchestration_store_unavailable");
    let still_active = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(still_active.status, WorkflowDispatchStateV1::Active);
    sqlx::query("DROP TRIGGER fail_orchestration_completion_event")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;

    let completion = invoke_orchestration(
        &state,
        "orchestration-complete-worker",
        "dispatch.complete",
        completion_body,
    )
    .await;
    assert_eq!(completion["receipt"]["dispatchState"], "completed");
    assert_eq!(completion["receipt"]["events"].as_array().unwrap().len(), 1);
    let canonical = state
        .store
        .delegate_once_receipt_for_dispatch(&active.task_id, &active.dispatch_id, active.generation)
        .await
        .unwrap();
    assert_eq!(canonical.status, WorkflowDispatchStateV1::Completed);
    assert_eq!(
        canonical.result.as_deref(),
        Some("선택된 범위는 **로컬**입니다.")
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

/// Records an Agent this backend knows, working in `project`.
pub(super) async fn known_agent(state: &ServiceState, agent: &str, project: &str) -> AgentIdV1 {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let project_id = ProjectIdV1::new(project).unwrap();
    let workspace_id = WorkspaceIdV1::new(format!("workspace-{agent}")).unwrap();
    state
        .store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: format!("/workspace/{project}"),
            display_name: project.into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: format!("/workspace/{project}/{agent}"),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            display_name: agent.into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();
    agent_id
}
mod pr_review;
