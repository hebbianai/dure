//! The store's slow-statement log.
//!
//! Each statement the store's connections run for longer than
//! [`SLOW_STATEMENT`] is written as one JSON line: when it ended, how long it
//! took, the rows it returned and changed, and its shape. The shape is its SQL
//! text with every string and number literal replaced by `?`. Bound values
//! never reach the log: SQLx reports a statement's text, not its arguments,
//! and a literal that code wrote into the text is replaced too. So no
//! conversation text, ID or path is ever written.
//!
//! The log is bounded: at [`MAX_LOG_BYTES`] it moves to one previous file,
//! which it replaces, so it never holds more than twice that. Its directory
//! and files are the owner's only.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// How long a statement runs before the log notes it.
pub const SLOW_STATEMENT: Duration = Duration::from_millis(50);
/// How large the log grows before it moves to the previous file.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// How much of a statement's shape one line keeps, in bytes.
const MAX_SHAPE_BYTES: usize = 2_000;
const LOG_FILE: &str = "slow-statements.log";
const PREVIOUS_LOG_FILE: &str = "slow-statements.log.1";
/// Where SQLx reports the statements it ran.
const SQLX_TARGET: &str = "sqlx::query";

/// `options` with the slow-statement report on and every other statement
/// report off.
pub fn connect_options(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options
        .log_statements(log::LevelFilter::Off)
        .log_slow_statements(log::LevelFilter::Warn, SLOW_STATEMENT)
}

/// Writes the slow statements of every store connection in this process to
/// `directory`, which is created owner-only. Fails when another log already
/// takes this process's reports.
pub fn install(directory: &Path) -> io::Result<()> {
    let log = SlowStatementLog::open(directory)?;
    tracing::subscriber::set_global_default(log).map_err(io::Error::other)
}

/// The log, as the one subscriber of this process's reports.
pub struct SlowStatementLog {
    directory: PathBuf,
    file: Mutex<Option<File>>,
}

impl SlowStatementLog {
    pub fn open(directory: &Path) -> io::Result<Self> {
        create_private_directory(directory)?;
        Ok(Self {
            directory: directory.to_owned(),
            file: Mutex::new(None),
        })
    }

    fn write(&self, line: &[u8]) -> io::Result<()> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.directory.join(LOG_FILE);
        let full = match file.as_ref() {
            Some(open) => open.metadata()?.len() + line.len() as u64 > MAX_LOG_BYTES,
            None => fs::metadata(&path)
                .is_ok_and(|metadata| metadata.len() + line.len() as u64 > MAX_LOG_BYTES),
        };
        if full {
            *file = None;
            fs::rename(&path, self.directory.join(PREVIOUS_LOG_FILE))?;
        }
        if file.is_none() {
            *file = Some(open_private_append(&path)?);
        }
        file.as_mut().map_or(Ok(()), |file| file.write_all(line))
    }
}

impl Subscriber for SlowStatementLog {
    /// SQLx asks first, with a hint rather than an event, whether anyone
    /// takes its report; only spans are never taken.
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        !metadata.is_span() && metadata.target() == SQLX_TARGET && *metadata.level() <= Level::WARN
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::WARN)
    }

    /// Spans are never enabled, so none is ever made.
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut report = Report::default();
        event.record(&mut report);
        let Some(line) = report.line() else {
            return;
        };
        // A log that cannot be written must not fail the statement.
        let _ = self.write(line.as_bytes());
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// What SQLx reports of one slow statement.
#[derive(Default)]
struct Report {
    summary: Option<String>,
    statement: Option<String>,
    elapsed_secs: Option<f64>,
    rows_returned: Option<u64>,
    rows_affected: Option<u64>,
}

impl Visit for Report {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "summary" => self.summary = Some(value.to_owned()),
            "db.statement" => self.statement = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        if field.name() == "elapsed_secs" {
            self.elapsed_secs = Some(value);
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "rows_returned" => self.rows_returned = Some(value),
            "rows_affected" => self.rows_affected = Some(value),
            _ => {}
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl Report {
    /// The report as one JSON line, or none without a statement or a time.
    /// SQLx leaves the statement empty when its summary is all of it.
    fn line(&self) -> Option<String> {
        let sql = self
            .statement
            .as_deref()
            .filter(|statement| !statement.trim().is_empty())
            .or(self.summary.as_deref())?;
        let elapsed_secs = self.elapsed_secs?;
        let ended_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis();
        let line = serde_json::json!({
            "endedAtMs": u64::try_from(ended_at_ms).ok()?,
            "elapsedMs": (elapsed_secs * 1_000.0).round() as u64,
            "rowsReturned": self.rows_returned,
            "rowsAffected": self.rows_affected,
            "statement": shape(sql),
        });
        Some(format!("{line}\n"))
    }
}

/// `sql` with every string and number literal replaced by `?`, numbered
/// placeholders kept, and runs of white space made one space; at most
/// about [`MAX_SHAPE_BYTES`] bytes.
pub fn shape(sql: &str) -> String {
    let mut shape = String::new();
    let mut characters = sql.chars().peekable();
    while let Some(character) = characters.next() {
        if shape.len() >= MAX_SHAPE_BYTES {
            break;
        }
        match character {
            '\'' => {
                // A literal ends at a quote that is not doubled.
                while let Some(inside) = characters.next() {
                    if inside == '\'' && characters.next_if_eq(&'\'').is_none() {
                        break;
                    }
                }
                shape.push('?');
            }
            digit if digit.is_ascii_digit() => {
                let numbers_a_placeholder = shape.ends_with('?');
                let in_a_name = shape
                    .chars()
                    .last()
                    .is_some_and(|last| last.is_alphanumeric() || last == '_');
                if numbers_a_placeholder || in_a_name {
                    shape.push(digit);
                    continue;
                }
                while characters
                    .next_if(|next| next.is_ascii_alphanumeric() || *next == '.')
                    .is_some()
                {}
                shape.push('?');
            }
            space if space.is_whitespace() => {
                if !shape.is_empty() && !shape.ends_with(' ') {
                    shape.push(' ');
                }
            }
            other => shape.push(other),
        }
    }
    shape.trim_end().to_owned()
}

fn create_private_directory(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_private_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests;
