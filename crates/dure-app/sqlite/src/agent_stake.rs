//! What an Agent has, from this store: the Agents a person put under it, the
//! Messages it has not read, and the Agent a claim on a checkout belongs to.
use dure_app::{AgentIdV1, DomainStoreErrorV1, OperationIdV1};

use crate::agent_queue::not_unconfirmed_fallback_sql;
use crate::checkpoint_bindings::AUTHORITY_TABLES;
use crate::error::{corrupt_identifier, map_sqlx, storage};

// A timed start owns a fresh conversation. Only its deterministic first
// prompt is exempt, even if another message has the same text or timestamp.
pub(crate) async fn schedule_input_on(
    connection: &mut sqlx::SqliteConnection,
    binding: &dure_app::AgentInteractionBindingV1,
    operation: &OperationIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let (_, initial) = dure_app::structured_prompt_identity(operation)
        .ok_or_else(|| storage("schedule_input", "invalid prompt identity"))?;
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM agent_turn_effects WHERE interaction_session_id=?1 AND client_message_id<>?2
           UNION ALL SELECT 1 FROM agent_queued_turns WHERE interaction_session_id=?1 AND client_message_id<>?2
           UNION ALL SELECT 1 FROM agent_pending_answer_effects WHERE interaction_session_id=?1
           UNION ALL SELECT 1 FROM agent_person_inputs WHERE interaction_session_id=?1
           UNION ALL SELECT 1 FROM agent_timeline_rows WHERE interaction_session_id=?1
             AND body_type='message' AND json_extract(body_json,'$.role')='user'
             AND client_message_id IS NOT ?2)",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(initial.as_str())
    .fetch_one(connection)
    .await
    .map_err(|e| map_sqlx("schedule_input", e))
}

// Follow the exact launch to its worker's deliveries. Enrollment has no
// message, and reading or acknowledging a delivery never erases the input.
const TERMINAL_INBOX: &str = "
    SELECT 1
    FROM workflow_dispatch_launches AS launch INDEXED BY workflow_dispatch_launches_active_session_idx
    CROSS JOIN workflow_interaction_authorities AS inbox ON inbox.dispatch_id = launch.dispatch_id
    CROSS JOIN workflow_interaction_deliveries AS delivery ON delivery.authority_key = inbox.authority_key
    CROSS JOIN workflow_interaction_events AS event
      ON event.authority_key = delivery.authority_key AND event.cursor = delivery.event_cursor
    WHERE launch.state = 'active' AND launch.session_id = ?1 AND launch.workspace_id = ?2
      AND launch.provider_id = ?3 AND launch.runner_principal = ?4 AND launch.runner_instance = ?5
      AND launch.channel_epoch = ?6 AND launch.host_instance_id = ?7 AND launch.terminal_epoch = ?8
      AND json_extract(delivery.delivery_json, '$.receipt.participant') = json_extract(inbox.worker_endpoint_json, '$.participant')
      AND json_extract(event.event_json, '$.target.dispatchId') = launch.dispatch_id
      AND json_extract(event.event_json, '$.kind.kind') IN ('interaction_opened', 'decision_answered')
    LIMIT 1";

impl crate::SqliteDomainStore {
    pub async fn terminal_has_inbox_input(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query(TERMINAL_INBOX)
            .bind(&session.session_id)
            .bind(&session.workspace_id)
            .bind(session.provider_id.as_str())
            .bind(&session.runner_principal)
            .bind(&session.runner_instance)
            .bind(&session.channel_epoch)
            .bind(&session.host_instance_id)
            .bind(&session.terminal_epoch)
            .fetch_optional(&self.pool)
            .await
            .map(|row| row.is_some())
            .map_err(|e| map_sqlx("schedule_input", e))
    }

    pub async fn schedule_has_input(
        &self,
        binding: &dure_app::AgentInteractionBindingV1,
        operation: &OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|e| map_sqlx("schedule_input", e))?;
        schedule_input_on(&mut connection, binding, operation).await
    }

    /// The Agents a person put directly under this one.
    pub async fn agents_put_under(
        &self,
        manager: &AgentIdV1,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT agent_id FROM agent_manager_choices \
             WHERE json_extract(record_json, '$.managerChoice.agentId') = ?1 ORDER BY agent_id",
        )
        .bind(manager.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agents_put_under", error))?
        .into_iter()
        .map(|agent_id| {
            AgentIdV1::new(agent_id).map_err(|error| corrupt_identifier("managed agent_id", error))
        })
        .collect()
    }

    /// The Agent a claim on a checkout belongs to, with the name it is recorded
    /// under: the one whose Run took the checkout under this operation, or the
    /// one that a session's claim was handed to. `None` for any other claim,
    /// such as a shell's. A removed Agent stays recorded, so the caller reads
    /// what its runtime is now.
    pub async fn agent_of_checkout_claim(
        &self,
        claim_id: &OperationIdV1,
    ) -> Result<Option<(AgentIdV1, String)>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT agent_id, display_name FROM agents \
             WHERE agent_id = (SELECT json_extract(receipt_json, '$.plan.agentId') \
                               FROM agent_spawn_receipts WHERE operation_id = ?1) \
                OR checkout_owner_id = (SELECT owner_id FROM session_checkout_bindings \
                                        WHERE registration_id = ?1) \
             ORDER BY agent_id LIMIT 1",
        )
        .bind(claim_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_checkout_claim_agent", error))?
        .map(|(agent_id, name)| {
            AgentIdV1::new(agent_id)
                .map(|agent_id| (agent_id, name))
                .map_err(|error| corrupt_identifier("checkout claim agent_id", error))
        })
        .transpose()
    }

    /// The Messages from people and agents this Agent has not read: those its
    /// terminal Session's inbox holds that no read returned, answers to its own
    /// questions among them, and those that wait in its Chat's queue. The Event
    /// that enrolled the Session is not a Message. Whether the Agent runs makes
    /// no difference.
    pub async fn unread_agent_messages(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<u64, DomainStoreErrorV1> {
        let eligible = not_unconfirmed_fallback_sql(2);
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT ( \
                SELECT COUNT(*) FROM {AUTHORITY_TABLES} \
                JOIN workflow_interaction_authorities AS inbox \
                  ON json_extract(inbox.worker_session_json, '$.sessionId') = sb.session_id \
                 AND json_extract(inbox.worker_session_json, '$.workspaceId') = authority.runtime_workspace_id \
                 AND json_extract(inbox.worker_session_json, '$.terminalEpoch') = authority.terminal_epoch \
                JOIN workflow_interaction_events AS event \
                  ON event.authority_key = inbox.authority_key \
                 AND json_extract(event.event_json, '$.target.dispatchId') = inbox.dispatch_id \
                 AND json_extract(event.event_json, '$.kind.kind') IN ('interaction_opened', 'decision_answered') \
                JOIN workflow_interaction_deliveries AS delivery \
                  ON delivery.authority_key = event.authority_key \
                 AND delivery.event_cursor = event.cursor \
                 AND delivery.participant = json_extract(inbox.worker_endpoint_json, '$.participant') \
                WHERE sb.agent_id = ?1 AND delivery.delivery_state = 'queued' \
             ) + ( \
                SELECT COUNT(*) FROM agent_interaction_sessions AS chat \
                JOIN agent_queued_turns AS queued \
                  ON queued.interaction_session_id = chat.interaction_session_id \
                WHERE chat.agent_id = ?1 AND queued.state = 'queued' \
                  AND {eligible} \
             )"
        )))
        .bind(agent_id.as_str())
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("count_unread_agent_messages", error))?;
        u64::try_from(count).map_err(|_| storage("corrupt_agent_messages", "a count is negative"))
    }

    /// Agent IDs that currently have at least one unread Message from the same
    /// two sources as [`Self::unread_agent_messages`], in a single query.
    pub async fn agents_with_unread_messages(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, DomainStoreErrorV1> {
        let eligible = not_unconfirmed_fallback_sql(1);
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT DISTINCT agent_id FROM ( \
                SELECT sb.agent_id AS agent_id FROM {AUTHORITY_TABLES} \
                JOIN workflow_interaction_authorities AS inbox \
                  ON json_extract(inbox.worker_session_json, '$.sessionId') = sb.session_id \
                 AND json_extract(inbox.worker_session_json, '$.workspaceId') = authority.runtime_workspace_id \
                 AND json_extract(inbox.worker_session_json, '$.terminalEpoch') = authority.terminal_epoch \
                JOIN workflow_interaction_events AS event \
                  ON event.authority_key = inbox.authority_key \
                 AND json_extract(event.event_json, '$.target.dispatchId') = inbox.dispatch_id \
                 AND json_extract(event.event_json, '$.kind.kind') IN ('interaction_opened', 'decision_answered') \
                JOIN workflow_interaction_deliveries AS delivery \
                  ON delivery.authority_key = event.authority_key \
                 AND delivery.event_cursor = event.cursor \
                 AND delivery.participant = json_extract(inbox.worker_endpoint_json, '$.participant') \
                WHERE delivery.delivery_state = 'queued' \
                UNION \
                SELECT chat.agent_id AS agent_id FROM agent_interaction_sessions AS chat \
                JOIN agent_queued_turns AS queued \
                  ON queued.interaction_session_id = chat.interaction_session_id \
                WHERE queued.state = 'queued' \
                  AND {eligible} \
             )"
        )))
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agents_with_unread_messages", error))?;
        Ok(rows.into_iter().collect())
    }

    /// Superset of agent IDs that could possibly manage another Agent via
    /// `agent_manager_choices` or `agent_spawn_receipts` (`ChildrenOfAgent`),
    /// queried once so callers never run per-agent `manages` checks on agents
    /// that never had a managed child (#4898).
    pub async fn potential_manager_agents(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, DomainStoreErrorV1> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT manager_id FROM ( \
                SELECT json_extract(record_json, '$.managerChoice.agentId') AS manager_id \
                FROM agent_manager_choices \
                UNION \
                SELECT CASE WHEN json_valid(receipt_json) \
                    THEN json_extract(receipt_json, '$.plan.request.parentAgent.agentId') END \
                FROM agent_spawn_receipts \
                UNION \
                SELECT mine.agent_id \
                FROM agent_runtime_session_history AS mine \
                JOIN agent_spawn_receipts AS r \
                  ON CASE WHEN json_valid(r.receipt_json) \
                      THEN json_extract(r.receipt_json, '$.plan.request.parent.sessionId') END = +mine.session_id \
                 AND CASE WHEN json_valid(r.receipt_json) \
                      THEN json_extract(r.receipt_json, '$.plan.request.parent.workspaceId') END = +mine.runtime_workspace_id \
                WHERE CASE WHEN json_valid(r.receipt_json) \
                    THEN json_extract(r.receipt_json, '$.plan.request.parentAgent.agentId') END IS NULL \
             ) WHERE manager_id IS NOT NULL AND manager_id != ''",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_potential_manager_agents", error))?;
        Ok(rows.into_iter().collect())
    }
}

#[cfg(test)]
#[path = "agent_stake_tests.rs"]
mod tests;
