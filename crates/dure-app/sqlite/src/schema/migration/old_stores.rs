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

use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
use sqlx::sqlite::{SqliteConnectOptions, SqliteSynchronous};
use sqlx::{AssertSqlSafe, Connection, Row, SqliteConnection};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::steps::{self, Check, Ran};
use crate::SqliteDomainStore;
use crate::schema::execute_statements;

#[path = "../../../tests/support/store_rows.rs"]
mod store_rows;
mod stored_json;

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

/// Each table of the store with its columns, their defaults and its rows:
/// the one reader of a store's tables for its tests.
pub(super) async fn tables(connection: &mut SqliteConnection) -> Tables {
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

/// What a store said when this build opened it: what is wrong with it, and
/// what each check for a column found, by the version its step starts from.
type Said = (Vec<String>, Vec<(u32, Check)>);

/// What the store at `path`, which the builder left at `version`, says when
/// this build opens it.
async fn opened(rows: &Rows, path: &Path, version: u32) -> Said {
    let mut before = tables_at(path).await;
    let (store, heard) = steps::listen(SqliteDomainStore::open(path)).await;
    let checks = heard
        .steps
        .into_iter()
        .flat_map(|step| step.checks.into_iter().map(move |check| (step.from, check)))
        .collect();
    let store = match store {
        Ok(store) => store,
        Err(error) => return (vec![format!("this build doesn't open it: {error}")], checks),
    };
    let mut connection = store.pool.acquire().await.unwrap();
    let mut after = tables(&mut connection).await;
    // The version is checked below.
    for tables in [&mut before, &mut after] {
        tables.remove("store_metadata");
    }
    let mut wrong = store_rows::differences(rows, version, &before, &after);
    wrong.extend(stored_json::STORED.unreadable(&after));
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
    (wrong, checks)
}

/// A store before a step that the step's check for a column finds otherwise.
struct Otherwise {
    /// How to name it: `with` or `without` the column.
    name: String,
    /// What makes it: SQL that takes away the column the check found, or
    /// adds the one it didn't as the step adds it.
    sql: String,
}

fn otherwise(step: &Ran, check: &Check) -> Result<Otherwise, String> {
    let column = format!("{}.{}", check.table, check.column);
    if check.present {
        return Ok(Otherwise {
            name: format!("without {column}"),
            sql: format!("ALTER TABLE {} DROP COLUMN {}", check.table, check.column),
        });
    }
    let name = format!("with {column}");
    let adds = step
        .statements
        .iter()
        .find(|statement| adds_column(statement, &check.table, &check.column))
        .ok_or_else(|| format!("the store {name} can't be made: the step adds no such column"))?;
    let sql = adds.to_string();
    Ok(Otherwise { name, sql })
}

/// Whether `statement` is `ALTER TABLE table ADD [COLUMN] column …`.
fn adds_column(statement: &str, table: &str, column: &str) -> bool {
    let words: Vec<String> = statement
        .split_whitespace()
        .map(|word| word.trim_matches('"').to_lowercase())
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (table, column) = (table.to_lowercase(), column.to_lowercase());
    match words.as_slice() {
        ["alter", "table", named, "add", "column", added, ..]
        | ["alter", "table", named, "add", added, ..] => *named == table && *added == column,
        _ => false,
    }
}

/// What `opened` says of the store at `path`, made first to be `otherwise`.
async fn opened_otherwise(rows: &Rows, path: &Path, version: u32, otherwise: Otherwise) -> Said {
    let Otherwise { name, sql } = otherwise;
    if let Err(error) = alter(path, &sql).await {
        return (
            vec![format!("the store {name} can't be made: {error}")],
            Vec::new(),
        );
    }
    let (wrong, checks) = opened(rows, path, version).await;
    let wrong = wrong
        .into_iter()
        .map(|wrong| format!("{wrong}, in the store {name}"));
    (wrong.collect(), checks)
}

/// Each check for a column that the stores opened heard one way only, by
/// the version its step starts from: a branch no store took.
fn untaken(heard: &BTreeSet<(u32, Check)>) -> Vec<(u32, Vec<String>)> {
    let one_way = |(from, check): &&(u32, Check)| {
        let other = Check {
            present: !check.present,
            ..check.clone()
        };
        !heard.contains(&(*from, other))
    };
    let said = |(from, check): &(u32, Check)| {
        let (missing, there) = match check.present {
            true => ("missing", "there"),
            false => ("there", "missing"),
        };
        let wrong = format!(
            "step {from} -> {} checks for {}.{} and never found it {missing}, only {there}",
            from + 1,
            check.table,
            check.column
        );
        (*from, vec![wrong])
    };
    heard.iter().filter(one_way).map(said).collect()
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

#[tokio::test]
async fn claim_issues_migrate_a_single_proven_claim_from_v124() {
    let directory = tempfile::tempdir().unwrap();
    let steps = steps::record().await;
    let end = steps.iter().position(|step| step.from == 124).unwrap();
    let builder = newest(directory.path(), &Rows::read(), &steps[..end])
        .await
        .unwrap();
    builder.connection.close().await.unwrap();
    let store = SqliteDomainStore::open(directory.path().join("built.sqlite"))
        .await
        .unwrap();
    let (claims, complete) = store.work_claims(None).await.unwrap();
    assert!(complete);
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].claim.issue.as_deref(), Some("2"));
    assert_eq!(
        claims[0].agent_id.as_ref().unwrap().as_str(),
        "agents.agent_id"
    );
}

#[tokio::test]
async fn pr_review_before_person_answers_keeps_the_pending_readers_message() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    for step in steps::record()
        .await
        .iter()
        .take_while(|step| step.to <= 123)
    {
        builder.take(&rows, step).await.unwrap();
    }
    assert_eq!(builder.version, 123);
    builder.connection.close().await.unwrap();
    let (store, heard) = steps::listen(SqliteDomainStore::open(
        directory.path().join("built.sqlite"),
    ))
    .await;
    let store = store.unwrap();
    assert!(
        heard
            .steps
            .iter()
            .any(|step| step.from == 123 && step.to == 124 && !step.rebuilds)
    );
    let pending = store.pending_reviews(10).await.unwrap();
    assert_eq!(pending.len(), 1);
    let old = &pending[0].question;
    assert_eq!(old.reader.as_str(), "agent-2");
    assert!(!old.by_person);
    assert_eq!(
        old.details.reason.as_deref(),
        Some("Please check the release build.")
    );
    let by: Option<String> =
        sqlx::query_scalar("SELECT answered_by FROM pull_request_review_messages WHERE id=1")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert_eq!(by, None);
}

#[tokio::test]
async fn schedule_progress_migration_preserves_v105_launch_states_and_starts_undecided() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    for step in steps::record()
        .await
        .iter()
        .take_while(|step| step.to <= 105)
    {
        builder.take(&rows, step).await.unwrap();
    }
    assert_eq!(builder.version, 105);
    builder.connection.close().await.unwrap();
    let (store, heard) = steps::listen(SqliteDomainStore::open(
        directory.path().join("built.sqlite"),
    ))
    .await;
    let store = store.unwrap();
    assert!(
        heard
            .steps
            .iter()
            .any(|step| step.from == 105 && step.to == 106 && !step.rebuilds)
    );
    assert!(
        heard
            .steps
            .iter()
            .any(|step| step.from == 126 && step.to == 127 && !step.rebuilds)
    );
    let marked: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM schedules WHERE removal_pause_revision IS NOT NULL",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(marked, 0);
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT state FROM schedule_occurrences JOIN schedules USING (schedule_id)
         WHERE progress_json IS NULL AND auto_pause_json IS NULL AND progress_since_revision IS NULL
         ORDER BY scheduled_for_ms",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap();
    assert_eq!(states, ["pending", "started", "failed"]);
    // Make the migrated rows visible to a live scheduler without issuing
    // a new revision that would itself reset the count.
    sqlx::query("UPDATE schedules SET deleted_at_ms = NULL, enabled = 1")
        .execute(&store.pool)
        .await
        .unwrap();
    let id = dure_app::ScheduleIdV1::new("schedules.schedule_id").unwrap();
    assert!(
        store
            .schedule_progress_window(&id, 1700001000000)
            .await
            .unwrap()
            .is_empty()
    );
    store.close().await;
}

#[tokio::test]
async fn active_turn_reads_a_store_migrated_from_v89() {
    let rows = Rows::read();
    let steps = steps::record().await;
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    for step in steps.iter().take_while(|step| step.to <= 89) {
        builder.take(&rows, step).await.unwrap();
    }
    assert_eq!(builder.version, 89);
    // The new sample is an ordinary lifecycle payload that v89 could write.
    sqlx::raw_sql(AssertSqlSafe(rows.sql(90).unwrap()))
        .execute(&mut builder.connection)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_timeline_rows \
         (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms) \
         VALUES ('agent_interaction_sessions.interaction_session_id', \
         'agent_timeline_rows.timeline_epoch', 3, 'invalid-payload', '{', 1699999980002)",
    )
    .execute(&mut builder.connection)
    .await
    .unwrap();
    builder.connection.close().await.unwrap();

    let (store, heard) = steps::listen(SqliteDomainStore::open(
        directory.path().join("built.sqlite"),
    ))
    .await;
    let store = store.unwrap();
    assert!(
        heard
            .steps
            .iter()
            .any(|step| step.from == 89 && step.to == 90)
    );
    let active = sqlx::query(crate::agent_timeline::ACTIVE_TURN_SQL)
        .bind("agent_interaction_sessions.interaction_session_id")
        .bind("agent_timeline_rows.timeline_epoch")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(active.get::<String, _>("turn_id"), "indexed-turn");
    assert_eq!(
        active.get::<String, _>("client_message_id"),
        "indexed-input"
    );
    store.close().await;
}

#[tokio::test]
async fn latest_turn_completed_reads_a_store_migrated_from_v89_without_taking_a_backup() {
    let rows = Rows::read();
    let steps = steps::record().await;
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path(), &rows).await.unwrap();
    for step in steps.iter().take_while(|step| step.to <= 89) {
        builder.take(&rows, step).await.unwrap();
    }
    assert_eq!(builder.version, 89);
    // Align the session's timeline_epoch with the timeline rows' epoch and
    // seed a completed turn followed by non-lifecycle rows before migrating.
    sqlx::query(
        "UPDATE agent_interaction_sessions \
         SET timeline_epoch = 'agent_timeline_rows.timeline_epoch' \
         WHERE interaction_session_id = 'agent_interaction_sessions.interaction_session_id'",
    )
    .execute(&mut builder.connection)
    .await
    .unwrap();
    for (seq, item_id, body) in [
        (
            2_i64,
            "completed-v89",
            r#"{"type":"lifecycle","state":"turn_completed","detail":null}"#,
        ),
        (
            3_i64,
            "trailing-message",
            r#"{"type":"message","role":"assistant","markdown":"after"}"#,
        ),
        (4_i64, "invalid-payload", "{"),
    ] {
        sqlx::query(
            "INSERT INTO agent_timeline_rows \
             (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms) \
             VALUES ('agent_interaction_sessions.interaction_session_id', \
             'agent_timeline_rows.timeline_epoch', ?1, ?2, ?3, 1699999980000 + ?1)",
        )
        .bind(seq)
        .bind(item_id)
        .bind(body)
        .execute(&mut builder.connection)
        .await
        .unwrap();
    }
    builder.connection.close().await.unwrap();

    let (store, heard) = steps::listen(SqliteDomainStore::open(
        directory.path().join("built.sqlite"),
    ))
    .await;
    let store = store.unwrap();
    assert!(
        heard
            .steps
            .iter()
            .any(|step| step.from == 89 && step.to == 90)
    );
    let backups: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".bak"))
        })
        .collect();
    assert!(
        backups.is_empty(),
        "additive upgrade from v89 must not create a backup: {backups:?}"
    );

    let completed = sqlx::query(crate::agent_timeline::LATEST_TURN_COMPLETED_SQL)
        .bind("agent_interaction_sessions.interaction_session_id")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(
        completed.get::<String, _>("timeline_epoch"),
        "agent_timeline_rows.timeline_epoch"
    );
    assert_eq!(completed.get::<i64, _>("sequence"), 2);
    store.close().await;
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
    let mut wrong = Vec::new();
    for step in &steps {
        let version = builder.version;
        // The store as built, and for each check the step makes for a
        // column, one the check finds otherwise.
        let mut stores = vec![None];
        for check in &step.checks {
            match otherwise(step, check) {
                Ok(other) => stores.push(Some(other)),
                Err(error) => wrong.push((version, vec![error])),
            }
        }
        for other in stores {
            // The copy, and the backup that opening it makes, go with this.
            let copied = tempfile::tempdir().unwrap();
            builder.copy(&copied.path().join("domain.sqlite")).await;
            let (sample, turn) = (rows.clone(), turns.clone().acquire_owned().await.unwrap());
            opens.spawn(async move {
                let path = copied.path().join("domain.sqlite");
                let said = match other {
                    None => opened(&sample, &path, version).await,
                    Some(other) => opened_otherwise(&sample, &path, version, other).await,
                };
                drop((turn, copied));
                (version, said)
            });
        }
        if let Err(error) = builder.take(&rows, step).await {
            wrong.push((step.to, vec![format!("the store can't be made: {error}")]));
            break;
        }
    }
    let mut heard = BTreeSet::new();
    let mut opened = 0;
    for (version, (said, checks)) in opens.join_all().await {
        wrong.push((version, said));
        heard.extend(checks);
        opened += 1;
    }
    // Each check for a column chose between two ways for its step to go.
    wrong.extend(untaken(&heard));
    store_rows::assert_none_wrong(wrong);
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

#[test]
fn a_step_adds_a_column_by_its_whole_name() {
    let adds = |statement| adds_column(statement, "runs", "state");
    assert!(adds("ALTER TABLE runs ADD COLUMN state TEXT"));
    assert!(adds(
        "alter table \"runs\"\n  add \"state\" TEXT NOT NULL DEFAULT 'new'"
    ));
    assert!(!adds("ALTER TABLE runs ADD COLUMN state_at INTEGER"));
    assert!(!adds("ALTER TABLE runs_old ADD COLUMN state TEXT"));
    assert!(!adds("CREATE TABLE runs (state TEXT)"));
}

#[test]
fn a_check_heard_one_way_only_is_a_branch_no_store_took() {
    let check = |column: &str, present| Check {
        table: "runs".into(),
        column: column.into(),
        present,
    };
    let heard = BTreeSet::from([
        (20, check("state", true)),
        (20, check("state", false)),
        (31, check("kind", false)),
    ]);
    assert_eq!(
        untaken(&heard),
        [(
            31,
            vec![
                "step 31 -> 32 checks for runs.kind and never found it there, only missing"
                    .to_string()
            ]
        )]
    );
}

#[tokio::test]
async fn every_column_stored_json_lists_is_one_the_store_has() {
    let directory = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(directory.path().join("domain.sqlite"))
        .await
        .unwrap();
    let mut connection = store.pool.acquire().await.unwrap();
    let tables = tables(&mut connection).await;
    drop(connection);
    store.close().await;
    let unlisted = stored_json::STORED.unlisted(&tables);
    assert_eq!(
        unlisted,
        [] as [&str; 0],
        "stored_json.rs lists columns the store doesn't have"
    );
}

#[tokio::test]
async fn main_v128_gains_notice_routes_and_keeps_the_schedule_pause() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let steps = steps::record().await;
    let main = newest(
        directory.path(),
        &rows,
        &steps[..steps.partition_point(|s| s.to <= 128)],
    )
    .await
    .unwrap();
    assert_eq!(main.version, 128);
    main.connection.close().await.unwrap();
    let store = SqliteDomainStore::open(directory.path().join("built.sqlite"))
        .await
        .unwrap();
    assert!(store.notice_parents().await.unwrap().is_empty());
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        store.work_levels(None).await.unwrap(),
        dure_app::WorkLevelsV1::empty()
    );
    assert!(store.waiting_child_results().await.unwrap().is_empty());
    let pause: i64 = sqlx::query_scalar(
        "SELECT removal_pause_revision FROM schedules WHERE schedule_id='paused-by-removal'",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(pause, 2);
    store.close().await;
}
