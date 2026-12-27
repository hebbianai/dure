//! The Agents this store recorded on an exact runtime Session, at any time.
//!
//! An Agent outlives its Sessions: a rehost, an account or interface switch
//! and a restart each replace the Session and keep the Agent. Every binding
//! authority write records both the Session it leaves and the Session it
//! names in `agent_runtime_session_history`, so each Session an Agent ran in
//! keeps naming it however often it moved since. Schema 59 seeded the history
//! from every journal that already named a Session beside its Agent. Nothing
//! is inferred from Session or workspace names.
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentSpawnParentV1, DomainStoreErrorV1,
};
use sqlx::SqliteConnection;

use crate::agent_runtime_close::{EFFECTIVE_CLOSE, REMOVAL_OWNS_CLOSE};
use crate::checkpoint_bindings::AUTHORITY_TABLES;
use crate::error::{corrupt_identifier, map_sqlx, serialization};

/// The one Agent other than the child recorded on its parent Session.
/// A new Run has no child ID yet. Ambiguous Sessions have no known lead.
pub fn sole_lead<'a>(
    owners: impl IntoIterator<Item = &'a AgentIdV1>,
    child: Option<&AgentIdV1>,
) -> Option<&'a AgentIdV1> {
    let mut others = owners.into_iter().filter(|owner| Some(*owner) != child);
    let lead = others.next()?;
    others.next().is_none().then_some(lead)
}

/// The Sessions of `lineage_json`, bound as the first parameter.
const LINEAGE: &str = "WITH lineage(session_id, workspace_id) AS ( \
    SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]') FROM json_each(?1))";

/// A Session and the Sessions it was rehosted from, for `LINEAGE`.
fn lineage_json(lineage: &[AgentSpawnParentV1]) -> Result<String, DomainStoreErrorV1> {
    let sessions: Vec<_> = lineage
        .iter()
        .map(|session| [&session.session_id, &session.workspace_id])
        .collect();
    serde_json::to_string(&sessions).map_err(|error| serialization("rehost lineage", error))
}

/// Each Session an Agent's binding authority named, appended once and never
/// rewritten. A removed Agent's history goes with it.
pub(crate) const CREATE_SESSION_HISTORY: &str = r#"
CREATE TABLE IF NOT EXISTS agent_runtime_session_history (
    session_id TEXT NOT NULL,
    runtime_workspace_id TEXT NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    first_bound_at_ms INTEGER NOT NULL CHECK (first_bound_at_ms >= 0),
    PRIMARY KEY (session_id, runtime_workspace_id, agent_id)
)
"#;

/// The Sessions the journals of a schema-57 store name beside their Agent:
/// the current binding, both ends of the latest native rehost, every runtime
/// transition's source and committed target, and each Run's planned launch
/// Session. A structured transition end names no Session, so its JSON path
/// reads NULL and is skipped; an Agent the store no longer has is skipped.
pub(crate) const SEED_SESSION_HISTORY: &str = r#"
INSERT OR IGNORE INTO agent_runtime_session_history (
    session_id, runtime_workspace_id, agent_id, first_bound_at_ms
)
SELECT session_id, workspace_id, agent_id, MIN(at_ms)
FROM (
    SELECT authority.session_id, authority.runtime_workspace_id AS workspace_id,
           authority.agent_id, binding.bound_at_ms AS at_ms
    FROM agent_checkpoint_binding_authorities AS authority
    JOIN session_bindings AS binding ON binding.agent_id = authority.agent_id
    UNION ALL
    SELECT source_session_id, source_workspace_id, agent_id, committed_at_ms
    FROM agent_runtime_native_rehost_receipts
    UNION ALL
    SELECT session_id, workspace_id, agent_id, committed_at_ms
    FROM agent_runtime_native_rehost_receipts
    UNION ALL
    SELECT json_extract(record_json, '$.intent.sourceAuthority.authority.binding.sessionId'),
           json_extract(record_json, '$.intent.sourceAuthority.authority.runtimeWorkspaceId'),
           agent_id, created_at_ms
    FROM agent_runtime_transitions
    UNION ALL
    SELECT json_extract(record_json, '$.targetAuthority.authority.binding.sessionId'),
           json_extract(record_json, '$.targetAuthority.authority.runtimeWorkspaceId'),
           agent_id, updated_at_ms
    FROM agent_runtime_transitions
    WHERE state = 'committed'
    UNION ALL
    SELECT json_extract(receipt_json, '$.plan.launch.sessionId'),
           json_extract(receipt_json, '$.plan.workspaceId'),
           json_extract(receipt_json, '$.plan.agentId'), created_at_ms
    FROM agent_spawn_receipts
)
WHERE session_id IS NOT NULL
  AND workspace_id IS NOT NULL
  AND agent_id IN (SELECT agent_id FROM agents)
GROUP BY session_id, workspace_id, agent_id
"#;

/// Records the Session this authority names for its Agent, in the same
/// transaction as the authority write.
pub(crate) async fn record_on(
    connection: &mut SqliteConnection,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        INSERT INTO agent_runtime_session_history (
            session_id, runtime_workspace_id, agent_id, first_bound_at_ms
        ) VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(&authority.binding.session_id)
    .bind(&authority.runtime_workspace_id)
    .bind(authority.binding.agent_id.as_str())
    .bind(authority.binding.bound_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_runtime_session_history", error))?;
    Ok(())
}

/// Records the Session an Agent's current authority names before a write
/// replaces it, so the Session it leaves stays named.
pub(crate) async fn record_current_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        INSERT INTO agent_runtime_session_history (
            session_id, runtime_workspace_id, agent_id, first_bound_at_ms
        )
        SELECT session_id, runtime_workspace_id, agent_id, updated_at_ms
        FROM agent_checkpoint_binding_authorities
        WHERE agent_id = ?1
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(agent_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_runtime_session_history", error))?;
    Ok(())
}

/// Each requested Session's history rows, found by the primary key.
const RECORDED_SESSION_AGENTS: &str = r#"
    WITH wanted(session_id, workspace_id) AS (
        SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]')
        FROM json_each(?1)
    )
    SELECT DISTINCT history.session_id, history.runtime_workspace_id, history.agent_id
    FROM wanted
    JOIN agent_runtime_session_history AS history
      ON history.session_id = wanted.session_id
     AND history.runtime_workspace_id = wanted.workspace_id
    ORDER BY history.session_id, history.runtime_workspace_id, history.agent_id
"#;

/// Each Agent recorded on one of these exact Sessions (a Session with its
/// runtime workspace, the way Hmux identifies it), as `(Session, Agent)`
/// pairs. A Session nothing recorded has no pair; one several Agents ran in
/// has a pair for each, and the caller decides what that means.
pub(crate) async fn recorded_agents<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    sessions: &[AgentSpawnParentV1],
) -> Result<Vec<(AgentSpawnParentV1, AgentIdV1)>, DomainStoreErrorV1> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = serde_json::to_string(
        &sessions
            .iter()
            .map(|session| [&session.session_id, &session.workspace_id])
            .collect::<Vec<_>>(),
    )
    .map_err(|error| serialization("recorded Session list", error))?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(RECORDED_SESSION_AGENTS)
        .bind(wanted)
        .fetch_all(executor)
        .await
        .map_err(|error| map_sqlx("read_recorded_session_agents", error))?;
    rows.into_iter()
        .map(|(session_id, workspace_id, agent_id)| {
            let agent_id = AgentIdV1::new(agent_id)
                .map_err(|error| corrupt_identifier("recorded Session agent_id", error))?;
            Ok((
                AgentSpawnParentV1 {
                    session_id,
                    workspace_id,
                },
                agent_id,
            ))
        })
        .collect()
}

impl crate::SqliteDomainStore {
    /// The Agents of this provider with a record of exactly this conversation
    /// on their terminal binding or their Chat session, by ID. A record can be
    /// one its Agent left behind, so the caller reads where each runs now.
    pub async fn agents_recorded_on_conversation(
        &self,
        provider_id: &dure_app::ProviderIdV1,
        conversation: &str,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT agent_id FROM agents WHERE provider_id = ?1 AND agent_id IN ( \
                SELECT agent_id FROM session_bindings WHERE provider_conversation_id = ?2 \
                UNION \
                SELECT agent_id FROM agent_interaction_sessions WHERE provider_conversation_ref = ?2 \
             ) ORDER BY agent_id LIMIT 64",
        )
        .bind(provider_id.as_str())
        .bind(conversation)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_conversation_agents", error))?
        .into_iter()
        .map(|agent_id| {
            AgentIdV1::new(agent_id)
                .map_err(|error| corrupt_identifier("conversation agent_id", error))
        })
        .collect()
    }

    /// Whether this provider conversation went on in another terminal Session
    /// after `lineage` held it: an Agent's binding names it in a Session
    /// outside `lineage`, later than any Agent's binding of a Session in it
    /// (#2958). `lineage` is a Session and the Sessions it was rehosted from:
    /// an Agent still bound to a predecessor holds the conversation through
    /// its successor until that rehost is published. An older record of the
    /// conversation, or one only `lineage` holds, is not.
    pub async fn conversation_went_on_elsewhere(
        &self,
        provider_id: &dure_app::ProviderIdV1,
        conversation: &str,
        lineage: &[AgentSpawnParentV1],
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "{LINEAGE} SELECT EXISTS ( \
                SELECT 1 FROM {AUTHORITY_TABLES} \
                JOIN agents ON agents.agent_id = sb.agent_id \
                WHERE agents.provider_id = ?2 \
                  AND sb.provider_conversation_id = ?3 \
                  AND NOT EXISTS (SELECT 1 FROM lineage \
                      WHERE lineage.session_id = authority.session_id \
                        AND lineage.workspace_id = authority.runtime_workspace_id) \
                  AND sb.bound_at_ms > COALESCE(( \
                      SELECT MAX(sb.bound_at_ms) FROM {AUTHORITY_TABLES} \
                      JOIN lineage ON lineage.session_id = authority.session_id \
                        AND lineage.workspace_id = authority.runtime_workspace_id), -1))"
        )))
        .bind(lineage_json(lineage)?)
        .bind(provider_id.as_str())
        .bind(conversation)
        .fetch_one(&self.pool)
        .await
        .map(|went_on| went_on != 0)
        .map_err(|error| map_sqlx("read_conversation_went_on", error))
    }

    /// Whether the Agent bound to a Session of `lineage` was stopped at or
    /// after `since_ms` and not started since (#3249). Nobody's Session is
    /// not stopped, and neither is one another Agent still runs.
    pub async fn session_agent_stopped_since(
        &self,
        lineage: &[AgentSpawnParentV1],
        since_ms: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "{LINEAGE} SELECT COUNT(*) > 0 AND COUNT(*) = COUNT(closes.operation_id) \
             FROM {AUTHORITY_TABLES} \
             JOIN lineage ON lineage.session_id = authority.session_id \
               AND lineage.workspace_id = authority.runtime_workspace_id \
             LEFT JOIN agent_runtime_selections AS selections \
               ON selections.agent_id = sb.agent_id \
             LEFT JOIN agent_runtime_closes AS closes \
               ON {EFFECTIVE_CLOSE} AND closes.created_at_ms >= ?2"
        )))
        .bind(lineage_json(lineage)?)
        .bind(since_ms)
        .fetch_one(&self.pool)
        .await
        .map(|stopped| stopped != 0)
        .map_err(|error| map_sqlx("read_session_agent_stopped", error))
    }

    /// The terminal Agents of this provider whose binding never recorded a
    /// conversation and that nobody removed, each with the Session it is bound
    /// to and the folder it works in: those in `folder` first, then the latest
    /// bound.
    pub async fn agents_without_recorded_conversation(
        &self,
        provider_id: &dure_app::ProviderIdV1,
        folder: &str,
        limit: u32,
    ) -> Result<Vec<(AgentIdV1, AgentSpawnParentV1, String)>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String, String, String)>(sqlx::AssertSqlSafe(format!(
            "SELECT agents.agent_id, sb.session_id, authority.runtime_workspace_id, \
                    workspaces.root_path \
             FROM {AUTHORITY_TABLES} \
             JOIN agents ON agents.agent_id = sb.agent_id \
             JOIN workspaces ON workspaces.workspace_id = agents.workspace_id \
             JOIN agent_runtime_selections AS selections ON selections.agent_id = sb.agent_id \
             WHERE agents.provider_id = ?1 \
               AND sb.provider_conversation_id IS NULL \
               AND selections.interaction_profile = 'native_cli' \
               AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE} \
                   AND {REMOVAL_OWNS_CLOSE}) \
             ORDER BY (workspaces.root_path = ?2) DESC, sb.bound_at_ms DESC, agents.agent_id \
             LIMIT ?3"
        )))
        .bind(provider_id.as_str())
        .bind(folder)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agents_without_conversation", error))?
        .into_iter()
        .map(|(agent_id, session_id, workspace_id, root_path)| {
            let session = AgentSpawnParentV1 {
                session_id,
                workspace_id,
            };
            AgentIdV1::new(agent_id)
                .map(|agent_id| (agent_id, session, root_path))
                .map_err(|error| corrupt_identifier("conversation agent_id", error))
        })
        .collect()
    }
}
