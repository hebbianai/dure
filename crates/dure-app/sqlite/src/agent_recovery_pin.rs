//! Agents a person kept on their account. Automatic recovery never moves a
//! pinned Agent: at its limit it waits for the reported reset when its
//! provider's policy continues after one, and otherwise stops.

use dure_app::{AgentIdV1, DomainStoreErrorV1};
use sqlx::SqliteConnection;

use crate::error::{corrupt_identifier, map_sqlx};

/// One row per pinned Agent. It is keyed by Agent ID alone, without a
/// foreign key, so `dure run --no-recovery` can pin a planned Agent before
/// its Run starts.
pub(crate) const CREATE_PINS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_recovery_pins (
    agent_id TEXT PRIMARY KEY,
    pinned_at_ms INTEGER NOT NULL
)
"#;

/// When a person pinned the Agent, or `None` when recovery may move it.
pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>("SELECT pinned_at_ms FROM agent_recovery_pins WHERE agent_id = ?1")
        .bind(agent_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_recovery_pin", error))
}

/// Every pinned Agent, in Agent order.
pub(crate) async fn list_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>("SELECT agent_id FROM agent_recovery_pins ORDER BY agent_id")
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("list_agent_recovery_pins", error))?
        .into_iter()
        .map(|agent_id| {
            AgentIdV1::new(agent_id).map_err(|error| corrupt_identifier("pinned agent", error))
        })
        .collect()
}

/// Pins the Agent, keeping the time of an existing pin, or removes its pin.
/// Returns the pin as stored afterwards.
pub(crate) async fn put_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    pinned: bool,
    observed_at_ms: i64,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    if pinned {
        if observed_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "observedAtMs",
                reason: "must be nonnegative".into(),
            });
        }
        sqlx::query(
            "INSERT INTO agent_recovery_pins (agent_id, pinned_at_ms) VALUES (?1, ?2) \
            ON CONFLICT(agent_id) DO NOTHING",
        )
        .bind(agent_id.as_str())
        .bind(observed_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("pin_agent_recovery", error))?;
    } else {
        sqlx::query("DELETE FROM agent_recovery_pins WHERE agent_id = ?1")
            .bind(agent_id.as_str())
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("unpin_agent_recovery", error))?;
    }
    read_on(connection, agent_id).await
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
            Some(10)
        );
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
