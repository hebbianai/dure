//! SQLite storage for durable, versioned per-Agent scope cards (`agent_scope.v1`).
//!
//! `agent_scope_revisions` is the single owner of both the current scope card
//! (the highest `revision` for an `agent_id`) and its immutable revision
//! history. Keyed by `agent_id` without a foreign key to `agents` so scope
//! cards work across terminal Runs, Chat Agents, planned Runs, and restarts.

use dure_app::{
    AGENT_SCOPE_MAX_ENCODED_CARD_BYTES, AGENT_SCOPE_MAX_HISTORY_LIMIT,
    AGENT_SCOPE_MAX_HISTORY_PAGE_BYTES, AGENT_SCOPE_SCHEMA_VERSION_V1, AgentIdV1, AgentScopeCardV1,
    AgentScopeHistoryPageV1, AgentScopePutRequestV1, AgentScopeQuoteInputV1, AgentScopeQuoteV1,
    AgentScopeStore, DomainStoreErrorV1, DomainStoreFuture,
};
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{corrupt_row, map_sqlx, serialization};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_AGENT_SCOPE_REVISIONS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_scope_revisions (
    agent_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    record_json TEXT NOT NULL,
    PRIMARY KEY (agent_id, revision)
)
"#;

pub(crate) const CREATE_AGENT_SCOPE_MUTATIONS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_scope_mutations (
    agent_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    PRIMARY KEY (agent_id, idempotency_key),
    FOREIGN KEY (agent_id, revision)
        REFERENCES agent_scope_revisions(agent_id, revision) ON DELETE CASCADE
)
"#;

fn encode<T: serde::Serialize>(value: &T) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(value).map_err(|error| serialization("agent scope", error))
}

fn decode(source: &str) -> Result<AgentScopeCardV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("agent scope record", error))
}

fn conflict(agent_id: &AgentIdV1, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::IdentityConflict {
        entity: "agent_scope",
        id: agent_id.to_string(),
        reason: reason.into(),
    }
}

fn next_revision(revision: u64) -> Result<u64, DomainStoreErrorV1> {
    revision
        .checked_add(1)
        .filter(|next| *next <= i64::MAX as u64)
        .ok_or_else(|| DomainStoreErrorV1::InvalidRecord {
            field: "revision",
            reason: "scope revision exhausted".into(),
        })
}

fn stored_revision(agent_id: &AgentIdV1, revision: u64) -> Result<i64, DomainStoreErrorV1> {
    i64::try_from(revision).map_err(|_| conflict(agent_id, "scope revision exhausted"))
}

pub(crate) async fn read_latest_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentScopeCardV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_scope_revisions \
         WHERE agent_id = ?1 ORDER BY revision DESC LIMIT 1",
    )
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_scope", error))?
    .map(|source| decode(&source))
    .transpose()
}

pub(crate) async fn read_revision_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    revision: u64,
) -> Result<Option<AgentScopeCardV1>, DomainStoreErrorV1> {
    let Ok(rev) = i64::try_from(revision) else {
        return Ok(None);
    };
    if rev < 1 {
        return Ok(None);
    }
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_scope_revisions \
         WHERE agent_id = ?1 AND revision = ?2",
    )
    .bind(agent_id.as_str())
    .bind(rev)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_scope_revision", error))?
    .map(|source| decode(&source))
    .transpose()
}

fn resolve_quotes(
    inputs: &[AgentScopeQuoteInputV1],
    previous: Option<&AgentScopeCardV1>,
    default_timestamp_ms: i64,
) -> Vec<AgentScopeQuoteV1> {
    let previous_quotes = previous.map_or(&[][..], |card| card.owner_quotes.as_slice());
    let mut matched = vec![false; previous_quotes.len()];
    // Reserve exact matches for inputs that already carry an explicit timestamp
    // so a duplicate quote without one does not borrow their earlier timestamp.
    for input in inputs {
        if let Some(ts) = input.recorded_at_ms
            && let Some(index) = previous_quotes
                .iter()
                .enumerate()
                .find_map(|(i, existing)| {
                    (!matched[i]
                        && existing.text == input.text
                        && existing.context == input.context
                        && existing.recorded_at_ms == ts)
                        .then_some(i)
                })
        {
            matched[index] = true;
        }
    }
    inputs
        .iter()
        .map(|input| {
            let recorded_at_ms = match input.recorded_at_ms {
                Some(ts) => ts,
                None => {
                    let preserved =
                        previous_quotes
                            .iter()
                            .enumerate()
                            .find_map(|(index, existing)| {
                                (!matched[index]
                                    && existing.text == input.text
                                    && existing.context == input.context)
                                    .then(|| {
                                        matched[index] = true;
                                        existing.recorded_at_ms
                                    })
                            });
                    preserved.unwrap_or(default_timestamp_ms)
                }
            };
            AgentScopeQuoteV1 {
                text: input.text.clone(),
                context: input.context.clone(),
                recorded_at_ms,
            }
        })
        .collect()
}

async fn put_on(
    connection: &mut SqliteConnection,
    request: &AgentScopePutRequestV1,
    observed_at_ms: i64,
) -> Result<AgentScopeCardV1, DomainStoreErrorV1> {
    let source = encode(request)?;
    if let Some(row) = sqlx::query(
        "SELECT m.request_json, r.record_json \
         FROM agent_scope_mutations AS m \
         JOIN agent_scope_revisions AS r \
           ON r.agent_id = m.agent_id AND r.revision = m.revision \
         WHERE m.agent_id = ?1 AND m.idempotency_key = ?2",
    )
    .bind(request.agent_id.as_str())
    .bind(&request.idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_scope_mutation", error))?
    {
        let previous: String = row
            .try_get("request_json")
            .map_err(|error| corrupt_row("agent_scope_mutations", error))?;
        if previous != source {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: "scope request key has different input".into(),
            });
        }
        let record_json: String = row
            .try_get("record_json")
            .map_err(|error| corrupt_row("agent_scope_revisions", error))?;
        return decode(&record_json);
    }

    let current = read_latest_on(connection, &request.agent_id).await?;
    let current_revision = current.as_ref().map_or(0, |card| card.revision);
    if current_revision != request.expected_revision {
        return Err(conflict(&request.agent_id, "scope revision changed"));
    }

    let revision = next_revision(request.expected_revision)?;
    let created_at_ms = current
        .as_ref()
        .map_or(observed_at_ms, |card| card.created_at_ms);
    let updated_at_ms = current.as_ref().map_or(observed_at_ms, |card| {
        observed_at_ms.max(card.updated_at_ms)
    });
    let owner_quotes = resolve_quotes(&request.owner_quotes, current.as_ref(), updated_at_ms);
    let record = AgentScopeCardV1 {
        schema_version: request.schema_version,
        agent_id: request.agent_id.clone(),
        revision,
        objective: request.objective.clone(),
        may_decide: request.may_decide.clone(),
        must_not_do: request.must_not_do.clone(),
        owner_quotes,
        change_note: request.change_note.clone(),
        created_at_ms,
        updated_at_ms,
    };

    let stored_rev = stored_revision(&request.agent_id, revision)?;
    let encoded_record = encode(&record)?;
    if encoded_record.len() > AGENT_SCOPE_MAX_ENCODED_CARD_BYTES {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "scope",
            reason: format!(
                "encoded scope card must be at most {AGENT_SCOPE_MAX_ENCODED_CARD_BYTES} bytes"
            ),
        });
    }
    sqlx::query(
        "INSERT INTO agent_scope_revisions (agent_id, revision, record_json) \
         VALUES (?1, ?2, ?3)",
    )
    .bind(request.agent_id.as_str())
    .bind(stored_rev)
    .bind(encoded_record)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_agent_scope_revision", error))?;

    sqlx::query(
        "INSERT INTO agent_scope_mutations (agent_id, idempotency_key, request_json, revision) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(request.agent_id.as_str())
    .bind(&request.idempotency_key)
    .bind(source)
    .bind(stored_rev)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_agent_scope_mutation", error))?;

    Ok(record)
}

async fn history_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    before_revision: Option<u64>,
    limit: u32,
) -> Result<AgentScopeHistoryPageV1, DomainStoreErrorV1> {
    if limit == 0 || limit > AGENT_SCOPE_MAX_HISTORY_LIMIT {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "limit",
            reason: format!("must be between 1 and {AGENT_SCOPE_MAX_HISTORY_LIMIT}"),
        });
    }
    let current_revision_raw: Option<i64> =
        sqlx::query_scalar("SELECT MAX(revision) FROM agent_scope_revisions WHERE agent_id = ?1")
            .bind(agent_id.as_str())
            .fetch_one(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_scope_current_revision", error))?;
    let current_revision = match current_revision_raw {
        Some(value) if value >= 1 => u64::try_from(value).unwrap_or(0),
        _ => 0,
    };

    let rows = match before_revision {
        Some(before) if before <= 1 => Vec::new(),
        Some(before) if i64::try_from(before).is_ok() => {
            let bound = i64::try_from(before).unwrap();
            sqlx::query_scalar::<_, String>(
                "SELECT record_json FROM agent_scope_revisions \
                 WHERE agent_id = ?1 AND revision < ?2 \
                 ORDER BY revision DESC LIMIT ?3",
            )
            .bind(agent_id.as_str())
            .bind(bound)
            .bind(i64::from(limit) + 1)
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_scope_history", error))?
        }
        // Values above i64::MAX exceed every stored SQLite revision, so treat
        // them as unbounded rather than clamping to i64::MAX.
        _ => sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM agent_scope_revisions \
             WHERE agent_id = ?1 ORDER BY revision DESC LIMIT ?2",
        )
        .bind(agent_id.as_str())
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_scope_history", error))?,
    };

    let mut revisions = Vec::new();
    let mut page_bytes: usize = 0;
    let mut has_more = false;
    for source in rows {
        let entry_bytes = source.len().saturating_add(1);
        if revisions.len() >= limit as usize
            || (!revisions.is_empty()
                && page_bytes.saturating_add(entry_bytes) > AGENT_SCOPE_MAX_HISTORY_PAGE_BYTES)
        {
            has_more = true;
            break;
        }
        revisions.push(decode(&source)?);
        page_bytes = page_bytes.saturating_add(entry_bytes);
    }
    let next_before_revision = has_more
        .then(|| revisions.last().map(|card| card.revision))
        .flatten();

    Ok(AgentScopeHistoryPageV1 {
        schema_version: AGENT_SCOPE_SCHEMA_VERSION_V1,
        agent_id: agent_id.clone(),
        current_revision,
        revisions,
        has_more,
        next_before_revision,
    })
}

impl AgentScopeStore for SqliteDomainStore {
    fn agent_scope<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        revision: Option<u64>,
    ) -> DomainStoreFuture<'a, Option<AgentScopeCardV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_scope", error))?;
            match revision {
                Some(rev) => read_revision_on(&mut connection, agent_id, rev).await,
                None => read_latest_on(&mut connection, agent_id).await,
            }
        })
    }

    fn agent_scope_history<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        before_revision: Option<u64>,
        limit: u32,
    ) -> DomainStoreFuture<'a, AgentScopeHistoryPageV1> {
        Box::pin(async move {
            let mut transaction = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("read_agent_scope_history", error))?;
            let page = history_on(&mut transaction, agent_id, before_revision, limit).await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("read_agent_scope_history", error))?;
            Ok(page)
        })
    }

    fn put_agent_scope<'a>(
        &'a self,
        request: &'a AgentScopePutRequestV1,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentScopeCardV1> {
        Box::pin(async move {
            request.validate()?;
            if observed_at_ms < 0 {
                return Err(DomainStoreErrorV1::InvalidRecord {
                    field: "observedAtMs",
                    reason: "must be nonnegative".into(),
                });
            }
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("put_agent_scope", error))?;
            begin_immediate(&mut connection, "put_agent_scope").await?;
            let result = put_on(&mut connection, request, observed_at_ms).await;
            finish_transaction(&mut connection, "put_agent_scope", result).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    fn request(
        agent_id: &AgentIdV1,
        expected_revision: u64,
        key: &str,
        objective: &str,
    ) -> AgentScopePutRequestV1 {
        AgentScopePutRequestV1 {
            schema_version: AGENT_SCOPE_SCHEMA_VERSION_V1,
            agent_id: agent_id.clone(),
            expected_revision,
            idempotency_key: key.into(),
            objective: objective.into(),
            may_decide: vec!["Split issues into slices".into()],
            must_not_do: vec!["Merge without green checks".into()],
            owner_quotes: vec![AgentScopeQuoteInputV1 {
                text: "Own triage for this area".into(),
                context: Some("owner chat".into()),
                recorded_at_ms: None,
            }],
            change_note: Some("Initial charter".into()),
        }
    }

    #[tokio::test]
    async fn schema_one_hundred_thirty_four_gains_agent_scope_tables() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&db).await.unwrap();
        sqlx::query("DROP TABLE agent_scope_mutations")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("DROP TABLE agent_scope_revisions")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE store_metadata SET schema_version = 134 WHERE singleton = 1")
            .execute(&store.pool)
            .await
            .unwrap();
        drop(store);

        let migrated = SqliteDomainStore::open(&db).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let agent_id = AgentIdV1::new("agent-scope-migrated").unwrap();
        assert_eq!(migrated.agent_scope(&agent_id, None).await.unwrap(), None);
        let saved = migrated
            .put_agent_scope(&request(&agent_id, 0, "k1", "Own area"), 100)
            .await
            .unwrap();
        assert_eq!(saved.revision, 1);
    }

    #[tokio::test]
    async fn put_read_history_concurrency_idempotency_and_quote_timestamps() {
        let dir = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&dir.path().join("store.sqlite"))
            .await
            .unwrap();
        let alpha = AgentIdV1::new("agent-alpha").unwrap();

        assert_eq!(store.agent_scope(&alpha, None).await.unwrap(), None);
        let empty_history = store.agent_scope_history(&alpha, None, 10).await.unwrap();
        assert_eq!(empty_history.current_revision, 0);
        assert!(empty_history.revisions.is_empty());
        assert!(!empty_history.has_more);

        // Create rev 1.
        let req1 = request(&alpha, 0, "req-1", "Own area A");
        let rev1 = store.put_agent_scope(&req1, 1_000).await.unwrap();
        assert_eq!(rev1.revision, 1);
        assert_eq!(rev1.created_at_ms, 1_000);
        assert_eq!(rev1.updated_at_ms, 1_000);
        assert_eq!(rev1.owner_quotes[0].recorded_at_ms, 1_000);

        // Identical retry is idempotent.
        let replay = store.put_agent_scope(&req1, 2_000).await.unwrap();
        assert_eq!(replay, rev1);

        // Different body with same idempotency key conflicts.
        let mut altered = req1.clone();
        altered.objective = "Different".into();
        assert!(matches!(
            store.put_agent_scope(&altered, 2_000).await,
            Err(DomainStoreErrorV1::IdempotencyConflict { .. })
        ));

        // Stale expected_revision conflicts.
        let stale = request(&alpha, 0, "req-stale", "Stale write");
        assert!(matches!(
            store.put_agent_scope(&stale, 2_000).await,
            Err(DomainStoreErrorV1::IdentityConflict {
                entity: "agent_scope",
                ..
            })
        ));

        // Advance to rev 2: existing quote keeps its original timestamp, new quote gets new timestamp.
        let mut req2 = request(&alpha, 1, "req-2", "Own area A and feedback");
        req2.owner_quotes.push(AgentScopeQuoteInputV1 {
            text: "Take feedback triage too".into(),
            context: None,
            recorded_at_ms: None,
        });
        req2.change_note = Some("Expanded to include feedback".into());
        let rev2 = store.put_agent_scope(&req2, 5_000).await.unwrap();
        assert_eq!(rev2.revision, 2);
        assert_eq!(rev2.created_at_ms, 1_000);
        assert_eq!(rev2.updated_at_ms, 5_000);
        assert_eq!(rev2.owner_quotes[0].recorded_at_ms, 1_000);
        assert_eq!(rev2.owner_quotes[1].recorded_at_ms, 5_000);

        // Advance to rev 3.
        let req3 = request(&alpha, 2, "req-3", "Own area A, feedback, and reviews");
        let rev3 = store.put_agent_scope(&req3, 9_000).await.unwrap();
        assert_eq!(rev3.revision, 3);

        // Latest and exact revision reads.
        assert_eq!(
            store.agent_scope(&alpha, None).await.unwrap(),
            Some(rev3.clone())
        );
        assert_eq!(
            store.agent_scope(&alpha, Some(1)).await.unwrap(),
            Some(rev1.clone())
        );
        assert_eq!(
            store.agent_scope(&alpha, Some(2)).await.unwrap(),
            Some(rev2.clone())
        );
        assert_eq!(store.agent_scope(&alpha, Some(0)).await.unwrap(), None);
        assert_eq!(store.agent_scope(&alpha, Some(99)).await.unwrap(), None);

        // Paginated newest-first history.
        let page1 = store.agent_scope_history(&alpha, None, 2).await.unwrap();
        assert_eq!(page1.current_revision, 3);
        assert_eq!(page1.revisions, vec![rev3.clone(), rev2.clone()]);
        assert!(page1.has_more);
        assert_eq!(page1.next_before_revision, Some(2));

        let page2 = store
            .agent_scope_history(&alpha, page1.next_before_revision, 2)
            .await
            .unwrap();
        assert_eq!(page2.current_revision, 3);
        assert_eq!(page2.revisions, vec![rev1.clone()]);
        assert!(!page2.has_more);
        assert_eq!(page2.next_before_revision, None);

        // Unbounded before_revision above i64::MAX returns all revisions.
        let unbounded = store
            .agent_scope_history(&alpha, Some(u64::MAX), 10)
            .await
            .unwrap();
        assert_eq!(
            unbounded.revisions,
            vec![rev3.clone(), rev2.clone(), rev1.clone()]
        );

        // Duplicate quote with explicit timestamp reserves its match so a newly
        // added duplicate without timestamp receives the new revision timestamp.
        let mut req4 = request(&alpha, 3, "req-4", "Own area A");
        req4.owner_quotes = vec![
            AgentScopeQuoteInputV1 {
                text: "Own triage for this area".into(),
                context: Some("owner chat".into()),
                recorded_at_ms: Some(1_000),
            },
            AgentScopeQuoteInputV1 {
                text: "Own triage for this area".into(),
                context: Some("owner chat".into()),
                recorded_at_ms: None,
            },
        ];
        let rev4 = store.put_agent_scope(&req4, 12_000).await.unwrap();
        assert_eq!(rev4.owner_quotes[0].recorded_at_ms, 1_000);
        assert_eq!(rev4.owner_quotes[1].recorded_at_ms, 12_000);
    }

    #[tokio::test]
    async fn rejects_oversized_encoded_card_and_paginates_large_history_by_byte_budget() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("store.sqlite"))
            .await
            .unwrap();
        let agent = AgentIdV1::new("agent-large-scope").unwrap();

        // Fields stay within per-field raw byte caps, but JSON escaping pushes
        // the encoded card past AGENT_SCOPE_MAX_ENCODED_CARD_BYTES (128 KiB).
        let oversized = AgentScopePutRequestV1 {
            schema_version: AGENT_SCOPE_SCHEMA_VERSION_V1,
            agent_id: agent.clone(),
            expected_revision: 0,
            idempotency_key: "oversized-1".into(),
            objective: "\"".repeat(15_000),
            may_decide: vec!["\"".repeat(1_800); 16],
            must_not_do: vec!["\"".repeat(1_800); 16],
            owner_quotes: vec![],
            change_note: None,
        };
        assert!(matches!(
            store.put_agent_scope(&oversized, 1_000).await,
            Err(DomainStoreErrorV1::InvalidRecord { field: "scope", .. })
        ));

        // Three large (~106 KiB) cards each fit under 128 KiB, so two exceed
        // AGENT_SCOPE_MAX_HISTORY_PAGE_BYTES (192 KiB) and paginate cleanly.
        let large_card = |expected_revision: u64, key: &str, label: &str| AgentScopePutRequestV1 {
            schema_version: AGENT_SCOPE_SCHEMA_VERSION_V1,
            agent_id: agent.clone(),
            expected_revision,
            idempotency_key: key.into(),
            objective: format!("{label} {}", "a".repeat(10_000)),
            may_decide: vec!["b".repeat(1_500); 16],
            must_not_do: vec!["c".repeat(1_500); 16],
            owner_quotes: vec![
                AgentScopeQuoteInputV1 {
                    text: "d".repeat(3_200),
                    context: Some("owner note".into()),
                    recorded_at_ms: None,
                };
                15
            ],
            change_note: Some(label.into()),
        };

        let rev1 = store
            .put_agent_scope(&large_card(0, "big-1", "rev1"), 1_000)
            .await
            .unwrap();
        let rev2 = store
            .put_agent_scope(&large_card(1, "big-2", "rev2"), 2_000)
            .await
            .unwrap();
        let rev3 = store
            .put_agent_scope(&large_card(2, "big-3", "rev3"), 3_000)
            .await
            .unwrap();

        let page1 = store.agent_scope_history(&agent, None, 50).await.unwrap();
        assert_eq!(page1.current_revision, 3);
        assert_eq!(page1.revisions, vec![rev3]);
        assert!(page1.has_more);
        assert_eq!(page1.next_before_revision, Some(3));

        let page2 = store
            .agent_scope_history(&agent, page1.next_before_revision, 50)
            .await
            .unwrap();
        assert_eq!(page2.revisions, vec![rev2]);
        assert!(page2.has_more);
        assert_eq!(page2.next_before_revision, Some(2));

        let page3 = store
            .agent_scope_history(&agent, page2.next_before_revision, 50)
            .await
            .unwrap();
        assert_eq!(page3.revisions, vec![rev1]);
        assert!(!page3.has_more);
        assert_eq!(page3.next_before_revision, None);
    }
}
