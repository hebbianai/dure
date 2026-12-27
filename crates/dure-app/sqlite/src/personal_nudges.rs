//! Reuse the inbox and input journals to recognize a stretch's one nudge.

use dure_app::{AgentIdV1, DomainStoreErrorV1};

impl crate::SqliteDomainStore {
    pub async fn personal_nudge_recorded(
        &self,
        agent: &AgentIdV1,
        interaction_prefix: &str,
        input_prefix: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 \
             FROM (SELECT DISTINCT authority_key FROM workflow_interaction_authorities) AS authority \
             JOIN workflow_interactions AS interaction \
               ON interaction.authority_key = authority.authority_key \
              AND interaction.interaction_id >= ?2 AND interaction.interaction_id < ?3) \
             OR EXISTS(SELECT 1 FROM agent_interaction_sessions AS session \
             JOIN agent_turn_effects AS effect ON effect.interaction_session_id = session.interaction_session_id \
             WHERE session.agent_id = ?1 AND effect.client_message_id >= ?4 AND effect.client_message_id < ?5) \
             OR EXISTS(SELECT 1 FROM agent_interaction_sessions AS session \
             JOIN agent_queued_turns AS input ON input.interaction_session_id = session.interaction_session_id \
             WHERE session.agent_id = ?1 AND input.client_message_id >= ?4 AND input.client_message_id < ?5)",
        )
        .bind(agent.as_str())
        .bind(interaction_prefix)
        .bind(format!("{interaction_prefix}~"))
        .bind(input_prefix)
        .bind(format!("{input_prefix}~"))
        .fetch_one(&self.pool)
        .await
        .map_err(|error| crate::error::map_sqlx("read_personal_nudge", error))
    }
}
