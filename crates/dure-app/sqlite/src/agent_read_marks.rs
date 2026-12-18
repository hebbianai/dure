//! How far the person has read each Agent's results (#2056), one row per
//! Agent and turn count (`dure_app::AgentReadMarkV1`). A write only raises a
//! row; the rows of an Agent whose removal finished are deleted with it, and
//! it takes none after that.

use dure_app::{
    AgentIdV1, AgentReadMarkV1, AgentReadMarkWriteV1, DomainStoreErrorV1,
    MAX_AGENT_READ_MARK_COUNTS,
};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx};

/// `first_read_at_ms` is when the backend first took a mark in that count,
/// so the counts heard of earliest go first past
/// [`MAX_AGENT_READ_MARK_COUNTS`].
pub(crate) const CREATE_READ_MARKS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_read_marks (
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    terminal_epoch TEXT NOT NULL,
    read_through INTEGER NOT NULL CHECK (read_through >= 0),
    first_read_at_ms INTEGER NOT NULL CHECK (first_read_at_ms >= 0),
    PRIMARY KEY (agent_id, terminal_epoch)
)
"#;

/// Whether the store knows the Agent `?1` and its removal has not finished.
pub(crate) const PRESENT_AGENT: &str = "SELECT EXISTS (SELECT 1 FROM agents WHERE agent_id = ?1) \
    AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes WHERE agent_id = ?1 \
    AND json_extract(removal_json, '$.completedAtMs') IS NOT NULL)";

impl SqliteDomainStore {
    /// Every mark of each of these Agents, by Agent, oldest count first.
    pub async fn agent_read_marks(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentReadMarkV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, terminal_epoch, read_through FROM agent_read_marks \
            WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(") ORDER BY agent_id, first_read_at_ms, terminal_epoch");
        query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_read_marks", error))?
            .iter()
            .map(|row| {
                Ok(AgentReadMarkV1 {
                    agent_id: AgentIdV1::new(row.get::<String, _>("agent_id"))
                        .map_err(|error| corrupt_identifier("read mark agent", error))?,
                    terminal_epoch: row.get("terminal_epoch"),
                    read_through: u64::try_from(row.get::<i64, _>("read_through"))
                        .unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Raises `mark`'s count to `mark.read_through` unless it already reads
    /// that far, at `at_ms`; a count's first mark is kept even at turn 0. An
    /// Agent this store does not know, or whose removal finished, is refused
    /// as not found.
    pub async fn advance_agent_read_mark(
        &self,
        mark: &AgentReadMarkV1,
        at_ms: i64,
    ) -> Result<AgentReadMarkWriteV1, DomainStoreErrorV1> {
        mark.validate()?;
        if at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "atMs",
                reason: "must be nonnegative".into(),
            });
        }
        let mut transaction = self
            .begin_immediate_with_retry("advance_agent_read_mark")
            .await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(mark.agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("advance_agent_read_mark", error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: mark.agent_id.as_str().to_owned(),
            });
        }
        let before = read_through_on(&mut transaction, mark).await?;
        if let Some(held) = before.filter(|held| mark.read_through <= *held) {
            return Ok(AgentReadMarkWriteV1 {
                mark: AgentReadMarkV1 {
                    read_through: held,
                    ..mark.clone()
                },
                changed: false,
            });
        }
        let read_through = i64::try_from(mark.read_through).unwrap_or(i64::MAX);
        sqlx::query(
            "INSERT INTO agent_read_marks (agent_id, terminal_epoch, read_through, first_read_at_ms) \
            VALUES (?1, ?2, ?3, ?4) \
            ON CONFLICT(agent_id, terminal_epoch) DO UPDATE SET read_through = excluded.read_through",
        )
        .bind(mark.agent_id.as_str())
        .bind(&mark.terminal_epoch)
        .bind(read_through)
        .bind(at_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("advance_agent_read_mark", error))?;
        if before.is_none() {
            // A new count: the Agent keeps its newest ones, this one always.
            sqlx::query(
                "DELETE FROM agent_read_marks WHERE agent_id = ?1 AND terminal_epoch != ?2 \
                AND terminal_epoch NOT IN (SELECT terminal_epoch FROM agent_read_marks \
                WHERE agent_id = ?1 AND terminal_epoch != ?2 \
                ORDER BY first_read_at_ms DESC, terminal_epoch DESC LIMIT ?3)",
            )
            .bind(mark.agent_id.as_str())
            .bind(&mark.terminal_epoch)
            .bind(MAX_AGENT_READ_MARK_COUNTS - 1)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("advance_agent_read_mark", error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("advance_agent_read_mark", error))?;
        Ok(AgentReadMarkWriteV1 {
            mark: mark.clone(),
            changed: true,
        })
    }
}

/// The count's mark as stored, if it has one.
async fn read_through_on(
    connection: &mut SqliteConnection,
    mark: &AgentReadMarkV1,
) -> Result<Option<u64>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(
        "SELECT read_through FROM agent_read_marks WHERE agent_id = ?1 AND terminal_epoch = ?2",
    )
    .bind(mark.agent_id.as_str())
    .bind(&mark.terminal_epoch)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("advance_agent_read_mark", error))
    .map(|stored| stored.map(|stored| u64::try_from(stored).unwrap_or_default()))
}

/// Deletes the marks of the Agent whose runtime close `operation_id` is, in
/// the caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_read_marks WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "agent_read_mark_tests.rs"]
mod tests;
