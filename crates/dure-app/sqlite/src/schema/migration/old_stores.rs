//! Every store an older version held opens with this build, each sample row
//! as it was (#2774). The store at each version is built from the steps as
//! the migration runs them on the oldest store, with the rows that
//! `store-rows.sql` writes after each step.

use std::path::Path;
use std::sync::Arc;

use dure_app::CURRENT_STORE_SCHEMA_VERSION;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{AssertSqlSafe, Connection, Row, SqliteConnection};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::steps::{self, Ran};
use crate::SqliteDomainStore;
use crate::schema::V1_SCHEMA_STATEMENTS;

#[path = "../../../tests/support/store_rows.rs"]
mod store_rows;

use store_rows::{Rows, Table, Tables};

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
        // What is built here is copied before it is read: it is never synced.
        let options = options(&directory.join("built.sqlite"))
            .journal_mode(SqliteJournalMode::Memory)
            .synchronous(SqliteSynchronous::Off);
        let connection = SqliteConnection::connect_with(&options)
            .await
            .map_err(|error| error.to_string())?;
        let mut builder = Self {
            connection,
            version: 0,
        };
        run(&mut builder.connection, V1_SCHEMA_STATEMENTS, false)
            .await
            .map_err(|error| format!("version 1: {error}"))?;
        builder.reach(rows, 1, (1, 1)).await?;
        Ok(builder)
    }

    /// The store one `step` on.
    async fn take(&mut self, rows: &Rows, step: &Ran) -> Result<(), String> {
        run(&mut self.connection, &step.statements, step.rebuilds)
            .await
            .map_err(|error| format!("step {} -> {}: {error}", step.from, step.to))?;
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
            "INSERT INTO store_metadata \
             (singleton, schema_version, min_reader_version, min_writer_version) \
             VALUES (1, ?1, ?2, ?3) ON CONFLICT (singleton) DO UPDATE SET \
             schema_version = ?1, min_reader_version = ?2, min_writer_version = ?3",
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

/// Runs a step's statements in one transaction, as the migration does: with
/// references unchecked until the end when it `rebuilds` tables they point
/// into.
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
    for statement in statements {
        sqlx::raw_sql(AssertSqlSafe(*statement))
            .execute(&mut *transaction)
            .await
            .map_err(text)?;
    }
    let broken: Option<String> =
        sqlx::query_scalar("SELECT \"table\" FROM pragma_foreign_key_check")
            .fetch_optional(&mut *transaction)
            .await
            .map_err(text)?;
    if let Some(table) = broken {
        return Err(format!("rows of {table} refer to nothing"));
    }
    transaction.commit().await.map_err(text)?;
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *connection)
        .await
        .map_err(text)?;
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
/// `version`, once this build opened it.
async fn opened(rows: &Rows, path: &Path, version: u32) -> Vec<String> {
    let mut before = tables_at(path).await;
    let store = match SqliteDomainStore::open(path).await {
        Ok(store) => store,
        Err(error) => return vec![format!("this build doesn't open it: {error}")],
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
    wrong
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
    for step in steps
        .iter()
        .take_while(|step| step.from < CURRENT_STORE_SCHEMA_VERSION)
    {
        let version = builder.version;
        // The copy, and the backup that opening it makes, go with this.
        let copied = tempfile::tempdir().unwrap();
        builder.copy(&copied.path().join("domain.sqlite")).await;
        let (sample, turn) = (rows.clone(), turns.clone().acquire_owned().await.unwrap());
        opens.spawn(async move {
            let wrong = opened(&sample, &copied.path().join("domain.sqlite"), version).await;
            drop((turn, copied));
            (version, wrong)
        });
        if let Err(error) = builder.take(&rows, step).await {
            found.push((step.to, vec![format!("the store can't be made: {error}")]));
            break;
        }
    }
    found.extend(opens.join_all().await);
    let wrong = store_rows::said_once(found);
    assert!(
        wrong.is_empty(),
        "This build doesn't open every older store with its rows as they were. The rows are in \
         store-rows.sql; a step that rewrites or drops them on purpose says so there, under it.\n\n{}",
        wrong.join("\n")
    );
}

#[tokio::test]
async fn every_table_has_a_sample_row() {
    let rows = Rows::read();
    assert!(
        rows.newest()
            .is_none_or(|newest| newest <= CURRENT_STORE_SCHEMA_VERSION),
        "store-rows.sql has rows for a version past {CURRENT_STORE_SCHEMA_VERSION}"
    );
    let directory = tempfile::tempdir().unwrap();
    let mut builder = match newest(directory.path(), &rows, &steps::record().await).await {
        Ok(builder) => builder,
        Err(error) => panic!("The store can't be made with its sample rows: {error}"),
    };
    let tables = tables(&mut builder.connection).await;
    let empty = store_rows::empty(&tables);
    assert!(
        empty.is_empty(),
        "These tables have no sample row: {}. Add one to store-rows.sql, in the section of the \
         step that makes the table.",
        empty.join(", ")
    );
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
