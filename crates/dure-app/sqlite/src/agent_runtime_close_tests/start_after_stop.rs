//! A start after an exact stop takes over the step that stop names: a rest, or
//! a start that gave up. Nothing else opens the way to it.
use super::*;
use dure_app::{
    AgentRestOutcomeV1, AgentRuntimeReplacementAuthorityV1, AgentRuntimeTransitionRecordV1,
    AgentRuntimeTransitionStateV1 as Stage,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Resting,
    RestingForAnotherAccount,
    GaveUp,
    GaveUpHoldingItsTarget,
}

const STEPS: [Step; 4] = [
    Step::Resting,
    Step::RestingForAnotherAccount,
    Step::GaveUp,
    Step::GaveUpHoldingItsTarget,
];

fn other_account() -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-other".into(),
        credential_generation: Some("credential-other-1".into()),
    }
}

async fn stand(store: &SqliteDomainStore, step: Step) -> AgentRuntimeTransitionRecordV1 {
    match step {
        Step::GaveUp => return park_transition(store).await.1,
        Step::GaveUpHoldingItsTarget => return removal::park_replaced_binding(store).await,
        Step::Resting | Step::RestingForAnotherAccount => {}
    }
    let mut rest = transition_intent();
    rest.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    if step == Step::RestingForAnotherAccount {
        rest.target_execution_profile = other_account();
        let next_start = dure_app::AgentRuntimeDeferredTargetV1::Waiting;
        store
            .admit_agent_runtime_transition_with_start_folder(
                &rest,
                Some(next_start),
                None,
                None,
                None,
            )
            .await
            .unwrap();
    } else {
        store
            .admit_deferred_agent_runtime_transition(&rest)
            .await
            .unwrap();
    }
    let asleep = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: rest.operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 120,
        })
        .await
        .unwrap();
    assert!(asleep.is_dormant());
    assert_eq!(asleep.is_resting(), step == Step::Resting);
    asleep
}

async fn stop_at(store: &SqliteDomainStore, step: &AgentRuntimeTransitionRecordV1) {
    let close = close_parked_transition(step, "stop");
    store.admit_agent_runtime_close(&close).await.unwrap();
    removal::stop(store, &close).await;
}

fn start(operation: &str) -> AgentRuntimeTransitionIntentV1 {
    let mut intent = transition_intent();
    intent.operation_id = OperationIdV1::new(operation).unwrap();
    intent.idempotency_key = operation.into();
    intent.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    intent.requested_at_ms = 160;
    intent
}

async fn journals(
    store: &SqliteDomainStore,
) -> (
    Option<AgentRuntimeTransitionRecordV1>,
    Option<dure_app::AgentRuntimeCloseRecordV1>,
) {
    let agent = selection().agent_id;
    (
        store.active_agent_runtime_transition(&agent).await.unwrap(),
        store.effective_agent_runtime_close(&agent).await.unwrap(),
    )
}

async fn refused(store: &SqliteDomainStore, intent: &AgentRuntimeTransitionIntentV1) {
    let before = journals(store).await;
    let error = store
        .admit_agent_runtime_transition(intent)
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            DomainStoreErrorV1::IdentityConflict { .. } | DomainStoreErrorV1::InvalidRecord { .. }
        ),
        "{error:?}"
    );
    assert_eq!(journals(store).await, before, "a refusal changes nothing");
}

#[tokio::test]
async fn a_start_takes_over_the_step_its_exact_stop_names() {
    for step in STEPS {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&root.path().join("domain.sqlite")).await;
        let parked = stand(&store, step).await;
        refused(&store, &start("before-the-stop")).await;
        stop_at(&store, &parked).await;

        let mut early = start("before-the-stop-ended");
        early.requested_at_ms = 145;
        refused(&store, &early).await;
        let started = store
            .admit_agent_runtime_transition(&start("start"))
            .await
            .unwrap_or_else(|error| panic!("{step:?}: {error:?}"));
        assert_eq!(started.state, Stage::SourceStopped);
        assert_eq!(
            started.predecessor_operation_id.as_ref().unwrap().as_str(),
            "stop"
        );
        assert_eq!(
            started.replacement_authority, parked.replacement_authority,
            "{step:?}"
        );
        let agent = selection().agent_id;
        assert_eq!(
            store.active_agent_runtime_transition(&agent).await.unwrap(),
            Some(started.clone())
        );
        assert_eq!(
            store
                .admit_agent_runtime_transition(&start("start"))
                .await
                .unwrap(),
            started,
            "the same request reads its own record"
        );
        refused(&store, &start("another-start")).await;

        let retired = store
            .agent_runtime_transition(&parked.intent.operation_id)
            .await
            .unwrap()
            .unwrap();
        retired.validate().unwrap();
        assert_eq!(retired.state, Stage::Superseded);
        assert_eq!(
            retired.superseded_by_operation_id.as_ref(),
            Some(&started.intent.operation_id)
        );
        assert_eq!(retired.target_failure, parked.target_failure);
        assert!(retired.replacement_authority.is_none());
        assert_eq!(
            retired.rest_outcome(),
            (step == Step::Resting).then_some(AgentRestOutcomeV1::Rests)
        );
    }
}

#[tokio::test]
async fn a_stop_that_has_not_ended_opens_nothing() {
    for step in STEPS {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&root.path().join("domain.sqlite")).await;
        let parked = stand(&store, step).await;
        let close = close_parked_transition(&parked, "stop");
        store.admit_agent_runtime_close(&close).await.unwrap();
        refused(&store, &start("start")).await;
        removal::stop(&store, &close).await;
        store
            .admit_agent_runtime_transition(&start("start"))
            .await
            .unwrap_or_else(|error| panic!("{step:?}: {error:?}"));
    }
}

#[tokio::test]
async fn a_start_after_a_rest_for_another_account_uses_the_account_it_names() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&root.path().join("domain.sqlite")).await;
    let rest = stand(&store, Step::RestingForAnotherAccount).await;
    stop_at(&store, &rest).await;
    let mut named = start("start");
    named.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-third".into(),
        credential_generation: Some("credential-third-1".into()),
    };
    let started = store.admit_agent_runtime_transition(&named).await.unwrap();
    assert_eq!(started.intent, named);
}

#[tokio::test]
async fn a_stop_that_names_another_step_or_revision_opens_nothing() {
    for step in STEPS {
        for edit in [
            "UPDATE agent_runtime_closes SET record_json = json_set(
                record_json, '$.intent.stoppedTransition.operationId', 'another-step')",
            "UPDATE agent_runtime_closes SET record_json = json_set(
                record_json, '$.intent.stoppedTransition.journalRevision', 9)",
            "UPDATE agent_runtime_closes SET record_json = json_remove(
                record_json, '$.intent.stoppedTransition')",
        ] {
            let root = TempDir::new().unwrap();
            let store = initialized_store(&root.path().join("domain.sqlite")).await;
            let parked = stand(&store, step).await;
            stop_at(&store, &parked).await;
            let edited = sqlx::query(edit).execute(&store.pool).await.unwrap();
            assert_eq!(edited.rows_affected(), 1);
            let (active, close) = journals(&store).await;
            assert_eq!(active.as_ref(), Some(&parked));
            assert_ne!(
                close.unwrap().intent.stopped_transition,
                parked.stopped_transition_for_close()
            );
            refused(&store, &start("start")).await;
        }
    }
}

#[tokio::test]
async fn a_refused_start_after_a_stop_leaves_the_step_and_the_stop() {
    for step in STEPS {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&root.path().join("domain.sqlite")).await;
        let parked = stand(&store, step).await;
        stop_at(&store, &parked).await;
        // The last write of the admission fails, after the step was retired.
        sqlx::query(
            "CREATE TRIGGER refuse_start BEFORE INSERT ON agent_runtime_transitions
             BEGIN SELECT RAISE(ABORT, 'fixture refuses the start'); END",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        let before = journals(&store).await;
        assert!(
            store
                .admit_agent_runtime_transition(&start("start"))
                .await
                .is_err()
        );
        assert_eq!(journals(&store).await, before);
        assert_eq!(before.0.as_ref(), Some(&parked));
        // Put to rest again, it wouldn't be a start.
        sqlx::query("DROP TRIGGER refuse_start")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .admit_deferred_agent_runtime_transition(&start("rest-again"))
                .await
                .is_err()
        );
        assert_eq!(journals(&store).await, before);
    }
}

#[tokio::test]
async fn a_removed_agent_never_starts_from_its_parked_step() {
    for step in STEPS {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&root.path().join("domain.sqlite")).await;
        let parked = stand(&store, step).await;
        let close = close_parked_transition(&parked, "removal");
        store
            .admit_agent_runtime_removal(&close, &removal::plan())
            .await
            .unwrap();
        removal::stop(&store, &close).await;
        refused(&store, &start("start")).await;
    }
}

#[tokio::test]
async fn of_two_starts_after_one_stop_one_wins() {
    for step in STEPS {
        let root = TempDir::new().unwrap();
        let store = initialized_store(&root.path().join("domain.sqlite")).await;
        let parked = stand(&store, step).await;
        stop_at(&store, &parked).await;
        let (left, right) = (start("left"), start("right"));
        let (left, right) = tokio::join!(
            store.admit_agent_runtime_transition(&left),
            store.admit_agent_runtime_transition(&right)
        );
        assert!(left.is_ok() != right.is_ok(), "{left:?} {right:?}");
        assert_eq!(
            journals(&store).await.0,
            Some(left.or(right).unwrap()),
            "{step:?}"
        );
    }
}

/// The failed step holds another binding than the one it recorded: the target
/// was started again before the stop.
#[tokio::test]
async fn a_start_replaces_the_chat_its_agent_has_now() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&root.path().join("domain.sqlite")).await;
    let mut intent = transition_intent();
    intent.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    intent.target_execution_profile = other_account();
    store.admit_agent_runtime_transition(&intent).await.unwrap();
    for (revision, advance, at) in [
        (1, AgentRuntimeTransitionAdvanceV1::SourceStopped, 120),
        (
            2,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "fixture-target-failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            130,
        ),
    ] {
        if at == 130 {
            removal::replace_binding(&store, 125).await;
        }
        store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: intent.operation_id.clone(),
                expected_journal_revision: revision,
                advance,
                advanced_at_ms: at,
            })
            .await
            .unwrap();
    }
    let agent = selection().agent_id;
    let parked = journals(&store).await.0.unwrap();
    assert!(parked.replacement_authority.is_none());
    stop_at(&store, &parked).await;
    let started = store
        .admit_agent_runtime_transition(&start("start"))
        .await
        .unwrap();
    let current = store
        .agent_interaction_for_agent(&agent)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(current, binding());
    assert_eq!(
        started.replacement_authority,
        Some(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current }
        ))
    );
}
