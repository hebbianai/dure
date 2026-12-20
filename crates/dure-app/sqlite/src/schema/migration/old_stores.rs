//! Every store an older version held opens with this build, each sample row
//! as it was (#2774). The store at each version is built from the steps as
//! the migration runs them on the oldest store, with the rows that
//! `store-rows.sql` writes after each step.
//!
//! A step that checks whether a table has a column runs one way or the
//! other, and stores reach it both ways: one that took the step under
//! another number, such as a development store, already has the column.
//! So for each such check this also opens a store the check finds
//! otherwise, without the column it found or with the one it didn't, added
//! as the step adds it, and fails when some check never found it both ways.
//!
//! A store a new install of an older build made came from that build's
//! `CURRENT_SCHEMA_STATEMENTS` instead. Since `shape.rs` that is what the
//! steps make, and the stores of 83, 84 and 86 were found the same, but older
//! ones may order columns otherwise (see `completion_result` in the
//! migration tests). This builds none of those.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use dure_app::CURRENT_STORE_SCHEMA_VERSION;
use sqlx::sqlite::{SqliteConnectOptions, SqliteSynchronous};
use sqlx::{AssertSqlSafe, Connection, Row, SqliteConnection};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::steps::{self, Check, Ran};
use crate::SqliteDomainStore;
use crate::schema::execute_statements;

#[path = "../../../tests/support/store_rows.rs"]
mod store_rows;

use store_rows::{Rows, Samples, Table, Tables};

/// What holds no sample and needs none: the builder writes the store's
/// version, and a CHECK keeps `plan_sequence` at its default.
const UNSAMPLED: &[&str] = &["store_metadata", "workflow_action_effects.plan_sequence"];

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
}

/// The store as the steps made it, one version after another, with the
/// sample rows of every version it has reached.
struct Builder {
    connection: SqliteConnection,
    version: u32,
}

impl Builder {
    /// The store at version 1, made in `directory`.
    async fn new(directory: &Path, rows: &Rows) -> Result<Self, String> {
        let path = directory.join("built.sqlite");
        crate::tests::create_v1_fixture(&path, false).await;
        // What is built here is copied before it is read: it is never synced.
        let options = options(&path).synchronous(SqliteSynchronous::Off);
        let connection = SqliteConnection::connect_with(&options)
            .await
            .map_err(|error| error.to_string())?;
        let mut builder = Self {
            connection,
            version: 1,
        };
        builder.reach(rows, 1, (1, 1)).await?;
        Ok(builder)
    }

    /// The store one `step` on, if it does what its section says it does.
    async fn take(&mut self, rows: &Rows, step: &Ran) -> Result<(), String> {
        let failed = |error: String| format!("step {} -> {}: {error}", step.from, step.to);
        run(&mut self.connection, &step.statements, step.rebuilds)
            .await
            .map_err(failed)?;
        if rows.declares(step.to) {
            let undone = store_rows::undone(rows, step.to, &tables(&mut self.connection).await);
            if !undone.is_empty() {
                return Err(failed(undone.join("; ")));
            }
        }
        let oldest = (step.after.min_reader_version, step.after.min_writer_version);
        self.reach(rows, step.to, oldest).await
    }

    /// Writes the sample rows of `version` and records that the store is at
    /// it, with the oldest versions that read and write it.
    async fn reach(&mut self, rows: &Rows, version: u32, oldest: (u32, u32)) -> Result<(), String> {
        if let Some(sql) = rows.sql(version) {
            sqlx::raw_sql(AssertSqlSafe(sql))
                .execute(&mut self.connection)
                .await
                .map_err(|error| format!("the sample rows of version {version}: {error}"))?;
        }
        sqlx::query(
            "UPDATE store_metadata SET schema_version = ?1, min_reader_version = ?2, \
             min_writer_version = ?3",
        )
        .bind(i64::from(version))
        .bind(i64::from(oldest.0))
        .bind(i64::from(oldest.1))
        .execute(&mut self.connection)
        .await
        .map_err(|error| error.to_string())?;
        self.version = version;
        Ok(())
    }

    /// A copy of the store as it is, at `path`.
    async fn copy(&mut self, path: &Path) {
        sqlx::query("VACUUM INTO ?1")
            .bind(path.to_str().unwrap())
            .execute(&mut self.connection)
            .await
            .unwrap();
    }
}

/// Runs a step's statements in one transaction, as `migrate_change` does:
/// with references unchecked until the end when it `rebuilds` tables they
/// point into.
async fn run(
    connection: &mut SqliteConnection,
    statements: &[&'static str],
    rebuilds: bool,
) -> Result<(), String> {
    let text = |error: sqlx::Error| error.to_string();
    if rebuilds {
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut *connection)
            .await
            .map_err(text)?;
    }
    let mut transaction = connection.begin().await.map_err(text)?;
    execute_statements(&mut transaction, statements, "build_older_store")
        .await
        .map_err(|error| error.to_string())?;
    if rebuilds {
        let broken: Option<String> =
            sqlx::query_scalar("SELECT \"table\" FROM pragma_foreign_key_check")
                .fetch_optional(&mut *transaction)
                .await
                .map_err(text)?;
        if let Some(table) = broken {
            return Err(format!("rows of {table} refer to nothing"));
        }
    }
    transaction.commit().await.map_err(text)?;
    if rebuilds {
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *connection)
            .await
            .map_err(text)?;
    }
    Ok(())
}

/// Each table of the store with its columns, their defaults and its rows.
async fn tables(connection: &mut SqliteConnection) -> Tables {
    let names: Vec<String> = sqlx::query_scalar(store_rows::TABLE_NAMES)
        .fetch_all(&mut *connection)
        .await
        .unwrap();
    let mut tables = Tables::new();
    for name in names {
        let columns: Vec<(String, Option<String>)> = sqlx::query_as(store_rows::COLUMNS)
            .bind(&name)
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        let mut table = Table::default();
        for (column, default) in columns {
            let value = match store_rows::default_value(default.as_deref()) {
                Some(sql) => sqlx::query_scalar(AssertSqlSafe(sql))
                    .fetch_one(&mut *connection)
                    .await
                    .unwrap(),
                None => "NULL".to_string(),
            };
            table.defaults.push(value);
            table.columns.push(column);
        }
        // The names are the store's own.
        let rows = sqlx::query(AssertSqlSafe(store_rows::rows_of(&name, &table.columns)))
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        table.rows = rows
            .iter()
            .map(|row| (0..table.columns.len()).map(|at| row.get(at)).collect())
            .collect();
        tables.insert(name, table);
    }
    tables
}

async fn tables_at(path: &Path) -> Tables {
    let mut connection = SqliteConnection::connect_with(&options(path))
        .await
        .unwrap();
    let tables = tables(&mut connection).await;
    connection.close().await.unwrap();
    tables
}

/// What is wrong with the store at `path`, which the builder left at
/// `version`, once this build opened it, and what the migration's checks for
/// columns found on the way.
async fn opened(rows: &Rows, path: &Path, version: u32) -> (Vec<String>, Vec<(u32, Check)>) {
    let mut before = tables_at(path).await;
    let (store, heard) = steps::listen(path, SqliteDomainStore::open(path)).await;
    let store = match store {
        Ok(store) => store,
        Err(error) => {
            let wrong = vec![format!("this build doesn't open it: {error}")];
            return (wrong, heard.checks);
        }
    };
    let mut connection = store.pool.acquire().await.unwrap();
    let mut after = tables(&mut connection).await;
    // The version is checked below.
    for tables in [&mut before, &mut after] {
        tables.remove("store_metadata");
    }
    let mut wrong = store_rows::differences(rows, version, &before, &after);
    let reached: i64 = sqlx::query_scalar("SELECT schema_version FROM store_metadata")
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    if reached != i64::from(CURRENT_STORE_SCHEMA_VERSION) {
        wrong.push(format!("it opens at version {reached}"));
    }
    let broken: Vec<String> = sqlx::query_scalar("SELECT \"table\" FROM pragma_foreign_key_check")
        .fetch_all(&mut *connection)
        .await
        .unwrap();
    if !broken.is_empty() {
        wrong.push(format!("rows of {} refer to nothing", broken.join(", ")));
    }
    drop(connection);
    store.close().await;
    (wrong, heard.checks)
}

/// A store before a step that the step's check for a column finds otherwise.
struct Otherwise {
    /// How to name the store: `with` or `without` the column.
    store: String,
    /// What makes it: SQL that takes away the column the check found, or
    /// adds the one it didn't as the step adds it.
    sql: Result<String, String>,
}

fn otherwise(step: &Ran, check: &Check) -> Otherwise {
    let column = format!("{}.{}", check.table, check.column);
    if check.found {
        let sql = format!("ALTER TABLE {} DROP COLUMN {}", check.table, check.column);
        let store = format!("without {column}");
        return Otherwise {
            store,
            sql: Ok(sql),
        };
    }
    let words = |sql: &str| {
        sql.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let adds = words(&format!(
        "ALTER TABLE {} ADD COLUMN {} ",
        check.table, check.column
    ));
    let sql = step
        .statements
        .iter()
        .find(|statement| words(statement).starts_with(&adds))
        .map(|statement| statement.to_string())
        .ok_or_else(|| format!("step {} -> {} adds no column {column}", step.from, step.to));
    let store = format!("with {column}");
    Otherwise { store, sql }
}

/// What `opened` says of the store at `path`, made first to be `otherwise`.
async fn opened_otherwise(
    rows: &Rows,
    path: &Path,
    version: u32,
    Otherwise { store, sql }: Otherwise,
) -> (Vec<String>, Vec<(u32, Check)>) {
    let made = match sql {
        Ok(sql) => alter(path, &sql).await,
        Err(error) => Err(error),
    };
    if let Err(error) = made {
        let wrong = format!("the store {store} can't be made: {error}");
        return (vec![wrong], Vec::new());
    }
    let (wrong, checks) = opened(rows, path, version).await;
    let wrong = wrong
        .into_iter()
        .map(|wrong| format!("{wrong}, in the store {store}"));
    (wrong.collect(), checks)
}

/// Each check for a column of `steps` that the stores opened never found
/// otherwise, by the version its step starts from: a branch none took.
fn untaken(steps: &[Ran], checked: &BTreeSet<(u32, Check)>) -> Vec<(u32, Vec<String>)> {
    let mut found = Vec::new();
    for step in steps {
        for check in &step.checks {
            let other = Check {
                found: !check.found,
                ..check.clone()
            };
            if checked.contains(&(step.from, other)) {
                continue;
            }
            let (missing, there) = match check.found {
                true => ("missing", "there"),
                false => ("there", "missing"),
            };
            let wrong = format!(
                "step {} -> {} checks for {}.{} and never found it {missing}, only {there}",
                step.from, step.to, check.table, check.column
            );
            found.push((step.from, vec![wrong]));
        }
    }
    found
}

/// Runs `sql` on the store at `path`.
async fn alter(path: &Path, sql: &str) -> Result<(), String> {
    let text = |error: sqlx::Error| error.to_string();
    let mut connection = SqliteConnection::connect_with(&options(path))
        .await
        .map_err(text)?;
    sqlx::raw_sql(AssertSqlSafe(sql.to_owned()))
        .execute(&mut connection)
        .await
        .map_err(text)?;
    connection.close().await.map_err(text)
}

/// The store at the newest version, as `steps` make it with `rows`.
async fn newest(directory: &Path, rows: &Rows, steps: &[Ran]) -> Result<Builder, String> {
    let mut builder = Builder::new(directory, rows).await?;
    for step in steps {
        builder.take(rows, step).await?;
    }
    Ok(builder)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_older_store_opens_with_its_rows_as_they_were() {
    let rows = Arc::new(Rows::read());
    let steps = steps::record().await;
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    // Each store opens alone, so a few open at once.
    let turns = Arc::new(Semaphore::new(4));
    let mut opens = JoinSet::new();
    let mut found = Vec::new();
    for step in &steps {
        let version = builder.version;
        // The store as built, and for each check the step makes for a
        // column, one the check finds otherwise.
        let others = step.checks.iter().map(|check| Some(otherwise(step, check)));
        for other in std::iter::once(None).chain(others) {
            // The copy, and the backup that opening it makes, go with this.
            let copied = tempfile::tempdir().unwrap();
            builder.copy(&copied.path().join("domain.sqlite")).await;
            let (sample, turn) = (rows.clone(), turns.clone().acquire_owned().await.unwrap());
            opens.spawn(async move {
                let path = copied.path().join("domain.sqlite");
                let (wrong, checks) = match other {
                    None => opened(&sample, &path, version).await,
                    Some(other) => opened_otherwise(&sample, &path, version, other).await,
                };
                drop((turn, copied));
                (version, wrong, checks)
            });
        }
        if let Err(error) = builder.take(&rows, step).await {
            found.push((step.to, vec![format!("the store can't be made: {error}")]));
            break;
        }
    }
    let mut checked = BTreeSet::new();
    let mut opened = 0;
    for (version, wrong, checks) in opens.join_all().await {
        found.push((version, wrong));
        checked.extend(checks);
        opened += 1;
    }
    // Each check for a column chose between two ways for its step to go.
    found.extend(untaken(&steps, &checked));
    store_rows::assert_none_wrong(found);
    let stores = steps
        .iter()
        .map(|step| 1 + step.checks.len())
        .sum::<usize>();
    assert_eq!(opened, stores, "a store at every older version opened");
}

#[tokio::test]
async fn every_table_and_column_has_a_sample() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    let mut samples = Samples::default();
    samples.add(&tables(&mut builder.connection).await);
    for step in steps::record().await {
        if let Err(error) = builder.take(&rows, &step).await {
            panic!("The store can't be made with its sample rows: {error}");
        }
        samples.add(&tables(&mut builder.connection).await);
    }
    store_rows::assert_sampled(&rows, CURRENT_STORE_SCHEMA_VERSION, &samples, UNSAMPLED);
}

/// A step that rows of an older store can't pass, such as one that adds a
/// column they can't fill or a CHECK they fail, is refused for that reason,
/// though a store without rows takes it.
#[tokio::test]
async fn a_step_the_rows_cant_pass_is_refused_for_that_reason() {
    let steps = steps::record().await;
    let last = steps.last().unwrap();
    let step = |statement| Ran {
        from: last.to,
        to: last.to + 1,
        statements: vec![statement],
        rebuilds: false,
        after: last.after.clone(),
        checks: Vec::new(),
    };
    let (sampled, unsampled) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let rows = Rows::read();
    let mut sampled = newest(sampled.path(), &rows, &steps).await.unwrap();
    let mut unsampled = newest(unsampled.path(), &Rows::default(), &steps)
        .await
        .unwrap();
    for (statement, reason) in [
        (
            "ALTER TABLE operation_events ADD COLUMN filled TEXT NOT NULL",
            "Cannot add a NOT NULL column with default value NULL",
        ),
        (
            "ALTER TABLE operation_events ADD COLUMN counted INTEGER NOT NULL DEFAULT 0 \
             CHECK (counted > 0)",
            "CHECK constraint failed",
        ),
    ] {
        let refused = sampled.take(&rows, &step(statement)).await.unwrap_err();
        assert!(
            refused.starts_with(&format!("step {} -> {}: ", last.to, last.to + 1))
                && refused.contains(reason),
            "{statement}\nis refused with: {refused}"
        );
        unsampled
            .take(&Rows::default(), &step(statement))
            .await
            .unwrap();
    }
}
