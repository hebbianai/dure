//! Queued person input joins a running turn that can now take it.
//! The existing queue claim and steer journal are one write.

use dure_app::{
    AgentClientMessageIdV1, AgentInputOriginV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1, AgentQueuedTurnRecordV1,
    AgentQueuedTurnStateV1, AgentStartTurnIntentV1, AgentTurnEffectReceiptV1, AgentTurnIdV1,
    DomainStoreErrorV1,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::agent_queue::{receipt_on, record_state_on};
use crate::agent_timeline::{
    active_turn_for_session, record_steer_intent_on, validate_current_runtime,
};
use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) async fn prepare(
    pool: &SqlitePool,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    at_ms: i64,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
    let binding = validate_current_runtime(&mut tx, session, runtime).await?;
    let Some(active) = active_turn_for_session(&mut tx, &binding).await? else {
        return Ok(None);
    };
    // Own-turn messages keep their policy. A refused steer's second ID
    // waits for a new turn instead of retrying the same provider endlessly.
    let source: Option<String> = sqlx::query_scalar(
        "SELECT queued.record_json FROM agent_queued_turns AS queued \
         JOIN agent_person_inputs AS person USING (interaction_session_id, client_message_id) \
         WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
           AND NOT EXISTS (SELECT 1 FROM agent_turn_effects AS failed \
             WHERE failed.interaction_session_id = queued.interaction_session_id \
               AND failed.state = 'failed' \
               AND failed.client_message_id || '-queued' = queued.client_message_id) \
         ORDER BY queued.queued_sequence LIMIT 1",
    )
    .bind(session.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
    let Some(source) = source else {
        return Ok(None);
    };
    let queued: AgentQueuedTurnRecordV1 =
        serde_json::from_str(&source).map_err(|error| serialization("queued steer", error))?;
    let intent = AgentStartTurnIntentV1 {
        runtime: runtime.clone(),
        turn_id: active.turn_id,
        requested_at_ms: at_ms,
        ..queued.intent.clone()
    };
    // A refused provider must be able to return these words to the queue.
    if requeued(&intent).is_err() {
        return Ok(None);
    }
    record_state_on(
        &mut tx,
        &binding,
        &queued.intent,
        AgentQueuedTurnStateV1::Dispatched,
        at_ms,
    )
    .await?;
    let prepared = record_steer_intent_on(&mut tx, &intent, None).await?;
    tx.commit()
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
    Ok(Some(prepared))
}

fn requeued(intent: &AgentStartTurnIntentV1) -> Result<AgentStartTurnIntentV1, DomainStoreErrorV1> {
    let id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        intent.client_message_id.as_str(),
    ))
    .map_err(|error| corrupt_identifier("requeued client_message_id", error))?;
    Ok(AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(id.as_str())
            .map_err(|error| corrupt_identifier("requeued turn_id", error))?,
        client_message_id: id,
        ..intent.clone()
    })
}

/// Finishes a refused drain in the effect-completion transaction. A crash
/// cannot leave the person's input dispatched but with nowhere to retry it.
pub(crate) async fn requeue_refused_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Some(queued) = receipt_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    else {
        return Ok(());
    };
    if queued.state != AgentQueuedTurnStateV1::Dispatched {
        return Ok(());
    }
    // A caller may choose the same turn ID as the active turn. Its start
    // row, rather than an ID comparison, says whether this was a new turn.
    let started: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
           AND json_extract(body_json, '$.type') = 'lifecycle' \
           AND json_extract(body_json, '$.state') = 'turn_started')",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("requeue_refused_steer", error))?;
    if started {
        return Ok(());
    }
    let queued = AgentStartTurnIntentV1 {
        requested_at_ms: at_ms,
        ..requeued(intent)?
    };
    record_state_on(
        connection,
        binding,
        &queued,
        AgentQueuedTurnStateV1::Queued,
        at_ms,
    )
    .await?;
    crate::agent_person_inputs::record_on(connection, &queued, Some(AgentInputOriginV1::Person))
        .await
}
