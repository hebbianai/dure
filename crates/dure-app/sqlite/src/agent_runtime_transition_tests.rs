use std::sync::Arc;

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1,
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeReplacementAuthorityUpdateV1, AgentRuntimeSelectionV1,
    AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionEffectAuthorizationV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentRuntimeTransitionSupersedeRequestV1, AgentSpawnModelSelectionV1, AgentTimelineEpochV1,
    AgentTimelineStore, CURRENT_STORE_SCHEMA_VERSION, DomainStore, DomainStoreErrorV1,
    OperationIdV1, ProjectIdV1, ProjectRecordV1, ProviderIdV1, ProviderPermissionModeV1,
    RuntimeKindIdV1, SessionBindingRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;
use tokio::sync::Barrier;

use super::SqliteDomainStore;
use super::schema::downgrade_workflow_launch_fixture_to_v31;

mod at_rest;
mod checkout_handoff;
mod deferred;
mod goal;
mod idle_candidates;
mod in_place;
mod older_repairs;
mod provider_move;
mod queued_input;
mod recorded_session_agents;
mod request_replay;
mod start_after_stop;
mod target_registration_fold;
mod waiting_messages;
mod workspace_move;

fn database_path(temp_dir: &TempDir) -> std::path::PathBuf {
    temp_dir.path().join("domain.sqlite")
}

async fn initialized_store(path: &std::path::Path) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(path).await.unwrap();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "Claude".into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = native_authority() else {
        unreachable!()
    };
    store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    store
}

fn execution_profile() -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-work".into(),
        credential_generation: Some("credential-v1".into()),
    }
}

fn native_selection() -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("agent-1").unwrap(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: execution_profile(),
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 100,
    }
}

fn native_authority() -> AgentRuntimeBindingAuthorityV1 {
    AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "session-1".into(),
                provider_conversation_id: Some("conversation-1".into()),
                credential_reference_id: Some("account-work".into()),
                binding_generation: 1,
                bound_at_ms: 90,
            },
            runtime_workspace_id: "workspace-1".into(),
            runner_principal: "runner-principal-1".into(),
            runner_instance: "runner-instance-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-instance-1".into(),
            terminal_epoch: "terminal-epoch-1".into(),
            updated_at_ms: 100,
        },
    }
}

fn intent(operation: &str, idempotency_key: &str) -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new(operation).unwrap(),
        idempotency_key: idempotency_key.into(),
        source: native_selection(),
        source_authority: native_authority(),
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
            "conversation-1",
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_execution_profile: execution_profile(),
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 110,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    }
}

fn structured_authority() -> AgentRuntimeBindingAuthorityV1 {
    AgentRuntimeBindingAuthorityV1::StructuredProtocol {
        binding: AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: execution_profile(),
            provider_conversation_ref: Some("conversation-1".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-generation-2".into(),
                provider_epoch: "provider-epoch-2".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 130,
            updated_at_ms: 130,
        },
    }
}

async fn publish_runtime_authority(
    store: &SqliteDomainStore,
    authority: &AgentRuntimeBindingAuthorityV1,
) {
    match authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            store.create_agent_interaction(binding).await.unwrap();
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            store
                .upsert_agent_checkpoint_binding_authority(authority)
                .await
                .unwrap();
        }
    }
}

fn advance(
    operation_id: &OperationIdV1,
    expected_journal_revision: i64,
    advance: AgentRuntimeTransitionAdvanceV1,
    advanced_at_ms: i64,
) -> AgentRuntimeTransitionAdvanceRequestV1 {
    AgentRuntimeTransitionAdvanceRequestV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        expected_journal_revision,
        advance,
        advanced_at_ms,
    }
}

/// A stored switch that tells its target to continue opens whatever later
/// becomes of the policy that recorded it: the read checks only its shape
/// (#2790). `provider_error` stands for a reason the policy may one day not
/// count.
#[tokio::test]
async fn a_stored_continued_turn_opens_whatever_its_reason() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let mut plan = intent("transition-continued", "switch-agent-1-to-another-account");
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-home".into(),
        credential_generation: Some("home-generation".into()),
    };
    plan.continues_turn_stopped_by = Some(dure_app::AgentTurnFailureReasonV1::ProviderError);
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    assert_eq!(admitted.intent, plan);
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(admitted)
    );
}

#[tokio::test]
async fn transition_commit_atomically_replaces_the_single_active_selection() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-1", "switch-agent-1-to-chat");
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(admitted.clone())
    );
    assert_eq!(
        store.admit_agent_runtime_transition(&plan).await.unwrap(),
        admitted
    );
    let stopped_request = advance(
        &plan.operation_id,
        1,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        120,
    );
    let stopped = store
        .advance_agent_runtime_transition(&stopped_request)
        .await
        .unwrap();
    assert_eq!(
        store
            .advance_agent_runtime_transition(&stopped_request)
            .await
            .unwrap(),
        stopped
    );
    let target_authority = structured_authority();
    publish_runtime_authority(&store, &target_authority).await;
    let started = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(target_authority),
            },
            130,
        ))
        .await
        .unwrap();

    assert_eq!(
        store
            .agent_runtime_selection(&source.agent_id)
            .await
            .unwrap(),
        Some(source)
    );
    assert_eq!(started.state, AgentRuntimeTransitionStateV1::TargetStarted);

    let committed = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            3,
            AgentRuntimeTransitionAdvanceV1::Committed,
            140,
        ))
        .await
        .unwrap();
    let target = plan.target_selection_at(140).unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
    assert!(
        store
            .active_agent_runtime_transition(&target.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .agent_runtime_selection(&target.agent_id)
            .await
            .unwrap(),
        Some(target)
    );
    assert_eq!(
        store
            .agent_runtime_transition_by_idempotency_key("switch-agent-1-to-chat")
            .await
            .unwrap(),
        Some(committed)
    );
}

/// A failure stays with the login its turn ran on, also once the Agent runs
/// on another one (#4493).
#[tokio::test]
async fn a_login_is_read_as_of_an_instant_across_a_switch() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let home = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-home".into(),
        credential_generation: Some("home-generation".into()),
    };
    let login_at = async |at_ms| {
        store
            .agent_login_at(&source.agent_id, at_ms)
            .await
            .unwrap()
            .map(|(_, login)| login)
    };
    assert_eq!(login_at(120).await, Some(execution_profile()));
    // A failure from before this Agent, in a conversation it resumed.
    assert_eq!(
        login_at(source.updated_at_ms).await,
        Some(execution_profile())
    );
    assert_eq!(login_at(source.updated_at_ms - 1).await, None);

    let mut plan = intent("transition-1", "switch-agent-1-to-another-account");
    plan.target_execution_profile = home.clone();
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let mut target_authority = structured_authority();
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &mut target_authority
    else {
        unreachable!()
    };
    binding.execution_profile = home.clone();
    let steps = [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: None,
            authority: Box::new(target_authority.clone()),
        },
        AgentRuntimeTransitionAdvanceV1::Committed,
    ];
    for (revision, step) in (1..).zip(steps) {
        if revision == 2 {
            publish_runtime_authority(&store, &target_authority).await;
        }
        // Until the switch commits, the Agent runs on the login it leaves.
        assert_eq!(login_at(125).await, Some(execution_profile()));
        store
            .advance_agent_runtime_transition(&advance(
                &plan.operation_id,
                revision,
                step,
                110 + revision * 10,
            ))
            .await
            .unwrap();
    }

    assert_eq!(login_at(139).await, Some(execution_profile()));
    assert_eq!(login_at(140).await, Some(home));
    let nobody = AgentIdV1::new("agent-unknown").unwrap();
    assert_eq!(store.agent_login_at(&nobody, 140).await.unwrap(), None);
}

#[tokio::test]
async fn transition_admission_rejects_a_stale_source_runtime_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let mut stale = intent("transition-stale-source", "switch-stale-source");
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &mut stale.source_authority
    else {
        unreachable!()
    };
    authority.binding.binding_generation += 1;
    authority.updated_at_ms += 1;

    assert!(matches!(
        store.admit_agent_runtime_transition(&stale).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert!(
        store
            .agent_runtime_transition(&stale.operation_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn target_started_requires_the_provider_published_exact_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-stale-target", "switch-stale-target");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let target_authority = structured_authority();
    let started_request = advance(
        &plan.operation_id,
        stopped.journal_revision,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: None,
            authority: Box::new(target_authority.clone()),
        },
        130,
    );

    assert!(matches!(
        store
            .advance_agent_runtime_transition(&started_request)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(
        store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap()
            .unwrap(),
        stopped
    );

    publish_runtime_authority(&store, &target_authority).await;
    assert_eq!(
        store
            .advance_agent_runtime_transition(&started_request)
            .await
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::TargetStarted
    );
}

#[tokio::test]
async fn native_target_started_replay_rechecks_the_current_checkpoint_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let mut plan = intent("transition-native-target", "switch-native-target");
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some("credential-b-1".into()),
    };
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            admitted.journal_revision,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: mut target,
    } = native_authority()
    else {
        unreachable!()
    };
    target.binding.session_id = "session-b".into();
    target.binding.credential_reference_id = Some("account-b".into());
    target.binding.binding_generation = 2;
    target.binding.bound_at_ms = 130;
    target.runner_principal = "runner-principal-b".into();
    target.runner_instance = "runner-instance-b".into();
    target.channel_epoch = "2".into();
    target.host_instance_id = "host-instance-b".into();
    target.terminal_epoch = "terminal-epoch-b".into();
    target.updated_at_ms = 130;
    store
        .upsert_agent_checkpoint_binding_authority(&target)
        .await
        .unwrap();
    let target_authority = AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: target.clone(),
    };
    let started_request = advance(
        &plan.operation_id,
        stopped.journal_revision,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: Some("runtime-native-successor-key".into()),
            authority: Box::new(target_authority),
        },
        130,
    );
    let started = store
        .advance_agent_runtime_transition(&started_request)
        .await
        .unwrap();
    assert_eq!(started.state, AgentRuntimeTransitionStateV1::TargetStarted);

    let mut newer = target;
    newer.binding.session_id = "session-c".into();
    newer.binding.binding_generation = 3;
    newer.binding.bound_at_ms = 140;
    newer.runner_principal = "runner-principal-c".into();
    newer.runner_instance = "runner-instance-c".into();
    newer.channel_epoch = "3".into();
    newer.host_instance_id = "host-instance-c".into();
    newer.terminal_epoch = "terminal-epoch-c".into();
    newer.updated_at_ms = 140;
    store
        .upsert_agent_checkpoint_binding_authority(&newer)
        .await
        .unwrap();

    assert!(matches!(
        store
            .advance_agent_runtime_transition(&started_request)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}

#[tokio::test]
async fn source_stop_policy_is_durable_idempotency_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let mut discard = intent("transition-discard", "switch-agent-1-discard");
    discard.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Discard;

    let admitted = store
        .admit_agent_runtime_transition(&discard)
        .await
        .unwrap();
    assert_eq!(
        admitted.intent.source_stop_policy,
        dure_app::AgentRuntimeSourceStopPolicyV1::Discard
    );
    assert_eq!(
        store
            .agent_runtime_transition(&discard.operation_id)
            .await
            .unwrap()
            .unwrap()
            .intent
            .source_stop_policy,
        dure_app::AgentRuntimeSourceStopPolicyV1::Discard
    );

    let mut conflicting_replay = discard;
    conflicting_replay.source_stop_policy = dure_app::AgentRuntimeSourceStopPolicyV1::Preserve;
    assert!(matches!(
        store
            .admit_agent_runtime_transition(&conflicting_replay)
            .await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));
}

#[tokio::test]
async fn corrected_target_atomically_replaces_one_failed_intent() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-superseded", "switch-superseded");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let parked = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "claude_launch_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            130,
        ))
        .await
        .unwrap();
    let mut successor_intent = plan.clone();
    successor_intent.operation_id = OperationIdV1::new("transition-successor").unwrap();
    successor_intent.idempotency_key = "switch-successor".into();
    successor_intent.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: Some(AgentSpawnModelSelectionV1::parse("claude-opus-4-1").unwrap()),
        effort: None,
        permission_mode: None,
    });
    successor_intent.requested_at_ms = 140;
    let request = AgentRuntimeTransitionSupersedeRequestV1 {
        schema_version: 1,
        operation_id: plan.operation_id.clone(),
        expected_journal_revision: parked.journal_revision,
        successor_intent,
        superseded_at_ms: 140,
    };

    let outcome = store
        .supersede_agent_runtime_transition(&request)
        .await
        .unwrap();
    let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(successor) = outcome else {
        panic!("the first exact supersede must create one successor")
    };
    assert_eq!(
        successor.state,
        AgentRuntimeTransitionStateV1::SourceStopped
    );
    assert_eq!(
        successor.predecessor_operation_id.as_ref(),
        Some(&plan.operation_id)
    );
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(successor.clone())
    );
    assert_eq!(
        store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::Superseded
    );
    assert_eq!(
        store
            .supersede_agent_runtime_transition(&request)
            .await
            .unwrap(),
        AgentRuntimeTransitionEffectAuthorizationV1::Replayed(successor),
        "the same supersede operation replays its single successor"
    );
}

#[tokio::test]
async fn successor_insert_failure_rolls_back_the_superseded_record() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-rollback", "switch-rollback");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let parked = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "claude_launch_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            130,
        ))
        .await
        .unwrap();
    let mut successor_intent = plan.clone();
    successor_intent.operation_id = OperationIdV1::new("transition-rollback-successor").unwrap();
    successor_intent.idempotency_key = "switch-rollback-successor".into();
    successor_intent.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: Some(AgentSpawnModelSelectionV1::parse("claude-opus-4-1").unwrap()),
        effort: None,
        permission_mode: None,
    });
    successor_intent.requested_at_ms = 140;
    sqlx::query(
        r#"
        CREATE TRIGGER fail_runtime_transition_successor
        BEFORE INSERT ON agent_runtime_transitions
        WHEN NEW.operation_id = 'transition-rollback-successor'
        BEGIN
            SELECT RAISE(ABORT, 'injected successor insert failure');
        END
        "#,
    )
    .execute(&store.pool)
    .await
    .unwrap();

    assert!(matches!(
        store
            .supersede_agent_runtime_transition(&AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: plan.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent,
                superseded_at_ms: 140,
            })
            .await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    assert_eq!(
        store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap(),
        Some(parked)
    );
}

#[tokio::test]
async fn retained_source_releases_the_active_slot_without_discarding_history() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let first = intent("transition-retained", "switch-retained");
    store.admit_agent_runtime_transition(&first).await.unwrap();
    let retained = store
        .advance_agent_runtime_transition(&advance(
            &first.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            120,
        ))
        .await
        .unwrap();

    assert_eq!(
        retained.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );
    assert!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(&source.agent_id)
    );
    assert_eq!(
        store
            .agent_runtime_transition(&first.operation_id)
            .await
            .unwrap(),
        Some(retained)
    );

    let second = intent("transition-after-retained", "switch-after-retained");
    let admitted = store.admit_agent_runtime_transition(&second).await.unwrap();
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(admitted)
    );
}

#[tokio::test]
async fn commit_journal_failure_rolls_back_the_selection_replacement() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-1", "switch-agent-1-to-chat");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let target_authority = structured_authority();
    publish_runtime_authority(&store, &target_authority).await;
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(target_authority),
            },
            130,
        ))
        .await
        .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_runtime_transition_commit
        BEFORE UPDATE ON agent_runtime_transitions
        WHEN NEW.state = 'committed'
        BEGIN
            SELECT RAISE(ABORT, 'injected transition commit failure');
        END
        "#,
    )
    .execute(&store.pool)
    .await
    .unwrap();

    assert!(matches!(
        store
            .advance_agent_runtime_transition(&advance(
                &plan.operation_id,
                3,
                AgentRuntimeTransitionAdvanceV1::Committed,
                140,
            ))
            .await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    assert_eq!(
        store
            .agent_runtime_selection(&source.agent_id)
            .await
            .unwrap(),
        Some(source)
    );
    assert_eq!(
        store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::TargetStarted
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_admission_allows_only_one_active_replacement_per_agent() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let first_store = initialized_store(&path).await;
    first_store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let second_store = SqliteDomainStore::open(&path).await.unwrap();
    let barrier = Arc::new(Barrier::new(3));

    let first_barrier = Arc::clone(&barrier);
    let first = tokio::spawn(async move {
        first_barrier.wait().await;
        first_store
            .admit_agent_runtime_transition(&intent("transition-a", "switch-a"))
            .await
    });
    let second_barrier = Arc::clone(&barrier);
    let second = tokio::spawn(async move {
        second_barrier.wait().await;
        second_store
            .admit_agent_runtime_transition(&intent("transition-b", "switch-b"))
            .await
    });
    barrier.wait().await;
    let results = [first.await.unwrap(), second.await.unwrap()];

    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(DomainStoreErrorV1::IdentityConflict { .. })))
            .count(),
        1
    );
}

#[tokio::test]
async fn schema_twenty_five_migrates_additively_to_runtime_transition_tables() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    sqlx::query("DROP TABLE agent_runtime_transitions")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("DROP TABLE agent_runtime_selections")
        .execute(&store.pool)
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&store.pool)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&store.pool).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 25, min_reader_version = 25, min_writer_version = 25 WHERE singleton = 1",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let table_count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM sqlite_master
        WHERE type = 'table'
          AND name IN ('agent_runtime_selections', 'agent_runtime_transitions')
        "#,
    )
    .fetch_one(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(table_count, 2);
}

#[tokio::test]
async fn schema_twenty_eight_migration_preserves_an_admitted_transition() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = initialized_store(&path).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent("transition-before-migration", "switch-before-migration");
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    // On another pooled connection, recreating the index could still find it
    // in that connection's cached schema.
    let mut connection = store.pool.acquire().await.unwrap();
    sqlx::query("DROP INDEX agent_runtime_transitions_active_idx")
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query("DROP TABLE agent_runtime_transitions")
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query(
        r#"
        CREATE TABLE agent_runtime_transitions (
            operation_id TEXT PRIMARY KEY,
            idempotency_key TEXT NOT NULL UNIQUE,
            agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
            state TEXT NOT NULL CHECK (
                state IN ('admitted', 'source_stopped', 'target_started', 'committed')
            ),
            journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
            record_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
            updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
            CHECK (
                (state = 'admitted' AND journal_revision = 1)
                OR (state = 'source_stopped' AND journal_revision = 2)
                OR (state = 'target_started' AND journal_revision = 3)
                OR (state = 'committed' AND journal_revision = 4)
            )
        )
        "#,
    )
    .execute(&mut *connection)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO agent_runtime_transitions (
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        "#,
    )
    .bind(admitted.intent.operation_id.as_str())
    .bind(&admitted.intent.idempotency_key)
    .bind(admitted.intent.source.agent_id.as_str())
    .bind(admitted.state.as_str())
    .bind(admitted.journal_revision)
    .bind(serde_json::to_string(&admitted).unwrap())
    .bind(admitted.created_at_ms)
    .bind(admitted.updated_at_ms)
    .execute(&mut *connection)
    .await
    .unwrap();
    sqlx::query(
        "CREATE UNIQUE INDEX agent_runtime_transitions_active_idx ON agent_runtime_transitions (agent_id) WHERE state != 'committed'",
    )
    .execute(&mut *connection)
    .await
    .unwrap();
    assert!(
        sqlx::query(
            "UPDATE agent_runtime_transitions SET state = 'source_retained' WHERE operation_id = ?1",
        )
        .bind(plan.operation_id.as_str())
        .execute(&mut *connection)
        .await
        .is_err(),
        "the fixture must carry the v28 state CHECK, not the current schema"
    );
    downgrade_workflow_launch_fixture_to_v31(&mut *connection)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&mut *connection).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 28, min_reader_version = 28, min_writer_version = 28 WHERE singleton = 1",
    )
    .execute(&mut *connection)
    .await
    .unwrap();
    drop(connection);
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap(),
        Some(admitted)
    );
    let retained = migrated
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            120,
        ))
        .await
        .unwrap();
    assert_eq!(
        retained.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );
    let successor = intent("transition-after-migration", "switch-after-migration");
    migrated
        .admit_agent_runtime_transition(&successor)
        .await
        .unwrap();
    assert!(
        migrated
            .admit_agent_runtime_transition(&intent(
                "transition-concurrent-after-migration",
                "switch-concurrent-after-migration",
            ))
            .await
            .is_err(),
        "the migrated partial index must admit one new active attempt, not two"
    );
}

#[tokio::test]
async fn schema_eighty_two_migrates_for_admitted_superseded_transition() {
    use dure_app::{
        AgentRuntimeNativeRehostCommitV1, AgentRuntimeNativeRehostRepairTransitionV1,
        AgentRuntimeNativeRehostSourceV1,
    };

    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = initialized_store(&path).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let plan = intent(
        "transition-before-v83-migration",
        "switch-before-v83-migration",
    );
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 82, min_reader_version = 82, min_writer_version = 82 WHERE singleton = 1",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap(),
        Some(admitted.clone())
    );

    // Exercise the new persisted shape enabled by this schema bump: superseding
    // an immediate (non-deferred) Admitted transition at journal_revision 2.
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority: source } =
        &admitted.intent.source_authority
    else {
        unreachable!()
    };
    let mut target = source.clone();
    target.binding.session_id = "session-after-v83-resume".into();
    target.binding.binding_generation += 1;
    target.binding.bound_at_ms = 150;
    target.host_instance_id = "host-after-v83-resume".into();
    target.terminal_epoch = "terminal-after-v83-resume".into();
    target.updated_at_ms = 150;
    let resume_op = OperationIdV1::new("native-resume-after-migration").unwrap();
    migrated
        .commit_agent_runtime_native_rehost(&AgentRuntimeNativeRehostCommitV1 {
            schema_version: 1,
            operation_id: resume_op.clone(),
            request_source: AgentRuntimeNativeRehostSourceV1::from_authority(source),
            source_selection: admitted.intent.source.clone(),
            source_authority: source.clone(),
            repair_transition: Some(AgentRuntimeNativeRehostRepairTransitionV1 {
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: admitted.journal_revision,
                retain_replacement_authority: true,
                retired_replacement_authority: None,
            }),
            target_authority: target,
            target_execution_profile: admitted.intent.source.execution_profile.clone(),
            target_permission_mode: admitted.intent.source.permission_mode.clone(),
            target_launch_idempotency_key: resume_op.clone(),
            target_provider_launch_reference: None,
            committed_at_ms: 150,
        })
        .await
        .unwrap();
    migrated.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let superseded = reopened
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(superseded.journal_revision, 2);
    assert!(superseded.deferred_target.is_none());
    assert_eq!(
        superseded.superseded_by_operation_id.as_ref(),
        Some(&resume_op)
    );
}

#[tokio::test]
async fn non_workspace_post_start_rejection_persists_and_rehost_advances_past_retired_native_target()
 {
    use dure_app::{
        AgentRuntimeNativeRehostCommitV1, AgentRuntimeNativeRehostRepairTransitionV1,
        AgentRuntimeNativeRehostSourceV1, AgentRuntimeReplacementAuthorityV1,
    };

    let root = TempDir::new().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = initialized_store(&path).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let source_authority = store
        .agent_checkpoint_binding_authority(&source.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut plan = intent("post-start-native-1", "post-start-native-1-key");
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some("credential-b-1".into()),
    };
    let launch_identity = dure_app::agent_runtime_native_launch_identity_v1(&plan.operation_id);
    let mut started_target = source_authority.clone();
    started_target.binding.session_id = launch_identity.session_id.clone();
    started_target.binding.credential_reference_id = Some("account-b".into());
    started_target.binding.binding_generation = source_authority.binding.binding_generation + 1;
    started_target.binding.bound_at_ms = 120;
    started_target.runner_instance = "runner-instance-2".into();
    started_target.host_instance_id = "host-instance-2".into();
    started_target.terminal_epoch = "terminal-epoch-2".into();
    started_target.updated_at_ms = 120;

    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    let stopped = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 115,
        })
        .await
        .unwrap();
    store
        .upsert_agent_checkpoint_binding_authority(&started_target)
        .await
        .unwrap();
    let started = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: started_target.clone(),
                }),
                launch_idempotency_key: Some(launch_identity.launch_idempotency_key),
                workspace: None,
            },
            advanced_at_ms: 120,
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap(),
        vec![source.agent_id.clone()]
    );

    let parked = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: started.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                    "agent_runtime_transition_commit_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::NativeCli {
                            authority: started_target.clone(),
                        },
                    ))),
                },
                replacement_workspace: None,
            },
            advanced_at_ms: 130,
        })
        .await
        .unwrap();
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
    assert_eq!(parked.post_start_rejections, 1);
    assert!(
        store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .is_empty(),
        "a transition parked in repair_required must leave the recovery candidate queue"
    );
    store.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(parked.clone())
    );

    let mut rehost_target = started_target.clone();
    rehost_target.binding.session_id = "session-after-retired-native".into();
    rehost_target.binding.credential_reference_id = Some("account-work".into());
    rehost_target.binding.binding_generation = started_target.binding.binding_generation + 1;
    rehost_target.binding.bound_at_ms = 150;
    rehost_target.runner_instance = "runner-instance-3".into();
    rehost_target.host_instance_id = "host-instance-3".into();
    rehost_target.terminal_epoch = "terminal-epoch-3".into();
    rehost_target.updated_at_ms = 150;
    let rehost_op = OperationIdV1::new("rehost-past-retired-native").unwrap();
    let receipt = reopened
        .commit_agent_runtime_native_rehost(&AgentRuntimeNativeRehostCommitV1 {
            schema_version: 1,
            operation_id: rehost_op.clone(),
            request_source: AgentRuntimeNativeRehostSourceV1::from_authority(&started_target),
            source_selection: source.clone(),
            source_authority,
            repair_transition: Some(AgentRuntimeNativeRehostRepairTransitionV1 {
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                retain_replacement_authority: false,
                retired_replacement_authority: Some(AgentRuntimeReplacementAuthorityV1(
                    AgentRuntimeBindingAuthorityV1::NativeCli {
                        authority: started_target,
                    },
                )),
            }),
            target_authority: rehost_target.clone(),
            target_execution_profile: source.execution_profile.clone(),
            target_permission_mode: source.permission_mode.clone(),
            target_launch_idempotency_key: rehost_op.clone(),
            target_provider_launch_reference: None,
            committed_at_ms: 150,
        })
        .await
        .unwrap();
    assert_eq!(receipt.authority, rehost_target);
    assert_eq!(receipt.selection.revision, source.revision + 1);
    assert_eq!(
        reopened
            .agent_checkpoint_binding_authority(&source.agent_id)
            .await
            .unwrap(),
        Some(rehost_target)
    );
    let superseded = reopened
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
    assert!(superseded.replacement_authority.is_none());
    assert_eq!(
        superseded.superseded_by_operation_id.as_ref(),
        Some(&rehost_op)
    );
}

#[tokio::test]
async fn replacing_an_admitted_account_switch_is_atomic_and_stops_at_restart() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let (plan, admitted) = admit_login_switch(&store, &source).await;
    let mut request = AgentRuntimeTransitionSupersedeRequestV1 {
        schema_version: 1,
        operation_id: plan.operation_id.clone(),
        expected_journal_revision: 1,
        successor_intent: AgentRuntimeTransitionIntentV1 {
            operation_id: OperationIdV1::new("to-default").unwrap(),
            idempotency_key: "switch-default".into(),
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            requested_at_ms: 140,
            ..plan.clone()
        },
        superseded_at_ms: 140,
    };
    sqlx::query("CREATE TRIGGER fail_new_switch BEFORE INSERT ON agent_runtime_transitions BEGIN SELECT RAISE(ABORT, 'injected switch failure'); END")
        .execute(&store.pool).await.unwrap();
    assert!(matches!(
        store.supersede_agent_runtime_transition(&request).await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(admitted)
    );
    sqlx::query("DROP TRIGGER fail_new_switch")
        .execute(&store.pool)
        .await
        .unwrap();

    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    assert!(matches!(
        store.supersede_agent_runtime_transition(&request).await,
        Err(DomainStoreErrorV1::RevisionConflict { .. })
    ));
    request.expected_journal_revision = stopped.journal_revision;
    assert!(matches!(
        store.supersede_agent_runtime_transition(&request).await,
        Err(DomainStoreErrorV1::InvalidEventStream { .. })
    ));
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(stopped)
    );
}

async fn admit_login_switch(
    store: &SqliteDomainStore,
    source: &AgentRuntimeSelectionV1,
) -> (
    AgentRuntimeTransitionIntentV1,
    dure_app::AgentRuntimeTransitionRecordV1,
) {
    let mut plan = intent("to-home", "switch-home");
    plan.target_interaction_profile = source.interaction_profile;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "home".into(),
        credential_generation: Some("generation-home".into()),
    };
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    (plan, admitted)
}

#[tokio::test]
async fn keeping_the_login_rolls_back_with_the_receipt_and_refuses_after_stop() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let (plan, admitted) = admit_login_switch(&store, &source).await;
    let keep = advance(
        &plan.operation_id,
        1,
        AgentRuntimeTransitionAdvanceV1::SourceRetained {
            reason: None,
            login: None,
        },
        120,
    );
    let stay = || {
        store.record_agent_runtime_unchanged_request(
            "stay",
            "fingerprint",
            &source,
            &plan.source_authority,
            Some(&keep),
        )
    };
    sqlx::query("CREATE TRIGGER fail_stay BEFORE INSERT ON agent_runtime_transition_requests BEGIN SELECT RAISE(ABORT, 'receipt failure'); END")
        .execute(&store.pool).await.unwrap();
    assert!(matches!(
        stay().await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(admitted)
    );
    sqlx::query("DROP TRIGGER fail_stay")
        .execute(&store.pool)
        .await
        .unwrap();
    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    assert!(stay().await.is_err());
    assert_eq!(
        store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        Some(stopped)
    );
    assert!(
        store
            .agent_runtime_request_receipt("stay")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn native_usage_reads_the_binding_and_current_name_without_an_agent_probe() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let provider = ProviderIdV1::new("claude").unwrap();
    let history = store.usage_bindings(&provider, 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].conversation, "conversation-1");
    assert_eq!(history[0].account, "account-work");
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    sqlx::query("UPDATE agents SET given_name = 'Reviewer' WHERE agent_id = 'agent-1'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert_eq!(
        store.login_agent_names(&provider).await.unwrap(),
        [(
            "account-work".into(),
            "agent-1".into(),
            "Reviewer".into(),
            false
        )]
    );
    let history = store.usage_bindings(&provider, 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].name, "Reviewer");
}

#[tokio::test]
async fn discard_admitted_transition_removes_only_unreferenced_admitted_rows() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let source = store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();

    // Admitted row with matching revision is discarded.
    let (plan, admitted) = admit_login_switch(&store, &source).await;
    assert!(
        !store
            .discard_admitted_agent_runtime_transition(
                &plan.operation_id,
                admitted.journal_revision + 1,
            )
            .await
            .unwrap(),
        "mismatched journal_revision must not delete the row"
    );
    assert!(
        store
            .discard_admitted_agent_runtime_transition(
                &plan.operation_id,
                admitted.journal_revision,
            )
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap(),
        None
    );

    // An admitted row referenced by a request receipt or while an unfinished
    // recovery owns the agent must not be discarded.
    let (plan_req, admitted_req) = admit_login_switch(&store, &source).await;
    sqlx::query(
        "INSERT INTO agent_runtime_transition_requests \
         (idempotency_key, agent_id, fingerprint, outcome_json) \
         VALUES ('req-discard', 'agent-1', 'fp', ?1)",
    )
    .bind(format!(
        "{{\"kind\":\"transition\",\"operationId\":\"{}\"}}",
        plan_req.operation_id.as_str()
    ))
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        !store
            .discard_admitted_agent_runtime_transition(
                &plan_req.operation_id,
                admitted_req.journal_revision,
            )
            .await
            .unwrap()
    );
    sqlx::query(
        "DELETE FROM agent_runtime_transition_requests WHERE idempotency_key = 'req-discard'",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_recoveries (attempt_id, agent_id, record_json) \
         VALUES ('rec-discard', 'agent-1', '{\"stopped\":null}')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        !store
            .discard_admitted_agent_runtime_transition(
                &plan_req.operation_id,
                admitted_req.journal_revision,
            )
            .await
            .unwrap()
    );
    sqlx::query("DELETE FROM agent_recoveries WHERE attempt_id = 'rec-discard'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(
        store
            .discard_admitted_agent_runtime_transition(
                &plan_req.operation_id,
                admitted_req.journal_revision,
            )
            .await
            .unwrap()
    );

    // An advanced (source_stopped) row must never be discarded.
    let (plan2, _) = admit_login_switch(&store, &source).await;
    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan2.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    assert!(
        !store
            .discard_admitted_agent_runtime_transition(
                &plan2.operation_id,
                stopped.journal_revision,
            )
            .await
            .unwrap()
    );
    assert!(
        store
            .agent_runtime_transition(&plan2.operation_id)
            .await
            .unwrap()
            .is_some()
    );
}
