//! The app store's list of its steps (`store-steps.sql`, #2774): what each
//! step runs on the way from the oldest store this build opens to the newest,
//! as the migration runs it.

use std::cell::RefCell;

use dure_app::{CURRENT_STORE_SCHEMA_VERSION, StoreSchemaInfoV1};

use crate::SqliteDomainStore;
use crate::schema::V1_SCHEMA_STATEMENTS;

#[path = "../../../tests/support/store_steps.rs"]
mod store_steps;

/// A step as the migration ran it.
pub(super) struct Ran {
    pub(super) from: u32,
    pub(super) to: u32,
    pub(super) statements: Vec<&'static str>,
    /// Whether it ran with references unchecked until its end.
    pub(super) rebuilds: bool,
    pub(super) after: StoreSchemaInfoV1,
}

thread_local! {
    // The steps a migration on this thread ran, while a test listens.
    static RAN: RefCell<Option<Vec<Ran>>> = const { RefCell::new(None) };
}

/// A step ran its statements and left the store at `after`.
pub(super) fn ran(
    from: u32,
    to: u32,
    statements: &[&'static str],
    rebuilds: bool,
    after: StoreSchemaInfoV1,
) {
    RAN.with_borrow_mut(|ran| {
        if let Some(ran) = ran {
            ran.push(Ran {
                from,
                to,
                statements: statements.to_vec(),
                rebuilds,
                after,
            });
        }
    });
}

/// Every step, as the migration runs it on the oldest store.
pub(super) async fn record() -> Vec<Ran> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("domain.sqlite");
    crate::tests::create_v1_fixture(&path, false).await;
    RAN.set(Some(Vec::new()));
    let store = SqliteDomainStore::open(&path).await.unwrap();
    store.close().await;
    let ran = RAN.take().unwrap();
    assert_eq!(
        ran.last().map(|step| step.to),
        Some(CURRENT_STORE_SCHEMA_VERSION),
        "the migration ran on this thread, from version 1 to the newest"
    );
    ran
}

#[tokio::test]
async fn store_steps_lists_what_every_step_runs() {
    let ran = record().await;
    let mut steps = store_steps::StoreSteps::new(Some((1, V1_SCHEMA_STATEMENTS)));
    for step in &ran {
        let oldest = (step.after.min_reader_version, step.after.min_writer_version);
        steps.step(step.from, step.to, Some(oldest), &step.statements);
    }
    steps.check();
}
