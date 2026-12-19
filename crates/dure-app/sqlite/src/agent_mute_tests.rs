use dure_app::{
    AgentRecordV1, CURRENT_STORE_SCHEMA_VERSION, DomainStore, OperationIdV1, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use tempfile::TempDir;

use super::*;

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

fn mute(agent_id: &str, muted: bool) -> AgentMuteV1 {
    AgentMuteV1 {
        agent_id: agent(agent_id),
        muted,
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

/// What the store holds for the two.
async fn held(store: &SqliteDomainStore) -> Vec<AgentMuteV1> {
    let both = [agent("agent-a"), agent("agent-b")];
    store.agent_mutes_of(&both).await.unwrap()
}

/// A change the person made just now, and what a client kept from before.
const NOW: bool = false;
const INITIAL: bool = true;

#[tokio::test]
async fn the_last_change_holds_and_a_repeated_one_changes_nothing() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    assert!(held(&store).await.is_empty());
    for (muted, changed) in [(true, true), (true, false), (false, true), (true, true)] {
        let written = store
            .set_agent_mute(&mute("agent-a", muted), NOW)
            .await
            .unwrap();
        assert_eq!(
            written,
            AgentMuteWriteV1 {
                mute: mute("agent-a", muted),
                changed
            }
        );
    }
    // An Agent nobody set it for is not named, and another's is its own.
    assert_eq!(store.agent_mutes().await.unwrap(), [mute("agent-a", true)]);
    assert_eq!(held(&store).await, [mute("agent-a", true)]);
    assert!(store.agent_mutes_of(&[]).await.unwrap().is_empty());
}

/// The second computer updates weeks later and sends what it kept. The person
/// has unmuted the Agent since, on the first one.
#[tokio::test]
async fn a_mute_a_client_kept_never_brings_back_one_that_was_lifted() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let set = async |muted, initial| {
        let written = store
            .set_agent_mute(&mute("agent-a", muted), initial)
            .await
            .unwrap();
        (written.mute.muted, written.changed)
    };
    assert_eq!(set(true, INITIAL).await, (true, true), "nobody has set it");
    assert_eq!(set(false, NOW).await, (false, true));
    assert_eq!(set(true, INITIAL).await, (false, false), "it was lifted");
    assert_eq!(
        set(true, NOW).await,
        (true, true),
        "a person may mute again"
    );
}

/// Also where the person lifted a mute this backend had never heard of.
#[tokio::test]
async fn a_mute_lifted_before_any_was_known_stays_lifted() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let lifted = store
        .set_agent_mute(&mute("agent-a", false), NOW)
        .await
        .unwrap();
    assert!(!lifted.changed);
    let kept = store
        .set_agent_mute(&mute("agent-a", true), INITIAL)
        .await
        .unwrap();
    assert!(!kept.mute.muted);
}

/// Between two clients that each send what they kept, the mute wins: somebody
/// set it on purpose, and the other merely never did.
#[tokio::test]
async fn of_two_kept_choices_the_mute_wins() {
    for order in [[true, false], [false, true]] {
        let root = TempDir::new().unwrap();
        let store = store(&root).await;
        for muted in order {
            store
                .set_agent_mute(&mute("agent-a", muted), INITIAL)
                .await
                .unwrap();
        }
        assert_eq!(held(&store).await, [mute("agent-a", true)], "{order:?}");
    }
}

#[tokio::test]
async fn a_finished_removal_deletes_the_agents_mute_and_takes_none_after() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    for id in ["agent-a", "agent-b"] {
        store.set_agent_mute(&mute(id, true), NOW).await.unwrap();
    }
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
    // Under way, the Agent is still the person's to mute.
    let lifted = store.set_agent_mute(&mute("agent-a", false), NOW).await;
    assert!(lifted.unwrap().changed);
    store
        .set_agent_mute(&mute("agent-a", true), NOW)
        .await
        .unwrap();
    let operation = OperationIdV1::new("remove-a").unwrap();
    store
        .finish_agent_runtime_removal(&operation, 30)
        .await
        .unwrap();
    assert_eq!(held(&store).await, [mute("agent-b", true)]);
    for id in ["agent-a", "agent-unknown"] {
        assert!(matches!(
            store.set_agent_mute(&mute(id, true), NOW).await,
            Err(DomainStoreErrorV1::NotFound { .. })
        ));
    }
}

/// A store from before mutes gains their table and can mute an Agent.
#[tokio::test]
async fn schema_eighty_three_gains_mutes() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "DROP TABLE agent_mutes",
        "UPDATE store_metadata SET schema_version = 83, min_reader_version = 83, \
        min_writer_version = 83",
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
    let written = migrated
        .set_agent_mute(&mute("agent-a", true), NOW)
        .await
        .unwrap();
    assert!(written.changed);
}
