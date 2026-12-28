//! Durable dismissals ("It's fine as it is") of unfinished-agent notices
//! (#4859). One row per Agent whose current unfinished episode the person
//! accepted; deleted automatically when the Agent's removal finishes.

use dure_app::{AgentIdV1, AgentUnfinishedDismissalV1, DomainStoreErrorV1};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::{corrupt_identifier, map_sqlx};

pub(crate) const CREATE_UNFINISHED_DISMISSALS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_unfinished_dismissals (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    episode TEXT NOT NULL CHECK (length(episode) > 0),
    dismissed_at_ms INTEGER NOT NULL CHECK (dismissed_at_ms >= 0)
)
"#;

impl SqliteDomainStore {
    /// The newest dismissal recorded for `agent_id`, if any.
    pub async fn agent_unfinished_dismissal(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Option<AgentUnfinishedDismissalV1>, DomainStoreErrorV1> {
        Ok(self
            .agent_unfinished_dismissals_of(std::slice::from_ref(agent_id))
            .await?
            .pop())
    }

    /// Every recorded dismissal among `agent_ids`, ordered by Agent.
    pub async fn agent_unfinished_dismissals_of(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentUnfinishedDismissalV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, episode, dismissed_at_ms FROM agent_unfinished_dismissals \
             WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(") ORDER BY agent_id");
        query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_unfinished_dismissals", error))?
            .iter()
            .map(parse_row)
            .collect()
    }

    /// Records the person's dismissal of `dismissal.episode`. Returns whether
    /// the stored episode changed. Refuses an unknown or removed Agent as not
    /// found.
    pub async fn dismiss_agent_unfinished(
        &self,
        dismissal: &AgentUnfinishedDismissalV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        const OPERATION: &str = "dismiss_agent_unfinished";
        dismissal.validate()?;
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(dismissal.agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: dismissal.agent_id.as_str().to_owned(),
            });
        }
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT episode FROM agent_unfinished_dismissals WHERE agent_id = ?1",
        )
        .bind(dismissal.agent_id.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        let changed = previous.as_deref() != Some(dismissal.episode.as_str());
        if changed {
            sqlx::query(
                "INSERT INTO agent_unfinished_dismissals (agent_id, episode, dismissed_at_ms) \
                 VALUES (?1, ?2, ?3) \
                 ON CONFLICT(agent_id) DO UPDATE SET \
                     episode = excluded.episode, \
                     dismissed_at_ms = excluded.dismissed_at_ms",
            )
            .bind(dismissal.agent_id.as_str())
            .bind(&dismissal.episode)
            .bind(dismissal.dismissed_at_ms)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(changed)
    }
}

fn parse_row(row: &sqlx::sqlite::SqliteRow) -> Result<AgentUnfinishedDismissalV1, DomainStoreErrorV1> {
    let record = AgentUnfinishedDismissalV1 {
        agent_id: AgentIdV1::new(row.get::<String, _>("agent_id"))
            .map_err(|error| corrupt_identifier("unfinished dismissal agent", error))?,
        episode: row.get("episode"),
        dismissed_at_ms: row.get("dismissed_at_ms"),
    };
    record.validate()?;
    Ok(record)
}

/// Deletes the dismissal row of the Agent whose runtime close `operation_id`
/// is, in the caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_unfinished_dismissals WHERE agent_id = \
         (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentIdV1, AgentRecordV1, AgentUnfinishedDismissalV1, CURRENT_STORE_SCHEMA_VERSION,
        DomainStore, DomainStoreErrorV1, ProjectIdV1, ProjectRecordV1, ProviderIdV1, WorkspaceIdV1,
        WorkspaceRecordV1,
    };

    use crate::SqliteDomainStore;

    async fn seeded_store() -> (tempfile::TempDir, SqliteDomainStore, AgentIdV1) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("state.sqlite3"))
            .await
            .unwrap();
        assert_eq!(
            store.schema_info().await.unwrap().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let project = ProjectIdV1::new("project-1").unwrap();
        let workspace = WorkspaceIdV1::new("workspace-1").unwrap();
        let agent = AgentIdV1::new("agent-1").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project.clone(),
                root_path: "/tmp/project-1".into(),
                display_name: "Project".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace.clone(),
                project_id: project,
                root_path: "/tmp/project-1/.worktrees/agent-1".into(),
                base_commit_sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent.clone(),
                workspace_id: workspace,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: "Agent".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        (dir, store, agent)
    }

    #[tokio::test]
    async fn dismissal_persists_deduplicates_same_episode_and_advances_on_new_episode() {
        let (_dir, store, agent) = seeded_store().await;
        assert_eq!(store.agent_unfinished_dismissal(&agent).await.unwrap(), None);

        let first = AgentUnfinishedDismissalV1 {
            agent_id: agent.clone(),
            episode: "stopped:op-1".into(),
            dismissed_at_ms: 100,
        };
        assert!(store.dismiss_agent_unfinished(&first).await.unwrap());
        assert_eq!(
            store.agent_unfinished_dismissal(&agent).await.unwrap(),
            Some(first.clone())
        );
        // Same episode is idempotent and reports unchanged.
        assert!(!store.dismiss_agent_unfinished(&first).await.unwrap());

        let next = AgentUnfinishedDismissalV1 {
            agent_id: agent.clone(),
            episode: "rest:op-2:5000".into(),
            dismissed_at_ms: 200,
        };
        assert!(store.dismiss_agent_unfinished(&next).await.unwrap());
        assert_eq!(
            store
                .agent_unfinished_dismissals_of(std::slice::from_ref(&agent))
                .await
                .unwrap(),
            vec![next]
        );

        let missing = AgentUnfinishedDismissalV1 {
            agent_id: AgentIdV1::new("agent-missing").unwrap(),
            episode: "stopped:op-1".into(),
            dismissed_at_ms: 100,
        };
        assert!(matches!(
            store.dismiss_agent_unfinished(&missing).await,
            Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                ..
            })
        ));
    }
}
