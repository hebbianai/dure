//! The client outbox (#1799): entries agents here leave for an agent on a
//! computer that uses this backend, the computers that read them, and where
//! each entry stands. Every operation first expires entries whose time ran
//! out and forgets settled ones a week after they settled.

use dure_app::{
    CLIENT_OUTBOX_ENTRY_TTL_MS_V1, CLIENT_OUTBOX_LINK_TTL_MS_V1,
    CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1, CLIENT_OUTBOX_MAX_PAGE_BYTES_V1,
    CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1, CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1,
    CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1, CLIENT_OUTBOX_SCHEMA_VERSION_V1, ClientOutboxEntryV1,
    ClientOutboxLinkedClientV1, ClientOutboxPageV1, ClientOutboxReadRequestV1,
    ClientOutboxSendRefusalV1, ClientOutboxSendRequestV1, ClientOutboxSenderV1,
    ClientOutboxSettleRequestV1, ClientOutboxStateV1, ClientOutboxStatusV1, DomainStoreErrorV1,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

/// Entries, one row each. `sequence` orders a computer's reads and never
/// goes back (`client_outbox_meta.next_sequence`), even after old rows are
/// forgotten.
pub(crate) const CREATE_ENTRIES: &str = r#"
CREATE TABLE IF NOT EXISTS client_outbox_entries (
    entry_id TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE,
    client_id TEXT NOT NULL,
    sender_agent_id TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    settled_at_ms INTEGER,
    record_json TEXT NOT NULL
)
"#;

pub(crate) const CREATE_ENTRIES_CLIENT_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_client
    ON client_outbox_entries (client_id, state, sequence)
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

fn decode(source: &str) -> Result<ClientOutboxEntryV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("client outbox entry", error))
}

fn state(value: &str) -> Result<ClientOutboxStateV1, DomainStoreErrorV1> {
    ClientOutboxStateV1::parse(value).ok_or(DomainStoreErrorV1::InvalidRecord {
        field: "clientOutbox.state",
        reason: "unknown".into(),
    })
}

fn nonnegative(now_ms: i64) -> Result<(), DomainStoreErrorV1> {
    if now_ms < 0 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "nowMs",
            reason: "must be nonnegative".into(),
        });
    }
    Ok(())
}

/// Expires what waited too long, forgets what settled a week ago and the
/// computers that haven't read for as long.
async fn tidy(connection: &mut SqliteConnection, now_ms: i64) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "UPDATE client_outbox_entries SET state = 'expired', settled_at_ms = ?1 \
        WHERE state = 'queued' AND expires_at_ms <= ?1",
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
/// first.
async fn linked_clients(
    connection: &mut SqliteConnection,
    now_ms: i64,
    limit: usize,
) -> Result<Vec<ClientOutboxLinkedClientV1>, DomainStoreErrorV1> {
    Ok(sqlx::query_as::<_, (String, String, i64)>(
        "SELECT client_id, label, last_seen_at_ms FROM client_outbox_clients \
        WHERE last_seen_at_ms > ?1 ORDER BY last_seen_at_ms DESC, client_id LIMIT ?2",
    )
    .bind(now_ms.saturating_sub(CLIENT_OUTBOX_LINK_TTL_MS_V1))
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_client_outbox_clients", error))?
    .into_iter()
    .map(
        |(client_id, label, last_seen_at_ms)| ClientOutboxLinkedClientV1 {
            client_id,
            label,
            last_seen_at_ms,
        },
    )
    .collect())
}

/// Whether this computer read within the link time.
async fn is_linked(
    connection: &mut SqliteConnection,
    client_id: &str,
    now_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM client_outbox_clients WHERE client_id = ?1 AND last_seen_at_ms > ?2",
    )
    .bind(client_id)
    .bind(now_ms.saturating_sub(CLIENT_OUTBOX_LINK_TTL_MS_V1))
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_client_outbox_clients", error))?;
    Ok(count > 0)
}

/// How many entries wait for a computer, or from a sender.
async fn waiting(
    connection: &mut SqliteConnection,
    query: &'static str,
    value: &str,
) -> Result<u32, DomainStoreErrorV1> {
    let count: i64 = sqlx::query_scalar(query)
        .bind(value)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("count_client_outbox", error))?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

const WAITING_FOR_CLIENT: &str =
    "SELECT COUNT(*) FROM client_outbox_entries WHERE state = 'queued' AND client_id = ?1";
const WAITING_FROM_SENDER: &str =
    "SELECT COUNT(*) FROM client_outbox_entries WHERE state = 'queued' AND sender_agent_id = ?1";

fn status_of(
    entry: &ClientOutboxEntryV1,
    state: ClientOutboxStateV1,
    settled_at_ms: Option<i64>,
) -> ClientOutboxStatusV1 {
    ClientOutboxStatusV1 {
        schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
        entry_id: entry.entry_id.clone(),
        client_id: entry.client_id.clone(),
        state,
        created_at_ms: entry.created_at_ms,
        expires_at_ms: entry.expires_at_ms,
        settled_at_ms,
    }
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
        let client_id = match &request.client_id {
            Some(named) if is_linked(&mut transaction, named, now_ms).await? => named.clone(),
            Some(_) => return Ok(Err(ClientOutboxSendRefusalV1::ClientUnknown)),
            None => match linked_clients(&mut transaction, now_ms, 2)
                .await?
                .as_slice()
            {
                [] => return Ok(Err(ClientOutboxSendRefusalV1::NoLinkedClient)),
                [only] => only.client_id.clone(),
                _ => return Ok(Err(ClientOutboxSendRefusalV1::ClientAmbiguous)),
            },
        };
        if waiting(&mut transaction, WAITING_FOR_CLIENT, &client_id).await?
            >= CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1
            || waiting(
                &mut transaction,
                WAITING_FROM_SENDER,
                sender.agent_id.as_str(),
            )
            .await?
                >= CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1
        {
            return Ok(Err(ClientOutboxSendRefusalV1::Full));
        }
        let (_, sequence) = meta(&mut transaction, epoch_candidate).await?;
        let entry = ClientOutboxEntryV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            entry_id: entry_id.to_owned(),
            sequence: u64::try_from(sequence).unwrap_or_default(),
            client_id,
            recipient: request.recipient.clone(),
            sender: sender.clone(),
            content: request.content.clone(),
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(CLIENT_OUTBOX_ENTRY_TTL_MS_V1),
        };
        entry.validate()?;
        let record = serde_json::to_string(&entry)
            .map_err(|error| serialization("client outbox entry", error))?;
        sqlx::query(
            "INSERT INTO client_outbox_entries (entry_id, sequence, client_id, \
            sender_agent_id, state, created_at_ms, expires_at_ms, settled_at_ms, record_json) \
            VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, NULL, ?7)",
        )
        .bind(&entry.entry_id)
        .bind(sequence)
        .bind(&entry.client_id)
        .bind(entry.sender.agent_id.as_str())
        .bind(entry.created_at_ms)
        .bind(entry.expires_at_ms)
        .bind(&record)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_send", error))?;
        sqlx::query("UPDATE client_outbox_meta SET next_sequence = ?1 WHERE singleton = 1")
            .bind(sequence + 1)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("client_outbox_send", error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_send", error))?;
        Ok(Ok(status_of(&entry, ClientOutboxStateV1::Queued, None)))
    }

    /// A computer's next page: its waiting entries after `afterSequence`, at
    /// most 16 and 256 KiB. Reading links the computer (or renews its link)
    /// under the label it gives. An entry of a kind it doesn't accept is
    /// settled `unsupported` here and left out.
    pub async fn client_outbox_read(
        &self,
        request: &ClientOutboxReadRequestV1,
        epoch_candidate: &str,
        now_ms: i64,
    ) -> Result<ClientOutboxPageV1, DomainStoreErrorV1> {
        request.validate()?;
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_read")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let (epoch, _) = meta(&mut transaction, epoch_candidate).await?;
        sqlx::query(
            "INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms) \
            VALUES (?1, ?2, ?3) ON CONFLICT (client_id) DO UPDATE SET \
            label = excluded.label, last_seen_at_ms = excluded.last_seen_at_ms",
        )
        .bind(&request.client.client_id)
        .bind(&request.client.label)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_read", error))?;
        // A computer has at most CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1
        // entries waiting, so this reads a bounded set.
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT entry_id, record_json FROM client_outbox_entries \
            WHERE client_id = ?1 AND state = 'queued' AND sequence > ?2 ORDER BY sequence",
        )
        .bind(&request.client.client_id)
        .bind(i64::try_from(request.after_sequence).unwrap_or(i64::MAX))
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_read", error))?;
        let mut entries = Vec::new();
        let mut bytes = 0_usize;
        let mut next_sequence = request.after_sequence;
        let mut more = false;
        for (entry_id, record) in rows {
            let entry = decode(&record)?;
            if !request.accepts(&entry.content) {
                sqlx::query(
                    "UPDATE client_outbox_entries SET state = 'unsupported', settled_at_ms = ?1 \
                    WHERE entry_id = ?2 AND state = 'queued'",
                )
                .bind(now_ms)
                .bind(&entry_id)
                .execute(&mut *transaction)
                .await
                .map_err(|error| map_sqlx("client_outbox_read", error))?;
                continue;
            }
            if entries.len() == CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1
                || bytes + record.len() > CLIENT_OUTBOX_MAX_PAGE_BYTES_V1
            {
                more = true;
                break;
            }
            bytes += record.len();
            next_sequence = entry.sequence;
            entries.push(entry);
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_read", error))?;
        Ok(ClientOutboxPageV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            epoch,
            entries,
            next_sequence,
            more,
        })
    }

    /// Records what a computer reports for the entries it read. Only entries
    /// addressed to that computer and still waiting change; the count says
    /// how many did.
    pub async fn client_outbox_settle(
        &self,
        request: &ClientOutboxSettleRequestV1,
        now_ms: i64,
    ) -> Result<u32, DomainStoreErrorV1> {
        request.validate()?;
        nonnegative(now_ms)?;
        let mut transaction = self
            .begin_immediate_with_retry("client_outbox_settle")
            .await?;
        tidy(&mut transaction, now_ms).await?;
        let mut settled = 0_u32;
        for settlement in &request.settlements {
            let state: ClientOutboxStateV1 = settlement.outcome.into();
            let changed = sqlx::query(
                "UPDATE client_outbox_entries SET state = ?1, settled_at_ms = ?2 \
                WHERE entry_id = ?3 AND client_id = ?4 AND state = 'queued'",
            )
            .bind(state.as_str())
            .bind(now_ms)
            .bind(&settlement.entry_id)
            .bind(&request.client_id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("client_outbox_settle", error))?
            .rows_affected();
            settled += u32::try_from(changed).unwrap_or(0);
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_settle", error))?;
        Ok(settled)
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
        let row = sqlx::query_as::<_, (String, Option<i64>, String)>(
            "SELECT state, settled_at_ms, record_json FROM client_outbox_entries \
            WHERE entry_id = ?1",
        )
        .bind(entry_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx("client_outbox_status", error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("client_outbox_status", error))?;
        row.map(|(entry_state, settled_at_ms, record)| {
            Ok(status_of(
                &decode(&record)?,
                state(&entry_state)?,
                settled_at_ms,
            ))
        })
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
        linked_clients(&mut connection, now_ms, CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1).await
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentIdV1, CURRENT_STORE_SCHEMA_VERSION, ClientOutboxClientV1, ClientOutboxContentV1,
        ClientOutboxOutcomeV1, ClientOutboxRecipientV1, ClientOutboxSettlementV1, DomainStore,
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

    fn send(text: &str, client_id: Option<&str>) -> ClientOutboxSendRequestV1 {
        ClientOutboxSendRequestV1 {
            schema_version: 1,
            client_id: client_id.map(String::from),
            recipient: ClientOutboxRecipientV1::Name("claude-1".into()),
            content: ClientOutboxContentV1::Message { text: text.into() },
        }
    }

    fn read(client_id: &str, after_sequence: u64, accepts: &[&str]) -> ClientOutboxReadRequestV1 {
        ClientOutboxReadRequestV1 {
            schema_version: 1,
            client: ClientOutboxClientV1 {
                client_id: client_id.into(),
                label: "a computer".into(),
            },
            after_sequence,
            wait_ms: 0,
            accepts: accepts.iter().map(|kind| (*kind).to_owned()).collect(),
        }
    }

    fn settle(client_id: &str, entry_id: &str) -> ClientOutboxSettleRequestV1 {
        ClientOutboxSettleRequestV1 {
            schema_version: 1,
            client_id: client_id.into(),
            settlements: vec![ClientOutboxSettlementV1 {
                entry_id: entry_id.into(),
                outcome: ClientOutboxOutcomeV1::Delivered,
            }],
        }
    }

    async fn queued(
        store: &SqliteDomainStore,
        n: u32,
        text: &str,
        now: i64,
    ) -> ClientOutboxStatusV1 {
        store
            .client_outbox_send(&id(n), "epoch-a", &send(text, None), &sender("work-3"), now)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn a_message_reaches_only_a_linked_computer() {
        let (_root, store) = store().await;
        let refused = store
            .client_outbox_send(
                &id(1),
                "epoch-a",
                &send("hi", None),
                &sender("work-3"),
                HOUR,
            )
            .await
            .unwrap();
        assert_eq!(refused, Err(ClientOutboxSendRefusalV1::NoLinkedClient));

        let first = store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", HOUR)
            .await
            .unwrap();
        assert!(first.entries.is_empty());
        assert_eq!(first.epoch, "epoch-a");

        let status = queued(&store, 1, "hi", 2 * HOUR).await;
        assert_eq!(status.client_id, LAPTOP);
        assert_eq!(status.state, ClientOutboxStateV1::Queued);
        // The epoch was minted once; a later candidate doesn't replace it.
        let page = store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-b", 3 * HOUR)
            .await
            .unwrap();
        assert_eq!(page.epoch, "epoch-a");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].sender.name.as_deref(), Some("work-3"));
        assert_eq!(page.next_sequence, page.entries[0].sequence);
        assert!(!page.more);
    }

    #[tokio::test]
    async fn several_linked_computers_need_a_choice() {
        let (_root, store) = store().await;
        for client in [LAPTOP, DESKTOP] {
            store
                .client_outbox_read(&read(client, 0, &["message"]), "epoch-a", HOUR)
                .await
                .unwrap();
        }
        let refused = store
            .client_outbox_send(
                &id(1),
                "epoch-a",
                &send("hi", None),
                &sender("work-3"),
                HOUR,
            )
            .await
            .unwrap();
        assert_eq!(refused, Err(ClientOutboxSendRefusalV1::ClientAmbiguous));
        assert_eq!(store.client_outbox_clients(HOUR).await.unwrap().len(), 2);
        let unknown = store
            .client_outbox_send(
                &id(1),
                "epoch-a",
                &send("hi", Some("nobody-0123456789")),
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
                &send("hi", Some(DESKTOP)),
                &sender("work-3"),
                HOUR,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(named.client_id, DESKTOP);
        let laptop = store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", HOUR)
            .await
            .unwrap();
        assert!(
            laptop.entries.is_empty(),
            "another computer's entry is not read"
        );
    }

    #[tokio::test]
    async fn a_link_lasts_a_week_after_the_last_read() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", HOUR)
            .await
            .unwrap();
        queued(
            &store,
            1,
            "while it sleeps",
            HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1 - 1,
        )
        .await;
        let gone = store
            .client_outbox_send(
                &id(2),
                "epoch-a",
                &send("hi", None),
                &sender("work-3"),
                HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1,
            )
            .await
            .unwrap();
        assert_eq!(gone, Err(ClientOutboxSendRefusalV1::NoLinkedClient));
        assert!(
            store
                .client_outbox_clients(HOUR + CLIENT_OUTBOX_LINK_TTL_MS_V1)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn the_listing_is_bounded_and_forgets_computers_that_stopped_reading() {
        let (_root, store) = store().await;
        for n in 0..20 {
            let client = format!("computer-{n:016}");
            store
                .client_outbox_read(
                    &read(&client, 0, &["message"]),
                    "epoch-a",
                    HOUR + i64::from(n),
                )
                .await
                .unwrap();
        }
        let listed = store.client_outbox_clients(2 * HOUR).await.unwrap();
        assert_eq!(listed.len(), CLIENT_OUTBOX_MAX_LISTED_CLIENTS_V1);
        assert_eq!(listed[0].client_id, format!("computer-{:016}", 19));
        // A read a link time later forgets every computer that stopped.
        let later = HOUR + 19 + CLIENT_OUTBOX_LINK_TTL_MS_V1;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", later)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_outbox_clients")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn settling_is_the_addressed_computers_and_the_first_one_stands() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", HOUR)
            .await
            .unwrap();
        queued(&store, 1, "hi", HOUR).await;
        assert_eq!(
            store
                .client_outbox_settle(&settle(DESKTOP, &id(1)), HOUR)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .client_outbox_settle(&settle(LAPTOP, &id(1)), HOUR)
                .await
                .unwrap(),
            1
        );
        let mut again = settle(LAPTOP, &id(1));
        again.settlements[0].outcome = ClientOutboxOutcomeV1::NotDelivered;
        assert_eq!(store.client_outbox_settle(&again, HOUR).await.unwrap(), 0);
        let status = store
            .client_outbox_status(&id(1), 2 * HOUR)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.state, ClientOutboxStateV1::Delivered);
        assert_eq!(status.settled_at_ms, Some(HOUR));
        let page = store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", HOUR)
            .await
            .unwrap();
        assert!(page.entries.is_empty(), "a settled entry is not read again");
    }

    #[tokio::test]
    async fn unread_entries_expire_and_settled_ones_are_forgotten() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        let status = queued(&store, 1, "hi", 0).await;
        let expired = store
            .client_outbox_status(&id(1), status.expires_at_ms)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(expired.state, ClientOutboxStateV1::Expired);
        let forgotten = store
            .client_outbox_status(&id(1), status.expires_at_ms + CLIENT_OUTBOX_ENTRY_TTL_MS_V1)
            .await
            .unwrap();
        assert_eq!(forgotten, None);
    }

    #[tokio::test]
    async fn pages_are_bounded_and_sequences_never_go_back() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        for n in 1..=20 {
            queued(&store, n, &format!("message {n}"), 0).await;
        }
        let page = store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        assert_eq!(page.entries.len(), CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1);
        assert!(page.more);
        let rest = store
            .client_outbox_read(
                &read(LAPTOP, page.next_sequence, &["message"]),
                "epoch-a",
                0,
            )
            .await
            .unwrap();
        assert_eq!(rest.entries.len(), 4);
        assert!(!rest.more);
        // Settle and forget everything; the next entry still comes after.
        for n in 1..=20 {
            store
                .client_outbox_settle(&settle(LAPTOP, &id(n)), 0)
                .await
                .unwrap();
        }
        store
            .client_outbox_status(&id(1), CLIENT_OUTBOX_ENTRY_TTL_MS_V1)
            .await
            .unwrap();
        store
            .client_outbox_read(
                &read(LAPTOP, 0, &["message"]),
                "epoch-a",
                CLIENT_OUTBOX_ENTRY_TTL_MS_V1,
            )
            .await
            .unwrap();
        let next = queued(&store, 21, "after", CLIENT_OUTBOX_ENTRY_TTL_MS_V1).await;
        let page = store
            .client_outbox_read(
                &read(LAPTOP, rest.next_sequence, &["message"]),
                "epoch-a",
                CLIENT_OUTBOX_ENTRY_TTL_MS_V1,
            )
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].entry_id, next.entry_id);
        assert!(page.entries[0].sequence > rest.next_sequence);
    }

    #[tokio::test]
    async fn waiting_entries_are_bounded_per_computer_and_per_sender() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        for n in 0..CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1 {
            queued(&store, n, "hi", 0).await;
        }
        let full = store
            .client_outbox_send(&id(999), "epoch-a", &send("hi", None), &sender("work-3"), 0)
            .await
            .unwrap();
        assert_eq!(full, Err(ClientOutboxSendRefusalV1::Full));
        for (n, agent) in (1000..).zip(["work-4", "work-5", "work-6"]) {
            for k in 0..CLIENT_OUTBOX_MAX_QUEUED_PER_SENDER_V1 {
                store
                    .client_outbox_send(
                        &id(n * 100 + k),
                        "epoch-a",
                        &send("hi", None),
                        &sender(agent),
                        0,
                    )
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
        let computer_full = store
            .client_outbox_send(
                &id(9999),
                "epoch-a",
                &send("hi", None),
                &sender("work-7"),
                0,
            )
            .await
            .unwrap();
        assert_eq!(computer_full, Err(ClientOutboxSendRefusalV1::Full));
    }

    #[tokio::test]
    async fn a_kind_the_computer_does_not_accept_is_settled_unsupported() {
        let (_root, store) = store().await;
        store
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        queued(&store, 1, "hi", 0).await;
        queued(&store, 2, "there", 0).await;
        let page = store
            .client_outbox_read(&read(LAPTOP, 0, &["childResult"]), "epoch-a", 0)
            .await
            .unwrap();
        assert!(page.entries.is_empty());
        for n in [1, 2] {
            let status = store
                .client_outbox_status(&id(n), 0)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status.state, ClientOutboxStateV1::Unsupported);
        }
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
        migrated
            .client_outbox_read(&read(LAPTOP, 0, &["message"]), "epoch-a", 0)
            .await
            .unwrap();
        queued(&migrated, 1, "hi", 0).await;
    }
}
