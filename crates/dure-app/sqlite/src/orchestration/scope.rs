//! Which of an authority's history rows an operation restores.
//!
//! An operation applies its transition to the rows it restores
//! (`load_state`) and writes back only the rows the transition changed
//! (`persist_state`). Some transitions read across an authority's history,
//! so their operations restore all of it. Opening, answering and completing
//! read only the rows of the Dispatch they name, a delivery's wake only that
//! delivery's inbox and an Event read only the reader's rows, so those
//! restore, decode and validate just that: their cost follows what they
//! read, not the history.

use std::collections::BTreeSet;

use agent_orchestration::contract::{
    AnswerDecisionRequest, CompleteDispatchRequest, DeliveryReceipt, Event, OpenInteractionRequest,
    ReadEventsRequest,
};
use agent_orchestration::domain::{DeliveryReceiptId, EventCursor, InteractionId};
use agent_orchestration::ports::state::{
    IdempotencyEntry, StoredReceipt, acknowledgement_key, answer_key, complete_key,
    delivery_receipt_id, open_key,
};
use serde::Serialize;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use super::{StoreError, corrupt, decode_store, encode_store, unavailable};

/// The recipient each delivery's JSON records, as a column an index can
/// hold. Virtual, so the JSON stays the only copy. A row whose JSON is not
/// valid has none.
pub(crate) const ADD_DELIVERY_PARTICIPANT: &str = r#"
ALTER TABLE workflow_interaction_deliveries ADD COLUMN participant TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(delivery_json)
        THEN json_extract(delivery_json, '$.receipt.participant')
    END
) VIRTUAL
"#;

/// The state each delivery's JSON records (`queued`, `observed` or
/// `acknowledged`), as `ADD_DELIVERY_PARTICIPANT` adds the recipient.
pub(crate) const ADD_DELIVERY_STATE: &str = r#"
ALTER TABLE workflow_interaction_deliveries ADD COLUMN delivery_state TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(delivery_json)
        THEN json_extract(delivery_json, '$.receipt.state')
    END
) VIRTUAL
"#;

/// Each recipient's unacknowledged deliveries: the inbox a wake reads.
pub(crate) const CREATE_UNACKNOWLEDGED_DELIVERIES: &str = r#"
CREATE INDEX IF NOT EXISTS workflow_interaction_deliveries_unacknowledged
ON workflow_interaction_deliveries (authority_key, participant)
WHERE delivery_state <> 'acknowledged'
"#;

/// The rows of an authority an operation restores.
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    /// The whole history, for a transition that reads across it.
    Authority,
    /// One interaction and its Dispatch (`StoreState::interaction`).
    Interaction(&'a InteractionId),
    /// All that opening an interaction reads (`StoreState::open`).
    Open(&'a OpenInteractionRequest),
    /// All that answering a Decision reads (`StoreState::answer`).
    Answer(&'a AnswerDecisionRequest),
    /// All that completing a Dispatch reads (`StoreState::complete`).
    Complete(&'a CompleteDispatchRequest),
    /// A delivery's inbox, all a wake transition reads
    /// (`StoreState::transition_delivery_wake`): the delivery, its Event and
    /// that Event's Dispatch, the recipient's unacknowledged deliveries on
    /// the same Dispatch with their Events, and the interactions those Events
    /// name.
    Inbox(&'a DeliveryReceiptId),
    /// Just the named delivery and its Event, Message and Dispatch.
    Delivery(&'a DeliveryReceiptId),
    /// Event reads, all each one reads (`StoreState::read_events`): the
    /// reader's deliveries after its cursor, the Dispatch it targets, the
    /// deliveries its capability fence refuses, and for an acknowledgement
    /// its key, the delivery it names and the reader's unacknowledged
    /// deliveries; each delivery with its Event, that Event's Dispatch and
    /// the interaction the Event names.
    Reads(&'a [ReadEventsRequest]),
}

/// Which rows of one history table to restore: all of the authority's, or
/// those with the listed keys (none when the list is empty).
pub(super) enum Rows<K> {
    All,
    Keyed(BTreeSet<K>),
}

/// The rows of each history table a `Scope` restores.
pub(super) struct ScopeRows {
    pub(super) dispatches: Rows<String>,
    pub(super) interactions: Rows<String>,
    pub(super) events: Rows<i64>,
    pub(super) deliveries: Rows<String>,
    pub(super) idempotency: Rows<String>,
    pub(super) acknowledgements: Rows<String>,
}

impl Scope<'_> {
    /// The rows of each history table this scope restores, read inside the
    /// operation's transaction.
    pub(super) async fn rows(
        self,
        connection: &mut SqliteConnection,
        authority_key: &str,
    ) -> Result<ScopeRows, StoreError> {
        let keys = match self {
            Self::Authority => {
                return Ok(ScopeRows {
                    dispatches: Rows::All,
                    interactions: Rows::All,
                    events: Rows::All,
                    deliveries: Rows::All,
                    idempotency: Rows::All,
                    acknowledgements: Rows::All,
                });
            }
            Self::Interaction(id) => {
                let mut keys = Keys::default();
                keys.interaction(connection, authority_key, id).await?;
                keys
            }
            Self::Open(request) => Keys::open(connection, authority_key, request).await?,
            Self::Answer(request) => {
                let mut keys = Keys::default();
                keys.dispatches
                    .insert(request.target.dispatch_id.as_str().to_owned());
                keys.interaction(connection, authority_key, &request.interaction_id)
                    .await?;
                keys.operation(connection, authority_key, answer_key(request))
                    .await?;
                keys
            }
            Self::Complete(request) => {
                let mut keys = Keys::default();
                keys.dispatches
                    .insert(request.target.dispatch_id.as_str().to_owned());
                keys.interaction(connection, authority_key, &request.message_id)
                    .await?;
                keys.operation(connection, authority_key, complete_key(request))
                    .await?;
                keys
            }
            Self::Inbox(receipt_id) => Keys::inbox(connection, authority_key, receipt_id).await?,
            Self::Delivery(id) => {
                let mut keys = Keys::default();
                for row in StoredDelivery::listed(connection, authority_key, [id.as_str()]).await? {
                    keys.list(&row);
                }
                keys
            }
            Self::Reads(requests) => Keys::reads(connection, authority_key, requests).await?,
        };
        Ok(ScopeRows {
            dispatches: Rows::Keyed(keys.dispatches),
            interactions: Rows::Keyed(keys.interactions),
            events: Rows::Keyed(keys.events),
            deliveries: Rows::Keyed(keys.deliveries),
            idempotency: Rows::Keyed(keys.idempotency),
            acknowledgements: Rows::Keyed(keys.acknowledgements),
        })
    }
}

/// The keys of the rows a scope restores. A listed delivery comes with its
/// Event, that Event's Dispatch and the interaction the Event names, so the
/// restored rows validate as the whole history does. A listed row that is
/// missing or does not decode fails the operation as it would with the whole
/// history restored.
#[derive(Default)]
struct Keys {
    dispatches: BTreeSet<String>,
    interactions: BTreeSet<String>,
    events: BTreeSet<i64>,
    deliveries: BTreeSet<String>,
    idempotency: BTreeSet<String>,
    acknowledgements: BTreeSet<String>,
}

impl Keys {
    async fn open(
        connection: &mut SqliteConnection,
        authority_key: &str,
        request: &OpenInteractionRequest,
    ) -> Result<Self, StoreError> {
        let mut keys = Self::default();
        let common = request.interaction.common();
        let dispatch_id = &common.target.dispatch_id;
        keys.dispatches.insert(dispatch_id.as_str().to_owned());
        keys.interaction(connection, authority_key, &common.id)
            .await?;
        keys.operation(connection, authority_key, open_key(request))
            .await?;
        // Only a Message from an Agent the service resolved supersedes
        // another (`InteractionRecord::supersedes`).
        if request
            .sender
            .as_ref()
            .is_some_and(|sender| sender.replaces_on_open(&common.id))
        {
            for grant in &common.audience.grants {
                for held in
                    StoredDelivery::held(connection, authority_key, grant.participant.as_str())
                        .await?
                {
                    if !held
                        .event
                        .as_ref()
                        .is_some_and(|event| event.target.dispatch_id != *dispatch_id)
                    {
                        keys.list(&held);
                    }
                }
            }
        }
        Ok(keys)
    }

    /// Lists the interaction, when stored, and its Dispatch.
    async fn interaction(
        &mut self,
        connection: &mut SqliteConnection,
        authority_key: &str,
        id: &InteractionId,
    ) -> Result<(), StoreError> {
        let dispatch_id: Option<String> = sqlx::query_scalar(
            "SELECT dispatch_id FROM workflow_interactions WHERE authority_key = ?1 AND interaction_id = ?2",
        )
        .bind(authority_key)
        .bind(id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| unavailable())?;
        if let Some(dispatch_id) = dispatch_id {
            self.dispatches.insert(dispatch_id);
            self.interactions.insert(id.as_str().to_owned());
        }
        Ok(())
    }

    /// Lists an operation's idempotency entry, when stored, and the
    /// deliveries its receipt names: a replay returns them as they are now.
    async fn operation(
        &mut self,
        connection: &mut SqliteConnection,
        authority_key: &str,
        operation_key: String,
    ) -> Result<(), StoreError> {
        let entry: Option<String> = sqlx::query_scalar(
            "SELECT entry_json FROM workflow_interaction_idempotency WHERE authority_key = ?1 AND operation_key = ?2",
        )
        .bind(authority_key)
        .bind(&operation_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| unavailable())?;
        let Some(entry) = entry else {
            return Ok(());
        };
        self.idempotency.insert(operation_key);
        let deliveries: Vec<DeliveryReceipt> =
            match decode_store::<IdempotencyEntry>(&entry)?.receipt {
                StoredReceipt::Open(receipt) => receipt.deliveries,
                StoredReceipt::Answer(receipt) => receipt.deliveries,
                StoredReceipt::Complete(receipt) => receipt.deliveries,
                StoredReceipt::Create(_) | StoredReceipt::Deadline(_) => Vec::new(),
            };
        for delivery in StoredDelivery::listed(
            connection,
            authority_key,
            deliveries
                .iter()
                .map(|delivery| delivery.receipt_id.as_str()),
        )
        .await?
        {
            self.list(&delivery);
        }
        Ok(())
    }

    async fn inbox(
        connection: &mut SqliteConnection,
        authority_key: &str,
        receipt_id: &DeliveryReceiptId,
    ) -> Result<Self, StoreError> {
        let mut keys = Self::default();
        let Some(own) = StoredDelivery::listed(connection, authority_key, [receipt_id.as_str()])
            .await?
            .pop()
        else {
            return Ok(keys);
        };
        keys.list(&own);
        let (Some(event), Some(participant)) = (&own.event, &own.participant) else {
            return Ok(keys);
        };
        for other in StoredDelivery::unacknowledged(connection, authority_key, participant).await? {
            // The inbox is the Dispatch's; the recipient's deliveries on other
            // Dispatches are not in it.
            if !other
                .event
                .as_ref()
                .is_some_and(|other| other.target.dispatch_id != event.target.dispatch_id)
            {
                keys.list(&other);
            }
        }
        Ok(keys)
    }

    async fn reads(
        connection: &mut SqliteConnection,
        authority_key: &str,
        requests: &[ReadEventsRequest],
    ) -> Result<Self, StoreError> {
        let mut keys = Self::default();
        let next_cursor = sqlx::query_scalar::<_, i64>(
            "SELECT next_cursor FROM workflow_interaction_cursors WHERE authority_key = ?1",
        )
        .bind(authority_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| unavailable())?
        .map_or(Ok(1), u64::try_from)
        .map_err(|_| corrupt())?;
        for request in requests {
            if let Some(target) = &request.target {
                keys.dispatches
                    .insert(target.dispatch_id.as_str().to_owned());
            }
            // An Event has at most one delivery to the reader, keyed by both.
            // Every cursor handed out after the reader's is listed, so a
            // delivery whose Event is missing fails the read as it would with
            // the whole history.
            let mut listed = Vec::new();
            for cursor in request.after.get().saturating_add(1)..next_cursor {
                listed.push(delivery_receipt_id(
                    EventCursor::new(cursor),
                    &request.participant,
                )?);
            }
            if let Some(acknowledgement) = &request.acknowledgement {
                listed.push(delivery_receipt_id(
                    acknowledgement.through,
                    &request.participant,
                )?);
                keys.acknowledgements
                    .insert(acknowledgement_key(request, acknowledgement));
                for delivery in StoredDelivery::unacknowledged(
                    connection,
                    authority_key,
                    request.participant.as_str(),
                )
                .await?
                {
                    keys.list(&delivery);
                }
            }
            for delivery in StoredDelivery::listed(
                connection,
                authority_key,
                listed.iter().map(DeliveryReceiptId::as_str),
            )
            .await?
            {
                keys.list(&delivery);
            }
            for delivery in StoredDelivery::misaddressed(connection, authority_key, request).await?
            {
                keys.list(&delivery);
            }
        }
        Ok(keys)
    }

    fn list(&mut self, delivery: &StoredDelivery) {
        self.deliveries.insert(delivery.receipt_id.clone());
        self.events.insert(delivery.event_cursor);
        if let Some(event) = &delivery.event {
            self.dispatches
                .insert(event.target.dispatch_id.as_str().to_owned());
            if let Some(interaction_id) = event.kind.interaction_id() {
                self.interactions.insert(interaction_id.as_str().to_owned());
            }
        }
    }
}

/// A stored delivery row: its key, recipient and Event, when stored.
struct StoredDelivery {
    receipt_id: String,
    event_cursor: i64,
    participant: Option<String>,
    event: Option<Event>,
}

/// Delivery rows of the authority (`?1`) with their Events, selected by
/// `$filter` after the deliveries table and its alias, `$from`.
macro_rules! delivery_rows {
    ($from:literal, $filter:literal) => {
        concat!(
            "SELECT delivery.receipt_id, delivery.event_cursor, delivery.participant, event.event_json ",
            "FROM workflow_interaction_deliveries AS delivery ",
            $from,
            " LEFT JOIN workflow_interaction_events AS event",
            " ON event.authority_key = delivery.authority_key",
            " AND event.cursor = delivery.event_cursor",
            " WHERE delivery.authority_key = ?1 AND ",
            $filter
        )
    };
}

impl StoredDelivery {
    /// The stored deliveries among `receipt_ids`.
    async fn listed<'a>(
        connection: &mut SqliteConnection,
        authority_key: &str,
        receipt_ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<Self>, StoreError> {
        let receipt_ids: BTreeSet<&str> = receipt_ids.into_iter().collect();
        if receipt_ids.is_empty() {
            return Ok(Vec::new());
        }
        Self::all(
            sqlx::query(delivery_rows!(
                "",
                "delivery.receipt_id IN (SELECT value FROM json_each(?2))"
            ))
            .bind(authority_key)
            .bind(encode_store(&receipt_ids)?)
            .fetch_all(&mut *connection)
            .await,
        )
    }

    /// The recipient's unacknowledged deliveries. Without statistics SQLite
    /// would rather scan the authority's deliveries by primary key than use
    /// their index.
    async fn unacknowledged(
        connection: &mut SqliteConnection,
        authority_key: &str,
        participant: &str,
    ) -> Result<Vec<Self>, StoreError> {
        Self::all(
            sqlx::query(delivery_rows!(
                "INDEXED BY workflow_interaction_deliveries_unacknowledged",
                "delivery.participant = ?2 AND delivery.delivery_state <> 'acknowledged'"
            ))
            .bind(authority_key)
            .bind(participant)
            .fetch_all(&mut *connection)
            .await,
        )
    }

    /// The recipient's unread deliveries whose wake waits for its next turn:
    /// those a newer Message may supersede.
    async fn held(
        connection: &mut SqliteConnection,
        authority_key: &str,
        participant: &str,
    ) -> Result<Vec<Self>, StoreError> {
        Self::all(
            sqlx::query(delivery_rows!(
                "INDEXED BY workflow_interaction_deliveries_unacknowledged",
                "delivery.participant = ?2 AND delivery.delivery_state <> 'acknowledged'
                 AND delivery.delivery_state = 'queued'
                 AND json_extract(delivery.delivery_json, '$.receipt.wake.state') = 'queued_until_next_turn'"
            ))
            .bind(authority_key)
            .bind(participant)
            .fetch_all(&mut *connection)
            .await,
        )
    }

    /// The reader's deliveries for its delivery capability that were
    /// addressed otherwise than its endpoint fence: to another endpoint, to
    /// none when it reads with a fence, or to any when it reads without. Its
    /// reads refuse to return anything while one exists in their scope.
    async fn misaddressed(
        connection: &mut SqliteConnection,
        authority_key: &str,
        request: &ReadEventsRequest,
    ) -> Result<Vec<Self>, StoreError> {
        let fence = request.endpoint_fence.as_ref();
        let generation = fence
            .map(|fence| i64::try_from(fence.generation.get()).map_err(|_| corrupt()))
            .transpose()?;
        Self::all(
            sqlx::query(delivery_rows!(
                "",
                "delivery.participant = ?2 AND CASE WHEN json_valid(delivery.delivery_json) THEN
                    json_extract(delivery.delivery_json, '$.delivery_capability') = ?3
                    AND (json_extract(delivery.delivery_json, '$.receipt.endpoint.endpointRef') IS NOT ?4
                      OR json_extract(delivery.delivery_json, '$.receipt.endpoint.sessionIdentity') IS NOT ?5
                      OR json_extract(delivery.delivery_json, '$.receipt.endpoint.generation') IS NOT ?6)
                 ELSE 0 END"
            ))
            .bind(authority_key)
            .bind(request.participant.as_str())
            .bind(request.delivery_capability.as_str())
            .bind(fence.map(|fence| fence.endpoint_ref.as_str()))
            .bind(fence.map(|fence| fence.session_identity.as_str()))
            .bind(generation)
            .fetch_all(&mut *connection)
            .await,
        )
    }

    fn all(rows: Result<Vec<SqliteRow>, sqlx::Error>) -> Result<Vec<Self>, StoreError> {
        rows.map_err(|_| unavailable())?
            .iter()
            .map(|row| {
                Ok(Self {
                    receipt_id: row.try_get("receipt_id").map_err(|_| corrupt())?,
                    event_cursor: row.try_get("event_cursor").map_err(|_| corrupt())?,
                    participant: row.try_get("participant").map_err(|_| corrupt())?,
                    event: row
                        .try_get::<Option<String>, _>("event_json")
                        .map_err(|_| corrupt())?
                        .map(|json| decode_store(&json))
                        .transpose()?,
                })
            })
            .collect()
    }
}

/// One history table's statement for an authority's rows (`?1`), in the
/// order the state keeps them: every row, or the rows whose keys a JSON
/// array lists (`?2`).
pub(super) struct HistoryQuery {
    all: &'static str,
    keyed: &'static str,
}

/// A `HistoryQuery` from a statement that ends in its `WHERE` on the
/// authority key, the column `Rows::Keyed` lists, and the row order.
macro_rules! history_query {
    ($select:literal, key = $key:literal, order = $order:literal) => {
        HistoryQuery {
            all: concat!($select, " ORDER BY ", $order),
            keyed: concat!(
                $select,
                " AND ",
                $key,
                " IN (SELECT value FROM json_each(?2)) ORDER BY ",
                $order
            ),
        }
    };
}

pub(super) const DISPATCHES: HistoryQuery = history_query!(
    r#"
    SELECT
        authority.workspace_id,
        authority.tenant_ref,
        authority.revision,
        authority.blocked_by,
        authority.deadline_json,
        authority.coordinator_grant_json,
        authority.interaction_capability,
        authority.completion_capability,
        authority.worker_endpoint_json,
        run.run_id,
        dispatch.task_id,
        dispatch.dispatch_id,
        dispatch.generation,
        dispatch.state AS dispatch_state,
        launch.state AS launch_state,
        launch.delivery_mode,
        launch.prompt_delivery_state
    FROM workflow_interaction_authorities AS authority
    JOIN workflow_dispatches AS dispatch ON dispatch.dispatch_id = authority.dispatch_id
    JOIN workflow_tasks AS task ON task.task_id = dispatch.task_id
    JOIN workflow_runs AS run ON run.run_id = task.run_id
    JOIN workflow_dispatch_launches AS launch ON launch.dispatch_id = dispatch.dispatch_id
    WHERE authority.authority_key = ?1"#,
    key = "authority.dispatch_id",
    order = "dispatch.dispatch_id"
);

pub(super) const INTERACTIONS: HistoryQuery = history_query!(
    "SELECT interaction_id, record_json FROM workflow_interactions WHERE authority_key = ?1",
    key = "interaction_id",
    order = "interaction_id"
);

pub(super) const EVENTS: HistoryQuery = history_query!(
    "SELECT cursor, event_json FROM workflow_interaction_events WHERE authority_key = ?1",
    key = "cursor",
    order = "cursor"
);

pub(super) const DELIVERIES: HistoryQuery = history_query!(
    "SELECT receipt_id, delivery_json FROM workflow_interaction_deliveries WHERE authority_key = ?1",
    key = "receipt_id",
    order = "event_cursor, receipt_id"
);

pub(super) const IDEMPOTENCY: HistoryQuery = history_query!(
    "SELECT operation_key, entry_json FROM workflow_interaction_idempotency WHERE authority_key = ?1",
    key = "operation_key",
    order = "operation_key"
);

pub(super) const ACKNOWLEDGEMENTS: HistoryQuery = history_query!(
    "SELECT operation_key, fingerprint FROM workflow_interaction_acknowledgements WHERE authority_key = ?1",
    key = "operation_key",
    order = "operation_key"
);

impl<K: Serialize> Rows<K> {
    /// The authority's rows of `query`'s table that these select.
    pub(super) async fn fetch(
        &self,
        connection: &mut SqliteConnection,
        query: &HistoryQuery,
        authority_key: &str,
    ) -> Result<Vec<SqliteRow>, StoreError> {
        let statement = match self {
            Self::All => sqlx::query(query.all).bind(authority_key),
            Self::Keyed(keys) if keys.is_empty() => return Ok(Vec::new()),
            Self::Keyed(keys) => sqlx::query(query.keyed)
                .bind(authority_key)
                .bind(encode_store(keys)?),
        };
        statement
            .fetch_all(&mut *connection)
            .await
            .map_err(|_| unavailable())
    }
}
