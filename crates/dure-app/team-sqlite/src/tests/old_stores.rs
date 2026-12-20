//! Every file an older version held opens with this build, each sample row
//! as it was (#2774). The file at each version is built from the steps,
//! `file::MIGRATIONS`, with the rows `store-rows.sql` writes after each. A
//! new file runs every step, so this is the file a new install made too.

use std::path::Path;

use dure_team::id::OrgId;
use rusqlite::{Connection, OptionalExtension};

use crate::file;

#[path = "../../../sqlite/tests/support/store_rows.rs"]
mod store_rows;
mod stored_json;

use store_rows::{Rows, Samples, Table, Tables};

const FILE: &str = "team.sqlite3";

/// The file as the steps made it, one version after another, with the
/// sample rows of every version it has reached.
struct Builder {
    connection: Connection,
    version: usize,
}

impl Builder {
    /// An empty file in `directory`, on the connection the store opens its
    /// files with, which has the functions the steps call.
    fn new(directory: &Path) -> Self {
        let path = directory.join(FILE);
        std::fs::File::create(&path).unwrap();
        Self {
            connection: file::connect(&path).unwrap(),
            version: 0,
        }
    }

    /// The file one step on, if the step does what its section says it
    /// does. As each build that shipped a step ran it, references are
    /// checked at its end.
    fn take(&mut self, rows: &Rows) -> Result<(), String> {
        let (from, to) = (self.version, self.version + 1);
        let failed = |error: String| format!("step {from} -> {to}: {error}");
        let ran = (|| {
            self.connection.pragma_update(None, "foreign_keys", false)?;
            let transaction = self.connection.transaction()?;
            transaction.execute_batch(file::MIGRATIONS[from])?;
            let check = "SELECT \"table\" FROM pragma_foreign_key_check";
            let broken = transaction.query_row(check, [], |row| row.get::<_, String>(0));
            let broken = broken.optional()?;
            transaction.commit()?;
            self.connection.pragma_update(None, "foreign_keys", true)?;
            Ok::<_, rusqlite::Error>(broken)
        })()
        .map_err(|error| failed(error.to_string()))?;
        if let Some(table) = ran {
            return Err(failed(format!("rows of {table} refer to nothing")));
        }
        let version = u32::try_from(to).unwrap();
        if rows.declares(version) {
            let undone = store_rows::undone(rows, version, &tables(&self.connection));
            if !undone.is_empty() {
                return Err(failed(undone.join("; ")));
            }
        }
        if let Some(sql) = rows.sql(version) {
            self.connection
                .execute_batch(sql)
                .map_err(|error| format!("the sample rows of version {to}: {error}"))?;
        }
        self.connection
            .pragma_update(None, "application_id", file::APPLICATION_ID)
            .and_then(|()| {
                self.connection
                    .pragma_update(None, "user_version", to as i64)
            })
            .map_err(|error| error.to_string())?;
        self.version = to;
        Ok(())
    }

    /// A copy of the file as it is, as `FILE` in `directory`.
    fn copy(&self, directory: &Path) {
        let path = directory.join(FILE);
        self.connection
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
    }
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

/// What is wrong with the file in `directory`, which the builder left at
/// `version`, once this build opened it.
fn opened(rows: &Rows, directory: &Path, version: usize) -> Vec<String> {
    let (before, organization) = {
        let connection = Connection::open(directory.join(FILE)).unwrap();
        let id: String = connection
            .query_row("SELECT id FROM organization WHERE one = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        (tables(&connection), OrgId::new(id).unwrap())
    };
    let connection = match file::open(directory, &organization) {
        Ok(connection) => connection,
        Err(error) => return vec![format!("this build doesn't open it: {error}")],
    };
    let after = tables(&connection);
    let mut wrong = store_rows::differences(rows, version as u32, &before, &after);
    wrong.extend(store_rows::unreadable(&after, stored_json::READS, &[]));
    let reached: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    if reached != file::MIGRATIONS.len() as i64 {
        wrong.push(format!("it opens at version {reached}"));
    }
    let check = "SELECT \"table\" FROM pragma_foreign_key_check";
    let broken = connection.query_row(check, [], |row| row.get::<_, String>(0));
    if let Some(table) = broken.optional().unwrap() {
        wrong.push(format!("rows of {table} refer to nothing"));
    }
    wrong
}

#[test]
fn every_older_file_opens_with_its_rows_as_they_were() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path());
    let mut found = Vec::new();
    while builder.version + 1 < file::MIGRATIONS.len() {
        if let Err(error) = builder.take(&rows) {
            found.push((
                builder.version as u32 + 1,
                vec![format!("the file can't be made: {error}")],
            ));
            break;
        }
        let copied = tempfile::tempdir().unwrap();
        builder.copy(copied.path());
        found.push((
            builder.version as u32,
            opened(&rows, copied.path(), builder.version),
        ));
    }
    let opened = found.len();
    store_rows::assert_none_wrong(found);
    assert_eq!(
        opened,
        file::MIGRATIONS.len() - 1,
        "a file at every older version opened"
    );
}

#[test]
fn every_table_and_column_has_a_sample() {
    let rows = Rows::read();
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path());
    let mut samples = Samples::default();
    while builder.version < file::MIGRATIONS.len() {
        if let Err(error) = builder.take(&rows) {
            panic!("The file can't be made with its sample rows: {error}");
        }
        samples.add(&tables(&builder.connection));
    }
    let newest = u32::try_from(file::MIGRATIONS.len()).unwrap();
    store_rows::assert_sampled(&rows, newest, &samples, &[]);
}

#[test]
fn every_column_stored_json_lists_is_one_the_file_has() {
    let directory = tempfile::tempdir().unwrap();
    let mut builder = Builder::new(directory.path());
    while builder.version < file::MIGRATIONS.len() {
        builder.take(&Rows::default()).unwrap();
    }
    let unlisted = store_rows::unlisted(&tables(&builder.connection), stored_json::READS, &[]);
    assert_eq!(
        unlisted,
        [] as [&str; 0],
        "stored_json.rs lists columns the file doesn't have"
    );
}
