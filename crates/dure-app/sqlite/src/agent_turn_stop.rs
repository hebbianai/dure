//! A person's Stop of a running turn, as the timeline keeps it (#3633).
//!
//! The Stop is kept in its turn when it is asked
//! ([`dure_app::AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1`]), before its
//! provider is asked. Where the provider never ends the turn, the runtime's
//! replacement reads it and ends the turn as stopped, and until then nothing
//! joins the turn: input steered at it is refused and waits in the queue for
//! a turn of its own.

use dure_app::{
    AgentInteractionBindingV1, AgentInterruptTurnRequestV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTurnIdV1, DomainStoreErrorV1,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::agent_timeline::{
    active_turn_for_session, append_item_on, has_timeline_item, stable_item_id,
    validate_current_runtime,
};
use crate::error::map_sqlx;

/// The row that keeps the Stop asked of `turn`: one for a turn, however
/// often it is asked, so one lookup by its ID answers [`asked_on`].
fn item_id(
    binding: &AgentInteractionBindingV1,
    turn: &AgentTurnIdV1,
) -> Result<AgentTimelineItemIdV1, DomainStoreErrorV1> {
    stable_item_id(
        "turn-stop-asked",
        &(
            binding.interaction_session_id.as_str(),
            binding.timeline_epoch.as_str(),
            turn.as_str(),
        ),
    )
}

/// Keeps the Stop `request` asks of the turn it names, while that turn runs
/// on the request's runtime. False when the turn no longer runs, or its Stop
/// was kept before.
pub(crate) async fn record(
    pool: &SqlitePool,
    request: &AgentInterruptTurnRequestV1,
) -> Result<bool, DomainStoreErrorV1> {
    request.validate()?;
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("record_agent_turn_stop_asked", error))?;
    let binding =
        validate_current_runtime(&mut tx, &request.interaction_session_id, &request.runtime)
            .await?;
    let runs = active_turn_for_session(&mut tx, &binding)
        .await?
        .is_some_and(|active| {
            active.turn_id == request.turn_id
                && active.client_message_id == request.client_message_id
        });
    if !runs || asked_on(&mut tx, &binding, &request.turn_id).await? {
        return Ok(false);
    }
    let item = AgentTimelineItemDraftV1 {
        item_id: item_id(&binding, &request.turn_id)?,
        turn_id: Some(request.turn_id.clone()),
        client_message_id: Some(request.client_message_id.clone()),
        provider_message_id: None,
        body: dure_app::turn_stop_asked_evidence(),
        created_at_ms: request.requested_at_ms,
    };
    append_item_on(&mut tx, &binding, &item).await?;
    tx.commit()
        .await
        .map_err(|error| map_sqlx("record_agent_turn_stop_asked", error))?;
    Ok(true)
}

/// Whether the person asked the turn `turn` to stop.
pub(crate) async fn asked_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    turn: &AgentTurnIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    has_timeline_item(connection, binding, &item_id(binding, turn)?).await
}

/// Refuses input steered at `turn` once the person asked it to stop: what
/// comes after their Stop is for a turn of its own, and waits in the queue.
pub(crate) async fn refuse_steer_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    turn: &AgentTurnIdV1,
) -> Result<(), DomainStoreErrorV1> {
    if asked_on(connection, binding, turn).await? {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_turn",
            id: turn.to_string(),
            reason: "the active turn was asked to stop".into(),
        });
    }
    Ok(())
}
