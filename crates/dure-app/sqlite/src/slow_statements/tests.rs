use super::*;

fn lines(directory: &Path, file: &str) -> Vec<serde_json::Value> {
    fs::read_to_string(directory.join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Reports one slow statement the way SQLx does, on this thread.
fn report(log: SlowStatementLog, summary: &str, statement: &str, elapsed_secs: f64) {
    tracing::subscriber::with_default(log, || {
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
fn a_shape_keeps_no_literal_and_keeps_names_placeholders_and_keywords() {
    assert_eq!(
        shape(
            "SELECT agent_id, json_extract(record_json, '$.plan.request.parent')\n   FROM t2\n\
             WHERE name = 'it''s a secret' AND n > 42 AND x < -1.5e3 AND v = x'00ff'\n\
             AND (?1 IS NULL OR agent_id > ?12) LIMIT 64"
        ),
        "SELECT agent_id, json_extract(record_json, ?) FROM t2 WHERE name = ? AND n > ? \
         AND x < -? AND v = x? AND (?1 IS NULL OR agent_id > ?12) LIMIT ?"
    );
}

#[test]
fn a_long_statement_is_cut() {
    let sql = format!("SELECT {} FROM t", "column_name, ".repeat(1_000));
    let shaped = shape(&sql);
    assert!(shaped.len() <= MAX_SHAPE_BYTES + 4, "{}", shaped.len());
    assert!(shaped.starts_with("SELECT column_name, column_name,"));
}

#[test]
fn a_slow_statement_is_one_line_of_its_shape_and_timing() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("logs");
    report(
        SlowStatementLog::open(&directory).unwrap(),
        "SELECT agent_id FROM …",
        "\n\nSELECT agent_id FROM agents WHERE title = 'my conversation'\n",
        0.12345,
    );
    let written = lines(&directory, LOG_FILE);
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
    report(
        SlowStatementLog::open(&directory).unwrap(),
        "PRAGMA optimize",
        "",
        0.06,
    );
    assert_eq!(
        lines(&directory, LOG_FILE)[1]["statement"],
        "PRAGMA optimize"
    );
}

#[test]
fn sqlx_is_told_its_slow_statement_reports_are_taken() {
    let root = tempfile::tempdir().unwrap();
    let log = SlowStatementLog::open(root.path()).unwrap();
    tracing::subscriber::with_default(log, || {
        assert!(tracing::enabled!(target: "sqlx::query", Level::WARN));
        assert!(!tracing::enabled!(target: "sqlx::query", Level::DEBUG));
        assert!(!tracing::enabled!(target: "other", Level::WARN));
    });
}

#[test]
fn only_sqlx_statement_reports_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let log = SlowStatementLog::open(root.path()).unwrap();
    tracing::subscriber::with_default(log, || {
        tracing::warn!(target: "other", summary = "SELECT 1", elapsed_secs = 1.0, "x");
        tracing::debug!(target: "sqlx::query", summary = "SELECT 1", elapsed_secs = 1.0);
    });
    assert!(lines(root.path(), LOG_FILE).is_empty());
}

#[test]
fn a_full_log_moves_to_the_one_previous_file() {
    let root = tempfile::tempdir().unwrap();
    let log = SlowStatementLog::open(root.path()).unwrap();
    let line = format!("{}\n", "x".repeat(1_000));
    let lines_per_file = MAX_LOG_BYTES as usize / line.len();
    for _ in 0..lines_per_file * 3 {
        log.write(line.as_bytes()).unwrap();
    }
    let current = fs::metadata(root.path().join(LOG_FILE)).unwrap().len();
    let previous = fs::metadata(root.path().join(PREVIOUS_LOG_FILE))
        .unwrap()
        .len();
    assert!(current <= MAX_LOG_BYTES && previous <= MAX_LOG_BYTES);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn the_log_is_the_owners_only() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("logs");
    let log = SlowStatementLog::open(&directory).unwrap();
    log.write(b"{}\n").unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&directory), 0o700);
    assert_eq!(mode(&directory.join(LOG_FILE)), 0o600);
}
