//! An index built as Chats settle, never by scanning the store at open.
//! A timeline only appends within an epoch. Edits to tool input and notices
//! never change a boundary or a turn. Each batch keeps the boundary keys,
//! the last key examined and the newest turn by timestamp. The timeline
//! owns the actual bodies, omission reasons and item IDs.

use dure_app::{AgentInteractionBindingV1, AgentInteractionSessionIdV1, DomainStoreErrorV1};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use std::sync::{Arc, Mutex, Weak};

use crate::error::map_sqlx;

// Register under the same write lock that admits automatic turns. The last
// verified result on disk survives a canceled check or a backend restart.
#[derive(Default, Clone)]
pub(crate) struct Checks(Arc<Mutex<Vec<Weak<AgentInteractionBindingV1>>>>);

impl Checks {
    // The task owns the only strong reference, so cancellation releases
    // the gate too. Reclaim expired entries on the next registration.
    pub(crate) fn start(
        &self,
        binding: AgentInteractionBindingV1,
    ) -> Arc<AgentInteractionBindingV1> {
        let binding = Arc::new(binding);
        let mut entries = self.0.lock().expect("history checks");
        entries.retain(|entry| entry.strong_count() != 0);
        entries.push(Arc::downgrade(&binding));
        binding
    }

    pub(crate) fn contains(&self, binding: &AgentInteractionBindingV1) -> bool {
        self.0
            .lock()
            .expect("history checks")
            .iter()
            .filter_map(Weak::upgrade)
            .any(|entry| entry.same_runtime_authority(binding))
    }
}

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

pub(crate) const BATCH_SIZE: i64 = 512;

// Read the cold pages without taking the write lock. Only the sparse keys
// cross the connection boundary, never message bodies.
const READ_BATCH: &str = concat!(
    r#"
WITH batch AS MATERIALIZED (
    SELECT sequence, created_at_ms,
           CASE body_type
               WHEN 'history_boundary' THEN 'boundary'
               WHEN 'lifecycle' THEN CASE WHEN "#,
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
    ORDER BY sequence LIMIT ?4
)
SELECT sequence, kind IS 'boundary', CASE WHEN kind = 'turn' THEN created_at_ms END
FROM batch
WHERE kind = 'boundary' OR sequence = (SELECT MAX(sequence) FROM batch)
   OR (kind = 'turn' AND created_at_ms = (SELECT MAX(created_at_ms) FROM batch WHERE kind = 'turn'))
"#
);

/// Publish one batch and return the last sequence it covered.
pub(crate) async fn extend(
    pool: &SqlitePool,
    id: &AgentInteractionSessionIdV1,
    epoch: &str,
    through: i64,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let keys = sqlx::query_as::<_, (i64, bool, Option<i64>)>(READ_BATCH)
        .bind(id.as_str())
        .bind(epoch)
        .bind(through)
        .bind(BATCH_SIZE)
        .fetch_all(pool)
        .await
        .map_err(|error| map_sqlx("read_agent_history_batch", error))?;
    let Some(last) = keys.iter().map(|key| key.0).max() else {
        return Ok(None);
    };

    // Within an epoch these facts are immutable. Another recovery can have
    // committed overlapping keys in the meantime. The batch always contains
    // its last key, so reaching the tail needs no extra wait and empty read.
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
    Ok(Some(last))
}

impl crate::SqliteDomainStore {
    /// Tell background history checks that a list is making many short reads.
    /// The last reader leaving (also on cancellation) wakes them. A reader
    /// never has to wait to register its interest.
    #[must_use]
    pub fn reading_agent_list(&self) -> impl Drop {
        self.agent_lists.subscribe()
    }

    /// Background work may be queued when a list arrives. Give its slot
    /// back before waiting, and start the deadline only once it could run.
    pub async fn background_history_slot<'a>(
        &self,
        slots: &'a tokio::sync::Semaphore,
    ) -> tokio::sync::SemaphorePermit<'a> {
        use tokio::time::{Duration, Instant, timeout_at};

        let acquire = || async { slots.acquire().await.expect("history slots stay open") };
        let mut batch = acquire().await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.agent_lists.receiver_count() != 0 && Instant::now() < deadline {
            drop(batch);
            let _ = timeout_at(deadline, self.agent_lists.closed()).await;
            batch = acquire().await;
        }
        batch
    }
}

/// Stop at the original tail, even if the provider keeps appending. No
/// connection or writer is held from one batch to the next.
pub(crate) async fn prepare(
    store: &crate::SqliteDomainStore,
    id: &AgentInteractionSessionIdV1,
    tail: &dure_app::AgentTimelineCursorV1,
    background: bool,
) -> Result<(), DomainStoreErrorV1> {
    while let Some(last) = crate::schema::retry_busy_start(store.busy_retry_delays, || async {
        let _batch = if background {
            store.background_history_slot(&store.history_batches).await
        } else {
            store
                .history_batches
                .acquire()
                .await
                .expect("history slots stay open")
        };
        extend(&store.pool, id, tail.epoch.as_str(), tail.sequence).await
    })
    .await?
    {
        if last == tail.sequence {
            break;
        }
    }
    Ok(())
}

/// Seek by timeline key only. A large uncovered suffix cannot be read
/// while attaching a live provider without holding up the person's input.
pub(crate) async fn uncovered(
    connection: &mut sqlx::SqliteConnection,
    binding: &dure_app::AgentInteractionBindingV1,
    tail: &dure_app::AgentTimelineCursorV1,
) -> Result<i64, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT ?3 - COALESCE(MAX(sequence), 0) FROM agent_history_index
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(tail.epoch.as_str())
    .bind(tail.sequence)
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_agent_history_coverage", error))
}
