//! Every file an older version held opens with this build, each sample row
//! as it was (#2774). The file at each version is built from the steps,
//! `file::MIGRATIONS`, with the rows `store-rows.sql` writes after each.

use std::path::Path;

use dure_team::id::OrgId;
use rusqlite::Connection;

use crate::file;

#[path = "../../../sqlite/tests/support/store_rows.rs"]
mod store_rows;

use store_rows::{Rows, Table, Tables};

const FILE: &str = "team.sqlite3";

/// Makes the file `version` held in `directory`, as the steps made it, with
/// the sample rows of every version up to it.
fn build(directory: &Path, rows: &Rows, version: usize) -> Result<(), String> {
    let path = directory.join(FILE);
    std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let text = |error: crate::error::StoreError| error.to_string();
    let mut connection = file::connect(&path).map_err(text)?;
    for (from, step) in (0..).zip(&file::MIGRATIONS[..version]) {
        let to = from + 1;
        // As the migration runs them: references are checked at the end.
        let ran = (|| {
            connection.pragma_update(None, "foreign_keys", false)?;
            let transaction = connection.transaction()?;
            transaction.execute_batch(step)?;
            let broken: Option<String> = transaction
                .query_row(
                    "SELECT \"table\" FROM pragma_foreign_key_check",
                    [],
                    |row| row.get(0),
                )
                .ok();
            transaction.commit()?;
            connection.pragma_update(None, "foreign_keys", true)?;
            Ok::<_, rusqlite::Error>(broken)
        })();
        match ran {
            Ok(None) => {}
            Ok(Some(table)) => {
                return Err(format!(
                    "step {from} -> {to}: rows of {table} refer to nothing"
                ));
            }
            Err(error) => return Err(format!("step {from} -> {to}: {error}")),
        }
        if let Some(sql) = rows.sql(to) {
            connection
                .execute_batch(sql)
                .map_err(|error| format!("the sample rows of version {to}: {error}"))?;
        }
    }
    let stamped = connection
        .pragma_update(None, "application_id", file::APPLICATION_ID)
        .and_then(|()| connection.pragma_update(None, "user_version", version as i64));
    stamped.map_err(|error| error.to_string())
}

/// Each table of the file with its columns, their defaults and its rows.
fn tables(connection: &Connection) -> Tables {
    let mut names = connection.prepare(store_rows::TABLE_NAMES).unwrap();
    let names: Vec<String> = names
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut tables = Tables::new();
    for name in names {
        let mut columns = connection.prepare(store_rows::COLUMNS).unwrap();
        let columns: Vec<(String, Option<String>)> = columns
            .query_map([&name], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut table = Table::default();
        for (column, default) in columns {
            let value = match store_rows::default_value(default.as_deref()) {
                Some(sql) => connection.query_row(&sql, [], |row| row.get(0)).unwrap(),
                None => "NULL".to_string(),
            };
            table.defaults.push(value);
            table.columns.push(column);
        }
        let mut rows = connection
            .prepare(&store_rows::rows_of(&name, &table.columns))
            .unwrap();
        table.rows = rows
            .query_map([], |row| {
                (0..table.columns.len()).map(|at| row.get(at)).collect()
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        tables.insert(name, table);
    }
    tables
}

/// What is wrong with the file at `version` once this build opened it.
fn opened(rows: &Rows, version: usize) -> Vec<String> {
    let directory = tempfile::tempdir().unwrap();
    if let Err(error) = build(directory.path(), rows, version) {
        return vec![format!("the file can't be made: {error}")];
    }
    let (before, organization) = {
        let connection = Connection::open(directory.path().join(FILE)).unwrap();
        let id: String = connection
            .query_row("SELECT id FROM organization WHERE one = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        (tables(&connection), OrgId::new(id).unwrap())
    };
    let connection = match file::open(directory.path(), &organization) {
        Ok(connection) => connection,
        Err(error) => return vec![format!("this build doesn't open it: {error}")],
    };
    let after = tables(&connection);
    let mut wrong = store_rows::differences(rows, version as u32, &before, &after);
    let reached: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    if reached != file::MIGRATIONS.len() as i64 {
        wrong.push(format!("it opens at version {reached}"));
    }
    let broken: Option<String> = connection
        .query_row(
            "SELECT \"table\" FROM pragma_foreign_key_check",
            [],
            |row| row.get(0),
        )
        .ok();
    if let Some(table) = broken {
        wrong.push(format!("rows of {table} refer to nothing"));
    }
    wrong
}

#[test]
fn every_older_file_opens_with_its_rows_as_they_were() {
    let rows = Rows::read();
    let found = (1..file::MIGRATIONS.len())
        .map(|version| (version as u32, opened(&rows, version)))
        .collect();
    let wrong = store_rows::said_once(found);
    assert!(
        wrong.is_empty(),
        "This build doesn't open every older file with its rows as they were. The rows are in \
         store-rows.sql; a step that rewrites or drops them on purpose says so there, under it.\n\n{}",
        wrong.join("\n")
    );
}

#[test]
fn every_table_has_a_sample_row() {
    let rows = Rows::read();
    let newest = file::MIGRATIONS.len();
    assert!(
        rows.newest().is_none_or(|last| last as usize <= newest),
        "store-rows.sql has rows for a version past {newest}"
    );
    let directory = tempfile::tempdir().unwrap();
    if let Err(error) = build(directory.path(), &rows, newest) {
        panic!("The file can't be made with its sample rows: {error}");
    }
    let tables = tables(&Connection::open(directory.path().join(FILE)).unwrap());
    let empty = store_rows::empty(&tables);
    assert!(
        empty.is_empty(),
        "These tables have no sample row: {}. Add one to store-rows.sql, in the section of the \
         step that makes the table.",
        empty.join(", ")
    );
}
