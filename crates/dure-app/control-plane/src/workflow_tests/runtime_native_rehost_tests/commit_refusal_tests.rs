//! A move whose commit at `target_started` is deterministically refused ends in
//! `repair_required` without stopping its running native target (#3292), and
//! Repair, Close, and Native rehost each retire that running native target
//! without ever starting a second session beside it.

use super::*;
use agent_orchestration::contract::CreateRunRequest;
use dure_app::{AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1};
use hmux_client::{
    MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt, ManagedRehostReceipt,
    ManagedRehostRequest, ManagedStopBrokerResponse, ManagedStopOutcome, ManagedStopReceipt,
    ManagedStopRequest, PermissionMode,
};
use sha2::{Digest, Sha256};

fn frame_broker_response(response: &ManagedStopBrokerResponse) -> Vec<u8> {
    let payload = serde_json::to_vec(response).unwrap();
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend(payload);
    frame
}

enum StopBrokerBehavior {
    /// Returns a valid `Stopped` receipt for the exact `stop_request`.
    Succeed(Box<ManagedStopRequest>),
    /// Fails with exit 75 (`MANAGED_STOP_OUTCOME_UNKNOWN_CODE` / retryable).
    FailRetryable,
    /// Returns a definitive `ManagedStopBrokerResponse::refused(...)`.
    Refuse,
}

fn install_stop_broker(
    root: &TempDir,
    state: &mut ServiceState,
    label: &str,
    behavior: StopBrokerBehavior,
) -> PathBuf {
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let calls_file = root.path().join(format!("{label}.calls"));
    let _ = fs::remove_file(&calls_file);
    let reconcile = ManagedStopBrokerResponse::refused(
        "hmux_managed_stop_intent_not_found",
        "no prior stop intent",
    );
    fs::write(
        format!("{}.reconcile", runtime.display()),
        frame_broker_response(&reconcile),
    )
    .unwrap();
    let stop_branch = match behavior {
        StopBrokerBehavior::Succeed(request) => {
            let response = ManagedStopBrokerResponse::Completed(Box::new(
                ManagedStopReceipt::from_request(&request, ManagedStopOutcome::Stopped, "stopped")
                    .unwrap(),
            ));
            fs::write(
                format!("{}.stop", runtime.display()),
                frame_broker_response(&response),
            )
            .unwrap();
            "exec cat \"$0.stop\""
        }
        StopBrokerBehavior::FailRetryable => {
            state.stop_patience = UNKNOWN_STOP_PATIENCE;
            "exit 75"
        }
        StopBrokerBehavior::Refuse => {
            let response = ManagedStopBrokerResponse::refused(
                "hmux_managed_stop_generation_mismatch",
                "target generation fence mismatch",
            );
            fs::write(
                format!("{}.stop", runtime.display()),
                frame_broker_response(&response),
            )
            .unwrap();
            "exec cat \"$0.stop\""
        }
    };
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$2\" >> '{}'\ncase \"$2\" in\n  {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.reconcile\" ;;\n  {MANAGED_STOP_BROKER_SUBCOMMAND}) {stop_branch} ;;\n  *) exit 64 ;;\nesac\n",
            calls_file.display(),
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    calls_file
}

fn recorded_stop_calls(calls_file: &std::path::Path) -> usize {
    fs::read_to_string(calls_file)
        .unwrap_or_default()
        .lines()
        .filter(|line| *line == MANAGED_STOP_BROKER_SUBCOMMAND)
        .count()
}

fn exact_stop_request_for_authority(
    stop_id: String,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> ManagedStopRequest {
    ManagedStopRequest::new(
        stop_id,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
    )
    .unwrap()
    .with_expected_fence(
        &authority.runner_principal,
        &authority.runner_instance,
        authority.channel_epoch.parse().unwrap(),
        &authority.host_instance_id,
        &authority.terminal_epoch,
    )
    .unwrap()
}

fn cleanup_stop_id(operation_id: &OperationIdV1) -> String {
    let digest = Sha256::digest(
        format!(
            "dure-agent-runtime-target-cleanup/v1\0{}",
            operation_id.as_str()
        )
        .as_bytes(),
    );
    format!("runtime-target-cleanup-{digest:x}")
}

fn scoped_stop_id(scope: &str, operation_id: &OperationIdV1) -> String {
    let digest = Sha256::digest(
        format!("dure-agent-runtime-stop/v1\0{}\00", operation_id.as_str()).as_bytes(),
    );
    format!("{scope}-runtime-stop-{digest:x}")
}

struct CommitRefusalFixture {
    root: TempDir,
    state: ServiceState,
    launcher: FakeLauncher,
    agent_id: AgentIdV1,
    source_authority: AgentCheckpointBindingAuthorityV1,
    transition_operation_id: OperationIdV1,
    target_authority: AgentCheckpointBindingAuthorityV1,
    target_session: WorkflowSessionGenerationV1,
    agent_target: InteractionTarget,
    initial_stop_calls_file: PathBuf,
}

/// Builds a native move stuck at `target_started` whose commit is
/// deterministically refused because the target already holds a non-empty
/// Dispatch (acknowledged delivery) that #3243's empty-registration fold
/// refuses to park.
async fn setup_target_started_with_unfoldable_target_dispatch(
    name: &str,
    launch_outcomes: Vec<LaunchOutcome>,
    resumed_conversation: Option<&str>,
) -> CommitRefusalFixture {
    let agent_id = AgentIdV1::new(format!("commit-refusal-{name}")).unwrap();
    let workspace_id = format!("agent-workspace:{}", agent_id.as_str());
    let (root, mut state, launcher, _, _) = fixture_with_source_launch_authority(
        launch_outcomes,
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            conversation_id: resumed_conversation.map(str::to_owned),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        root.path().join("codex-fixture").to_str().unwrap(),
        true,
    ));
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
    // Register the Agent's own Dispatch on the source session before the move.
    let created = invoke_orchestration(
        &state,
        &format!("source-inbox-{name}"),
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let agent_target: InteractionTarget =
        serde_json::from_value(created["receipt"]["context"]["target"].clone()).unwrap();

    // Advance the move to `target_started`: target session is running and bound.
    let (started, target_authority, target_session) = start_native_runtime_transition(
        &state,
        &source,
        &source_authority,
        NativeTransitionFixture {
            operation: &format!("move-{name}-1"),
            target_workspace_id: &workspace_id,
            target_credential_reference_id: "account-b",
            binding_generation: 2,
            requested_at_ms: 20,
            resumed_conversation,
        },
    )
    .await;

    // Register a Dispatch on the target and acknowledge one of its deliveries so
    // it is not an empty target registration: commit deterministically refuses it.
    let authority = state
        .store
        .orchestration_run_authority_for_exact_session(&target_session)
        .await
        .unwrap();
    let mut body = existing_session_run_body();
    body["authority"] = serde_json::to_value(&authority.authority).unwrap();
    body["session"] = serde_json::to_value(&target_session).unwrap();
    body["idempotencyKey"] = json!(format!("target-nonempty-inbox-{name}"));
    body["createdAtMs"] = json!(started.updated_at_ms + 5);
    let request: CreateRunRequest = serde_json::from_value(body).unwrap();
    let registration_target = create_run_target(&request).unwrap();
    let context = orchestration_context_proposal(
        &registration_target,
        worker_session_identity(&request.session).unwrap(),
        &request.integration_receipt,
    )
    .unwrap();
    state
        .store
        .interaction_service()
        .create_run(request, context)
        .await
        .unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        UPDATE workflow_interaction_deliveries
        SET delivery_json = json_set(delivery_json, '$.receipt.state', 'acknowledged')
        WHERE authority_key = (
            SELECT authority_key FROM workflow_interaction_authorities WHERE dispatch_id = ?1
        )
        "#,
    )
    .bind(registration_target.dispatch_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let initial_stop_calls_file = install_stop_broker(
        &root,
        &mut state,
        "initial-refusal",
        StopBrokerBehavior::Refuse,
    );
    make_fixture_mutation_authority(&mut state);

    CommitRefusalFixture {
        root,
        state,
        launcher,
        agent_id,
        source_authority,
        transition_operation_id: started.intent.operation_id,
        target_authority,
        target_session,
        agent_target,
        initial_stop_calls_file,
    }
}

async fn inspect_json(state: &ServiceState, agent_id: &AgentIdV1) -> Value {
    let observation = agent_runtime_transition_apply::inspect(
        state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
    serde_json::to_value(observation).unwrap()
}

async fn park_via_drive(state: &ServiceState, operation_id: &OperationIdV1) {
    let started = state
        .store
        .agent_runtime_transition(operation_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(state, started, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired
    ));
}

#[tokio::test]
async fn deterministic_commit_refusal_at_target_started_parks_in_repair_required_without_stopping_target()
 {
    let fixture =
        setup_target_started_with_unfoldable_target_dispatch("park", Vec::new(), None).await;

    // Before recovery runs, observation reads the move as in progress (`target_started`).
    let before = inspect_json(&fixture.state, &fixture.agent_id).await;
    assert_eq!(before["state"], "transitioning");
    assert_eq!(before["stage"], "target_started");
    assert!(before.get("targetFailure").is_none());

    let state = Arc::new(fixture.state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    eventually(async || {
        state
            .store
            .agent_runtime_transition(&fixture.transition_operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::RepairRequired)
    })
    .await
    .expect("recovery must park a deterministically refused commit in repair_required");
    recovery.abort();
    let _ = recovery.await;

    let parked = state
        .store
        .agent_runtime_transition(&fixture.transition_operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
    assert_eq!(parked.post_start_rejections, 1);
    assert_eq!(
        parked.target_failure,
        Some(AgentRuntimeTargetFailureV1 {
            kind: AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
            provider_code: agent_runtime_transition_apply::COMMIT_REFUSED_CODE.to_owned(),
            check: None,
        })
    );
    assert_eq!(
        parked.replacement_authority,
        Some(dure_app::AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: fixture.target_authority.clone(),
            }
        ))
    );
    assert_eq!(
        recorded_stop_calls(&fixture.initial_stop_calls_file),
        0,
        "parking a refused commit must never stop the running native target"
    );
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .is_empty(),
        "a parked move must leave the recovery retry queue"
    );

    // Observation now reports `repair_required` with the fixed cause code.
    let after = inspect_json(&state, &fixture.agent_id).await;
    assert_eq!(after["state"], "transitioning");
    assert_eq!(after["stage"], "repair_required");
    assert_eq!(after["targetFailure"]["kind"], "authority_publish_failed");
    assert_eq!(
        after["targetFailure"]["providerCode"],
        agent_runtime_transition_apply::COMMIT_REFUSED_CODE
    );
}

#[tokio::test]
async fn transient_commit_failure_at_target_started_keeps_retrying_and_reads_as_in_progress() {
    let agent_id = AgentIdV1::new("commit-transient-retry").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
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
    let (started, _, _) = start_native_runtime_transition(
        &state,
        &source,
        &source_authority,
        NativeTransitionFixture {
            operation: "transient-commit-move-1",
            target_workspace_id: "agent-workspace:commit-transient-retry",
            target_credential_reference_id: "account-b",
            binding_generation: 2,
            requested_at_ms: 20,
            resumed_conversation: None,
        },
    )
    .await;

    // Inject a transient storage failure during selection commit.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_selection_commit_transiently
        BEFORE UPDATE ON agent_runtime_selections
        BEGIN
            SELECT RAISE(ABORT, 'transient_storage_fault');
        END
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let err = agent_runtime_transition_apply::drive_locked(&state, started.clone(), None)
        .await
        .unwrap_err();
    assert_eq!(err, "agent_runtime_transition_store_failed");

    let still_started = state
        .store
        .agent_runtime_transition(&started.intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        still_started.state,
        AgentRuntimeTransitionStateV1::TargetStarted
    );
    assert!(still_started.target_failure.is_none());
    assert_eq!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap(),
        vec![agent_id.clone()]
    );
    let while_retrying = inspect_json(&state, &agent_id).await;
    assert_eq!(while_retrying["state"], "transitioning");
    assert_eq!(while_retrying["stage"], "target_started");
    assert!(while_retrying.get("targetFailure").is_none());

    // Once the transient fault clears, recovery retries and commits cleanly.
    sqlx::query("DROP TRIGGER fail_selection_commit_transiently")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    eventually(async || {
        state
            .store
            .agent_runtime_transition(&started.intent.operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::Committed)
    })
    .await
    .expect("recovery must keep retrying a transient commit failure until it commits");
    recovery.abort();
    let _ = recovery.await;

    let committed = inspect_json(&state, &agent_id).await;
    assert_eq!(committed["state"], "stable");
    assert_eq!(committed["receipt"]["selectionRevision"], 2);
}

#[tokio::test]
async fn repair_on_running_native_target_stops_it_first_and_never_starts_a_second_session_when_stop_fails()
 {
    let mut fixture = setup_target_started_with_unfoldable_target_dispatch(
        "repair-native",
        vec![LaunchOutcome::Succeed],
        None,
    )
    .await;
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    // 1. When stopping the running native target fails transiently, Repair must
    //    NOT launch a second session beside it.
    let retry_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "repair-stop-fail",
        StopBrokerBehavior::FailRetryable,
    );
    let repair_body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: fixture.agent_id.clone(),
        expected_source_revision: Some(1),
        expected_operation_id: Some(fixture.transition_operation_id.clone()),
        expected_journal_revision: None,
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
        target_provider_id: None,
    };
    let err = agent_runtime_transition_apply::apply(
        &fixture.state,
        "repair-native-attempt-1",
        repair_body,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_runtime_stop_outcome_unknown");
    assert!(
        fixture.launcher.requests().is_empty(),
        "Repair must never launch a second session while stopping the running native target failed"
    );
    assert!(recorded_stop_calls(&retry_calls) >= 1);

    // 2. Now allow the exact generation-fenced stop of S2 to succeed, and write
    //    a ready Hmux descriptor for the successor S3 so Repair finishes cleanly.
    let successor = fixture
        .state
        .store
        .active_agent_runtime_transition(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        successor.state,
        AgentRuntimeTransitionStateV1::SourceStopped
    );
    assert_eq!(
        successor.replacement_authority,
        Some(dure_app::AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: fixture.target_authority.clone(),
            }
        ))
    );
    let stop_request = exact_stop_request_for_authority(
        cleanup_stop_id(&successor.intent.operation_id),
        &fixture.target_authority,
    );
    let stop_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "repair-stop-ok",
        StopBrokerBehavior::Succeed(Box::new(stop_request)),
    );
    let s3_identity =
        dure_app::agent_runtime_native_launch_identity_v1(&successor.intent.operation_id);
    let s3_session = WorkflowSessionGenerationV1 {
        session_id: s3_identity.session_id.clone(),
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    fs::write(
        fixture
            .state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": s3_session.session_id,
            "workspace_id": s3_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": "codex",
            "runner_principal": s3_session.runner_principal,
            "runner_instance": s3_session.runner_instance,
            "channel_epoch": s3_session.channel_epoch,
            "host_instance_id": s3_session.host_instance_id,
            "terminal_epoch": s3_session.terminal_epoch,
            "output_seq": "0",
            "health": "healthy",
            "agentRuntimeState": null,
            "providerConversationIdentity": null
        }))
        .unwrap(),
    )
    .unwrap();

    let outcome =
        agent_runtime_transition_apply::drive_locked(&fixture.state, successor.clone(), None)
            .await
            .unwrap();
    assert!(matches!(
        outcome,
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    assert_eq!(recorded_stop_calls(&stop_calls), 1);
    assert_eq!(fixture.launcher.requests().len(), 1);
    assert_eq!(
        fixture.launcher.requests()[0].session_id,
        s3_identity.session_id
    );
    let authority = fixture
        .state
        .store
        .agent_checkpoint_binding_authority(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.session_id, s3_identity.session_id);
    assert_eq!(authority.binding.binding_generation, 3);
    // Agent's original Dispatch migrated from S1 to S3.
    assert_eq!(
        fixture
            .state
            .store
            .orchestration_target_for_exact_session(&s3_session)
            .await
            .unwrap(),
        fixture.agent_target
    );
}

#[tokio::test]
async fn repair_to_structured_stops_running_native_target_before_opening_chat() {
    let mut fixture =
        setup_target_started_with_unfoldable_target_dispatch("repair-chat", Vec::new(), None).await;
    fixture.state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(RepairableReplacementRuntime {
                store: Arc::clone(&fixture.state.store),
                stop_count: Arc::clone(&stop_count),
                open_count: Arc::clone(&open_count),
                first_failure_kind:
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::LaunchFailed,
                second_failure_kind: None,
                succeed_on_retry: true,
            }),
        )
        .unwrap();
    fixture.state.structured_runtimes = Arc::new(runtimes);

    // 1. Definitive stop refusal parks without opening any structured runtime.
    let refused_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "repair-chat-refused",
        StopBrokerBehavior::Refuse,
    );
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: fixture.agent_id.clone(),
        expected_source_revision: Some(1),
        expected_operation_id: Some(fixture.transition_operation_id.clone()),
        expected_journal_revision: None,
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
        target_provider_id: None,
    };
    let err = agent_runtime_transition_apply::apply(&fixture.state, "repair-chat-1", body)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_runtime_repair_required");
    assert_eq!(recorded_stop_calls(&refused_calls), 1);
    assert_eq!(
        open_count.load(Ordering::SeqCst),
        0,
        "structured target must never open while stopping the running native target was refused"
    );
    let parked_again = fixture
        .state
        .store
        .active_agent_runtime_transition(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        parked_again.target_failure.as_ref().unwrap().provider_code,
        agent_runtime_transition_apply::native::NATIVE_REPLACEMENT_STOP_REFUSED_CODE
    );
    assert_eq!(
        parked_again.replacement_authority,
        Some(dure_app::AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: fixture.target_authority.clone(),
            }
        ))
    );

    // 2. Once stopping S2 succeeds, Repair stops S2 first and then opens and
    //    commits the structured target cleanly.
    let repair_attempt_2 = "repair-chat-2";
    let (successor_op, _) = dure_app::agent_runtime_transition_identity(repair_attempt_2).unwrap();
    let stop_request =
        exact_stop_request_for_authority(cleanup_stop_id(&successor_op), &fixture.target_authority);
    let ok_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "repair-chat-ok",
        StopBrokerBehavior::Succeed(Box::new(stop_request)),
    );
    let open_ok_count = Arc::new(AtomicUsize::new(0));
    let mut ok_runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    ok_runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(ImmediateStructuredReplacementRuntime {
                store: Arc::clone(&fixture.state.store),
                open_count: Arc::clone(&open_ok_count),
            }),
        )
        .unwrap();
    fixture.state.structured_runtimes = Arc::new(ok_runtimes);

    let body_2 = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: fixture.agent_id.clone(),
        expected_source_revision: Some(1),
        expected_operation_id: Some(parked_again.intent.operation_id),
        expected_journal_revision: None,
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
        target_provider_id: None,
    };
    agent_runtime_transition_apply::apply(&fixture.state, repair_attempt_2, body_2)
        .await
        .unwrap();
    assert_eq!(recorded_stop_calls(&ok_calls), 1);
    assert_eq!(open_ok_count.load(Ordering::SeqCst), 1);
    let selected = fixture
        .state
        .store
        .agent_runtime_selection(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selected.interaction_profile,
        AgentInteractionProfileV1::StructuredProtocol
    );
    assert_eq!(selected.revision, 2);
}

struct ImmediateStructuredReplacementRuntime {
    store: Arc<SqliteDomainStore>,
    open_count: Arc<AtomicUsize>,
}

impl structured_provider_runtime::StructuredProviderRuntime
    for ImmediateStructuredReplacementRuntime
{
    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { unreachable!("not used in replacement test") })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        let binding = binding.clone();
        Box::pin(async move { Ok(binding) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn open_replacement<'a>(
        &'a self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        self.open_count.fetch_add(1, Ordering::SeqCst);
        let store = Arc::clone(&self.store);
        let agent_id = request.agent_id;
        let execution_profile = request.execution_profile;
        let provider_id = transition.intent.target_provider_id().clone();
        let conversation_ref = request.provider_conversation_ref;
        Box::pin(async move {
            let binding = AgentInteractionBindingV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: dure_app::AgentInteractionSessionIdV1::new(format!(
                    "interaction-repaired-{}",
                    agent_id.as_str()
                ))
                .unwrap(),
                agent_id,
                provider_id,
                execution_profile,
                provider_conversation_ref: conversation_ref,
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime-repaired-chat".into(),
                    provider_epoch: "provider-repaired-chat".into(),
                },
                timeline_epoch: dure_app::AgentTimelineEpochV1::new("timeline-repaired-chat")
                    .unwrap(),
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 100,
                updated_at_ms: 100,
            };
            let created = store.create_agent_interaction(&binding).await.unwrap();
            Ok(created)
        })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { unreachable!("not used") })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Ok(crate::structured_provider_runtime::StructuredStop::fixture()) })
    }
}

#[tokio::test]
async fn close_on_running_native_target_stops_it_before_projecting_closed() {
    let mut fixture =
        setup_target_started_with_unfoldable_target_dispatch("close", Vec::new(), None).await;
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    // 1. When stopping S2 fails, Close stays `admitted` (never projects `stopped`).
    let fail_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "close-stop-fail",
        StopBrokerBehavior::FailRetryable,
    );
    let stop_body = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: fixture.agent_id.clone(),
    };
    let err = agent_runtime_close_apply::apply(
        &fixture.state,
        "close-running-native-1",
        stop_body.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_runtime_stop_outcome_unknown");
    assert!(recorded_stop_calls(&fail_calls) >= 1);
    let close = fixture
        .state
        .store
        .effective_agent_runtime_close(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(close.state, AgentRuntimeCloseStateV1::Admitted);
    assert!(fixture.launcher.requests().is_empty());

    // 2. When stopping S2 succeeds with its exact generation fence, Close stops
    //    S2 and projects `closed` / `stopped` without launching anything.
    let stop_request = exact_stop_request_for_authority(
        scoped_stop_id("close", &close.intent.operation_id),
        &fixture.target_authority,
    );
    let ok_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "close-stop-ok",
        StopBrokerBehavior::Succeed(Box::new(stop_request)),
    );
    let mut told = fixture.state.phone_hub.personal_progress.changes();
    let _ = *told.borrow_and_update();
    let receipt =
        agent_runtime_close_apply::apply(&fixture.state, "close-running-native-1", stop_body)
            .await
            .unwrap();
    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    // Its Host stopped with it: Work's open lists read again.
    assert!(told.has_changed().unwrap());
    assert_eq!(recorded_stop_calls(&ok_calls), 1);
    assert!(fixture.launcher.requests().is_empty());
    let observed = inspect_json(&fixture.state, &fixture.agent_id).await;
    assert_eq!(observed["state"], "closed");
    assert_eq!(observed["stage"], "stopped");
}

#[tokio::test]
async fn native_rehost_on_running_native_target_retires_s2_and_publishes_s3() {
    // Subcase A: Explicit rehost `S2 -> S3` (Hmux already stopped S2 in the
    // rehost receipt) + receipt-only publication stays refused.
    let fixture = setup_target_started_with_unfoldable_target_dispatch(
        "rehost-from-s2",
        Vec::new(),
        Some("conversation-rehost-1"),
    )
    .await;
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    let s2 = &fixture.target_session;
    let s3 = WorkflowSessionGenerationV1 {
        session_id: "rehost-target-s3".into(),
        workspace_id: s2.workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "rehost-runner-3".into(),
        runner_instance: "rehost-instance-3".into(),
        channel_epoch: "3".into(),
        host_instance_id: "rehost-host-3".into(),
        terminal_epoch: "rehost-terminal-3".into(),
    };
    let rehost_op = "managed-rehost-s2-to-s3";
    let rehost_request = ManagedRehostRequest::new(
        rehost_op,
        &s2.session_id,
        &s2.workspace_id,
        &s2.runner_principal,
        &s2.runner_instance,
        s2.channel_epoch.parse().unwrap(),
        &s2.host_instance_id,
        &s2.terminal_epoch,
        true,
    )
    .unwrap();
    let stop_receipt = ManagedStopReceipt::from_request(
        rehost_request.source(),
        ManagedStopOutcome::Stopped,
        "stopped",
    )
    .unwrap();
    let create_receipt = ManagedCreateReceipt::new(
        format!("create-{rehost_op}"),
        &s3.session_id,
        &s3.workspace_id,
        "codex",
        PermissionMode::Default,
        &fixture.state.hmux_identity.discovery_root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            &s3.runner_principal,
            &s3.runner_instance,
            s3.channel_epoch.parse().unwrap(),
            &s3.host_instance_id,
            &s3.terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    let rehost_receipt = ManagedRehostReceipt::new(
        &rehost_request,
        stop_receipt,
        create_receipt,
        "conversation-rehost-1",
        None,
        false,
    )
    .unwrap();
    record_completion(
        &fixture.state.hmux_identity.discovery_root,
        &rehost_request,
        &rehost_receipt,
    );
    write_hmux_rehost_evidence(&fixture.root, s2, &s3, rehost_op);
    write_ready_hmux_session(&fixture.state, &s3, "conversation-rehost-1");

    // Receipt-only publication must still refuse to supersede a transition with
    // a pending replacement authority.
    let receipt_only = dispatch_on_heap(
        &fixture.state,
        &native_rehost_request(
            &fixture.state,
            json!({
                "schemaVersion": 1,
                "agentId": fixture.agent_id,
                "operationId": rehost_op,
                "sourceSessionId": s2.session_id,
                "sourceWorkspaceId": s2.workspace_id,
            }),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        receipt_only.code,
        "agent_runtime_native_rehost_explicit_recovery_required"
    );

    // Explicit native rehost `S2 -> S3` succeeds without extra stop broker
    // calls (Hmux's rehost receipt already stopped S2), advances generation to
    // 3, supersedes the parked move, and migrates the Agent's Dispatch S1 -> S3.
    let response = dispatch_on_heap(
        &fixture.state,
        &native_rehost_request(
            &fixture.state,
            json!({
                "schemaVersion": 1,
                "agentId": fixture.agent_id,
                "operationId": rehost_op,
                "providerId": "codex",
                "targetCredential": { "kind": "provider_default" },
                "source": {
                    "sessionId": s2.session_id,
                    "workspaceId": s2.workspace_id,
                    "runnerPrincipal": s2.runner_principal,
                    "runnerInstance": s2.runner_instance,
                    "channelEpoch": s2.channel_epoch,
                    "hostInstanceId": s2.host_instance_id,
                    "terminalEpoch": s2.terminal_epoch,
                },
                "target": {
                    "sessionId": s3.session_id,
                    "workspaceId": s3.workspace_id,
                    "runnerPrincipal": s3.runner_principal,
                    "runnerInstance": s3.runner_instance,
                    "channelEpoch": s3.channel_epoch,
                    "hostInstanceId": s3.host_instance_id,
                    "terminalEpoch": s3.terminal_epoch,
                },
            }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        s3.session_id
    );
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["bindingGeneration"],
        3
    );
    assert_eq!(recorded_stop_calls(&fixture.initial_stop_calls_file), 0);
    let superseded = fixture
        .state
        .store
        .agent_runtime_transition(&fixture.transition_operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert!(superseded.replacement_authority.is_none());
    assert_eq!(
        fixture
            .state
            .store
            .orchestration_target_for_exact_session(&s3)
            .await
            .unwrap(),
        fixture.agent_target
    );
    let observed = inspect_json(&fixture.state, &fixture.agent_id).await;
    assert_eq!(observed["state"], "stable");
    assert_eq!(
        observed["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        s3.session_id
    );
}

#[tokio::test]
async fn native_rehost_from_original_source_stops_running_s2_before_publishing_s3() {
    let mut fixture = setup_target_started_with_unfoldable_target_dispatch(
        "rehost-from-s1",
        Vec::new(),
        Some("conversation-rehost-s1"),
    )
    .await;
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    let s1 = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &fixture.source_authority,
        &ProviderIdV1::new("codex").unwrap(),
    );
    let s3 = WorkflowSessionGenerationV1 {
        session_id: "rehost-s1-target-s3".into(),
        workspace_id: s1.workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "rehost-runner-s1-3".into(),
        runner_instance: "rehost-instance-s1-3".into(),
        channel_epoch: "3".into(),
        host_instance_id: "rehost-host-s1-3".into(),
        terminal_epoch: "rehost-terminal-s1-3".into(),
    };
    let rehost_op = OperationIdV1::new("managed-rehost-s1-to-s3").unwrap();
    let rehost_request = ManagedRehostRequest::new(
        rehost_op.as_str(),
        &s1.session_id,
        &s1.workspace_id,
        &s1.runner_principal,
        &s1.runner_instance,
        s1.channel_epoch.parse().unwrap(),
        &s1.host_instance_id,
        &s1.terminal_epoch,
        true,
    )
    .unwrap();
    let stop_receipt = ManagedStopReceipt::from_request(
        rehost_request.source(),
        ManagedStopOutcome::AlreadyExited,
        "already_exited",
    )
    .unwrap();
    let create_receipt = ManagedCreateReceipt::new(
        format!("create-{}", rehost_op.as_str()),
        &s3.session_id,
        &s3.workspace_id,
        "codex",
        PermissionMode::Default,
        &fixture.state.hmux_identity.discovery_root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            &s3.runner_principal,
            &s3.runner_instance,
            s3.channel_epoch.parse().unwrap(),
            &s3.host_instance_id,
            &s3.terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    let rehost_receipt = ManagedRehostReceipt::new(
        &rehost_request,
        stop_receipt,
        create_receipt,
        "conversation-rehost-s1",
        None,
        false,
    )
    .unwrap();
    record_completion(
        &fixture.state.hmux_identity.discovery_root,
        &rehost_request,
        &rehost_receipt,
    );
    write_hmux_rehost_evidence(&fixture.root, &s1, &s3, rehost_op.as_str());
    write_ready_hmux_session(&fixture.state, &s3, "conversation-rehost-s1");

    let body = json!({
        "schemaVersion": 1,
        "agentId": fixture.agent_id,
        "operationId": rehost_op,
        "providerId": "codex",
        "targetCredential": { "kind": "provider_default" },
        "source": {
            "sessionId": s1.session_id,
            "workspaceId": s1.workspace_id,
            "runnerPrincipal": s1.runner_principal,
            "runnerInstance": s1.runner_instance,
            "channelEpoch": s1.channel_epoch,
            "hostInstanceId": s1.host_instance_id,
            "terminalEpoch": s1.terminal_epoch,
        },
        "target": {
            "sessionId": s3.session_id,
            "workspaceId": s3.workspace_id,
            "runnerPrincipal": s3.runner_principal,
            "runnerInstance": s3.runner_instance,
            "channelEpoch": s3.channel_epoch,
            "hostInstanceId": s3.host_instance_id,
            "terminalEpoch": s3.terminal_epoch,
        },
    });

    // 1. If stopping S2 fails, rehost refuses without publishing S3.
    let fail_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "rehost-s1-stop-fail",
        StopBrokerBehavior::FailRetryable,
    );
    let err = dispatch_on_heap(
        &fixture.state,
        &native_rehost_request(&fixture.state, body.clone()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_runtime_native_rehost_unavailable");
    assert!(recorded_stop_calls(&fail_calls) >= 1);
    assert_eq!(
        fixture
            .state
            .store
            .agent_runtime_selection(&fixture.agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );

    // 2. Once S2 stops with its exact generation fence, rehost commits S3.
    let stop_request = exact_stop_request_for_authority(
        scoped_stop_id("rehost", &rehost_op),
        &fixture.target_authority,
    );
    let ok_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "rehost-s1-stop-ok",
        StopBrokerBehavior::Succeed(Box::new(stop_request)),
    );
    let response = dispatch_on_heap(&fixture.state, &native_rehost_request(&fixture.state, body))
        .await
        .unwrap();
    assert_eq!(recorded_stop_calls(&ok_calls), 1);
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        s3.session_id
    );
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["bindingGeneration"],
        3
    );
    assert_eq!(
        fixture
            .state
            .store
            .orchestration_target_for_exact_session(&s3)
            .await
            .unwrap(),
        fixture.agent_target
    );
}

#[tokio::test]
async fn native_resume_on_running_native_target_stops_s2_first_and_refuses_publishing_s2_or_leaving_both_running()
 {
    let mut fixture = setup_target_started_with_unfoldable_target_dispatch(
        "resume-s2",
        Vec::new(),
        Some("conversation-resume-1"),
    )
    .await;
    park_via_drive(&fixture.state, &fixture.transition_operation_id).await;

    let s2 = &fixture.target_session;
    let s3 = WorkflowSessionGenerationV1 {
        session_id: "resume-target-s3".into(),
        workspace_id: s2.workspace_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "resume-runner-3".into(),
        runner_instance: "resume-instance-3".into(),
        channel_epoch: "3".into(),
        host_instance_id: "resume-host-3".into(),
        terminal_epoch: "resume-terminal-3".into(),
    };

    // 1. Refuses publishing S2 itself without calling the stop broker.
    write_ready_hmux_session(&fixture.state, s2, "conversation-resume-1");
    let same_err = dispatch_on_heap(
        &fixture.state,
        &native_resume_request(
            &fixture.state,
            json!({
                "schemaVersion": 1,
                "agentId": fixture.agent_id,
                "operationId": "resume-same-s2",
                "providerId": "codex",
                "targetCredential": { "kind": "provider_default" },
                "providerConversationRef": "conversation-resume-1",
                "permissionMode": "default",
                "launchIdempotencyKey": "resume-same-s2",
                "target": {
                    "sessionId": s2.session_id,
                    "workspaceId": s2.workspace_id,
                    "runnerPrincipal": s2.runner_principal,
                    "runnerInstance": s2.runner_instance,
                    "channelEpoch": s2.channel_epoch,
                    "hostInstanceId": s2.host_instance_id,
                    "terminalEpoch": s2.terminal_epoch,
                },
            }),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(same_err.code, "agent_runtime_native_rehost_conflict");
    assert_eq!(recorded_stop_calls(&fixture.initial_stop_calls_file), 0);

    // 2. When stopping S2 fails, native resume refuses without publishing S3.
    write_ready_hmux_session(&fixture.state, &s3, "conversation-resume-1");
    let fail_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "resume-stop-fail",
        StopBrokerBehavior::FailRetryable,
    );
    let resume_op = OperationIdV1::new("managed-resume-s3").unwrap();
    let resume_body = json!({
        "schemaVersion": 1,
        "agentId": fixture.agent_id,
        "operationId": resume_op,
        "providerId": "codex",
        "targetCredential": { "kind": "provider_default" },
        "providerConversationRef": "conversation-resume-1",
        "permissionMode": "default",
        "launchIdempotencyKey": "managed-resume-s3",
        "target": {
            "sessionId": s3.session_id,
            "workspaceId": s3.workspace_id,
            "runnerPrincipal": s3.runner_principal,
            "runnerInstance": s3.runner_instance,
            "channelEpoch": s3.channel_epoch,
            "hostInstanceId": s3.host_instance_id,
            "terminalEpoch": s3.terminal_epoch,
        },
    });
    let err = dispatch_on_heap(
        &fixture.state,
        &native_resume_request(&fixture.state, resume_body.clone()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_runtime_native_rehost_unavailable");
    assert!(recorded_stop_calls(&fail_calls) >= 1);
    assert_eq!(
        fixture
            .state
            .store
            .agent_runtime_selection(&fixture.agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );

    // 3. When stopping S2 succeeds, native resume stops S2 first and publishes
    //    S3 cleanly (generation 3, Dispatch moved from S1 to S3).
    let stop_request = exact_stop_request_for_authority(
        scoped_stop_id("resume", &resume_op),
        &fixture.target_authority,
    );
    let ok_calls = install_stop_broker(
        &fixture.root,
        &mut fixture.state,
        "resume-stop-ok",
        StopBrokerBehavior::Succeed(Box::new(stop_request)),
    );
    let response = dispatch_on_heap(
        &fixture.state,
        &native_resume_request(&fixture.state, resume_body),
    )
    .await
    .unwrap();
    assert_eq!(recorded_stop_calls(&ok_calls), 1);
    assert_eq!(response["receipt"]["selectionRevision"], 2);
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        s3.session_id
    );
    assert_eq!(
        response["receipt"]["authority"]["authority"]["binding"]["bindingGeneration"],
        3
    );
    assert_eq!(
        fixture
            .state
            .store
            .orchestration_target_for_exact_session(&s3)
            .await
            .unwrap(),
        fixture.agent_target
    );
    let observed = inspect_json(&fixture.state, &fixture.agent_id).await;
    assert_eq!(observed["state"], "stable");
    assert_eq!(
        observed["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        s3.session_id
    );
}
