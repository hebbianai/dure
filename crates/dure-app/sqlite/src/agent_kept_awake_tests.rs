use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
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

/// Whether the two stay awake.
async fn kept(store: &SqliteDomainStore) -> (bool, bool) {
    (
        store.agent_kept_awake(&agent("agent-a")).await.unwrap(),
        store.agent_kept_awake(&agent("agent-b")).await.unwrap(),
    )
}

#[tokio::test]
async fn the_last_choice_holds_for_that_agent_alone() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert_eq!(kept(&store).await, (false, false));
    for keep in [true, true, false, false, true] {
        store
            .keep_agent_awake(&agent("agent-a"), keep)
            .await
            .unwrap();
        assert_eq!(kept(&store).await, (keep, false));
    }
}

#[tokio::test]
async fn a_finished_removal_deletes_the_choice_and_takes_none_after() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    for id in ["agent-a", "agent-b"] {
        store.keep_agent_awake(&agent(id), true).await.unwrap();
        store.follow_checks(&agent(id), true).await.unwrap();
    }
    for status in ["queued", "withdrawing", "waiting", "told", "uncertain"] {
        store
            .record_check_delivery(&agent("agent-a"), "pr", status, status)
            .await
            .unwrap();
    }
    store
        .record_check_delivery(&agent("agent-b"), "pr", "other", "waiting")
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
        .finish_agent_runtime_removal(&OperationIdV1::new("remove-a").unwrap(), 30)
        .await
        .unwrap();
    let left: Vec<String> =
        sqlx::query_scalar("SELECT head_commit FROM pull_request_deliveries ORDER BY head_commit")
            .fetch_all(&store.pool)
            .await
            .unwrap();
    assert_eq!(left, ["other", "queued", "withdrawing"]);
    assert_eq!(kept(&store).await, (false, true));
    assert!(!store.follows_checks(&agent("agent-a")).await.unwrap());
    assert!(store.follows_checks(&agent("agent-b")).await.unwrap());
    for id in ["agent-a", "agent-unknown"] {
        assert!(matches!(
            store.follow_checks(&agent(id), true).await,
            Err(DomainStoreErrorV1::NotFound { .. })
        ));
        assert!(matches!(
            store.keep_agent_awake(&agent(id), true).await,
            Err(DomainStoreErrorV1::NotFound { .. })
        ));
    }
}

/// A store from before gains the table and keeps an Agent awake.
#[tokio::test]
async fn schema_ninety_seven_gains_the_agents_kept_awake() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "DROP TABLE agents_kept_awake",
        "UPDATE store_metadata SET schema_version = 97, min_reader_version = 97, \
        min_writer_version = 97",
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
    migrated
        .keep_agent_awake(&agent("agent-a"), true)
        .await
        .unwrap();
    assert_eq!(kept(&migrated).await, (true, false));
}

#[tokio::test]
async fn pull_request_following_is_off_after_migration_and_survives_a_restart() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let original = store(&root).await;
    for statement in [
        "DROP TABLE IF EXISTS agents_following_checks",
        "DROP TABLE IF EXISTS pull_request_deliveries",
        "UPDATE store_metadata SET schema_version = 107, min_reader_version = 107, min_writer_version = 107",
    ] {
        sqlx::query(statement)
            .execute(&original.pool)
            .await
            .unwrap();
    }
    original.close().await;
    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let a = agent("agent-a");
    assert!(!migrated.follows_checks(&a).await.unwrap());
    migrated.follow_checks(&a, true).await.unwrap();
    migrated.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert!(reopened.follows_checks(&a).await.unwrap());
    assert!(!reopened.follows_checks(&agent("agent-b")).await.unwrap());
}

#[tokio::test]
async fn a_v112_check_follower_keeps_its_switch_and_receipts_and_old_sql_still_works() {
    let root = TempDir::new().unwrap();
    let original = store(&root).await;
    let a = agent("agent-a");
    original
        .record_check_delivery(&a, "pr", "head", "told")
        .await
        .unwrap();
    for sql in [
        "DROP TABLE IF EXISTS pull_request_review_starts",
        "INSERT INTO agents_following_checks VALUES ('agent-a')",
        "UPDATE store_metadata SET schema_version=112",
    ] {
        sqlx::query(sql).execute(&original.pool).await.unwrap();
    }
    original.close().await;
    let upgraded = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        upgraded.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(upgraded.schema_info().min_writer_version, 53);
    assert!(upgraded.follows_checks(&a).await.unwrap());
    assert_eq!(
        upgraded
            .check_delivery("pr", "head")
            .await
            .unwrap()
            .as_deref(),
        Some("told")
    );
    sqlx::query("INSERT OR IGNORE INTO agents_following_checks VALUES ('agent-b')")
        .execute(&upgraded.pool)
        .await
        .unwrap();
    assert!(upgraded.follows_checks(&agent("agent-b")).await.unwrap());
    upgraded.follow_checks(&a, true).await.unwrap();
    upgraded.follow_checks(&a, false).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pull_request_review_starts WHERE agent_id='agent-a'"
        )
        .fetch_one(&upgraded.pool)
        .await
        .unwrap(),
        0
    );
}

#[tokio::test]
async fn removal_forgets_the_handover_at_every_step() {
    use crate::ContextStep::*;
    for step in [
        Waiting,
        Writing {
            turns: 1,
            offset: 20,
        },
        Ready("answer".into()),
        Starting("answer".into()),
        Uncertain("answer".into()),
        Failed("changed".into()),
    ] {
        let root = TempDir::new().unwrap();
        let store = store(&root).await;
        let id = agent("agent-a");
        let job = crate::ContextAction {
            asked_at_ms: 100,
            progress_at_ms: 100,
            attempts: 0,
            waiting: false,
            agent: id.clone(),
            revision: 1,
            conversation: "conversation".into(),
            chat: None,
            terminal: Some("terminal".into()),
            key: "handover-a".into(),
            compact: false,
            earlier: Default::default(),
            messages: Default::default(),
            step,
        };
        store.keep_context_action(&job, None).await.unwrap();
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
            .finish_agent_runtime_removal(&OperationIdV1::new("remove-a").unwrap(), 30)
            .await
            .unwrap();

        assert!(
            store.context_action(&id).await.unwrap().is_none(),
            "{:?}",
            job.step
        );
        assert!(store.context_actions().await.unwrap().is_empty());
    }
}
