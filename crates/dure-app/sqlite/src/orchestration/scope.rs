//! Which of an authority's history rows an operation restores.
//!
//! An operation applies its transition to the rows it restores
//! (`load_state`) and writes back only the rows the transition changed
//! (`persist_state`). Most transitions read across an authority's history,
//! so their operations restore all of it. A delivery's wake reads only that
//! delivery's inbox, so a wake restores, decodes and validates the inbox and
//! nothing else: its cost follows the inbox, not the history.

use std::collections::BTreeSet;

use agent_orchestration::contract::Event;
use agent_orchestration::domain::DeliveryReceiptId;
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
    /// A delivery's inbox, all a wake transition reads
    /// (`StoreState::transition_delivery_wake`): the delivery, its Event and
    /// that Event's Dispatch, the recipient's unacknowledged deliveries on
    /// the same Dispatch with their Events, and the interactions those Events
    /// name.
    Inbox(&'a DeliveryReceiptId),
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
        match self {
            Self::Authority => Ok(ScopeRows {
                dispatches: Rows::All,
                interactions: Rows::All,
                events: Rows::All,
                deliveries: Rows::All,
                idempotency: Rows::All,
                acknowledgements: Rows::All,
            }),
            Self::Inbox(receipt_id) => {
                let inbox = Inbox::of(connection, authority_key, receipt_id).await?;
                Ok(ScopeRows {
                    dispatches: Rows::Keyed(inbox.dispatches),
                    interactions: Rows::Keyed(inbox.interactions),
                    events: Rows::Keyed(inbox.events),
                    deliveries: Rows::Keyed(inbox.deliveries),
                    idempotency: Rows::Keyed(BTreeSet::new()),
                    acknowledgements: Rows::Keyed(BTreeSet::new()),
                })
            }
        }
    }
}

/// The keys of a delivery's inbox rows.
#[derive(Default)]
struct Inbox {
    dispatches: BTreeSet<String>,
    interactions: BTreeSet<String>,
    events: BTreeSet<i64>,
    deliveries: BTreeSet<String>,
}

impl Inbox {
    /// A listed row that is missing or does not decode fails the operation
    /// as it would with the whole history restored. Only a delivery whose
    /// Event is on another Dispatch is left out.
    async fn of(
        connection: &mut SqliteConnection,
        authority_key: &str,
        receipt_id: &DeliveryReceiptId,
    ) -> Result<Self, StoreError> {
        let mut inbox = Self::default();
        let Some(own) = sqlx::query(
            r#"
            SELECT delivery.event_cursor, delivery.participant, event.event_json
            FROM workflow_interaction_deliveries AS delivery
            LEFT JOIN workflow_interaction_events AS event
              ON event.authority_key = delivery.authority_key
             AND event.cursor = delivery.event_cursor
            WHERE delivery.authority_key = ?1 AND delivery.receipt_id = ?2
            "#,
        )
        .bind(authority_key)
        .bind(receipt_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| unavailable())?
        else {
            return Ok(inbox);
        };
        let event = stored_event(&own)?;
        inbox.list(&own, receipt_id.as_str().to_owned(), event.as_ref())?;
        let Some(event) = event else {
            return Ok(inbox);
        };
        inbox
            .dispatches
            .insert(event.target.dispatch_id.as_str().to_owned());
        let Some(participant) = own
            .try_get::<Option<String>, _>("participant")
            .map_err(|_| corrupt())?
        else {
            return Ok(inbox);
        };
        // Without statistics SQLite would rather scan the authority's
        // deliveries by primary key than use the index.
        for row in sqlx::query(
            r#"
            SELECT delivery.receipt_id, delivery.event_cursor, event.event_json
            FROM workflow_interaction_deliveries AS delivery
                INDEXED BY workflow_interaction_deliveries_unacknowledged
            LEFT JOIN workflow_interaction_events AS event
              ON event.authority_key = delivery.authority_key
             AND event.cursor = delivery.event_cursor
            WHERE delivery.authority_key = ?1
              AND delivery.participant = ?2
              AND delivery.delivery_state <> 'acknowledged'
            "#,
        )
        .bind(authority_key)
        .bind(participant)
        .fetch_all(&mut *connection)
        .await
        .map_err(|_| unavailable())?
        {
            let other = stored_event(&row)?;
            if other
                .as_ref()
                .is_some_and(|other| other.target.dispatch_id != event.target.dispatch_id)
            {
                continue;
            }
            let receipt_id = row.try_get("receipt_id").map_err(|_| corrupt())?;
            inbox.list(&row, receipt_id, other.as_ref())?;
        }
        Ok(inbox)
    }

    /// Lists a delivery row, its Event and the interaction that Event names.
    fn list(
        &mut self,
        row: &SqliteRow,
        receipt_id: String,
        event: Option<&Event>,
    ) -> Result<(), StoreError> {
        self.deliveries.insert(receipt_id);
        self.events
            .insert(row.try_get("event_cursor").map_err(|_| corrupt())?);
        if let Some(interaction_id) = event.and_then(|event| event.kind.interaction_id()) {
            self.interactions.insert(interaction_id.as_str().to_owned());
        }
        Ok(())
    }
}

fn stored_event(row: &SqliteRow) -> Result<Option<Event>, StoreError> {
    row.try_get::<Option<String>, _>("event_json")
        .map_err(|_| corrupt())?
        .map(|json| decode_store(&json))
        .transpose()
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
