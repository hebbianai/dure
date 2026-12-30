//! Local delivery evidence for a backend-authored Message. No capability
//! leaves this read; observing an inbox is not model comprehension.

use agent_orchestration::contract::DeliveryReceipt;
use sqlx::Row;

use crate::error::{map_sqlx, serialization, storage};
use dure_app::DomainStoreErrorV1;

/// The interaction ID an `interaction_opened` Event opened, or NULL for other
/// Events and malformed JSON. Written once so the index and the query share
/// the exact expression SQLite requires (#4890).
macro_rules! opened_interaction_id {
    ($column:literal) => {
        concat!(
            "CASE WHEN json_valid(",
            $column,
            ") AND json_extract(",
            $column,
            ", '$.kind.kind') = 'interaction_opened' ",
            "THEN json_extract(",
            $column,
            ", '$.kind.interactionId') END"
        )
    };
}

/// Maps each `interaction_opened` Event in an authority to its cursor without
/// scanning the authority's Event history (#4890).
pub(crate) const CREATE_OPENED_INTERACTION_INDEX: &str = concat!(
    "CREATE INDEX IF NOT EXISTS workflow_interaction_events_opened_interaction_idx ",
    "ON workflow_interaction_events (authority_key, ",
    opened_interaction_id!("event_json"),
    ")"
);

/// Finds the deliveries recorded for one Event cursor directly instead of
/// scanning every delivery in the authority (#4890).
pub(crate) const CREATE_DELIVERY_EVENT_CURSOR_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    workflow_interaction_deliveries_event_cursor_idx \
    ON workflow_interaction_deliveries (authority_key, event_cursor)";

pub(crate) const MESSAGE_PROGRESS_SQL: &str = concat!(
    "SELECT delivery.authority_key AS authority_key, json_extract(delivery.delivery_json, '$.receipt') AS receipt, ",
    "json_extract(delivery.delivery_json, '$.observed_at_ms') AS observed, ",
    "json_extract(delivery.delivery_json, '$.acknowledged_at_ms') AS acknowledged ",
    "FROM workflow_interactions AS interaction ",
    "CROSS JOIN workflow_interaction_events AS event ",
    "INDEXED BY workflow_interaction_events_opened_interaction_idx ",
    "ON event.authority_key = interaction.authority_key ",
    "AND ",
    opened_interaction_id!("event.event_json"),
    " = ?1 ",
    "CROSS JOIN workflow_interaction_deliveries AS delivery ",
    "INDEXED BY workflow_interaction_deliveries_event_cursor_idx ",
    "ON delivery.authority_key = event.authority_key ",
    "AND delivery.event_cursor = event.cursor ",
    "WHERE interaction.interaction_id = ?1 ",
    "AND EXISTS (",
    "SELECT 1 FROM workflow_interaction_authorities AS authority ",
    "WHERE authority.authority_key = interaction.authority_key",
    ") ",
    "LIMIT 33"
);

/// Links each single-child terminal outcome ID (`message.child-result.<digest>`)
/// that was delivered inside a coalesced batch Message to that batch's
/// `interaction_id` (`message.child-results.<digest>`), so restarts, `Resting`
/// wakes, and terminal-to-Chat handoffs track every child durably (#4626).
pub(crate) const CREATE_TERMINAL_CHILD_DELIVERIES: &str =
    "CREATE TABLE IF NOT EXISTS child_result_terminal_deliveries (
    outcome_id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL
)";

#[derive(Clone, Debug, Eq, PartialEq)]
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
        let rows = sqlx::query(MESSAGE_PROGRESS_SQL)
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
    use dure_app::{
        CURRENT_STORE_SCHEMA_VERSION, DomainStore, ProjectIdV1, ProjectRecordV1, WorkspaceIdV1,
        WorkspaceRecordV1,
    };
    use sqlx::{AssertSqlSafe, Row};
    use tempfile::TempDir;

    use super::*;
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
        let defaults:(Option<String>,Option<String>,i64,i64)=sqlx::query_as(
            "INSERT INTO child_result_terminal_deliveries(outcome_id,message_id) VALUES ('legacy','legacy') RETURNING operation_id,part_json,generation,waiting"
        ).fetch_one(&migrated.pool).await.unwrap();
        assert_eq!(defaults, (None, None, 0, 0));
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

    const LEGACY_MESSAGE_PROGRESS_SQL: &str = "SELECT json_extract(delivery.delivery_json, '$.receipt') AS receipt, \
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
         LIMIT 33";

    fn delivery_json(
        receipt_id: &str,
        cursor: i64,
        participant: &str,
        state: &str,
        observed_at_ms: Option<i64>,
        acknowledged_at_ms: Option<i64>,
    ) -> String {
        serde_json::json!({
            "observed_at_ms": observed_at_ms,
            "acknowledged_at_ms": acknowledged_at_ms,
            "receipt": {
                "receiptId": receipt_id,
                "eventCursor": cursor,
                "participant": participant,
                "state": state,
            },
            "delivery_capability": "capability-worker-delivery",
            "wake_capability": "capability-worker-wake",
        })
        .to_string()
    }

    async fn seeded_history(root: &tempfile::TempDir) -> SqliteDomainStore {
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                project_id: ProjectIdV1::new("project-1").unwrap(),
                root_path: "/workspace/project".into(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();

        let mut tx = store.pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO workflow_runs (run_id, contribution_id, coordinator_agent_id, \
                 coordinator_session_id, coordinator_binding_generation, created_at_ms) \
             VALUES ('run-1', 'contrib-1', 'agent-coord', 'session-coord', 1, 1)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_tasks (task_id, run_id, schema_version, summary, instructions, \
                 state, created_at_ms, updated_at_ms) \
             VALUES ('task-1', 'run-1', 1, 'summary', 'instructions', 'dispatched', 1, 1)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        // Two Dispatches share `auth-big` (matching a workspace with many
        // agents), and a third owns `auth-other`.
        for (idx, (dispatch_id, authority_key)) in [
            ("dispatch-big-1", "auth-big"),
            ("dispatch-big-2", "auth-big"),
            ("dispatch-other", "auth-other"),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query(
                "INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, \
                     runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms) \
                 VALUES (?1, 'task-1', 'codex', 'runtime.hmux', 'target', ?2, 'starting', 1, 1)",
            )
            .bind(dispatch_id)
            .bind(i64::try_from(idx + 1).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_interaction_authorities (dispatch_id, authority_key, \
                     workspace_id, revision, interaction_capability, completion_capability, \
                     worker_endpoint_json, worker_session_json, coordinator_grant_json, \
                     coordinator_reply_capability, negotiation_idempotency_key, \
                     negotiation_digest, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 'workspace-1', 1, 'cap-int', 'cap-comp', '{}', '{}', '{}', \
                     'cap-reply', ?1, 'digest', 1, 1)",
            )
            .bind(dispatch_id)
            .bind(authority_key)
            .execute(&mut *tx)
            .await
            .unwrap();
        }

        // 4,000 filler messages, opened Events and deliveries in `auth-big`,
        // plus 200 non-opened Events.
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4000) \
             INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             SELECT 'auth-big', 'message.filler.' || n, 'dispatch-big-1', '{}' FROM numbers",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4000) \
             INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             SELECT 'auth-big', n, json_object('kind', json_object('kind', 'interaction_opened', 'interactionId', 'message.filler.' || n)) \
             FROM numbers",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4000) \
             INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
             SELECT 'auth-big', 'delivery-filler-' || n, n, \
                 json_object('observed_at_ms', n * 10, 'acknowledged_at_ms', NULL, \
                     'receipt', json_object('receiptId', 'delivery-filler-' || n, 'eventCursor', n, \
                         'participant', 'participant-worker', 'state', 'observed')) \
             FROM numbers",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS (SELECT 4001 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4200) \
             INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             SELECT 'auth-big', n, json_object('kind', json_object('kind', 'decision_answered', 'decisionId', 'decision.' || n)) \
             FROM numbers",
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        // Single acknowledged delivery in `auth-big`.
        sqlx::query(
            "INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             VALUES ('auth-big', 'message.single', 'dispatch-big-2', '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-big', 4300, '{\"kind\":{\"kind\":\"interaction_opened\",\"interactionId\":\"message.single\"}}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
             VALUES ('auth-big', 'delivery-single', 4300, ?1)",
        )
        .bind(delivery_json(
            "delivery-single",
            4300,
            "participant-a",
            "acknowledged",
            Some(100),
            Some(200),
        ))
        .execute(&mut *tx)
        .await
        .unwrap();

        // Multi-recipient message (3 deliveries in different states).
        sqlx::query(
            "INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             VALUES ('auth-big', 'message.multi', 'dispatch-big-1', '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-big', 4301, '{\"kind\":{\"kind\":\"interaction_opened\",\"interactionId\":\"message.multi\"}}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        for (receipt_id, participant, state, observed, ack) in [
            ("delivery-multi-1", "participant-a", "queued", None, None),
            (
                "delivery-multi-2",
                "participant-b",
                "observed",
                Some(300),
                None,
            ),
            (
                "delivery-multi-3",
                "participant-c",
                "acknowledged",
                Some(300),
                Some(400),
            ),
        ] {
            sqlx::query(
                "INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
                 VALUES ('auth-big', ?1, 4301, ?2)",
            )
            .bind(receipt_id)
            .bind(delivery_json(
                receipt_id,
                4301,
                participant,
                state,
                observed,
                ack,
            ))
            .execute(&mut *tx)
            .await
            .unwrap();
        }

        // Interaction whose Event is not `interaction_opened`.
        sqlx::query(
            "INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             VALUES ('auth-big', 'message.not-opened', 'dispatch-big-1', '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-big', 4302, '{\"kind\":{\"kind\":\"decision_answered\",\"interactionId\":\"message.not-opened\"}}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
             VALUES ('auth-big', 'delivery-not-opened', 4302, ?1)",
        )
        .bind(delivery_json(
            "delivery-not-opened",
            4302,
            "participant-a",
            "queued",
            None,
            None,
        ))
        .execute(&mut *tx)
        .await
        .unwrap();

        // Message in a second authority.
        sqlx::query(
            "INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             VALUES ('auth-other', 'message.other-auth', 'dispatch-other', '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-other', 1, '{\"kind\":{\"kind\":\"interaction_opened\",\"interactionId\":\"message.other-auth\"}}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
             VALUES ('auth-other', 'delivery-other', 1, ?1)",
        )
        .bind(delivery_json(
            "delivery-other",
            1,
            "participant-other",
            "observed",
            Some(500),
            None,
        ))
        .execute(&mut *tx)
        .await
        .unwrap();

        // Message with 33 deliveries (exceeds the 32-delivery cap).
        sqlx::query(
            "INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json) \
             VALUES ('auth-big', 'message.too-many', 'dispatch-big-1', '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-big', 4303, '{\"kind\":{\"kind\":\"interaction_opened\",\"interactionId\":\"message.too-many\"}}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        for idx in 1..=33_i64 {
            let receipt_id = format!("delivery-many-{idx:02}");
            sqlx::query(
                "INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json) \
                 VALUES ('auth-big', ?1, 4303, ?2)",
            )
            .bind(&receipt_id)
            .bind(delivery_json(
                &receipt_id,
                4303,
                &format!("participant-{idx}"),
                "queued",
                None,
                None,
            ))
            .execute(&mut *tx)
            .await
            .unwrap();
        }

        tx.commit().await.unwrap();
        store
    }

    async fn legacy_progress(
        store: &SqliteDomainStore,
        interaction_id: &str,
    ) -> Result<Vec<OrchestrationMessageProgressV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(LEGACY_MESSAGE_PROGRESS_SQL)
            .bind(interaction_id)
            .fetch_all(&store.pool)
            .await
            .unwrap();
        if rows.len() > 32 {
            return Err(storage(
                "orchestration_progress_limit",
                "too many deliveries for one message",
            ));
        }
        Ok(rows
            .into_iter()
            .map(|row| OrchestrationMessageProgressV1 {
                receipt: serde_json::from_str(&row.get::<String, _>("receipt")).unwrap(),
                observed_at_ms: row.get("observed"),
                acknowledged_at_ms: row.get("acknowledged"),
            })
            .collect())
    }

    fn sorted(
        mut rows: Vec<OrchestrationMessageProgressV1>,
    ) -> Vec<OrchestrationMessageProgressV1> {
        rows.sort_by(|left, right| {
            left.receipt
                .receipt_id
                .as_str()
                .cmp(right.receipt.receipt_id.as_str())
        });
        rows
    }

    #[tokio::test]
    async fn message_progress_matches_legacy_query_on_a_long_history() {
        let root = tempfile::tempdir().unwrap();
        let store = seeded_history(&root).await;

        for interaction_id in [
            "message.filler.1",
            "message.filler.2000",
            "message.filler.4000",
            "message.single",
            "message.multi",
            "message.not-opened",
            "message.other-auth",
            "message.missing",
        ] {
            let expected = sorted(legacy_progress(&store, interaction_id).await.unwrap());
            let actual = sorted(
                store
                    .orchestration_message_progress(interaction_id)
                    .await
                    .unwrap(),
            );
            assert_eq!(actual, expected, "{interaction_id}");
        }
        assert_eq!(
            store
                .orchestration_message_progress("message.multi")
                .await
                .unwrap()
                .len(),
            3
        );
        assert!(
            store
                .orchestration_message_progress("message.not-opened")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            store
                .orchestration_message_progress("message.too-many")
                .await,
            Err(DomainStoreErrorV1::Storage {
                code: "orchestration_progress_limit",
                ..
            })
        ));
        assert!(matches!(
            legacy_progress(&store, "message.too-many").await,
            Err(DomainStoreErrorV1::Storage {
                code: "orchestration_progress_limit",
                ..
            })
        ));

        // An unrelated damaged Event row neither blocks writes nor stops
        // reading progress for healthy Messages in the same authority.
        sqlx::query(
            "INSERT INTO workflow_interaction_events (authority_key, cursor, event_json) \
             VALUES ('auth-big', 4304, '{')",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store
                .orchestration_message_progress("message.single")
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn message_progress_reads_only_indexed_rows_before_and_after_analyze() {
        let root = tempfile::tempdir().unwrap();
        let store = seeded_history(&root).await;
        for analyzed in [false, true] {
            if analyzed {
                sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();
            }
            let plan: Vec<String> = sqlx::query(AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {MESSAGE_PROGRESS_SQL}"
            )))
            .bind("message.single")
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
            for expected in [
                "SEARCH interaction USING COVERING INDEX workflow_interactions_interaction_id (interaction_id=?)",
                "SEARCH event USING COVERING INDEX workflow_interaction_events_opened_interaction_idx (authority_key=? AND <expr>=?)",
                "SEARCH delivery USING INDEX workflow_interaction_deliveries_event_cursor_idx (authority_key=? AND event_cursor=?)",
                "SEARCH authority EXISTS USING COVERING INDEX sqlite_autoindex_workflow_interaction_authorities_2 (authority_key=?)",
            ] {
                assert!(
                    plan.iter().any(|step| step == expected),
                    "analyzed={analyzed}, missing {expected:?} in {plan:#?}"
                );
            }
            assert!(
                !plan.iter().any(|step| {
                    step.starts_with("SCAN ")
                        || step.contains("CO-ROUTINE")
                        || step.contains("AUTOMATIC COVERING INDEX")
                }),
                "analyzed={analyzed}, unexpected scan or materialization in {plan:#?}"
            );
        }
    }
}
