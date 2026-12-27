//! Journals that a backend up to v135 repaired with `agent_runtime.repair`.

use dure_app::{AgentRuntimeTransitionRecordV1, agent_runtime_native_launch_identity_v1};

use super::*;

fn native_plan(name: &str) -> AgentRuntimeTransitionIntentV1 {
    let mut plan = intent(name, &format!("switch-{name}"));
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some("credential-b-1".into()),
    };
    plan
}

fn target_failed() -> AgentRuntimeTransitionAdvanceV1 {
    AgentRuntimeTransitionAdvanceV1::RepairRequired {
        replacement_workspace: None,
        failure: AgentRuntimeTargetFailureV1::new(
            AgentRuntimeTargetFailureKindV1::LaunchFailed,
            "claude_launch_failed",
        )
        .unwrap(),
        replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
    }
}

/// Fails the plan's target once, stores the journal as such a backend's repair
/// left it, and reads it back from a store opened again.
async fn repaired_journal(
    temp_dir: &TempDir,
    plan: &AgentRuntimeTransitionIntentV1,
    repair: &OperationIdV1,
) -> (SqliteDomainStore, AgentRuntimeTransitionRecordV1) {
    let store = initialized_store(&database_path(temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    store.admit_agent_runtime_transition(plan).await.unwrap();
    let stopped = AgentRuntimeTransitionAdvanceV1::SourceStopped;
    store
        .advance_agent_runtime_transition(&advance(&plan.operation_id, 1, stopped, 120))
        .await
        .unwrap();
    let mut repaired = store
        .advance_agent_runtime_transition(&advance(&plan.operation_id, 2, target_failed(), 130))
        .await
        .unwrap();
    repaired.state = AgentRuntimeTransitionStateV1::SourceStopped;
    repaired.target_failure = None;
    repaired.last_repair_operation_id = Some(repair.clone());
    repaired.journal_revision = 4;
    repaired.updated_at_ms = 140;
    sqlx::query(
        "UPDATE agent_runtime_transitions SET state = ?2, journal_revision = ?3, \
         record_json = ?4, updated_at_ms = ?5 WHERE operation_id = ?1",
    )
    .bind(plan.operation_id.as_str())
    .bind(repaired.state.as_str())
    .bind(repaired.journal_revision)
    .bind(serde_json::to_string(&repaired).unwrap())
    .bind(repaired.updated_at_ms)
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;

    let store = SqliteDomainStore::open(&database_path(temp_dir))
        .await
        .unwrap();
    assert_eq!(
        store
            .active_agent_runtime_transition(&plan.source.agent_id)
            .await
            .unwrap(),
        Some(repaired.clone())
    );
    (store, repaired)
}

#[tokio::test]
async fn a_repaired_journal_starts_its_target_as_the_repair_and_commits() {
    let temp_dir = TempDir::new().unwrap();
    let plan = native_plan("repaired-commit");
    let repair = OperationIdV1::new("runtime-repair-1").unwrap();
    let (store, repaired) = repaired_journal(&temp_dir, &plan, &repair).await;

    let launch = agent_runtime_native_launch_identity_v1(&repair);
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: mut target,
    } = native_authority()
    else {
        unreachable!()
    };
    target.binding.session_id = launch.session_id;
    target.binding.credential_reference_id = Some("account-b".into());
    target.binding.binding_generation = 2;
    target.binding.bound_at_ms = 150;
    target.runner_principal = "runner-principal-b".into();
    target.runner_instance = "runner-instance-b".into();
    target.channel_epoch = "2".into();
    target.host_instance_id = "host-instance-b".into();
    target.terminal_epoch = "terminal-epoch-b".into();
    target.updated_at_ms = 150;
    store
        .upsert_agent_checkpoint_binding_authority(&target)
        .await
        .unwrap();
    let started = |launch_idempotency_key: String| {
        let started = AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: Some(launch_idempotency_key),
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: target.clone(),
            }),
        };
        advance(&plan.operation_id, repaired.journal_revision, started, 150)
    };
    // Its session and its launch key both come from the repair, never one from
    // the switch the repair continued.
    let switch_key =
        agent_runtime_native_launch_identity_v1(&plan.operation_id).launch_idempotency_key;
    store
        .advance_agent_runtime_transition(&started(switch_key))
        .await
        .unwrap_err();
    store
        .advance_agent_runtime_transition(&started(launch.launch_idempotency_key))
        .await
        .unwrap();
    let committed = AgentRuntimeTransitionAdvanceV1::Committed;
    let committed = store
        .advance_agent_runtime_transition(&advance(&plan.operation_id, 5, committed, 160))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
    assert_eq!(committed.last_repair_operation_id, Some(repair));
    assert_eq!(
        store
            .agent_runtime_selection(&plan.source.agent_id)
            .await
            .unwrap(),
        Some(plan.target_selection_at(160).unwrap())
    );
}

#[tokio::test]
async fn a_repaired_journal_that_fails_again_gives_way_to_the_next_switch() {
    let temp_dir = TempDir::new().unwrap();
    let plan = native_plan("repaired-again");
    let repair = OperationIdV1::new("runtime-repair-1").unwrap();
    let (store, repaired) = repaired_journal(&temp_dir, &plan, &repair).await;
    let parked = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            repaired.journal_revision,
            target_failed(),
            150,
        ))
        .await
        .unwrap();
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);

    let mut successor_intent = native_plan("after-the-repair");
    successor_intent.requested_at_ms = 160;
    let outcome = store
        .supersede_agent_runtime_transition(&AgentRuntimeTransitionSupersedeRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: parked.journal_revision,
            successor_intent,
            superseded_at_ms: 160,
        })
        .await
        .unwrap();
    let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(successor) = outcome else {
        panic!("the next switch must replace the failed one")
    };
    assert_eq!(
        successor.predecessor_operation_id.as_ref(),
        Some(&plan.operation_id)
    );
    let replaced = store
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replaced.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(replaced.last_repair_operation_id, Some(repair));
}
