use agent_orchestration::contract::{
    BATCH_WAKE_REASON, DeliveryReceipt, QUIET_WAKE_REASON, REPLACED_WAKE_REASON,
    SUPERSEDED_WAKE_REASON, UNREAD_WAKE_REASON,
};
use sqlx::AssertSqlSafe;

use super::*;

const WITHDRAWN_WAKE_REASON: &str = "withdrawn";

pub(crate) const ADD_WAKE_HELD_AT: &str =
    "ALTER TABLE workflow_interaction_deliveries ADD COLUMN wake_held_at_ms INTEGER";

/// An unacknowledged delivery whose last wake proved that nothing was written,
/// with the exact worker Session currently bound to its Dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueuedOrchestrationWakeV1 {
    pub session: WorkflowSessionGenerationV1,
    pub delivery: DeliveryReceipt,
    pub opened_at_ms: i64,
    /// The session move time for a Work receipt, independent of later retries.
    pub held_at_ms: Option<i64>,
    /// The Message the delivery is of.
    pub interaction_id: Option<String>,
}

/// Rediscover queued wakes from SQLite on every call, including after a
/// restart. Only unacknowledged deliveries are read, through their index,
/// each with the Session of its own Event's Dispatch. A completed Dispatch
/// still qualifies: its worker can receive updates. Only the listed refusal
/// reasons qualify: they name a target that was not ready yet, not one that
/// can never take a prompt. A delivery that was read but not acknowledged
/// still qualifies, as it does for the wake claim: an acknowledgement also
/// reads the Events after its cursor. A wake that waited for the read of an
/// earlier wake is the exception, as it is for the claim: once a read
/// returned its Event, that earlier wake did what it would. Its retry window
/// opens when the message opened, or again when the Host last held its wake
/// at a provider limit (`record_held`), so time spent held does not count
/// against it. Work receipts retained past the window follow current
/// messages so that they cannot fill the entire bounded read.
pub(crate) async fn queued(
    pool: &SqlitePool,
    reason_codes: &[&str],
    queued_before_ms: i64,
    window_opened_after_ms: i64,
    limit: u32,
) -> Result<Vec<QueuedOrchestrationWakeV1>, DomainStoreErrorV1> {
    if reason_codes.is_empty() {
        return Ok(Vec::new());
    }
    let reasons = vec!["?"; reason_codes.len()].join(", ");
    let query = format!(
        "SELECT authority.worker_session_json, delivery.wake_held_at_ms,
                json_extract(delivery.delivery_json, '$.receipt') AS receipt_json,
                json_extract(event.event_json, '$.recordedAtMs') AS opened_at_ms,
                json_extract(event.event_json, '$.kind.interactionId') AS interaction_id
         FROM workflow_interaction_deliveries AS delivery
             INDEXED BY workflow_interaction_deliveries_unacknowledged
         JOIN workflow_interaction_events AS event
           ON event.authority_key = delivery.authority_key AND event.cursor = delivery.event_cursor
         JOIN workflow_interaction_authorities AS authority
           ON authority.authority_key = delivery.authority_key
          AND authority.dispatch_id = json_extract(event.event_json, '$.target.dispatchId')
         WHERE delivery.delivery_state <> 'acknowledged'
           AND json_extract(delivery.delivery_json, '$.receipt.wake.state') = 'queued_until_next_turn'
           AND json_extract(delivery.delivery_json, '$.receipt.wake.reasonCode') IN ({reasons})
           AND (json_extract(delivery.delivery_json, '$.receipt.wake.reasonCode') NOT IN (?, ?, ?, ?, ?)
                OR delivery.delivery_state = 'queued')
           AND json_extract(delivery.delivery_json, '$.receipt.wake.updatedAtMs') <= ?
           AND (MAX(json_extract(event.event_json, '$.recordedAtMs'),
                   COALESCE(delivery.wake_held_at_ms, 0)) >= ?
                OR json_extract(delivery.delivery_json, '$.receipt.wake.reasonCode') IN (?, ?))
         ORDER BY MAX(json_extract(event.event_json, '$.recordedAtMs'),
                      COALESCE(delivery.wake_held_at_ms, 0)) < ?,
                  json_extract(delivery.delivery_json, '$.receipt.wake.updatedAtMs'), delivery.event_cursor
         LIMIT ?"
    );
    // The only runtime text is one `?` placeholder per reason code; every
    // reason code is bound as a value.
    let mut statement = sqlx::query(AssertSqlSafe(query));
    for reason_code in reason_codes {
        statement = statement.bind(*reason_code);
    }
    statement
        .bind(UNREAD_WAKE_REASON)
        .bind(BATCH_WAKE_REASON)
        .bind(QUIET_WAKE_REASON)
        .bind(WORK_REBOUND_WAKE_REASON)
        .bind(WORK_CHECK_AT_REST)
        .bind(queued_before_ms)
        .bind(window_opened_after_ms)
        .bind(WORK_REBOUND_WAKE_REASON)
        .bind(WORK_CHECK_AT_REST)
        .bind(window_opened_after_ms)
        .bind(i64::from(limit))
        .fetch_all(pool)
        .await
        .map_err(|error| map_sqlx("read_queued_orchestration_wakes", error))?
        .into_iter()
        .map(|row| {
            let column = |name| {
                row.try_get::<String, _>(name).map_err(|error| {
                    storage("corrupt_queued_orchestration_wake", error.to_string())
                })
            };
            Ok(QueuedOrchestrationWakeV1 {
                session: decode_domain(
                    column("worker_session_json")?,
                    "orchestration worker Session",
                )?,
                delivery: decode_domain(column("receipt_json")?, "orchestration delivery receipt")?,
                opened_at_ms: row.try_get("opened_at_ms").map_err(|error| {
                    storage("corrupt_queued_orchestration_wake", error.to_string())
                })?,
                held_at_ms: row.try_get("wake_held_at_ms").map_err(|error| {
                    storage("corrupt_queued_orchestration_wake", error.to_string())
                })?,
                interaction_id: row.try_get("interaction_id").unwrap_or(None),
            })
        })
        .collect()
}

/// Records that the Host held this delivery's wake at a provider limit at
/// `held_at_ms`, which reopens its retry window. Never moves backwards.
pub(crate) async fn record_held(
    pool: &SqlitePool,
    authority: &AuthorityScope,
    receipt_id: &str,
    held_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let authority_key = authority_key(authority)
        .map_err(|error| map_orchestration_store("record_held_orchestration_wake", error))?;
    sqlx::query(
        "UPDATE workflow_interaction_deliveries
         SET wake_held_at_ms = MAX(COALESCE(wake_held_at_ms, 0), ?1)
         WHERE authority_key = ?2 AND receipt_id = ?3",
    )
    .bind(held_at_ms)
    .bind(authority_key)
    .bind(receipt_id)
    .execute(pool)
    .await
    .map(|_| ())
    .map_err(|error| map_sqlx("record_held_orchestration_wake", error))
}

pub(crate) const CREATE_WAKE_POLICIES: &str = "
CREATE TABLE IF NOT EXISTS agent_wake_policies (
    agent_id TEXT PRIMARY KEY,
    batch_ms INTEGER NOT NULL CHECK(batch_ms BETWEEN 30000 AND 7200000)
)";

/// One candidate per inbox. The claim rechecks unread state and snapshots
/// every delivery it covers under the store's write lock.
pub struct WakeDigest {
    pub agent_id: AgentIdV1,
    pub count: i64,
    pub due_at_ms: i64,
    pub first: QueuedOrchestrationWakeV1,
}

// Held deliveries grouped by inbox in ascending timestamp order so the caller
// can pick the oldest batched delivery that may still wake the agent (e.g.
// skipping a message from a stopped remote link while still waking for local
// messages behind it). Quiet messages count but never set a due date. A
// removed policy means an immediate flush, even across a crash while turning
// it off.
const DIGEST_ROWS: &str = "
SELECT history.agent_id, authority.authority_key, authority.dispatch_id, delivery.participant,
       authority.worker_session_json,
       json_extract(delivery.delivery_json, '$.receipt') AS receipt_json,
       json_extract(delivery.delivery_json, '$.receipt.wake.reasonCode') AS reason_code,
       json_extract(event.event_json, '$.kind.interactionId') AS interaction_id,
       json_extract(event.event_json, '$.recordedAtMs') AS recorded_at_ms,
       policy.batch_ms
FROM workflow_interaction_deliveries AS delivery
     INDEXED BY workflow_interaction_deliveries_unacknowledged
JOIN workflow_interaction_events AS event
  ON event.authority_key = delivery.authority_key AND event.cursor = delivery.event_cursor
JOIN workflow_interaction_authorities AS authority
  ON authority.authority_key = delivery.authority_key
 AND authority.dispatch_id = json_extract(event.event_json, '$.target.dispatchId')
JOIN agent_runtime_session_history AS history
  ON history.session_id = json_extract(authority.worker_session_json, '$.sessionId')
 AND history.runtime_workspace_id = json_extract(authority.worker_session_json, '$.workspaceId')
LEFT JOIN agent_wake_policies AS policy ON policy.agent_id = history.agent_id
WHERE delivery.delivery_state <> 'acknowledged' AND delivery.delivery_state = 'queued'
  AND json_extract(delivery.delivery_json,'$.receipt.wake.state') = 'queued_until_next_turn'
  AND json_extract(delivery.delivery_json,'$.receipt.wake.reasonCode') IN (?1, ?2)
  AND (?3 IS NULL OR history.agent_id = ?3)
ORDER BY history.agent_id, authority.authority_key, authority.dispatch_id, delivery.participant,
         recorded_at_ms, delivery.event_cursor";

impl crate::SqliteDomainStore {
    pub fn inbox_service(&self, hold: Option<WakeReasonCode>) -> InteractionService {
        let mut store = self.interaction_store();
        store.initial_hold = hold;
        interaction_service(store)
    }

    pub async fn wake_batch(&self, agent: &AgentIdV1) -> Result<Option<i64>, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT batch_ms FROM agent_wake_policies WHERE agent_id = ?1")
            .bind(agent.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| map_sqlx("read_wake_batch", e))
    }

    pub async fn put_wake_batch(
        &self,
        agent: &AgentIdV1,
        ms: Option<i64>,
    ) -> Result<(), DomainStoreErrorV1> {
        let query = match ms {
            Some(ms) => sqlx::query(
                "INSERT INTO agent_wake_policies VALUES (?1, ?2)
                ON CONFLICT(agent_id) DO UPDATE SET batch_ms=excluded.batch_ms",
            )
            .bind(agent.as_str())
            .bind(ms),
            None => sqlx::query("DELETE FROM agent_wake_policies WHERE agent_id=?1")
                .bind(agent.as_str()),
        };
        query
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(|e| map_sqlx("write_wake_batch", e))
    }

    pub async fn wake_digest(
        &self,
        agent: &AgentIdV1,
    ) -> Result<Option<(i64, i64)>, DomainStoreErrorV1> {
        Ok(self
            .wake_digests(Some(agent))
            .await?
            .into_iter()
            .map(|d| (d.count, d.due_at_ms))
            .reduce(|(n, a), (m, b)| (n + m, a.min(b))))
    }

    pub async fn wake_digests(
        &self,
        agent: Option<&AgentIdV1>,
    ) -> Result<Vec<WakeDigest>, DomainStoreErrorV1> {
        self.wake_digests_where(agent, |_| true).await
    }

    /// Returns one digest candidate per inbox whose oldest batched delivery
    /// satisfying `may_wake(interaction_id)` sets the due time and carries the
    /// wake claim. Inboxes where no batched delivery satisfies `may_wake` are
    /// omitted so stopped links cannot wake or block later eligible messages.
    pub async fn wake_digests_where(
        &self,
        agent: Option<&AgentIdV1>,
        mut may_wake: impl FnMut(Option<&str>) -> bool,
    ) -> Result<Vec<WakeDigest>, DomainStoreErrorV1> {
        let rows = sqlx::query(DIGEST_ROWS)
            .bind(BATCH_WAKE_REASON)
            .bind(QUIET_WAKE_REASON)
            .bind(agent.map(AgentIdV1::as_str))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| map_sqlx("read_wake_digests", e))?;
        let corrupt = |e| map_sqlx("decode_wake_digest", e);
        let mut digests = Vec::new();
        let mut current_key: Option<(String, String, String, String)> = None;
        let mut current_count: i64 = 0;
        let mut current_digest: Option<WakeDigest> = None;
        let flush =
            |digests: &mut Vec<WakeDigest>, digest: &mut Option<WakeDigest>, count: &mut i64| {
                if let Some(mut ready) = digest.take() {
                    ready.count = *count;
                    digests.push(ready);
                }
                *count = 0;
            };
        for row in rows {
            let agent_id_str: String = row.try_get("agent_id").map_err(corrupt)?;
            let authority_key: String = row.try_get("authority_key").map_err(corrupt)?;
            let dispatch_id: String = row.try_get("dispatch_id").map_err(corrupt)?;
            let participant: String = row.try_get("participant").map_err(corrupt)?;
            let key = (agent_id_str, authority_key, dispatch_id, participant);
            if current_key.as_ref() != Some(&key) {
                flush(&mut digests, &mut current_digest, &mut current_count);
                current_key = Some(key);
            }
            current_count += 1;
            if current_digest.is_some() {
                continue;
            }
            let reason_code: Option<String> = row.try_get("reason_code").map_err(corrupt)?;
            if reason_code.as_deref() != Some(BATCH_WAKE_REASON) {
                continue;
            }
            let interaction_id: Option<String> = row.try_get("interaction_id").map_err(corrupt)?;
            if !may_wake(interaction_id.as_deref()) {
                continue;
            }
            let opened_at_ms: i64 = row.try_get("recorded_at_ms").map_err(corrupt)?;
            let batch_ms: Option<i64> = row.try_get("batch_ms").map_err(corrupt)?;
            let id = current_key
                .as_ref()
                .expect("group key initialized")
                .0
                .clone();
            current_digest = Some(WakeDigest {
                agent_id: AgentIdV1::new(id)
                    .map_err(|e| storage("corrupt_orchestration_authority", e.to_string()))?,
                count: 0,
                due_at_ms: batch_ms.map_or(0, |ms| opened_at_ms.saturating_add(ms)),
                first: QueuedOrchestrationWakeV1 {
                    session: decode_domain(
                        row.try_get("worker_session_json").map_err(corrupt)?,
                        "orchestration worker Session",
                    )?,
                    delivery: decode_domain(
                        row.try_get("receipt_json").map_err(corrupt)?,
                        "orchestration delivery receipt",
                    )?,
                    opened_at_ms,
                    held_at_ms: None,
                    interaction_id,
                },
            });
        }
        flush(&mut digests, &mut current_digest, &mut current_count);
        Ok(digests)
    }

    /// Withdraw only while this agent's delivery still waits. A claim
    /// already started owns its outcome. A replay cannot rearm the wake.
    pub async fn withdraw_inbox_hold(
        &self,
        agent: &AgentIdV1,
        id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let result=sqlx::query("UPDATE workflow_interaction_deliveries AS d
            SET delivery_json=json_set(delivery_json,'$.receipt.wake.reasonCode','withdrawn')
            WHERE delivery_state <> 'acknowledged' AND delivery_state='queued'
            AND json_extract(delivery_json,'$.receipt.wake.reasonCode') IN (?1,?2)
            AND EXISTS (SELECT 1 FROM workflow_interaction_events e
            JOIN workflow_interaction_authorities a ON a.authority_key=e.authority_key
              AND a.dispatch_id=json_extract(e.event_json,'$.target.dispatchId')
            JOIN agent_runtime_session_history h ON h.session_id=json_extract(a.worker_session_json,'$.sessionId')
              AND h.runtime_workspace_id=json_extract(a.worker_session_json,'$.workspaceId')
            WHERE e.authority_key=d.authority_key AND e.cursor=d.event_cursor
              AND json_extract(e.event_json,'$.kind.interactionId')=?3 AND h.agent_id=?4)")
            .bind(BATCH_WAKE_REASON).bind(QUIET_WAKE_REASON).bind(id).bind(agent.as_str())
            .execute(&self.pool).await.map_err(|e| map_sqlx("withdraw_inbox_hold",e))?;
        Ok(result.rows_affected() > 0)
    }
}

/// One overdue `(sender, recipient, authority_key)` pile of unread
/// agent-to-agent terminal inbox deliveries, aggregated in SQL so one busy pair
/// cannot starve others (#5711).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadAgentDeliveryV1 {
    pub sender_agent_id: AgentIdV1,
    pub recipient_agent_id: AgentIdV1,
    pub authority_key: String,
    pub interaction_id: String,
    pub delivery: DeliveryReceipt,
    pub recorded_at_ms: i64,
    pub effective_since_ms: i64,
    pub batch_ms: Option<i64>,
    pub overdue_count: u64,
    pub oldest_cursor: i64,
    pub newest_cursor: i64,
}

macro_rules! json_field {
    ($col:literal, $path:literal) => {
        concat!(
            "CASE WHEN json_valid(",
            $col,
            ") THEN json_extract(",
            $col,
            ", '",
            $path,
            "') END"
        )
    };
}

// Effective wait start for one delivery: intentional `--batch` holds count
// unread age from when the digest is due (`recordedAtMs + batch_ms`). Once a
// wake triggers (or becomes uncertain) for a batching recipient, the wait
// start keeps `MIN(wake.updatedAtMs, recordedAtMs + batch_ms)` (floored at
// `recordedAtMs`) so a `TriggeredBatch` flush preserves its unread grace
// window while an immediately triggered `--urgent` wake stays at
// `recordedAtMs`.
macro_rules! effective_unread_since_sql {
    () => {
        concat!(
            "CASE
               WHEN ",
            json_field!("delivery.delivery_json", "$.receipt.wake.reasonCode"),
            " = ?3
                 THEN ",
            json_field!("event.event_json", "$.recordedAtMs"),
            " + COALESCE(policy.batch_ms, 0)
               WHEN policy.batch_ms IS NOT NULL
                    AND ",
            json_field!("delivery.delivery_json", "$.receipt.wake.state"),
            " IN ('triggered', 'uncertain')
                    AND ",
            json_field!("delivery.delivery_json", "$.receipt.wake.updatedAtMs"),
            " IS NOT NULL
                 THEN MAX(
                        ",
            json_field!("event.event_json", "$.recordedAtMs"),
            ",
                        MIN(
                          ",
            json_field!("delivery.delivery_json", "$.receipt.wake.updatedAtMs"),
            ",
                          ",
            json_field!("event.event_json", "$.recordedAtMs"),
            " + policy.batch_ms
                        )
                      )
               ELSE ",
            json_field!("event.event_json", "$.recordedAtMs"),
            "
             END"
        )
    };
}

const UNREAD_AGENT_DELIVERIES: &str = concat!(
    "WITH eligible AS (
       SELECT ",
    json_field!("interaction.record_json", "$.common.sender.agent"),
    " AS sender_agent_id,
              history.agent_id AS recipient_agent_id,
              delivery.authority_key AS authority_key,
              ",
    json_field!("event.event_json", "$.kind.interactionId"),
    " AS interaction_id,
              ",
    json_field!("delivery.delivery_json", "$.receipt"),
    " AS receipt_json,
              ",
    json_field!("event.event_json", "$.recordedAtMs"),
    " AS recorded_at_ms,
              (",
    effective_unread_since_sql!(),
    ") AS effective_since_ms,
              policy.batch_ms,
              delivery.event_cursor
       FROM workflow_interaction_deliveries AS delivery
            INDEXED BY workflow_interaction_deliveries_unacknowledged
       CROSS JOIN workflow_interaction_events AS event
         ON event.authority_key = delivery.authority_key
        AND event.cursor = delivery.event_cursor
       CROSS JOIN workflow_interaction_authorities AS authority
         ON authority.authority_key = delivery.authority_key
        AND authority.dispatch_id = ",
    json_field!("event.event_json", "$.target.dispatchId"),
    "
       CROSS JOIN workflow_interactions AS interaction
         ON interaction.authority_key = delivery.authority_key
        AND interaction.interaction_id = ",
    json_field!("event.event_json", "$.kind.interactionId"),
    "
       CROSS JOIN agent_runtime_session_history AS history
         ON history.session_id = ",
    json_field!("authority.worker_session_json", "$.sessionId"),
    "
        AND history.runtime_workspace_id = ",
    json_field!("authority.worker_session_json", "$.workspaceId"),
    "
       LEFT JOIN agent_wake_policies AS policy ON policy.agent_id = history.agent_id
       WHERE delivery.delivery_state <> 'acknowledged'
         AND delivery.delivery_state = 'queued'
         AND delivery.participant = ",
    json_field!("authority.worker_endpoint_json", "$.participant"),
    "
         AND json_valid(delivery.delivery_json)
         AND ",
    json_field!("delivery.delivery_json", "$.observed_at_ms"),
    " IS NULL
         AND ",
    json_field!("event.event_json", "$.kind.kind"),
    " = 'interaction_opened'
         AND ",
    json_field!("event.event_json", "$.recordedAtMs"),
    " >= ?1
         AND (",
    effective_unread_since_sql!(),
    ") <= ?2
         AND ",
    json_field!("event.event_json", "$.kind.interactionId"),
    " NOT GLOB 'message.unread-alert-*'
         AND ",
    json_field!("event.event_json", "$.kind.interactionId"),
    " NOT GLOB 'message.child-result.*'
         AND ",
    json_field!("event.event_json", "$.kind.interactionId"),
    " NOT GLOB 'message.child-results.*'
         AND ",
    json_field!("interaction.record_json", "$.kind"),
    " = 'message'
         AND ",
    json_field!("interaction.record_json", "$.common.sender.agent"),
    " IS NOT NULL
         AND ",
    json_field!("interaction.record_json", "$.common.sender.remote"),
    " IS NULL
         AND ",
    json_field!("interaction.record_json", "$.common.sender.origin"),
    " IS NULL
         AND (
               ",
    json_field!("interaction.record_json", "$.common.sender.replaceKey"),
    " IS NULL
               OR ",
    json_field!("interaction.record_json", "$.common.sender.replaceKey"),
    " NOT GLOB 'dure.child-request.*'
             )
         AND ",
    json_field!("interaction.record_json", "$.common.sender.agent"),
    " <> history.agent_id
         AND NOT EXISTS (
               SELECT 1 FROM agent_runtime_session_history AS other
               WHERE other.session_id = history.session_id
                 AND other.runtime_workspace_id = history.runtime_workspace_id
                 AND other.agent_id <> history.agent_id
             )
         AND (
               ",
    json_field!("delivery.delivery_json", "$.receipt.wake.reasonCode"),
    " IS NULL
               OR ",
    json_field!("delivery.delivery_json", "$.receipt.wake.reasonCode"),
    " NOT IN (?4, ?5, ?6, ?7)
             )
     ),
     ranked AS (
       SELECT sender_agent_id,
              recipient_agent_id,
              authority_key,
              interaction_id,
              receipt_json,
              recorded_at_ms,
              effective_since_ms,
              batch_ms,
              ROW_NUMBER() OVER (
                PARTITION BY sender_agent_id, recipient_agent_id, authority_key
                ORDER BY effective_since_ms, event_cursor, interaction_id
              ) AS rn,
              COUNT(*) OVER (
                PARTITION BY sender_agent_id, recipient_agent_id, authority_key
              ) AS overdue_count,
              MIN(event_cursor) OVER (
                PARTITION BY sender_agent_id, recipient_agent_id, authority_key
              ) AS oldest_cursor,
              MAX(event_cursor) OVER (
                PARTITION BY sender_agent_id, recipient_agent_id, authority_key
              ) AS newest_cursor
       FROM eligible
     )
     SELECT sender_agent_id,
            recipient_agent_id,
            authority_key,
            interaction_id,
            receipt_json,
            recorded_at_ms,
            effective_since_ms,
            batch_ms,
            overdue_count,
            oldest_cursor,
            newest_cursor
     FROM ranked
     WHERE rn = 1
     ORDER BY effective_since_ms, oldest_cursor
     LIMIT ?8"
);

impl crate::SqliteDomainStore {
    /// Overdue unread local agent-to-agent terminal inbox piles opened after
    /// `opened_after_ms` whose effective wait start is at or before
    /// `effective_before_ms`, grouped per `(sender, recipient, authority_key)`.
    /// Excludes intentional quiet, superseded, withdrawn, self-sent, remote,
    /// channel, child-request, ambiguous-session, and alert messages.
    pub async fn unread_agent_deliveries(
        &self,
        opened_after_ms: i64,
        effective_before_ms: i64,
        limit: u32,
    ) -> Result<Vec<UnreadAgentDeliveryV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(UNREAD_AGENT_DELIVERIES)
            .bind(opened_after_ms)
            .bind(effective_before_ms)
            .bind(BATCH_WAKE_REASON)
            .bind(QUIET_WAKE_REASON)
            .bind(SUPERSEDED_WAKE_REASON)
            .bind(REPLACED_WAKE_REASON)
            .bind(WITHDRAWN_WAKE_REASON)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_unread_agent_deliveries", error))?;
        let corrupt = |error| map_sqlx("decode_unread_agent_delivery", error);
        let mut results = Vec::with_capacity(rows.len());
        for row in rows {
            let sender_raw: String = row.try_get("sender_agent_id").map_err(corrupt)?;
            let recipient_raw: String = row.try_get("recipient_agent_id").map_err(corrupt)?;
            let Ok(sender_agent_id) = AgentIdV1::new(sender_raw) else {
                continue;
            };
            let Ok(recipient_agent_id) = AgentIdV1::new(recipient_raw) else {
                continue;
            };
            let receipt_json: String = row.try_get("receipt_json").map_err(corrupt)?;
            let overdue_count: i64 = row.try_get("overdue_count").map_err(corrupt)?;
            results.push(UnreadAgentDeliveryV1 {
                sender_agent_id,
                recipient_agent_id,
                authority_key: row.try_get("authority_key").map_err(corrupt)?,
                interaction_id: row.try_get("interaction_id").map_err(corrupt)?,
                delivery: decode_domain(receipt_json, "unread agent delivery receipt")?,
                recorded_at_ms: row.try_get("recorded_at_ms").map_err(corrupt)?,
                effective_since_ms: row.try_get("effective_since_ms").map_err(corrupt)?,
                batch_ms: row.try_get("batch_ms").map_err(corrupt)?,
                overdue_count: u64::try_from(overdue_count).unwrap_or(1).max(1),
                oldest_cursor: row.try_get("oldest_cursor").map_err(corrupt)?,
                newest_cursor: row.try_get("newest_cursor").map_err(corrupt)?,
            });
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use crate::SqliteDomainStore;
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    /// A store from before wake holds were recorded gains the column, so a
    /// hold can reopen a delivery's retry window.
    #[tokio::test]
    async fn schema_fifty_six_gains_the_wake_hold_column() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "ALTER TABLE workflow_interaction_deliveries DROP COLUMN wake_held_at_ms",
            "UPDATE store_metadata SET schema_version = 56",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let held: Option<i64> =
            sqlx::query_scalar("SELECT MAX(wake_held_at_ms) FROM workflow_interaction_deliveries")
                .fetch_one(&migrated.pool)
                .await
                .unwrap();
        assert_eq!(held, None);
        let authority: agent_orchestration::domain::AuthorityScope =
            serde_json::from_value(serde_json::json!({ "workspaceId": "workspace-none" })).unwrap();
        migrated
            .record_held_orchestration_wake(&authority, "delivery-none", 1)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unread_agent_deliveries_uses_indexes_without_table_scans() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let plan_sql = format!("EXPLAIN QUERY PLAN {}", super::UNREAD_AGENT_DELIVERIES);
        let rows = sqlx::query(sqlx::AssertSqlSafe(plan_sql))
            .bind(0_i64)
            .bind(1_000_000_i64)
            .bind(super::BATCH_WAKE_REASON)
            .bind(super::QUIET_WAKE_REASON)
            .bind(super::SUPERSEDED_WAKE_REASON)
            .bind(super::REPLACED_WAKE_REASON)
            .bind(super::WITHDRAWN_WAKE_REASON)
            .bind(256_i64)
            .fetch_all(&store.pool)
            .await
            .unwrap();
        let details: Vec<String> = rows
            .into_iter()
            .map(|row| sqlx::Row::get::<String, _>(&row, "detail"))
            .collect();
        assert!(
            details
                .iter()
                .any(|line| line
                    .contains("USING INDEX workflow_interaction_deliveries_unacknowledged")),
            "expected unacknowledged partial index in plan: {details:?}"
        );
        assert!(
            details.iter().all(|line| !line.starts_with("SCAN ")
                || line.contains("USING INDEX ")
                || line.contains("USING COVERING INDEX ")
                || line.starts_with("SCAN eligible")
                || line.starts_with("SCAN ranked")
                || line.starts_with("SCAN (")),
            "unexpected full table scan in unread_agent_deliveries plan: {details:?}"
        );
        store.close().await;
    }
}

#[cfg(test)]
#[tokio::test]
async fn wake_policy_survives_reopen_and_upgrades_an_existing_store() {
    use crate::SqliteDomainStore;
    use dure_app::AgentIdV1;
    let root = tempfile::TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let agent = AgentIdV1::new("agent-1").unwrap();
    let store = SqliteDomainStore::open(&path).await.unwrap();
    sqlx::query("DROP TABLE IF EXISTS agent_wake_policies")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 125")
        .execute(&store.pool)
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    store.put_wake_batch(&agent, Some(600_000)).await.unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(store.wake_batch(&agent).await.unwrap(), Some(600_000));
    store.put_wake_batch(&agent, None).await.unwrap();
    assert_eq!(store.wake_batch(&agent).await.unwrap(), None);
}
