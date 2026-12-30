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
//! The log is bounded and the owner's only ([`BoundedLog`]). Writing it never
//! fails a statement: a line that cannot be written is dropped.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::ControlPlaneError;
use crate::bounded_log::BoundedLog;

const LOG_FILE: &str = "slow-statements.log";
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
    log: Mutex<BoundedLog>,
}

impl SlowStatementLog {
    pub fn open(backend_root: &Path) -> Result<Self, ControlPlaneError> {
        Ok(Self {
            log: Mutex::new(BoundedLog::open(backend_root, LOG_FILE)?),
        })
    }

    fn write(&self, line: &[u8]) -> Result<(), ControlPlaneError> {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append(line)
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

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;
