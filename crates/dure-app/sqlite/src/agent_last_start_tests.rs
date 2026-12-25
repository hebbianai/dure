use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

fn start(id: &str, runtime: &str, cause: AgentStartCauseV1, at: i64) -> AgentLastStartV1 {
    AgentLastStartV1 {
        agent_id: agent(id),
        runtime_ref: runtime.into(),
        cause,
        started_at_ms: at,
    }
}

/// A store that knows the Agents `agent-a` and `agent-b`.
async fn store(root: &TempDir) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let project_id = ProjectIdV1::new("project-1").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-1").unwrap();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: "/workspace/project".into(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    for id in ["agent-a", "agent-b"] {
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent(id),
                workspace_id: workspace_id.clone(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: id.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
    }
    store
}

async fn held(store: &SqliteDomainStore) -> Vec<(String, String)> {
    sqlx::query_as("SELECT agent_id, runtime_ref FROM agent_last_starts ORDER BY agent_id")
        .fetch_all(&store.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn each_cause_reads_back_and_a_start_replaces_the_one_before() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    for (at, cause) in AgentStartCauseV1::ALL.into_iter().enumerate() {
        let runtime = format!("runtime-{at}");
        let started = start("agent-a", &runtime, cause, at as i64);
        store.record_agent_start(&started).await.unwrap();
        assert_eq!(
            store
                .agent_last_start(&agent("agent-a"), &runtime)
                .await
                .unwrap(),
            Some(started)
        );
    }
    assert_eq!(held(&store).await.len(), 1);
    // One that is written late replaces no newer one.
    store
        .record_agent_start(&start("agent-a", "late", AgentStartCauseV1::Message, 2))
        .await
        .unwrap();
    assert_eq!(held(&store).await[0].1, "runtime-5");
}

/// The Agent runs on another runtime by now, whose start nobody recorded, and
/// a newer build wrote a cause that this one can't name.
#[tokio::test]
async fn a_stale_row_and_an_unknown_cause_read_as_no_start() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let id = agent("agent-a");
    store
        .record_agent_start(&start("agent-a", "old", AgentStartCauseV1::Schedule, 5))
        .await
        .unwrap();
    assert_eq!(store.agent_last_start(&id, "new").await.unwrap(), None);
    assert!(store.agent_last_start(&id, "old").await.unwrap().is_some());
    sqlx::query("UPDATE agent_last_starts SET cause = 'tide'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert_eq!(store.agent_last_start(&id, "old").await.unwrap(), None);
}

#[tokio::test]
async fn a_finished_removal_deletes_the_agents_row_and_takes_none_after() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    for id in ["agent-a", "agent-b"] {
        store
            .record_agent_start(&start(id, id, AgentStartCauseV1::Request, 5))
            .await
            .unwrap();
    }
    // The stopped close a removal leaves before its cleanup finishes.
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
        journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
        VALUES ('remove-a', 'remove-a', 'agent-a', 'stopped', 2, '{}', '{}', 1, 1)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .finish_agent_runtime_removal(&OperationIdV1::new("remove-a").unwrap(), 30)
        .await
        .unwrap();
    let left = [("agent-b".to_owned(), "agent-b".to_owned())];
    assert_eq!(held(&store).await, left);
    for id in ["agent-a", "agent-unknown"] {
        store
            .record_agent_start(&start(id, "late", AgentStartCauseV1::Message, 40))
            .await
            .unwrap();
    }
    assert_eq!(held(&store).await, left);
}

/// A store from before gains the table, and none of its Agents a row.
#[tokio::test]
async fn schema_ninety_five_gains_the_last_starts() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    for statement in [
        "DROP TABLE agent_last_starts",
        "UPDATE store_metadata SET schema_version = 95, min_reader_version = 95, \
        min_writer_version = 95",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert!(held(&migrated).await.is_empty());
    migrated
        .record_agent_start(&start("agent-a", "new", AgentStartCauseV1::Request, 1))
        .await
        .unwrap();
    assert_eq!(held(&migrated).await.len(), 1);
}
