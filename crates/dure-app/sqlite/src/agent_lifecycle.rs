//! SQLite storage for per-Agent lifecycle configuration (`persistent` vs `ephemeral`).
//!
//! Keyed by `agent_id` alone without a foreign key so `dure run --ephemeral`
//! can record the lifecycle before the Run starts, mirroring `agent_recovery_pins`.

use std::collections::BTreeMap;

use dure_app::{
    AgentIdV1, AgentLifecycleModeV1, AgentLifecycleRecordV1, AgentLifecycleStore, AgentLifecycleV1,
    DomainStoreErrorV1, DomainStoreFuture, PullRequestEventRecordV1,
    validate_auto_remove_after_merge_ms,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx, serialization, storage};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_AGENT_LIFECYCLES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_lifecycles (
    agent_id TEXT PRIMARY KEY,
    mode TEXT NOT NULL CHECK (mode IN ('persistent', 'ephemeral')),
    auto_remove_after_merge_ms INTEGER CHECK (auto_remove_after_merge_ms IS NULL OR auto_remove_after_merge_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
)
"#;

fn parse_row(row: &SqliteRow) -> Result<AgentLifecycleV1, DomainStoreErrorV1> {
    let raw_mode: String = row.get("mode");
    let mode = AgentLifecycleModeV1::parse(&raw_mode).ok_or_else(|| {
        storage(
            "corrupt_agent_lifecycle",
            format!("unknown lifecycle mode: {raw_mode}"),
        )
    })?;
    let raw_grace: Option<i64> = row.get("auto_remove_after_merge_ms");
    let auto_remove_after_merge_ms = match raw_grace {
        Some(value) => Some(u64::try_from(value).map_err(|_| {
            storage(
                "corrupt_agent_lifecycle",
                "auto_remove_after_merge_ms is negative",
            )
        })?),
        None => None,
    };
    let updated_at_ms: i64 = row.get("updated_at_ms");
    if updated_at_ms < 0 {
        return Err(storage(
            "corrupt_agent_lifecycle",
            "updated_at_ms is negative",
        ));
    }
    Ok(AgentLifecycleV1 {
        mode,
        auto_remove_after_merge_ms,
        updated_at_ms,
    })
}

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentLifecycleV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        "SELECT mode, auto_remove_after_merge_ms, updated_at_ms \
         FROM agent_lifecycles WHERE agent_id = ?1",
    )
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_lifecycle", error))?;
    row.as_ref().map(parse_row).transpose()
}

pub(crate) async fn put_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    mode: AgentLifecycleModeV1,
    auto_remove_after_merge_ms: Option<u64>,
    observed_at_ms: i64,
) -> Result<AgentLifecycleV1, DomainStoreErrorV1> {
    if observed_at_ms < 0 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "observedAtMs",
            reason: "must be nonnegative".into(),
        });
    }
    let validated_grace = validate_auto_remove_after_merge_ms(mode, auto_remove_after_merge_ms)?;
    let grace_i64 = validated_grace
        .map(|value| {
            i64::try_from(value).map_err(|_| DomainStoreErrorV1::InvalidRecord {
                field: "autoRemoveAfterMergeMs",
                reason: "out of range".into(),
            })
        })
        .transpose()?;
    let row = sqlx::query(
        "INSERT INTO agent_lifecycles (agent_id, mode, auto_remove_after_merge_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(agent_id) DO UPDATE SET \
             mode = excluded.mode, \
             auto_remove_after_merge_ms = excluded.auto_remove_after_merge_ms, \
             updated_at_ms = CASE \
                 WHEN mode = excluded.mode \
                  AND auto_remove_after_merge_ms IS excluded.auto_remove_after_merge_ms \
                 THEN updated_at_ms \
                 ELSE excluded.updated_at_ms \
             END \
         RETURNING mode, auto_remove_after_merge_ms, updated_at_ms",
    )
    .bind(agent_id.as_str())
    .bind(mode.as_str())
    .bind(grace_i64)
    .bind(observed_at_ms)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("put_agent_lifecycle", error))?;
    parse_row(&row)
}

pub(crate) async fn list_ephemeral_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<AgentLifecycleRecordV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        "SELECT agent_id, mode, auto_remove_after_merge_ms, updated_at_ms \
         FROM agent_lifecycles WHERE mode = 'ephemeral' ORDER BY agent_id",
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("list_ephemeral_agent_lifecycles", error))?;
    rows.iter()
        .map(|row| {
            let agent_id = AgentIdV1::new(row.get::<String, _>("agent_id"))
                .map_err(|error| corrupt_identifier("ephemeral agent", error))?;
            let lifecycle = parse_row(row)?;
            Ok(AgentLifecycleRecordV1 {
                agent_id,
                lifecycle,
            })
        })
        .collect()
}

pub(crate) async fn list_for_agents_on(
    connection: &mut SqliteConnection,
    agent_ids: &[AgentIdV1],
) -> Result<BTreeMap<AgentIdV1, AgentLifecycleV1>, DomainStoreErrorV1> {
    if agent_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids: Vec<&str> = agent_ids.iter().map(AgentIdV1::as_str).collect();
    let encoded =
        serde_json::to_string(&ids).map_err(|error| serialization("agent lifecycle ids", error))?;
    let rows = sqlx::query(
        "SELECT agent_id, mode, auto_remove_after_merge_ms, updated_at_ms \
         FROM agent_lifecycles WHERE agent_id IN (SELECT value FROM json_each(?1)) \
         ORDER BY agent_id",
    )
    .bind(encoded)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_lifecycles", error))?;
    let mut result = BTreeMap::new();
    for row in &rows {
        let agent_id = AgentIdV1::new(row.get::<String, _>("agent_id"))
            .map_err(|error| corrupt_identifier("lifecycle agent", error))?;
        result.insert(agent_id, parse_row(row)?);
    }
    Ok(result)
}

impl AgentLifecycleStore for SqliteDomainStore {
    fn agent_lifecycle<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentLifecycleV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_lifecycle", error))?;
            read_on(&mut connection, agent_id).await
        })
    }

    fn put_agent_lifecycle<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        mode: AgentLifecycleModeV1,
        auto_remove_after_merge_ms: Option<u64>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentLifecycleV1> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("put_agent_lifecycle", error))?;
            begin_immediate(&mut connection, "put_agent_lifecycle").await?;
            let result = put_on(
                &mut connection,
                agent_id,
                mode,
                auto_remove_after_merge_ms,
                observed_at_ms,
            )
            .await;
            finish_transaction(&mut connection, "put_agent_lifecycle", result).await
        })
    }

    fn list_ephemeral_agent_lifecycles(
        &self,
    ) -> DomainStoreFuture<'_, Vec<AgentLifecycleRecordV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("list_ephemeral_agent_lifecycles", error))?;
            list_ephemeral_on(&mut connection).await
        })
    }

    fn agent_lifecycles_for_agents<'a>(
        &'a self,
        agent_ids: &'a [AgentIdV1],
    ) -> DomainStoreFuture<'a, BTreeMap<AgentIdV1, AgentLifecycleV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_lifecycles", error))?;
            list_for_agents_on(&mut connection, agent_ids).await
        })
    }
}

impl SqliteDomainStore {
    /// Observed pull request events recorded for `agent_id`, in append order.
    pub async fn pull_request_events_of_agent(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Vec<PullRequestEventRecordV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(
            "SELECT sequence, event_json \
             FROM pull_request_events \
             WHERE json_extract(event_json, '$.subject.agentId') = ?1 \
             ORDER BY sequence",
        )
        .bind(agent_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_pull_request_events", error))?;
        rows.iter()
            .map(|row| {
                let event = serde_json::from_str(&row.get::<String, _>("event_json"))
                    .map_err(|error| serialization("pull request event record", error))?;
                Ok(PullRequestEventRecordV1 {
                    sequence: row.get("sequence"),
                    event,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentLifecycleModeV1, AgentLifecycleStore, CURRENT_STORE_SCHEMA_VERSION, DomainStore,
    };
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn schema_ninety_one_gains_agent_lifecycles() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        for statement in [
            "DROP TABLE agent_lifecycles",
            "UPDATE store_metadata SET schema_version = 91",
        ] {
            sqlx::query(statement)
                .execute(&mut *connection)
                .await
                .unwrap();
        }
        drop(connection);
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let agent_id = AgentIdV1::new("agent-migrated").unwrap();
        assert_eq!(migrated.agent_lifecycle(&agent_id).await.unwrap(), None);
        let stored = migrated
            .put_agent_lifecycle(&agent_id, AgentLifecycleModeV1::Ephemeral, Some(60_000), 42)
            .await
            .unwrap();
        assert_eq!(
            stored,
            AgentLifecycleV1 {
                mode: AgentLifecycleModeV1::Ephemeral,
                auto_remove_after_merge_ms: Some(60_000),
                updated_at_ms: 42,
            }
        );
    }

    #[tokio::test]
    async fn lifecycle_crud_preserves_timestamp_until_changed_and_lists_ephemeral_in_order() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("store.sqlite"))
            .await
            .unwrap();
        let alpha = AgentIdV1::new("agent-alpha").unwrap();
        let beta = AgentIdV1::new("agent-beta").unwrap();

        assert_eq!(store.agent_lifecycle(&alpha).await.unwrap(), None);
        assert!(
            store
                .list_ephemeral_agent_lifecycles()
                .await
                .unwrap()
                .is_empty()
        );

        let first = store
            .put_agent_lifecycle(&beta, AgentLifecycleModeV1::Ephemeral, None, 100)
            .await
            .unwrap();
        assert_eq!(first.updated_at_ms, 100);
        // Repeating the identical choice preserves updated_at_ms.
        let same = store
            .put_agent_lifecycle(&beta, AgentLifecycleModeV1::Ephemeral, None, 200)
            .await
            .unwrap();
        assert_eq!(same.updated_at_ms, 100);
        // Changing the grace period updates updated_at_ms.
        let changed_grace = store
            .put_agent_lifecycle(&beta, AgentLifecycleModeV1::Ephemeral, Some(300_000), 250)
            .await
            .unwrap();
        assert_eq!(changed_grace.updated_at_ms, 250);
        assert_eq!(changed_grace.auto_remove_after_merge_ms, Some(300_000));

        store
            .put_agent_lifecycle(&alpha, AgentLifecycleModeV1::Ephemeral, None, 300)
            .await
            .unwrap();
        let listed = store.list_ephemeral_agent_lifecycles().await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|entry| entry.agent_id.as_str())
                .collect::<Vec<_>>(),
            vec!["agent-alpha", "agent-beta"]
        );

        // Switching alpha back to persistent removes it from the ephemeral list.
        let persistent = store
            .put_agent_lifecycle(&alpha, AgentLifecycleModeV1::Persistent, None, 400)
            .await
            .unwrap();
        assert_eq!(persistent.mode, AgentLifecycleModeV1::Persistent);
        assert_eq!(persistent.auto_remove_after_merge_ms, None);
        assert_eq!(persistent.updated_at_ms, 400);

        let listed_after = store.list_ephemeral_agent_lifecycles().await.unwrap();
        assert_eq!(
            listed_after
                .iter()
                .map(|entry| entry.agent_id.as_str())
                .collect::<Vec<_>>(),
            vec!["agent-beta"]
        );

        let batch = store
            .agent_lifecycles_for_agents(&[alpha.clone(), beta.clone()])
            .await
            .unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[&alpha].mode, AgentLifecycleModeV1::Persistent);
        assert_eq!(batch[&beta].mode, AgentLifecycleModeV1::Ephemeral);
    }

    #[tokio::test]
    async fn rejects_grace_window_on_persistent_or_negative_timestamp() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("store.sqlite"))
            .await
            .unwrap();
        let agent = AgentIdV1::new("agent-invalid").unwrap();
        assert!(
            store
                .put_agent_lifecycle(&agent, AgentLifecycleModeV1::Persistent, Some(1000), 10)
                .await
                .is_err()
        );
        assert!(
            store
                .put_agent_lifecycle(&agent, AgentLifecycleModeV1::Ephemeral, None, -1)
                .await
                .is_err()
        );
    }
}
