//! How long the receipts that answer a repeated write are kept.
//!
//! A receipt answers a writer that lost the reply to a write which landed.
//! Once nothing can repeat the write, or a repeat is safe without it, the
//! receipt only takes space. The trim removes such receipts in batches bounded
//! by time. It keeps no record of its own: a trim cut short starts over and
//! finds what is left.

use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use dure_app::DomainStoreErrorV1;
use sqlx::{AssertSqlSafe, Row, SqliteConnection, SqlitePool};

use crate::agent_recovery::UNFINISHED;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::agent_runtime_transition::ACTIVE_TRANSITION;
use crate::error::map_sqlx;
use crate::schema::is_settled_at_current_schema;

/// How many of its newest provider events the current runtime of a session
/// keeps receipts for. An older event is answered without one
/// ([`outlived_its_receipt`]).
pub const KEPT_SOURCE_RECEIPTS: i64 = 256;
/// How long a client may repeat a view write it lost the reply to, such as a
/// phone that was off for days. After that the write is a stale one.
const CLIENT_VIEW_RECEIPT_KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long the newest `source_retained` runtime transition row of an Agent is
/// kept for reclamation and local diagnostics before ordinary upkeep removes it.
const RETAINED_TRANSITION_KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long older duplicate `source_retained` rows for the same Agent are kept
/// to answer any in-flight replay before ordinary upkeep removes them.
const RETAINED_DUPLICATE_KEPT_FOR: Duration = Duration::from_secs(60 * 60);

/// How long a batch goes on removing. The commit comes on top.
const BATCH_TIME: Duration = Duration::from_millis(20);
const ROWS_PER_DELETE: i64 = 50;
const STREAMS_PER_READ: i64 = 200;
const VIEW_RECEIPTS_PER_READ: i64 = 500;
const RETAINED_TRANSITIONS_PER_READ: i64 = 500;

/// Whether the provider event `sequence` of a session's current runtime is too
/// old to have a receipt, given the last one committed.
pub(crate) fn outlived_its_receipt(sequence: i64, committed_through_sequence: i64) -> bool {
    sequence <= committed_through_sequence.saturating_sub(KEPT_SOURCE_RECEIPTS)
}

/// A trim under way: where it is and what it found to remove next.
#[derive(Debug, Default)]
pub struct WriteReceiptTrim {
    /// The last provider stream looked at.
    after: StreamKey,
    streams: VecDeque<StreamKey>,
    streams_done: bool,
    view_receipts: VecDeque<i64>,
    view_receipts_done: bool,
    /// The oldest `agent_runtime_transitions` rowid scanned so far while
    /// walking backward (`ORDER BY rowid DESC`).
    retained_before_rowid: Option<i64>,
    /// Agents whose newest `source_retained` row has already been seen on this
    /// pass.
    retained_seen_agents: BTreeSet<String>,
    /// `(rowid, cutoff_ms)` pairs of spent `source_retained` rows queued for
    /// deletion.
    retained_transitions: VecDeque<(i64, i64)>,
    retained_done: bool,
}

#[derive(Clone, Debug, Default)]
struct StreamKey {
    interaction_session_id: String,
    runtime_generation: String,
    provider_epoch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteReceiptTrimStep {
    /// There may be more to remove.
    More,
    /// Everything was looked at.
    Done,
    /// The store is being upgraded, or belongs to another release.
    Paused,
}

/// Whether nothing asks for receipt `r` of stream `s` in session `i` again:
/// it is of a runtime that a replacement retired, of an agent whose current
/// runtime is effectively stopped (which keeps none, because a resume always
/// opens a new runtime generation), or of an active current runtime below its
/// newest ?4. While a transition or a close of the Agent is not settled,
/// either of its runtimes may still be the one that goes on, so none of its
/// receipts qualify. The close's first condition is its index's own.
fn spent_source_receipt() -> String {
    format!(
        "r.provider_sequence <= CASE \
             WHEN s.retired_at_ms IS NOT NULL THEN {max} \
             WHEN EXISTS ( \
                 SELECT 1 FROM agent_runtime_selections AS selections \
                 JOIN agent_runtime_closes AS closes ON {EFFECTIVE_CLOSE} \
                 WHERE selections.agent_id = i.agent_id AND closes.state = 'stopped' \
             ) THEN {max} \
             WHEN i.runtime_generation = s.runtime_generation \
                 AND i.provider_epoch = s.provider_epoch \
                 THEN s.committed_through_sequence - ?4 \
             ELSE 0 \
         END \
         AND NOT EXISTS ( \
             SELECT 1 FROM agent_runtime_transitions AS t \
             WHERE t.agent_id = i.agent_id AND t.{ACTIVE_TRANSITION} \
         ) \
         AND NOT EXISTS ( \
             SELECT 1 FROM agent_runtime_closes AS c \
             WHERE c.agent_id = i.agent_id \
               AND c.state != 'source_retained' AND c.state = 'admitted' \
         )",
        max = i64::MAX,
    )
}

/// The next streams after the key in ?1 to ?3 that still hold at least one
/// source receipt, each with whether it has a receipt to remove. Scanning the
/// receipt primary key skips drained retired streams without inspecting every
/// historical row in `agent_provider_streams`.
pub(crate) fn next_streams() -> String {
    format!(
        "SELECT s.interaction_session_id, s.runtime_generation, s.provider_epoch, EXISTS ( \
             SELECT 1 FROM agent_timeline_source_receipts AS r \
             WHERE r.interaction_session_id = s.interaction_session_id \
               AND r.runtime_generation = s.runtime_generation \
               AND r.provider_epoch = s.provider_epoch \
               AND {spent} \
         ) AS spent \
         FROM agent_timeline_source_receipts AS present \
         JOIN agent_provider_streams AS s \
             USING (interaction_session_id, runtime_generation, provider_epoch) \
         JOIN agent_interaction_sessions AS i USING (interaction_session_id) \
         WHERE (present.interaction_session_id, present.runtime_generation, present.provider_epoch) > (?1, ?2, ?3) \
         GROUP BY present.interaction_session_id, present.runtime_generation, present.provider_epoch \
         ORDER BY present.interaction_session_id, present.runtime_generation, present.provider_epoch \
         LIMIT ?5",
        spent = spent_source_receipt(),
    )
}

/// Removes the oldest receipts of the stream in ?1 to ?3, judged again here:
/// a transition may have been admitted since the stream was read.
pub(crate) fn delete_source_receipts_statement() -> String {
    format!(
        "DELETE FROM agent_timeline_source_receipts WHERE rowid IN ( \
             SELECT r.rowid FROM agent_timeline_source_receipts AS r \
             JOIN agent_provider_streams AS s \
                 USING (interaction_session_id, runtime_generation, provider_epoch) \
             JOIN agent_interaction_sessions AS i USING (interaction_session_id) \
             WHERE r.interaction_session_id = ?1 \
               AND r.runtime_generation = ?2 \
               AND r.provider_epoch = ?3 \
               AND {spent} \
             ORDER BY r.provider_sequence \
             LIMIT ?5 \
         )",
        spent = spent_source_receipt(),
    )
}

/// Removes receipts for about [`BATCH_TIME`] in one transaction. With nothing
/// at hand to remove, reads what comes next instead, without the write lock. A
/// batch that fails takes nothing with it, so the trim starts over.
pub(crate) async fn trim_batch(
    pool: &SqlitePool,
    trim: &mut WriteReceiptTrim,
    now_ms: i64,
) -> Result<WriteReceiptTrimStep, DomainStoreErrorV1> {
    let step = next_batch(pool, trim, now_ms).await;
    if step.is_err() {
        *trim = WriteReceiptTrim::default();
    }
    step
}

async fn next_batch(
    pool: &SqlitePool,
    trim: &mut WriteReceiptTrim,
    now_ms: i64,
) -> Result<WriteReceiptTrimStep, DomainStoreErrorV1> {
    let view_receipts_before =
        now_ms.saturating_sub(CLIENT_VIEW_RECEIPT_KEPT_FOR.as_millis() as i64);
    let retained_before = now_ms.saturating_sub(RETAINED_TRANSITION_KEPT_FOR.as_millis() as i64);
    let retained_duplicate_before =
        now_ms.saturating_sub(RETAINED_DUPLICATE_KEPT_FOR.as_millis() as i64);
    if trim.streams.is_empty()
        && trim.view_receipts.is_empty()
        && trim.retained_transitions.is_empty()
    {
        if !trim.streams_done {
            read_streams(pool, trim).await?;
            return Ok(WriteReceiptTrimStep::More);
        }
        if !trim.view_receipts_done {
            trim.view_receipts = read_view_receipts(pool, view_receipts_before).await?;
            if trim.view_receipts.is_empty() {
                trim.view_receipts_done = true;
            }
            return Ok(WriteReceiptTrimStep::More);
        }
        if !trim.retained_done {
            read_retained_transitions(pool, trim, retained_before, retained_duplicate_before)
                .await?;
            return Ok(
                if trim.retained_done && trim.retained_transitions.is_empty() {
                    WriteReceiptTrimStep::Done
                } else {
                    WriteReceiptTrimStep::More
                },
            );
        }
        return Ok(WriteReceiptTrimStep::Done);
    }

    if !is_checkpointed(pool).await? {
        return Ok(WriteReceiptTrimStep::More);
    }

    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("trim_write_receipts", error))?;
    if !is_settled_at_current_schema(&mut transaction).await? {
        return Ok(WriteReceiptTrimStep::Paused);
    }
    let started = Instant::now();
    while started.elapsed() < BATCH_TIME {
        if let Some(stream) = trim.streams.front() {
            if delete_source_receipts(&mut transaction, stream).await? < ROWS_PER_DELETE as u64 {
                trim.streams.pop_front();
            }
        } else if let Some(receipt) = trim.view_receipts.pop_front() {
            sqlx::query(
                "DELETE FROM client_view_write_receipts \
                 WHERE rowid = ?1 AND result_updated_at_ms < ?2",
            )
            .bind(receipt)
            .bind(view_receipts_before)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("trim_client_view_receipts", error))?;
        } else if let Some((rowid, cutoff_ms)) = trim.retained_transitions.pop_front() {
            delete_retained_transition(&mut transaction, rowid, cutoff_ms).await?;
        } else {
            break;
        }
    }
    transaction
        .commit()
        .await
        .map_err(|error| map_sqlx("trim_write_receipts", error))?;
    Ok(WriteReceiptTrimStep::More)
}

/// Copies the write-ahead log into the store as far as it can without holding
/// up a reader or writer, and says whether that was all of it. Removing rows
/// scattered over the store writes far more pages than rows. Without this wait
/// the log outgrows the store itself, and whoever commits next has to copy it.
async fn is_checkpointed(pool: &SqlitePool) -> Result<bool, DomainStoreErrorV1> {
    let (busy, logged, copied): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(PASSIVE)")
        .fetch_one(pool)
        .await
        .map_err(|error| map_sqlx("checkpoint_write_receipt_trim", error))?;
    // Busy: another connection is copying it, and the counts are not given.
    Ok(busy == 0 && copied >= logged)
}

async fn read_streams(
    pool: &SqlitePool,
    trim: &mut WriteReceiptTrim,
) -> Result<(), DomainStoreErrorV1> {
    let read = |error| map_sqlx("read_spent_source_receipts", error);
    let rows = sqlx::query(AssertSqlSafe(next_streams()))
        .bind(&trim.after.interaction_session_id)
        .bind(&trim.after.runtime_generation)
        .bind(&trim.after.provider_epoch)
        .bind(KEPT_SOURCE_RECEIPTS)
        .bind(STREAMS_PER_READ)
        .fetch_all(pool)
        .await
        .map_err(read)?;
    trim.streams_done = (rows.len() as i64) < STREAMS_PER_READ;
    for row in rows {
        trim.after = StreamKey {
            interaction_session_id: row.try_get("interaction_session_id").map_err(read)?,
            runtime_generation: row.try_get("runtime_generation").map_err(read)?,
            provider_epoch: row.try_get("provider_epoch").map_err(read)?,
        };
        if row.try_get("spent").map_err(read)? {
            trim.streams.push_back(trim.after.clone());
        }
    }
    Ok(())
}

async fn read_view_receipts(
    pool: &SqlitePool,
    before_ms: i64,
) -> Result<VecDeque<i64>, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT rowid FROM client_view_write_receipts \
         WHERE result_updated_at_ms < ?1 ORDER BY rowid LIMIT ?2",
    )
    .bind(before_ms)
    .bind(VIEW_RECEIPTS_PER_READ)
    .fetch_all(pool)
    .await
    .map(VecDeque::from)
    .map_err(|error| map_sqlx("read_spent_client_view_receipts", error))
}

async fn delete_source_receipts(
    connection: &mut SqliteConnection,
    stream: &StreamKey,
) -> Result<u64, DomainStoreErrorV1> {
    sqlx::query(AssertSqlSafe(delete_source_receipts_statement()))
        .bind(&stream.interaction_session_id)
        .bind(&stream.runtime_generation)
        .bind(&stream.provider_epoch)
        .bind(KEPT_SOURCE_RECEIPTS)
        .bind(ROWS_PER_DELETE)
        .execute(connection)
        .await
        .map(|deleted| deleted.rows_affected())
        .map_err(|error| map_sqlx("trim_source_receipts", error))
}

async fn read_retained_transitions(
    pool: &SqlitePool,
    trim: &mut WriteReceiptTrim,
    retained_before: i64,
    duplicate_before: i64,
) -> Result<(), DomainStoreErrorV1> {
    let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT rowid, agent_id, state, updated_at_ms \
         FROM agent_runtime_transitions \
         WHERE (?1 IS NULL OR rowid < ?1) \
         ORDER BY rowid DESC \
         LIMIT ?2",
    )
    .bind(trim.retained_before_rowid)
    .bind(RETAINED_TRANSITIONS_PER_READ)
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_spent_retained_transitions", error))?;
    trim.retained_done = (rows.len() as i64) < RETAINED_TRANSITIONS_PER_READ;
    for (rowid, agent_id, state, updated_at_ms) in rows {
        trim.retained_before_rowid = Some(rowid);
        if state != "source_retained" {
            continue;
        }
        let cutoff = if trim.retained_seen_agents.insert(agent_id) {
            retained_before
        } else {
            duplicate_before
        };
        if updated_at_ms < cutoff {
            trim.retained_transitions.push_back((rowid, cutoff));
        }
    }
    Ok(())
}

async fn delete_retained_transition(
    connection: &mut SqliteConnection,
    rowid: i64,
    cutoff_ms: i64,
) -> Result<u64, DomainStoreErrorV1> {
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM agent_runtime_transitions \
         WHERE rowid = ?1 \
           AND state = 'source_retained' \
           AND updated_at_ms < ?2 \
           AND NOT EXISTS ( \
               SELECT 1 FROM agent_recoveries AS r \
               WHERE r.agent_id = agent_runtime_transitions.agent_id \
                 AND {UNFINISHED} \
           ) \
           AND NOT EXISTS ( \
               SELECT 1 FROM agent_runtime_transition_requests AS req \
               WHERE req.agent_id = agent_runtime_transitions.agent_id \
                 AND json_extract(req.outcome_json, '$.operationId') = agent_runtime_transitions.operation_id \
           )"
    )))
    .bind(rowid)
    .bind(cutoff_ms)
    .execute(connection)
    .await
    .map(|deleted| deleted.rows_affected())
    .map_err(|error| map_sqlx("trim_retained_transitions", error))
}
