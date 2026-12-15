use std::os::unix::fs::PermissionsExt;

use super::*;

/// A backend root as `backend_runtime_root::ensure` leaves it: owner-only.
fn backend_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn lines(log: &SlowStatementLog) -> Vec<serde_json::Value> {
    fs::read_to_string(log.directory.join(LOG_FILE))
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

#[test]
fn a_full_log_moves_to_the_one_previous_file() {
    let root = backend_root();
    let log = SlowStatementLog::open(root.path()).unwrap();
    let line = format!("{}\n", "x".repeat(1_000));
    let lines_per_file = MAX_LOG_BYTES as usize / line.len();
    for _ in 0..lines_per_file * 3 {
        log.write(line.as_bytes()).unwrap();
    }
    let size = |file: &str| fs::metadata(log.directory.join(file)).unwrap().len();
    assert!(size(LOG_FILE) <= MAX_LOG_BYTES && size(PREVIOUS_LOG_FILE) <= MAX_LOG_BYTES);
    assert_eq!(fs::read_dir(&log.directory).unwrap().count(), 2);
}

/// Two backend generations of one home log side by side while one replaces
/// the other. A move by one is followed by the other, so neither moves the
/// other's fresh file over the previous one.
#[test]
fn a_log_moved_by_another_backend_is_followed_not_moved_again() {
    let root = backend_root();
    let (old, new) = (
        SlowStatementLog::open(root.path()).unwrap(),
        SlowStatementLog::open(root.path()).unwrap(),
    );
    let line = format!("{}\n", "x".repeat(1_000));
    let lines_per_file = MAX_LOG_BYTES as usize / line.len();
    for _ in 0..lines_per_file {
        old.write(line.as_bytes()).unwrap();
    }
    // The new generation moves the full file away and starts the next.
    new.write(line.as_bytes()).unwrap();
    let previous = fs::read_to_string(new.directory.join(PREVIOUS_LOG_FILE)).unwrap();
    // The old one, still holding the moved file, writes to the new file.
    old.write(b"{\"old\":true}\n").unwrap();
    assert_eq!(
        fs::read_to_string(new.directory.join(PREVIOUS_LOG_FILE)).unwrap(),
        previous
    );
    let current = fs::read_to_string(new.directory.join(LOG_FILE)).unwrap();
    assert_eq!(current, format!("{line}{{\"old\":true}}\n"));
}

#[test]
fn the_log_is_the_owners_only_and_refuses_a_wider_file_or_a_link() {
    let root = backend_root();
    let log = SlowStatementLog::open(root.path()).unwrap();
    log.write(b"{}\n").unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&log.directory), 0o700);
    assert_eq!(mode(&log.directory.join(LOG_FILE)), 0o600);

    // A file someone else may read is not written to.
    let wider = backend_root();
    let directory = ensure_owner_subdirectory(wider.path(), LOGS_DIRECTORY).unwrap();
    fs::write(directory.join(LOG_FILE), b"").unwrap();
    fs::set_permissions(directory.join(LOG_FILE), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        SlowStatementLog::open(wider.path())
            .unwrap()
            .write(b"{}\n")
            .is_err()
    );

    // Nor is a link in its place.
    let linked = backend_root();
    let directory = ensure_owner_subdirectory(linked.path(), LOGS_DIRECTORY).unwrap();
    let elsewhere = linked.path().join("elsewhere");
    std::os::unix::fs::symlink(&elsewhere, directory.join(LOG_FILE)).unwrap();
    assert!(
        SlowStatementLog::open(linked.path())
            .unwrap()
            .write(b"{}\n")
            .is_err()
    );
    assert!(!elsewhere.exists());
}

#[test]
fn a_logs_directory_someone_else_may_read_is_refused() {
    let root = backend_root();
    let directory = root.path().join(LOGS_DIRECTORY);
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(SlowStatementLog::open(root.path()).is_err());
}
