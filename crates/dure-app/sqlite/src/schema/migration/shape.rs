//! A new store and a store that every step brought up from version 1 are
//! the same (#2774): the same versions, the same SQL for every table, index,
//! view and trigger, and the same rows. A new store is made by
//! `CURRENT_SCHEMA_STATEMENTS`, an old one by the steps, and nothing else
//! keeps the two alike. The order of a table's columns counts too: the two
//! have it the same.

use std::collections::BTreeMap;
use std::path::Path;

use sqlx::{AssertSqlSafe, Row};

use super::super::read_pool_metadata;
use crate::SqliteDomainStore;

/// What a store is: its versions, each table, index, view and trigger by
/// kind and name with the tokens of the SQL that makes it, and the rows of
/// each table, sorted.
struct Shape {
    versions: String,
    objects: BTreeMap<(String, String), Vec<String>>,
    rows: BTreeMap<String, Vec<String>>,
}

async fn shape(path: &Path) -> Shape {
    let store = SqliteDomainStore::open(path).await.unwrap();
    let info = read_pool_metadata(&store.pool).await.unwrap().schema_info;
    // SQLite's own tables and indexes follow from the SQL of the others.
    let rows = sqlx::query(
        "SELECT type, name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let mut held = BTreeMap::new();
    for row in &rows {
        let (kind, table): (String, String) = (row.get("type"), row.get("name"));
        if kind == "table" {
            held.insert(table.clone(), table_rows(&store.pool, &table).await);
        }
    }
    store.close().await;
    Shape {
        versions: format!(
            "version {}, oldest reader {}, oldest writer {}",
            info.schema_version, info.min_reader_version, info.min_writer_version
        ),
        objects: rows
            .iter()
            .map(|row| {
                let sql: Option<String> = row.get("sql");
                (
                    (row.get("type"), row.get("name")),
                    tokens(sql.as_deref().unwrap_or_default()),
                )
            })
            .collect(),
        rows: held,
    }
}

/// Each row of `table` as one line of its values, as SQLite quotes them.
async fn table_rows(pool: &sqlx::SqlitePool, table: &str) -> Vec<String> {
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_xinfo(?1) WHERE hidden = 0")
            .bind(table)
            .fetch_all(pool)
            .await
            .unwrap();
    let values: Vec<String> = columns
        .iter()
        .map(|column| format!("quote({})", quoted(column)))
        .collect();
    // The names come from the store's own schema, each quoted as a name.
    let mut rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {} FROM {}",
        values.join(" || ', ' || "),
        quoted(table)
    )))
    .fetch_all(pool)
    .await
    .unwrap();
    rows.sort();
    rows
}

/// The SQL as SQLite reads it, one token after another. What changes
/// nothing is left out: spacing, comments, the case of a bare word and the
/// quotes around a name. A step that renames a table leaves its name quoted.
/// A bare word after `DEFAULT` is a value, so it keeps its case, and so does
/// a quoted name, which SQLite may read as a string.
fn tokens(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&first) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        let end = match (first, next) {
            (space, _) if space.is_whitespace() => {
                at += 1;
                continue;
            }
            ('-', Some('-')) => {
                at = until(&chars, at + 2, "\n");
                continue;
            }
            ('/', Some('*')) => {
                at = until(&chars, at + 2, "*/");
                continue;
            }
            ('\'', _) => {
                let end = (closing(&chars, at, '\'') + 1).min(chars.len());
                tokens.push(chars[at..end].iter().collect());
                end
            }
            ('"' | '`' | '[', _) => {
                let close = if first == '[' { ']' } else { first };
                let closed_at = closing(&chars, at, close);
                let name: String = chars[at + 1..closed_at].iter().collect();
                let doubled = format!("{close}{close}");
                tokens.push(name.replace(&doubled, &close.to_string()));
                (closed_at + 1).min(chars.len())
            }
            (letter, _) if is_word(letter) => {
                let end = (at..chars.len())
                    .find(|&index| !is_word(chars[index]))
                    .unwrap_or(chars.len());
                let word: String = chars[at..end].iter().collect();
                let value = tokens.last().is_some_and(|last| last == "default");
                tokens.push(if value {
                    word
                } else {
                    word.to_ascii_lowercase()
                });
                end
            }
            (sign, _) => {
                tokens.push(sign.to_string());
                at + 1
            }
        };
        at = end;
    }
    tokens
}

fn is_word(letter: char) -> bool {
    letter.is_alphanumeric() || letter == '_' || letter == '$'
}

/// Where the text from `start` past the first `close` goes on, or its end.
fn until(chars: &[char], start: usize, close: &str) -> usize {
    let close: Vec<char> = close.chars().collect();
    (start..chars.len())
        .find(|&index| chars[index..].starts_with(&close))
        .map_or(chars.len(), |index| index + close.len())
}

/// Where the quote that a token opened at `open` closes, or the end. A
/// quote written twice inside it is part of it.
fn closing(chars: &[char], open: usize, close: char) -> usize {
    let mut index = open + 1;
    while index < chars.len() {
        if chars[index] == close {
            if close != ']' && chars.get(index + 1) == Some(&close) {
                index += 2;
                continue;
            }
            return index;
        }
        index += 1;
    }
    chars.len()
}

/// How the new store differs from the migrated one, one paragraph for each
/// version, object or table's rows that does.
fn differences(new: &Shape, migrated: &Shape) -> Vec<String> {
    let mut differences = Vec::new();
    if new.versions != migrated.versions {
        differences.push(format!(
            "A new store is at {}.\nA migrated store is at {}.",
            new.versions, migrated.versions
        ));
    }
    let mut keys: Vec<_> = new.objects.keys().chain(migrated.objects.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let (kind, name) = key;
        match (new.objects.get(key), migrated.objects.get(key)) {
            (Some(_), None) => differences.push(format!("Only a new store has {kind} {name}.")),
            (None, Some(_)) => {
                differences.push(format!("Only a migrated store has {kind} {name}."))
            }
            (Some(made), Some(stepped)) if made != stepped => {
                let at = made
                    .iter()
                    .zip(stepped)
                    .position(|(made, stepped)| made != stepped)
                    .unwrap_or(made.len().min(stepped.len()));
                let from = at.saturating_sub(8);
                let around = |tokens: &[String]| {
                    let to = tokens.len().min(at + 12);
                    let before = if from > 0 { "… " } else { "" };
                    let after = if to < tokens.len() { " …" } else { "" };
                    format!("{before}{}{after}", tokens[from..to].join(" "))
                };
                differences.push(format!(
                    "{kind} {name} differs after {at} equal tokens:\n  new store:      {}\n  migrated store: {}",
                    around(made),
                    around(stepped)
                ));
            }
            _ => {}
        }
    }
    for (table, made) in &new.rows {
        let Some(stepped) = migrated.rows.get(table) else {
            continue;
        };
        if made != stepped {
            differences.push(format!(
                "table {table} holds other rows:\n  new store:      {}\n  migrated store: {}",
                rows_text(made),
                rows_text(stepped)
            ));
        }
    }
    differences
}

fn rows_text(rows: &[String]) -> String {
    if rows.is_empty() {
        "no rows".into()
    } else {
        rows.join("\n                  ")
    }
}

#[tokio::test]
async fn a_new_store_is_what_every_step_makes_of_the_oldest() {
    let directory = tempfile::tempdir().unwrap();
    let new = directory.path().join("new.sqlite");
    let migrated = directory.path().join("migrated.sqlite");
    crate::tests::create_v1_fixture(&migrated, false).await;
    let differences = differences(&shape(&new).await, &shape(&migrated).await);
    assert!(
        differences.is_empty(),
        "A new store and a store migrated from version 1 differ. Make CURRENT_SCHEMA_STATEMENTS \
         make what the steps leave. A step on main never changes, so a change to a store is a \
         new step and the same change in CURRENT_SCHEMA_STATEMENTS.\n\n{}",
        differences.join("\n\n")
    );
}

#[test]
fn tokens_leave_out_what_changes_nothing() {
    assert_eq!(
        tokens("CREATE TABLE \"runs\" (\n  id TEXT -- the run\n, /* old */ Kind text)"),
        tokens("create table runs ( ID text, kind TEXT )"),
    );
    assert_eq!(tokens("`a``b` [c d]"), ["a`b", "c d"]);
    assert_eq!(
        tokens("Kind TEXT DEFAULT Pending"),
        ["kind", "text", "default", "Pending"]
    );
}

#[test]
fn tokens_keep_what_changes_a_table() {
    assert_ne!(
        tokens("CHECK (state = 'Done')"),
        tokens("CHECK (state = 'done')")
    );
    assert_ne!(tokens("(a TEXT, b TEXT)"), tokens("(b TEXT, a TEXT)"));
    assert_eq!(tokens("x = 'it''s'"), ["x", "=", "'it''s'"]);
    assert_ne!(tokens("DEFAULT Pending"), tokens("DEFAULT pending"));
    assert_ne!(tokens("state = \"Done\""), tokens("state = \"done\""));
}

#[test]
fn differences_name_each_object_and_where_it_differs() {
    let shape = |versions: &str, objects: &[(&str, &str, &str)]| Shape {
        versions: versions.into(),
        objects: objects
            .iter()
            .map(|(kind, name, sql)| ((kind.to_string(), name.to_string()), tokens(sql)))
            .collect(),
        rows: BTreeMap::new(),
    };
    let new = shape(
        "version 2",
        &[
            ("table", "runs", "CREATE TABLE runs (id TEXT, kind TEXT)"),
            (
                "index",
                "runs_kind",
                "CREATE INDEX runs_kind ON runs (kind)",
            ),
        ],
    );
    let migrated = shape(
        "version 2",
        &[
            ("table", "runs", "CREATE TABLE \"runs\" (id TEXT)"),
            ("table", "notes", "CREATE TABLE notes (id TEXT)"),
        ],
    );
    assert_eq!(
        differences(&new, &migrated),
        [
            "Only a new store has index runs_kind.",
            "Only a migrated store has table notes.",
            "table runs differs after 6 equal tokens:\n  new store:      create table runs ( id text , kind text )\n  migrated store: create table runs ( id text )",
        ]
    );
    assert!(differences(&new, &new).is_empty());
    assert_eq!(
        differences(&shape("version 3", &[]), &shape("version 2", &[])),
        ["A new store is at version 3.\nA migrated store is at version 2."]
    );
    let mut seeded = shape("version 2", &[]);
    seeded
        .rows
        .insert("profiles".into(), vec!["'default', 'active'".into()]);
    let mut empty = shape("version 2", &[]);
    empty.rows.insert("profiles".into(), Vec::new());
    assert_eq!(
        differences(&seeded, &empty),
        [
            "table profiles holds other rows:\n  new store:      'default', 'active'\n  migrated store: no rows"
        ]
    );
}
