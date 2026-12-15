//! The registry's record that an Agent's Hmux Host generation is gone.
//!
//! The Host pass records an absence when the discovery root has no Host
//! record for the Agent's session, or records that exact generation as
//! exited. Neither comes back: Resume and rehost publish a new generation,
//! which the absence does not name. While an absence names the Agent's current
//! generation and is younger than [`AGENT_HOST_ABSENCE_HOLDS_MS`], the
//! listings that only want live runtimes leave the Agent out. After that the
//! pass lists it and reads its Host once more: a Host still gone renews the
//! absence. A healthy reading of the generation, which only a wrong verdict
//! allows, drops it. Nothing else reads it: the Agent stays open, and a person
//! sees and resumes it as before.

use dure_app::{AgentCheckpointBindingAuthorityV1, DomainStoreErrorV1};
use sqlx::sqlite::SqliteArguments;
use sqlx::{AssertSqlSafe, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::checkpoint_bindings::AUTHORITY_TABLES;
use crate::error::map_sqlx;
use crate::schema::{begin_immediate, finish_transaction};

/// How long an absence keeps its Agent out of the live listings before the
/// Host pass reads its Host again.
pub const AGENT_HOST_ABSENCE_HOLDS_MS: i64 = 24 * 60 * 60 * 1000;

pub(crate) const CREATE_ABSENCES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_runtime_host_absences (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    runtime_workspace_id TEXT NOT NULL,
    runner_principal TEXT NOT NULL,
    runner_instance TEXT NOT NULL,
    channel_epoch TEXT NOT NULL,
    host_instance_id TEXT NOT NULL,
    terminal_epoch TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('not_found', 'exited')),
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms >= 0)
)
"#;

/// What the discovery root shows of a Host generation that is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentHostVerdictV1 {
    /// No Host record for the session at all.
    NotFound,
    /// The session's record is this generation, and it exited.
    Exited,
}

impl AgentHostVerdictV1 {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Exited => "exited",
        }
    }
}

/// The Host generation columns an absence shares with the checkpoint
/// authority it was read for.
const GENERATION: [&str; 8] = [
    "session_id",
    "binding_generation",
    "runtime_workspace_id",
    "runner_principal",
    "runner_instance",
    "channel_epoch",
    "host_instance_id",
    "terminal_epoch",
];

/// SQL: the row `alias` names the Host generation of the row `other` names.
fn same_generation(alias: &str, other: &str) -> String {
    GENERATION
        .iter()
        .map(|column| format!("{alias}.{column} = {other}.{column}"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// SQL: the row `alias` belongs to the Agent bound as `?1`, and names the Host
/// generation bound as `?2` to `?9` ([`bind_generation`]).
fn is_generation(alias: &str) -> String {
    std::iter::once(format!("{alias}.agent_id = ?1"))
        .chain(
            GENERATION
                .iter()
                .zip(2..)
                .map(|(column, at)| format!("{alias}.{column} = ?{at}")),
        )
        .collect::<Vec<_>>()
        .join(" AND ")
}

type Statement<'q> = sqlx::query::Query<'q, Sqlite, SqliteArguments>;

/// Binds `authority`'s Agent and Host generation as `?1` to `?9`, in the order
/// of [`GENERATION`].
fn bind_generation<'q>(
    statement: Statement<'q>,
    authority: &'q AgentCheckpointBindingAuthorityV1,
) -> Statement<'q> {
    statement
        .bind(authority.binding.agent_id.as_str())
        .bind(&authority.binding.session_id)
        .bind(authority.binding.binding_generation)
        .bind(&authority.runtime_workspace_id)
        .bind(&authority.runner_principal)
        .bind(&authority.runner_instance)
        .bind(&authority.channel_epoch)
        .bind(&authority.host_instance_id)
        .bind(&authority.terminal_epoch)
}

/// A SQL condition on `selections`, for the listings that only want live
/// runtimes: the Agent's runtime may still run. No close is in effect for its
/// selection, and it is not archived: no absence younger than
/// [`AGENT_HOST_ABSENCE_HOLDS_MS`] names its current Host generation. `since`
/// is the parameter that binds the oldest time such an absence may have been
/// read ([`fresh_since`]).
pub(crate) fn live(since: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
         AND NOT EXISTS (SELECT 1 FROM {AUTHORITY_TABLES} \
         JOIN agent_runtime_host_absences AS absences ON absences.agent_id = sb.agent_id \
         WHERE sb.agent_id = selections.agent_id AND {} \
         AND absences.observed_at_ms >= {since})",
        same_generation("absences", "authority")
    )
}

/// The oldest time an absence still archives its Agent at `now_ms`.
pub(crate) fn fresh_since(now_ms: i64) -> i64 {
    now_ms.saturating_sub(AGENT_HOST_ABSENCE_HOLDS_MS)
}

impl SqliteDomainStore {
    /// Records that each exact Host generation is gone, read at
    /// `observed_at_ms`, in one transaction. Each archives its Agent only
    /// while the store's authority still names that generation; one that
    /// moved on since it was read is left alone. Recording a generation again
    /// renews its absence.
    pub async fn record_agent_host_absences(
        &self,
        absences: &[(&AgentCheckpointBindingAuthorityV1, AgentHostVerdictV1)],
        observed_at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        const OPERATION: &str = "record_agent_host_absences";
        if absences.is_empty() {
            return Ok(());
        }
        let statement = format!(
            "INSERT INTO agent_runtime_host_absences (agent_id, {columns}, verdict, \
             observed_at_ms) SELECT authority.agent_id, {selected}, ?10, ?11 \
             FROM {AUTHORITY_TABLES} WHERE {current} \
             ON CONFLICT (agent_id) DO UPDATE SET {updated}, verdict = excluded.verdict, \
             observed_at_ms = excluded.observed_at_ms",
            columns = GENERATION.join(", "),
            selected = GENERATION
                .map(|column| format!("authority.{column}"))
                .join(", "),
            current = is_generation("authority"),
            updated = GENERATION
                .map(|column| format!("{column} = excluded.{column}"))
                .join(", "),
        );
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        begin_immediate(&mut connection, OPERATION).await?;
        let result = async {
            for (authority, verdict) in absences {
                bind_generation(sqlx::query(AssertSqlSafe(statement.clone())), authority)
                    .bind(verdict.as_str())
                    .bind(observed_at_ms)
                    .execute(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx(OPERATION, error))?;
            }
            Ok(())
        }
        .await;
        finish_transaction(&mut connection, OPERATION, result).await
    }

    /// Drops the absences that name a Host generation the Host pass just read
    /// healthy: their verdict was wrong. It reads first and writes only when
    /// one does, so a pass of healthy Hosts writes nothing.
    pub async fn clear_agent_host_absences(
        &self,
        healthy: &[&AgentCheckpointBindingAuthorityV1],
    ) -> Result<(), DomainStoreErrorV1> {
        const OPERATION: &str = "clear_agent_host_absences";
        if healthy.is_empty() {
            return Ok(());
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        let mut wrong = Vec::new();
        for authority in healthy {
            if names_on(&mut connection, authority).await? {
                wrong.push(*authority);
            }
        }
        if wrong.is_empty() {
            return Ok(());
        }
        let statement = format!(
            "DELETE FROM agent_runtime_host_absences WHERE {}",
            is_generation("agent_runtime_host_absences")
        );
        begin_immediate(&mut connection, OPERATION).await?;
        let result = async {
            for authority in wrong {
                bind_generation(sqlx::query(AssertSqlSafe(statement.clone())), authority)
                    .execute(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx(OPERATION, error))?;
            }
            Ok(())
        }
        .await;
        finish_transaction(&mut connection, OPERATION, result).await
    }
}

/// Whether an absence names `authority`'s exact Host generation.
async fn names_on(
    connection: &mut SqliteConnection,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<bool, DomainStoreErrorV1> {
    let statement = format!(
        "SELECT EXISTS (SELECT 1 FROM agent_runtime_host_absences AS absences WHERE {})",
        is_generation("absences")
    );
    bind_generation(sqlx::query(AssertSqlSafe(statement)), authority)
        .fetch_one(&mut *connection)
        .await
        .and_then(|row| sqlx::Row::try_get::<bool, _>(&row, 0))
        .map_err(|error| map_sqlx("read_agent_host_absence", error))
}

#[cfg(test)]
mod tests {
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use crate::SqliteDomainStore;

    #[tokio::test]
    async fn schema_seventy_four_gains_host_absences() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE agent_runtime_host_absences",
            "UPDATE store_metadata SET schema_version = 74",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let absences: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_runtime_host_absences")
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
        assert_eq!(absences, 0);
    }
}
