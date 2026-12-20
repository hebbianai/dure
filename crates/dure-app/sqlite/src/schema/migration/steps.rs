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
    /// What it found when it checked for columns, which chose what it ran.
    pub(super) checks: Vec<Check>,
}

/// What a step found when it checked whether a table has a column.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::schema) struct Check {
    pub(in crate::schema) table: String,
    pub(in crate::schema) column: String,
    pub(in crate::schema) present: bool,
}

/// What the migration did while a test listened: the steps it ran, and the
/// checks for columns of a step it has yet to finish.
#[derive(Default)]
pub(super) struct Heard {
    pub(super) steps: Vec<Ran>,
    pub(super) pending: Vec<Check>,
}

tokio::task_local! {
    // What the migration does in the task a test listens in: it runs in the
    // task that opens the store, while other tests open stores of their own.
    static LISTENING: RefCell<Heard>;
}

/// Runs `open` while listening: what it returns, and what the migration did.
pub(super) async fn listen<T>(open: impl Future<Output = T>) -> (T, Heard) {
    let listened = async {
        let opened = open.await;
        (opened, LISTENING.with(RefCell::take))
    };
    LISTENING.scope(RefCell::default(), listened).await
}

/// Tells a listening test what the migration did.
fn hear(event: impl FnOnce(&mut Heard)) {
    let _ = LISTENING.try_with(|heard| event(&mut heard.borrow_mut()));
}

/// A step ran its statements and left the store at `after`.
pub(super) fn ran(
    (from, to): (u32, u32),
    statements: &[&'static str],
    rebuilds: bool,
    after: StoreSchemaInfoV1,
) {
    hear(|heard| {
        let checks = std::mem::take(&mut heard.pending);
        heard.steps.push(Ran {
            from,
            to,
            statements: statements.to_vec(),
            rebuilds,
            after,
            checks,
        });
    });
}

/// The step the migration is on checked whether `table` has `column`.
pub(in crate::schema) fn checked(table: &str, column: &str, present: bool) {
    hear(|heard| {
        heard.pending.push(Check {
            table: table.into(),
            column: column.into(),
            present,
        });
    });
}

/// Every step, as the migration runs it on the oldest store, with what its
/// checks for columns found there.
pub(super) async fn record() -> Vec<Ran> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("domain.sqlite");
    crate::tests::create_v1_fixture(&path, false).await;
    let ((), heard) = listen(async {
        SqliteDomainStore::open(&path).await.unwrap().close().await;
    })
    .await;
    assert_eq!(
        heard.pending,
        [],
        "every check for a column belongs to a step that ran"
    );
    assert_eq!(
        heard.steps.last().map(|step| step.to),
        Some(CURRENT_STORE_SCHEMA_VERSION),
        "the migration ran from version 1 to the newest"
    );
    assert!(
        heard.steps.iter().any(|step| !step.checks.is_empty()),
        "the steps' checks for columns were heard"
    );
    heard.steps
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
