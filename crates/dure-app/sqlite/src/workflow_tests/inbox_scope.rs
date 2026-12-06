//! A delivery's wake restores only the delivery's inbox: it gives the same
//! outcome as the whole history and reads nothing outside the inbox.
use agent_orchestration::contract::{
    AnswerDecisionRequest, DeliveryReceipt, DeliveryWakeState, DeliveryWakeTransition,
    EventAcknowledgement, InteractionDraft, InteractionDraftCommon, OpenInteractionRequest,
    ServiceError, TransitionDeliveryWakeReceipt, TransitionDeliveryWakeRequest,
};
use agent_orchestration::domain::{
    DecisionAnswer, InteractionSender, MessagePurpose, ResponseSpec, SenderAgentRef, WakeEffectRef,
    WakeReasonCode,
};

use super::*;
use crate::orchestration::load_state;
use crate::orchestration::scope::Scope;

/// Messages the worker read and acknowledged before the inbox under test.
const SETTLED: usize = 12;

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
    let service = store.interaction_service();
    for (transition, offset) in [
        (DeliveryWakeTransition::Request, 0),
        (DeliveryWakeTransition::Claim, 1),
        (
            DeliveryWakeTransition::QueuedUntilNextTurn {
                reason_code: WakeReasonCode::new("workflow_prompt_provider_busy").unwrap(),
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
async fn settle_history(store: &SqliteDomainStore, context: &DispatchContextReceipt) {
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
        &store,
        &context,
        &worker_delivery(&context, &answered.deliveries),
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
                &context,
                answered,
                &format!("message.held-{index}"),
                sender(from),
                at_ms,
            ))
            .await
            .unwrap();
        hold_wake(
            &store,
            &context,
            &worker_delivery(&context, &opened.deliveries),
            at_ms + 1,
        )
        .await;
    }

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
        matches!(
            service
                .open(message(
                    &context,
                    Revision::INITIAL,
                    "message.after",
                    None,
                    5_100
                ))
                .await,
            Err(ServiceError::StorageCorrupt { .. })
        ),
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
