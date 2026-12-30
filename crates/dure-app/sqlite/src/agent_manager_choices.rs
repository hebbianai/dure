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

// No backfill. A listing written by an older client says nothing about delivery.
pub(crate) const CREATE_NOTICE_PARENTS: &str = "CREATE TABLE IF NOT EXISTS agent_notice_parents (
    agent_id TEXT NOT NULL,
    parent_id TEXT NOT NULL CHECK (parent_id <> agent_id),
    active INTEGER NOT NULL DEFAULT 1,
    last_question TEXT,
    PRIMARY KEY (agent_id, parent_id)
)";
pub(crate) const INDEX_NOTICE_PARENTS: &str = "CREATE INDEX IF NOT EXISTS agent_notice_parents_by_parent ON agent_notice_parents(parent_id, agent_id)";

pub(crate) const ONE_NOTICE_PARENT: &str = "CREATE UNIQUE INDEX IF NOT EXISTS agent_notice_parents_current ON agent_notice_parents(agent_id) WHERE active = 1";

pub struct NoticeMove {
    pub child: AgentIdV1,
    pub previous: Option<AgentIdV1>,
    pub expected_override: Option<AgentIdV1>,
    pub destination: String,
    pub run: dure_app::OperationIdV1,
    pub parent: Option<AgentIdV1>,
}

async fn record_worker_on(
    connection: &mut sqlx::SqliteConnection,
    from: &AgentIdV1,
    key: &str,
    to: &AgentIdV1,
    child: &AgentIdV1,
) -> Result<(), DomainStoreErrorV1> {
    let saved = sqlx::query("UPDATE agent_hand_offs SET workers_json =
                   json_insert(coalesce(workers_json, '[]'), '$[#]', ?3)
                   WHERE agent_id=?1 AND request_key=?2 AND recipient=?4 AND completed_at_ms IS NOT NULL")
                    .bind(from.as_str()).bind(key).bind(child.as_str())
                    .bind(to.as_str())
                    .execute(connection).await.map_err(|e|map_sqlx("record_handed_worker",e))?;
    if saved.rows_affected() != 1 {
        return Err(crate::error::identity_conflict(
            "hand_off",
            key,
            "the recipient did not take the work",
        ));
    }

    Ok(())
}

impl SqliteDomainStore {
    /// A retry can find the worker already at the confirmed destination.
    pub async fn record_handed_worker(
        &self,
        from: &AgentIdV1,
        key: &str,
        to: &AgentIdV1,
        child: &AgentIdV1,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .begin_immediate_with_retry("record_handed_worker")
            .await?;
        record_worker_on(&mut tx, from, key, to, child).await?;
        tx.commit()
            .await
            .map_err(|e| map_sqlx("record_handed_worker", e))
    }

    /// The recorded choice of each of these Agents that has one, in no
    /// particular order.
    pub async fn agent_manager_choices(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentManagerChoiceRecordV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|e| map_sqlx("read_choices", e))?;
        Self::choices_on(&mut connection, agent_ids).await
    }

    async fn choices_on(
        connection: &mut sqlx::SqliteConnection,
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
            .fetch_all(connection)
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
        self.put_agent_manager_move(records, &[], None)
            .await
            .map(|_| ())
    }

    /// The sparse override map. Delivery reads one snapshot for the whole pass.
    pub async fn notice_parents(
        &self,
    ) -> Result<std::collections::BTreeMap<AgentIdV1, AgentIdV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|e| map_sqlx("read_notice_parents", e))?;
        Self::notice_parents_on(&mut connection).await
    }

    /// Choices and routes at one read snapshot, independent of pending deliveries.
    pub async fn manager_links(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<
        (
            Vec<AgentManagerChoiceRecordV1>,
            std::collections::BTreeMap<AgentIdV1, AgentIdV1>,
        ),
        DomainStoreErrorV1,
    > {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| map_sqlx("read_links", e))?;
        let choices = Self::choices_on(&mut tx, agent_ids).await?;
        let routes = Self::notice_parents_on(&mut tx).await?;
        tx.commit().await.map_err(|e| map_sqlx("read_links", e))?;
        Ok((choices, routes))
    }

    pub(crate) async fn notice_parents_on(
        connection: &mut sqlx::SqliteConnection,
    ) -> Result<std::collections::BTreeMap<AgentIdV1, AgentIdV1>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT agent_id,parent_id FROM agent_notice_parents WHERE active = 1",
        )
        .fetch_all(connection)
        .await
        .map_err(|e| map_sqlx("read_notice_parents", e))?
        .into_iter()
        .map(|(child, parent)| {
            let parse = |id| {
                AgentIdV1::new(id)
                    .map_err(|e| crate::error::corrupt_identifier("agent_notice_parents", e))
            };
            Ok((parse(child)?, parse(parent)?))
        })
        .collect()
    }

    /// A Chat batch has a fresh input ID each time. Remember the last question
    /// per recipient while a worker moves, even on returning to its first lead.
    pub async fn question_heard(
        &self,
        child: &AgentIdV1,
        parent: &AgentIdV1,
        marker: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_notice_parents WHERE agent_id=?1 AND parent_id=?2 AND last_question=?3)")
            .bind(child.as_str()).bind(parent.as_str()).bind(marker).fetch_one(&self.pool).await
            .map_err(|e|map_sqlx("question_heard",e))
    }

    /// Move the listing, recipient and any waiting Chat part in one transaction.
    pub async fn put_agent_manager_move(
        &self,
        records: &[AgentManagerChoiceRecordV1],
        moves: &[NoticeMove],
        hand_off: Option<(&AgentIdV1, &str)>,
    ) -> Result<Vec<dure_app::AgentInteractionSessionIdV1>, DomainStoreErrorV1> {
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
        let mut changed = Vec::new();
        for movement in moves {
            let record = records
                .iter()
                .find(|r| r.agent_id == movement.child)
                .ok_or_else(|| {
                    crate::error::identity_conflict(
                        "notice_parent",
                        movement.child.as_str(),
                        "a transfer needs a listing",
                    )
                })?;
            // Commit the handoff receipt with the move. A retry never takes back
            // a worker that was subsequently moved elsewhere.
            if let Some((from, key)) = hand_off {
                let to = record.manager_choice.manager().ok_or_else(|| {
                    crate::error::identity_conflict("hand_off", key, "missing target")
                })?;
                record_worker_on(&mut transaction, from, key, to, &movement.child).await?;
            }
            let current: Option<String> = sqlx::query_scalar(
                "SELECT parent_id FROM agent_notice_parents WHERE agent_id=?1 AND active=1",
            )
            .bind(movement.child.as_str())
            .fetch_optional(&mut *transaction)
            .await
            .map_err(|e| map_sqlx("check_moved_parent", e))?;
            if current.as_deref() != movement.expected_override.as_ref().map(AgentIdV1::as_str) {
                return Err(crate::error::identity_conflict(
                    "notice_parent",
                    movement.child.as_str(),
                    "the parent changed",
                ));
            }
            crate::orchestration::child_transfers::detach_on(
                &mut transaction,
                &movement.run,
                &movement.destination,
                record.updated_at_ms,
            )
            .await?;
            if let Some(session) = crate::child_result_notices::detach_on(
                &mut transaction,
                &movement.run,
                movement
                    .previous
                    .as_ref()
                    .map(|parent| (&movement.child, parent)),
                record.updated_at_ms,
                false,
            )
            .await?
            {
                changed.push(session);
            }
            for statement in [
                "DELETE FROM agent_notice_parents WHERE agent_id=?1 AND active=1 AND last_question IS NULL",
                "UPDATE agent_notice_parents SET active=0 WHERE agent_id=?1 AND active=1",
            ] {
                sqlx::query(statement)
                    .bind(movement.child.as_str())
                    .execute(&mut *transaction)
                    .await
                    .map_err(|e| map_sqlx("release_notice_parent", e))?;
            }
            if let Some(parent) = &movement.parent {
                sqlx::query(
                    "INSERT INTO agent_notice_parents(agent_id,parent_id) VALUES(?1,?2)
                    ON CONFLICT(agent_id,parent_id) DO UPDATE SET active=1",
                )
                .bind(movement.child.as_str())
                .bind(parent.as_str())
                .execute(&mut *transaction)
                .await
                .map_err(|e| map_sqlx("write_notice_parent", e))?;
            }
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("write_agent_manager_choices", error))?;
        Ok(changed)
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
    async fn one_current_parent_keeps_a_previous_parents_question_receipt() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO agent_notice_parents(agent_id,parent_id,active,last_question)
                 VALUES ('worker','first',0,'input_required:one'), ('worker','second',1,NULL)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store.notice_parents().await.unwrap(),
            [(agent("worker"), agent("second"))].into()
        );
        assert!(
            store
                .question_heard(&agent("worker"), &agent("first"), "input_required:one")
                .await
                .unwrap()
        );
        assert!(
            !store
                .question_heard(&agent("worker"), &agent("second"), "input_required:one")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn agent_manager_upgrade_keeps_old_choices_listing_only() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let old = record(
            "agent-worker",
            AgentManagerChoiceV1::Agent(agent("agent-lead")),
            1,
        );
        store
            .put_agent_manager_choices(std::slice::from_ref(&old))
            .await
            .unwrap();
        sqlx::query("DROP TABLE IF EXISTS agent_notice_parents")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("ALTER TABLE agent_hand_offs DROP COLUMN workers_json")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE store_metadata SET schema_version = 128")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(choices(&migrated, &["agent-worker"]).await, vec![old]);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_notice_parents")
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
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
