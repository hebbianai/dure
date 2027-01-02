//! A stopped terminal Agent starts again from the step its stop named.
use super::*;
use dure_app::{
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStore, AgentRuntimeReplacementAuthorityV1, AgentRuntimeTransitionRecordV1,
};

async fn stop(store: &SqliteDomainStore, step: &AgentRuntimeTransitionRecordV1) {
    let operation_id = OperationIdV1::new("stop").unwrap();
    store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "stop".into(),
            source: step.intent.source.clone(),
            source_authority: step.intent.source_authority.clone(),
            stopped_transition: step.stopped_transition_for_close(),
            requested_at_ms: 150,
        })
        .await
        .unwrap();
    store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: 155,
        })
        .await
        .unwrap();
}

fn start() -> AgentRuntimeTransitionIntentV1 {
    let mut intent = intent("start", "start");
    intent.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    intent.requested_at_ms = 160;
    intent
}

/// A start whose started terminal was refused and is held by its step, in
/// the Agent's own folder or the one it was moving to.
async fn held_terminal(store: &SqliteDomainStore, moving: bool) -> AgentRuntimeTransitionRecordV1 {
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let mut plan = workspace_move::move_plan(store).await;
    if !moving {
        plan.workspace_move = None;
        plan.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse("high").unwrap()),
            permission_mode: None,
        });
    }
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    workspace_move::start_target(store, &plan).await;
    let started = store
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            started.journal_revision,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                    "agent_runtime_transition_commit_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: started
                        .target_authority
                        .map(AgentRuntimeReplacementAuthorityV1)
                        .map(Box::new),
                },
                replacement_workspace: None,
            },
            140,
        ))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_start_takes_over_a_stopped_terminal_and_the_target_it_held() {
    for case in ["resting", "held", "moving"] {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&database_path(&root)).await;
        // The Agent's earlier Chat stays as it ended.
        publish_runtime_authority(&store, &structured_authority()).await;
        let step = match case {
            "resting" => deferred::stopped_deferred(&store).await,
            _ => held_terminal(&store, case == "moving").await,
        };
        assert_eq!(step.replacement_authority.is_some(), case != "resting");
        stop(&store, &step).await;
        let started = store
            .admit_agent_runtime_transition(&start())
            .await
            .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        assert_eq!(
            started.replacement_authority, step.replacement_authority,
            "{case}"
        );
        assert_eq!(started.intent.workspace_move, None);
        let retired = store
            .agent_runtime_transition(&step.intent.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retired.state, AgentRuntimeTransitionStateV1::Superseded);
        assert_eq!(retired.replacement_authority, None);
    }
}

/// Moving an Agent to another folder isn't a request to start it again.
#[tokio::test]
async fn a_folder_move_leaves_a_stopped_step_parked() {
    for resting in [true, false] {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&database_path(&root)).await;
        let step = if resting {
            deferred::stopped_deferred(&store).await
        } else {
            held_terminal(&store, false).await
        };
        stop(&store, &step).await;
        let mut moving = workspace_move::move_plan(&store).await;
        moving.operation_id = OperationIdV1::new("move-after-stop").unwrap();
        moving.idempotency_key = "move-after-stop".into();
        moving.requested_at_ms = 160;
        assert!(matches!(
            store.admit_agent_runtime_transition(&moving).await,
            Err(DomainStoreErrorV1::IdentityConflict {
                entity: "agent runtime transition",
                ..
            })
        ));
        assert_eq!(
            store
                .active_agent_runtime_transition(&step.intent.source.agent_id)
                .await
                .unwrap(),
            Some(step)
        );
    }
}
