//! Local delivery evidence for a backend-authored Message. No capability
//! leaves this read; observing an inbox is not model comprehension.

use agent_orchestration::contract::{DeliveryReceipt, OpenInteractionReceipt};
use agent_orchestration::ports::state::{IdempotencyEntry, StoredReceipt, revision_key};
use sqlx::Row;

use crate::error::{map_sqlx, serialization, storage};
use dure_app::DomainStoreErrorV1;

#[derive(Clone, Debug)]
pub struct OrchestrationMessageProgressV1 {
    pub receipt: DeliveryReceipt,
    pub observed_at_ms: Option<i64>,
    pub acknowledged_at_ms: Option<i64>,
}

impl crate::SqliteDomainStore {
    /// The exact Message and revision an open wrote. A replacement gets
    /// its own idempotency receipt but keeps the original Event and wake.
    pub async fn orchestration_message_open(
        &self,
        key: &str,
    ) -> Result<Option<OpenInteractionReceipt>, DomainStoreErrorV1> {
        let source: Option<String> = sqlx::query_scalar(
            "SELECT entry_json
             FROM (SELECT DISTINCT authority_key FROM workflow_interaction_authorities) AS authority
             JOIN workflow_interaction_idempotency AS entry
               ON entry.authority_key = authority.authority_key AND entry.operation_key = ?1",
        )
        .bind(revision_key(key))
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("message_open", error))?;
        let Some(source) = source else {
            return Ok(None);
        };
        let entry: IdempotencyEntry = super::decode_domain(source, "message open")?;
        match entry.receipt {
            StoredReceipt::Open(receipt) => Ok(Some(receipt)),
            _ => Err(storage(
                "message_open_invalid",
                "expected a Message receipt",
            )),
        }
    }

    /// One Message's committed deliveries, at most 32. For a revision,
    /// look up the original Event by the ID in its open receipt. Callers must first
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
             LEFT JOIN workflow_interaction_idempotency AS revision \
               ON revision.authority_key = authority.authority_key AND revision.operation_key = ?2 \
             JOIN workflow_interactions AS interaction \
               ON interaction.authority_key = authority.authority_key \
              AND interaction.interaction_id = COALESCE(json_extract(revision.entry_json, \
                  '$.receipt.receipt.interaction.common.id'), ?1) \
             JOIN workflow_interaction_events AS event \
               ON event.authority_key = interaction.authority_key \
              AND json_extract(event.event_json, '$.kind.kind') = 'interaction_opened' \
              AND json_extract(event.event_json, '$.kind.interactionId') = interaction.interaction_id \
             JOIN workflow_interaction_deliveries AS delivery \
               ON delivery.authority_key = event.authority_key \
              AND delivery.event_cursor = event.cursor \
             LIMIT 33",
        )
        .bind(interaction_id)
        .bind(revision_key(interaction_id))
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
}
