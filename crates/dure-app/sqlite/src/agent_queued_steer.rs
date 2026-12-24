//! Queued input joins a running turn that can now take it.
//! The existing queue claim and steer journal are one write.

use dure_app::{
    AgentClientMessageIdV1, AgentInputOriginV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1, AgentQueuedTurnRecordV1,
    AgentQueuedTurnStateV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTurnEffectReceiptV1, AgentTurnIdV1, DomainStoreErrorV1,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::agent_queue::{receipt_on, record_state_on};
use crate::agent_timeline::{
    active_turn_for_session, record_steer_intent_on, validate_current_runtime,
};
use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) const NEXT_INPUT: &str = "SELECT queued.record_json FROM agent_queued_turns AS queued \
    WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
      AND NOT EXISTS (SELECT 1 FROM agent_turn_effects AS failed \
        WHERE failed.interaction_session_id = queued.interaction_session_id \
          AND failed.client_message_id = substr(queued.client_message_id, 1, length(queued.client_message_id) - 7) \
          AND substr(queued.client_message_id, -7) = '-queued' AND failed.state = 'failed') \
    ORDER BY queued.queued_sequence LIMIT 1";

/// When the active turn already carries a person input, only queued person
/// inputs may steer into it; queued non-person background inputs wait for
/// the next turn.
pub(crate) const NEXT_PERSON_INPUT: &str = "SELECT queued.record_json FROM agent_queued_turns AS queued \
    WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
      AND EXISTS (SELECT 1 FROM agent_person_inputs AS person \
        WHERE person.interaction_session_id = queued.interaction_session_id \
          AND person.client_message_id = queued.client_message_id) \
      AND NOT EXISTS (SELECT 1 FROM agent_turn_effects AS failed \
        WHERE failed.interaction_session_id = queued.interaction_session_id \
          AND failed.client_message_id = substr(queued.client_message_id, 1, length(queued.client_message_id) - 7) \
          AND substr(queued.client_message_id, -7) = '-queued' AND failed.state = 'failed') \
    ORDER BY queued.queued_sequence LIMIT 1";

pub(crate) async fn next_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    person_only: bool,
) -> Result<Option<String>, DomainStoreErrorV1> {
    sqlx::query_scalar(if person_only {
        NEXT_PERSON_INPUT
    } else {
        NEXT_INPUT
    })
    .bind(session.as_str())
    .fetch_optional(connection)
    .await
    .map_err(|error| map_sqlx("prepare_queued_steer", error))
}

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
    let person_turn =
        crate::agent_person_inputs::turn_has_person_input_on(&mut tx, session, &active.turn_id)
            .await?;
    // A refused steer's second ID waits for a new turn instead of retrying
    // the same provider endlessly. Each claim takes at most one input.
    let source = next_on(&mut tx, session, person_turn).await?;
    let Some(source) = source else {
        return Ok(None);
    };
    let queued: AgentQueuedTurnRecordV1 =
        serde_json::from_str(&source).map_err(|error| serialization("queued steer", error))?;
    let mut intent = AgentStartTurnIntentV1 {
        runtime: runtime.clone(),
        turn_id: active.turn_id,
        requested_at_ms: at_ms,
        ..queued.intent.clone()
    };
    // A refused provider must be able to return these words to the queue.
    if requeued(&intent).is_err() {
        return Ok(None);
    }
    let taken =
        crate::child_result_notices::take_notice_on(&mut tx, session, &intent.client_message_id)
            .await?;
    let notice = match taken {
        Some((notice, text)) => {
            intent.input = text;
            Some(notice)
        }
        None => {
            crate::remote_message_notices::notice_on(&mut tx, session, &intent.client_message_id)
                .await?
                .filter(|notice| notice.kind != dure_app::AgentNoticeKindV1::Unknown)
        }
    };
    record_state_on(
        &mut tx,
        &binding,
        &queued.intent,
        AgentQueuedTurnStateV1::Dispatched,
        at_ms,
    )
    .await?;
    let prepared = record_steer_intent_on(&mut tx, &intent, notice.as_ref()).await?;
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
/// cannot leave input dispatched but with nowhere to retry it.
pub(crate) async fn requeue_refused_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    effect: &AgentTurnEffectReceiptV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let intent = &effect.intent;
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
    if receipt_on(
        connection,
        &queued.interaction_session_id,
        &queued.client_message_id,
    )
    .await?
    .is_some()
    {
        return Ok(());
    }
    record_state_on(
        connection,
        binding,
        &queued,
        AgentQueuedTurnStateV1::Queued,
        at_ms,
    )
    .await?;
    let person: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_origin", error))?;
    crate::agent_person_inputs::record_on(
        connection,
        &queued,
        person.then_some(AgentInputOriginV1::Person),
    )
    .await?;
    let body: String = sqlx::query_scalar(
        "SELECT body_json FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence = ?3",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(effect.timeline_cursor.epoch.as_str())
    .bind(effect.timeline_cursor.sequence)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_refused_steer_notice", error))?;
    let body: AgentTimelineItemBodyV1 = serde_json::from_str(&body)
        .map_err(|error| serialization("refused steer notice", error))?;
    if matches!(&body, AgentTimelineItemBodyV1::Notice { notice, .. }
        if notice.kind == dure_app::AgentNoticeKindV1::ChildResults)
    {
        crate::child_result_refused::requeue_on(
            connection,
            &queued.interaction_session_id,
            &intent.client_message_id,
            &queued.client_message_id,
            at_ms,
        )
        .await?;
    }
    if let AgentTimelineItemBodyV1::Notice { notice, .. } = body
        && matches!(
            notice.kind,
            dure_app::AgentNoticeKindV1::RemoteMessage | dure_app::AgentNoticeKindV1::AccountMove
        )
    {
        crate::remote_message_notices::put_on(
            connection,
            &queued.interaction_session_id,
            &queued.client_message_id,
            &notice,
        )
        .await?;
    }
    Ok(())
}
