//! The app store's list of its steps (`store-steps.sql`, #2774): what each
//! step runs on the way from the oldest store this build opens to the newest,
//! as the migration runs it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dure_app::{CURRENT_STORE_SCHEMA_VERSION, StoreSchemaInfoV1};
use sqlx::SqlitePool;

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
    pub(in crate::schema) found: bool,
}

/// What the migration did to a store a test listens to: the steps it ran,
/// and what each check for a column found, by the version the store was at.
#[derive(Default)]
pub(super) struct Heard {
    pub(super) steps: Vec<Ran>,
    pub(super) checks: Vec<(u32, Check)>,
}

// The stores tests listen to, by their files: a migration may run on any
// thread, and other tests open stores of their own meanwhile.
static LISTENING: Mutex<BTreeMap<PathBuf, Heard>> = Mutex::new(BTreeMap::new());

/// The file a pool's store is in, as `listen` names it.
fn file_of(pool: &SqlitePool) -> Option<PathBuf> {
    std::fs::canonicalize(pool.connect_options().get_filename()).ok()
}

/// Runs `open` while listening to the store at `path`: what it returns, and
/// what the migration did to the store.
pub(super) async fn listen<T>(path: &Path, open: impl Future<Output = T>) -> (T, Heard) {
    let path = std::fs::canonicalize(path).unwrap();
    LISTENING
        .lock()
        .unwrap()
        .insert(path.clone(), Heard::default());
    let opened = open.await;
    let heard = LISTENING.lock().unwrap().remove(&path).unwrap();
    (opened, heard)
}

/// A step ran its statements and left the store at `after`.
pub(super) fn ran(
    pool: &SqlitePool,
    (from, to): (u32, u32),
    statements: &[&'static str],
    rebuilds: bool,
    after: StoreSchemaInfoV1,
) {
    let Some(path) = file_of(pool) else { return };
    if let Some(heard) = LISTENING.lock().unwrap().get_mut(&path) {
        heard.steps.push(Ran {
            from,
            to,
            statements: statements.to_vec(),
            rebuilds,
            after,
            checks: Vec::new(),
        });
    }
}

/// A step checked whether `table` has `column` and `found` it or not.
pub(in crate::schema) async fn checked(pool: &SqlitePool, table: &str, column: &str, found: bool) {
    let Some(path) = file_of(pool) else { return };
    if !LISTENING.lock().unwrap().contains_key(&path) {
        return;
    }
    let version: i64 = sqlx::query_scalar("SELECT schema_version FROM store_metadata")
        .fetch_one(pool)
        .await
        .unwrap();
    let check = Check {
        table: table.into(),
        column: column.into(),
        found,
    };
    if let Some(heard) = LISTENING.lock().unwrap().get_mut(&path) {
        heard.checks.push((u32::try_from(version).unwrap(), check));
    }
}

/// Every step, as the migration runs it on the oldest store, with what its
/// checks for columns found there.
pub(super) async fn record() -> Vec<Ran> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("domain.sqlite");
    crate::tests::create_v1_fixture(&path, false).await;
    let ((), heard) = listen(&path, async {
        SqliteDomainStore::open(&path).await.unwrap().close().await;
    })
    .await;
    let mut steps = heard.steps;
    for (from, check) in heard.checks {
        let step = steps.iter_mut().find(|step| step.from == from);
        step.expect("a check for a column belongs to the step it chooses for")
            .checks
            .push(check);
    }
    assert_eq!(
        steps.last().map(|step| step.to),
        Some(CURRENT_STORE_SCHEMA_VERSION),
        "the migration ran from version 1 to the newest"
    );
    assert!(
        steps.iter().any(|step| !step.checks.is_empty()),
        "the steps' checks for columns were heard"
    );
    steps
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
