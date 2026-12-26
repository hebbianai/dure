//! Opening, answering, completing and reading one interaction restore only the
//! rows of the Dispatch they name.
use agent_orchestration::contract::{
    CompleteDispatchRequest, GetInteractionRequest, OpenInteractionReceipt,
};
use agent_orchestration::ports::StoreError;
use agent_orchestration::ports::state::StoreState;
use sha2::{Digest, Sha256};

use super::*;

/// The fingerprint the service records an operation under.
fn fingerprint(request: &impl serde::Serialize) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(request).unwrap()))
}

/// The state in the order the store returns it: interactions by ID, and the
/// deliveries of one Event by receipt.
fn stored(mut state: StoreState) -> serde_json::Value {
    state
        .interactions
        .sort_by(|one, other| one.common().id.as_str().cmp(other.common().id.as_str()));
    state.deliveries.sort_by(|one, other| {
        let key = |delivery: &DeliveryReceipt| {
            (
                delivery.event_cursor,
                delivery.receipt_id.as_str().to_owned(),
            )
        };
        key(&one.receipt).cmp(&key(&other.receipt))
    });
    serde_json::to_value(&state).unwrap()
}

/// Applies `transition` to the whole history in memory, and the same
/// operation through the store, which restores only its own rows. Checks both
/// give the same outcome and leave the same history.
async fn matching_whole_history<T: std::fmt::Debug + PartialEq>(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    transition: impl FnOnce(&mut StoreState) -> Result<T, StoreError>,
    operation: impl Future<Output = Result<T, ServiceError>>,
) -> Result<T, ServiceError> {
    let before = whole_history(store, context).await;
    let mut expected = before.clone();
    let expected_outcome = transition(&mut expected).map_err(ServiceError::from);
    let outcome = operation.await;
    assert_eq!(outcome, expected_outcome);
    let expected = if outcome.is_ok() { expected } else { before };
    assert_eq!(
        stored(whole_history(store, context).await),
        stored(expected)
    );
    outcome
}

async fn open(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: OpenInteractionRequest,
) -> Result<OpenInteractionReceipt, ServiceError> {
    let in_memory = request.clone();
    matching_whole_history(
        store,
        context,
        |state| state.open(in_memory.clone(), fingerprint(&in_memory)),
        store.interaction_service().open(request),
    )
    .await
}

async fn answer(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: AnswerDecisionRequest,
) -> Result<(), ServiceError> {
    let in_memory = request.clone();
    matching_whole_history(
        store,
        context,
        |state| state.answer(in_memory.clone(), fingerprint(&in_memory)),
        store.interaction_service().answer(request),
    )
    .await
    .map(|_| ())
}

async fn complete(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: CompleteDispatchRequest,
) -> Result<(), ServiceError> {
    let in_memory = request.clone();
    matching_whole_history(
        store,
        context,
        |state| state.complete(in_memory.clone(), fingerprint(&in_memory)),
        store.interaction_service().complete(request),
    )
    .await
    .map(|_| ())
}

fn decision(context: &DispatchContextReceipt, revision: Revision) -> OpenInteractionRequest {
    let mut request = worker_update(context, revision, "decision.pick", 6_000);
    let InteractionDraft::Message { common, .. } = request.interaction else {
        unreachable!("a worker's update is a Message");
    };
    request.interaction = InteractionDraft::Decision {
        common,
        response: ResponseSpec::Text {
            min_bytes: 1,
            max_bytes: 64,
        },
        reply_capability: context.coordinator_reply_capability.clone(),
    };
    request
}

fn decision_answer(context: &DispatchContextReceipt, revision: u64) -> AnswerDecisionRequest {
    AnswerDecisionRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        idempotency_key: "answer-pick".into(),
        interaction_id: InteractionId::new("decision.pick").unwrap(),
        target: context.target.clone(),
        expected_revision: Revision::INITIAL,
        expected_dispatch_revision: Revision::new(revision).unwrap(),
        answered_by: context.coordinator_grant.participant.clone(),
        reply_capability: context.coordinator_reply_capability.clone(),
        answer: DecisionAnswer::Text {
            value: "The second.".into(),
        },
        answered_at_ms: 6_100,
        sender: sender("agent-lead"),
    }
}

fn completion(context: &DispatchContextReceipt, revision: u64) -> CompleteDispatchRequest {
    CompleteDispatchRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        idempotency_key: "complete-scope".into(),
        message_id: InteractionId::new("completion.scope").unwrap(),
        target: context.target.clone(),
        expected_dispatch_revision: Revision::new(revision).unwrap(),
        completed_by: context.participant.clone(),
        endpoint_fence: context.endpoint_fence.clone(),
        audience: Audience {
            grants: vec![context.coordinator_grant.clone()],
        },
        completion_capability: context.completion_capability.clone(),
        title: "Completed".into(),
        result_markdown: "Done.".into(),
        completed_at_ms: 6_200,
    }
}

#[tokio::test]
async fn operations_restoring_their_own_rows_match_the_whole_history() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let context = prepare_orchestration_context(&store, "operation-scope").await;
    settle_history(&store, &context).await;
    let revision = held_inbox(&store, &context).await;

    // The same words from the same Agent again: the newer Message takes over
    // the held wake of the earlier one.
    let mut repeat = message(
        &context,
        revision,
        "message.repeat",
        sender("agent-reviewer"),
        5_000,
    );
    let InteractionDraft::Message { common, .. } = &mut repeat.interaction else {
        unreachable!("a Message");
    };
    common.title = "Message message.held-2".into();
    common.description_markdown = "Body of message.held-2.".into();
    let repeated = open(&store, &context, repeat.clone()).await.unwrap();
    assert_eq!(
        worker_delivery(&context, &repeated.deliveries)
            .wake
            .map(|wake| wake.state),
        Some(DeliveryWakeState::QueuedUntilNextTurn),
        "the held wake moved to the newer Message"
    );

    // A replay returns the delivery as it is now, not as it was opened.
    let delivery = worker_delivery(&context, &repeated.deliveries);
    store
        .interaction_service()
        .transition_delivery_wake(wake(
            &context,
            &delivery,
            DeliveryWakeTransition::Claim,
            5_010,
        ))
        .await
        .unwrap();
    let replayed = open(&store, &context, repeat.clone()).await.unwrap();
    assert!(replayed.idempotent);
    assert_eq!(
        worker_delivery(&context, &replayed.deliveries)
            .wake
            .map(|wake| wake.state),
        Some(DeliveryWakeState::Uncertain)
    );

    // A newer status from the same sender replaces the held one.
    let status = |id: &str, at_ms: i64| {
        let mut from = sender("agent-lead").unwrap();
        from.replace_key = Some("status".into());
        message(&context, revision, id, Some(from), at_ms)
    };
    let older = open(&store, &context, status("message.status-1", 5_011))
        .await
        .unwrap();
    hold_wake(
        &store,
        &context,
        &worker_delivery(&context, &older.deliveries),
        5_012,
    )
    .await;
    let newer = open(&store, &context, status("message.status-2", 5_016))
        .await
        .unwrap();
    assert_eq!(
        worker_delivery(&context, &newer.deliveries)
            .wake
            .map(|wake| wake.state),
        Some(DeliveryWakeState::QueuedUntilNextTurn)
    );

    // Refusals: another request under a used key, a used ID, an old revision
    // and another generation.
    let mut other = repeat.clone();
    other.opened_at_ms += 1;
    open(&store, &context, other).await.unwrap_err();
    let mut used_id = repeat.clone();
    used_id.idempotency_key = "open-used-id".into();
    open(&store, &context, used_id).await.unwrap_err();
    open(
        &store,
        &context,
        worker_update(&context, Revision::INITIAL, "update.old", 5_020),
    )
    .await
    .unwrap_err();
    let mut generation = worker_update(&context, revision, "update.generation", 5_030);
    let InteractionDraft::Message { common, .. } = &mut generation.interaction else {
        unreachable!("a Message");
    };
    common.target.generation = agent_orchestration::domain::Generation::new(7).unwrap();
    assert!(matches!(
        open(&store, &context, generation).await,
        Err(ServiceError::GenerationConflict)
    ));

    // A Decision, its answer, each twice, and the completion.
    let revision = revision.get();
    open(
        &store,
        &context,
        decision(&context, Revision::new(revision).unwrap()),
    )
    .await
    .unwrap();
    let mut unknown = decision_answer(&context, revision + 1);
    unknown.interaction_id = InteractionId::new("decision.unknown").unwrap();
    answer(&store, &context, unknown).await.unwrap_err();
    for _ in 0..2 {
        answer(&store, &context, decision_answer(&context, revision + 1))
            .await
            .unwrap();
    }
    for _ in 0..2 {
        complete(&store, &context, completion(&context, revision + 2))
            .await
            .unwrap();
    }
    // A completed Dispatch still takes messages.
    open(
        &store,
        &context,
        message(
            &context,
            Revision::new(revision + 3).unwrap(),
            "message.follow-up",
            sender("agent-lead"),
            6_300,
        ),
    )
    .await
    .unwrap();

    for id in [
        "message.repeat",
        "decision.pick",
        "completion.scope",
        "none",
    ] {
        let request = GetInteractionRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            authority: context.target.authority.clone(),
            interaction_id: InteractionId::new(id).unwrap(),
            participant: context.participant.clone(),
            read_capability: context.interaction_capability.clone(),
            endpoint_fence: Some(context.endpoint_fence.clone()),
        };
        let expected = whole_history(&store, &context).await.interaction(&request);
        assert_eq!(expected.is_some(), id != "none");
        assert_eq!(
            store.interaction_service().get(request).await.ok(),
            expected,
            "{id}"
        );
    }
}

/// When the Dispatch's row last changed.
async fn updated_at(connection: &mut SqliteConnection, context: &DispatchContextReceipt) -> i64 {
    sqlx::query_scalar(
        "SELECT updated_at_ms FROM workflow_interaction_authorities WHERE dispatch_id = ?1",
    )
    .bind(context.target.dispatch_id.as_str())
    .fetch_one(connection)
    .await
    .unwrap()
}

/// Another Dispatch's history, and this one's settled part, can be as long as
/// it likes: none of it is read, and none of its rows is written.
#[tokio::test]
async fn operations_leave_the_rest_of_the_history_alone() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let (_, first) = first_dispatch(&store, "first").await;
    settle_history(&store, &first).await;
    complete_orchestration_context(&store, &first, "first", 4_000).await;
    let context = successor_dispatch(&store, &first, "successor").await;
    let mut other = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    // None of the first Dispatch's records decodes any more.
    for statement in [
        "UPDATE workflow_interactions SET record_json = '{'",
        "UPDATE workflow_interaction_events SET event_json = '{'",
        "UPDATE workflow_interaction_deliveries SET delivery_json = '{'",
        "UPDATE workflow_interaction_idempotency SET entry_json = '{'",
    ] {
        assert!(
            sqlx::query(statement)
                .execute(&mut other)
                .await
                .unwrap()
                .rows_affected()
                > 0
        );
    }
    let before = updated_at(&mut other, &first).await;

    let service = store.interaction_service();
    service
        .open(message(
            &context,
            Revision::INITIAL,
            "message.next",
            sender("agent-lead"),
            5_500,
        ))
        .await
        .unwrap();
    service
        .open(decision(&context, Revision::INITIAL))
        .await
        .unwrap();
    service.answer(decision_answer(&context, 2)).await.unwrap();
    service.complete(completion(&context, 3)).await.unwrap();

    assert_eq!(updated_at(&mut other, &first).await, before);
    assert!(
        load_state(
            &mut store.pool.acquire().await.unwrap(),
            &context.target.authority,
            Scope::Authority
        )
        .await
        .is_err(),
        "the whole history does not decode"
    );
}
