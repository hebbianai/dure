//! A store's list of its steps, `store-steps.sql` beside its crate: the SQL
//! each step that takes the store from one version to the next runs, oldest
//! first, on a store that every step before it made. Each store's test writes
//! it from the code and fails while the two differ; `pnpm store:check`
//! (`scripts/lib/store-steps.mjs`) compares it with main's. Both stores'
//! tests include this file, so their lists have one form.

use std::fmt::Write as _;

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/store-steps.sql");
// It runs the stores' tests with DURE_STORE_STEPS=write.
const WRITE: &str = "pnpm store:write";
const HEADERS: [&str; 2] = ["-- version ", "-- step "];

pub(crate) struct StoreSteps {
    sections: Vec<String>,
}

impl StoreSteps {
    /// A list that starts from the store at `start`'s version, made by its
    /// statements, or from an empty file.
    pub(crate) fn new(start: Option<(u32, &[&str])>) -> Self {
        let mut steps = Self {
            sections: Vec::new(),
        };
        if let Some((version, statements)) = start {
            steps.section(format!("-- version {version}"), statements);
        }
        steps
    }

    /// One step, with the oldest versions that may read and write the store
    /// after it, where the store keeps them.
    pub(crate) fn step(
        &mut self,
        from: u32,
        to: u32,
        oldest: Option<(u32, u32)>,
        statements: &[&str],
    ) {
        let mut header = format!("-- step {from} -> {to}");
        if let Some((reader, writer)) = oldest {
            write!(header, " (oldest reader {reader}, oldest writer {writer})").unwrap();
        }
        self.section(header, statements);
    }

    fn section(&mut self, header: String, statements: &[&str]) {
        let mut section = header;
        for statement in statements {
            let statement = statement.trim();
            assert!(
                !statement
                    .lines()
                    .any(|line| HEADERS.iter().any(|header| line.starts_with(header))),
                "a statement has a line that reads as a section of the list: {statement}"
            );
            // SQLite ends a `/*` comment at the end of a statement, but in the
            // list it would go on over the statements after it.
            assert!(
                statement
                    .rfind("/*")
                    .is_none_or(|open| statement[open..].contains("*/")),
                "a statement ends inside a /* comment; close it: {statement}"
            );
            section.push('\n');
            section.push_str(statement);
            // A `;` after a `--` comment would be part of it, and the next
            // statement would read as part of this one.
            let last_line = statement.lines().last().unwrap_or_default();
            if last_line.contains("--") {
                section.push_str("\n;");
            } else if !statement.ends_with(';') {
                section.push(';');
            }
        }
        self.sections.push(section);
    }

    fn text(&self) -> String {
        let mut text = format!(
            "-- The steps that take this store from one version to the next, oldest\n\
             -- first, each with the SQL it runs on a store that every step before it\n\
             -- made. The store's tests fail while this file differs from the code,\n\
             -- and `{WRITE}` writes it. A step that is on main never changes:\n\
             -- `pnpm store:check` compares this file with main's, numbers new steps\n\
             -- and says which need the lead.\n",
        );
        for section in &self.sections {
            text.push('\n');
            text.push_str(section);
            text.push('\n');
        }
        text
    }

    /// Writes the list when `DURE_STORE_STEPS=write`; otherwise fails while
    /// the file differs, naming the first section that does and what the
    /// code's list holds from there on.
    pub(crate) fn check(&self) {
        let written = self.text();
        if std::env::var_os("DURE_STORE_STEPS").is_some_and(|value| value == "write") {
            std::fs::write(FILE, written).unwrap();
            return;
        }
        let kept = std::fs::read_to_string(FILE).unwrap_or_default();
        if kept == written {
            return;
        }
        let sections = |text: &str| -> Vec<String> {
            let mut sections = vec![String::new()];
            for line in text.lines() {
                if HEADERS.iter().any(|header| line.starts_with(header)) {
                    sections.push(String::new());
                }
                let section = sections.last_mut().unwrap();
                section.push_str(line);
                section.push('\n');
            }
            sections
        };
        let (kept, written) = (sections(&kept), sections(&written));
        // The blank line before the next section is no part of a step.
        let section = |sections: &[String], index: usize| {
            sections
                .get(index)
                .map(|section| section.trim_end().to_owned())
        };
        let Some(first) = (0..kept.len().max(written.len()))
            .find(|&index| section(&kept, index) != section(&written, index))
        else {
            panic!(
                "{FILE} differs from what the code's steps run only in spacing at the \
                 end of a section. Write it again with `{WRITE}`."
            );
        };
        let Some(rest) = written.get(first..).filter(|rest| !rest.is_empty()) else {
            panic!(
                "{FILE} lists steps the code does not run, from `{}` on. A step that \
                 is on main is never removed; write the file again with `{WRITE}`.",
                kept[first].lines().next().unwrap_or_default(),
            );
        };
        let rest = rest.concat();
        panic!(
            "{FILE} does not hold what the code's steps run, from `{}` on. A step \
             that is on main never changes: if this is one, put the change in a new \
             step instead. Otherwise write the file with `{WRITE}`, or make it read \
             this from there on:\n\n{rest}",
            rest.lines().next().unwrap_or_default(),
        );
    }
}
