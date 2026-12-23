use dure_app::{
    AgentRenameV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

const PERSON: AgentNamedByV1 = AgentNamedByV1::Person;
const AGENT: AgentNamedByV1 = AgentNamedByV1::Agent;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

fn name(words: &str) -> AgentNameInputV1 {
    AgentNameInputV1::new(words).unwrap()
}

fn record(id: &str, updated_at_ms: i64) -> AgentRecordV1 {
    AgentRecordV1 {
        agent_id: agent(id),
        workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        display_name: "handle".into(),
        created_at_ms: 1,
        updated_at_ms,
    }
}

async fn store(root: &TempDir) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let project_id = ProjectIdV1::new("project-1").unwrap();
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
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id,
            root_path: "/workspace/project".into(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
}

/// The names kept for starts, by Agent, and who gave each.
async fn kept(store: &SqliteDomainStore) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT agent_id, name, named_by FROM agent_start_names ORDER BY agent_id")
        .fetch_all(&store.pool)
        .await
        .unwrap()
}

async fn held(store: &SqliteDomainStore, id: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as("SELECT given_name, named_by FROM agents WHERE agent_id = ?1")
        .bind(id)
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_agent_is_registered_under_the_first_name_its_start_kept() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let id = agent("agent-a");
    for (words, by) in [("Phone messages", PERSON), ("Other words", AGENT)] {
        store.keep_start_name(&id, &name(words), by).await.unwrap();
    }
    assert_eq!(
        kept(&store).await,
        [("agent-a".into(), "Phone messages".into(), "person".into())]
    );

    // A registration that is refused leaves the name for the next one.
    let mut refused = record("agent-a", 1);
    refused.workspace_id = WorkspaceIdV1::new("workspace-unknown").unwrap();
    store.register_spawned_agent(&refused).await.unwrap_err();
    assert_eq!(kept(&store).await.len(), 1);

    store
        .register_spawned_agent(&record("agent-a", 1))
        .await
        .unwrap();
    let phone = (Some("Phone messages".into()), Some("person".into()));
    assert_eq!(held(&store, "agent-a").await, phone);
    assert!(kept(&store).await.is_empty());

    // A rename stands when the launch registers the Agent again, also after
    // the start was asked again.
    let relay = name("Relay");
    let renamed = store.rename_agent(&id, Some(&relay), PERSON, false);
    assert_eq!(
        renamed.await.unwrap(),
        AgentRenameV1::Renamed { changed: true }
    );
    store
        .keep_start_name(&id, &name("Phone messages"), PERSON)
        .await
        .unwrap();
    assert!(kept(&store).await.is_empty());
    store
        .register_spawned_agent(&record("agent-a", 2))
        .await
        .unwrap();
    assert_eq!(held(&store, "agent-a").await.0.as_deref(), Some("Relay"));

    // An Agent whose start kept no name has none.
    store
        .register_spawned_agent(&record("agent-b", 1))
        .await
        .unwrap();
    assert_eq!(held(&store, "agent-b").await, (None, None));
}

/// A store from before gains the table, and its Agents keep their names.
#[tokio::test]
async fn schema_ninety_two_gains_the_names_of_starts() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    store.upsert_agent(&record("agent-a", 1)).await.unwrap();
    store
        .rename_agent(&agent("agent-a"), Some(&name("Relay")), PERSON, false)
        .await
        .unwrap();
    for statement in [
        "DROP TABLE agent_start_names",
        "UPDATE store_metadata SET schema_version = 92, min_reader_version = 92, \
        min_writer_version = 92",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        held(&migrated, "agent-a").await,
        (Some("Relay".into()), Some("person".into()))
    );
    migrated
        .keep_start_name(&agent("agent-b"), &name("Phone messages"), AGENT)
        .await
        .unwrap();
    assert_eq!(kept(&migrated).await.len(), 1);
}
