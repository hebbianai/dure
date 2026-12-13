//! A person's choice for each Agent's automatic recovery. Recovery never
//! moves a pinned Agent: at its limit it waits for the reported reset when its
//! provider's policy continues after one, and otherwise stops. An Agent a
//! person turned recovery on for may move even off an account its provider's
//! policy leaves off the list.

use dure_app::{AgentIdV1, AgentRecoveryPinV1, DomainStoreErrorV1};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use crate::error::{corrupt_identifier, map_sqlx};

/// One row per Agent a person made a choice for. It is keyed by Agent ID
/// alone, without a foreign key, so `dure run --no-recovery` can pin a
/// planned Agent before its Run starts. Rows from before the choice column
/// are pins.
pub(crate) const CREATE_PINS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_recovery_pins (
    agent_id TEXT PRIMARY KEY,
    pinned_at_ms INTEGER NOT NULL
)
"#;

/// Whether the row keeps the Agent on its account (1) or lets recovery move
/// it (0); `pinned_at_ms` is then when the person chose either.
pub(crate) const ADD_PIN_CHOICE: &str =
    "ALTER TABLE agent_recovery_pins ADD COLUMN pinned INTEGER NOT NULL DEFAULT 1";

/// The person's choice for the Agent, or `None` when they made none.
pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRecoveryPinV1>, DomainStoreErrorV1> {
    sqlx::query("SELECT pinned, pinned_at_ms FROM agent_recovery_pins WHERE agent_id = ?1")
        .bind(agent_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_recovery_pin", error))
        .map(|row| row.as_ref().map(choice))
}

/// Every pinned Agent, in Agent order.
pub(crate) async fn list_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT agent_id FROM agent_recovery_pins WHERE pinned ORDER BY agent_id",
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("list_agent_recovery_pins", error))?
    .into_iter()
    .map(|agent_id| {
        AgentIdV1::new(agent_id).map_err(|error| corrupt_identifier("pinned agent", error))
    })
    .collect()
}

/// Records the person's choice for the Agent, keeping the time of an
/// unchanged one. Returns the choice as stored afterwards.
pub(crate) async fn put_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    pinned: bool,
    observed_at_ms: i64,
) -> Result<AgentRecoveryPinV1, DomainStoreErrorV1> {
    if observed_at_ms < 0 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "observedAtMs",
            reason: "must be nonnegative".into(),
        });
    }
    // Every SET expression reads the row as it was before the update.
    sqlx::query(
        "INSERT INTO agent_recovery_pins (agent_id, pinned, pinned_at_ms) VALUES (?1, ?2, ?3) \
        ON CONFLICT(agent_id) DO UPDATE SET pinned = excluded.pinned, pinned_at_ms = \
        CASE WHEN pinned = excluded.pinned THEN pinned_at_ms ELSE excluded.pinned_at_ms END \
        RETURNING pinned, pinned_at_ms",
    )
    .bind(agent_id.as_str())
    .bind(pinned)
    .bind(observed_at_ms)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("put_agent_recovery_pin", error))
    .map(|row| choice(&row))
}

/// The choice of a row with both its columns.
pub(crate) fn choice(row: &SqliteRow) -> AgentRecoveryPinV1 {
    AgentRecoveryPinV1 {
        pinned: row.get("pinned"),
        chosen_at_ms: row.get("pinned_at_ms"),
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{AgentRecoveryStore, CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use super::*;
    use crate::SqliteDomainStore;

    /// A store from before pins gains their table and can pin an Agent.
    #[tokio::test]
    async fn schema_sixty_three_gains_agent_pins() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        for statement in [
            "DROP TABLE agent_recovery_pins",
            "UPDATE store_metadata SET schema_version = 63",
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
        let agent_id = AgentIdV1::new("agent-before-pins").unwrap();
        assert_eq!(
            migrated
                .put_agent_recovery_pin(&agent_id, true, 10)
                .await
                .unwrap(),
            AgentRecoveryPinV1 {
                pinned: true,
                chosen_at_ms: 10
            }
        );
    }

    /// A store from before the choice column keeps every pin it holds, and
    /// can then record that a person turned recovery on for an Agent.
    #[tokio::test]
    async fn schema_sixty_six_keeps_its_pins_and_gains_the_choice() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        for statement in [
            "DROP TABLE agent_recovery_pins",
            CREATE_PINS,
            "INSERT INTO agent_recovery_pins (agent_id, pinned_at_ms) VALUES ('agent-kept', 10)",
            "UPDATE store_metadata SET schema_version = 66",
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
        let kept = AgentIdV1::new("agent-kept").unwrap();
        assert_eq!(
            migrated.agent_recovery_pin(&kept).await.unwrap(),
            Some(AgentRecoveryPinV1 {
                pinned: true,
                chosen_at_ms: 10
            })
        );
        assert_eq!(
            migrated.agent_recovery_pinned().await.unwrap(),
            vec![kept.clone()]
        );
        assert_eq!(
            migrated
                .put_agent_recovery_pin(&kept, false, 20)
                .await
                .unwrap(),
            AgentRecoveryPinV1 {
                pinned: false,
                chosen_at_ms: 20
            }
        );
        assert!(migrated.agent_recovery_pinned().await.unwrap().is_empty());
    }

    /// A development store that took the choice column as schema 66 gets the
    /// table that became schema 66 as well.
    #[tokio::test]
    async fn a_store_with_the_choice_but_not_the_selected_accounts_gains_them() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        for statement in [
            "DROP TABLE app_selected_accounts",
            "UPDATE store_metadata SET schema_version = 66",
        ] {
            sqlx::query(statement)
                .execute(&mut *connection)
                .await
                .unwrap();
        }
        drop(connection);
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        let tables: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'app_selected_accounts'",
        )
        .fetch_one(&migrated.pool)
        .await
        .unwrap();
        assert_eq!(tables, 1);
    }

    /// A repeated choice keeps its time; a changed one takes the new time.
    #[tokio::test]
    async fn a_choice_keeps_its_time_until_it_changes() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("store.sqlite"))
            .await
            .unwrap();
        let agent_id = AgentIdV1::new("agent-a").unwrap();
        assert_eq!(store.agent_recovery_pin(&agent_id).await.unwrap(), None);
        for (pinned, at_ms, chosen_at_ms) in [
            (false, 10, 10),
            (false, 20, 10),
            (true, 30, 30),
            (true, 40, 30),
        ] {
            assert_eq!(
                store
                    .put_agent_recovery_pin(&agent_id, pinned, at_ms)
                    .await
                    .unwrap(),
                AgentRecoveryPinV1 {
                    pinned,
                    chosen_at_ms
                }
            );
        }
    }

    /// The list names every pinned Agent in Agent order, and an unpinned one
    /// leaves it.
    #[tokio::test]
    async fn pinned_agents_are_listed_in_agent_order() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(&root.path().join("store.sqlite"))
            .await
            .unwrap();
        assert!(store.agent_recovery_pinned().await.unwrap().is_empty());
        let later = AgentIdV1::new("agent-b").unwrap();
        let earlier = AgentIdV1::new("agent-a").unwrap();
        for agent_id in [&later, &earlier] {
            store
                .put_agent_recovery_pin(agent_id, true, 10)
                .await
                .unwrap();
        }
        assert_eq!(
            store.agent_recovery_pinned().await.unwrap(),
            vec![earlier.clone(), later.clone()]
        );
        store
            .put_agent_recovery_pin(&earlier, false, 20)
            .await
            .unwrap();
        assert_eq!(store.agent_recovery_pinned().await.unwrap(), vec![later]);
    }
}
