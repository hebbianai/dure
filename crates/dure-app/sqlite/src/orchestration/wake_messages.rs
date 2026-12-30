//! The Messages a written wake stands for, found by the reference its prompt
//! names, so a view can say who wrote to the agent and about what. The
//! prompt itself says neither.

use agent_orchestration::contract::DeliveryReceipt;

use super::*;

/// A Message, or the answer to the worker's own Decision, that a wake told
/// the worker about.
#[derive(Clone, Debug, PartialEq)]
pub struct WokenInteractionV1 {
    pub interaction: InteractionRecord,
    /// The wake brought the Decision's answer rather than the interaction.
    pub answered: bool,
    pub recorded_at_ms: i64,
}

/// A Work mention by the owner, as attributed by the backend. Its text
/// still has to be resolved in the personal store before delivery.
pub fn owner_work_message(message: &InteractionRecord) -> bool {
    let common = message.common();
    common.id.as_str().starts_with("message.team-mention.")
        && matches!(
            common.sender.as_ref().and_then(|sender| sender.origin.as_ref()),
            Some(agent_orchestration::domain::SenderOrigin::Channel(origin)) if origin.by_owner
        )
}

impl crate::SqliteDomainStore {
    /// Whether a Session read the Message with this ID in its inbox. One that
    /// was never sent, or still waits there, was not read.
    pub async fn orchestration_message_read(
        &self,
        interaction_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        Ok(self
            .orchestration_message_progress(interaction_id)
            .await?
            .iter()
            .any(|progress| {
                progress.receipt.state != agent_orchestration::contract::DeliveryState::Queued
            }))
    }
}

/// What a delivery's reference starts with in the store; a prompt names the
/// characters after it, or in older builds the whole reference.
const RECEIPT_PREFIX: &str = "delivery-";

/// One delivery with its Event and the interaction that Event names.
struct WokenRow {
    authority_key: String,
    receipt: DeliveryReceipt,
    woken: Option<WokenInteractionV1>,
}

// `CROSS JOIN` keeps SQLite at the deliveries first. Left to choose, it walked
// the history's Events and read every delivery again for each one, tens of
// seconds in a long history (#4218).
macro_rules! woken_rows {
    ($from:literal, $filter:literal) => {
        concat!(
            "SELECT delivery.authority_key,
                json_extract(delivery.delivery_json, '$.receipt') AS receipt_json,
                event.event_json, interaction.record_json
             FROM ",
            $from,
            " CROSS JOIN workflow_interaction_events AS event
                ON event.authority_key = delivery.authority_key
               AND event.cursor = delivery.event_cursor
              LEFT JOIN workflow_interactions AS interaction
                ON interaction.authority_key = delivery.authority_key
               AND interaction.interaction_id = COALESCE(
                    json_extract(event.event_json, '$.kind.interactionId'),
                    json_extract(event.event_json, '$.kind.decisionId'),
                    json_extract(event.event_json, '$.kind.messageId'))
              WHERE ",
            $filter
        )
    };
}

/// Unread channel messages of one participant up to a cursor. The state is
/// named twice: the index of unacknowledged deliveries needs its own words.
const PENDING_CHANNEL: &str = woken_rows!(
    "workflow_interaction_deliveries AS delivery
        INDEXED BY workflow_interaction_deliveries_unacknowledged",
    "delivery.authority_key = ?1 AND delivery.participant = ?2
       AND delivery.event_cursor <= ?3
       AND delivery.delivery_state <> 'acknowledged' AND delivery.delivery_state = 'queued'
       AND json_extract(interaction.record_json, '$.common.sender.origin.kind') = 'channel'
     ORDER BY delivery.event_cursor LIMIT 8"
);

/// The later deliveries one digest wake was recorded for.
const WRITTEN_TOGETHER: &str = woken_rows!(
    "workflow_interaction_deliveries AS delivery",
    "delivery.authority_key = ?1
       AND delivery.participant = ?2
       AND delivery.event_cursor > ?3
       AND json_extract(delivery.delivery_json, '$.receipt.wake.effectRef') = ?4
       AND json_extract(delivery.delivery_json, '$.receipt.wake.updatedAtMs') = ?5
     ORDER BY delivery.event_cursor"
);

/// Each inbox's record of one Message.
const MESSAGE_RECORDS: &str =
    "SELECT record_json FROM workflow_interactions WHERE interaction_id = ?1";

const REQUEST_VERSIONS: &str =
    "SELECT record_json FROM workflow_interactions WHERE interaction_id GLOB ?1";

const CHILD_REQUESTS: &str = woken_rows!(
    "workflow_interaction_deliveries AS delivery
        INDEXED BY workflow_interaction_deliveries_unacknowledged",
    "delivery.delivery_state <> 'acknowledged' AND delivery.delivery_state = 'queued'
       AND json_extract(event.event_json, '$.kind.interactionId') GLOB 'message.child-result.*'
       AND json_valid(interaction.record_json)
       AND json_extract(interaction.record_json, '$.common.sender.replaceKey') GLOB 'dure.child-request.*'"
);

impl crate::SqliteDomainStore {
    /// Once per pass, from queued deliveries through their Events. A broken
    /// row cannot tell us to settle it or prevent reading a sibling.
    pub async fn unread_child_requests(
        &self,
    ) -> Result<Vec<(InteractionRecord, DeliveryReceipt)>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String, String, String)>(CHILD_REQUESTS)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_child_requests", error))?;
        Ok(rows
            .into_iter()
            .filter_map(|(_, receipt, _, record)| {
                Some((
                    decode_domain(record, "child request").ok()?,
                    decode_domain(receipt, "child request delivery").ok()?,
                ))
            })
            .collect())
    }

    /// Only versions of this exact marker share its fixed-length digest.
    /// A settled version contributes its revision to the next Message's ID.
    pub async fn settled_request_revision(&self, id: &str) -> Result<u128, DomainStoreErrorV1> {
        let versions = sqlx::query_scalar(REQUEST_VERSIONS)
            .bind(format!("{id}*"))
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("settled_request_revision", error))?;
        let mut revision = 0;
        for row in versions {
            let message: InteractionRecord = decode_domain(row, "child request")?;
            if message.is_settled_message() {
                revision += u128::from(message.common().revision.get());
            }
        }
        Ok(revision)
    }

    pub async fn revise_child_request(
        &self,
        request: &InteractionRecord,
        delivery: &DeliveryReceipt,
        title: String,
        markdown: String,
        settled_at: Option<i64>,
    ) -> Result<bool, DomainStoreErrorV1> {
        self.interaction_store()
            .transact(
                &request.common().target.authority,
                Scope::Delivery(&delivery.receipt_id),
                |state| {
                    let changed = match settled_at {
                        Some(now) => state.settle_unread_message(request, title, markdown, now)?,
                        None => state.reopen_unread_message(request, title, markdown)?,
                    };
                    Ok((changed, changed))
                },
            )
            .await
            .map_err(|error| map_orchestration_store("revise_child_request", error))
    }

    /// Takes the words out of the Message `interaction_id`, which its
    /// sender deleted: in its recipient's inbox it says only `title` and
    /// `markdown` from now on, however far its delivery came
    /// (`StoreState::withdraw_message`). True when a record changed.
    pub async fn withdraw_message(
        &self,
        interaction_id: &str,
        title: &str,
        markdown: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let records = sqlx::query_scalar::<_, String>(MESSAGE_RECORDS)
            .bind(interaction_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_message_records", error))?;
        let deliveries = self.orchestration_message_progress(interaction_id).await?;
        let mut withdrawn = false;
        for record in records {
            let message: InteractionRecord = decode_domain(record, "message")?;
            for delivery in &deliveries {
                withdrawn |= self
                    .interaction_store()
                    .transact(
                        &message.common().target.authority,
                        Scope::Delivery(&delivery.receipt.receipt_id),
                        |state| {
                            let (title, markdown) = (title.to_owned(), markdown.to_owned());
                            let changed = state.withdraw_message(&message, title, markdown)?;
                            Ok((changed, changed))
                        },
                    )
                    .await
                    .map_err(|error| map_orchestration_store("withdraw_message", error))?;
            }
        }
        Ok(withdrawn)
    }

    /// Pending channel messages a digest will cover, without observing or
    /// acknowledging them. The caller verifies authors in the personal store.
    /// The row cap bounds the preview; the ordinary inbox read keeps the rest.
    pub async fn orchestration_pending_channel_wakes(
        &self,
        reference: &str,
        through: u64,
    ) -> Result<Vec<WokenInteractionV1>, DomainStoreErrorV1> {
        let Some(named) = named_delivery(&self.pool, reference).await? else {
            return Ok(Vec::new());
        };
        let found = rows(
            sqlx::query(PENDING_CHANNEL)
                .bind(&named.authority_key)
                .bind(named.receipt.participant.as_str())
                .bind(i64::try_from(through).map_err(|_| corrupt_wake())?)
                .fetch_all(&self.pool)
                .await,
        )?;
        Ok(found
            .into_iter()
            .filter(|row| row.receipt.endpoint == named.receipt.endpoint)
            .filter_map(|row| row.woken)
            .collect())
    }
}

/// The Messages of the wake that names `reference`, oldest first, or none
/// when no one delivery has it. A digest names the oldest delivery it was
/// written for, and the others were recorded with it
/// (`DeliveryWakeReceipt::written_with`).
pub(crate) async fn read(
    pool: &SqlitePool,
    reference: &str,
) -> Result<Vec<WokenInteractionV1>, DomainStoreErrorV1> {
    let Some(named) = named_delivery(pool, reference).await? else {
        return Ok(Vec::new());
    };
    let Some(wake) = named.receipt.wake.clone() else {
        return Ok(named.woken.into_iter().collect());
    };
    let covered = rows(
        sqlx::query(WRITTEN_TOGETHER)
            .bind(&named.authority_key)
            .bind(named.receipt.participant.as_str())
            .bind(i64::try_from(named.receipt.event_cursor.get()).map_err(|_| corrupt_wake())?)
            .bind(wake.effect_ref.as_ref().map(|effect| effect.as_str()))
            .bind(wake.updated_at_ms)
            .fetch_all(pool)
            .await,
    )?;
    let written_together = covered.into_iter().filter(|other| {
        other.receipt.endpoint == named.receipt.endpoint
            && other
                .receipt
                .wake
                .as_ref()
                .is_some_and(|other| other.written_with(&wake))
    });
    Ok(std::iter::once(named.woken.clone())
        .chain(written_together.map(|other| other.woken))
        .flatten()
        .collect())
}

/// The one delivery whose reference `reference` is or begins. The store
/// keeps deliveries by authority, so each authority's are searched by key.
async fn named_delivery(
    pool: &SqlitePool,
    reference: &str,
) -> Result<Option<WokenRow>, DomainStoreErrorV1> {
    let first = format!(
        "{RECEIPT_PREFIX}{}",
        reference.strip_prefix(RECEIPT_PREFIX).unwrap_or(reference)
    );
    // Sorts after every character a reference holds.
    let past = format!("{first}~");
    let mut named = rows(
        sqlx::query(woken_rows!(
            "(WITH RECURSIVE keys(k) AS (SELECT min(authority_key) FROM workflow_interaction_authorities UNION ALL
                SELECT (SELECT min(authority_key) FROM workflow_interaction_authorities WHERE authority_key>k) FROM keys WHERE k IS NOT NULL) SELECT k AS authority_key FROM keys) AS authority
             JOIN workflow_interaction_deliveries AS delivery
               ON delivery.authority_key = authority.authority_key",
            "delivery.receipt_id >= ?1 AND delivery.receipt_id < ?2 LIMIT 2"
        ))
        .bind(first)
        .bind(past)
        .fetch_all(pool)
        .await,
    )?;
    Ok(if named.len() == 1 { named.pop() } else { None })
}

fn rows(
    fetched: Result<Vec<sqlx::sqlite::SqliteRow>, sqlx::Error>,
) -> Result<Vec<WokenRow>, DomainStoreErrorV1> {
    fetched
        .map_err(|error| map_sqlx("read_orchestration_wake_messages", error))?
        .into_iter()
        .map(|row| {
            let text = |name| row.try_get::<String, _>(name).map_err(|_| corrupt_wake());
            let event: Event = decode_domain(text("event_json")?, "orchestration Event")?;
            let record = row
                .try_get::<Option<String>, _>("record_json")
                .map_err(|_| corrupt_wake())?;
            Ok(WokenRow {
                authority_key: text("authority_key")?,
                receipt: decode_domain(text("receipt_json")?, "orchestration delivery receipt")?,
                woken: record
                    .map(|record| decode_domain(record, "orchestration interaction"))
                    .transpose()?
                    .map(|interaction| WokenInteractionV1 {
                        interaction,
                        answered: matches!(event.kind, EventKind::DecisionAnswered { .. }),
                        recorded_at_ms: event.recorded_at_ms,
                    }),
            })
        })
        .collect()
}

fn corrupt_wake() -> DomainStoreErrorV1 {
    storage(
        "corrupt_orchestration_wake",
        "a delivery row is unreadable".to_owned(),
    )
}

/// An unread prompt is still open, but another parent now handles it.
/// The even revision lets the same prompt reopen on a return trip.
pub(super) async fn transfer_questions_on(
    connection: &mut SqliteConnection,
    run: &dure_app::OperationIdV1,
    next: &str,
    now: i64,
) -> Result<(), DomainStoreErrorV1> {
    let rows = sqlx::query_as::<_, (String, String, String, String)>(CHILD_REQUESTS)
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| map_sqlx("transfer_questions", e))?;
    let key = format!(
        "{}{}",
        agent_orchestration::domain::CHILD_REQUEST_KEY_PREFIX,
        run
    );
    for (_, receipt, _, source) in rows {
        let Ok(record) = serde_json::from_str::<InteractionRecord>(&source) else {
            continue;
        };
        if record.is_settled_message()
            || record
                .common()
                .sender
                .as_ref()
                .and_then(|s| s.replace_key.as_ref())
                != Some(&key)
        {
            continue;
        }
        let receipt: DeliveryReceipt = decode_domain(receipt, "question receipt")?;
        let authority = &record.common().target.authority;
        let changed = async {
            let mut snapshot =
                load_state(connection, authority, Scope::Delivery(&receipt.receipt_id)).await?;
            let text = format!("{next} handles it now.");
            if snapshot
                .state
                .settle_unread_message(&record, text.clone(), text, now)?
            {
                persist_state(connection, authority, &snapshot).await?;
            }
            Ok::<_, StoreError>(())
        }
        .await;
        changed.map_err(|e| map_orchestration_store("transfer_questions", e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use sqlx::AssertSqlSafe;

    use super::*;

    #[tokio::test]
    async fn child_requests_start_at_queued_deliveries() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::SqliteDomainStore::open(root.path().join("store.sqlite3"))
            .await
            .unwrap();
        let marker = sqlx::query(AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {REQUEST_VERSIONS}"
        )))
        .bind("message.child-result.1234*")
        .fetch_one(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            marker.get::<String, _>("detail"),
            "SEARCH workflow_interactions USING INDEX workflow_interactions_interaction_id (interaction_id>? AND interaction_id<?)"
        );
        let plan = sqlx::query(AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {CHILD_REQUESTS}"
        )))
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>();
        assert_eq!(
            plan,
            [
                "SCAN delivery USING INDEX workflow_interaction_deliveries_unacknowledged",
                "SEARCH event USING PRIMARY KEY (authority_key=? AND cursor=?)",
                "SEARCH interaction USING PRIMARY KEY (authority_key=? AND interaction_id=?) LEFT-JOIN",
            ]
        );
    }

    /// Both reads of a participant's deliveries start at the deliveries and
    /// find each Event and interaction by its key, however long the history.
    #[tokio::test]
    async fn a_wake_reads_its_deliveries_before_their_events() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::SqliteDomainStore::open(root.path().join("store.sqlite3"))
            .await
            .unwrap();
        for (query, deliveries) in [
            (
                PENDING_CHANNEL,
                "SEARCH delivery USING INDEX workflow_interaction_deliveries_unacknowledged \
                 (authority_key=? AND participant=?)",
            ),
            (
                WRITTEN_TOGETHER,
                "SEARCH delivery USING INDEX workflow_interaction_deliveries_event_cursor_idx \
                 (authority_key=? AND event_cursor>?)",
            ),
        ] {
            let plan = sqlx::query(AssertSqlSafe(format!("EXPLAIN QUERY PLAN {query}")))
                .fetch_all(&store.pool)
                .await
                .unwrap()
                .iter()
                .map(|row| row.get::<String, _>("detail"))
                .collect::<Vec<_>>();
            assert_eq!(
                plan[..2],
                [
                    deliveries,
                    "SEARCH event USING PRIMARY KEY (authority_key=? AND cursor=?)"
                ],
                "{plan:?}"
            );
        }
    }
}
