//! An index built as Chats settle, never by scanning the store at open.
//! A timeline only appends within an epoch. Edits to tool input and notices
//! never change a boundary or a turn. Each batch keeps the boundary keys,
//! the last key examined and the newest turn by timestamp. The timeline
//! owns the actual bodies, omission reasons and item IDs.

use dure_app::{AgentInteractionSessionIdV1, DomainStoreErrorV1};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::error::map_sqlx;

pub(crate) const CREATE: &str = r#"
CREATE TABLE IF NOT EXISTS agent_history_index (
    interaction_session_id TEXT NOT NULL,
    timeline_epoch TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    is_boundary INTEGER NOT NULL CHECK (is_boundary IN (0, 1)),
    turn_at_ms INTEGER,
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

// Both the batch and the unindexed tail use the same definition of a turn.
macro_rules! turn_state {
    () => {
        "lifecycle_state IN ('turn_completed', 'turn_failed', 'turn_canceled', 'turn_started')"
    };
}

// Compare the best indexed timestamp across epochs with the uncovered
// lifecycle rows. Keep ties until the timeline itself breaks them by rowid.
pub(crate) const LATEST_TURN: &str = concat!(
    r#"
SELECT item_id FROM (
    SELECT r.item_id, r.created_at_ms, r.rowid AS position
    FROM agent_history_index AS i
    CROSS JOIN agent_timeline_rows AS r USING (interaction_session_id, timeline_epoch, sequence)
    WHERE i.interaction_session_id = ?1 AND i.turn_at_ms = (
        SELECT MAX(turn_at_ms) FROM agent_history_index WHERE interaction_session_id = ?1
    )
    UNION ALL
    SELECT item_id, created_at_ms, rowid
    FROM agent_timeline_rows AS t INDEXED BY agent_timeline_rows_lifecycle_sequence
    WHERE t.interaction_session_id = ?1 AND body_type = 'lifecycle' AND "#,
    turn_state!(),
    r#"
      AND NOT EXISTS (
          SELECT 1 FROM agent_history_index AS i
          WHERE i.interaction_session_id = ?1 AND i.timeline_epoch = t.timeline_epoch
            AND i.sequence >= t.sequence
      )
)
ORDER BY created_at_ms DESC, position DESC LIMIT 1
"#
);

// Read the cold pages without taking the write lock. Only the sparse keys
// cross the connection boundary, never message bodies.
const READ_BATCH: &str = concat!(
    r#"
WITH batch AS MATERIALIZED (
    SELECT sequence, created_at_ms,
           CASE
               -- A message cannot be a boundary or a turn. Skip parsing its
               -- text only for the exact prefix the timeline writes. Other
               -- encodings (including escaped keys) use the generated type.
               WHEN body_json GLOB '{"type":"message",*' THEN NULL
               WHEN body_type = 'history_boundary' THEN 'boundary'
               WHEN body_type = 'lifecycle' THEN CASE WHEN "#,
    turn_state!(),
    r#" THEN 'turn' END
           END AS kind
    FROM agent_timeline_rows
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
      AND sequence > COALESCE((
          SELECT MAX(sequence) FROM agent_history_index
          WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
      ), 0)
      AND sequence <= ?3
    ORDER BY sequence LIMIT 512
)
SELECT sequence, kind IS 'boundary', CASE WHEN kind = 'turn' THEN created_at_ms END
FROM batch
WHERE kind = 'boundary' OR sequence = (SELECT MAX(sequence) FROM batch)
   OR (kind = 'turn' AND created_at_ms = (SELECT MAX(created_at_ms) FROM batch WHERE kind = 'turn'))
"#
);

pub(crate) async fn extend(
    pool: &SqlitePool,
    id: &AgentInteractionSessionIdV1,
    epoch: &str,
    through: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let keys = sqlx::query_as::<_, (i64, bool, Option<i64>)>(READ_BATCH)
        .bind(id.as_str())
        .bind(epoch)
        .bind(through)
        .fetch_all(pool)
        .await
        .map_err(|error| map_sqlx("read_agent_history_batch", error))?;
    if keys.is_empty() {
        return Ok(false);
    }

    // Within an epoch these facts are immutable. Another recovery can have
    // committed overlapping keys in the meantime. Publish the entire batch
    // atomically and read again even if every key was already present.
    let mut insert = QueryBuilder::<Sqlite>::new(
        "INSERT INTO agent_history_index
         (interaction_session_id, timeline_epoch, sequence, is_boundary, turn_at_ms) ",
    );
    insert.push_values(keys, |mut row, (sequence, boundary, turn_at_ms)| {
        row.push_bind(id.as_str())
            .push_bind(epoch)
            .push_bind(sequence)
            .push_bind(boundary)
            .push_bind(turn_at_ms);
    });
    insert.push(" ON CONFLICT (interaction_session_id, timeline_epoch, sequence) DO NOTHING");
    insert
        .build()
        .execute(pool)
        .await
        .map_err(|error| map_sqlx("index_agent_history", error))?;
    Ok(true)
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
        while crate::schema::retry_busy_start(store.busy_retry_delays, || async {
            let _batch = store
                .history_batches
                .acquire()
                .await
                .expect("the store never closes the history semaphore");
            extend(&store.pool, id, &epoch, through).await
        })
        .await?
        {}
    }
    Ok(())
}
