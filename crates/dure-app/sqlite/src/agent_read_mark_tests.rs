use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

fn mark(agent_id: &str, terminal_epoch: &str, read_through: u64) -> AgentReadMarkV1 {
    AgentReadMarkV1 {
        agent_id: agent(agent_id),
        terminal_epoch: terminal_epoch.into(),
        read_through,
    }
}

/// A store that knows the Agents `agent-a` and `agent-b`.
async fn store(root: &TempDir) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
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
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: ProviderIdV1::new("provider.codex").unwrap(),
                display_name: id.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
    }
    store
}

async fn marks(store: &SqliteDomainStore, ids: &[&str]) -> Vec<AgentReadMarkV1> {
    let ids: Vec<_> = ids.iter().map(|id| agent(id)).collect();
    store.agent_read_marks(&ids).await.unwrap()
}

#[tokio::test]
async fn a_mark_only_moves_forward_and_a_replayed_lower_one_changes_nothing() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert!(marks(&store, &["agent-a"]).await.is_empty());
    assert!(store.agent_read_marks(&[]).await.unwrap().is_empty());

    let first = store
        .advance_agent_read_mark(&mark("agent-a", "terminal-1", 3), 10)
        .await
        .unwrap();
    assert_eq!(
        first,
        AgentReadMarkWriteV1 {
            mark: mark("agent-a", "terminal-1", 3),
            changed: true
        }
    );
    for replayed in [3, 2, 0] {
        assert_eq!(
            store
                .advance_agent_read_mark(&mark("agent-a", "terminal-1", replayed), 20)
                .await
                .unwrap(),
            AgentReadMarkWriteV1 {
                mark: mark("agent-a", "terminal-1", 3),
                changed: false
            },
            "{replayed}"
        );
    }
    assert!(
        store
            .advance_agent_read_mark(&mark("agent-a", "terminal-1", 5), 30)
            .await
            .unwrap()
            .changed
    );
    assert_eq!(
        marks(&store, &["agent-a", "agent-b"]).await,
        [mark("agent-a", "terminal-1", 5)]
    );
}

#[tokio::test]
async fn each_turn_count_keeps_its_own_mark_from_turn_zero() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    // Turn 0: what the Agent showed as the count began was read.
    let start = store
        .advance_agent_read_mark(&mark("agent-a", "terminal-2", 0), 5)
        .await
        .unwrap();
    assert!(start.changed);
    assert_eq!(
        marks(&store, &["agent-a"]).await,
        [mark("agent-a", "terminal-2", 0)]
    );
    let again = store
        .advance_agent_read_mark(&mark("agent-a", "terminal-2", 0), 6)
        .await
        .unwrap();
    assert!(!again.changed);

    for (written, at_ms) in [
        (mark("agent-a", "terminal-1", 7), 10),
        (mark("agent-a", "terminal-2", 1), 20),
        (mark("agent-b", "terminal-1", 2), 30),
    ] {
        assert!(
            store
                .advance_agent_read_mark(&written, at_ms)
                .await
                .unwrap()
                .changed
        );
    }
    // A late write in the earlier count leaves the newer one as it is.
    store
        .advance_agent_read_mark(&mark("agent-a", "terminal-1", 4), 40)
        .await
        .unwrap();
    assert_eq!(
        marks(&store, &["agent-a", "agent-b"]).await,
        [
            mark("agent-a", "terminal-2", 1),
            mark("agent-a", "terminal-1", 7),
            mark("agent-b", "terminal-1", 2),
        ]
    );
}

#[tokio::test]
async fn an_agent_keeps_the_marks_of_its_newest_counts() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let counts = MAX_AGENT_READ_MARK_COUNTS + 2;
    for count in 0..counts {
        store
            .advance_agent_read_mark(
                &mark("agent-a", &format!("terminal-{count:02}"), 1),
                i64::from(count),
            )
            .await
            .unwrap();
    }
    store
        .advance_agent_read_mark(&mark("agent-b", "terminal-00", 1), 0)
        .await
        .unwrap();
    let kept: Vec<_> = marks(&store, &["agent-a"])
        .await
        .into_iter()
        .map(|mark| mark.terminal_epoch)
        .collect();
    let newest: Vec<_> = (2..counts)
        .map(|count| format!("terminal-{count:02}"))
        .collect();
    assert_eq!(kept, newest);
    // Another Agent's marks are its own.
    assert_eq!(marks(&store, &["agent-b"]).await.len(), 1);
}

#[tokio::test]
async fn an_unknown_agent_is_refused_and_a_bad_mark_never_reaches_the_store() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert!(matches!(
        store
            .advance_agent_read_mark(&mark("agent-unknown", "terminal-1", 1), 10)
            .await,
        Err(DomainStoreErrorV1::NotFound {
            entity: "agent",
            ..
        })
    ));
    assert!(matches!(
        store
            .advance_agent_read_mark(&mark("agent-a", "", 1), 10)
            .await,
        Err(DomainStoreErrorV1::InvalidRecord {
            field: "terminalEpoch",
            ..
        })
    ));
    assert!(matches!(
        store
            .advance_agent_read_mark(&mark("agent-a", "terminal-1", 1), -1)
            .await,
        Err(DomainStoreErrorV1::InvalidRecord { field: "atMs", .. })
    ));
    assert!(
        marks(&store, &["agent-a", "agent-unknown"])
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_finished_removal_deletes_the_agents_marks_and_takes_none_after() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    store
        .advance_agent_read_mark(&mark("agent-a", "terminal-1", 2), 10)
        .await
        .unwrap();
    store
        .advance_agent_read_mark(&mark("agent-b", "terminal-1", 2), 10)
        .await
        .unwrap();
    // The stopped close a removal leaves before its cleanup finishes; this
    // test reads no more of its record than whether it finished.
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
        journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
        VALUES ('remove-a', 'remove-a', 'agent-a', 'stopped', 2, '{}', '{}', 1, 1)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .advance_agent_read_mark(&mark("agent-a", "terminal-1", 3), 20)
        .await
        .unwrap();

    let operation = OperationIdV1::new("remove-a").unwrap();
    store
        .finish_agent_runtime_removal(&operation, 30)
        .await
        .unwrap();
    assert_eq!(
        marks(&store, &["agent-a", "agent-b"]).await,
        [mark("agent-b", "terminal-1", 2)]
    );
    assert!(matches!(
        store
            .advance_agent_read_mark(&mark("agent-a", "terminal-1", 4), 40)
            .await,
        Err(DomainStoreErrorV1::NotFound { .. })
    ));
}

/// A store from before read marks gains their table and can mark an Agent.
#[tokio::test]
async fn schema_eighty_one_gains_read_marks() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "DROP TABLE agent_read_marks",
        "UPDATE store_metadata SET schema_version = 81, min_reader_version = 81, \
        min_writer_version = 81",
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
    assert!(
        migrated
            .advance_agent_read_mark(&mark("agent-a", "terminal-1", 1), 10)
            .await
            .unwrap()
            .changed
    );
}
