//! A store's sample rows, `store-rows.sql` beside its crate (#2774): a row
//! in every table, written right after the step that makes the table. Each
//! store's test builds the store every older version held from its steps and
//! these rows, opens it with this build and reads every row back. Both
//! stores' tests include this file, so their rows have one form.

use std::collections::{BTreeMap, BTreeSet};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/store-rows.sql");
const SETS: &str = "-- sets ";
const DROPS: &str = "-- drops ";

/// What the step to one version adds to the sample: the SQL that writes rows
/// in the tables it made, and what it changes in rows from before it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Section {
    pub(crate) sql: String,
    /// `table.column` to the value, as SQLite quotes it, that every row from
    /// before the step holds there after it.
    pub(crate) sets: BTreeMap<String, String>,
    /// Each `table` or `table.column` the step takes away.
    pub(crate) drops: BTreeSet<String>,
}

/// `store-rows.sql`, by the version each section brings the store to.
#[derive(Default)]
pub(crate) struct Rows {
    sections: BTreeMap<u32, Section>,
}

impl Rows {
    pub(crate) fn read() -> Self {
        Self::parse(&std::fs::read_to_string(FILE).expect("store-rows.sql is beside the crate"))
    }

    fn parse(text: &str) -> Self {
        let mut sections = BTreeMap::new();
        let mut section: Option<(u32, Section)> = None;
        for line in text.lines() {
            if let Some(version) = header(line) {
                sections.extend(section.take());
                assert!(
                    !sections.contains_key(&version),
                    "store-rows.sql has two sections for version {version}"
                );
                section = Some((version, Section::default()));
                continue;
            }
            let Some((_, section)) = &mut section else {
                continue;
            };
            if let Some(change) = line.strip_prefix(SETS) {
                let (column, value) = change.split_once(" = ").unwrap_or_else(|| {
                    panic!("`{line}` names no value: `-- sets table.column = value`")
                });
                section.sets.insert(column.into(), value.into());
            } else if let Some(taken) = line.strip_prefix(DROPS) {
                section.drops.insert(taken.into());
            } else if !line.starts_with("--") {
                section.sql.push_str(line);
                section.sql.push('\n');
            }
        }
        sections.extend(section);
        Self { sections }
    }

    /// The SQL that writes the rows of the tables the step to `version` made.
    pub(crate) fn sql(&self, version: u32) -> Option<&str> {
        self.sections
            .get(&version)
            .map(|section| section.sql.as_str())
            .filter(|sql| !sql.trim().is_empty())
    }

    /// The newest version a section is for.
    pub(crate) fn newest(&self) -> Option<u32> {
        self.sections.keys().next_back().copied()
    }
}

/// The version a section header brings the store to: `-- version N` or
/// `-- step A -> B`.
fn header(line: &str) -> Option<u32> {
    if let Some(version) = line.strip_prefix("-- version ") {
        return Some(version.trim().parse().expect("a version number"));
    }
    let (from, to) = line.strip_prefix("-- step ")?.split_once(" -> ")?;
    let (from, to): (u32, u32) = (
        from.trim().parse().expect("a version number"),
        to.trim().parse().expect("a version number"),
    );
    assert_eq!(to, from + 1, "`{line}`: a step goes to the next version");
    Some(to)
}

/// A table as it reads: its columns, what each defaults to and its rows,
/// every value as SQLite quotes it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Table {
    pub(crate) columns: Vec<String>,
    pub(crate) defaults: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
}

pub(crate) type Tables = BTreeMap<String, Table>;

/// The SQL that reads a store's tables, each step on its own connection:
/// the names of its tables, then each one's columns with their defaults
/// (`?1` names the table). A generated column follows from the others.
pub(crate) const TABLE_NAMES: &str = "SELECT name FROM sqlite_schema WHERE type = 'table' \
     AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name";
pub(crate) const COLUMNS: &str =
    "SELECT name, dflt_value FROM pragma_table_xinfo(?1) WHERE hidden = 0 ORDER BY cid";

/// The SQL that reads a column's `default`, SQL from the store's own schema,
/// as the value it gives, quoted; or `None` when it has none.
pub(crate) fn default_value(default: Option<&str>) -> Option<String> {
    default.map(|default| format!("SELECT quote(({default}))"))
}

/// The SQL that reads the rows of `table`, every value quoted.
pub(crate) fn rows_of(table: &str, columns: &[String]) -> String {
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let values: Vec<String> = columns
        .iter()
        .map(|column| format!("quote({})", quoted(column)))
        .collect();
    format!("SELECT {} FROM {}", values.join(", "), quoted(table))
}

/// The tables that hold no row.
pub(crate) fn empty(tables: &Tables) -> Vec<&str> {
    tables
        .iter()
        .filter(|(_, table)| table.rows.is_empty())
        .map(|(name, _)| name.as_str())
        .collect()
}

/// How the rows a store at `version` held, `before`, read once this build
/// opened it, `after`, where that is not as they should: each value as it
/// was, a column added since at its default, and what a later step says it
/// sets or drops.
pub(crate) fn differences(
    rows: &Rows,
    version: u32,
    before: &Tables,
    after: &Tables,
) -> Vec<String> {
    let later = || {
        rows.sections
            .range(version + 1..)
            .map(|(_, section)| section)
    };
    let drops = |name: &str| later().any(|section| section.drops.contains(name));
    let set = |column: &str| {
        later()
            .filter_map(|section| section.sets.get(column))
            .next_back()
    };
    let mut differences = Vec::new();
    for (name, old) in before {
        if drops(name) {
            continue;
        }
        let Some(new) = after.get(name) else {
            differences.push(format!(
                "table {name} is gone, and no step says it drops it"
            ));
            continue;
        };
        for column in &old.columns {
            let qualified = format!("{name}.{column}");
            if !new.columns.contains(column) && !drops(&qualified) {
                differences.push(format!(
                    "column {qualified} is gone, and no step says it drops it"
                ));
            }
        }
        let mut held: Vec<&Vec<String>> = new.rows.iter().collect();
        for row in &old.rows {
            let expected: Vec<&str> = new
                .columns
                .iter()
                .zip(&new.defaults)
                .map(|(column, default)| {
                    if let Some(value) = set(&format!("{name}.{column}")) {
                        return value.as_str();
                    }
                    match old.columns.iter().position(|old| old == column) {
                        Some(at) => row[at].as_str(),
                        None => default.as_str(),
                    }
                })
                .collect();
            let same =
                |held: &&Vec<String>| held.iter().map(String::as_str).eq(expected.iter().copied());
            if let Some(at) = held.iter().position(same) {
                held.remove(at);
                continue;
            }
            differences.push(unread(name, &new.columns, &expected, &held));
        }
    }
    differences
}

/// A row that should read `expected` and doesn't: what each column that
/// differs holds in the row of the table most like it, first by its first
/// column, which is most often its key.
fn unread(table: &str, columns: &[String], expected: &[&str], held: &[&Vec<String>]) -> String {
    let alike = |row: &&&Vec<String>| {
        let equal = |(held, expected): (&String, &&str)| held.as_str() == *expected;
        let first = row.iter().zip(expected).take(1).all(equal);
        (
            first,
            row.iter().zip(expected).filter(|pair| equal(*pair)).count(),
        )
    };
    let Some(closest) = held.iter().max_by_key(alike) else {
        return format!("table {table} lost a row: {}", expected.join(", "));
    };
    let differing: Vec<String> = columns
        .iter()
        .zip(expected.iter().zip(closest.iter()))
        .filter(|(_, (expected, held))| **expected != held.as_str())
        .map(|(column, (expected, held))| format!("{column} should be {expected} and is {held}"))
        .collect();
    format!("table {table}: {}", differing.join("; "))
}

/// What was found wrong from each version, each difference said once with
/// the versions it was found from.
pub(crate) fn said_once(found: Vec<(u32, Vec<String>)>) -> Vec<String> {
    let mut found = found;
    found.sort_by_key(|(version, _)| *version);
    let mut said: Vec<(String, Vec<u32>)> = Vec::new();
    for (version, differences) in found {
        for difference in differences {
            match said.iter_mut().find(|(text, _)| *text == difference) {
                Some((_, versions)) => versions.push(version),
                None => said.push((difference, vec![version])),
            }
        }
    }
    said.iter()
        .map(|(difference, versions)| format!("From {}, {difference}.", spans(versions)))
        .collect()
}

/// `versions`, rising, as `version 3`, `versions 3 to 7` or a list of those.
fn spans(versions: &[u32]) -> String {
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for &version in versions {
        match spans.last_mut() {
            Some((_, last)) if *last + 1 == version => *last = version,
            _ => spans.push((version, version)),
        }
    }
    let text: Vec<String> = spans
        .iter()
        .map(|&(first, last)| match first == last {
            true => format!("{first}"),
            false => format!("{first} to {last}"),
        })
        .collect();
    let plural = if versions.len() > 1 { "s" } else { "" };
    format!("version{plural} {}", text.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(columns: &[&str], defaults: &[&str], rows: &[&[&str]]) -> Table {
        let texts = |values: &[&str]| values.iter().map(|value| value.to_string()).collect();
        Table {
            columns: texts(columns),
            defaults: texts(defaults),
            rows: rows.iter().map(|row| texts(row)).collect(),
        }
    }

    fn tables(entries: &[(&str, Table)]) -> Tables {
        entries
            .iter()
            .map(|(name, table)| (name.to_string(), table.clone()))
            .collect()
    }

    const ROWS: &str = "-- header\n\n-- version 1\nINSERT INTO runs (id) VALUES ('a');\n\n-- step 1 -> 2\n-- sets runs.state = 'moved'\n-- drops notes\n\n-- step 2 -> 3\n-- drops runs.kind\nINSERT INTO marks (id) VALUES (1);\n";

    #[test]
    fn a_difference_is_said_once_with_the_versions_it_came_from() {
        let found = vec![
            (3, vec!["late".to_string()]),
            (1, vec!["gone".to_string(), "late".to_string()]),
            (2, vec!["late".to_string()]),
            (7, vec!["late".to_string()]),
        ];
        assert_eq!(
            said_once(found),
            ["From version 1, gone.", "From versions 1 to 3, 7, late."],
        );
    }

    #[test]
    fn sections_hold_their_rows_and_what_their_step_changes() {
        let rows = Rows::parse(ROWS);
        assert_eq!(rows.sql(1), Some("INSERT INTO runs (id) VALUES ('a');\n\n"));
        assert_eq!(rows.sql(2), None);
        assert_eq!(rows.newest(), Some(3));
        assert_eq!(rows.sections[&2].sets["runs.state"], "'moved'");
        assert!(rows.sections[&2].drops.contains("notes"));
        assert!(rows.sections[&3].drops.contains("runs.kind"));
    }

    #[test]
    fn a_row_reads_back_as_it_was_with_what_later_steps_say() {
        let rows = Rows::parse(ROWS);
        let before = tables(&[
            (
                "runs",
                table(&["id", "kind"], &["NULL", "NULL"], &[&["'a'", "'x'"]]),
            ),
            ("notes", table(&["id"], &["NULL"], &[&["1"]])),
        ]);
        let after = tables(&[(
            "runs",
            table(
                &["id", "state", "size"],
                &["NULL", "NULL", "0"],
                &[&["'a'", "'moved'", "0"], &["'b'", "NULL", "0"]],
            ),
        )]);
        assert!(differences(&rows, 1, &before, &after).is_empty());
        // A store at version 2 has no notes, and no later step sets the state.
        let at_two = tables(&[("runs", before["runs"].clone())]);
        assert_eq!(
            differences(&rows, 2, &at_two, &after),
            ["table runs: state should be NULL and is 'moved'"],
        );
    }

    #[test]
    fn what_no_step_says_is_a_difference() {
        let rows = Rows::parse("-- version 1\n");
        let before = tables(&[
            (
                "runs",
                table(&["id", "kind"], &["NULL", "NULL"], &[&["'a'", "'x'"]]),
            ),
            ("notes", table(&["id"], &["NULL"], &[&["1"]])),
        ]);
        let after = tables(&[("runs", table(&["id"], &["NULL"], &[]))]);
        assert_eq!(
            differences(&rows, 1, &before, &after),
            [
                "table notes is gone, and no step says it drops it",
                "column runs.kind is gone, and no step says it drops it",
                "table runs lost a row: 'a'",
            ],
        );
        assert_eq!(empty(&after), ["runs"]);
    }
}
