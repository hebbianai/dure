use std::sync::Mutex;

use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStoreErrorV1};

use super::OpenStep::{self, *};
use crate::SqliteDomainStore;

/// What opening the store at `path` came to, and the steps it told.
async fn open(path: &std::path::Path) -> (Result<(), DomainStoreErrorV1>, Vec<OpenStep>) {
    let told = Mutex::new(Vec::new());
    let opened =
        SqliteDomainStore::open_observed(path, &|step| told.lock().unwrap().push(step)).await;
    let opened = match opened {
        Ok(store) => {
            store.close().await;
            Ok(())
        }
        Err(error) => Err(error),
    };
    (opened, told.into_inner().unwrap())
}

fn every_step(from: Option<u32>) -> Vec<OpenStep> {
    let to = CURRENT_STORE_SCHEMA_VERSION;
    vec![
        Inspect,
        Migrate { from, to },
        Connect,
        RebuildOperations,
        RebuildAgentStarts,
        RebuildPluginChanges,
        RebuildPluginTargets,
        RebuildPluginOwnership,
    ]
}

#[tokio::test]
async fn an_open_tells_each_step_with_the_schema_it_found() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("new.sqlite");
    for from in [None, Some(CURRENT_STORE_SCHEMA_VERSION)] {
        let (opened, told) = open(&path).await;
        opened.unwrap();
        assert_eq!(told, every_step(from));
    }
    let old = directory.path().join("old.sqlite");
    crate::tests::create_v1_fixture(&old, false).await;
    let (opened, told) = open(&old).await;
    opened.unwrap();
    assert_eq!(told, every_step(Some(1)));
}

#[tokio::test]
async fn an_open_that_a_damaged_journal_refuses_tells_no_step_after_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("store.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    // An event whose body says nothing.
    sqlx::query(
        "INSERT INTO operation_events \
         (event_id, operation_id, sequence, body_json, created_at_ms) \
         VALUES ('event-1', 'operation-1', 1, '{}', 1)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;
    let (opened, told) = open(&path).await;
    assert!(matches!(opened, Err(DomainStoreErrorV1::Storage { .. })));
    assert_eq!(told, every_step(Some(CURRENT_STORE_SCHEMA_VERSION))[..4]);
}
