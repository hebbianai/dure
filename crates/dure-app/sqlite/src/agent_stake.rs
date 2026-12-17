//! What an Agent has, from this store: the Agents a person put under it, the
//! Messages it has not read, and, seen from a folder, the Agents it belongs to.
use dure_app::{AgentIdV1, DomainStoreErrorV1};

use crate::checkpoint_bindings::AUTHORITY_TABLES;
use crate::error::{corrupt_identifier, map_sqlx, storage};

impl crate::SqliteDomainStore {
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

    /// The Agents whose workspace is exactly this folder, with the name each
    /// is recorded under, the oldest first. Removed ones stay recorded, so the
    /// caller reads what each runtime is now.
    pub async fn agents_in_folder(
        &self,
        folder: &str,
    ) -> Result<Vec<(AgentIdV1, String)>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT agents.agent_id, agents.display_name FROM agents \
             JOIN workspaces ON workspaces.workspace_id = agents.workspace_id \
             WHERE workspaces.root_path = ?1 ORDER BY agents.created_at_ms, agents.agent_id",
        )
        .bind(folder)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agents_in_folder", error))?
        .into_iter()
        .map(|(agent_id, name)| {
            AgentIdV1::new(agent_id)
                .map(|agent_id| (agent_id, name))
                .map_err(|error| corrupt_identifier("folder agent_id", error))
        })
        .collect()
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
             )"
        )))
        .bind(agent_id.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("count_unread_agent_messages", error))?;
        u64::try_from(count).map_err(|_| storage("corrupt_agent_messages", "a count is negative"))
    }
}
