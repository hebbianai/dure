use dure_app::{
    AgentIdV1, AgentRuntimeCloseIntentV1, AgentRuntimeCloseRecordV1, AgentRuntimeCloseStateV1,
    AgentRuntimeRemovalPlanV1, AgentRuntimeRemovalRequesterV1, AgentRuntimeRemovalV1,
    DomainStoreErrorV1, OperationIdV1, SessionCheckoutOwnerV1,
};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::agent_runtime_checkout::{adopt_on, checkout_on};
use crate::agent_runtime_close::{
    EFFECTIVE_CLOSE, REMOVAL_OWNS_CLOSE, StopRequester, admit_on, effective_close_for_agent_on,
};
use crate::error::{identity_conflict, map_sqlx, serialization};
use crate::schema::{begin_immediate, finish_transaction};

/// Matches `agent_runtime_closes_completed_removal_idx`: a removal whose
/// cleanup finished, ignoring rows whose `removal_json` is not valid JSON.
macro_rules! completed_removal_predicate {
    ($column:literal) => {
        concat!(
            "CASE WHEN json_valid(",
            $column,
            ") THEN json_extract(",
            $column,
            ", '$.completedAtMs') END IS NOT NULL"
        )
    };
}
pub(crate) use completed_removal_predicate;

/// Indexes the Agents whose removal cleanup finished, so presence checks and
/// name lookups probe only completed removals instead of scanning every close
/// (#4890).
pub(crate) const CREATE_COMPLETED_REMOVAL_INDEX: &str = concat!(
    "CREATE INDEX IF NOT EXISTS agent_runtime_closes_completed_removal_idx ",
    "ON agent_runtime_closes (agent_id) WHERE ",
    completed_removal_predicate!("removal_json")
);

/// Whether the store knows the Agent `?1` and its removal has not finished: what
/// is kept of an Agent here takes nothing after that.
pub(crate) const PRESENT_AGENT: &str = concat!(
    "SELECT EXISTS (SELECT 1 FROM agents WHERE agent_id = ?1) ",
    "AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closed ",
    "INDEXED BY agent_runtime_closes_completed_removal_idx ",
    "WHERE closed.agent_id = ?1 AND ",
    completed_removal_predicate!("closed.removal_json"),
    ")"
);

impl crate::SqliteDomainStore {
    /// The runtime close and its resource finalization are admitted together.
    /// This also attaches removal to an already stopped, still-selected source;
    /// its original immutable stop intent and revision remain unchanged.
    /// A legacy Managed checkout is transferred and persisted as an Agent
    /// checkout here; both the original and retained plan replay identically.
    pub async fn admit_agent_runtime_removal(
        &self,
        intent: &AgentRuntimeCloseIntentV1,
        plan: &AgentRuntimeRemovalPlanV1,
    ) -> Result<AgentRuntimeCloseRecordV1, DomainStoreErrorV1> {
        self.admit_agent_runtime_removal_from(intent, plan, None)
            .await
    }

    /// [`Self::admit_agent_runtime_removal`], recording the phone that asked.
    /// A replay keeps the requester first recorded.
    pub async fn admit_agent_runtime_removal_from(
        &self,
        intent: &AgentRuntimeCloseIntentV1,
        plan: &AgentRuntimeRemovalPlanV1,
        requested_by: Option<&AgentRuntimeRemovalRequesterV1>,
    ) -> Result<AgentRuntimeCloseRecordV1, DomainStoreErrorV1> {
        self.admit_agent_runtime_removal_from_by(intent, plan, requested_by, None, None)
            .await
    }

    /// [`Self::admit_agent_runtime_removal_from`], also recording the agent
    /// that ordered the stop, outside the wire close record. A replay keeps
    /// the requester first recorded.
    pub async fn admit_agent_runtime_removal_from_by(
        &self,
        intent: &AgentRuntimeCloseIntentV1,
        plan: &AgentRuntimeRemovalPlanV1,
        requested_by: Option<&AgentRuntimeRemovalRequesterV1>,
        stopped_by: Option<&StopRequester>,
        wake: Option<&dure_app::AgentRuntimeTransitionRecordV1>,
    ) -> Result<AgentRuntimeCloseRecordV1, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("admit_agent_runtime_removal", error))?;
        begin_immediate(&mut connection, "admit_agent_runtime_removal").await?;
        let result = async {
            // No recovery pass may start a wake after removal. Either park the
            // exact step or commit its already started target for normal stop.
            if let Some(wake) = wake
                && crate::agent_runtime_close::close_on(&mut connection, &intent.operation_id)
                    .await?
                    .is_none()
            {
                if !wake.is_requested_chat_wake()
                    || wake.intent.source.agent_id != intent.source.agent_id
                    || wake.stopped_transition_for_close() != intent.stopped_transition
                    || crate::agent_runtime_transition::active_transition_on(
                        &mut connection,
                        &intent.source.agent_id,
                    )
                    .await?
                    .as_ref()
                        != Some(wake)
                {
                    return Err(conflict(intent, "the Chat wake changed"));
                }
                let advance = wake
                    .advance_for_removal(intent.requested_at_ms)?
                    .ok_or_else(|| conflict(intent, "expected a pending Chat wake"))?;
                crate::agent_runtime_transition::advance_on(&mut connection, &advance).await?;
            }
            let close = admit_on(&mut connection, intent, stopped_by).await?;
            let mut retained_plan = plan.clone();
            if let Some(source) = plan.checkout.as_ref().filter(|source| {
                matches!(
                    source.identity.owner,
                    SessionCheckoutOwnerV1::Managed { .. }
                )
            }) {
                retained_plan.checkout = Some(source.retained_by_agent(&intent.source.agent_id));
                // Retaining the Agent owner must not erase the original input
                // identity. It remains part of both cleanup and exact replay.
                if !retained_plan.managed_roots.contains(&source.identity) {
                    retained_plan.managed_roots.push(source.identity.clone());
                }
            }
            if let Some(existing) = read_on(&mut connection, &intent.operation_id).await? {
                if existing.plan != retained_plan {
                    return Err(conflict(intent, "the admitted removal input changed"));
                }
                return Ok(close);
            }
            if close.state == AgentRuntimeCloseStateV1::SourceRetained
                || effective_close_for_agent_on(&mut connection, &intent.source.agent_id)
                    .await?
                    .as_ref()
                    != Some(&close)
            {
                return Err(conflict(
                    intent,
                    "removal does not own the selected runtime close",
                ));
            }
            // Close admission is the authority for both current runtimes and
            // exact retained RepairRequired sources. Legacy transfer belongs
            // in this same transaction, not a competing active-binding check.
            if let (Some(source), Some(retained)) = (&plan.checkout, &retained_plan.checkout) {
                if source.identity != retained.identity {
                    adopt_on(&mut connection, &intent.source.agent_id, source).await?;
                }
            }
            let checkout = checkout_on(&mut connection, &intent.source.agent_id).await?;
            if checkout.as_ref().map(|record| &record.binding) != retained_plan.checkout.as_ref() {
                return Err(conflict(intent, "the selected resource lifetime changed"));
            }
            let removal = AgentRuntimeRemovalV1 {
                schema_version: 1,
                plan: retained_plan,
                completed_at_ms: None,
                requested_by: requested_by.cloned(),
            };
            let serialized = serde_json::to_string(&removal)
                .map_err(|error| serialization("agent_runtime_removal", error))?;
            sqlx::query(
                "UPDATE agent_runtime_closes SET removal_json = ?2 WHERE operation_id = ?1",
            )
            .bind(intent.operation_id.as_str())
            .bind(serialized)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("admit_agent_runtime_removal", error))?;
            Ok(close)
        }
        .await;
        finish_transaction(&mut connection, "admit_agent_runtime_removal", result).await
    }

    pub async fn agent_runtime_removal(
        &self,
        operation: &OperationIdV1,
    ) -> Result<Option<AgentRuntimeRemovalV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_runtime_removal", error))?;
        read_on(&mut connection, operation).await
    }

    /// Those of `agent_ids` this store can still remove: it has the Agent's
    /// runtime, and no removal owns the close in effect for it.
    pub async fn removable_agents(
        &self,
        agent_ids: &[&str],
    ) -> Result<Vec<String>, DomainStoreErrorV1> {
        let agent_ids = serde_json::to_string(agent_ids)
            .map_err(|error| serialization("agent_runtime_removal", error))?;
        sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT selections.agent_id FROM agent_runtime_selections AS selections \
             WHERE selections.agent_id IN (SELECT value FROM json_each(?1)) \
             AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes \
             WHERE {EFFECTIVE_CLOSE} AND {REMOVAL_OWNS_CLOSE})"
        )))
        .bind(agent_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_removable_agents", error))
    }

    /// Whether this press of this phone already asked to remove the Agent.
    pub async fn agent_removal_asked(
        &self,
        agent_id: &AgentIdV1,
        requested_by: &AgentRuntimeRemovalRequesterV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agent_runtime_closes WHERE agent_id = ?1 \
             AND json_extract(removal_json, '$.requestedBy.deviceId') = ?2 \
             AND json_extract(removal_json, '$.requestedBy.actionId') = ?3)",
        )
        .bind(agent_id.as_str())
        .bind(&requested_by.device_id)
        .bind(&requested_by.action_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_removal", error))
    }

    /// The dispatch owns a stopped close, but has no removal plan.
    pub async fn finish_dispatch_stop_links(
        &self,
        operation: &OperationIdV1,
        at: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .begin_immediate_with_retry("finish_dispatch_stop_links")
            .await?;
        forget_links_on(&mut tx, operation, at).await?;
        tx.commit()
            .await
            .map_err(|e| map_sqlx("finish_dispatch_stop_links", e))
    }

    /// Called only after all frozen runtime roots and checkout cleanup finish.
    /// The Agent's read marks and its mute go with it.
    pub async fn finish_agent_runtime_removal(
        &self,
        operation: &OperationIdV1,
        completed_at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut transaction = self
            .begin_immediate_with_retry("finish_agent_runtime_removal")
            .await?;
        let result = sqlx::query(
            "UPDATE agent_runtime_closes SET removal_json = json_set(removal_json, '$.completedAtMs', ?2) \
             WHERE operation_id = ?1 AND state = 'stopped' AND removal_json IS NOT NULL \
             AND json_extract(removal_json, '$.completedAtMs') IS NULL",
        ).bind(operation.as_str()).bind(completed_at_ms).execute(&mut *transaction).await
            .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
        if result.rows_affected() == 0
            && !read_on(&mut transaction, operation)
                .await?
                .is_some_and(|record| record.completed_at_ms.is_some())
        {
            return Err(identity_conflict(
                "agent runtime removal",
                operation.as_str(),
                "runtime removal is not stopped",
            ));
        }
        forget_links_on(&mut transaction, operation, completed_at_ms).await?;
        crate::agent_read_marks::forget_removed_on(&mut transaction, operation.as_str()).await?;
        crate::agent_mutes::forget_removed_on(&mut transaction, operation.as_str()).await?;
        crate::agent_unfinished::forget_removed_on(&mut transaction, operation.as_str()).await?;
        crate::agent_kept_awake::forget_removed_on(&mut transaction, operation.as_str()).await?;
        for statement in [
            // A queued start still needs its reservation to complete the
            // hand-off and record each worker's move after the caller leaves.
            "DELETE FROM agent_hand_offs WHERE agent_id =
             (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)
             AND NOT EXISTS (SELECT 1 FROM agent_start_queue
                             WHERE idempotency_key = agent_hand_offs.request_key)",
            "DELETE FROM agent_context_actions WHERE agent_id =
             (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
            "DELETE FROM agents_following_checks WHERE agent_id =
             (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
            "DELETE FROM pull_request_deliveries WHERE state NOT IN ('queued','withdrawing') AND agent_id =
             (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
        ] {
            sqlx::query(statement)
                .bind(operation.as_str())
                .execute(&mut *transaction)
                .await
                .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
        }
        crate::agent_start_names::forget_removed_on(&mut transaction, operation.as_str()).await?;
        crate::agent_last_starts::forget_removed_on(&mut transaction, operation.as_str()).await?;
        crate::agent_runtime_at_rest::forget_removed_on(&mut transaction, operation.as_str())
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))
    }
}

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    operation: &OperationIdV1,
) -> Result<Option<AgentRuntimeRemovalV1>, DomainStoreErrorV1> {
    let value = sqlx::query_scalar::<_, Option<String>>(
        "SELECT removal_json FROM agent_runtime_closes WHERE operation_id = ?1",
    )
    .bind(operation.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_removal", error))?
    .flatten();
    value
        .map(|value| {
            serde_json::from_str(&value)
                .map_err(|error| serialization("agent_runtime_removal", error))
        })
        .transpose()
}

fn conflict(intent: &AgentRuntimeCloseIntentV1, reason: &str) -> DomainStoreErrorV1 {
    identity_conflict(
        "agent runtime removal",
        intent.source.agent_id.as_str(),
        reason,
    )
}

/// Both an explicit removal and a dispatch stop own the close. A plain
/// runtime stop can still be resumed, so it keeps all links.
pub(crate) async fn forget_links_on(
    connection: &mut SqliteConnection,
    operation: &OperationIdV1,
    completed_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    // Only the moving workers leave this parent's queue. Receipts
    // already taken by a turn remain evidence of delivery.
    let runs: Vec<(String,Option<String>)> = sqlx::query_as(
            "SELECT runs.operation_id, coalesce(start.given_name, original.planned_agent_name, start.display_name,
                json_extract(runs.receipt_json,'$.plan.request.parentAgent.agentId'))
             FROM agent_notice_parents AS moved
             JOIN agent_spawn_receipts AS runs ON moved.agent_id = runs.planned_agent_id
             LEFT JOIN agents AS start ON start.agent_id = json_extract(runs.receipt_json,'$.plan.request.parentAgent.agentId')
             LEFT JOIN agent_spawn_receipts AS original ON original.planned_agent_id=start.agent_id
             WHERE moved.active = 1 AND moved.parent_id = (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)"
        ).bind(operation.as_str()).fetch_all(&mut *connection).await
            .map_err(|error|map_sqlx("removed_notice_parent",error))?;
    for (run, start) in runs {
        let run = OperationIdV1::new(run).map_err(|error| {
            crate::error::corrupt_identifier("agent_spawn_receipts.operation_id", error)
        })?;
        crate::orchestration::child_transfers::detach_on(
            connection,
            &run,
            start.as_deref().unwrap_or("The starting session"),
            completed_at_ms,
        )
        .await?;
        crate::child_result_notices::detach_on(connection, &run, None, completed_at_ms, true)
            .await?;
    }
    // An ended worker still needs its active route for its stop and any
    // in-flight deliveries. Release that route when its recipient leaves.
    for statement in [
            "DELETE FROM agent_notice_parents WHERE
             parent_id = (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)
             OR (active=0 AND agent_id = (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1))",
            "DELETE FROM agent_manager_choices WHERE
             (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)
             IN (agent_id, json_extract(record_json, '$.managerChoice.agentId'))",
        ] {
            sqlx::query(statement).bind(operation.as_str()).execute(&mut *connection).await
                .map_err(|error| map_sqlx("forget_manager_links",error))?;
        }
    Ok(())
}
