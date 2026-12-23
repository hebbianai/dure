use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
use tempfile::TempDir;

use super::*;

fn held(id: &str, prompt: Option<&str>, held_at_ms: i64) -> HeldAgentStartV1 {
    HeldAgentStartV1 {
        operation_id: OperationIdV1::new(id).unwrap(),
        folder: "/elsewhere/a folder".into(),
        prompt: prompt.map(str::to_string),
        held_at_ms,
    }
}

#[tokio::test]
async fn a_held_start_keeps_its_prompt_until_it_is_released() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let (first, second) = (
        held("operation-b", Some("Do it"), 1),
        held("operation-a", None, 2),
    );
    assert!(
        !format!("{first:?}").contains("Do it"),
        "a log could show it"
    );
    store.hold_agent_start(&second).await.unwrap();
    store.hold_agent_start(&first).await.unwrap();
    // Asked again later: it has waited since the first time.
    let again = held("operation-b", Some("Do it"), 9);
    store.hold_agent_start(&again).await.unwrap();
    store.close().await;

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.held_agent_starts().await.unwrap(),
        [first.clone(), second.clone()]
    );
    for released in [true, false] {
        let answer = store.release_agent_start(&first.operation_id).await;
        assert_eq!(answer.unwrap(), released);
    }
    assert_eq!(store.held_agent_starts().await.unwrap(), [second]);
}

/// A store from before held starts gains their table.
#[tokio::test]
async fn schema_ninety_gains_held_starts() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    for statement in [
        "DROP TABLE held_agent_starts",
        "UPDATE store_metadata SET schema_version = 90, min_reader_version = 90, \
        min_writer_version = 90",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let start = held("operation-a", Some("Do it"), 1);
    migrated.hold_agent_start(&start).await.unwrap();
    assert_eq!(migrated.held_agent_starts().await.unwrap(), [start]);
}
