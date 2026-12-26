//! The name a start gives its Agent, kept from before the launch until the
//! Agent is registered (#3745): a launch that fails before then is tried again
//! by whoever asks, and only the start's own request held the name. The
//! registration takes it, and a start that ends without one leaves nothing.

use dure_app::{
    AgentIdV1, AgentNameInputV1, AgentNamedByV1, AgentRecordV1, AgentRenameV1, DomainStoreErrorV1,
};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::map_sqlx;

pub(crate) const CREATE_START_NAMES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_start_names (
    agent_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    named_by TEXT NOT NULL CHECK (named_by IN ('person', 'agent'))
)
"#;

/// The Run that can still register the Agent whose ID follows.
const LIVE_RUN: &str = "SELECT 1 FROM agent_spawn_events AS planned \
    JOIN agent_spawn_receipts AS run ON run.operation_id = planned.operation_id \
    WHERE run.state != 'failed' AND planned.agent_id =";

impl SqliteDomainStore {
    /// Keeps what the start of `agent_id` calls it. The first name stands, and
    /// an Agent that is registered already needs none.
    pub async fn keep_start_name(
        &self,
        agent_id: &AgentIdV1,
        name: &AgentNameInputV1,
        by: AgentNamedByV1,
    ) -> Result<(), DomainStoreErrorV1> {
        const OPERATION: &str = "keep_agent_start_name";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        sqlx::query(
            "INSERT INTO agent_start_names (agent_id, name, named_by) SELECT ?1, ?2, ?3 \
            WHERE NOT EXISTS (SELECT 1 FROM agents WHERE agent_id = ?1) \
            ON CONFLICT(agent_id) DO NOTHING",
        )
        .bind(agent_id.as_str())
        .bind(name.as_str())
        .bind(by.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))
    }

    /// Registers the Agent of a Run, under the name its start kept for it.
    pub async fn register_spawned_agent(
        &self,
        record: &AgentRecordV1,
    ) -> Result<(), DomainStoreErrorV1> {
        const OPERATION: &str = "register_spawned_agent";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        crate::records::upsert_agent(&mut *transaction, record).await?;
        let kept: Option<(String, String)> = sqlx::query_as(
            "DELETE FROM agent_start_names WHERE agent_id = ?1 RETURNING name, named_by",
        )
        .bind(record.agent_id.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        if let Some((name, by)) = kept {
            sqlx::query(
                "UPDATE agents SET given_name = ?2, named_by = ?3 \
                WHERE agent_id = ?1 AND given_name IS NULL",
            )
            .bind(record.agent_id.as_str())
            .bind(name)
            .bind(by)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))
    }

    /// Forgets the names no registration will take: their Run is gone or
    /// ended, or their Agent is registered. True where there were any.
    pub async fn forget_abandoned_start_names(&self) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM agent_start_names \
            WHERE EXISTS (SELECT 1 FROM agents WHERE agents.agent_id = agent_start_names.agent_id) \
            OR NOT EXISTS ({LIVE_RUN} agent_start_names.agent_id)"
        )))
        .execute(&self.pool)
        .await
        .map(|deleted| deleted.rows_affected() > 0)
        .map_err(|error| map_sqlx("forget_abandoned_start_names", error))
    }
}

/// Names an Agent its Run has yet to register, in the caller's transaction, by
/// the rules of [`SqliteDomainStore::rename_agent`]. None where no Run will
/// register it, or where a name is taken back: there is none to go back to.
pub(crate) async fn name_planned_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    name: Option<&AgentNameInputV1>,
    by: AgentNamedByV1,
    initial: bool,
) -> Result<Option<AgentRenameV1>, DomainStoreErrorV1> {
    const OPERATION: &str = "name_planned_agent";
    let planned: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT NOT EXISTS (SELECT 1 FROM agents WHERE agent_id = ?1) AND EXISTS ({LIVE_RUN} ?1)"
    )))
    .bind(agent_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx(OPERATION, error))?;
    let Some(name) = name.filter(|_| planned) else {
        return Ok(None);
    };
    let held: Option<(String, String)> =
        sqlx::query_as("SELECT name, named_by FROM agent_start_names WHERE agent_id = ?1")
            .bind(agent_id.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
    if let Some((_, held_by)) = &held {
        if initial {
            return Ok(Some(AgentRenameV1::Named));
        }
        if by == AgentNamedByV1::Agent && held_by == AgentNamedByV1::Person.as_str() {
            return Ok(Some(AgentRenameV1::NamedByPerson));
        }
    }
    sqlx::query(
        "INSERT INTO agent_start_names (agent_id, name, named_by) VALUES (?1, ?2, ?3) \
        ON CONFLICT(agent_id) DO UPDATE SET name = excluded.name, named_by = excluded.named_by",
    )
    .bind(agent_id.as_str())
    .bind(name.as_str())
    .bind(by.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(OPERATION, error))?;
    let changed = held.is_none_or(|(held, _)| held != name.as_str());
    Ok(Some(AgentRenameV1::Renamed { changed }))
}

/// Forgets the name of a start that ended, in the caller's transaction.
pub(crate) async fn forget_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("DELETE FROM agent_start_names WHERE agent_id = ?1")
        .bind(agent_id.as_str())
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("forget_agent_start_name", error))?;
    Ok(())
}

/// Deletes the row of the Agent whose runtime close `operation_id` is, in the
/// caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_start_names WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "agent_start_name_tests.rs"]
mod tests;
