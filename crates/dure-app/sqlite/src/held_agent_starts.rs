//! The starts that wait for the person to trust their folder (#3460). The
//! spawn journal records that a start waits and why; it keeps only a digest of
//! the prompt, so the prompt that the start goes on with stays here, and is
//! deleted as soon as the start goes on or ends.

use dure_app::{DomainStoreErrorV1, HeldAgentStartV1, OperationIdV1};
use sqlx::Row;

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx};

pub(crate) const CREATE_HELD_STARTS: &str = r#"
CREATE TABLE IF NOT EXISTS held_agent_starts (
    operation_id TEXT PRIMARY KEY NOT NULL,
    folder TEXT NOT NULL,
    prompt TEXT,
    held_at_ms INTEGER NOT NULL CHECK (held_at_ms >= 0)
)
"#;

impl SqliteDomainStore {
    /// Keeps a start that waits. One that waits already keeps its first time.
    pub async fn hold_agent_start(
        &self,
        held: &HeldAgentStartV1,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "INSERT INTO held_agent_starts (operation_id, folder, prompt, held_at_ms) \
            VALUES (?1, ?2, ?3, ?4) ON CONFLICT(operation_id) DO UPDATE SET \
            folder = excluded.folder, prompt = excluded.prompt",
        )
        .bind(held.operation_id.as_str())
        .bind(&held.folder)
        .bind(&held.prompt)
        .bind(held.held_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("hold_agent_start", error))?;
        Ok(())
    }

    /// The starts that wait, oldest first.
    pub async fn held_agent_starts(&self) -> Result<Vec<HeldAgentStartV1>, DomainStoreErrorV1> {
        sqlx::query(
            "SELECT operation_id, folder, prompt, held_at_ms FROM held_agent_starts \
            ORDER BY held_at_ms, operation_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_held_agent_starts", error))?
        .iter()
        .map(|row| {
            Ok(HeldAgentStartV1 {
                operation_id: OperationIdV1::new(row.get::<String, _>("operation_id"))
                    .map_err(|error| corrupt_identifier("held start", error))?,
                folder: row.get("folder"),
                prompt: row.get("prompt"),
                held_at_ms: row.get("held_at_ms"),
            })
        })
        .collect()
    }

    /// Forgets a start that waits no longer, and its prompt. False where none
    /// waited.
    pub async fn release_agent_start(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let mut tx = self
            .begin_immediate_with_retry("release_agent_start")
            .await?;
        let deleted = sqlx::query("DELETE FROM held_agent_starts WHERE operation_id = ?1")
            .bind(operation_id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(|error| map_sqlx("release_agent_start", error))?;
        let released = deleted.rows_affected() > 0;
        if released {
            crate::agent_start_queue::finish_held_issue(&mut tx, operation_id).await?;
        }
        tx.commit()
            .await
            .map_err(|e| map_sqlx("release_agent_start", e))?;
        Ok(released)
    }
}

#[cfg(test)]
#[path = "held_agent_start_tests.rs"]
mod tests;
