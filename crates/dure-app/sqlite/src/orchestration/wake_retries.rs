use agent_orchestration::contract::{DeliveryReceipt, UNREAD_WAKE_REASON};
use sqlx::AssertSqlSafe;

use super::*;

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
           AND (json_extract(delivery.delivery_json, '$.receipt.wake.reasonCode') NOT IN (?, ?, ?)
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
}
