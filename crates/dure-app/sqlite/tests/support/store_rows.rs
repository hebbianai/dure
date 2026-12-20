//! A store's sample rows, `store-rows.sql` beside its crate (#2774): under
//! each step of the store's `store-steps.sql`, the rows written right after
//! it, so that every table holds a row and every column a value other than
//! its default. A step that rewrites rows from before it says what they hold
//! after it, and one that takes a table or a column away says so. Each
//! store's test builds the store every older version held from its steps and
//! these rows, opens it with this build and reads every row back. Both
//! stores' tests include this file, so their rows have one form.

use std::collections::{BTreeMap, BTreeSet};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/store-rows.sql");
const SETS: &str = "-- sets ";
const DROPS: &str = "-- drops ";

/// What a step writes into one column of the rows from before it:
/// `-- sets table.column = value`, or only into the rows a condition held
/// for before it, `where table.column = value`. A condition on another
/// table names the columns its rows join on,
/// `where other.column = value and other.key = table.key`.
#[derive(Debug, PartialEq)]
pub(crate) struct Set {
    pub(crate) column: String,
    /// As SQLite quotes it.
    pub(crate) value: String,
    pub(crate) when: Option<When>,
}

/// The rows a set writes into: those where `column`, of this table or of
/// another one's row that `join` pairs with them, held `value`.
#[derive(Debug, PartialEq)]
pub(crate) struct When {
    pub(crate) column: String,
    pub(crate) value: String,
    /// The other table's `table.key` and this one's, equal in rows it pairs.
    pub(crate) join: Option<(String, String)>,
}

/// What the step to one version adds to the sample: the SQL that writes rows
/// after it, and what it changes in rows from before it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Section {
    pub(crate) sql: String,
    pub(crate) sets: Vec<Set>,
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
                assert!(
                    line.trim().is_empty() || line.starts_with("--"),
                    "`{line}` comes before the first section of store-rows.sql"
                );
                continue;
            };
            if let Some(change) = line.strip_prefix(SETS) {
                section.sets.push(set(line, change));
            } else if let Some(taken) = line.strip_prefix(DROPS) {
                section.drops.insert(taken.trim().into());
            } else if !line.starts_with("--") {
                section.sql.push_str(line);
                section.sql.push('\n');
            }
        }
        sections.extend(section);
        Self { sections }
    }

    /// The SQL that writes the rows of `version`.
    pub(crate) fn sql(&self, version: u32) -> Option<&str> {
        self.sections
            .get(&version)
            .map(|section| section.sql.as_str())
            .filter(|sql| !sql.trim().is_empty())
    }

    /// Whether the step to `version` says what it does to older rows.
    pub(crate) fn declares(&self, version: u32) -> bool {
        self.sections
            .get(&version)
            .is_some_and(|section| !section.sets.is_empty() || !section.drops.is_empty())
    }

    /// The newest version a section is for.
    pub(crate) fn newest(&self) -> Option<u32> {
        self.sections.keys().next_back().copied()
    }
}

/// The version a section header brings the store to: the whole line is
/// `-- version N` or `-- step A -> B`. Any other comment is one.
fn header(line: &str) -> Option<u32> {
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| text.parse::<u32>().expect("a version number"))
    };
    if let Some(version) = line.strip_prefix("-- version ") {
        return number(version);
    }
    let (from, to) = line.strip_prefix("-- step ")?.split_once(" -> ")?;
    let (from, to) = (number(from)?, number(to)?);
    assert_eq!(to, from + 1, "`{line}`: a step goes to the next version");
    Some(to)
}

/// `table.column = value`, maybe with `where table.column = value`, and for
/// a condition on another table `and other.key = table.key`.
fn set(line: &str, change: &str) -> Set {
    let pair = |text: &str| {
        let (column, value) = text.split_once(" = ").unwrap_or_else(|| {
            panic!(
                "`{line}`: `-- sets table.column = value [where table.column = value \
                 [and other.key = table.key]]`"
            )
        });
        (column.trim().to_string(), value.trim().to_string())
    };
    let table = |name: &str| name.split_once('.').map(|(table, _)| table.to_string());
    let (change, when) = match change.split_once(" where ") {
        Some((change, when)) => (change, Some(when)),
        None => (change, None),
    };
    let (column, value) = pair(change);
    let when = when.map(|when| {
        let (when, join) = match when.rsplit_once(" and ") {
            Some((when, join)) => (when, Some(pair(join))),
            None => (when, None),
        };
        let (when, value) = pair(when);
        let other = table(&when) != table(&column);
        let joins = join
            .as_ref()
            .is_some_and(|(key, by)| table(key) == table(&when) && table(by) == table(&column));
        assert!(
            other == joins,
            "`{line}`: a condition on another table, and only one, names the columns its rows \
             join on: `where other.column = value and other.key = table.key`"
        );
        When {
            column: when,
            value,
            join,
        }
    });
    Set {
        column,
        value,
        when,
    }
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

/// The text a value as SQLite quotes it holds, or `None` for one that isn't
/// text (`NULL`, a number, a blob).
pub(crate) fn text(quoted: &str) -> Option<String> {
    let inner = quoted.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("''", "'"))
}

/// Reads a column's text as the type this build reads it with, or says why
/// it can't.
pub(crate) type Read = fn(&str) -> Result<(), String>;

/// Reads JSON text as `T`.
pub(crate) fn read<T: serde::de::DeserializeOwned>(text: &str) -> Result<(), String> {
    serde_json::from_str::<T>(text)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Reads a name, a value that is one of a few kept as its bare text, as `T`.
pub(crate) fn read_name<T: serde::de::DeserializeOwned>(text: &str) -> Result<(), String> {
    serde_json::from_value::<T>(serde_json::Value::String(text.into()))
        .map(drop)
        .map_err(|error| error.to_string())
}

/// How this build reads a store's columns that hold JSON or names.
pub(crate) struct StoredReads {
    /// Each such column, `table.column`, with what reads it.
    pub(crate) reads: &'static [(&'static str, Read)],
    /// JSON columns this build reads no type from.
    pub(crate) kept: &'static [&'static str],
    /// How the store ends the name of a column holding JSON, if it does.
    pub(crate) ending: Option<&'static str>,
}

impl StoredReads {
    /// What a store holds that this build can't read: each value of a
    /// listed column that its read refuses, and each column that isn't
    /// listed but holds JSON: one named with `ending`, or one holding a JSON
    /// object or array in some row.
    pub(crate) fn unreadable(&self, tables: &Tables) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, table) in tables {
            for (at, column) in table.columns.iter().enumerate() {
                let qualified = format!("{name}.{column}");
                let values: Vec<String> =
                    table.rows.iter().filter_map(|row| text(&row[at])).collect();
                if let Some((_, read)) = self.reads.iter().find(|(listed, _)| *listed == qualified)
                {
                    wrong.extend(values.iter().filter_map(|value| {
                        let error = read(value).err()?;
                        Some(format!(
                            "{qualified} holds what this build can't read: {error}"
                        ))
                    }));
                    continue;
                }
                let named = self.ending.is_some_and(|ending| column.ends_with(ending));
                let json = values.iter().any(|value| is_object_or_array(value));
                if !self.kept.contains(&qualified.as_str()) && (named || json) {
                    wrong.push(format!(
                        "{qualified} holds JSON, and no type it is read with is listed"
                    ));
                }
            }
        }
        wrong
    }

    /// What is listed (`table.column`) that `tables` don't have.
    pub(crate) fn unlisted(&self, tables: &Tables) -> Vec<&'static str> {
        let has = |name: &str| {
            name.split_once('.').is_some_and(|(table, column)| {
                tables
                    .get(table)
                    .is_some_and(|table| table.columns.iter().any(|held| held == column))
            })
        };
        let listed = self.reads.iter().map(|(name, _)| *name);
        let listed = listed.chain(self.kept.iter().copied());
        listed.filter(|name| !has(name)).collect()
    }
}

/// Whether `text` is a JSON object or array.
fn is_object_or_array(text: &str) -> bool {
    matches!(
        serde_json::from_str::<serde_json::Value>(text),
        Ok(serde_json::Value::Object(_) | serde_json::Value::Array(_))
    )
}

/// What the step to `version` says it did that the store right `after` it
/// doesn't show: a table or column it drops that is still there, or a
/// column it sets that isn't.
pub(crate) fn undone(rows: &Rows, version: u32, after: &Tables) -> Vec<String> {
    let Some(section) = rows.sections.get(&version) else {
        return Vec::new();
    };
    let has = |name: &str| match name.split_once('.') {
        Some((table, column)) => after
            .get(table)
            .is_some_and(|table| table.columns.iter().any(|held| held == column)),
        None => after.contains_key(name),
    };
    let dropped = section.drops.iter().filter(|name| has(name));
    let set = section
        .sets
        .iter()
        .map(|set| &set.column)
        .filter(|name| !has(name));
    dropped
        .map(|name| format!("it says it drops {name}, which is still there"))
        .chain(set.map(|name| format!("it says it sets {name}, which the store doesn't have")))
        .collect()
}

/// What the sample rows held over the versions a store went through: for
/// each table and `table.column` the store had, whether it held a row or a
/// value other than the column's default at the last version it had it. A
/// sample a later step resets or drops must be written again after it.
#[derive(Default)]
pub(crate) struct Samples {
    last: BTreeMap<String, bool>,
}

impl Samples {
    /// Adds what the store holds at one version.
    pub(crate) fn add(&mut self, tables: &Tables) {
        for (name, table) in tables {
            self.last.insert(name.clone(), !table.rows.is_empty());
            for (at, (column, default)) in table.columns.iter().zip(&table.defaults).enumerate() {
                let held = table.rows.iter().any(|row| row[at] != *default);
                self.last.insert(format!("{name}.{column}"), held);
            }
        }
    }

    /// What held no sample at the last version the store had it: each table
    /// without a row, and each column of one with rows whose every row held
    /// its default; but for the tables, with their columns, and the
    /// `table.column`s that `exempt` names.
    pub(crate) fn missing(&self, exempt: &[&str]) -> Vec<String> {
        fn table(name: &str) -> &str {
            name.split_once('.').map_or(name, |(table, _)| table)
        }
        self.last
            .iter()
            .filter(|(_, held)| !**held)
            .map(|(name, _)| name)
            .filter(|name| !exempt.contains(&name.as_str()) && !exempt.contains(&table(name)))
            .filter(|name| !name.contains('.') || self.last.get(table(name)) == Some(&true))
            .map(|name| match name.contains('.') {
                true => format!("column {name}"),
                false => format!("table {name}"),
            })
            .collect()
    }
}

/// Fails unless every table and column the store had, but for those
/// `exempt` names, held a sample at the last version the store had it, and
/// no section is past `newest`.
pub(crate) fn assert_sampled(rows: &Rows, newest: u32, samples: &Samples, exempt: &[&str]) {
    assert!(
        rows.newest().is_none_or(|last| last <= newest),
        "store-rows.sql has rows for a version past {newest}"
    );
    let missing = samples.missing(exempt);
    assert!(
        missing.is_empty(),
        "These hold no sample at the last version the store has them: {}. In store-rows.sql, \
         under the step that makes the table or adds the column, or under the last one that \
         resets it, write a row of the table, or a value of the column other than its default.",
        missing.join(", ")
    );
}

/// Fails with what was found wrong from each older version.
pub(crate) fn assert_none_wrong(found: Vec<(u32, Vec<String>)>) {
    let wrong = said_once(found);
    assert!(
        wrong.is_empty(),
        "This build doesn't open every older store with its rows as they were. The rows are in \
         store-rows.sql; a step that rewrites or drops them on purpose says so there, under it.\n\n{}",
        wrong.join("\n")
    );
}

/// How the rows a store at `version` held, `before`, read once this build
/// opened it, `after`, where that is not as they should: each value as it
/// was or as a later step says it sets it, and a column added since, or
/// dropped and added again, at its default.
pub(crate) fn differences(
    rows: &Rows,
    version: u32,
    before: &Tables,
    after: &Tables,
) -> Vec<String> {
    let later: Vec<&Section> = rows
        .sections
        .range(version + 1..)
        .map(|(_, section)| section)
        .collect();
    let drops = |name: &str| later.iter().any(|section| section.drops.contains(name));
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
            let expected = project(new, through(name, (old, row), (before, after), &later));
            if let Some(at) = held.iter().position(|held| **held == expected) {
                held.remove(at);
                continue;
            }
            differences.push(unread(name, &new.columns, &expected, &held));
        }
    }
    differences
}

/// What `row` of `table`, as it was in `old`, holds after the steps of
/// `sections`, by column: a value stays unless a step drops its column or
/// sets it, each step's sets going by the rows as they were before that
/// step. The store held `before` and holds `after` once opened.
fn through(
    table: &str,
    (old, row): (&Table, &[String]),
    store @ (before, after): (&Tables, &Tables),
    sections: &[&Section],
) -> BTreeMap<String, String> {
    let mut values: BTreeMap<String, String> = old
        .columns
        .iter()
        .cloned()
        .zip(row.iter().cloned())
        .collect();
    let column = |name: &str| {
        name.strip_prefix(table)?
            .strip_prefix('.')
            .map(str::to_string)
    };
    for (at, section) in sections.iter().enumerate() {
        values.retain(|column, _| !section.drops.contains(&format!("{table}.{column}")));
        // Whether a condition held for the row as it was before this step.
        let held = |when: &When| {
            let Some((key, by)) = &when.join else {
                let name = column(&when.column);
                return name.is_some_and(|name| {
                    reads(&values, &name, after.get(table)) == Some(&when.value)
                });
            };
            let (Some((other, key)), Some(by)) = (key.split_once('.'), column(by)) else {
                return false;
            };
            let (Some(rows), Some((_, name))) = (before.get(other), when.column.split_once('.'))
            else {
                return false;
            };
            let paired = values.get(&by);
            rows.rows.iter().any(|row| {
                let other_values = through(other, (rows, row), store, &sections[..at]);
                paired.is_some()
                    && other_values.get(key) == paired
                    && reads(&other_values, name, after.get(other)) == Some(&when.value)
            })
        };
        let writes: Vec<(String, String)> = section
            .sets
            .iter()
            .filter(|set| set.when.as_ref().is_none_or(held))
            .filter_map(|set| Some((column(&set.column)?, set.value.clone())))
            .collect();
        values.extend(writes);
    }
    values
}

/// What `column` reads in a row holding `values`: its value, or the
/// default it has in the table as it reads once opened.
fn reads<'a>(
    values: &'a BTreeMap<String, String>,
    column: &str,
    table: Option<&'a Table>,
) -> Option<&'a String> {
    values.get(column).or_else(|| {
        let table = table?;
        let at = table.columns.iter().position(|held| held == column)?;
        Some(&table.defaults[at])
    })
}

/// A row holding `values` as it reads in `table`: a column it doesn't hold
/// reads its default.
fn project(table: &Table, values: BTreeMap<String, String>) -> Vec<String> {
    table
        .columns
        .iter()
        .zip(&table.defaults)
        .map(|(column, default)| values.get(column).unwrap_or(default).clone())
        .collect()
}

/// A row that should read `expected` and doesn't: what each column that
/// differs holds in the row of the table most like it, first by its first
/// column, which is most often its key.
fn unread(table: &str, columns: &[String], expected: &[String], held: &[&Vec<String>]) -> String {
    let alike = |row: &&&Vec<String>| {
        let equal = |(held, expected): (&String, &String)| held == expected;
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
        .filter(|(_, (expected, held))| expected != held)
        .map(|(column, (expected, held))| format!("{column} should be {expected} and is {held}"))
        .collect();
    format!("table {table}: {}", differing.join("; "))
}

/// What was found wrong from each version, each difference said once with
/// the versions it was found from.
fn said_once(found: Vec<(u32, Vec<String>)>) -> Vec<String> {
    let mut found = found;
    found.sort_by_key(|(version, _)| *version);
    let mut said: Vec<(String, Vec<u32>)> = Vec::new();
    for (version, differences) in found {
        for difference in differences {
            match said.iter_mut().find(|(text, _)| *text == difference) {
                Some((_, versions)) if versions.last() == Some(&version) => {}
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

    const ROWS: &str = "-- header\n\n-- version 1\nINSERT INTO runs (id) VALUES ('a');\n\n\
        -- step 1 -> 2\n-- sets runs.state = 'moved'\n-- drops notes\n\n\
        -- step 2 -> 3\n-- step 3 -> 4 is a comment\n-- drops  runs.kind \n\
        INSERT INTO marks (id) VALUES (1);\n";

    #[test]
    fn what_a_listed_read_refuses_or_no_read_is_listed_for_is_named() {
        let row = |values: &[&str]| values.iter().map(|value| value.to_string()).collect();
        let tables = tables(&[(
            "runs",
            Table {
                columns: ["plan", "tags", "note", "sent", "state", "step_json"]
                    .map(String::from)
                    .to_vec(),
                defaults: vec!["NULL".into(); 6],
                rows: vec![
                    row(&[
                        "'{\"steps\":1}'",
                        "'[\"a\"]'",
                        "'plain'",
                        "'{}'",
                        "'new'",
                        "'x'",
                    ]),
                    row(&[
                        "'{\"steps\":\"one\"}'",
                        "NULL",
                        "'{x'",
                        "'{}'",
                        "'gone'",
                        "NULL",
                    ]),
                ],
            },
        )]);
        #[derive(serde::Deserialize)]
        struct Plan {
            #[allow(dead_code)]
            steps: u32,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum State {
            New,
        }
        let stored = StoredReads {
            reads: &[
                ("runs.plan", read::<Plan>),
                ("runs.state", read_name::<State>),
            ],
            kept: &["runs.sent", "runs.gone"],
            ending: Some("_json"),
        };
        let wrong = stored.unreadable(&tables);
        assert_eq!(wrong.len(), 4, "{wrong:?}");
        assert!(wrong[0].starts_with("runs.plan holds what this build can't read: invalid type"));
        assert_eq!(
            wrong[1],
            "runs.tags holds JSON, and no type it is read with is listed"
        );
        assert!(
            wrong[2]
                .starts_with("runs.state holds what this build can't read: unknown variant `gone`")
        );
        assert_eq!(
            wrong[3], "runs.step_json holds JSON, and no type it is read with is listed",
            "named as JSON, whatever its sample holds"
        );
        assert_eq!(stored.unlisted(&tables), ["runs.gone"]);
    }

    #[test]
    fn text_is_what_a_quoted_value_holds() {
        assert_eq!(text("'it''s'").as_deref(), Some("it's"));
        assert_eq!(text("''").as_deref(), Some(""));
        assert_eq!(text("NULL"), None);
        assert_eq!(text("12"), None);
        assert_eq!(text("X'00'"), None);
    }

    #[test]
    fn a_difference_is_said_once_with_the_versions_it_came_from() {
        let found = vec![
            (3, vec!["late".to_string(), "late".to_string()]),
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
        assert_eq!(
            rows.sql(3),
            Some("INSERT INTO marks (id) VALUES (1);\n"),
            "a line that only starts like a header is a comment"
        );
        assert_eq!(rows.newest(), Some(3));
        assert!(rows.declares(2) && rows.declares(3) && !rows.declares(1));
        assert_eq!(
            rows.sections[&2].sets,
            [Set {
                column: "runs.state".into(),
                value: "'moved'".into(),
                when: None,
            }]
        );
        assert_eq!(
            Rows::parse("-- step 0 -> 1\n-- sets t.c  =  'b' where t.d = 1\n").sections[&1].sets,
            [Set {
                column: "t.c".into(),
                value: "'b'".into(),
                when: Some(When {
                    column: "t.d".into(),
                    value: "1".into(),
                    join: None,
                }),
            }]
        );
        assert_eq!(
            Rows::parse("-- step 0 -> 1\n-- sets t.c = 1 where o.d = 'x' and o.k = t.id\n")
                .sections[&1]
                .sets[0]
                .when,
            Some(When {
                column: "o.d".into(),
                value: "'x'".into(),
                join: Some(("o.k".into(), "t.id".into())),
            })
        );
        assert!(rows.sections[&2].drops.contains("notes"));
        assert!(rows.sections[&3].drops.contains("runs.kind"));
    }

    #[test]
    #[should_panic(expected = "names the columns its rows join on")]
    fn a_condition_on_another_table_without_its_join_is_refused() {
        Rows::parse("-- step 0 -> 1\n-- sets t.c = 1 where o.d = 'x'\n");
    }

    #[test]
    #[should_panic(expected = "names the columns its rows join on")]
    fn a_join_on_the_same_table_is_refused() {
        Rows::parse("-- step 0 -> 1\n-- sets t.c = 1 where t.d = 'x' and t.k = t.id\n");
    }

    #[test]
    #[should_panic(expected = "comes before the first section of store-rows.sql")]
    fn rows_before_the_first_section_are_refused() {
        Rows::parse("INSERT INTO runs (id) VALUES ('a');\n-- version 1\n");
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
    fn a_step_sets_by_the_row_before_it_and_a_column_dropped_comes_back_at_its_default() {
        let rows = Rows::parse(
            "-- version 1\n\n-- step 1 -> 2\n\
             -- sets runs.state = 'pending' where runs.state = 'running'\n\
             -- sets runs.state = 'running' where runs.state = 'waiting'\n\
             -- drops runs.note\n\n\
             -- step 2 -> 3\n",
        );
        let before = tables(&[(
            "runs",
            table(
                &["id", "state", "note"],
                &["NULL", "NULL", "NULL"],
                &[
                    &["'a'", "'running'", "'kept'"],
                    &["'b'", "'waiting'", "'kept'"],
                    &["'c'", "'failed'", "'kept'"],
                ],
            ),
        )]);
        let after = |b_state: &str| {
            tables(&[(
                "runs",
                table(
                    &["id", "state", "note"],
                    &["NULL", "NULL", "'none'"],
                    &[
                        &["'a'", "'pending'", "'none'"],
                        &["'b'", b_state, "'none'"],
                        &["'c'", "'failed'", "'none'"],
                    ],
                ),
            )])
        };
        assert!(differences(&rows, 1, &before, &after("'running'")).is_empty());
        assert_eq!(
            differences(&rows, 1, &before, &after("'pending'")),
            ["table runs: state should be 'running' and is 'pending'"],
            "each set goes by the row as it was before the step, not after another set"
        );
    }

    #[test]
    fn a_condition_on_another_table_holds_for_the_rows_it_joins_as_they_were_before_the_step() {
        let rows = Rows::parse(
            "-- version 1\n\n-- step 1 -> 2\n\
             -- sets agents.owner = 'o' where selections.owner = 'o' and selections.agent = agents.id\n",
        );
        let agents = |owners: [&str; 2]| {
            let rows: [&[&str]; 2] = [&["'a'", owners[0]], &["'b'", owners[1]]];
            table(&["id", "owner"], &["NULL", "NULL"], &rows)
        };
        let selections =
            |owner: &str| table(&["agent", "owner"], &["NULL", "NULL"], &[&["'a'", owner]]);
        let store = |owners, selection| {
            tables(&[
                ("agents", agents(owners)),
                ("selections", selections(selection)),
            ])
        };
        let before = store(["NULL", "NULL"], "'o'");
        assert!(differences(&rows, 1, &before, &store(["'o'", "NULL"], "'o'")).is_empty());
        assert_eq!(
            differences(&rows, 1, &before, &store(["'o'", "'o'"], "'o'")),
            ["table agents: owner should be NULL and is 'o'"],
            "only the agent its selection joins"
        );
        let unheld = store(["NULL", "NULL"], "NULL");
        assert!(differences(&rows, 1, &unheld, &unheld).is_empty());
        // A step before it that empties the selection leaves nothing to copy.
        let emptied = Rows::parse(
            "-- version 1\n\n-- step 1 -> 2\n-- sets selections.owner = NULL\n\n-- step 2 -> 3\n\
             -- sets agents.owner = 'o' where selections.owner = 'o' and selections.agent = agents.id\n",
        );
        assert!(differences(&emptied, 1, &before, &store(["NULL", "NULL"], "NULL")).is_empty());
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
    }

    #[test]
    fn what_a_step_says_it_did_must_show_in_the_store_after_it() {
        let rows = Rows::parse(ROWS);
        let after = tables(&[
            ("runs", table(&["id", "kind"], &["NULL", "NULL"], &[])),
            ("notes", table(&["id"], &["NULL"], &[])),
        ]);
        assert_eq!(
            undone(&rows, 2, &after),
            [
                "it says it drops notes, which is still there",
                "it says it sets runs.state, which the store doesn't have",
            ],
        );
        assert_eq!(
            undone(&rows, 3, &after),
            ["it says it drops runs.kind, which is still there"]
        );
        let done = tables(&[("runs", table(&["id", "state"], &["NULL", "NULL"], &[]))]);
        assert!(undone(&rows, 2, &done).is_empty());
        assert!(undone(&rows, 1, &after).is_empty());
    }

    #[test]
    fn every_table_needs_a_row_and_every_column_a_value_other_than_its_default() {
        let mut samples = Samples::default();
        samples.add(&tables(&[
            (
                "runs",
                table(
                    &["id", "state", "size", "kind"],
                    &["NULL", "'new'", "1", "NULL"],
                    &[
                        &["'a'", "'new'", "1", "NULL"],
                        &["'b'", "'new'", "2", "NULL"],
                    ],
                ),
            ),
            ("notes", table(&["id"], &["NULL"], &[])),
            ("marks", table(&["id"], &["NULL"], &[])),
        ]));
        assert_eq!(
            samples.missing(&["marks", "runs.kind"]),
            ["table notes", "column runs.state"]
        );
        // What counts is the last version the store has each: a table or a
        // column dropped since keeps its last sample, and one a later
        // version resets to its default holds none.
        samples.add(&tables(&[(
            "runs",
            table(
                &["id", "state", "size"],
                &["NULL", "'new'", "1"],
                &[&["'a'", "'done'", "1"]],
            ),
        )]));
        let exempt = ["marks", "runs.kind"];
        assert_eq!(
            samples.missing(&exempt),
            ["table notes", "column runs.size"]
        );
        let exempt = ["marks", "runs.kind", "notes", "runs.size"];
        assert_eq!(samples.missing(&exempt), [] as [String; 0]);
    }
}
