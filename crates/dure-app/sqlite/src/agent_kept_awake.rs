//! The Agents that stay awake however long they are idle (#3928), because a
//! person or another Agent asked for it: one row per Agent. The row of an Agent
//! whose removal finished is deleted with it, and it takes none after that.

use dure_app::{AgentIdV1, DomainStoreErrorV1};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::map_sqlx;

pub(crate) const CREATE_KEPT_AWAKE: &str = r#"
CREATE TABLE IF NOT EXISTS agents_kept_awake (
    agent_id TEXT PRIMARY KEY NOT NULL
)
"#;

impl SqliteDomainStore {
    /// Whether `agent_id` stays awake.
    pub async fn agent_kept_awake(&self, agent_id: &AgentIdV1) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM agents_kept_awake WHERE agent_id = ?1)")
            .bind(agent_id.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_kept_awake", error))
    }

    /// Keeps `agent_id` awake, or no longer. An Agent this store does not
    /// know, or whose removal finished, is refused as not found.
    pub async fn keep_agent_awake(
        &self,
        agent_id: &AgentIdV1,
        keep: bool,
    ) -> Result<(), DomainStoreErrorV1> {
        let statement = if keep {
            "INSERT INTO agents_kept_awake (agent_id) VALUES (?1) ON CONFLICT(agent_id) DO NOTHING"
        } else {
            "DELETE FROM agents_kept_awake WHERE agent_id = ?1"
        };
        self.set_agent_switch(agent_id, &[statement], "keep_agent_awake")
            .await
    }

    /// A per-agent choice and removal serialize on the same write lock.
    pub(crate) async fn set_agent_switch(
        &self,
        agent_id: &AgentIdV1,
        statements: &[&'static str],
        operation: &'static str,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut transaction = self.begin_immediate_with_retry(operation).await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(operation, error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: agent_id.as_str().to_owned(),
            });
        }
        for statement in statements {
            sqlx::query(*statement)
                .bind(agent_id.as_str())
                .execute(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(operation, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(operation, error))
    }
}

/// Deletes the row of the Agent whose runtime close `operation_id` is, in the
/// caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agents_kept_awake WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "agent_kept_awake_tests.rs"]
mod tests;
