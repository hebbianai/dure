//! The Agents this store recorded on an exact runtime Session, at any time.
//!
//! An Agent outlives its Sessions: a rehost, an account or interface switch
//! and a restart each replace the Session and keep the Agent. Since schema 58
//! every binding authority write appends the Session it names to
//! `agent_runtime_session_history`, so each Session an Agent ran in keeps
//! naming it however often it moved since. Sessions replaced before that are
//! still named by the journals that kept them: the current binding, the
//! Agent's latest native rehost (source and target), every runtime
//! transition's source and committed target, and each Run's planned launch
//! Session. Nothing is inferred from Session or workspace names.
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentSpawnParentV1, DomainStoreErrorV1,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::error::{corrupt_identifier, map_sqlx, serialization};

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

/// Every (Session, workspace, Agent) the history or a journal records for
/// one of the requested Sessions. A Session is matched with its runtime workspace, the
/// way Hmux identifies it. A structured transition end names no Session, so
/// its JSON path reads NULL and never matches.
const RECORDED_SESSION_AGENTS: &str = r#"
    WITH wanted(session_id, workspace_id) AS (
        SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]')
        FROM json_each(?1)
    ),
    recorded(session_id, workspace_id, agent_id) AS (
        SELECT session_id, runtime_workspace_id, agent_id
        FROM agent_runtime_session_history
        UNION
        SELECT session_id, runtime_workspace_id, agent_id
        FROM agent_checkpoint_binding_authorities
        UNION
        SELECT source_session_id, source_workspace_id, agent_id
        FROM agent_runtime_native_rehost_receipts
        UNION
        SELECT session_id, workspace_id, agent_id
        FROM agent_runtime_native_rehost_receipts
        UNION
        SELECT json_extract(record_json, '$.intent.sourceAuthority.authority.binding.sessionId'),
               json_extract(record_json, '$.intent.sourceAuthority.authority.runtimeWorkspaceId'),
               agent_id
        FROM agent_runtime_transitions
        UNION
        SELECT json_extract(record_json, '$.targetAuthority.authority.binding.sessionId'),
               json_extract(record_json, '$.targetAuthority.authority.runtimeWorkspaceId'),
               agent_id
        FROM agent_runtime_transitions
        WHERE state = 'committed'
        UNION
        SELECT json_extract(receipt_json, '$.plan.launch.sessionId'),
               json_extract(receipt_json, '$.plan.workspaceId'),
               json_extract(receipt_json, '$.plan.agentId')
        FROM agent_spawn_receipts
    )
    SELECT DISTINCT recorded.session_id, recorded.workspace_id, recorded.agent_id
    FROM recorded
    JOIN wanted
      ON recorded.session_id = wanted.session_id
     AND recorded.workspace_id = wanted.workspace_id
    ORDER BY recorded.session_id, recorded.workspace_id, recorded.agent_id
"#;

/// Each Agent a journal records on one of these exact Sessions, as
/// `(Session, Agent)` pairs. A Session no journal mentions has no pair; one
/// several Agents ran in has a pair for each, and the caller decides what
/// that means.
pub(crate) async fn recorded_agents(
    pool: &SqlitePool,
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
        .fetch_all(pool)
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

#[cfg(test)]
mod tests {
    use crate::SqliteDomainStore;
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    /// A store from before the Session history gains the empty table; the
    /// journals it already has keep naming the Sessions they recorded.
    #[tokio::test]
    async fn schema_fifty_seven_gains_the_session_history() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE agent_runtime_session_history",
            "UPDATE store_metadata SET schema_version = 57",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_runtime_session_history")
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }
}
