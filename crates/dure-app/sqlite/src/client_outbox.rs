//! The client outbox (#1799): entries agents here leave for an agent on a
//! computer that uses this backend, the computers that read them, and where
//! each entry stands. Every operation first expires entries whose time ran
//! out, forgets settled ones a week after they settled and forgets computers
//! that stopped reading as long ago.
//!
//! Each bound holds against any process that runs as this backend's user:
//! per computer, per agent on it and per sender, rows waiting and rows in
//! any state, and at most 32 computers. A child Run's result, which only this
//! backend leaves, has one waiting per Run and is held by the computer's
//! bound alone. A row that settles or expires keeps where it stood and drops
//! what it said.

use dure_app::{
    AgentSpawnParentClientV1, CLIENT_OUTBOX_ENTRY_TTL_MS_V1, CLIENT_OUTBOX_HAND_OUT_MARGIN_MS_V1,
    CLIENT_OUTBOX_LINK_TTL_MS_V1, CLIENT_OUTBOX_MAX_CLIENTS_V1,
    CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1, CLIENT_OUTBOX_MAX_PAGE_BYTES_V1,
    CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1, CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1,
    CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1, CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1,
    CLIENT_OUTBOX_MAX_ROWS_PER_CLIENT_V1, CLIENT_OUTBOX_MAX_ROWS_PER_SENDER_V1,
    CLIENT_OUTBOX_SCHEMA_VERSION_V1, ClientOutboxContentV1, ClientOutboxEntryV1,
    ClientOutboxFullV1, ClientOutboxLimitV1, ClientOutboxLinkedClientV1, ClientOutboxPageV1,
    ClientOutboxReadRefusalV1, ClientOutboxReadRequestV1, ClientOutboxRecipientV1,
    ClientOutboxSendRefusalV1, ClientOutboxSendRequestV1, ClientOutboxSenderV1,
    ClientOutboxSettleRequestV1, ClientOutboxSettleResultKindV1, ClientOutboxSettleResultV1,
    ClientOutboxStateV1, ClientOutboxStatusV1, ClientOutboxWaitingV1, DomainStoreErrorV1,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

/// Entries, one row each. `sequence` orders a computer's reads and never
/// goes back (`client_outbox_meta.next_sequence`), even after old rows are
/// forgotten. `record_json` holds the whole entry while it waits and is
/// cleared once it settles or expires.
pub(crate) const CREATE_ENTRIES: &str = r#"
CREATE TABLE IF NOT EXISTS client_outbox_entries (
    entry_id TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE,
    client_id TEXT NOT NULL,
    recipient_key TEXT NOT NULL,
    sender_agent_id TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    settled_at_ms INTEGER,
    record_json TEXT
)
"#;

pub(crate) const CREATE_ENTRIES_CLIENT_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_client
    ON client_outbox_entries (client_id, state, sequence)
"#;

pub(crate) const CREATE_ENTRIES_RECIPIENT_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_recipient
    ON client_outbox_entries (client_id, recipient_key, state)
"#;

pub(crate) const CREATE_ENTRIES_SENDER_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_sender
    ON client_outbox_entries (sender_agent_id, state)
"#;

/// The computers that read this outbox, by the ID each chose.
pub(crate) const CREATE_CLIENTS: &str = r#"
CREATE TABLE IF NOT EXISTS client_outbox_clients (
    client_id TEXT PRIMARY KEY NOT NULL,
    label TEXT NOT NULL,
    last_seen_at_ms INTEGER NOT NULL
)
"#;

/// Linked computers are found by when they last read.
pub(crate) const CREATE_CLIENTS_SEEN_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_outbox_clients_by_last_seen
    ON client_outbox_clients (last_seen_at_ms)
"#;

/// The outbox's epoch, minted once, and the next sequence it gives out.
pub(crate) const CREATE_META: &str = r#"
CREATE TABLE IF NOT EXISTS client_outbox_meta (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    epoch TEXT NOT NULL,
    next_sequence INTEGER NOT NULL
)
"#;

/// The last result this backend left for each Run a computer's agent
/// started here (schema 73), by the ID that names its outcome. Unlike an
/// entry, it is never forgotten, so a backend that starts again and sees the
/// same outcome doesn't leave it twice, however long ago it settled.
pub(crate) const CREATE_CHILD_RUNS: &str = r#"
CREATE TABLE IF NOT EXISTS client_outbox_child_runs (
    operation_id TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL,
    left_at_ms INTEGER NOT NULL
)
"#;

/// Records the features a linked computer advertised in its last
/// `client_outbox.read` `accepts` list (schema 133), so `client_outbox.send`
/// can immediately refuse recipients that computer does not support instead of
/// queueing entries that its next read will settle `unsupported`.
pub(crate) const ADD_CLIENTS_ACCEPTS: &str =
    "ALTER TABLE client_outbox_clients ADD COLUMN accepts_json TEXT";

/// Every statement the outbox's tables and indexes take, in order.
pub(crate) const CREATE_ALL: [&str; 7] = [
    CREATE_ENTRIES,
    CREATE_ENTRIES_CLIENT_INDEX,
    CREATE_ENTRIES_RECIPIENT_INDEX,
    CREATE_ENTRIES_SENDER_INDEX,
    CREATE_CLIENTS,
    CREATE_CLIENTS_SEEN_INDEX,
    CREATE_META,
];

/// The most waiting rows one read looks at: all a computer may have.
const MAX_ROWS_READ: i64 = CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1 as i64;

const WAITING_FOR_CLIENT: &str =
    "SELECT COUNT(*) FROM client_outbox_entries WHERE client_id = ?1 AND state = 'queued'";
const WAITING_FOR_RECIPIENT: &str = "SELECT COUNT(*) FROM client_outbox_entries \
    WHERE client_id = ?1 AND recipient_key = ?2 AND state = 'queued'";
const OLDEST_FOR_CLIENT: &str = "SELECT COUNT(*), MIN(created_at_ms) \
    FROM client_outbox_entries WHERE client_id = ?1 AND state = 'queued'";
const OLDEST_FROM_SENDER: &str = "SELECT COUNT(*), MIN(created_at_ms) \
    FROM client_outbox_entries WHERE sender_agent_id = ?1 AND state = 'queued'";
const OLDEST_FOR_RECIPIENT: &str = "SELECT COUNT(*), MIN(created_at_ms) \
    FROM client_outbox_entries WHERE client_id = ?1 AND recipient_key = ?2 AND state = 'queued'";
const WAITING_FROM_SENDER: &str =
    "SELECT COUNT(*) FROM client_outbox_entries WHERE sender_agent_id = ?1 AND state = 'queued'";
const ROWS_FOR_CLIENT: &str = "SELECT COUNT(*) FROM client_outbox_entries WHERE client_id = ?1";
const ROWS_FROM_SENDER: &str =
    "SELECT COUNT(*) FROM client_outbox_entries WHERE sender_agent_id = ?1";

fn nonnegative(now_ms: i64) -> Result<(), DomainStoreErrorV1> {
    if now_ms < 0 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "nowMs",
            reason: "must be nonnegative".into(),
        });
    }
    Ok(())
}

/// How an entry's recipient is counted: one agent of one computer, for
/// messages, or for the results of its Runs, which are counted apart.
fn recipient_key(entry: &ClientOutboxEntryV1) -> String {
    let agent = entry.recipient.key();
    match entry.content {
        ClientOutboxContentV1::Message { .. } => agent,
        ClientOutboxContentV1::ChildResult { .. } => format!("result:{agent}"),
    }
}

/// Expires what waited too long, forgets what settled a week ago and the
/// computers that haven't read for as long.
async fn tidy(connection: &mut SqliteConnection, now_ms: i64) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "UPDATE client_outbox_entries SET state = 'expired', settled_at_ms = ?1, \
        record_json = NULL WHERE state = 'queued' AND expires_at_ms <= ?1",
    )
    .bind(now_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("expire_client_outbox", error))?;
    sqlx::query(
        "DELETE FROM client_outbox_entries WHERE state != 'queued' AND settled_at_ms <= ?1",
    )
    .bind(now_ms.saturating_sub(CLIENT_OUTBOX_ENTRY_TTL_MS_V1))
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("prune_client_outbox", error))?;
    sqlx::query("DELETE FROM client_outbox_clients WHERE last_seen_at_ms <= ?1")
        .bind(now_ms.saturating_sub(CLIENT_OUTBOX_LINK_TTL_MS_V1))
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("prune_client_outbox", error))?;
    Ok(())
}

/// Settles one waiting entry, keeping where it stood and dropping what it
/// said. Whether it was still waiting.
async fn settle_row(
    connection: &mut SqliteConnection,
    entry_id: &str,
    client_id: &str,
    state: ClientOutboxStateV1,
    now_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let changed = sqlx::query(
        "UPDATE client_outbox_entries SET state = ?1, settled_at_ms = ?2, record_json = NULL \
        WHERE entry_id = ?3 AND client_id = ?4 AND state = 'queued'",
    )
    .bind(state.as_str())
    .bind(now_ms)
    .bind(entry_id)
    .bind(client_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("settle_client_outbox", error))?
    .rows_affected();
    Ok(changed > 0)
}

/// The outbox's epoch and next sequence, minting the epoch on first use.
async fn meta(
    connection: &mut SqliteConnection,
    epoch_candidate: &str,
) -> Result<(String, i64), DomainStoreErrorV1> {
    sqlx::query(
        "INSERT OR IGNORE INTO client_outbox_meta (singleton, epoch, next_sequence) \
        VALUES (1, ?1, 1)",
    )
    .bind(epoch_candidate)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("client_outbox_meta", error))?;
    sqlx::query_as::<_, (String, i64)>(
        "SELECT epoch, next_sequence FROM client_outbox_meta WHERE singleton = 1",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("client_outbox_meta", error))
}

/// Up to `limit` computers that read within the link time, most recent
/// first, with their last recorded `accepts_json` (if any).
async fn linked_client_rows(
    connection: &mut SqliteConnection,
    now_ms: i64,
    limit: usize,
) -> Result<Vec<(ClientOutboxLinkedClientV1, Option<String>)>, DomainStoreErrorV1> {
    Ok(sqlx::query_as::<_, (String, String, i64, Option<String>)>(
        "SELECT client_id, label, last_seen_at_ms, accepts_json FROM client_outbox_clients \
        WHERE last_seen_at_ms > ?1 ORDER BY last_seen_at_ms DESC, client_id LIMIT ?2",
    )
    .bind(now_ms.saturating_sub(CLIENT_OUTBOX_LINK_TTL_MS_V1))
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_client_outbox_clients", error))?
    .into_iter()
    .map(|(client_id, label, last_seen_at_ms, accepts_json)| {
        (
            ClientOutboxLinkedClientV1 {
                client_id,
                label,
                last_seen_at_ms,
            },
            accepts_json,
        )
    })
    .collect())
}

/// If `client_id` read within the link time, returns `Some(accepts_json)`;
/// otherwise `None`.
async fn linked_client_accepts(
    connection: &mut SqliteConnection,
    client_id: &str,
    now_ms: i64,
) -> Result<Option<Option<String>>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT accepts_json FROM client_outbox_clients WHERE client_id = ?1 AND last_seen_at_ms > ?2",
    )
    .bind(client_id)
    .bind(now_ms.saturating_sub(CLIENT_OUTBOX_LINK_TTL_MS_V1))
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_client_outbox_clients", error))
}

/// Whether a computer whose last `client_outbox.read` recorded `accepts_json`
/// is known not to accept `recipient`. `None` or unparseable JSON is treated
/// as unknown so `client_outbox_read` settles it on the next read.
fn known_unsupported_by_client(
    accepts_json: Option<&str>,
    recipient: &ClientOutboxRecipientV1,
) -> bool {
    let Some(required) = recipient.required_accepts_feature() else {
        return false;
    };
    let Some(raw) = accepts_json else {
        return false;
    };
    serde_json::from_str::<Vec<String>>(raw)
        .is_ok_and(|accepts| !accepts.iter().any(|feature| feature == required))
}

/// How many rows one of the count queries above finds.
async fn count(
    connection: &mut SqliteConnection,
    query: &'static str,
    values: &[&str],
) -> Result<u32, DomainStoreErrorV1> {
    let mut query = sqlx::query_scalar::<_, i64>(query);
    for value in values {
        query = query.bind(*value);
    }
    let count = query
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("count_client_outbox", error))?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// Forgets the oldest settled rows of a computer, or of a sender, past its
/// row bound, so a new message always has room once nothing waits.
async fn make_room(
    connection: &mut SqliteConnection,
    column: Column,
    value: &str,
    bound: u32,
) -> Result<(), DomainStoreErrorV1> {
    let (rows, settled) = match column {
        Column::Client => (ROWS_FOR_CLIENT, OLDEST_SETTLED_FOR_CLIENT),
        Column::Sender => (ROWS_FROM_SENDER, OLDEST_SETTLED_FROM_SENDER),
    };
    let present = count(connection, rows, &[value]).await?;
    if present < bound {
        return Ok(());
    }
    sqlx::query(settled)
        .bind(value)
        .bind(i64::from(present - bound + 1))
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("make_room_client_outbox", error))?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Column {
    Client,
    Sender,
}

const OLDEST_SETTLED_FOR_CLIENT: &str = "DELETE FROM client_outbox_entries WHERE entry_id IN \
    (SELECT entry_id FROM client_outbox_entries WHERE client_id = ?1 AND state != 'queued' \
    ORDER BY settled_at_ms, sequence LIMIT ?2)";
const OLDEST_SETTLED_FROM_SENDER: &str = "DELETE FROM client_outbox_entries WHERE entry_id IN \
    (SELECT entry_id FROM client_outbox_entries WHERE sender_agent_id = ?1 AND state != 'queued' \
    ORDER BY settled_at_ms, sequence LIMIT ?2)";

/// The waiting bound one more entry from `sender` for `recipient` on
/// `client_id` would pass, if any, after making room among settled rows. A child's
/// result has at most one waiting per Run, so only the computer's bound
/// holds it; the bounds per agent and per sender are for messages, which
/// results neither spend nor wait behind.
async fn full(
    connection: &mut SqliteConnection,
    client_id: &str,
    recipient: &str,
    sender: &str,
    result: bool,
) -> Result<Option<ClientOutboxFullV1>, DomainStoreErrorV1> {
    make_room(
        connection,
        Column::Client,
        client_id,
        CLIENT_OUTBOX_MAX_ROWS_PER_CLIENT_V1,
    )
    .await?;
    make_room(
        connection,
        Column::Sender,
        sender,
        CLIENT_OUTBOX_MAX_ROWS_PER_SENDER_V1,
    )
    .await?;
    if count(connection, WAITING_FOR_CLIENT, &[client_id]).await?
        >= CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1
    {
        let at = (OLDEST_FOR_CLIENT, &[client_id][..]);
        return full_at(connection, ClientOutboxLimitV1::Computer, client_id, at).await;
    }
    if result {
        return Ok(None);
    }
    if count(connection, WAITING_FOR_RECIPIENT, &[client_id, recipient]).await?
        >= CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1
    {
        let at = (OLDEST_FOR_RECIPIENT, &[client_id, recipient][..]);
        return full_at(connection, ClientOutboxLimitV1::Recipient, client_id, at).await;
    }
    if count(connection, WAITING_FROM_SENDER, &[sender]).await?
        >= CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1
    {
        let at = (OLDEST_FROM_SENDER, &[sender][..]);
        return full_at(connection, ClientOutboxLimitV1::Sender, client_id, at).await;
    }
    Ok(None)
}

/// What waits under `sql`, one of the `OLDEST_` queries, or `None` when
/// nothing does.
async fn waiting(
    connection: &mut SqliteConnection,
    sql: &'static str,
    values: &[&str],
) -> Result<Option<ClientOutboxWaitingV1>, DomainStoreErrorV1> {
    let mut query = sqlx::query_as::<_, (i64, Option<i64>)>(sql);
    for value in values {
        query = query.bind(*value);
    }
    let (count, oldest) = query
        .fetch_one(connection)
        .await
        .map_err(|error| map_sqlx("client_outbox_waiting", error))?;
    Ok(oldest.map(|oldest_created_at_ms| ClientOutboxWaitingV1 {
        count: u32::try_from(count).unwrap_or(u32::MAX),
        oldest_created_at_ms,
    }))
}

/// What waits at `limit`, which an entry for `client_id` would pass.
async fn full_at(
    connection: &mut SqliteConnection,
    limit: ClientOutboxLimitV1,
    client_id: &str,
    (sql, values): (&'static str, &[&str]),
) -> Result<Option<ClientOutboxFullV1>, DomainStoreErrorV1> {
    let last_read: Option<i64> = sqlx::query_scalar(
        "SELECT last_seen_at_ms FROM client_outbox_clients WHERE client_id = ?1",
    )
    .bind(client_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("client_outbox_waiting", error))?;
    Ok(waiting(connection, sql, values)
        .await?
        .map(|waiting| ClientOutboxFullV1 {
            limit,
            count: waiting.count,
            oldest_created_at_ms: waiting.oldest_created_at_ms,
            computer_last_read_at_ms: last_read,
        }))
}

/// Gives `entry` the outbox's next place and keeps it waiting, unless one
/// more would pass a waiting bound. The caller commits.
async fn queue(
    connection: &mut SqliteConnection,
    epoch_candidate: &str,
    mut entry: ClientOutboxEntryV1,
) -> Result<Result<ClientOutboxStatusV1, ClientOutboxSendRefusalV1>, DomainStoreErrorV1> {
    let recipient = recipient_key(&entry);
    let result = matches!(entry.content, ClientOutboxContentV1::ChildResult { .. });
    if let Some(full) = full(
        connection,
        &entry.client_id,
        &recipient,
        entry.sender.agent_id.as_str(),
        result,
    )
    .await?
    {
        return Ok(Err(ClientOutboxSendRefusalV1::Full(full)));
    }
    let (_, sequence) = meta(connection, epoch_candidate).await?;
    entry.sequence = u64::try_from(sequence).unwrap_or_default();
    entry.validate()?;
    let record = serde_json::to_string(&entry)
        .map_err(|error| serialization("client outbox entry", error))?;
    sqlx::query(
        "INSERT INTO client_outbox_entries (entry_id, sequence, client_id, recipient_key, \
        sender_agent_id, state, created_at_ms, expires_at_ms, settled_at_ms, record_json) \
        VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, NULL, ?8)",
    )
    .bind(&entry.entry_id)
    .bind(sequence)
    .bind(&entry.client_id)
    .bind(&recipient)
    .bind(entry.sender.agent_id.as_str())
    .bind(entry.created_at_ms)
    .bind(entry.expires_at_ms)
    .bind(&record)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("queue_client_outbox", error))?;
    sqlx::query("UPDATE client_outbox_meta SET next_sequence = ?1 WHERE singleton = 1")
        .bind(sequence + 1)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("queue_client_outbox", error))?;
    let waiting = waiting(
        connection,
        OLDEST_FOR_RECIPIENT,
        &[&entry.client_id, &recipient],
    )
    .await?;
    Ok(Ok(ClientOutboxStatusV1 {
        schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
        entry_id: entry.entry_id,
        client_id: entry.client_id,
        state: ClientOutboxStateV1::Queued,
        created_at_ms: entry.created_at_ms,
        expires_at_ms: entry.expires_at_ms,
        settled_at_ms: None,
        waiting,
    }))
}

async fn expire_child_result(
    connection: &mut SqliteConnection,
    parent: &AgentSpawnParentClientV1,
    operation_id: &dure_app::OperationIdV1,
    now_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "UPDATE client_outbox_entries SET state = 'expired', settled_at_ms = ?3, \
            record_json = NULL WHERE client_id = ?1 AND state = 'queued' \
            AND json_extract(record_json, '$.content.kind') = 'child_result' \
            AND json_extract(record_json, '$.content.operationId') = ?2",
    )
    .bind(&parent.client_id)
    .bind(operation_id.as_str())
    .bind(now_ms)
    .execute(connection)
    .await
    .map_err(|error| map_sqlx("expire_child_result", error))?;
    Ok(())
}

impl SqliteDomainStore {
    /// Leaves one entry for a linked computer: the one the request names, or
    /// the only one linked. `entry_id` and `epoch_candidate` are fresh random
    /// IDs from the caller; the epoch is kept only the first time.
    pub async fn client_outbox_send(
        &self,
        entry_id: &str,
        epoch_candidate: &str,
        request: &ClientOutboxSendRequestV1,
        sender: &ClientOutboxSenderV1,
        now_ms: i64,
    ) -> Result<Result<ClientOutboxStatusV1, ClientOutboxSendRefusalV1>, DomainStoreErrorV1> {
        request.validate()?;
        sender.validate()?;
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_send")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let (client_id, accepts_json) = match &request.client_id {
            Some(named) => match linked_client_accepts(&mut transaction, named, now_ms).await? {
                Some(accepts) => (named.clone(), accepts),
                None => return Ok(Err(ClientOutboxSendRefusalV1::ClientUnknown)),
            },
            None => match linked_client_rows(&mut transaction, now_ms, 2)
                .await?
                .as_slice()
            {
                [] => return Ok(Err(ClientOutboxSendRefusalV1::NoLinkedClient)),
                [(only, accepts)] => (only.client_id.clone(), accepts.clone()),
                _ => return Ok(Err(ClientOutboxSendRefusalV1::ClientAmbiguous)),
            },
        };
        if known_unsupported_by_client(accepts_json.as_deref(), &request.recipient) {
            return Ok(Err(ClientOutboxSendRefusalV1::RecipientUnsupported));
        }
        let entry = ClientOutboxEntryV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            entry_id: entry_id.to_owned(),
            sequence: 0,
            client_id,
            recipient: request.recipient.clone(),
            sender: sender.clone(),
            content: request.content.clone(),
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(CLIENT_OUTBOX_ENTRY_TTL_MS_V1),
        };
        let status = queue(&mut transaction, epoch_candidate, entry).await?;
        if status.is_ok() {
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("client_outbox_send", error))?;
        }
        Ok(status)
    }

    /// A quiet stop still supersedes any prompt left for this computer.
    pub async fn client_outbox_withdraw_child_result(
        &self,
        parent: &AgentSpawnParentClientV1,
        operation_id: &dure_app::OperationIdV1,
        now_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("expire_child_result", error))?;
        expire_child_result(&mut connection, parent, operation_id, now_ms).await
    }

    /// Whether a result of this Run was ever left for its parent's computer,
    /// also long after its entry was forgotten.
    pub async fn client_outbox_child_result_was_left(
        &self,
        operation_id: &dure_app::OperationIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM client_outbox_child_runs WHERE operation_id = ?1)",
        )
        .bind(operation_id.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("client_outbox_child_result_was_left", error))
    }

    /// Leaves the latest result of a Run an agent of `parent`'s computer
    /// started here, from its child `sender`, for that agent. Only this
    /// backend calls it; no agent sends a result. `entry_id` names the
    /// outcome, so the outcome last left for the Run isn't left again, also
    /// long after its entry was forgotten. A result of the same Run still
    /// waiting is replaced: it settles `expired`, so a Run has one waiting
    /// however often it changes. Refused `ClientUnknown` while that computer
    /// isn't linked, since nothing reads for it then. Returns false if a
    /// quiet report must wait for a previous result to reach the parent.
    pub async fn client_outbox_put_child_result(
        &self,
        entry_id: &str,
        epoch_candidate: &str,
        parent: &AgentSpawnParentClientV1,
        sender: &ClientOutboxSenderV1,
        content: &ClientOutboxContentV1,
        now_ms: i64,
    ) -> Result<Result<bool, ClientOutboxSendRefusalV1>, DomainStoreErrorV1> {
        let ClientOutboxContentV1::ChildResult { operation_id, .. } = content else {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "content.kind",
                reason: "must be a child's result".into(),
            });
        };
        sender.validate()?;
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_put_child_result")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let last: Option<String> = sqlx::query_scalar(
            "SELECT entry_id FROM client_outbox_child_runs WHERE operation_id = ?1",
        )
        .bind(operation_id.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_put_child_result", error))?;
        let kept: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM client_outbox_entries WHERE entry_id = ?1")
                .bind(entry_id)
                .fetch_one(&mut *transaction)
                .await
                .map_err(|error| map_sqlx("client_outbox_put_child_result", error))?;
        if last.as_deref() == Some(entry_id) || kept > 0 {
            return Ok(Ok(true));
        }
        let Some(accepts) =
            linked_client_accepts(&mut transaction, &parent.client_id, now_ms).await?
        else {
            return Ok(Err(ClientOutboxSendRefusalV1::ClientUnknown));
        };
        if content.is_quiet_report() {
            if !accepts
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
                .is_some_and(|kinds| content.accepted_by(&kinds))
            {
                return Ok(Err(ClientOutboxSendRefusalV1::RecipientUnsupported));
            }
            // A quiet report can supersede an earlier wait. A queued
            // answer or question keeps its place until the reader settles it.
            let pending: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM client_outbox_entries WHERE entry_id = ?1 \
                 AND state = 'queued' AND json_extract(record_json, '$.content.outcome') != 'quiet')",
            )
            .bind(last)
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("client_outbox_put_child_result", error))?;
            if pending {
                return Ok(Ok(false));
            }
        }
        expire_child_result(&mut transaction, parent, operation_id, now_ms).await?;
        let entry = ClientOutboxEntryV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            entry_id: entry_id.to_owned(),
            sequence: 0,
            client_id: parent.client_id.clone(),
            recipient: ClientOutboxRecipientV1::AgentId(parent.agent_id.clone()),
            sender: sender.clone(),
            content: content.clone(),
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(CLIENT_OUTBOX_ENTRY_TTL_MS_V1),
        };
        if let Err(refusal) = queue(&mut transaction, epoch_candidate, entry).await? {
            return Ok(Err(refusal));
        }
        sqlx::query(
            "INSERT INTO client_outbox_child_runs (operation_id, entry_id, left_at_ms) \
            VALUES (?1, ?2, ?3) ON CONFLICT (operation_id) DO UPDATE SET \
            entry_id = excluded.entry_id, left_at_ms = excluded.left_at_ms",
        )
        .bind(operation_id.as_str())
        .bind(entry_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_put_child_result", error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_put_child_result", error))?;
        Ok(Ok(true))
    }

    /// A computer's next page: its waiting entries after `afterSequence`, at
    /// most 16 and 192 KiB, leaving out any within ten minutes of expiring.
    /// Reading links the computer, or renews its link, under the label it
    /// gives; a new computer past the 32 linked is refused. An entry this
    /// build can't decode, or of a kind the computer doesn't accept, is
    /// settled `unsupported` here and the read goes on.
    pub async fn client_outbox_read(
        &self,
        request: &ClientOutboxReadRequestV1,
        epoch_candidate: &str,
        now_ms: i64,
    ) -> Result<Result<ClientOutboxPageV1, ClientOutboxReadRefusalV1>, DomainStoreErrorV1> {
        request.validate()?;
        nonnegative(now_ms)?;
        let client_id = request.client.client_id.as_str();
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_read")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let known: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM client_outbox_clients WHERE client_id = ?1")
                .bind(client_id)
                .fetch_one(&mut *transaction)
                .await
                .map_err(|error| map_sqlx("client_outbox_read", error))?;
        let linked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_outbox_clients")
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("client_outbox_read", error))?;
        if known == 0 && linked >= i64::from(CLIENT_OUTBOX_MAX_CLIENTS_V1) {
            return Ok(Err(ClientOutboxReadRefusalV1::ClientsFull));
        }
        let (epoch, _) = meta(&mut transaction, epoch_candidate).await?;
        let accepts_json = serde_json::to_string(&request.accepts)
            .map_err(|error| serialization("client outbox accepts", error))?;
        sqlx::query(
            "INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms, accepts_json) \
            VALUES (?1, ?2, ?3, ?4) ON CONFLICT (client_id) DO UPDATE SET \
            label = excluded.label, last_seen_at_ms = excluded.last_seen_at_ms, \
            accepts_json = excluded.accepts_json",
        )
        .bind(client_id)
        .bind(&request.client.label)
        .bind(now_ms)
        .bind(&accepts_json)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_read", error))?;
        let rows = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT entry_id, record_json FROM client_outbox_entries WHERE client_id = ?1 \
            AND state = 'queued' AND sequence > ?2 AND expires_at_ms > ?3 \
            ORDER BY sequence LIMIT ?4",
        )
        .bind(client_id)
        .bind(i64::try_from(request.after_sequence).unwrap_or(i64::MAX))
        .bind(now_ms.saturating_add(CLIENT_OUTBOX_HAND_OUT_MARGIN_MS_V1))
        .bind(MAX_ROWS_READ)
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_read", error))?;
        let mut entries = Vec::new();
        let mut bytes = 0_usize;
        let mut next_sequence = request.after_sequence;
        let mut more = false;
        for (entry_id, record) in rows {
            let handed = record
                .as_deref()
                .and_then(|record| serde_json::from_str::<ClientOutboxEntryV1>(record).ok())
                .filter(|entry| entry.validate().is_ok() && request.accepts_entry(entry));
            let Some(entry) = handed else {
                settle_row(
                    &mut transaction,
                    &entry_id,
                    client_id,
                    ClientOutboxStateV1::Unsupported,
                    now_ms,
                )
                .await?;
                continue;
            };
            let value = serde_json::to_value(&entry)
                .map_err(|error| serialization("client outbox entry", error))?;
            let size = value.to_string().len();
            if entries.len() == CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1
                || bytes + size > CLIENT_OUTBOX_MAX_PAGE_BYTES_V1
            {
                more = true;
                break;
            }
            bytes += size;
            next_sequence = entry.sequence;
            entries.push(value);
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_read", error))?;
        Ok(Ok(ClientOutboxPageV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            epoch,
            entries,
            next_sequence,
            more,
        }))
    }

    /// Records what a computer reports for the entries it read, one result
    /// each. Only an entry addressed to that computer and still waiting
    /// settles; one that already settled, expired included, stays as it was.
    pub async fn client_outbox_settle(
        &self,
        request: &ClientOutboxSettleRequestV1,
        now_ms: i64,
    ) -> Result<Vec<ClientOutboxSettleResultV1>, DomainStoreErrorV1> {
        request.validate()?;
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_settle")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let mut results = Vec::with_capacity(request.settlements.len());
        for settlement in &request.settlements {
            let settled = settle_row(
                &mut transaction,
                &settlement.entry_id,
                &request.client_id,
                settlement.outcome.into(),
                now_ms,
            )
            .await?;
            let (result, state) = if settled {
                (ClientOutboxSettleResultKindV1::Settled, None)
            } else {
                let state: Option<String> = sqlx::query_scalar(
                    "SELECT state FROM client_outbox_entries WHERE entry_id = ?1 AND client_id = ?2",
                )
                .bind(&settlement.entry_id)
                .bind(&request.client_id)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| map_sqlx("client_outbox_settle", error))?;
                match state.as_deref().and_then(ClientOutboxStateV1::parse) {
                    Some(state) => (ClientOutboxSettleResultKindV1::AlreadySettled, Some(state)),
                    None => (ClientOutboxSettleResultKindV1::Unknown, None),
                }
            };
            results.push(ClientOutboxSettleResultV1 {
                entry_id: settlement.entry_id.clone(),
                result,
                state,
            });
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_settle", error))?;
        Ok(results)
    }

    /// Up to two messages `sender` left whose IDs begin with `beginning`, hex
    /// digits: two say that it names no one message.
    pub async fn client_outbox_messages_beginning(
        &self,
        beginning: &str,
        sender: &dure_app::AgentIdV1,
    ) -> Result<Vec<String>, DomainStoreErrorV1> {
        // Every hex digit sorts before 'g'.
        sqlx::query_scalar(
            "SELECT entry_id FROM client_outbox_entries WHERE entry_id >= ?1 \
            AND entry_id < ?1 || 'g' AND sender_agent_id = ?2 \
            AND recipient_key NOT LIKE 'result:%' ORDER BY entry_id LIMIT 2",
        )
        .bind(beginning)
        .bind(sender.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("client_outbox_messages_beginning", error))
    }

    /// Where one entry stands, or `None` once it is forgotten or never was.
    pub async fn client_outbox_status(
        &self,
        entry_id: &str,
        now_ms: i64,
    ) -> Result<Option<ClientOutboxStatusV1>, DomainStoreErrorV1> {
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_status")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let row = sqlx::query_as::<_, (String, String, String, i64, i64, Option<i64>)>(
            "SELECT client_id, recipient_key, state, created_at_ms, expires_at_ms, settled_at_ms \
            FROM client_outbox_entries WHERE entry_id = ?1",
        )
        .bind(entry_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_status", error))?;
        let waiting = match &row {
            Some((client_id, recipient, state, ..))
                if state == ClientOutboxStateV1::Queued.as_str() =>
            {
                waiting(
                    &mut transaction,
                    OLDEST_FOR_RECIPIENT,
                    &[client_id, recipient],
                )
                .await?
            }
            _ => None,
        };
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_status", error))?;
        row.map(
            |(client_id, _, state, created_at_ms, expires_at_ms, settled_at_ms)| {
                Ok(ClientOutboxStatusV1 {
                    schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
                    entry_id: entry_id.to_owned(),
                    client_id,
                    state: ClientOutboxStateV1::parse(&state).ok_or(
                        DomainStoreErrorV1::InvalidRecord {
                            field: "clientOutbox.state",
                            reason: "unknown".into(),
                        },
                    )?,
                    created_at_ms,
                    expires_at_ms,
                    settled_at_ms,
                    waiting,
                })
            },
        )
        .transpose()
    }

    /// Up to 16 computers that read this outbox within the link time, most
    /// recent first.
    pub async fn client_outbox_clients(
        &self,
        now_ms: i64,
    ) -> Result<Vec<ClientOutboxLinkedClientV1>, DomainStoreErrorV1> {
        nonnegative(now_ms)?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_client_outbox_clients", error))?;
        Ok(
            linked_client_rows(&mut connection, now_ms, CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1)
                .await?
                .into_iter()
                .map(|(client, _)| client)
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentIdV1, CURRENT_STORE_SCHEMA_VERSION, ClientOutboxChildOutcomeV1, ClientOutboxClientV1,
        ClientOutboxOutcomeV1, ClientOutboxSettlementV1, DomainStore, OperationIdV1,
    };
    use tempfile::TempDir;

    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;
    const LAPTOP: &str = "laptop-0123456789abcdef";
    const DESKTOP: &str = "desktop-0123456789abcdef";

    async fn store() -> (TempDir, SqliteDomainStore) {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        (root, store)
    }

    fn id(n: u32) -> String {
        format!("{n:032x}")
    }

    fn sender(agent: &str) -> ClientOutboxSenderV1 {
        ClientOutboxSenderV1::of(AgentIdV1::new(agent).unwrap(), agent)
    }

    fn send_to(recipient: &str, text: &str, client_id: Option<&str>) -> ClientOutboxSendRequestV1 {
        ClientOutboxSendRequestV1 {
            schema_version: 1,
            client_id: client_id.map(String::from),
            recipient: ClientOutboxRecipientV1::Name(recipient.into()),
            content: ClientOutboxContentV1::Message { text: text.into() },
        }
    }

    fn read_request(client_id: &str, after: u64, accepts: &[&str]) -> ClientOutboxReadRequestV1 {
        ClientOutboxReadRequestV1 {
            schema_version: 1,
            client: ClientOutboxClientV1 {
                client_id: client_id.into(),
                label: "a computer".into(),
            },
            after_sequence: after,
            wait_ms: 0,
            accepts: accepts.iter().map(|kind| (*kind).to_owned()).collect(),
        }
    }

    async fn read(
        store: &SqliteDomainStore,
        client_id: &str,
        after: u64,
        now: i64,
    ) -> ClientOutboxPageV1 {
        store
            .client_outbox_read(
                &read_request(client_id, after, &["message"]),
                "epoch-a",
                now,
            )
            .await
            .unwrap()
            .unwrap()
    }

    fn entries(page: &ClientOutboxPageV1) -> Vec<ClientOutboxEntryV1> {
        page.entries
            .iter()
            .map(|value| ClientOutboxEntryV1::read(value).unwrap())
            .collect()
    }

    fn settle(
        client_id: &str,
        entry_id: &str,
        outcome: ClientOutboxOutcomeV1,
    ) -> ClientOutboxSettleRequestV1 {
        ClientOutboxSettleRequestV1 {
            schema_version: 1,
            client_id: client_id.into(),
            settlements: vec![ClientOutboxSettlementV1 {
                entry_id: entry_id.into(),
                outcome,
            }],
        }
    }

    async fn send(
        store: &SqliteDomainStore,
        n: u32,
        agent: &str,
        recipient: &str,
        now: i64,
    ) -> Result<ClientOutboxStatusV1, ClientOutboxSendRefusalV1> {
        store
            .client_outbox_send(
                &id(n),
                "epoch-a",
                &send_to(recipient, "hi", None),
                &sender(agent),
                now,
            )
            .await
            .unwrap()
    }

    async fn state(store: &SqliteDomainStore, n: u32, now: i64) -> Option<ClientOutboxStateV1> {
        store
            .client_outbox_status(&id(n), now)
            .await
            .unwrap()
            .map(|status| status.state)
    }

    /// The refusal at `limit`, where `count` entries left at `at_ms` wait and
    /// the computer last read then.
    fn full_with(limit: ClientOutboxLimitV1, count: u32, at_ms: i64) -> ClientOutboxSendRefusalV1 {
        ClientOutboxSendRefusalV1::Full(ClientOutboxFullV1 {
            limit,
            count,
            oldest_created_at_ms: at_ms,
            computer_last_read_at_ms: Some(at_ms),
        })
    }

    fn result(operation: &str, outcome: ClientOutboxChildOutcomeV1) -> ClientOutboxContentV1 {
        ClientOutboxContentV1::ChildResult {
            operation_id: OperationIdV1::new(operation).unwrap(),
            outcome,
            response: None,
        }
    }

    async fn put_result(
        store: &SqliteDomainStore,
        n: u32,
        content: &ClientOutboxContentV1,
        now: i64,
    ) -> Result<bool, ClientOutboxSendRefusalV1> {
        let parent = AgentSpawnParentClientV1 {
            client_id: LAPTOP.into(),
            agent_id: AgentIdV1::new("claude-1").unwrap(),
        };
        store
            .client_outbox_put_child_result(
                &id(n),
                "epoch-a",
                &parent,
                &sender("child-1"),
                content,
                now,
            )
            .await
            .unwrap()
    }

    /// A child's result waits only for a linked computer, for the parent by
    /// Agent ID, and a newer result of the same Run replaces the one still
    /// waiting; another Run's stays. An outcome already left isn't left
    /// again, also once its entry is forgotten. A reader that doesn't name
    /// the kind never gets one: it settles `unsupported`.
    #[tokio::test]
    async fn a_child_result_waits_once_per_run_for_a_linked_computer() {
        let (_root, store) = store().await;
        let turn = result(
            "operation-child-1",
            ClientOutboxChildOutcomeV1::TurnCompleted,
        );
        let other = result(
            "operation-child-2",
            ClientOutboxChildOutcomeV1::InputRequired,
        );
        let exited = result("operation-child-1", ClientOutboxChildOutcomeV1::Exited);
        assert_eq!(
            put_result(&store, 1, &turn, HOUR).await,
            Err(ClientOutboxSendRefusalV1::ClientUnknown)
        );
        read(&store, LAPTOP, 0, HOUR).await;
        put_result(&store, 1, &turn, HOUR).await.unwrap();
        put_result(&store, 2, &other, HOUR).await.unwrap();
        put_result(&store, 3, &exited, HOUR).await.unwrap();
        assert_eq!(
            state(&store, 1, HOUR).await,
            Some(ClientOutboxStateV1::Expired)
        );
        // Left again under the ID that names it, an outcome stays as it was:
        // it neither comes back nor replaces the newer one.
        put_result(&store, 1, &turn, HOUR).await.unwrap();
        assert_eq!(
            state(&store, 1, HOUR).await,
            Some(ClientOutboxStateV1::Expired)
        );
        let page = store
            .client_outbox_read(
                &read_request(LAPTOP, 0, &["message", "child_result"]),
                "epoch-a",
                HOUR,
            )
            .await
            .unwrap()
            .unwrap();
        let handed = entries(&page);
        assert_eq!(
            handed
                .iter()
                .map(|entry| entry.entry_id.clone())
                .collect::<Vec<_>>(),
            [id(2), id(3)]
        );
        assert_eq!(
            handed[1].recipient,
            ClientOutboxRecipientV1::AgentId(AgentIdV1::new("claude-1").unwrap())
        );
        assert_eq!(handed[1].content, exited);
        // A reader that accepts only messages: each settles `unsupported`.
        assert!(read(&store, LAPTOP, 0, HOUR).await.entries.is_empty());
        assert_eq!(
            state(&store, 3, HOUR).await,
            Some(ClientOutboxStateV1::Unsupported)
        );
        // Long after their entries were forgotten, the outcomes last left
        // for each Run aren't left again.
        sqlx::query("DELETE FROM client_outbox_entries")
            .execute(&store.pool)
            .await
            .unwrap();
        put_result(&store, 2, &other, HOUR).await.unwrap();
        put_result(&store, 3, &exited, HOUR).await.unwrap();
        assert_eq!(state(&store, 2, HOUR).await, None);
        assert_eq!(state(&store, 3, HOUR).await, None);
        // Only a child's result goes this way.
        assert!(
            store
                .client_outbox_put_child_result(
                    &id(4),
                    "epoch-a",
                    &AgentSpawnParentClientV1 {
                        client_id: LAPTOP.into(),
                        agent_id: AgentIdV1::new("claude-1").unwrap(),
                    },
                    &sender("child-1"),
                    &ClientOutboxContentV1::Message { text: "hi".into() },
                    HOUR,
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_quiet_child_needs_a_matching_reader_and_never_displaces_a_result() {
        let (_root, store) = store().await;
        let run = "operation-child-1";
        let quiet = result(run, ClientOutboxChildOutcomeV1::Quiet);
        let turn = result(run, ClientOutboxChildOutcomeV1::TurnCompleted);
        let page = async |kinds: &[&str]| {
            store
                .client_outbox_read(&read_request(LAPTOP, 0, kinds), "epoch-a", HOUR)
                .await
                .unwrap()
                .unwrap()
        };
        let old = &["message", "child_result"];
        let current = &["message", "child_result", "child_quiet"];
        page(old).await;
        assert_eq!(
            put_result(&store, 2, &quiet, HOUR).await,
            Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
        );
        assert_eq!(state(&store, 2, HOUR).await, None);

        put_result(&store, 1, &turn, HOUR).await.unwrap();
        page(current).await;
        assert!(!put_result(&store, 2, &quiet, HOUR).await.unwrap());
        assert_eq!(state(&store, 2, HOUR).await, None);
        assert_eq!(entries(&page(current).await)[0].content, turn);
        store
            .client_outbox_settle(
                &settle(LAPTOP, &id(1), ClientOutboxOutcomeV1::Delivered),
                HOUR,
            )
            .await
            .unwrap();
        assert!(put_result(&store, 2, &quiet, HOUR).await.unwrap());
        assert_eq!(entries(&page(current).await)[0].content, quiet);

        // Downgrade after queueing. The next ordinary result still arrives.
        assert!(page(old).await.entries.is_empty());
        assert_eq!(
            state(&store, 2, HOUR).await,
            Some(ClientOutboxStateV1::Unsupported)
        );
        put_result(&store, 3, &turn, HOUR).await.unwrap();
        assert_eq!(entries(&page(old).await)[0].content, turn);
    }

    /// An agent's waiting messages and its children's waiting results are
    /// bounded apart: results never fill the 64 messages one agent may have
    /// waiting, nor wait behind them. Only the computer's bound holds both.
    #[tokio::test]
    async fn child_results_and_messages_wait_apart() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, HOUR).await;
        let to_parent = |text: &str| ClientOutboxSendRequestV1 {
            schema_version: 1,
            client_id: None,
            recipient: ClientOutboxRecipientV1::AgentId(AgentIdV1::new("claude-1").unwrap()),
            content: ClientOutboxContentV1::Message { text: text.into() },
        };
        for n in 0..40 {
            let run = result(
                &format!("operation-child-{n}"),
                ClientOutboxChildOutcomeV1::TurnCompleted,
            );
            put_result(&store, n + 1, &run, HOUR).await.unwrap();
        }
        for n in 0..CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1 {
            store
                .client_outbox_send(
                    &id(100 + n),
                    "epoch-a",
                    &to_parent("hi"),
                    &sender("work-3"),
                    HOUR,
                )
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(
            store
                .client_outbox_send(
                    &id(200),
                    "epoch-a",
                    &to_parent("hi"),
                    &sender("work-3"),
                    HOUR
                )
                .await
                .unwrap(),
            Err(full_with(
                ClientOutboxLimitV1::Recipient,
                CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1,
                HOUR
            ))
        );
        let late = result("operation-child-late", ClientOutboxChildOutcomeV1::Exited);
        put_result(&store, 300, &late, HOUR).await.unwrap();
    }

    #[tokio::test]
    async fn a_beginning_names_only_messages_its_sender_left() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, HOUR).await;
        send(&store, 0x10, "child-1", "claude-1", HOUR)
            .await
            .unwrap();
        send(&store, 0x11, "child-1", "claude-1", HOUR)
            .await
            .unwrap();
        let turn = result(
            "operation-child-1",
            ClientOutboxChildOutcomeV1::TurnCompleted,
        );
        put_result(&store, 0x20, &turn, HOUR).await.unwrap();
        let begun = async |beginning: &str, agent: &str| {
            store
                .client_outbox_messages_beginning(beginning, &AgentIdV1::new(agent).unwrap())
                .await
                .unwrap()
        };
        let whole = id(0x11);
        assert_eq!(begun(&whole, "child-1").await, vec![whole.clone()]);
        // One character less fits both messages.
        assert_eq!(
            begun(&whole[..31], "child-1").await,
            vec![id(0x10), id(0x11)]
        );
        assert!(begun(&whole[..31], "child-2").await.is_empty());
        // The result of its Run is this backend's own entry, not its message.
        assert!(begun(&id(0x20)[..31], "child-1").await.is_empty());
    }

    #[tokio::test]
    async fn a_message_reaches_only_a_linked_computer() {
        let (_root, store) = store().await;
        assert_eq!(
            send(&store, 1, "work-3", "claude-1", HOUR).await,
            Err(ClientOutboxSendRefusalV1::NoLinkedClient)
        );
        let first = read(&store, LAPTOP, 0, HOUR).await;
        assert!(first.entries.is_empty());
        assert_eq!(first.epoch, "epoch-a");
        let status = send(&store, 1, "work-3", "claude-1", 2 * HOUR)
            .await
            .unwrap();
        assert_eq!(status.client_id, LAPTOP);
        assert_eq!(status.state, ClientOutboxStateV1::Queued);
        // The epoch was minted once; a later candidate doesn't replace it.
        let page = store
            .client_outbox_read(&read_request(LAPTOP, 0, &["message"]), "epoch-b", 3 * HOUR)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.epoch, "epoch-a");
        let read = entries(&page);
        assert_eq!(read[0].sender.name.as_deref(), Some("work-3"));
        assert_eq!(page.next_sequence, read[0].sequence);
        assert!(!page.more);
    }

    #[tokio::test]
    async fn a_new_outbox_has_a_new_epoch_and_starts_again() {
        let (_one, first) = store().await;
        let (_two, second) = store().await;
        // Each outbox mints its own epoch the first time it is read.
        read(&first, LAPTOP, 0, 0).await;
        second
            .client_outbox_read(&read_request(LAPTOP, 0, &["message"]), "epoch-b", 0)
            .await
            .unwrap()
            .unwrap();
        send(&first, 1, "work-3", "claude-1", 0).await.unwrap();
        send(&first, 2, "work-3", "claude-1", 0).await.unwrap();
        send(&second, 3, "work-3", "claude-1", 0).await.unwrap();
        let old = read(&first, LAPTOP, 0, 0).await;
        let new = second
            .client_outbox_read(&read_request(LAPTOP, 0, &["message"]), "epoch-b", 0)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(old.epoch, new.epoch);
        // A reader that sees a new epoch reads from 0 again and finds the
        // new outbox's first entry.
        assert_eq!(entries(&new)[0].sequence, 1);
        assert_eq!(entries(&new)[0].entry_id, id(3));
    }

    #[tokio::test]
    async fn several_linked_computers_need_a_choice() {
        let (_root, store) = store().await;
        for client in [LAPTOP, DESKTOP] {
            read(&store, client, 0, HOUR).await;
        }
        assert_eq!(
            send(&store, 1, "work-3", "claude-1", HOUR).await,
            Err(ClientOutboxSendRefusalV1::ClientAmbiguous)
        );
        assert_eq!(store.client_outbox_clients(HOUR).await.unwrap().len(), 2);
        let unknown = store
            .client_outbox_send(
                &id(1),
                "epoch-a",
                &send_to("claude-1", "hi", Some("nobody-0123456789")),
                &sender("work-3"),
                HOUR,
            )
            .await
            .unwrap();
        assert_eq!(unknown, Err(ClientOutboxSendRefusalV1::ClientUnknown));
        let named = store
            .client_outbox_send(
                &id(1),
                "epoch-a",
                &send_to("claude-1", "hi", Some(DESKTOP)),
                &sender("work-3"),
                HOUR,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(named.client_id, DESKTOP);
        assert!(
            read(&store, LAPTOP, 0, HOUR).await.entries.is_empty(),
            "another computer's entry is not read"
        );
    }

    #[tokio::test]
    async fn a_link_lasts_a_week_after_the_last_read() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, HOUR).await;
        send(
            &store,
            1,
            "work-3",
            "claude-1",
            HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1 - 1,
        )
        .await
        .unwrap();
        assert_eq!(
            send(
                &store,
                2,
                "work-3",
                "claude-1",
                HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1
            )
            .await,
            Err(ClientOutboxSendRefusalV1::NoLinkedClient)
        );
        assert!(
            store
                .client_outbox_clients(HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn at_most_thirty_two_computers_link_and_stopped_ones_are_forgotten() {
        let (_root, store) = store().await;
        for n in 0..CLIENT_OUTBOX_MAX_CLIENTS_V1 {
            let client = format!("computer-{n:016}");
            read(&store, &client, 0, HOUR + i64::from(n)).await;
        }
        let refused = store
            .client_outbox_read(
                &read_request("computer-latecomer", 0, &["message"]),
                "epoch-a",
                2 * HOUR,
            )
            .await
            .unwrap();
        assert_eq!(refused, Err(ClientOutboxReadRefusalV1::ClientsFull));
        // A linked one still reads.
        read(&store, "computer-0000000000000000", 0, 2 * HOUR).await;
        let listed = store.client_outbox_clients(2 * HOUR).await.unwrap();
        assert_eq!(listed.len(), CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1);
        assert_eq!(listed[0].client_id, "computer-0000000000000000");
        // A link time after they stopped, only the one that read stays.
        let later = HOUR + i64::from(CLIENT_OUTBOX_MAX_CLIENTS_V1) + CLIENT_OUTBOX_LINK_TTL_MS_V1;
        read(&store, "computer-latecomer", 0, later).await;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_outbox_clients")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn each_settlement_has_its_result_and_the_first_one_stands() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, HOUR).await;
        send(&store, 1, "work-3", "claude-1", HOUR).await.unwrap();
        let mut request = settle(LAPTOP, &id(1), ClientOutboxOutcomeV1::Delivered);
        request.settlements.push(ClientOutboxSettlementV1 {
            entry_id: id(2),
            outcome: ClientOutboxOutcomeV1::Delivered,
        });
        let results = store.client_outbox_settle(&request, HOUR).await.unwrap();
        assert_eq!(results[0].result, ClientOutboxSettleResultKindV1::Settled);
        assert_eq!(results[1].result, ClientOutboxSettleResultKindV1::Unknown);
        // Another computer can't settle it, and a second settlement changes
        // nothing.
        let other = store
            .client_outbox_settle(
                &settle(DESKTOP, &id(1), ClientOutboxOutcomeV1::NotDelivered),
                HOUR,
            )
            .await
            .unwrap();
        assert_eq!(other[0].result, ClientOutboxSettleResultKindV1::Unknown);
        let again = store
            .client_outbox_settle(
                &settle(LAPTOP, &id(1), ClientOutboxOutcomeV1::NotDelivered),
                HOUR,
            )
            .await
            .unwrap();
        assert_eq!(
            again[0].result,
            ClientOutboxSettleResultKindV1::AlreadySettled
        );
        assert_eq!(again[0].state, Some(ClientOutboxStateV1::Delivered));
        assert_eq!(
            state(&store, 1, 2 * HOUR).await,
            Some(ClientOutboxStateV1::Delivered)
        );
        assert!(
            read(&store, LAPTOP, 0, HOUR).await.entries.is_empty(),
            "a settled entry is not read again"
        );
        // What it said is gone; where it stood stays.
        let record: Option<String> =
            sqlx::query_scalar("SELECT record_json FROM client_outbox_entries")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(record, None);
    }

    #[tokio::test]
    async fn nothing_is_handed_out_near_expiry_and_delivered_never_replaces_expired() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        let status = send(&store, 1, "work-3", "claude-1", 0).await.unwrap();
        let margin = status.expires_at_ms - CLIENT_OUTBOX_HAND_OUT_MARGIN_MS_V1;
        assert_eq!(read(&store, LAPTOP, 0, margin - 1).await.entries.len(), 1);
        assert!(read(&store, LAPTOP, 0, margin).await.entries.is_empty());
        assert_eq!(
            state(&store, 1, margin).await,
            Some(ClientOutboxStateV1::Queued)
        );
        let late = store
            .client_outbox_settle(
                &settle(LAPTOP, &id(1), ClientOutboxOutcomeV1::Delivered),
                status.expires_at_ms,
            )
            .await
            .unwrap();
        assert_eq!(
            late[0].result,
            ClientOutboxSettleResultKindV1::AlreadySettled
        );
        assert_eq!(late[0].state, Some(ClientOutboxStateV1::Expired));
        assert_eq!(
            store
                .client_outbox_status(&id(1), status.expires_at_ms + CLIENT_OUTBOX_ENTRY_TTL_MS_V1)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn pages_are_bounded_and_sequences_never_go_back() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        for n in 1..=20 {
            send(&store, n, &format!("work-{}", n % 4), "claude-1", 0)
                .await
                .ok();
        }
        // The per-recipient bound is 64, so all 20 wait.
        let page = read(&store, LAPTOP, 0, 0).await;
        assert_eq!(page.entries.len(), CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1);
        assert!(page.more);
        let rest = read(&store, LAPTOP, page.next_sequence, 0).await;
        assert_eq!(rest.entries.len(), 4);
        assert!(!rest.more);
        for n in 1..=20 {
            store
                .client_outbox_settle(&settle(LAPTOP, &id(n), ClientOutboxOutcomeV1::Delivered), 0)
                .await
                .unwrap();
        }
        // Forget everything; the next entry still comes after.
        read(&store, LAPTOP, 0, CLIENT_OUTBOX_ENTRY_TTL_MS_V1).await;
        let next = send(
            &store,
            21,
            "work-3",
            "claude-1",
            CLIENT_OUTBOX_ENTRY_TTL_MS_V1,
        )
        .await
        .unwrap();
        let page = read(
            &store,
            LAPTOP,
            rest.next_sequence,
            CLIENT_OUTBOX_ENTRY_TTL_MS_V1,
        )
        .await;
        assert_eq!(entries(&page)[0].entry_id, next.entry_id);
        assert!(entries(&page)[0].sequence > rest.next_sequence);
    }

    #[tokio::test]
    async fn a_page_of_the_largest_messages_stays_under_its_byte_bound() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        // Quotes double when JSON escapes them.
        let text = "\"".repeat(dure_app::CLIENT_OUTBOX_MAX_TEXT_BYTES_V1);
        for n in 1..=16 {
            store
                .client_outbox_send(
                    &id(n),
                    "epoch-a",
                    &send_to(&format!("agent-{n}"), &text, None),
                    &sender(&format!("work-{n}")),
                    0,
                )
                .await
                .unwrap()
                .unwrap();
        }
        let page = read(&store, LAPTOP, 0, 0).await;
        let bytes: usize = page
            .entries
            .iter()
            .map(|entry| entry.to_string().len())
            .sum();
        assert!(bytes <= CLIENT_OUTBOX_MAX_PAGE_BYTES_V1, "{bytes}");
        assert!(page.more);
        assert!(serde_json::to_vec(&page).unwrap().len() < CLIENT_OUTBOX_MAX_PAGE_BYTES_V1 + 1024);
    }

    #[tokio::test]
    async fn waiting_entries_are_bounded_per_recipient_computer_and_sender() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        let mut n = 0;
        // One agent on the computer: 64, the oldest left at 0, the others at 1.
        for k in 0..CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1 {
            n += 1;
            send(
                &store,
                n,
                &format!("work-{}", n % 8),
                "claude-1",
                i64::from(k.min(1)),
            )
            .await
            .unwrap();
        }
        read(&store, LAPTOP, 0, 2).await;
        assert_eq!(
            send(&store, 999, "work-9", "claude-1", 3).await,
            Err(ClientOutboxSendRefusalV1::Full(ClientOutboxFullV1 {
                limit: ClientOutboxLimitV1::Recipient,
                count: CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1,
                oldest_created_at_ms: 0,
                computer_last_read_at_ms: Some(2),
            }))
        );
        // The read after sets the time the next refusals say.
        read(&store, LAPTOP, 0, 0).await;
        // One sender: 128, over every recipient.
        for k in 0..CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1 {
            n += 1;
            send(&store, n, "work-lone", &format!("agent-{}", k % 4), 0)
                .await
                .unwrap();
        }
        assert_eq!(
            send(&store, 998, "work-lone", "agent-new", 0).await,
            Err(full_with(
                ClientOutboxLimitV1::Sender,
                CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1,
                0
            ))
        );
        // One computer: 512.
        let mut agent = 0;
        while n < CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1 {
            n += 1;
            agent += 1;
            send(
                &store,
                n,
                &format!("filler-{}", agent / 32),
                &format!("agent-{}", agent / 16),
                0,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            send(&store, 997, "work-other", "agent-other", 0).await,
            Err(full_with(
                ClientOutboxLimitV1::Computer,
                CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1,
                0
            ))
        );
    }

    #[tokio::test]
    async fn settled_rows_are_bounded_and_never_block_a_new_message() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        let row_count = |store: &SqliteDomainStore, sql: &'static str, value: &'static str| {
            let pool = store.pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(sql)
                    .bind(value)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        // One sender settles more than its row bound: its oldest settled
        // rows are forgotten, and it can still send.
        for n in 0..CLIENT_OUTBOX_MAX_ROWS_PER_SENDER_V1 + 10 {
            send(
                &store,
                n,
                "work-3",
                &format!("agent-{}", n % 16),
                i64::from(n),
            )
            .await
            .unwrap();
            store
                .client_outbox_settle(
                    &settle(LAPTOP, &id(n), ClientOutboxOutcomeV1::Delivered),
                    i64::from(n),
                )
                .await
                .unwrap();
        }
        assert_eq!(
            row_count(&store, ROWS_FROM_SENDER, "work-3").await,
            i64::from(CLIENT_OUTBOX_MAX_ROWS_PER_SENDER_V1)
        );
        assert_eq!(
            state(&store, 0, 1_000).await,
            None,
            "the oldest settled row went first"
        );
        // Many senders together reach the computer's bound; settled rows
        // make room, so the computer is never blocked.
        let mut n = 100_000;
        for sender_index in 0..5 {
            for _ in 0..CLIENT_OUTBOX_MAX_ROWS_PER_SENDER_V1 {
                n += 1;
                let agent = format!("filler-{sender_index}");
                store
                    .client_outbox_send(
                        &id(n),
                        "epoch-a",
                        &send_to("agent-x", "hi", None),
                        &sender(&agent),
                        2_000,
                    )
                    .await
                    .unwrap()
                    .unwrap();
                store
                    .client_outbox_settle(
                        &settle(LAPTOP, &id(n), ClientOutboxOutcomeV1::Delivered),
                        2_000,
                    )
                    .await
                    .unwrap();
            }
        }
        assert!(
            row_count(&store, ROWS_FOR_CLIENT, LAPTOP).await
                <= i64::from(CLIENT_OUTBOX_MAX_ROWS_PER_CLIENT_V1)
        );
        send(&store, 999_999, "work-new", "agent-y", 3_000)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_entry_the_computer_cannot_take_settles_unsupported_and_the_read_goes_on() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        for n in 1..=3 {
            send(&store, n, "work-3", "claude-1", 0).await.unwrap();
        }
        // A row this build can't decode, as a newer release may leave.
        sqlx::query(
            "UPDATE client_outbox_entries SET record_json = '{\"newer\":true}' WHERE entry_id = ?1",
        )
        .bind(id(1))
        .execute(&store.pool)
        .await
        .unwrap();
        let page = read(&store, LAPTOP, 0, 0).await;
        assert_eq!(
            entries(&page)
                .iter()
                .map(|entry| entry.entry_id.clone())
                .collect::<Vec<_>>(),
            [id(2), id(3)]
        );
        assert_eq!(
            state(&store, 1, 0).await,
            Some(ClientOutboxStateV1::Unsupported)
        );
        // A kind the computer doesn't name settles the same way.
        send(&store, 4, "work-3", "claude-1", 0).await.unwrap();
        let none = store
            .client_outbox_read(&read_request(LAPTOP, 3, &["child_result"]), "epoch-a", 0)
            .await
            .unwrap()
            .unwrap();
        assert!(none.entries.is_empty());
        assert_eq!(
            state(&store, 4, 0).await,
            Some(ClientOutboxStateV1::Unsupported)
        );
    }

    /// A relay, for an agent on another backend the computer reaches, is
    /// refused at send time when the computer's last read omitted `relay`,
    /// goes to a computer that advertises `relay`, and settles `unsupported`
    /// on read if the computer later stops advertising `relay` (or had no
    /// recorded `accepts` from before schema 133).
    #[tokio::test]
    async fn a_relay_goes_only_to_a_computer_that_names_the_feature() {
        let (_root, store) = store().await;
        read(&store, LAPTOP, 0, 0).await;
        let relay = |n: u32, profile: &str| ClientOutboxSendRequestV1 {
            recipient: ClientOutboxRecipientV1::Relay(dure_app::ClientOutboxRelayV1 {
                profile_id: profile.into(),
                agent_id: AgentIdV1::new("claude-1").unwrap(),
            }),
            ..send_to("claude-1", &format!("relay {n}"), None)
        };
        // A computer whose last read advertised only `message` is refused
        // immediately at send time without storing an entry.
        assert_eq!(
            store
                .client_outbox_send(
                    &id(1),
                    "epoch-a",
                    &relay(1, "gpu-box"),
                    &sender("work-3"),
                    0
                )
                .await
                .unwrap(),
            Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
        );
        assert_eq!(state(&store, 1, 0).await, None);
        // Once the computer advertises `relay`, the send succeeds.
        store
            .client_outbox_read(
                &read_request(LAPTOP, 0, &["message", "relay"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        for (n, profile) in [(1, "gpu-box"), (2, "gpu-box")] {
            store
                .client_outbox_send(&id(n), "epoch-a", &relay(n, profile), &sender("work-3"), 0)
                .await
                .unwrap()
                .unwrap();
        }
        send(&store, 3, "work-3", "claude-1", 0).await.unwrap();
        // If a subsequent read omits `relay` (e.g. downgrade), those queued
        // relays settle `unsupported` while plain messages are still handed out.
        let page = store
            .client_outbox_read(&read_request(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            entries(&page)
                .iter()
                .map(|entry| entry.entry_id.clone())
                .collect::<Vec<_>>(),
            [id(3)]
        );
        for n in [1, 2] {
            assert_eq!(
                state(&store, n, 0).await,
                Some(ClientOutboxStateV1::Unsupported)
            );
        }
        // Advertising `relay` again lets new relays be queued and delivered.
        store
            .client_outbox_read(
                &read_request(LAPTOP, page.next_sequence, &["message", "relay"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        store
            .client_outbox_send(
                &id(4),
                "epoch-a",
                &relay(4, "gpu-box"),
                &sender("work-3"),
                0,
            )
            .await
            .unwrap()
            .unwrap();
        let page = store
            .client_outbox_read(
                &read_request(LAPTOP, page.next_sequence, &["message", "relay"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        let handed = entries(&page);
        assert_eq!(handed.len(), 1);
        assert_eq!(
            handed[0].recipient,
            ClientOutboxRecipientV1::Relay(dure_app::ClientOutboxRelayV1 {
                profile_id: "gpu-box".into(),
                agent_id: AgentIdV1::new("claude-1").unwrap(),
            })
        );
        // A relay names a backend profile.
        let mut bad = relay(5, "gpu-box");
        bad.recipient = ClientOutboxRecipientV1::Relay(dure_app::ClientOutboxRelayV1 {
            profile_id: "GPU box".into(),
            agent_id: AgentIdV1::new("claude-1").unwrap(),
        });
        assert!(bad.validate().is_err());
    }

    #[tokio::test]
    async fn plain_word_names_go_only_to_a_computer_that_accepts_them() {
        let (_root, store) = store().await;
        // Older computer (v0.3.157) reads without `recipient_words`.
        read(&store, LAPTOP, 0, 0).await;
        for name in [
            "dure lead",
            "서버 메시지",
            "alpha/worker",
            "alpha/dure lead",
        ] {
            assert_eq!(
                send(&store, 1, "work-3", name, 0).await,
                Err(ClientOutboxSendRefusalV1::RecipientUnsupported),
                "{name}"
            );
        }
        assert_eq!(state(&store, 1, 0).await, None);
        // Plain single-token names without '/' still queue and deliver.
        send(&store, 2, "work-3", "claude-1", 0).await.unwrap();
        let page = read(&store, LAPTOP, 0, 0).await;
        let handed = entries(&page);
        assert_eq!(handed.len(), 1);
        assert_eq!(
            handed[0].recipient,
            ClientOutboxRecipientV1::Name("claude-1".into())
        );

        // Pre-133 NULL or malformed accepts_json falls back to queueing and
        // settles `unsupported` when the older computer next reads.
        for (entry_n, bad_accepts) in [(3, None), (4, Some("{invalid")), (5, Some("{}"))] {
            sqlx::query("UPDATE client_outbox_clients SET accepts_json = ?1 WHERE client_id = ?2")
                .bind(bad_accepts)
                .bind(LAPTOP)
                .execute(&store.pool)
                .await
                .unwrap();
            send(&store, entry_n, "work-3", "dure lead", 0)
                .await
                .unwrap();
        }
        send(&store, 6, "work-3", "alpha/worker", 0).await.unwrap();
        let page = read(&store, LAPTOP, page.next_sequence, 0).await;
        assert!(entries(&page).is_empty());
        for entry_n in 3..=6 {
            assert_eq!(
                state(&store, entry_n, 0).await,
                Some(ClientOutboxStateV1::Unsupported),
                "entry {entry_n}"
            );
        }

        // With two linked computers (older LAPTOP vs upgraded DESKTOP), an
        // explicit `--client` checks the named computer's recorded accepts.
        store
            .client_outbox_read(
                &read_request(DESKTOP, 0, &["message", "recipient_words"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .client_outbox_send(
                    &id(7),
                    "epoch-a",
                    &send_to("alpha/worker", "hello", Some(LAPTOP)),
                    &sender("work-3"),
                    0,
                )
                .await
                .unwrap(),
            Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
        );
        store
            .client_outbox_send(
                &id(8),
                "epoch-a",
                &send_to("alpha/worker", "hello", Some(DESKTOP)),
                &sender("work-3"),
                0,
            )
            .await
            .unwrap()
            .unwrap();
        let desktop_page = store
            .client_outbox_read(
                &read_request(DESKTOP, 0, &["message", "recipient_words"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            entries(&desktop_page)[0].recipient,
            ClientOutboxRecipientV1::Name("alpha/worker".into())
        );

        // Once LAPTOP upgrades and advertises `recipient_words`, plain words
        // and `project/name` both queue and are handed out to LAPTOP too.
        store
            .client_outbox_read(
                &read_request(LAPTOP, page.next_sequence, &["message", "recipient_words"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        store
            .client_outbox_send(
                &id(9),
                "epoch-a",
                &send_to("dure lead", "hello", Some(LAPTOP)),
                &sender("work-3"),
                0,
            )
            .await
            .unwrap()
            .unwrap();
        store
            .client_outbox_send(
                &id(10),
                "epoch-a",
                &send_to("alpha/worker", "hello", Some(LAPTOP)),
                &sender("work-3"),
                0,
            )
            .await
            .unwrap()
            .unwrap();
        let page = store
            .client_outbox_read(
                &read_request(LAPTOP, page.next_sequence, &["message", "recipient_words"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap()
            .unwrap();
        let handed = entries(&page);
        assert_eq!(handed.len(), 2);
        assert_eq!(
            handed[0].recipient,
            ClientOutboxRecipientV1::Name("dure lead".into())
        );
        assert_eq!(
            handed[1].recipient,
            ClientOutboxRecipientV1::Name("alpha/worker".into())
        );
    }

    #[tokio::test]
    async fn schema_sixty_seven_gains_the_outbox() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_outbox_entries",
            "DROP TABLE client_outbox_clients",
            "DROP TABLE client_outbox_meta",
            "UPDATE store_metadata SET schema_version = 67",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        read(&migrated, LAPTOP, 0, 0).await;
        send(&migrated, 1, "work-3", "claude-1", 0).await.unwrap();
    }

    #[tokio::test]
    async fn schema_one_thirty_two_gains_client_accepts() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_outbox_clients",
            CREATE_CLIENTS,
            CREATE_CLIENTS_SEEN_INDEX,
            "UPDATE store_metadata SET schema_version = 132",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms) \
             VALUES (?1, 'laptop', 1000)",
        )
        .bind(LAPTOP)
        .execute(&store.pool)
        .await
        .unwrap();
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        // Existing pre-133 row has NULL accepts_json, so a send before the next
        // read still queues and settles unsupported once the older client reads.
        send(&migrated, 1, "work-3", "dure lead", 1_000)
            .await
            .unwrap();
        let page = read(&migrated, LAPTOP, 0, 1_000).await;
        assert!(entries(&page).is_empty());
        assert_eq!(
            state(&migrated, 1, 1_000).await,
            Some(ClientOutboxStateV1::Unsupported)
        );
        // Now that accepts_json is recorded without `recipient_words`, the next
        // plain-word or project/name send is refused immediately.
        assert_eq!(
            send(&migrated, 2, "work-3", "dure lead", 1_000).await,
            Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
        );
        assert_eq!(
            send(&migrated, 3, "work-3", "alpha/worker", 1_000).await,
            Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
        );
    }
}
