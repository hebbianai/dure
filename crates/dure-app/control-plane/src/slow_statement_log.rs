//! The backend's log of its store's slow statements.
//!
//! The store reports each statement that ran past its threshold
//! (`dure_app_sqlite::slow_statements`). This log is the process's subscriber
//! for those reports, and writes each as one JSON line to
//! `<backend>/logs/slow-statements.log`:
//! - when the statement ended, and how long it took by the wall clock,
//!   waiting for a lock or for its caller included;
//! - the rows it returned and changed;
//! - its shape: its SQL text without comments, every string and number
//!   literal and whatever stands in double quotes replaced by `?`.
//!
//! SQLx never reports bound values, and the shape drops any literal written
//! into the text, so no conversation text, ID or path reaches the log. Only
//! the domain store's connections report; the team store is not SQLx.
//!
//! The log is bounded. At [`MAX_LOG_BYTES`] it moves to one previous file,
//! which it replaces, so it never holds more than twice that. Its directory
//! and files are the owner's only, as every backend file is. Writing it never
//! fails a statement: a line that cannot be written is dropped.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::{ControlPlaneError, ensure_owner_subdirectory, owner_append_file};

/// How large the log grows before it moves to the previous file.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
const LOGS_DIRECTORY: &str = "logs";
const LOG_FILE: &str = "slow-statements.log";
const PREVIOUS_LOG_FILE: &str = "slow-statements.log.1";
/// Where SQLx reports the statements it ran.
const SQLX_TARGET: &str = "sqlx::query";

/// Writes the store's slow statements in this process to
/// `<backend_root>/logs`. Fails when that directory is not the owner's only,
/// or when another subscriber already takes this process's reports.
pub fn install(backend_root: &Path) -> Result<(), ControlPlaneError> {
    let log = SlowStatementLog::open(backend_root)?;
    tracing::subscriber::set_global_default(log)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))
}

/// The log, as a subscriber of this process's reports.
pub struct SlowStatementLog {
    directory: PathBuf,
    file: Mutex<Option<File>>,
}

impl SlowStatementLog {
    pub fn open(backend_root: &Path) -> Result<Self, ControlPlaneError> {
        Ok(Self {
            directory: ensure_owner_subdirectory(backend_root, LOGS_DIRECTORY)?,
            file: Mutex::new(None),
        })
    }

    fn write(&self, line: &[u8]) -> Result<(), ControlPlaneError> {
        let mut open = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.directory.join(LOG_FILE);
        // Another backend generation on this home may have moved the file
        // since: follow the path rather than the file.
        if open
            .as_ref()
            .is_some_and(|file| !is_the_file_at(file, &path))
        {
            *open = None;
        }
        let written = match open.as_ref() {
            Some(file) => file.metadata()?.len(),
            None => fs::symlink_metadata(&path).map_or(0, |metadata| metadata.len()),
        };
        if written + line.len() as u64 > MAX_LOG_BYTES {
            *open = None;
            match fs::rename(&path, self.directory.join(PREVIOUS_LOG_FILE)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let file = match open.as_mut() {
            Some(file) => file,
            None => open.insert(owner_append_file(&path)?),
        };
        file.write_all(line)?;
        Ok(())
    }
}

fn is_the_file_at(file: &File, path: &Path) -> bool {
    match (file.metadata(), fs::symlink_metadata(path)) {
        (Ok(open), Ok(named)) => open.dev() == named.dev() && open.ino() == named.ino(),
        _ => false,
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
        if let Some(line) = report.line() {
            // A log that cannot be written must not fail the statement.
            let _ = self.write(line.as_bytes());
        }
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
            "statement": dure_app_sqlite::slow_statements::shape(sql),
        });
        Some(format!("{line}\n"))
    }
}

#[cfg(test)]
mod tests;
