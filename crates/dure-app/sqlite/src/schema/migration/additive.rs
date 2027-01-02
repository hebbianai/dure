//! Classifies whether a schema migration step can run in a single SQLite
//! transaction without taking a pre-migration whole-store copy.
//!
//! Classification is fail-closed: table rebuilds, minimum-version bumps,
//! multi-statement strings, lexical errors, and any statement outside the
//! additive DDL allowlist require a full backup before the step runs.

use super::SchemaChange;

pub(super) fn min_compatible_version(version: u32) -> u32 {
    if version >= 53 { 53 } else { 1 }
}

/// Returns `true` when the migration step must take a whole-store backup and
/// record a migration marker before executing.
///
/// Purely additive steps (adding tables, indexes, or columns—including
/// generated columns and columns with defaults—or moving only the schema
/// version without raising the minimum reader/writer floor) run inside a
/// single `BEGIN IMMEDIATE` transaction that SQLite rolls back atomically on
/// any error or crash, so they take no copy.
pub(super) fn step_needs_backup(
    from_version: u32,
    to_version: u32,
    change: &SchemaChange<'_>,
) -> bool {
    if change.rebuild_referenced_tables {
        return true;
    }
    if min_compatible_version(to_version) > min_compatible_version(from_version) {
        return true;
    }
    !change.statements.iter().all(|sql| is_additive_sql(sql))
}

#[derive(Debug, PartialEq, Eq)]
enum SqlToken {
    Word(String),
    Identifier,
    Literal,
    Semicolon,
    LParen,
    RParen,
    Dot,
    Other,
}

fn is_additive_sql(sql: &str) -> bool {
    let Some(mut tokens) = tokenize(sql) else {
        return false;
    };
    while matches!(tokens.last(), Some(SqlToken::Semicolon)) {
        tokens.pop();
    }
    if tokens.is_empty() || tokens.contains(&SqlToken::Semicolon) {
        return false;
    }
    if is_create_table(&tokens) {
        return true;
    }
    if is_create_index(&tokens) {
        return true;
    }
    is_alter_table_add_column(&tokens)
}

fn is_word(token: Option<&SqlToken>, expected: &str) -> bool {
    matches!(token, Some(SqlToken::Word(word)) if word == expected)
}

fn is_name_token(token: Option<&SqlToken>) -> bool {
    matches!(token, Some(SqlToken::Word(_) | SqlToken::Identifier))
}

fn consume_object_name(tokens: &[SqlToken], index: usize) -> Option<usize> {
    if !is_name_token(tokens.get(index)) {
        return None;
    }
    let next = index + 1;
    if matches!(tokens.get(next), Some(SqlToken::Dot)) {
        if is_name_token(tokens.get(next + 1)) {
            Some(next + 2)
        } else {
            None
        }
    } else {
        Some(next)
    }
}

fn skip_if_not_exists(tokens: &[SqlToken], index: usize) -> usize {
    if is_word(tokens.get(index), "if")
        && is_word(tokens.get(index + 1), "not")
        && is_word(tokens.get(index + 2), "exists")
    {
        index + 3
    } else {
        index
    }
}

/// Matches `CREATE TABLE [IF NOT EXISTS] <name> (...)` and rejects
/// `TEMP`/`TEMPORARY`/`VIRTUAL` tables as well as `CREATE TABLE ... AS SELECT`.
fn is_create_table(tokens: &[SqlToken]) -> bool {
    if !is_word(tokens.first(), "create") || !is_word(tokens.get(1), "table") {
        return false;
    }
    let after_guard = skip_if_not_exists(tokens, 2);
    let Some(after_name) = consume_object_name(tokens, after_guard) else {
        return false;
    };
    matches!(tokens.get(after_name), Some(SqlToken::LParen))
}

/// Matches `CREATE [UNIQUE] INDEX [IF NOT EXISTS] <name> ON <table> (...)`.
fn is_create_index(tokens: &[SqlToken]) -> bool {
    if !is_word(tokens.first(), "create") {
        return false;
    }
    let mut index = 1;
    if is_word(tokens.get(index), "unique") {
        index += 1;
    }
    if !is_word(tokens.get(index), "index") {
        return false;
    }
    index = skip_if_not_exists(tokens, index + 1);
    let Some(after_index_name) = consume_object_name(tokens, index) else {
        return false;
    };
    if !is_word(tokens.get(after_index_name), "on") {
        return false;
    }
    let Some(after_table_name) = consume_object_name(tokens, after_index_name + 1) else {
        return false;
    };
    matches!(tokens.get(after_table_name), Some(SqlToken::LParen))
}

/// Matches `ALTER TABLE <table> ADD [COLUMN] <column_name> ...`.
fn is_alter_table_add_column(tokens: &[SqlToken]) -> bool {
    if !is_word(tokens.first(), "alter") || !is_word(tokens.get(1), "table") {
        return false;
    }
    let Some(after_table) = consume_object_name(tokens, 2) else {
        return false;
    };
    if !is_word(tokens.get(after_table), "add") {
        return false;
    }
    let mut column_index = after_table + 1;
    if is_word(tokens.get(column_index), "column") {
        column_index += 1;
    }
    is_name_token(tokens.get(column_index))
}

fn tokenize(sql: &str) -> Option<Vec<SqlToken>> {
    let bytes = sql.as_bytes();
    let mut index = 0;
    let mut tokens = Vec::new();
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'-' && bytes.get(index + 1) == Some(&b'-') {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            let mut closed = false;
            while index + 1 < bytes.len() {
                if bytes[index] == b'*' && bytes[index + 1] == b'/' {
                    index += 2;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        if matches!(byte, b'\'' | b'"' | b'`') {
            let quote = byte;
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == quote {
                    if bytes.get(index + 1) == Some(&quote) {
                        index += 2;
                        continue;
                    }
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return None;
            }
            tokens.push(if quote == b'\'' {
                SqlToken::Literal
            } else {
                SqlToken::Identifier
            });
            continue;
        }
        if byte == b'[' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b']' {
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return None;
            }
            tokens.push(SqlToken::Identifier);
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'_' | b'$'))
            {
                index += 1;
            }
            tokens.push(SqlToken::Word(sql[start..index].to_ascii_lowercase()));
            continue;
        }
        tokens.push(match byte {
            b';' => SqlToken::Semicolon,
            b'(' => SqlToken::LParen,
            b')' => SqlToken::RParen,
            b'.' => SqlToken::Dot,
            _ => SqlToken::Other,
        });
        index += 1;
    }
    Some(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::migration::steps;

    fn change<'a>(statements: &'a [&'static str]) -> SchemaChange<'a> {
        SchemaChange {
            statements,
            rebuild_referenced_tables: false,
        }
    }

    #[test]
    fn additive_statements_require_no_backup() {
        for sql in [
            "CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY)",
            "CREATE TABLE main.items (id TEXT PRIMARY KEY);",
            "/* comment */ CREATE INDEX IF NOT EXISTS items_idx ON items (id) WHERE id <> ''",
            "-- line comment\nCREATE UNIQUE INDEX items_uniq ON items (id)",
            "ALTER TABLE agents ADD COLUMN given_name TEXT",
            "ALTER TABLE agents ADD pinned INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE agents ADD COLUMN named_by TEXT CHECK (named_by IN ('person', 'agent'))",
            crate::agent_timeline::ADD_BODY_TYPE,
            crate::agent_timeline::ADD_LIFECYCLE_STATE,
            crate::agent_timeline::CREATE_LIFECYCLE_INDEX,
            crate::agent_timeline::CREATE_LIFECYCLE_SEQUENCE_INDEX,
            "ALTER TABLE \"agents\" ADD COLUMN [extra_col] TEXT DEFAULT 'a;b'",
        ] {
            assert!(
                !step_needs_backup(89, 90, &change(&[sql])),
                "expected additive statement to need no backup: {sql}"
            );
        }
        assert!(
            !step_needs_backup(85, 86, &change(&[])),
            "version-only step without compatibility bump needs no backup"
        );
    }

    #[test]
    fn rewriting_dropping_unknown_and_multi_statement_steps_require_backup() {
        for sql in [
            "INSERT INTO items (id) VALUES ('a')",
            "INSERT OR IGNORE INTO browser_profiles (profile_id) VALUES ('default')",
            "REPLACE INTO items (id) VALUES ('a')",
            "UPDATE agents SET display_name = 'x'",
            "DELETE FROM schedule_occurrences WHERE state = 'failed'",
            "DROP TABLE old_table",
            "DROP INDEX IF EXISTS old_idx",
            "ALTER TABLE agents DROP COLUMN old_col",
            "ALTER TABLE agents RENAME TO agents_v1",
            "ALTER TABLE agents RENAME COLUMN old_col TO new_col",
            "CREATE TABLE copy AS SELECT * FROM agents",
            "CREATE TEMP TABLE scratch (id TEXT)",
            "CREATE TEMPORARY TABLE scratch (id TEXT)",
            "CREATE VIRTUAL TABLE docs USING fts5(body)",
            "CREATE TRIGGER t AFTER INSERT ON items BEGIN SELECT 1; END",
            "CREATE VIEW v AS SELECT 1",
            "PRAGMA foreign_keys = OFF",
            "CREATE TABLE a (id TEXT); DELETE FROM agents",
            "ALTER TABLE agents ADD COLUMN",
            "CREATE TABLE a (id TEXT) /* unterminated",
            "ALTER TABLE agents ADD COLUMN x TEXT DEFAULT 'unterminated",
            "-- comment only",
            "",
        ] {
            assert!(
                step_needs_backup(89, 90, &change(&[sql])),
                "expected non-additive statement to require backup: {sql}"
            );
        }
        assert!(step_needs_backup(
            40,
            41,
            &SchemaChange {
                statements: &["CREATE TABLE IF NOT EXISTS safe (id TEXT PRIMARY KEY)"],
                rebuild_referenced_tables: true,
            }
        ));
        assert!(
            step_needs_backup(52, 53, &change(&[])),
            "raising min_reader_version / min_writer_version keeps a backup"
        );
    }

    #[tokio::test]
    async fn recorded_store_steps_classify_as_expected() {
        let recorded = steps::record().await;
        let backup_steps: Vec<(u32, u32)> = recorded
            .iter()
            .filter(|step| {
                step_needs_backup(
                    step.from,
                    step.to,
                    &SchemaChange {
                        statements: &step.statements,
                        rebuild_referenced_tables: step.rebuilds,
                    },
                )
            })
            .map(|step| (step.from, step.to))
            .collect();

        for expected_backup in [
            (3, 4),
            (6, 7),
            (20, 21),
            (24, 25),
            (40, 41),
            (42, 43),
            (45, 46),
            (52, 53),
            (58, 59),
        ] {
            assert!(
                backup_steps.contains(&expected_backup),
                "step {expected_backup:?} mutates existing rows/schema and must take a backup"
            );
        }
        for expected_additive in [
            (1, 2),
            (2, 3),
            (46, 47),
            (61, 62),
            (86, 87),
            (87, 88),
            (88, 89),
            (89, 90),
            (90, 91),
            (91, 92),
            (92, 93),
            (93, 94),
            (94, 95),
            (95, 96),
            (96, 97),
            (97, 98),
            (98, 99),
            (99, 100),
            (100, 101),
            (101, 102),
            (102, 103),
            (103, 104),
            (104, 105),
            (105, 106),
            (106, 107),
            (107, 108),
            (108, 109),
            (109, 110),
            (110, 111),
            (111, 112),
            (112, 113),
            (113, 114),
            (114, 115),
            (115, 116),
            (116, 117),
            (117, 118),
            (118, 119),
            (119, 120),
            (120, 121),
            (121, 122),
            (122, 123),
            (123, 124),
            (124, 125),
            (125, 126),
            (126, 127),
            (127, 128),
            (128, 129),
            (129, 130),
            (130, 131),
            (131, 132),
            (132, 133),
            (133, 134),
            (134, 135),
            (135, 136),
            (136, 137),
        ] {
            assert!(
                !backup_steps.contains(&expected_additive),
                "step {expected_additive:?} is purely additive and should take no backup"
            );
        }
    }
}
