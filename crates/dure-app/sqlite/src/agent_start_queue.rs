use dure_app::{
    AgentSpawnJournalStateV1, AgentStartQueueStore, ChildResultPolicyV1, DomainStoreErrorV1,
    DomainStoreFuture, MAX_QUEUED_AGENT_STARTS, MAX_WORKING_AGENTS_LIMIT, ProviderAccountNameV1,
    ProviderIdV1, QueueItemIdV1, QueueLimitSettingV1, QueuedStartEntryV1, QueuedStartRecordV1,
    QueuedStartRequestV1, QueuedStartWaitReasonV1, UnreadableQueuedStartV1,
};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use crate::SqliteDomainStore;
use crate::error::{corrupt_row, map_sqlx, serialization, storage};
use crate::schema::{begin_immediate, finish_transaction};

// Positions in line start at one. Zero keeps an issue for a held folder
// question outside the runnable, reorderable and removable line. Progress
// reads both until the answer consumes the assignment.
pub(crate) const CREATE_QUEUE: &str = r#"
CREATE TABLE IF NOT EXISTS agent_start_queue (
    queue_id TEXT PRIMARY KEY NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    position INTEGER NOT NULL CHECK (position >= 0),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    request_json TEXT NOT NULL,
    wait_reason_json TEXT
)
"#;

pub(crate) const CREATE_QUEUE_ORDER_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS agent_start_queue_order_idx
ON agent_start_queue (position, created_at_ms, queue_id)
"#;

pub(crate) const CREATE_QUEUE_SETTINGS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_start_queue_settings (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    max_working INTEGER CHECK (max_working IS NULL OR (max_working >= 1 AND max_working <= 32)),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
)
"#;

impl SqliteDomainStore {
    /// Adds a queued start at the back of the line, idempotently by `idempotency_key`.
    /// Returns the stored record and its 1-based ordinal position in line.
    pub async fn enqueue_agent_start(
        &self,
        queue_id: &QueueItemIdV1,
        idempotency_key: &str,
        request: &QueuedStartRequestV1,
        wait_reason: Option<&QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> Result<(QueuedStartRecordV1, usize), DomainStoreErrorV1> {
        request
            .validate()
            .map_err(|reason| DomainStoreErrorV1::InvalidRecord {
                field: "request",
                reason: reason.into(),
            })?;
        if observed_at_ms < 0 || idempotency_key.is_empty() || idempotency_key.len() > 160 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "idempotencyKey",
                reason: "invalid queue entry metadata".into(),
            });
        }
        // The preview protects admission. After that the caller asked for
        // the kind itself, even if its list changes during the wait.
        let mut normalized = std::borrow::Cow::Borrowed(request);
        let preview = if request.start_body.get("workLevel").is_some() {
            normalized.to_mut().take_level_preview()?
        } else {
            None
        };
        let request = normalized.as_ref();
        let request_json = serde_json::to_string(request)
            .map_err(|error| serialization("queued agent start", error))?;
        // Both the request and its start body are strict. The tagged wait
        // reason ignores extra fields, even on rollback. A ready entry has
        // no reason, so give just its assignment a forward-compatible kind.
        let mut wait = wait_reason
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| serialization("queued agent start wait reason", error))?;
        if let Some(issue) = &request.issue {
            let value = wait.get_or_insert_with(|| serde_json::json!({"kind":"starting"}));
            value["assignment"] = serde_json::json!(issue);
        }
        let wait_reason_json = wait.map(|value| value.to_string());

        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("enqueue_agent_start", error))?;
        begin_immediate(&mut connection, "enqueue_agent_start").await?;
        let result = async {
            if let Some(existing_entry) = by_key_on(&mut connection, idempotency_key).await? {
                let QueuedStartEntryV1::Ready(existing) = existing_entry else {
                    return Err(DomainStoreErrorV1::IdempotencyConflict {
                        reason: "queue idempotency key belongs to an unreadable entry".into(),
                    });
                };
                if !existing.request.same_caller_intent(request) {
                    return Err(DomainStoreErrorV1::IdempotencyConflict {
                        reason: "queue idempotency key was reused with different input".into(),
                    });
                }
                let ordinal = ordinal_of_on(&mut connection, &existing).await?;
                return Ok((*existing, ordinal));
            }
            if preview.is_some() {
                crate::work_levels::checked_on(&mut connection, preview).await?;
            }
            let count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM agent_start_queue WHERE position > 0")
                    .fetch_one(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("enqueue_agent_start", error))?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_QUEUED_AGENT_STARTS {
                return Err(storage(
                    "agent_start_queue_full",
                    format!("queue holds at most {MAX_QUEUED_AGENT_STARTS} waiting starts"),
                ));
            }
            let next_pos: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(position), 0) + 1 FROM agent_start_queue")
                    .fetch_one(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("enqueue_agent_start", error))?;
            sqlx::query(
                r#"INSERT INTO agent_start_queue (
                    queue_id, idempotency_key, position, created_at_ms, updated_at_ms,
                    request_json, wait_reason_json
                ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6)"#,
            )
            .bind(queue_id.as_str())
            .bind(idempotency_key)
            .bind(next_pos)
            .bind(observed_at_ms)
            .bind(&request_json)
            .bind(&wait_reason_json)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("enqueue_agent_start", error))?;
            let Some(QueuedStartEntryV1::Ready(record)) =
                by_id_on(&mut connection, queue_id).await?
            else {
                return Err(storage("agent_start_queue_missing", queue_id.to_string()));
            };
            let ordinal = ordinal_of_on(&mut connection, &record).await?;
            Ok((*record, ordinal))
        }
        .await;
        finish_transaction(&mut connection, "enqueue_agent_start", result).await
    }

    /// Legacy entries carry no assignment. Never silently drop a newer,
    /// unreadable assignment when deciding whether an issue lacks a worker.
    pub async fn queued_issue_starts(
        &self,
        repository: Option<&str>,
    ) -> Result<Vec<QueuedStartRecordV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(
            "SELECT * FROM agent_start_queue
                WHERE wait_reason_json IS NOT NULL AND
                    (NOT json_valid(wait_reason_json) OR
                    (json_type(wait_reason_json,'$.assignment') IS NOT NULL AND
                    (?1 IS NULL OR json_extract(wait_reason_json,'$.assignment.repository')=?1)))
                ORDER BY position,queue_id",
        )
        .bind(repository)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| map_sqlx("list_queued_agent_starts", e))?;
        rows.into_iter()
            .map(|row| match from_row_entry(row)? {
                QueuedStartEntryV1::Ready(item) if item.request.issue.is_some() => Ok(*item),
                _ => Err(storage(
                    "list_queued_agent_starts",
                    "unreadable queued start",
                )),
            })
            .collect()
    }

    pub async fn queued_agent_starts(&self) -> Result<Vec<QueuedStartEntryV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("list_queued_agent_starts", error))?;
        list_on(&mut connection).await
    }

    pub async fn queued_agent_start(
        &self,
        queue_id: &QueueItemIdV1,
    ) -> Result<Option<QueuedStartEntryV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_queued_agent_start", error))?;
        by_id_on(&mut connection, queue_id).await
    }

    pub async fn update_queued_agent_start_wait(
        &self,
        queue_id: &QueueItemIdV1,
        wait_reason: Option<&QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        if observed_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "observedAtMs",
                reason: "timestamp must be non-negative".into(),
            });
        }
        let wait_reason_json = wait_reason
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| serialization("queued agent start wait reason", error))?;
        let changed = sqlx::query(
            r#"UPDATE agent_start_queue SET wait_reason_json =
               CASE WHEN json_valid(wait_reason_json) AND json_type(wait_reason_json,'$.assignment')='object'
                    THEN json_set(coalesce(?2,'{"kind":"starting"}'),'$.assignment',json_extract(wait_reason_json,'$.assignment'))
                    ELSE ?2 END,
               updated_at_ms=MAX(updated_at_ms,?3) WHERE queue_id=?1 AND position > 0"#,
        )
        .bind(queue_id.as_str())
        .bind(wait_reason_json)
        .bind(observed_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("update_queued_agent_start_wait", error))?;
        Ok(changed.rows_affected() > 0)
    }

    /// Moves `queue_id` up one place (or to the front when `to_front` is true),
    /// returning the updated ordered line while keeping unreadable rows in place.
    pub async fn reorder_queued_agent_start(
        &self,
        queue_id: &QueueItemIdV1,
        to_front: bool,
        observed_at_ms: i64,
    ) -> Result<Vec<QueuedStartEntryV1>, DomainStoreErrorV1> {
        if observed_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "observedAtMs",
                reason: "timestamp must be non-negative".into(),
            });
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("reorder_queued_agent_start", error))?;
        begin_immediate(&mut connection, "reorder_queued_agent_start").await?;
        let result = async {
            let mut items = list_on(&mut connection).await?;
            let Some(index) = items.iter().position(|item| item.queue_id() == queue_id) else {
                return Err(DomainStoreErrorV1::NotFound {
                    entity: "queued_agent_start",
                    id: queue_id.to_string(),
                });
            };
            if index > 0 {
                if to_front {
                    let moved = items.remove(index);
                    items.insert(0, moved);
                } else {
                    items.swap(index - 1, index);
                }
                for (offset, item) in items.iter_mut().enumerate() {
                    let position = i64::try_from(offset + 1).unwrap_or(i64::MAX);
                    let touched = item.position() != position;
                    item.set_position(position);
                    if touched {
                        let updated_at_ms = item.updated_at_ms().max(observed_at_ms);
                        item.set_updated_at_ms(updated_at_ms);
                        sqlx::query(
                            "UPDATE agent_start_queue SET position = ?2, updated_at_ms = ?3 WHERE queue_id = ?1",
                        )
                        .bind(item.queue_id().as_str())
                        .bind(position)
                        .bind(updated_at_ms)
                        .execute(&mut *connection)
                        .await
                        .map_err(|error| map_sqlx("reorder_queued_agent_start", error))?;
                    }
                }
            }
            Ok(items)
        }
        .await;
        finish_transaction(&mut connection, "reorder_queued_agent_start", result).await
    }

    pub async fn remove_queued_agent_start(
        &self,
        queue_id: &QueueItemIdV1,
    ) -> Result<Option<QueuedStartEntryV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("remove_queued_agent_start", error))?;
        begin_immediate(&mut connection, "remove_queued_agent_start").await?;
        let result = async {
            let existing = by_id_on(&mut connection, queue_id).await?;
            if let Some(entry) = &existing {
                sqlx::query("DELETE FROM agent_start_queue WHERE queue_id = ?1")
                    .bind(queue_id.as_str())
                    .execute(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("remove_queued_agent_start", error))?;
                let key = match entry {
                    QueuedStartEntryV1::Ready(item) => &item.idempotency_key,
                    QueuedStartEntryV1::Unreadable(item) => &item.idempotency_key,
                };
                forget_removed_hand_off(&mut connection, key).await?;
            }
            Ok(existing)
        }
        .await;
        finish_transaction(&mut connection, "remove_queued_agent_start", result).await
    }

    pub async fn agent_start_queue_limit(
        &self,
    ) -> Result<Option<QueueLimitSettingV1>, DomainStoreErrorV1> {
        let row = sqlx::query(
            "SELECT max_working, updated_at_ms FROM agent_start_queue_settings WHERE singleton = 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_start_queue_limit", error))?;
        row.map(|row| {
            let max_working: Option<i64> = row
                .try_get("max_working")
                .map_err(|error| corrupt_row("agent_start_queue_settings", error))?;
            let max_working = max_working
                .map(|value| {
                    u32::try_from(value)
                        .ok()
                        .filter(|v| (1..=MAX_WORKING_AGENTS_LIMIT).contains(v))
                        .ok_or_else(|| {
                            storage("corrupt_integer", "agent_start_queue_settings.max_working")
                        })
                })
                .transpose()?;
            Ok(QueueLimitSettingV1 {
                max_working,
                updated_at_ms: row
                    .try_get("updated_at_ms")
                    .map_err(|error| corrupt_row("agent_start_queue_settings", error))?,
            })
        })
        .transpose()
    }

    pub async fn set_agent_start_queue_limit(
        &self,
        max_working: Option<u32>,
        observed_at_ms: i64,
    ) -> Result<QueueLimitSettingV1, DomainStoreErrorV1> {
        if observed_at_ms < 0
            || max_working.is_some_and(|v| !(1..=MAX_WORKING_AGENTS_LIMIT).contains(&v))
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "maxWorking",
                reason: "maxWorking must be between 1 and 32, or null for Auto".into(),
            });
        }
        sqlx::query(
            r#"INSERT INTO agent_start_queue_settings (singleton, max_working, updated_at_ms)
            VALUES (1, ?1, ?2)
            ON CONFLICT(singleton) DO UPDATE SET
                max_working = excluded.max_working,
                updated_at_ms = MAX(agent_start_queue_settings.updated_at_ms, excluded.updated_at_ms)"#,
        )
        .bind(max_working.map(i64::from))
        .bind(observed_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("set_agent_start_queue_limit", error))?;
        Ok(self
            .agent_start_queue_limit()
            .await?
            .unwrap_or(QueueLimitSettingV1 {
                max_working,
                updated_at_ms: observed_at_ms,
            }))
    }
}

impl AgentStartQueueStore for SqliteDomainStore {
    fn recorded_work_level<'a>(
        &'a self,
        operation: &'a dure_app::OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::WorkLevelStartV1>> {
        Box::pin(SqliteDomainStore::recorded_work_level(self, operation))
    }

    fn enqueue_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        idempotency_key: &'a str,
        request: &'a QueuedStartRequestV1,
        wait_reason: Option<&'a QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, (QueuedStartRecordV1, usize)> {
        Box::pin(SqliteDomainStore::enqueue_agent_start(
            self,
            queue_id,
            idempotency_key,
            request,
            wait_reason,
            observed_at_ms,
        ))
    }

    fn queued_agent_starts(&self) -> DomainStoreFuture<'_, Vec<QueuedStartEntryV1>> {
        Box::pin(SqliteDomainStore::queued_agent_starts(self))
    }

    fn queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
    ) -> DomainStoreFuture<'a, Option<QueuedStartEntryV1>> {
        Box::pin(SqliteDomainStore::queued_agent_start(self, queue_id))
    }

    fn update_queued_agent_start_wait<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        wait_reason: Option<&'a QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(SqliteDomainStore::update_queued_agent_start_wait(
            self,
            queue_id,
            wait_reason,
            observed_at_ms,
        ))
    }

    fn reorder_queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        to_front: bool,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Vec<QueuedStartEntryV1>> {
        Box::pin(SqliteDomainStore::reorder_queued_agent_start(
            self,
            queue_id,
            to_front,
            observed_at_ms,
        ))
    }

    fn finish_queued_agent_start<'a>(
        &'a self,
        item: &'a QueuedStartRecordV1,
        receipt: &'a dure_app::AgentSpawnJournalReceiptV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(async move {
            let Some(issue) = &item.request.issue else {
                return self
                    .remove_queued_agent_start(&item.queue_id)
                    .await
                    .map(|_| ());
            };
            // Delete and claim together. A crash before commit leaves the item
            // for receipt reconciliation. Replaying after commit changes nothing.
            let mut tx = self
                .begin_immediate_with_retry("finish_queued_agent_start")
                .await?;
            // Only a folder question takes a retryable start off the queue.
            // Associate it by operation, including when a retry used a new key.
            let parked = receipt.state == AgentSpawnJournalStateV1::RetryRequired;
            if parked {
                let wait = serde_json::json!({
                    "kind":"folder_unavailable", "trustRequired":true,
                    "heldOperationId":receipt.operation_id, "assignment":issue
                });
                let changed = sqlx::query(
                    "UPDATE agent_start_queue SET position=0, wait_reason_json=?4
                     WHERE queue_id=?1 AND position > 0
                       AND json_extract(wait_reason_json,'$.assignment.issue')=?2
                       AND json_extract(wait_reason_json,'$.assignment.repository')=?3
                       AND EXISTS (SELECT 1 FROM held_agent_starts WHERE operation_id=?5)",
                )
                .bind(item.queue_id.as_str())
                .bind(&issue.issue)
                .bind(&issue.repository)
                .bind(wait.to_string())
                .bind(receipt.operation_id.as_str())
                .execute(&mut *tx)
                .await
                .map_err(|e| map_sqlx("finish_queued_agent_start", e))?;
                if changed.rows_affected() == 1 {
                    return tx
                        .commit()
                        .await
                        .map_err(|e| map_sqlx("finish_queued_agent_start", e));
                }
            }
            let removed = sqlx::query(
                "DELETE FROM agent_start_queue WHERE queue_id=?1 AND position > 0
                    AND json_extract(wait_reason_json,'$.assignment.issue')=?2
                    AND json_extract(wait_reason_json,'$.assignment.repository')=?3",
            )
            .bind(item.queue_id.as_str())
            .bind(&issue.issue)
            .bind(&issue.repository)
            .execute(&mut *tx)
            .await
            .map_err(|e| map_sqlx("finish_queued_agent_start", e))?;
            if removed.rows_affected() == 1 {
                forget_removed_hand_off(&mut tx, &item.idempotency_key).await?;
                if parked {
                    // A fast answer may have released the hold before we got the write lock.
                    claim_answered_start(&mut tx, issue, &receipt.operation_id).await?;
                } else {
                    crate::work_claims::claim_started_issue(&mut tx, issue, receipt).await?;
                }
            }
            tx.commit()
                .await
                .map_err(|e| map_sqlx("finish_queued_agent_start", e))
        })
    }

    fn remove_queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
    ) -> DomainStoreFuture<'a, Option<QueuedStartEntryV1>> {
        Box::pin(SqliteDomainStore::remove_queued_agent_start(self, queue_id))
    }

    fn agent_start_queue_limit(&self) -> DomainStoreFuture<'_, Option<QueueLimitSettingV1>> {
        Box::pin(SqliteDomainStore::agent_start_queue_limit(self))
    }

    fn set_agent_start_queue_limit(
        &self,
        max_working: Option<u32>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'_, QueueLimitSettingV1> {
        Box::pin(SqliteDomainStore::set_agent_start_queue_limit(
            self,
            max_working,
            observed_at_ms,
        ))
    }

    fn put_queued_child_result_policy<'a>(
        &'a self,
        policy: &'a ChildResultPolicyV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(SqliteDomainStore::put_child_result_policy(self, policy))
    }

    fn queued_provider_account_names<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<ProviderAccountNameV1>> {
        Box::pin(SqliteDomainStore::provider_account_names(self, provider_id))
    }
}

/// The caller's removal deliberately kept this reservation while the start
/// was queued. Release it in the same transaction that takes the start out.
async fn forget_removed_hand_off(
    connection: &mut SqliteConnection,
    key: &str,
) -> Result<(), DomainStoreErrorV1> {
    use crate::agent_runtime_removal::completed_removal_predicate;
    sqlx::query(concat!(
        "DELETE FROM agent_hand_offs WHERE request_key = ?1 AND agent_id IN ",
        "(SELECT agent_id FROM agent_runtime_closes WHERE ",
        completed_removal_predicate!("removal_json"),
        ")"
    ))
    .bind(key)
    .execute(connection)
    .await
    .map_err(|e| map_sqlx("forget_removed_hand_off", e))?;
    Ok(())
}

pub(crate) async fn finish_held_issue(
    connection: &mut SqliteConnection,
    operation_id: &dure_app::OperationIdV1,
) -> Result<(), DomainStoreErrorV1> {
    let assignment: Option<(String, String)> = sqlx::query_as(
        "DELETE FROM agent_start_queue WHERE position=0
         AND json_extract(wait_reason_json,'$.heldOperationId')=?1
         RETURNING idempotency_key, json_extract(wait_reason_json,'$.assignment')",
    )
    .bind(operation_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|e| map_sqlx("finish_queued_agent_start", e))?;
    if let Some((key, assignment)) = assignment {
        forget_removed_hand_off(connection, &key).await?;
        let issue =
            serde_json::from_str(&assignment).map_err(|e| serialization("queued issue", e))?;
        claim_answered_start(connection, &issue, operation_id).await?;
    }
    Ok(())
}

async fn claim_answered_start(
    connection: &mut SqliteConnection,
    issue: &dure_app::QueuedIssueV1,
    operation_id: &dure_app::OperationIdV1,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(receipt) =
        crate::agent_spawn::validated_receipt_by_operation(connection, operation_id).await?
    {
        crate::work_claims::claim_started_issue(connection, issue, &receipt).await?;
    }
    Ok(())
}

async fn list_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<QueuedStartEntryV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        "SELECT * FROM agent_start_queue WHERE position > 0 ORDER BY position ASC, created_at_ms ASC, queue_id ASC",
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("list_queued_agent_starts", error))?;
    Ok(rows
        .into_iter()
        .filter_map(|row| from_row_entry(row).ok())
        .collect())
}

async fn by_id_on(
    connection: &mut SqliteConnection,
    queue_id: &QueueItemIdV1,
) -> Result<Option<QueuedStartEntryV1>, DomainStoreErrorV1> {
    sqlx::query("SELECT * FROM agent_start_queue WHERE queue_id = ?1 AND position > 0")
        .bind(queue_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_queued_agent_start", error))?
        .map(from_row_entry)
        .transpose()
}

async fn by_key_on(
    connection: &mut SqliteConnection,
    idempotency_key: &str,
) -> Result<Option<QueuedStartEntryV1>, DomainStoreErrorV1> {
    sqlx::query("SELECT * FROM agent_start_queue WHERE idempotency_key = ?1")
        .bind(idempotency_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_queued_agent_start_by_key", error))?
        .map(from_row_entry)
        .transpose()
}

async fn ordinal_of_on(
    connection: &mut SqliteConnection,
    record: &QueuedStartRecordV1,
) -> Result<usize, DomainStoreErrorV1> {
    let ahead: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM agent_start_queue
        WHERE position > 0 AND (position < ?1
           OR (position = ?1 AND created_at_ms < ?2)
           OR (position = ?1 AND created_at_ms = ?2 AND queue_id < ?3))"#,
    )
    .bind(record.position)
    .bind(record.created_at_ms)
    .bind(record.queue_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("ordinal_queued_agent_start", error))?;
    Ok(usize::try_from(ahead).unwrap_or(0).saturating_add(1))
}

fn best_effort_title(request_json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(request_json)
        .ok()
        .and_then(|v| v["title"].as_str().map(str::to_owned))
        .map(|raw| {
            raw.chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect::<String>()
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Queued start".into())
}

fn from_row_entry(row: SqliteRow) -> Result<QueuedStartEntryV1, DomainStoreErrorV1> {
    let read_err = |error| corrupt_row("agent_start_queue", error);
    let queue_id = QueueItemIdV1::new(row.try_get::<String, _>("queue_id").map_err(read_err)?)
        .map_err(|reason| DomainStoreErrorV1::InvalidRecord {
            field: "queue_id",
            reason: reason.into(),
        })?;
    let idempotency_key: String = row.try_get("idempotency_key").map_err(read_err)?;
    let position: i64 = row.try_get("position").map_err(read_err)?;
    let created_at_ms: i64 = row.try_get("created_at_ms").map_err(read_err)?;
    let updated_at_ms: i64 = row.try_get("updated_at_ms").map_err(read_err)?;
    let request_json: String = row.try_get("request_json").map_err(read_err)?;
    let parsed_request = serde_json::from_str::<QueuedStartRequestV1>(&request_json)
        .ok()
        .filter(|request| request.validate().is_ok());
    let unreadable = || {
        QueuedStartEntryV1::Unreadable(UnreadableQueuedStartV1 {
            queue_id: queue_id.clone(),
            idempotency_key: idempotency_key.clone(),
            position,
            created_at_ms,
            updated_at_ms,
            title: best_effort_title(&request_json),
        })
    };
    let Some(mut request) = parsed_request else {
        return Ok(unreadable());
    };
    let wait_reason = match row
        .try_get::<Option<String>, _>("wait_reason_json")
        .map_err(read_err)?
    {
        None => None,
        Some(source) => {
            let mut wait = serde_json::from_str::<serde_json::Value>(&source).unwrap_or_default();
            if let Some(assignment) = wait.get_mut("assignment") {
                let Ok(issue) = serde_json::from_value(assignment.take()) else {
                    return Ok(unreadable());
                };
                request.issue = Some(issue);
            }
            if request.issue.is_some() && wait["kind"] == "starting" {
                None
            } else {
                Some(serde_json::from_value(wait).unwrap_or(QueuedStartWaitReasonV1::Unknown))
            }
        }
    };
    Ok(QueuedStartEntryV1::Ready(Box::new(QueuedStartRecordV1 {
        queue_id,
        idempotency_key,
        position,
        created_at_ms,
        updated_at_ms,
        request,
        wait_reason,
    })))
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AGENT_START_QUEUE_SCHEMA_VERSION_V1, QueueItemIdV1, QueuedStartEntryV1,
        QueuedStartRequestV1, QueuedStartSourceV1, QueuedStartWaitReasonV1,
    };
    use serde_json::json;

    use crate::SqliteDomainStore;

    #[tokio::test]
    async fn work_level_queue_checks_the_preview_only_on_admission_and_replays_after_reopen() {
        use dure_app::{DomainStoreErrorV1, WorkLevelChangeV1, WorkLevelEditV1, WorkLevelV1};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let id = QueueItemIdV1::new("queue-kind").unwrap();
        let mut request = sample_request("level");
        request.start_body["providerId"] = json!("auto");
        request.start_body["workLevel"] =
            json!({"kind":"medium","levelRevision":0,"providerId":"codex"});
        request.start_body["effort"] = json!("high");
        let edit = |level, expected_revision| WorkLevelEditV1 {
            schema_version: 1,
            level,
            expected_revision,
            change: WorkLevelChangeV1::Set { choices: vec![] },
        };
        store
            .edit_work_level(&edit(WorkLevelV1::Easy, 0))
            .await
            .unwrap();
        let (first, _) = store
            .enqueue_agent_start(&id, "key-level", &request, None, 1)
            .await
            .unwrap();
        assert_eq!(
            first.request.start_body["workLevel"],
            json!({"kind":"medium","providerId":"codex"})
        );
        assert_eq!(first.request.start_body["effort"], "high");
        store
            .edit_work_level(&edit(WorkLevelV1::Medium, 1))
            .await
            .unwrap();
        drop(store);
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let (again, _) = store
            .enqueue_agent_start(&id, "key-level", &request, None, 2)
            .await
            .unwrap();
        assert_eq!(first, again);
        let other = QueueItemIdV1::new("queue-other").unwrap();
        request.start_body["idempotencyKey"] = json!("key-other");
        assert!(matches!(
            store
                .enqueue_agent_start(&other, "key-other", &request, None, 3)
                .await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
        assert!(store.queued_agent_start(&other).await.unwrap().is_none());
        request.start_body["idempotencyKey"] = json!("key-level");
        for field in ["kind", "providerId"] {
            let mut changed = request.clone();
            changed.start_body["workLevel"][field] =
                json!(if field == "kind" { "hard" } else { "claude" });
            assert!(matches!(
                store
                    .enqueue_agent_start(&id, "key-level", &changed, None, 4)
                    .await,
                Err(DomainStoreErrorV1::IdempotencyConflict { .. })
            ));
        }
        request.start_body["workLevel"]
            .as_object_mut()
            .unwrap()
            .remove("levelRevision");
        assert_eq!(
            store
                .enqueue_agent_start(&id, "key-level", &request, None, 5)
                .await
                .unwrap()
                .0,
            first
        );
        request.start_body["effort"] = json!("medium");
        assert!(matches!(
            store
                .enqueue_agent_start(&id, "key-level", &request, None, 6)
                .await,
            Err(DomainStoreErrorV1::IdempotencyConflict { .. })
        ));
    }

    fn sample_request(title: &str) -> QueuedStartRequestV1 {
        QueuedStartRequestV1 {
            issue: None,
            schema_version: AGENT_START_QUEUE_SCHEMA_VERSION_V1,
            start_body: json!({
                "schemaVersion": 1,
                "idempotencyKey": format!("key-{title}"),
                "note": title,
                "place": { "kind": "no_project" },
                "providerId": "claude",
                "permissionOverride": "require_approvals"
            }),
            permission_inherited: false,
            source: QueuedStartSourceV1::DesktopOrCli,
            title: title.into(),
            project_name: Some("dure".into()),
            account_name: None,
            notify: None,
            no_recovery: false,
            ephemeral: false,
            memory_only: false,
            hand_off: None,
            schedule: false,
        }
    }

    #[tokio::test]
    async fn queued_issue_survives_reopen_without_changing_the_old_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let id = QueueItemIdV1::new("queue-test").unwrap();
        assert_eq!(
            dure_app::DomainStore::schema_info(&store).schema_version,
            dure_app::CURRENT_STORE_SCHEMA_VERSION
        );
        let mut request = sample_request("task");
        let old = request.clone();
        request.issue = Some(
            dure_app::QueuedIssueV1 {
                repository: "/repo/.git".into(),
                issue: "5212".into(),
            }
            .into(),
        );
        store
            .enqueue_agent_start(&id, "key", &request, None, 1)
            .await
            .unwrap();
        let stored: String = sqlx::query_scalar("SELECT request_json FROM agent_start_queue")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(stored, serde_json::to_string(&old).unwrap());
        assert_eq!(
            serde_json::from_str::<QueuedStartRequestV1>(&stored).unwrap(),
            old
        );
        dure_app::QueuedStartCoreV1::parse(&old.start_body).unwrap();
        let ready: String = sqlx::query_scalar("SELECT wait_reason_json FROM agent_start_queue")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<QueuedStartWaitReasonV1>(&ready).unwrap(),
            QueuedStartWaitReasonV1::Unknown
        );
        let busy = QueuedStartWaitReasonV1::ComputerBusy {
            working_agents: 1,
            max_working: 1,
            load_critical: false,
            memory_critical: false,
        };
        store
            .update_queued_agent_start_wait(&id, Some(&busy), 2)
            .await
            .unwrap();
        let raw: String = sqlx::query_scalar("SELECT wait_reason_json FROM agent_start_queue")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<QueuedStartWaitReasonV1>(&raw).unwrap(),
            busy
        );
        assert_eq!(
            store
                .queued_agent_start(&id)
                .await
                .unwrap()
                .unwrap()
                .as_ready()
                .unwrap()
                .request,
            request
        );
        store
            .update_queued_agent_start_wait(&id, None, 3)
            .await
            .unwrap();
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let entry = store.queued_agent_start(&id).await.unwrap().unwrap();
        assert_eq!(entry.as_ready().unwrap().request, request);
        assert_eq!(entry.as_ready().unwrap().wait_reason, None);
        assert!(
            store
                .enqueue_agent_start(&id, "key", &old, None, 2)
                .await
                .is_err()
        );
        let old_id = QueueItemIdV1::new("queue-old").unwrap();
        store
            .enqueue_agent_start(&old_id, "old", &old, None, 3)
            .await
            .unwrap();
        let entries = store.queued_agent_starts().await.unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].as_ready().unwrap().request, old);
    }

    #[tokio::test]
    async fn enqueues_reorders_persists_wait_reason_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();

        let id1 = QueueItemIdV1::new("queue-one").unwrap();
        let id2 = QueueItemIdV1::new("queue-two").unwrap();
        let id3 = QueueItemIdV1::new("queue-three").unwrap();
        let (first, pos1) = store
            .enqueue_agent_start(&id1, "k1", &sample_request("first"), None, 100)
            .await
            .unwrap();
        assert_eq!(pos1, 1);
        let (replay, pos_replay) = store
            .enqueue_agent_start(&id1, "k1", &sample_request("first"), None, 101)
            .await
            .unwrap();
        assert_eq!(replay.queue_id, first.queue_id);
        assert_eq!(pos_replay, 1);
        assert!(
            store
                .enqueue_agent_start(&id2, "k1", &sample_request("other"), None, 102)
                .await
                .is_err()
        );
        let (_, pos2) = store
            .enqueue_agent_start(&id2, "k2", &sample_request("second"), None, 200)
            .await
            .unwrap();
        let (_, pos3) = store
            .enqueue_agent_start(&id3, "k3", &sample_request("third"), None, 300)
            .await
            .unwrap();
        assert_eq!((pos2, pos3), (2, 3));

        let wait = QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some("claude".into()),
            account_name: None,
            resets_at_ms: Some(900_000),
            from_launch: false,
        };
        assert!(
            store
                .update_queued_agent_start_wait(&id2, Some(&wait), 250)
                .await
                .unwrap()
        );

        let moved_up = store
            .reorder_queued_agent_start(&id3, false, 350)
            .await
            .unwrap();
        assert_eq!(
            moved_up
                .iter()
                .map(|r| r.queue_id().as_str())
                .collect::<Vec<_>>(),
            vec!["queue-one", "queue-three", "queue-two"]
        );

        let moved_first = store
            .reorder_queued_agent_start(&id2, true, 400)
            .await
            .unwrap();
        assert_eq!(
            moved_first
                .iter()
                .map(|r| r.queue_id().as_str())
                .collect::<Vec<_>>(),
            vec!["queue-two", "queue-one", "queue-three"]
        );
        assert_eq!(moved_first[0].as_ready().unwrap().wait_reason, Some(wait));

        // Survives store reopen (restart).
        drop(store);
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let listed = reopened.queued_agent_starts().await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|r| r.queue_id().as_str())
                .collect::<Vec<_>>(),
            vec!["queue-two", "queue-one", "queue-three"]
        );

        let removed = reopened.remove_queued_agent_start(&id1).await.unwrap();
        assert_eq!(removed.unwrap().queue_id(), &id1);
        assert_eq!(reopened.queued_agent_starts().await.unwrap().len(), 2);

        // Concurrency limit round-trips and resets to Auto (None).
        assert!(reopened.agent_start_queue_limit().await.unwrap().is_none());
        let set = reopened
            .set_agent_start_queue_limit(Some(6), 500)
            .await
            .unwrap();
        assert_eq!(set.max_working, Some(6));
        let reset = reopened
            .set_agent_start_queue_limit(None, 600)
            .await
            .unwrap();
        assert_eq!(reset.max_working, None);
        assert!(
            reopened
                .set_agent_start_queue_limit(Some(0), 700)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn unreadable_row_with_unknown_field_stays_in_place_and_does_not_block_other_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();

        let id_future = QueueItemIdV1::new("queue-future").unwrap();
        let id_valid = QueueItemIdV1::new("queue-valid").unwrap();
        // Insert a row written by a newer version carrying an unknown request field.
        sqlx::query(
            r#"INSERT INTO agent_start_queue (
                queue_id, idempotency_key, position, created_at_ms, updated_at_ms,
                request_json, wait_reason_json
            ) VALUES (?1, ?2, 1, 100, 100, ?3, NULL)"#,
        )
        .bind(id_future.as_str())
        .bind("k-future")
        .bind(r#"{"schemaVersion":1,"startBody":{"note":"Future task"},"title":"Future task","futureField":true}"#)
        .execute(&store.pool)
        .await
        .unwrap();
        store
            .enqueue_agent_start(&id_valid, "k-valid", &sample_request("valid"), None, 200)
            .await
            .unwrap();

        let listed = store.queued_agent_starts().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert!(
            matches!(&listed[0], QueuedStartEntryV1::Unreadable(u) if u.queue_id == id_future && u.title == "Future task")
        );
        assert!(matches!(&listed[1], QueuedStartEntryV1::Ready(r) if r.queue_id == id_valid));

        // Moving valid row ahead keeps unreadable row intact in the line.
        let reordered = store
            .reorder_queued_agent_start(&id_valid, false, 300)
            .await
            .unwrap();
        assert_eq!(reordered[0].queue_id(), &id_valid);
        assert_eq!(reordered[1].queue_id(), &id_future);

        // Unreadable row can still be read individually and removed cleanly.
        assert!(matches!(
            store.queued_agent_start(&id_future).await.unwrap(),
            Some(QueuedStartEntryV1::Unreadable(_))
        ));
        assert!(matches!(
            store.remove_queued_agent_start(&id_future).await.unwrap(),
            Some(QueuedStartEntryV1::Unreadable(_))
        ));
        assert_eq!(store.queued_agent_starts().await.unwrap().len(), 1);
    }
}
