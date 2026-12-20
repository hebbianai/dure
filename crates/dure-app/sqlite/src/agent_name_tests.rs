use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

const PERSON: AgentNamedByV1 = AgentNamedByV1::Person;
const AGENT: AgentNamedByV1 = AgentNamedByV1::Agent;
/// A rename asked for just now, and a name a client kept from before.
const NOW: bool = false;
const INITIAL: bool = true;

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

fn name(id: &str, name: &str, named_by: Option<AgentNamedByV1>) -> AgentNameV1 {
    AgentNameV1 {
        agent_id: agent(id),
        name: name.into(),
        named_by,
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
    initial: bool,
) -> AgentRenameV1 {
    store
        .rename_agent(&agent(id), &AgentNameInputV1::new(to).unwrap(), by, initial)
        .await
        .unwrap()
}

async fn held(store: &SqliteDomainStore, id: &str) -> AgentNameV1 {
    store.agent_names_of(&[agent(id)]).await.unwrap().remove(0)
}

#[tokio::test]
async fn a_rename_holds_and_a_repeated_one_changes_nothing() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let both = [agent("agent-b"), agent("agent-a"), agent("agent-unknown")];
    assert_eq!(
        store.agent_names_of(&both).await.unwrap(),
        [
            name("agent-a", "agent-a", None),
            name("agent-b", "agent-b", None)
        ],
        "every Agent it knows goes by its handle until somebody renames it"
    );
    let renamed = name("agent-a", "서버 메시지", Some(PERSON));
    for changed in [true, false] {
        assert_eq!(
            rename(&store, "agent-a", " 서버 메시지 ", PERSON, NOW).await,
            AgentRenameV1::Renamed {
                name: renamed.clone(),
                changed
            }
        );
    }
    assert_eq!(
        store.agent_names_of(&both).await.unwrap(),
        [renamed, name("agent-b", "agent-b", None)]
    );
    assert!(store.agent_names_of(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn an_agent_never_changes_a_name_a_person_gave() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let by_agent = name("agent-a", "Phone messages", Some(AGENT));
    assert_eq!(
        rename(&store, "agent-a", "Phone messages", AGENT, NOW).await,
        AgentRenameV1::Renamed {
            name: by_agent.clone(),
            changed: true
        },
        "nobody gave the handle"
    );
    let by_person = name("agent-a", "Phone messages", Some(PERSON));
    assert_eq!(
        rename(&store, "agent-a", "Phone messages", PERSON, NOW).await,
        AgentRenameV1::Renamed {
            name: by_person.clone(),
            changed: true
        },
        "the same words, now a person's"
    );
    assert_eq!(
        rename(&store, "agent-a", "Something else", AGENT, NOW).await,
        AgentRenameV1::NamedByPerson(by_person.clone())
    );
    assert_eq!(held(&store, "agent-a").await, by_person);
    assert!(matches!(
        rename(&store, "agent-a", "Release notes", PERSON, NOW).await,
        AgentRenameV1::Renamed { changed: true, .. }
    ));
}

/// The app sends the names people gave there before this backend kept names.
/// One may be weeks old; only a person's name given here since keeps it out.
#[tokio::test]
async fn a_name_a_client_kept_counts_where_no_person_named_the_agent() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert_eq!(
        rename(&store, "agent-a", "Kept", PERSON, INITIAL).await,
        AgentRenameV1::Renamed {
            name: name("agent-a", "Kept", Some(PERSON)),
            changed: true
        },
        "nobody named it here"
    );
    rename(&store, "agent-b", "An agent's", AGENT, NOW).await;
    assert_eq!(
        rename(&store, "agent-b", "Kept", PERSON, INITIAL).await,
        AgentRenameV1::Renamed {
            name: name("agent-b", "Kept", Some(PERSON)),
            changed: true
        },
        "an agent should not have changed a person's name"
    );
    rename(&store, "agent-b", "Given here", PERSON, NOW).await;
    let given = name("agent-b", "Given here", Some(PERSON));
    assert_eq!(
        rename(&store, "agent-b", "Kept", PERSON, INITIAL).await,
        AgentRenameV1::Renamed {
            name: given.clone(),
            changed: false
        }
    );
    assert_eq!(held(&store, "agent-b").await, given);
}

/// A Run's record and the app's session binding register the Agent again
/// under the name they know.
#[tokio::test]
async fn a_given_name_stands_when_the_agent_is_registered_again() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    store
        .upsert_agent(&record("agent-b", "Named in the app", 2))
        .await
        .unwrap();
    assert_eq!(
        held(&store, "agent-b").await,
        name("agent-b", "Named in the app", None),
        "a name nobody gave here follows its registration, as before"
    );
    // An agent's name first: it may not replace a person's.
    for by in [AGENT, PERSON] {
        rename(&store, "agent-a", "Phone messages", by, NOW).await;
        store
            .upsert_agent(&record("agent-a", "agent-a", 3))
            .await
            .unwrap();
        assert_eq!(
            held(&store, "agent-a").await,
            name("agent-a", "Phone messages", Some(by))
        );
    }
    let record = store.agent(&agent("agent-a")).await.unwrap().unwrap();
    assert_eq!(record.display_name, "Phone messages");
    assert_eq!(record.updated_at_ms, 3, "the registration still holds");
}

#[tokio::test]
async fn a_removed_agent_keeps_its_name_and_takes_no_new_one() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    rename(&store, "agent-a", "Phone messages", PERSON, NOW).await;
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
        name("agent-a", "Phone messages", Some(PERSON))
    );
    for id in ["agent-a", "agent-unknown"] {
        assert!(matches!(
            store
                .rename_agent(
                    &agent(id),
                    &AgentNameInputV1::new("Later").unwrap(),
                    PERSON,
                    NOW
                )
                .await,
            Err(DomainStoreErrorV1::NotFound { .. })
        ));
    }
}

#[tokio::test]
async fn a_namer_the_store_does_not_know_is_refused_as_corrupt() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    // Pragmas hold for one connection.
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "PRAGMA ignore_check_constraints = ON",
        "UPDATE agents SET named_by = 'app' WHERE agent_id = 'agent-a'",
        "PRAGMA ignore_check_constraints = OFF",
    ] {
        sqlx::query(statement)
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    drop(connection);
    assert!(matches!(
        store.agent_names_of(&[agent("agent-a")]).await,
        Err(DomainStoreErrorV1::Storage {
            code: "corrupt_row",
            ..
        })
    ));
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
    assert_eq!(
        held(&migrated, "agent-a").await,
        name("agent-a", "agent-a", None)
    );
    assert!(matches!(
        rename(&migrated, "agent-a", "Phone messages", PERSON, NOW).await,
        AgentRenameV1::Renamed { changed: true, .. }
    ));
}

/// `dure runs` selects an Agent by the name somebody gave it. Its handle, and
/// a name a client registered it under, select it by its Run as before.
#[tokio::test]
async fn only_a_name_somebody_gave_finds_its_agents() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let find = async |to: &str, limit| {
        let given = store
            .agents_given_name(&AgentNameInputV1::new(to).unwrap(), limit)
            .await
            .unwrap();
        given
            .into_iter()
            .map(|name| name.agent_id.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(find("agent-a", 8).await.is_empty(), "a handle");
    store
        .upsert_agent(&record("agent-b", "Named in the app", 2))
        .await
        .unwrap();
    assert!(find("Named in the app", 8).await.is_empty());
    rename(&store, "agent-b", "Phone messages", AGENT, NOW).await;
    rename(&store, "agent-a", "Phone messages", PERSON, NOW).await;
    assert_eq!(find("Phone messages", 8).await, ["agent-a", "agent-b"]);
    assert_eq!(find("Phone messages", 1).await, ["agent-a"]);
    assert!(find("phone messages", 8).await.is_empty(), "words as given");
}
