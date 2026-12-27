//! What started each Agent last, one row per Agent, overwritten at each start
//! (#3249, `dure_app::AgentLastStartV1`). It stays in this store. The row of an
//! Agent whose removal finished is deleted with it, and it takes none after
//! that. An Agent that last started before this table has none.

use dure_app::{AgentIdV1, AgentLastStartV1, AgentStartCauseV1, DomainStoreErrorV1};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::map_sqlx;

pub(crate) const CREATE_LAST_STARTS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_last_starts (
    agent_id TEXT PRIMARY KEY NOT NULL,
    runtime_ref TEXT NOT NULL,
    cause TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL CHECK (started_at_ms >= 0)
)
"#;

impl SqliteDomainStore {
    /// Keeps `start` as its Agent's last one. It is written beside the start,
    /// not in it, so it can come late: an older start never replaces a newer
    /// one, and an Agent whose removal finished meanwhile gets no row.
    pub async fn record_agent_start(
        &self,
        start: &AgentLastStartV1,
    ) -> Result<(), DomainStoreErrorV1> {
        const OPERATION: &str = "record_agent_start";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO agent_last_starts (agent_id, runtime_ref, cause, started_at_ms) \
            SELECT ?1, ?2, ?3, ?4 WHERE ({PRESENT_AGENT}) \
            ON CONFLICT(agent_id) DO UPDATE SET runtime_ref = excluded.runtime_ref, \
            cause = excluded.cause, started_at_ms = excluded.started_at_ms \
            WHERE excluded.started_at_ms >= agent_last_starts.started_at_ms"
        )))
        .bind(start.agent_id.as_str())
        .bind(&start.runtime_ref)
        .bind(start.cause.as_str())
        .bind(start.started_at_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))
    }

    /// The Agent's last start, if it started `runtime_ref`. None for another
    /// runtime, whose start nobody recorded, and for a cause that this build
    /// doesn't know.
    pub async fn agent_last_start(
        &self,
        agent_id: &AgentIdV1,
        runtime_ref: &str,
    ) -> Result<Option<AgentLastStartV1>, DomainStoreErrorV1> {
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT cause, started_at_ms FROM agent_last_starts \
            WHERE agent_id = ?1 AND runtime_ref = ?2",
        )
        .bind(agent_id.as_str())
        .bind(runtime_ref)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_last_start", error))?;
        Ok(row.and_then(|(cause, started_at_ms)| {
            Some(AgentLastStartV1 {
                agent_id: agent_id.clone(),
                runtime_ref: runtime_ref.to_owned(),
                cause: AgentStartCauseV1::from_code(&cause)?,
                started_at_ms,
            })
        }))
    }
}

/// Deletes the row of the Agent whose runtime close `operation_id` is, in the
/// caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_last_starts WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "agent_last_start_tests.rs"]
mod tests;
