use std::fs;
use std::os::unix::fs::PermissionsExt;

use super::*;

/// A backend root as `backend_runtime_root::ensure` leaves it: owner-only.
fn backend_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn lines(log: &SlowStatementLog) -> Vec<serde_json::Value> {
    let path = log.log.lock().unwrap().path().to_path_buf();
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Reports one slow statement the way SQLx does, on this thread.
fn report(
    log: &std::sync::Arc<SlowStatementLog>,
    summary: &str,
    statement: &str,
    elapsed_secs: f64,
) {
    let dispatch = tracing::Dispatch::from(std::sync::Arc::clone(log));
    tracing::dispatcher::with_default(&dispatch, || {
        tracing::warn!(
            target: "sqlx::query",
            summary,
            db.statement = statement,
            rows_affected = 0u64,
            rows_returned = 3u64,
            elapsed_secs,
            "slow statement: execution time exceeded alert threshold"
        );
    });
}

#[test]
fn a_slow_statement_is_one_line_of_its_shape_and_timing() {
    let root = backend_root();
    let log = std::sync::Arc::new(SlowStatementLog::open(root.path()).unwrap());
    report(
        &log,
        "SELECT agent_id FROM …",
        "\n\nSELECT agent_id FROM agents WHERE title = 'my conversation'\n",
        0.12345,
    );
    let written = lines(&log);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["elapsedMs"], 123);
    assert_eq!(written[0]["rowsReturned"], 3);
    assert_eq!(written[0]["rowsAffected"], 0);
    assert_eq!(
        written[0]["statement"],
        "SELECT agent_id FROM agents WHERE title = ?"
    );
    assert!(written[0]["endedAtMs"].as_u64().unwrap() > 0);
    // SQLx leaves the statement empty when its summary is all of it.
    report(&log, "PRAGMA optimize", "", 0.06);
    assert_eq!(lines(&log)[1]["statement"], "PRAGMA optimize");
}

#[test]
fn sqlx_is_told_its_slow_statement_reports_are_taken_and_nothing_else() {
    let root = backend_root();
    let log = std::sync::Arc::new(SlowStatementLog::open(root.path()).unwrap());
    let dispatch = tracing::Dispatch::from(std::sync::Arc::clone(&log));
    tracing::dispatcher::with_default(&dispatch, || {
        assert!(tracing::enabled!(target: "sqlx::query", Level::WARN));
        assert!(!tracing::enabled!(target: "sqlx::query", Level::DEBUG));
        assert!(!tracing::enabled!(target: "other", Level::WARN));
        tracing::warn!(target: "other", summary = "SELECT 1", elapsed_secs = 1.0, "x");
        tracing::debug!(target: "sqlx::query", summary = "SELECT 1", elapsed_secs = 1.0);
    });
    assert!(lines(&log).is_empty());
}
