use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

const PERSON: AgentNamedByV1 = AgentNamedByV1::Person;
const AGENT: AgentNamedByV1 = AgentNamedByV1::Agent;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

fn record(id: &str, display_name: &str, updated_at_ms: i64) -> AgentRecordV1 {
    AgentRecordV1 {
        agent_id: agent(id),
        workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        display_name: display_name.into(),
        created_at_ms: 1,
        updated_at_ms,
    }
}

/// A store that knows the Agents `agent-a` and `agent-b`, each under the
/// handle it was started with.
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
        store.upsert_agent(&record(id, id, 1)).await.unwrap();
    }
    store
}

async fn rename(
    store: &SqliteDomainStore,
    id: &str,
    to: &str,
    by: AgentNamedByV1,
) -> AgentRenameV1 {
    store
        .rename_agent(
            &agent(id),
            Some(&AgentNameInputV1::new(to).unwrap()),
            by,
            false,
        )
        .await
        .unwrap()
}

/// The name somebody gave the Agent, and who.
async fn held(store: &SqliteDomainStore, id: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as("SELECT given_name, named_by FROM agents WHERE agent_id = ?1")
        .bind(id)
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

fn named(name: &str, by: AgentNamedByV1) -> (Option<String>, Option<String>) {
    (Some(name.into()), Some(by.as_str().into()))
}

/// The Agents the store knows of `ids`, by ID, with the name given to each.
async fn given_names(
    store: &SqliteDomainStore,
    ids: &[AgentIdV1],
) -> Vec<(String, Option<String>)> {
    let mut names: Vec<_> = store
        .given_agent_names(ids)
        .await
        .unwrap()
        .into_iter()
        .map(|(id, name)| (id.as_str().to_owned(), name))
        .collect();
    names.sort();
    names
}

const NOBODY: (Option<String>, Option<String>) = (None, None);

#[tokio::test]
async fn a_rename_holds_and_a_repeated_one_changes_nothing() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let both = [agent("agent-b"), agent("agent-a"), agent("agent-unknown")];
    assert_eq!(
        given_names(&store, &both).await,
        [("agent-a".into(), None), ("agent-b".into(), None)],
        "nobody gave the handles the Agents were started with"
    );
    for changed in [true, false] {
        assert_eq!(
            rename(&store, "agent-a", " 서버 메시지 ", PERSON).await,
            AgentRenameV1::Renamed { changed }
        );
    }
    assert_eq!(
        given_names(&store, &both).await,
        [
            ("agent-a".into(), Some("서버 메시지".into())),
            ("agent-b".into(), None)
        ]
    );
    assert_eq!(held(&store, "agent-b").await, NOBODY);
    assert!(store.given_agent_names(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn an_agent_never_changes_a_name_a_person_gave() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert_eq!(
        rename(&store, "agent-a", "Phone messages", AGENT).await,
        AgentRenameV1::Renamed { changed: true },
        "nobody gave the handle"
    );
    assert_eq!(
        rename(&store, "agent-a", "Phone messages", PERSON).await,
        AgentRenameV1::Renamed { changed: false },
        "the same words, now a person's"
    );
    assert_eq!(
        rename(&store, "agent-a", "Something else", AGENT).await,
        AgentRenameV1::NamedByPerson
    );
    assert_eq!(
        held(&store, "agent-a").await,
        named("Phone messages", PERSON)
    );
    assert_eq!(
        rename(&store, "agent-a", "Release notes", PERSON).await,
        AgentRenameV1::Renamed { changed: true }
    );
}

/// A name a client kept from before counts only where nobody named the
/// Agent, and then is whose the client says.
#[tokio::test]
async fn an_initial_name_leaves_one_that_is_held() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let kept = AgentNameInputV1::new("Kept in the app").unwrap();
    let ids = [agent("agent-a"), agent("agent-b")];
    let initial = |id| store.rename_agent(id, Some(&kept), PERSON, true);
    assert_eq!(
        initial(&ids[0]).await.unwrap(),
        AgentRenameV1::Renamed { changed: true }
    );
    assert_eq!(
        held(&store, "agent-a").await,
        named("Kept in the app", PERSON)
    );
    for by in [AGENT, PERSON] {
        rename(&store, "agent-b", "Release notes", by).await;
        assert_eq!(initial(&ids[1]).await.unwrap(), AgentRenameV1::Named);
        assert_eq!(held(&store, "agent-b").await, named("Release notes", by));
    }
}

/// Whichever of the two the store takes first, the person's name stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_rename_stands_over_an_initial_name_at_the_same_moment() {
    let root = TempDir::new().unwrap();
    let store = std::sync::Arc::new(store(&root).await);
    for round in 0..40 {
        let id = agent("agent-a");
        store.rename_agent(&id, None, PERSON, false).await.unwrap();
        let gate = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let give = |name: &str, by, initial| {
            let (store, gate, id) = (store.clone(), gate.clone(), id.clone());
            let name = AgentNameInputV1::new(name).unwrap();
            tokio::spawn(async move {
                gate.wait().await;
                store.rename_agent(&id, Some(&name), by, initial).await
            })
        };
        let kept = give("Kept in the app", AGENT, true);
        let person = give("Release notes", PERSON, false);
        kept.await.unwrap().unwrap();
        assert_eq!(
            person.await.unwrap().unwrap(),
            AgentRenameV1::Renamed { changed: true },
            "round {round}"
        );
        assert_eq!(
            held(&store, "agent-a").await,
            named("Release notes", PERSON),
            "round {round}"
        );
    }
}

/// A name taken back leaves the Agent as if nobody had named it, so an agent
/// may name it again. An agent takes back no name a person gave.
#[tokio::test]
async fn a_name_is_taken_back_by_whoever_may_change_it() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let agent_a = agent("agent-a");
    let take_back = |by| store.rename_agent(&agent_a, None, by, false);
    rename(&store, "agent-a", "Phone messages", PERSON).await;
    assert_eq!(
        take_back(AGENT).await.unwrap(),
        AgentRenameV1::NamedByPerson
    );
    for changed in [true, false] {
        assert_eq!(
            take_back(PERSON).await.unwrap(),
            AgentRenameV1::Renamed { changed }
        );
        assert_eq!(held(&store, "agent-a").await, NOBODY);
    }
    assert_eq!(
        rename(&store, "agent-a", "Release notes", AGENT).await,
        AgentRenameV1::Renamed { changed: true }
    );
}

/// A launch retry and the app's session binding register the Agent again
/// under the name they know: its display name, which other computers address
/// it by, follows them as before, and the given name stands.
#[tokio::test]
async fn a_given_name_stands_when_the_agent_is_registered_again() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    rename(&store, "agent-a", "Phone messages", PERSON).await;
    store
        .upsert_agent(&record("agent-a", "Named in the app", 3))
        .await
        .unwrap();
    assert_eq!(
        held(&store, "agent-a").await,
        named("Phone messages", PERSON)
    );
    let record = store.agent(&agent("agent-a")).await.unwrap().unwrap();
    assert_eq!(record.display_name, "Named in the app");
    assert_eq!(record.updated_at_ms, 3);
}

#[tokio::test]
async fn a_removed_agent_keeps_its_name_and_takes_no_new_one() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    rename(&store, "agent-a", "Phone messages", PERSON).await;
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
    let operation = OperationIdV1::new("remove-a").unwrap();
    store
        .finish_agent_runtime_removal(&operation, 30)
        .await
        .unwrap();
    assert_eq!(
        held(&store, "agent-a").await,
        named("Phone messages", PERSON)
    );
    assert!(!store.review_agent_present(&agent("agent-a")).await.unwrap());
    for id in ["agent-a", "agent-unknown"] {
        assert!(matches!(
            store
                .rename_agent(
                    &agent(id),
                    Some(&AgentNameInputV1::new("Later").unwrap()),
                    PERSON,
                    false
                )
                .await,
            Err(DomainStoreErrorV1::NotFound { .. })
        ));
    }
}

/// A store from before names gains who gave them. Its Agents keep the names
/// they were registered under, which nobody gave.
#[tokio::test]
async fn schema_eighty_eight_gains_who_named_each_agent() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "ALTER TABLE agents DROP COLUMN named_by",
        "ALTER TABLE agents DROP COLUMN given_name",
        "UPDATE store_metadata SET schema_version = 88, min_reader_version = 88, \
        min_writer_version = 88",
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
    assert_eq!(held(&migrated, "agent-a").await, NOBODY);
    assert_eq!(
        rename(&migrated, "agent-a", "Phone messages", PERSON).await,
        AgentRenameV1::Renamed { changed: true }
    );
}

/// A name is found as a person types it, whole; an Agent's own ID never finds
/// another Agent that is called that.
#[tokio::test]
async fn an_agent_is_called_by_its_whole_name_in_any_case() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let called = async |words: &str| {
        let mut connection = store.pool.acquire().await.unwrap();
        agents_called_on(&mut connection, words).await.unwrap()
    };
    assert!(called("agent-a").await.is_empty());

    rename(&store, "agent-a", "Ärger im Büro", PERSON).await;
    for typed in ["Ärger im Büro", "ÄRGER  im büro", " ärger im BÜRO "] {
        assert_eq!(called(typed).await, ["agent-a"], "{typed:?}");
    }
    for other in ["Ärger", "Ärger im Büro 2", "arger im buro", ""] {
        assert!(called(other).await.is_empty(), "{other:?}");
    }

    rename(&store, "agent-b", "Ärger im Büro", PERSON).await;
    assert_eq!(called("ärger im büro").await.len(), 2);
    rename(&store, "agent-b", "agent-a", PERSON).await;
    assert!(called("agent-a").await.is_empty());
}

/// One read says what each Agent runs on and for which project, and leaves
/// out one without a record. Only a project that somebody named is told.
#[tokio::test]
async fn agents_say_their_provider_and_project_in_one_read() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    // A folder of the Agent's own, and an Agent first seen in a pane.
    for (id, project) in [
        ("agent-own", "agent-own"),
        ("agent-pane", "hmux-project:workspace-1"),
    ] {
        let project_id = ProjectIdV1::new(project).unwrap();
        let workspace_id = WorkspaceIdV1::new(format!("workspace-{id}")).unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                root_path: format!("/agents/{id}"),
                display_name: "not a name".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: format!("/agents/{id}"),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let agent = AgentRecordV1 {
            workspace_id,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            ..record(id, id, 1)
        };
        store.upsert_agent(&agent).await.unwrap();
    }

    let mut read = store
        .agent_origins(&["agent-a", "agent-own", "agent-pane", "agent-unknown"].map(agent))
        .await
        .unwrap();
    read.sort_by(|a, b| a.agent_id.as_str().cmp(b.agent_id.as_str()));
    let told: Vec<_> = read
        .iter()
        .map(|origin| {
            (
                origin.agent_id.as_str(),
                origin.provider_id.as_str(),
                origin.project_name.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("agent-a", "codex", Some("Project")),
            ("agent-own", "claude", None),
            ("agent-pane", "claude", None)
        ]
    );
    assert_eq!(store.agent_origins(&[]).await.unwrap(), []);
}
