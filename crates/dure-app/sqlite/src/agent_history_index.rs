//! An index built as Chats settle, never by scanning the store at open.
//! A timeline only appends within an epoch. Edits to tool input and notices
//! never change whether an item is a history boundary. Keep just the keys of
//! boundaries and the last key examined in each batch. The rows themselves
//! still say which history was omitted.

use dure_app::{AgentInteractionSessionIdV1, DomainStoreErrorV1};
use sqlx::SqlitePool;

use crate::error::map_sqlx;

pub(crate) const CREATE: &str = r#"
CREATE TABLE IF NOT EXISTS agent_history_index (
    interaction_session_id TEXT NOT NULL,
    timeline_epoch TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    is_boundary INTEGER NOT NULL CHECK (is_boundary IN (0, 1)),
    PRIMARY KEY (interaction_session_id, timeline_epoch, sequence),
    FOREIGN KEY (interaction_session_id, timeline_epoch, sequence)
        REFERENCES agent_timeline_rows(interaction_session_id, timeline_epoch, sequence) ON DELETE CASCADE
) WITHOUT ROWID
"#;

// Read the indexed prefix by key, then only the suffix. In particular this
// includes boundaries appended in the same transaction as SettleHistory.
pub(crate) const BOUNDARIES: &str = r#"
SELECT r.body_json FROM agent_history_index AS i
CROSS JOIN agent_timeline_rows AS r USING (interaction_session_id, timeline_epoch, sequence)
WHERE i.interaction_session_id = ?1 AND i.timeline_epoch = ?2
  AND i.is_boundary = 1 AND r.body_type = 'history_boundary'
UNION ALL
SELECT body_json FROM agent_timeline_rows
WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
  AND sequence > COALESCE((
      SELECT MAX(sequence) FROM agent_history_index
      WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
  ), 0)
  AND body_type = 'history_boundary'
"#;

// Each statement advances from the last committed batch, including one
// another connection finished. Interruption can only leave a longer suffix.
const EXTEND: &str = r#"
WITH batch AS MATERIALIZED (
    SELECT sequence, body_type IS 'history_boundary' AS is_boundary
    FROM agent_timeline_rows
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
      AND sequence > COALESCE((
          SELECT MAX(sequence) FROM agent_history_index
          WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
      ), 0)
      AND sequence <= ?3
    ORDER BY sequence LIMIT 512
)
INSERT INTO agent_history_index (interaction_session_id, timeline_epoch, sequence, is_boundary)
SELECT ?1, ?2, sequence, is_boundary FROM batch
WHERE is_boundary OR sequence = (SELECT MAX(sequence) FROM batch)
"#;

pub(crate) async fn extend(
    pool: &SqlitePool,
    id: &AgentInteractionSessionIdV1,
    epoch: &str,
    through: i64,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query(EXTEND)
        .bind(id.as_str())
        .bind(epoch)
        .bind(through)
        .execute(pool)
        .await
        .map(|result| result.rows_affected() > 0)
        .map_err(|error| map_sqlx("index_agent_history", error))
}

/// Stop at the original tail, even if the provider keeps appending. No
/// connection or writer is held from one batch to the next.
pub(crate) async fn prepare(
    store: &crate::SqliteDomainStore,
    id: &AgentInteractionSessionIdV1,
) -> Result<(), DomainStoreErrorV1> {
    let tail = sqlx::query_as::<_, (String, i64)>(
        "SELECT timeline_epoch, sequence FROM agent_timeline_rows
         WHERE interaction_session_id = ?1 AND timeline_epoch = (
             SELECT timeline_epoch FROM agent_interaction_sessions WHERE interaction_session_id = ?1
         ) ORDER BY sequence DESC LIMIT 1",
    )
    .bind(id.as_str())
    .fetch_optional(&store.pool)
    .await
    .map_err(|error| map_sqlx("read_agent_history_tail", error))?;
    if let Some((epoch, through)) = tail {
        loop {
            let writer = store.history_writer.lock().await;
            if !extend(&store.pool, id, &epoch, through).await? {
                break;
            }
            drop(writer);
            // Give waiting writers a turn even when this Chat has a long backlog.
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }
    Ok(())
}
