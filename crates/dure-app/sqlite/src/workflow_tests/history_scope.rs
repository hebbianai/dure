//! An operation that restores only part of an authority's history gives the
//! same outcome as the whole history and reads nothing outside its part: a
//! delivery's wake restores the delivery's inbox, an Event read the reader's
//! rows.
use agent_orchestration::contract::{
    AnswerDecisionRequest, DeliveryReceipt, DeliveryWakeState, DeliveryWakeTransition,
    EventAcknowledgement, EventOrder, EventSelection, InspectEventsRequest, InteractionDraft,
    InteractionDraftCommon, OpenInteractionRequest, ServiceError, TransitionDeliveryWakeReceipt,
    TransitionDeliveryWakeRequest,
};
use agent_orchestration::domain::{
    ChannelOrigin, DecisionAnswer, InteractionRecord, InteractionSender, MessagePurpose,
    RemoteSender, ResponseSpec, SenderAgentRef, SenderOrigin, SenderSelector, WakeEffectRef,
    WakeReasonCode,
};
use agent_orchestration::ports::ReadEventsStoreRequest;

use super::*;
use crate::orchestration::load_state;
use crate::orchestration::scope::Scope;

/// Messages the worker read and acknowledged before the inbox under test.
const SETTLED: usize = 12;

mod operations;

fn worker_grant(context: &DispatchContextReceipt) -> AudienceGrant {
    AudienceGrant {
        membership_ref: MembershipRef::new("membership-worker-inbox").unwrap(),
        participant: context.participant.clone(),
        roles: vec![RoleRef::new("role.worker").unwrap()],
        capabilities: vec![context.delivery_capability.clone()],
        delivery_capability: context.delivery_capability.clone(),
    }
}

fn sender(agent: &str) -> Option<InteractionSender> {
    Some(InteractionSender {
        agent: Some(SenderAgentRef::new(agent).unwrap()),
        label: None,
        replace_key: None,
        remote: None,
        origin: None,
    })
}

/// A Message from the coordinator to the worker, on the Dispatch at
/// `revision`.
fn message(
    context: &DispatchContextReceipt,
    revision: Revision,
    id: &str,
    from: Option<InteractionSender>,
    at_ms: i64,
) -> OpenInteractionRequest {
    OpenInteractionRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        idempotency_key: format!("open-{id}"),
        write_capability: context.interaction_capability.clone(),
        expected_dispatch_revision: revision,
        opened_at_ms: at_ms,
        interaction: InteractionDraft::Message {
            common: InteractionDraftCommon {
                id: InteractionId::new(id).unwrap(),
                target: context.target.clone(),
                author: context.coordinator_grant.participant.clone(),
                audience: Audience {
                    grants: vec![worker_grant(context)],
                },
                title: format!("Message {id}"),
                description_markdown: format!("Body of {id}."),
            },
            purpose: MessagePurpose::Update,
        },
        sender: from,
    }
}

fn worker_read(
    context: &DispatchContextReceipt,
    after: EventCursor,
    acknowledge: Option<EventCursor>,
) -> ReadEventsRequest {
    ReadEventsRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        authority: context.target.authority.clone(),
        target: Some(context.target.clone()),
        participant: context.participant.clone(),
        delivery_capability: context.delivery_capability.clone(),
        endpoint_fence: Some(context.endpoint_fence.clone()),
        after,
        acknowledgement: acknowledge.map(|through| EventAcknowledgement {
            through,
            idempotency_key: format!("ack-{}", through.get()),
            acknowledgement_capability: context.acknowledgement_capability.clone(),
        }),
        limit: 50,
        selection: None,
    }
}

fn wake(
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    transition: DeliveryWakeTransition,
    at_ms: i64,
) -> TransitionDeliveryWakeRequest {
    TransitionDeliveryWakeRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        authority: context.target.authority.clone(),
        receipt_id: delivery.receipt_id.clone(),
        endpoint_fence: context.endpoint_fence.clone(),
        wake_capability: context.wake_capability.clone(),
        transition,
        transitioned_at_ms: at_ms,
    }
}

fn worker_delivery(
    context: &DispatchContextReceipt,
    deliveries: &[DeliveryReceipt],
) -> DeliveryReceipt {
    deliveries
        .iter()
        .find(|delivery| delivery.participant == context.participant)
        .unwrap()
        .clone()
}

/// Requests and claims the delivery's wake, then holds it as a busy worker's
/// prompt would.
async fn hold_wake(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    at_ms: i64,
) {
    hold_for(
        store,
        context,
        delivery,
        at_ms,
        "workflow_prompt_provider_busy",
    )
    .await;
}

async fn hold_for(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    at_ms: i64,
    reason: &str,
) {
    let service = store.interaction_service();
    for (transition, offset) in [
        (DeliveryWakeTransition::Request, 0),
        (DeliveryWakeTransition::Claim, 1),
        (
            DeliveryWakeTransition::QueuedUntilNextTurn {
                reason_code: WakeReasonCode::new(reason).unwrap(),
            },
            2,
        ),
    ] {
        service
            .transition_delivery_wake(wake(context, delivery, transition, at_ms + offset))
            .await
            .unwrap();
    }
}

/// `SETTLED` Messages the worker was woken for, read and acknowledged.
/// Returns the cursor it acknowledged through.
async fn settle_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
) -> EventCursor {
    let service = store.interaction_service();
    for index in 0..SETTLED {
        let at_ms = 2_000 + i64::try_from(index).unwrap() * 10;
        let opened = service
            .open(message(
                context,
                Revision::INITIAL,
                &format!("message.settled-{index}"),
                sender("agent-lead"),
                at_ms,
            ))
            .await
            .unwrap();
        let delivery = worker_delivery(context, &opened.deliveries);
        for (transition, offset) in [
            (DeliveryWakeTransition::Request, 0),
            (DeliveryWakeTransition::Claim, 1),
            (
                DeliveryWakeTransition::Triggered {
                    effect_ref: WakeEffectRef::new(format!("wake-effect-settled-{index}")).unwrap(),
                },
                2,
            ),
        ] {
            service
                .transition_delivery_wake(wake(context, &delivery, transition, at_ms + offset))
                .await
                .unwrap();
        }
    }
    let mut after = EventCursor::BEGINNING;
    loop {
        let read = service
            .read_events(worker_read(context, after, None))
            .await
            .unwrap();
        if read.events.is_empty() {
            break;
        }
        after = read.next_cursor;
    }
    service
        .read_events(worker_read(context, after, Some(after)))
        .await
        .unwrap();
    after
}

/// What a busy worker's inbox holds after `settle_history`: the answer to its
/// own Decision and three Messages from two senders, all with held wakes.
/// Returns the Dispatch's revision after them.
async fn held_inbox(store: &SqliteDomainStore, context: &DispatchContextReceipt) -> Revision {
    let service = store.interaction_service();
    // The worker's own Decision, answered by the lead while the worker was
    // busy: a held answer in its inbox.
    let decision = service
        .open(OpenInteractionRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            idempotency_key: "open-decision".into(),
            write_capability: context.interaction_capability.clone(),
            expected_dispatch_revision: context.dispatch_revision,
            opened_at_ms: 3_000,
            interaction: InteractionDraft::Decision {
                common: InteractionDraftCommon {
                    id: InteractionId::new("decision.scope").unwrap(),
                    target: context.target.clone(),
                    author: context.participant.clone(),
                    audience: Audience {
                        grants: vec![context.coordinator_grant.clone()],
                    },
                    title: "Which scope?".into(),
                    description_markdown: "Pick one.".into(),
                },
                response: ResponseSpec::Text {
                    min_bytes: 1,
                    max_bytes: 64,
                },
                reply_capability: context.coordinator_reply_capability.clone(),
            },
            sender: None,
        })
        .await
        .unwrap();
    let answered = service
        .answer(AnswerDecisionRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            idempotency_key: "answer-decision".into(),
            interaction_id: decision.interaction.common().id.clone(),
            target: context.target.clone(),
            expected_revision: Revision::INITIAL,
            expected_dispatch_revision: Revision::new(2).unwrap(),
            answered_by: context.coordinator_grant.participant.clone(),
            reply_capability: context.coordinator_reply_capability.clone(),
            answer: DecisionAnswer::Text {
                value: "Local only.".into(),
            },
            answered_at_ms: 3_010,
            sender: sender("agent-lead"),
        })
        .await
        .unwrap();
    hold_wake(
        store,
        context,
        &worker_delivery(context, &answered.deliveries),
        3_020,
    )
    .await;
    // Opening the Decision and answering it each moved the Dispatch on.
    let answered = Revision::new(3).unwrap();

    // Messages whose wakes the busy worker held, from two senders.
    for (index, from) in ["agent-lead", "agent-lead", "agent-reviewer"]
        .iter()
        .enumerate()
    {
        let at_ms = 4_000 + i64::try_from(index).unwrap() * 10;
        let opened = service
            .open(message(
                context,
                answered,
                &format!("message.held-{index}"),
                sender(from),
                at_ms,
            ))
            .await
            .unwrap();
        hold_wake(
            store,
            context,
            &worker_delivery(context, &opened.deliveries),
            at_ms + 1,
        )
        .await;
    }
    answered
}

async fn whole_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
) -> agent_orchestration::ports::state::StoreState {
    let mut connection = store.pool.acquire().await.unwrap();
    load_state(&mut connection, &context.target.authority, Scope::Authority)
        .await
        .unwrap()
        .state
}

fn deliveries_json(state: &agent_orchestration::ports::state::StoreState) -> serde_json::Value {
    serde_json::to_value(&state.deliveries).unwrap()
}

/// Applies the wake to the whole history in memory and through the store,
/// which restores only the delivery's inbox, and checks both give the same
/// receipt and leave the same deliveries.
async fn wake_matching_whole_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: TransitionDeliveryWakeRequest,
) -> TransitionDeliveryWakeReceipt {
    let mut expected = whole_history(store, context).await;
    let expected_receipt = expected.transition_delivery_wake(request.clone()).unwrap();
    let receipt = store
        .interaction_service()
        .transition_delivery_wake(request)
        .await
        .unwrap();
    assert_eq!(receipt, expected_receipt);
    assert_eq!(
        deliveries_json(&whole_history(store, context).await),
        deliveries_json(&expected)
    );
    receipt
}

#[tokio::test]
async fn a_wake_restoring_its_inbox_matches_the_whole_history() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let context = prepare_orchestration_context(&store, "inbox-scope").await;
    let service = store.interaction_service();
    settle_history(&store, &context).await;

    let answered = held_inbox(&store, &context).await;

    let opened = service
        .open(message(
            &context,
            answered,
            "message.latest",
            sender("agent-lead"),
            5_000,
        ))
        .await
        .unwrap();
    let latest = worker_delivery(&context, &opened.deliveries);
    let requested = wake_matching_whole_history(
        &store,
        &context,
        wake(&context, &latest, DeliveryWakeTransition::Request, 5_001),
    )
    .await;
    assert!(requested.applied);
    let claimed = wake_matching_whole_history(
        &store,
        &context,
        wake(&context, &latest, DeliveryWakeTransition::Claim, 5_002),
    )
    .await;
    let backlog = claimed.backlog.unwrap();
    assert_eq!(
        (
            backlog.messages,
            backlog.held.iter().map(|held| held.messages).sum::<usize>()
        ),
        (4, 5),
        "the three held Messages and the latest, plus the held answer; nothing settled"
    );
    let digested = wake_matching_whole_history(
        &store,
        &context,
        wake(
            &context,
            &latest,
            DeliveryWakeTransition::TriggeredDigest {
                effect_ref: WakeEffectRef::new("wake-effect-digest").unwrap(),
                through: backlog.through,
            },
            5_003,
        ),
    )
    .await;
    assert_eq!(
        digested.delivery.wake.unwrap().state,
        DeliveryWakeState::Triggered
    );
    let covered = whole_history(&store, &context)
        .await
        .deliveries
        .iter()
        .filter(|delivery| {
            delivery.receipt.wake.as_ref().is_some_and(|wake| {
                wake.effect_ref.as_ref().map(WakeEffectRef::as_str) == Some("wake-effect-digest")
            })
        })
        .count();
    assert_eq!(covered, 4, "the digest covers the held Messages it counted");
}

#[tokio::test]
async fn a_wake_reads_nothing_outside_its_inbox() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let context = prepare_orchestration_context(&store, "inbox-reads").await;
    settle_history(&store, &context).await;
    let service = store.interaction_service();
    let opened = service
        .open(message(
            &context,
            Revision::INITIAL,
            "message.latest",
            sender("agent-lead"),
            5_000,
        ))
        .await
        .unwrap();
    let latest = worker_delivery(&context, &opened.deliveries);

    // Settled history that no longer decodes: an acknowledged delivery and an
    // idempotency entry.
    let mut fault = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    for statement in [
        "UPDATE workflow_interaction_deliveries SET delivery_json = '{' \
         WHERE receipt_id = (SELECT receipt_id FROM workflow_interaction_deliveries \
                             WHERE delivery_state = 'acknowledged' ORDER BY event_cursor LIMIT 1)",
        "UPDATE workflow_interaction_idempotency SET entry_json = '{' \
         WHERE operation_key = (SELECT operation_key FROM workflow_interaction_idempotency \
                                ORDER BY operation_key LIMIT 1)",
    ] {
        assert_eq!(
            sqlx::query(statement)
                .execute(&mut fault)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    let requested = service
        .transition_delivery_wake(wake(
            &context,
            &latest,
            DeliveryWakeTransition::Request,
            5_001,
        ))
        .await
        .unwrap();
    assert!(
        requested.applied,
        "the wake never reads the settled history"
    );
    assert!(
        load_state(
            &mut store.pool.acquire().await.unwrap(),
            &context.target.authority,
            Scope::Authority
        )
        .await
        .is_err(),
        "an operation that restores the whole history still reports it"
    );

    // What the wake reads must still decode.
    sqlx::query(
        "UPDATE workflow_interactions SET record_json = '{' WHERE interaction_id = 'message.latest'",
    )
    .execute(&mut fault)
    .await
    .unwrap();
    assert!(matches!(
        service
            .transition_delivery_wake(wake(
                &context,
                &latest,
                DeliveryWakeTransition::Claim,
                5_002
            ))
            .await,
        Err(ServiceError::StorageCorrupt { .. })
    ));
}

/// A store from before inbox wakes gains the delivery columns and the index
/// a wake finds its inbox by, even with a delivery whose JSON does not decode.
#[tokio::test]
async fn schema_sixty_one_gains_the_unacknowledged_delivery_index() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let context = prepare_orchestration_context(&store, "inbox-migration").await;
    let service = store.interaction_service();
    let mut opened = Vec::new();
    for (index, id) in ["message.kept", "message.undecodable"].iter().enumerate() {
        let at_ms = 2_000 + i64::try_from(index).unwrap();
        let receipt = service
            .open(message(&context, Revision::INITIAL, id, None, at_ms))
            .await
            .unwrap();
        opened.push(worker_delivery(&context, &receipt.deliveries));
    }
    for statement in [
        "DROP INDEX workflow_interaction_deliveries_unacknowledged",
        "ALTER TABLE workflow_interaction_deliveries DROP COLUMN participant",
        "ALTER TABLE workflow_interaction_deliveries DROP COLUMN delivery_state",
        "UPDATE workflow_interaction_deliveries SET delivery_json = '{' \
         WHERE event_cursor = (SELECT MAX(event_cursor) FROM workflow_interaction_deliveries)",
        "UPDATE store_metadata SET schema_version = 61",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let columns: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT participant, delivery_state FROM workflow_interaction_deliveries ORDER BY event_cursor",
    )
    .fetch_all(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(
        columns,
        vec![
            (Some(context.participant.to_string()), Some("queued".into())),
            (None, None),
        ],
        "each delivery's recipient and state, and none for JSON that does not decode"
    );
    let requested = migrated
        .interaction_service()
        .transition_delivery_wake(wake(
            &context,
            &opened[0],
            DeliveryWakeTransition::Request,
            3_000,
        ))
        .await
        .unwrap();
    assert!(
        requested.applied,
        "the wake finds its inbox by the new index"
    );
    migrated.close().await;
}

/// The authority's first Dispatch, its worker bound to `session()`.
async fn first_dispatch(
    store: &SqliteDomainStore,
    suffix: &str,
) -> (dure_app::DelegateOnceReceiptV1, DispatchContextReceipt) {
    seed_orchestration_coordinator(store).await;
    let created = store.create_delegate_once(&request()).await.unwrap();
    let bound = store
        .bind_delegate_once_session(&binding(&created))
        .await
        .unwrap();
    let active = record_prompt_written(store, &bound).await;
    let context = bind_orchestration_context(store, &active, suffix, 1_600).await;
    (active, context)
}

/// A second Dispatch in the same authority, its worker bound to the same
/// Session once `first` completed, with its own participant and
/// capabilities.
async fn successor_dispatch(
    store: &SqliteDomainStore,
    first: &DispatchContextReceipt,
    suffix: &str,
) -> DispatchContextReceipt {
    let mut successor_request = request();
    successor_request.idempotency_key = "delegate-once-2".into();
    successor_request.created_at_ms = 5_000;
    let created = store
        .create_delegate_once(&successor_request)
        .await
        .unwrap();
    let mut successor_binding = binding(&created);
    successor_binding.effective_launch_idempotency_key = "workflow:effective-2".into();
    successor_binding.bound_at_ms = 5_100;
    let bound = store
        .bind_delegate_once_session(&successor_binding)
        .await
        .unwrap();
    let active = record_prompt_written_at(store, &bound, 5_110, 5_120).await;
    let context = bind_orchestration_context(store, &active, suffix, 5_200).await;
    assert_eq!(context.target.authority, first.target.authority);
    assert_ne!(context.participant, first.participant);
    context
}

/// A held wake is listed for retry once, with the Session of its own
/// Dispatch, while its authority holds other Dispatches too.
#[tokio::test]
async fn a_queued_wake_is_listed_once_with_its_own_dispatch() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let (first, first_context) = first_dispatch(&store, "first").await;
    let opened = store
        .interaction_service()
        .open(message(
            &first_context,
            Revision::INITIAL,
            "message.held",
            sender("agent-lead"),
            1_650,
        ))
        .await
        .unwrap();
    let held = worker_delivery(&first_context, &opened.deliveries);
    hold_wake(&store, &first_context, &held, 1_651).await;
    complete_orchestration_context(&store, &first_context, "first", 1_700).await;
    successor_dispatch(&store, &first_context, "successor").await;

    let queued = store
        .queued_orchestration_wakes(&["workflow_prompt_provider_busy"], i64::MAX, 0, 16)
        .await
        .unwrap();
    assert_eq!(
        queued
            .iter()
            .map(|queued| (queued.delivery.receipt_id.clone(), queued.session.clone()))
            .collect::<Vec<_>>(),
        vec![(held.receipt_id, first.session.unwrap())],
        "once, with the Session of the Dispatch it was sent on"
    );
}

#[tokio::test]
async fn old_work_receipts_leave_room_for_a_fresh_wake_in_a_bounded_read() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let context = prepare_orchestration_context(&store, "wake-window").await;
    let rebound = crate::WORK_REBOUND_WAKE_REASON;
    let busy = "workflow_prompt_provider_busy";
    let day = 24 * 60 * 60_000;
    for (id, at, reason) in [
        ("old-first", 2_000, rebound),
        ("old-second", 3_000, rebound),
        ("fresh", day + 4_000, busy),
    ] {
        let opened = store
            .interaction_service()
            .open(message(&context, Revision::INITIAL, id, None, at))
            .await
            .unwrap();
        let delivery = worker_delivery(&context, &opened.deliveries);
        hold_for(&store, &context, &delivery, at + 1, reason).await;
    }
    let queued = store
        .queued_orchestration_wakes(&[rebound, busy], day + 5_000, 5_000, 2)
        .await
        .unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].interaction_id.as_deref(), Some("fresh"));
    assert_eq!(queued[1].interaction_id.as_deref(), Some("old-first"));
}

/// The fingerprint the service records an acknowledgement under.
fn acknowledgement_fingerprint(request: &ReadEventsRequest) -> Option<String> {
    use sha2::{Digest, Sha256};
    request
        .acknowledgement
        .as_ref()
        .map(|_| format!("{:x}", Sha256::digest(serde_json::to_vec(request).unwrap())))
}

/// Each delivery's receipt. The times a read records come from the clock.
fn receipts(state: &agent_orchestration::ports::state::StoreState) -> Vec<DeliveryReceipt> {
    state
        .deliveries
        .iter()
        .map(|delivery| delivery.receipt.clone())
        .collect()
}

/// Applies the read to the whole history in memory and through the store,
/// which restores only the reader's rows, and checks both give the same
/// outcome and leave the same deliveries.
async fn read_matching_whole_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: ReadEventsRequest,
) -> Result<agent_orchestration::contract::ReadEventsReceipt, ServiceError> {
    let mut expected = whole_history(store, context).await;
    let fingerprint = acknowledgement_fingerprint(&request);
    let expected_outcome = expected
        .read_events(request.clone(), fingerprint)
        .map(|(receipt, _)| receipt)
        .map_err(ServiceError::from);
    let outcome = store.interaction_service().read_events(request).await;
    assert_eq!(outcome, expected_outcome);
    if outcome.is_ok() {
        assert_eq!(
            receipts(&whole_history(store, context).await),
            receipts(&expected)
        );
    }
    outcome
}

/// Applies the inspection to the whole history in memory and through the
/// store, which restores only the reader's rows, and checks both return the
/// same.
async fn inspection_matching_whole_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    request: ReadEventsRequest,
) {
    let inspection = InspectEventsRequest::try_from(request).unwrap();
    let expected = whole_history(store, context)
        .await
        .inspect_events(&inspection)
        .map_err(ServiceError::from);
    assert_eq!(
        store.interaction_service().inspect_events(inspection).await,
        expected
    );
}

/// Applies the reads as one batch to the whole history in memory and through
/// the store, which restores only the readers' rows, and checks both give
/// the same outcomes and leave the same deliveries.
async fn batch_matching_whole_history(
    store: &SqliteDomainStore,
    context: &DispatchContextReceipt,
    requests: Vec<ReadEventsRequest>,
) {
    let mut whole = whole_history(store, context).await;
    let expected = whole
        .read_events_batch(
            &context.target.authority,
            requests
                .iter()
                .map(|request| ReadEventsStoreRequest {
                    request: request.clone(),
                    acknowledgement_fingerprint: acknowledgement_fingerprint(request),
                })
                .collect(),
        )
        .unwrap()
        .0
        .into_iter()
        .map(|outcome| match outcome {
            Ok(receipt) => ReadEventsBatchItemOutcome::Read(receipt),
            Err(error) => ReadEventsBatchItemOutcome::Failed(error.into()),
        })
        .collect::<Vec<_>>();
    let batch = store
        .interaction_service()
        .read_events_batch(ReadEventsBatchRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            authority: context.target.authority.clone(),
            requests: requests
                .into_iter()
                .enumerate()
                .map(|(index, request)| ReadEventsBatchItemRequest {
                    correlation_id: format!("read-{index}"),
                    request,
                })
                .collect(),
        })
        .await
        .unwrap();
    assert_eq!(
        batch
            .results
            .into_iter()
            .map(|result| result.outcome)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        receipts(&whole_history(store, context).await),
        receipts(&whole)
    );
}

/// A Message from the worker to its coordinator.
fn worker_update(
    context: &DispatchContextReceipt,
    revision: Revision,
    id: &str,
    at_ms: i64,
) -> OpenInteractionRequest {
    OpenInteractionRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        idempotency_key: format!("open-{id}"),
        write_capability: context.interaction_capability.clone(),
        expected_dispatch_revision: revision,
        opened_at_ms: at_ms,
        interaction: InteractionDraft::Message {
            common: InteractionDraftCommon {
                id: InteractionId::new(id).unwrap(),
                target: context.target.clone(),
                author: context.participant.clone(),
                audience: Audience {
                    grants: vec![context.coordinator_grant.clone()],
                },
                title: format!("Update {id}"),
                description_markdown: format!("Body of {id}."),
            },
            purpose: MessagePurpose::Update,
        },
        sender: None,
    }
}

fn selected(
    mut request: ReadEventsRequest,
    order: EventOrder,
    sender: Option<SenderSelector>,
    limit: usize,
) -> ReadEventsRequest {
    request.selection = Some(EventSelection { order, sender });
    request.limit = limit;
    request
}

#[tokio::test]
async fn reads_restoring_the_readers_rows_match_the_whole_history() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let context = prepare_orchestration_context(&store, "read-scope").await;
    let service = store.interaction_service();
    let settled = settle_history(&store, &context).await;
    let answered = held_inbox(&store, &context).await;
    service
        .open(worker_update(&context, answered, "message.update", 4_500))
        .await
        .unwrap();
    let latest = EventCursor::new(whole_history(&store, &context).await.next_cursor - 1);

    let empty = read_matching_whole_history(&store, &context, worker_read(&context, latest, None))
        .await
        .unwrap();
    assert!(empty.events.is_empty(), "an empty poll");
    let newest = read_matching_whole_history(
        &store,
        &context,
        selected(
            worker_read(&context, settled, None),
            EventOrder::NewestFirst,
            None,
            2,
        ),
    )
    .await
    .unwrap();
    assert_eq!(newest.events.len(), 2);
    let reviewer = read_matching_whole_history(
        &store,
        &context,
        selected(
            worker_read(&context, settled, None),
            EventOrder::OldestFirst,
            Some(SenderSelector::Agent(
                SenderAgentRef::new("agent-reviewer").unwrap(),
            )),
            10,
        ),
    )
    .await
    .unwrap();
    assert_eq!(reviewer.events.len(), 1, "one Message from the reviewer");

    let inbox = read_matching_whole_history(&store, &context, worker_read(&context, settled, None))
        .await
        .unwrap();
    assert_eq!(
        inbox.events.len(),
        4,
        "the held answer and the three held Messages"
    );
    let through = inbox.next_cursor;
    let acknowledgement = worker_read(&context, through, Some(through));
    read_matching_whole_history(&store, &context, acknowledgement.clone())
        .await
        .unwrap();
    let replayed = read_matching_whole_history(&store, &context, acknowledgement)
        .await
        .unwrap();
    assert!(replayed.acknowledgement.unwrap().idempotent);

    let unread = service
        .open(message(&context, answered, "message.unread", None, 6_000))
        .await
        .unwrap()
        .events[0]
        .cursor;
    assert!(matches!(
        read_matching_whole_history(
            &store,
            &context,
            worker_read(&context, unread, Some(unread))
        )
        .await,
        Err(ServiceError::StateConflict { .. })
    ));
    let mut stale = worker_read(&context, latest, None);
    stale.endpoint_fence.as_mut().unwrap().generation = Generation::new(2).unwrap();
    assert!(
        read_matching_whole_history(&store, &context, stale)
            .await
            .is_err()
    );

    let coordinator = read_matching_whole_history(
        &store,
        &context,
        coordinator_event_read(&context, EventCursor::BEGINNING),
    )
    .await
    .unwrap();
    assert!(!coordinator.events.is_empty());
    let mut across = coordinator_event_read(&context, EventCursor::BEGINNING);
    across.target = None;
    read_matching_whole_history(&store, &context, across)
        .await
        .unwrap();

    batch_matching_whole_history(
        &store,
        &context,
        vec![
            worker_read(&context, settled, None),
            coordinator_event_read(&context, EventCursor::BEGINNING),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_read_reads_nothing_outside_the_readers_rows() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let context = prepare_orchestration_context(&store, "read-rows").await;
    let settled = settle_history(&store, &context).await;
    let service = store.interaction_service();
    let mut fault = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    let settled_delivery = |offset: i64| {
        format!(
            "(SELECT receipt_id FROM workflow_interaction_deliveries \
              WHERE delivery_state = 'acknowledged' AND participant = '{}' \
              ORDER BY event_cursor LIMIT 1 OFFSET {offset})",
            context.participant
        )
    };

    // Settled history that no longer decodes: an acknowledged delivery and an
    // idempotency entry.
    for statement in [
        format!(
            "UPDATE workflow_interaction_deliveries SET delivery_json = '{{' WHERE receipt_id = {}",
            settled_delivery(0)
        ),
        "UPDATE workflow_interaction_idempotency SET entry_json = '{' \
         WHERE operation_key = (SELECT operation_key FROM workflow_interaction_idempotency \
                                ORDER BY operation_key LIMIT 1)"
            .to_owned(),
    ] {
        assert_eq!(
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&mut fault)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    let poll = service
        .read_events(worker_read(&context, settled, None))
        .await
        .unwrap();
    assert!(
        poll.events.is_empty(),
        "an empty poll reads no settled history"
    );
    assert!(
        matches!(
            service
                .read_events(worker_read(&context, EventCursor::BEGINNING, None))
                .await,
            Err(ServiceError::StorageCorrupt { .. })
        ),
        "a read from the start restores the undecodable delivery and fails closed"
    );

    // A settled delivery addressed to another endpoint is one the capability
    // fence reads: the poll restores it and fails as the whole history does.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE workflow_interaction_deliveries \
         SET delivery_json = json_set(delivery_json, '$.receipt.endpoint.generation', 7) \
         WHERE receipt_id = {}",
        settled_delivery(1)
    )))
    .execute(&mut fault)
    .await
    .unwrap();
    assert_eq!(
        service
            .read_events(worker_read(&context, settled, None))
            .await,
        Err(ServiceError::StorageCorrupt {
            code: "delivery_endpoint_invalid"
        })
    );
}

/// Two Dispatches with their own workers and the coordinator they share,
/// with acknowledged, held and superseded deliveries: every Event read,
/// batch and inspection, from every reader, cursor and selection, gives
/// exactly what the whole history gives.
#[tokio::test]
async fn reads_across_dispatches_and_participants_match_the_whole_history() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let service = store.interaction_service();
    let (_, first) = first_dispatch(&store, "differential-first").await;
    settle_history(&store, &first).await;
    // A tracked status the lead replaced before the worker read it: the
    // older Message stays readable and its held wake is superseded.
    let status = Some(InteractionSender {
        agent: Some(SenderAgentRef::new("agent-lead").unwrap()),
        label: None,
        replace_key: Some("status".into()),
        remote: None,
        origin: None,
    });
    for (index, at_ms) in [(0, 3_000), (1, 3_100)] {
        let opened = service
            .open(message(
                &first,
                Revision::INITIAL,
                &format!("message.status-{index}"),
                status.clone(),
                at_ms,
            ))
            .await
            .unwrap();
        if index == 0 {
            hold_wake(
                &store,
                &first,
                &worker_delivery(&first, &opened.deliveries),
                at_ms + 1,
            )
            .await;
        }
    }
    service
        .open(worker_update(
            &first,
            Revision::INITIAL,
            "message.first-update",
            3_200,
        ))
        .await
        .unwrap();
    complete_orchestration_context(&store, &first, "differential-first", 3_300).await;

    let successor = successor_dispatch(&store, &first, "differential-successor").await;
    for (index, from) in ["agent-lead", "agent-reviewer", "agent-lead"]
        .iter()
        .enumerate()
    {
        let at_ms = 6_000 + i64::try_from(index).unwrap() * 10;
        service
            .open(message(
                &successor,
                Revision::INITIAL,
                &format!("message.successor-{index}"),
                sender(from),
                at_ms,
            ))
            .await
            .unwrap();
    }
    let read = service
        .read_events(worker_read(&successor, EventCursor::BEGINNING, None))
        .await
        .unwrap();
    let acknowledged = read.deliveries[0].event_cursor;
    service
        .read_events(worker_read(&successor, acknowledged, Some(acknowledged)))
        .await
        .unwrap();
    service
        .open(worker_update(
            &successor,
            Revision::INITIAL,
            "message.successor-update",
            6_100,
        ))
        .await
        .unwrap();

    let whole = whole_history(&store, &first).await;
    assert!(
        whole.deliveries.iter().any(|delivery| delivery
            .receipt
            .wake
            .as_ref()
            .is_some_and(|wake| wake.superseded())),
        "a superseded wake"
    );
    for participant in [&first.participant, &successor.participant] {
        assert!(
            whole.deliveries.iter().any(|delivery| {
                &delivery.receipt.participant == participant
                    && delivery.receipt.state == DeliveryState::Acknowledged
            }),
            "acknowledged deliveries to {participant}"
        );
    }
    let latest = whole.next_cursor - 1;
    let readers = |after: EventCursor| {
        let mut across = coordinator_event_read(&first, after);
        across.target = None;
        vec![
            worker_read(&first, after, None),
            worker_read(&successor, after, None),
            coordinator_event_read(&first, after),
            coordinator_event_read(&successor, after),
            across,
        ]
    };
    let selections: [Option<(EventOrder, Option<SenderSelector>, usize)>; 4] = [
        None,
        Some((EventOrder::NewestFirst, None, 3)),
        Some((
            EventOrder::OldestFirst,
            Some(SenderSelector::Agent(
                SenderAgentRef::new("agent-lead").unwrap(),
            )),
            50,
        )),
        Some((EventOrder::OldestFirst, Some(SenderSelector::Unknown), 50)),
    ];
    for after in [0, latest / 2, latest].map(EventCursor::new) {
        for selection in &selections {
            let requests: Vec<_> = readers(after)
                .into_iter()
                .map(|request| match selection {
                    None => request,
                    Some((order, sender, limit)) => {
                        selected(request, *order, sender.clone(), *limit)
                    }
                })
                .collect();
            for request in &requests {
                inspection_matching_whole_history(&store, &first, request.clone()).await;
                let _ = read_matching_whole_history(&store, &first, request.clone()).await;
            }
            batch_matching_whole_history(&store, &first, requests).await;
        }
    }
}

/// Schema 78 to 79: a Message's sender can be an agent on another backend,
/// as a link read it (#1799). A store from before opens at the current
/// version, and such a sender reads back as it was recorded, beside the
/// label that groups it.
#[tokio::test]
async fn schema_seventy_eight_opens_and_keeps_a_remote_sender() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 78")
        .execute(&store.pool)
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    let (_, context) = first_dispatch(&store, "remote-sender").await;
    let sender = InteractionSender::remote(RemoteSender {
        profile_id: "build-box".into(),
        agent_id: "agent-remote-1".into(),
        name: Some("claude-3".into()),
    });
    store
        .interaction_service()
        .open(message(
            &context,
            Revision::INITIAL,
            "message.client-link.remote-1",
            Some(sender.clone()),
            1_000,
        ))
        .await
        .unwrap();
    let (record,): (String,) =
        sqlx::query_as("SELECT record_json FROM workflow_interactions WHERE interaction_id = ?1")
            .bind("message.client-link.remote-1")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    let record: InteractionRecord = serde_json::from_str(&record).unwrap();
    assert_eq!(record.common().sender.as_ref(), Some(&sender));
    assert_eq!(
        SenderSelector::of(record.common().sender.as_ref()),
        SenderSelector::Label("an agent on build-box".into())
    );
}

/// A Message's sender can name where on this backend it came from, such as
/// a channel that mentioned the agent (#2651). A store from before opens at
/// the current version, and such a sender reads back as it was recorded,
/// beside the label that groups it.
#[tokio::test]
async fn schema_eighty_five_opens_and_keeps_a_channel_origin() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 85")
        .execute(&store.pool)
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    let (_, context) = first_dispatch(&store, "channel-origin").await;
    let sender = InteractionSender::from_origin(SenderOrigin::Channel(ChannelOrigin {
        organization: "org-0123456789abcdef0123456789abcdef".into(),
        conversation: "res-notes".into(),
        seq: 7,
        thread: 3,
        delivery: "dlv-7".into(),
        by_owner: true,
    }));
    store
        .interaction_service()
        .open(message(
            &context,
            Revision::INITIAL,
            "message.team-mention.dlv-7",
            Some(sender.clone()),
            1_000,
        ))
        .await
        .unwrap();
    let (record,): (String,) =
        sqlx::query_as("SELECT record_json FROM workflow_interactions WHERE interaction_id = ?1")
            .bind("message.team-mention.dlv-7")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    let record: InteractionRecord = serde_json::from_str(&record).unwrap();
    assert_eq!(record.common().sender.as_ref(), Some(&sender));
    assert_eq!(
        SenderSelector::of(record.common().sender.as_ref()),
        SenderSelector::Label("a channel mention".into())
    );
}

#[tokio::test]
async fn terminal_handover_keeps_earlier_wakes_ahead_and_later_ones_behind_after_reopening() {
    let root = tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let (first, context) = first_dispatch(&store, "first").await;
    let opened = store
        .interaction_service()
        .open(message(
            &context,
            Revision::INITIAL,
            "message.earlier",
            sender("agent-lead"),
            1650,
        ))
        .await
        .unwrap();
    let held = worker_delivery(&context, &opened.deliveries);
    hold_wake(&store, &context, &held, 1651).await;
    let session = first.session.unwrap().session_id;
    let id = dure_app::AgentIdV1::new("child").unwrap();
    let job = crate::ContextAction {
        asked_at_ms: 100,
        progress_at_ms: 100,
        attempts: 0,
        waiting: false,
        agent: id.clone(),
        revision: 1,
        conversation: "old".into(),
        chat: None,
        terminal: Some(session.clone()),
        key: "handover-one".into(),
        compact: false,
        earlier: Default::default(),
        messages: Default::default(),
        step: crate::ContextStep::Waiting,
    };
    store.keep_context_action(&job, None).await.unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let earlier = store.context_action(&id).await.unwrap().unwrap().earlier;
    assert!(
        store
            .context_has_earlier(&session, &earlier, &["workflow_prompt_provider_busy"], 0)
            .await
            .unwrap()
    );
    assert!(
        !store
            .context_holds_terminal(&session, Some(held.receipt_id.as_str()))
            .await
            .unwrap()
    );
    assert!(
        store
            .context_holds_terminal(&session, Some("later"))
            .await
            .unwrap()
    );
    assert!(
        !store
            .context_has_earlier(&session, &earlier, &["workflow_prompt_provider_busy"], 1651)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE workflow_interaction_deliveries SET delivery_json=json_set(delivery_json,'$.receipt.wake.reasonCode','never_retry') WHERE receipt_id=?1")
        .bind(held.receipt_id.as_str()).execute(&store.pool).await.unwrap();
    assert!(
        !store
            .context_has_earlier(&session, &earlier, &["workflow_prompt_provider_busy"], 0)
            .await
            .unwrap()
    );
    // A write with an unknown outcome stays claimed and will never be retried.
    sqlx::query("UPDATE workflow_interaction_deliveries SET delivery_json=json_set(delivery_json,'$.receipt.wake.state','claimed') WHERE receipt_id=?1")
        .bind(held.receipt_id.as_str()).execute(&store.pool).await.unwrap();
    assert!(
        !store
            .context_has_earlier(&session, &earlier, &["workflow_prompt_provider_busy"], 0)
            .await
            .unwrap()
    );
    store.finish_context_action(&id).await.unwrap();
    assert!(
        !store
            .context_holds_terminal(&session, Some("later"))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_scheduled_terminal_counts_acknowledged_messages_but_not_enrollment() {
    let root = tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let (_, context) = first_dispatch(&store, "scheduled").await;
    assert!(!store.terminal_has_inbox_input(&session()).await.unwrap());
    settle_history(&store, &context).await;
    assert!(store.terminal_has_inbox_input(&session()).await.unwrap());
    let mut other = session();
    other.terminal_epoch = "another".into();
    assert!(!store.terminal_has_inbox_input(&other).await.unwrap());
}
