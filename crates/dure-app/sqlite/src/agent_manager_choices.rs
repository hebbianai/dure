use dure_app::{AgentIdV1, AgentManagerChoiceRecordV1, DomainStoreErrorV1};
use sqlx::{QueryBuilder, Sqlite};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

/// One row per Agent a person placed; an Agent without one is managed by
/// the parent its Run recorded.
pub(crate) const CREATE_AGENT_MANAGER_CHOICES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_manager_choices (
    agent_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
)
"#;

impl SqliteDomainStore {
    /// The recorded choice of each of these Agents that has one, in no
    /// particular order.
    pub async fn agent_manager_choices(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentManagerChoiceRecordV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT record_json FROM agent_manager_choices WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(")");
        query
            .build_query_scalar::<String>()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_manager_choices", error))?
            .iter()
            .map(|source| {
                serde_json::from_str(source)
                    .map_err(|error| serialization("agent manager choice", error))
            })
            .collect()
    }

    /// Records these choices in one transaction, replacing each Agent's
    /// earlier one: every Agent of one move lands, or none does.
    pub async fn put_agent_manager_choices(
        &self,
        records: &[AgentManagerChoiceRecordV1],
    ) -> Result<(), DomainStoreErrorV1> {
        let mut rows = Vec::with_capacity(records.len());
        for record in records {
            record.validate()?;
            let source = serde_json::to_string(record)
                .map_err(|error| serialization("agent manager choice", error))?;
            rows.push((record.agent_id.as_str(), source));
        }
        let mut transaction = self
            .begin_immediate_with_retry("write_agent_manager_choices")
            .await?;
        for (agent_id, source) in rows {
            sqlx::query(
                "INSERT INTO agent_manager_choices (agent_id, record_json) VALUES (?1, ?2) \
                ON CONFLICT(agent_id) DO UPDATE SET record_json = excluded.record_json",
            )
            .bind(agent_id)
            .bind(source)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("write_agent_manager_choices", error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("write_agent_manager_choices", error))
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{AgentManagerChoiceV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use super::*;

    fn agent(id: &str) -> AgentIdV1 {
        AgentIdV1::new(id).unwrap()
    }

    fn record(child: &str, choice: AgentManagerChoiceV1, at_ms: i64) -> AgentManagerChoiceRecordV1 {
        AgentManagerChoiceRecordV1 {
            schema_version: 1,
            agent_id: agent(child),
            manager_choice: choice,
            updated_at_ms: at_ms,
        }
    }

    async fn choices(store: &SqliteDomainStore, ids: &[&str]) -> Vec<AgentManagerChoiceRecordV1> {
        let ids: Vec<_> = ids.iter().map(|id| agent(id)).collect();
        let mut read = store.agent_manager_choices(&ids).await.unwrap();
        read.sort_by(|left, right| left.agent_id.cmp(&right.agent_id));
        read
    }

    #[tokio::test]
    async fn a_move_records_every_agent_and_replaces_their_earlier_choice() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        assert!(choices(&store, &["agent-a", "agent-b"]).await.is_empty());
        assert!(store.agent_manager_choices(&[]).await.unwrap().is_empty());

        let under_lead = AgentManagerChoiceV1::Agent(agent("agent-lead"));
        store
            .put_agent_manager_choices(&[
                record("agent-a", under_lead.clone(), 10),
                record("agent-b", under_lead.clone(), 10),
            ])
            .await
            .unwrap();
        assert_eq!(
            choices(&store, &["agent-a", "agent-b", "agent-c"]).await,
            vec![
                record("agent-a", under_lead.clone(), 10),
                record("agent-b", under_lead.clone(), 10),
            ]
        );

        store
            .put_agent_manager_choices(&[record("agent-a", AgentManagerChoiceV1::TopLevel, 20)])
            .await
            .unwrap();
        assert_eq!(
            choices(&store, &["agent-a", "agent-b"]).await,
            vec![
                record("agent-a", AgentManagerChoiceV1::TopLevel, 20),
                record("agent-b", under_lead, 10),
            ]
        );
    }

    #[tokio::test]
    async fn an_invalid_record_writes_nothing_of_its_move() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let itself = record("agent-b", AgentManagerChoiceV1::Agent(agent("agent-b")), 10);
        assert!(
            store
                .put_agent_manager_choices(&[
                    record("agent-a", AgentManagerChoiceV1::TopLevel, 10),
                    itself,
                ])
                .await
                .is_err()
        );
        assert!(choices(&store, &["agent-a", "agent-b"]).await.is_empty());
    }

    #[tokio::test]
    async fn schema_sixty_two_gains_the_choice_table() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        sqlx::query("DROP TABLE agent_manager_choices")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE store_metadata SET schema_version = 62")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let top = record("agent-a", AgentManagerChoiceV1::TopLevel, 1);
        migrated
            .put_agent_manager_choices(std::slice::from_ref(&top))
            .await
            .unwrap();
        assert_eq!(choices(&migrated, &["agent-a"]).await, vec![top]);
    }
}
