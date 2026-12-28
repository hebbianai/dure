//! Local delivery evidence for a backend-authored Message. No capability
//! leaves this read; observing an inbox is not model comprehension.

use agent_orchestration::contract::DeliveryReceipt;
use sqlx::Row;

use crate::error::{map_sqlx, serialization, storage};
use dure_app::DomainStoreErrorV1;

/// Links each single-child terminal outcome ID (`message.child-result.<digest>`)
/// that was delivered inside a coalesced batch Message to that batch's
/// `interaction_id` (`message.child-results.<digest>`), so restarts, `Resting`
/// wakes, and terminal-to-Chat handoffs track every child durably (#4626).
pub(crate) const CREATE_TERMINAL_CHILD_DELIVERIES: &str =
    "CREATE TABLE IF NOT EXISTS child_result_terminal_deliveries (
    outcome_id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL
)";

#[derive(Clone, Debug)]
pub struct OrchestrationMessageProgressV1 {
    pub receipt: DeliveryReceipt,
    pub observed_at_ms: Option<i64>,
    pub acknowledged_at_ms: Option<i64>,
}

impl crate::SqliteDomainStore {
    /// One Message's committed deliveries, at most 32. Callers must first
    /// establish that the person may read the message it represents.
    pub async fn orchestration_message_progress(
        &self,
        interaction_id: &str,
    ) -> Result<Vec<OrchestrationMessageProgressV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(
            "SELECT json_extract(delivery.delivery_json, '$.receipt') AS receipt, \
                    json_extract(delivery.delivery_json, '$.observed_at_ms') AS observed, \
                    json_extract(delivery.delivery_json, '$.acknowledged_at_ms') AS acknowledged \
             FROM (SELECT DISTINCT authority_key FROM workflow_interaction_authorities) AS authority \
             JOIN workflow_interactions AS interaction \
               ON interaction.authority_key = authority.authority_key \
              AND interaction.interaction_id = ?1 \
             JOIN workflow_interaction_events AS event \
               ON event.authority_key = interaction.authority_key \
              AND json_extract(event.event_json, '$.kind.kind') = 'interaction_opened' \
              AND json_extract(event.event_json, '$.kind.interactionId') = ?1 \
             JOIN workflow_interaction_deliveries AS delivery \
               ON delivery.authority_key = event.authority_key \
              AND delivery.event_cursor = event.cursor \
             LIMIT 33",
        )
        .bind(interaction_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_orchestration_message_progress", error))?;
        if rows.len() > 32 {
            return Err(storage(
                "orchestration_progress_limit",
                "too many deliveries for one message",
            ));
        }
        rows.into_iter()
            .map(|row| {
                let source: String = row
                    .try_get("receipt")
                    .map_err(|error| map_sqlx("read_message_receipt", error))?;
                Ok(OrchestrationMessageProgressV1 {
                    receipt: serde_json::from_str(&source)
                        .map_err(|error| serialization("message delivery", error))?,
                    observed_at_ms: row
                        .try_get("observed")
                        .map_err(|error| map_sqlx("read_message_observed", error))?,
                    acknowledged_at_ms: row
                        .try_get("acknowledged")
                        .map_err(|error| map_sqlx("read_message_acknowledged", error))?,
                })
            })
            .collect()
    }

    /// Records which terminal inbox Message (`message_id`) carried each
    /// single-child outcome ID (`outcome_id`).
    pub async fn record_terminal_child_deliveries(
        &self,
        entries: &[(String, String)],
    ) -> Result<(), DomainStoreErrorV1> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("write_terminal_child_deliveries", error))?;
        for (outcome_id, message_id) in entries {
            sqlx::query(
                "INSERT OR REPLACE INTO child_result_terminal_deliveries (outcome_id, message_id) \
                 VALUES (?1, ?2)",
            )
            .bind(outcome_id)
            .bind(message_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| map_sqlx("write_terminal_child_deliveries", error))?;
        }
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_terminal_child_deliveries", error))
    }

    async fn terminal_child_delivery_message_id(
        &self,
        outcome_id: &str,
    ) -> Result<Option<String>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT message_id FROM child_result_terminal_deliveries WHERE outcome_id = ?1",
        )
        .bind(outcome_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_terminal_child_delivery", error))
    }

    /// Whether a terminal parent's inbox already received this child outcome,
    /// either as its own Message or inside a coalesced batch Message (#4626).
    pub async fn terminal_child_outcome_delivered(
        &self,
        outcome_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        if !self
            .orchestration_message_progress(outcome_id)
            .await?
            .is_empty()
        {
            return Ok(true);
        }
        let Some(message_id) = self.terminal_child_delivery_message_id(outcome_id).await? else {
            return Ok(false);
        };
        Ok(!self
            .orchestration_message_progress(&message_id)
            .await?
            .is_empty())
    }

    /// Whether a terminal parent already read this child outcome in its inbox,
    /// either as its own Message or inside a coalesced batch Message (#4626).
    pub async fn terminal_child_outcome_read(
        &self,
        outcome_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        if self.orchestration_message_read(outcome_id).await? {
            return Ok(true);
        }
        let Some(message_id) = self.terminal_child_delivery_message_id(outcome_id).await? else {
            return Ok(false);
        };
        self.orchestration_message_read(&message_id).await
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use crate::SqliteDomainStore;

    #[tokio::test]
    async fn terminal_child_deliveries_survive_reopen_and_v111_migration() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let original = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE IF EXISTS child_result_terminal_deliveries",
            "UPDATE store_metadata SET schema_version = 111, min_reader_version = 111, min_writer_version = 111",
        ] {
            sqlx::query(statement)
                .execute(&original.pool)
                .await
                .unwrap();
        }
        original.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let outcome_a = "message.child-result.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
        let outcome_b = "message.child-result.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned();
        let batch = "message.child-results.cccccccccccccccccccccccccccccccc".to_owned();
        assert_eq!(
            migrated
                .terminal_child_delivery_message_id(&outcome_a)
                .await
                .unwrap(),
            None
        );
        migrated
            .record_terminal_child_deliveries(&[
                (outcome_a.clone(), batch.clone()),
                (outcome_b.clone(), batch.clone()),
            ])
            .await
            .unwrap();
        migrated.close().await;

        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            reopened
                .terminal_child_delivery_message_id(&outcome_a)
                .await
                .unwrap()
                .as_deref(),
            Some(batch.as_str())
        );
        assert_eq!(
            reopened
                .terminal_child_delivery_message_id(&outcome_b)
                .await
                .unwrap()
                .as_deref(),
            Some(batch.as_str())
        );
        // Without an actual opened inbox Message, progress/read remain false.
        assert!(
            !reopened
                .terminal_child_outcome_delivered(&outcome_a)
                .await
                .unwrap()
        );
        assert!(
            !reopened
                .terminal_child_outcome_read(&outcome_a)
                .await
                .unwrap()
        );
    }
}

impl crate::SqliteDomainStore {
    /// Race the Session's first observation in the same SQLite writer queue.
    /// Retain the Event, cursor and idempotency record. A replay after a
    /// crash can still distinguish this withdrawal from a typed message.
    pub async fn withdraw_unread_work_message(
        &self,
        interaction_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        if !interaction_id.starts_with("message.team-mention.")
            && !interaction_id.starts_with("message.team-remind.")
        {
            return Ok(false);
        }
        let failed = |error| map_sqlx("withdraw_unread_work_message", error);
        let mut tx = self.pool.begin().await.map_err(failed)?;
        let removed = sqlx::query(
            "DELETE FROM workflow_interaction_deliveries
             WHERE delivery_state = 'queued' AND (authority_key, event_cursor) IN (
                 SELECT i.authority_key, e.cursor
                 FROM (SELECT DISTINCT authority_key FROM workflow_interaction_authorities) a
                 JOIN workflow_interactions i ON i.authority_key = a.authority_key AND i.interaction_id = ?1
                 JOIN workflow_interaction_events e ON e.authority_key = i.authority_key
                 WHERE json_extract(e.event_json, '$.kind.kind') = 'interaction_opened'
                   AND json_extract(e.event_json, '$.kind.interactionId') = ?1
                   AND json_extract(i.record_json, '$.common.sender.origin.byOwner') = 1
             ) RETURNING authority_key"
        ).bind(interaction_id).fetch_all(&mut *tx).await.map_err(failed)?;
        for row in &removed {
            let key: String = row.try_get("authority_key").map_err(failed)?;
            sqlx::query(
                "UPDATE workflow_interactions SET record_json = json_set(record_json,
                 '$.common.descriptionMarkdown', 'Withdrawn in Work.')
                 WHERE authority_key = ?1 AND interaction_id = ?2",
            )
            .bind(key)
            .bind(interaction_id)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        }
        // A retry may find the retained opening event after its queued
        // delivery has already gone. Never infer this from display text.
        let withdrawn = !removed.is_empty() || sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM
             (SELECT DISTINCT authority_key FROM workflow_interaction_authorities) a
             JOIN workflow_interactions i ON i.authority_key = a.authority_key AND i.interaction_id = ?1
             JOIN workflow_interaction_events e ON e.authority_key = i.authority_key
             WHERE json_extract(e.event_json, '$.kind.kind') = 'interaction_opened'
               AND json_extract(e.event_json, '$.kind.interactionId') = ?1
               AND json_extract(i.record_json, '$.common.sender.origin.byOwner') = 1
               AND NOT EXISTS (SELECT 1 FROM workflow_interaction_deliveries d
                               WHERE d.authority_key = e.authority_key AND d.event_cursor = e.cursor))"
        ).bind(interaction_id).fetch_one(&mut *tx).await.map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(withdrawn)
    }
}
