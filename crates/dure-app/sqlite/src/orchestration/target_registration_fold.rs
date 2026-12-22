//! The Dispatch a moved session registered for itself before its move
//! committed (#3243).
//!
//! A native session moved to a new Host enrolls its own durable inbox as
//! soon as its provider starts, and that can come before the move commits.
//! The commit then finds the target already holding an active Dispatch while
//! the stopped source still holds the Agent's, and a rebind refuses two
//! active Dispatches on one Session. When the target's Dispatch is its own
//! registration and holds nothing yet, the commit parks it on the stopped
//! source generation and moves the Agent's Dispatch onto the target, in the
//! commit's one transaction. An empty `starting` Dispatch on a stopped
//! Session is what every ended Agent's inbox already looks like. Anything
//! else is refused as before.

use super::*;

/// Folds the target's own registration into a committing move, when the
/// move allows it and the registration holds nothing. Returns whether it
/// did: afterwards the target holds `source`, the Agent's Dispatch, and the
/// stopped source generation holds `target`, the parked registration.
pub(super) async fn fold(
    connection: &mut SqliteConnection,
    request: &OrchestrationDispatchSessionRebindMutationV1,
    source: &DispatchSessionMatch,
    target: &DispatchSessionMatch,
) -> Result<bool, DomainStoreErrorV1> {
    if !request.folds_target_registration
        || !is_empty_target_registration(connection, request, target).await?
    {
        return Ok(false);
    }
    // Park the registration first, so the target never holds two active
    // Dispatches. Each move is fenced by the exact Session generation it
    // leaves and by the stored worker Session, and both run in the commit's
    // transaction: a failure in either leaves neither.
    move_dispatch_session(connection, &request.reversed(), target).await?;
    move_dispatch_session(connection, request, source).await?;
    Ok(true)
}

/// Drops from `source_active` the registration an earlier fold of this move
/// parked there, so running the rebind again finds the move done and changes
/// nothing.
pub(super) async fn forget_parked_registration(
    connection: &mut SqliteConnection,
    request: &OrchestrationDispatchSessionRebindMutationV1,
    source_active: &mut Vec<DispatchSessionMatch>,
) -> Result<(), DomainStoreErrorV1> {
    let mut kept = Vec::with_capacity(source_active.len());
    for matched in source_active.drain(..) {
        if !is_empty_target_registration(connection, request, &matched).await? {
            kept.push(matched);
        }
    }
    *source_active = kept;
    Ok(())
}

impl OrchestrationDispatchSessionRebindMutationV1 {
    /// The same move the other way: from the target generation back to the
    /// source.
    fn reversed(&self) -> Self {
        Self {
            operation_id: self.operation_id.clone(),
            source: self.target.clone(),
            target: self.source.clone(),
            expected_source_dispatch_authority: self.expected_target_dispatch_authority.clone(),
            expected_target_dispatch_authority: self.expected_source_dispatch_authority.clone(),
            target_launch_idempotency_key: None,
            rebound_at_ms: self.rebound_at_ms,
            folds_target_registration: false,
        }
    }
}

/// Whether `candidate` is the durable inbox the move's target registered for
/// itself, holding nothing yet:
/// - the same Agent, enrolled by the target Session under the target's own
///   binding generation;
/// - never completed and never blocked on a Decision;
/// - no interaction, Message or Decision, and no Event but its own
///   `run_created`;
/// - no delivery except the two that `run_created` queues for every new
///   registration, one to its coordinator and one to its worker, and neither
///   of those acknowledged.
///
/// The binding generation is what shows the registration came from the
/// target this move started, never from before it. `run.create` registers
/// only under the exact Session's current binding and records that binding's
/// generation, and `target_started` recorded the binding at this generation
/// as the target this move started. A clock is no proof: the registration's
/// `createdAtMs` is its client's, so it is not compared.
///
/// Only a rebind that carries the committed target's authority asks.
async fn is_empty_target_registration(
    connection: &mut SqliteConnection,
    request: &OrchestrationDispatchSessionRebindMutationV1,
    candidate: &DispatchSessionMatch,
) -> Result<bool, DomainStoreErrorV1> {
    let Some(target_authority) = &request.expected_target_dispatch_authority else {
        return Ok(false);
    };
    if !candidate.is_current_session_reporting() {
        return Ok(false);
    }
    let Some(row) = sqlx::query(
        r#"
        SELECT
            dispatch.state AS dispatch_state,
            dispatch.completion_result,
            dispatch.runtime_kind_id,
            run.coordinator_agent_id,
            run.coordinator_session_id,
            run.coordinator_binding_generation,
            authority.blocked_by,
            (
                SELECT COUNT(*)
                FROM workflow_interactions AS interaction
                WHERE interaction.authority_key = authority.authority_key
                  AND interaction.dispatch_id = dispatch.dispatch_id
            ) AS interactions,
            (
                SELECT COUNT(*)
                FROM workflow_interaction_events AS event
                WHERE event.authority_key = authority.authority_key
                  AND json_extract(event.event_json, '$.target.dispatchId') = dispatch.dispatch_id
                  AND json_extract(event.event_json, '$.kind.kind') IS NOT 'run_created'
            ) AS other_events,
            (
                SELECT COUNT(*)
                FROM workflow_interaction_deliveries AS delivery
                JOIN workflow_interaction_events AS event
                  ON event.authority_key = delivery.authority_key
                 AND event.cursor = delivery.event_cursor
                WHERE delivery.authority_key = authority.authority_key
                  AND json_extract(event.event_json, '$.target.dispatchId') = dispatch.dispatch_id
                  AND (
                      json_extract(event.event_json, '$.kind.kind') IS NOT 'run_created'
                      OR COALESCE(
                          json_extract(delivery.delivery_json, '$.receipt.state'),
                          ''
                      ) NOT IN ('queued', 'observed')
                  )
            ) AS held_deliveries
        FROM workflow_dispatches AS dispatch
        JOIN workflow_tasks AS task ON task.task_id = dispatch.task_id
        JOIN workflow_runs AS run ON run.run_id = task.run_id
        JOIN workflow_interaction_authorities AS authority
          ON authority.dispatch_id = dispatch.dispatch_id
        WHERE dispatch.dispatch_id = ?1
          AND task.task_id = ?2
        "#,
    )
    .bind(candidate.target.dispatch_id.as_str())
    .bind(candidate.target.task_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_orchestration_target_registration", error))?
    else {
        return Ok(false);
    };
    let undecodable = |error: sqlx::Error| storage("corrupt_workflow_dispatch", error.to_string());
    let dispatch_state: String = row.try_get("dispatch_state").map_err(undecodable)?;
    let completion_result: Option<String> =
        row.try_get("completion_result").map_err(undecodable)?;
    let runtime_kind_id: String = row.try_get("runtime_kind_id").map_err(undecodable)?;
    let coordinator_agent_id: Option<String> =
        row.try_get("coordinator_agent_id").map_err(undecodable)?;
    let coordinator_session_id: Option<String> =
        row.try_get("coordinator_session_id").map_err(undecodable)?;
    let coordinator_binding_generation: Option<i64> = row
        .try_get("coordinator_binding_generation")
        .map_err(undecodable)?;
    let blocked_by: Option<String> = row.try_get("blocked_by").map_err(undecodable)?;
    let interactions: i64 = row.try_get("interactions").map_err(undecodable)?;
    let other_events: i64 = row.try_get("other_events").map_err(undecodable)?;
    let held_deliveries: i64 = row.try_get("held_deliveries").map_err(undecodable)?;
    Ok(
        coordinator_agent_id.as_deref() == Some(target_authority.agent_id.as_str())
            && coordinator_binding_generation == Some(target_authority.binding_generation)
            && coordinator_session_id.as_deref() == Some(request.target.session_id.as_str())
            && runtime_kind_id == target_authority.runtime_kind_id.as_str()
            && dispatch_state == "starting"
            && completion_result.is_none()
            && blocked_by.is_none()
            && interactions == 0
            && other_events == 0
            && held_deliveries == 0,
    )
}
