//! A store connection's slow statement reaches the slow-statement log by its
//! shape alone. Its own test process, as the log takes the process's reports.

use std::fs;

use dure_app_sqlite::slow_statements;
use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;

#[tokio::test]
async fn a_slow_statement_of_a_store_connection_is_logged_by_its_shape() {
    let root = tempfile::tempdir().unwrap();
    let logs = root.path().join("logs");
    slow_statements::install(&logs).unwrap();
    let mut connection = slow_statements::connect_options(
        SqliteConnectOptions::new()
            .filename(root.path().join("store.sqlite"))
            .create_if_missing(true),
    )
    .connect()
    .await
    .unwrap();
    // Millions of rows take well over the threshold, even optimized.
    sqlx::query(
        "WITH RECURSIVE counted(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM counted \
         LIMIT 5000000) SELECT count(*) FROM counted WHERE x > 'a secret'",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    sqlx::query("SELECT 1")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    let log = fs::read_to_string(logs.join("slow-statements.log")).unwrap();
    let lines = log.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "{log}");
    let line: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
        line["statement"],
        "WITH RECURSIVE counted(x) AS (SELECT ? UNION ALL SELECT x + ? FROM counted \
         LIMIT ?) SELECT count(*) FROM counted WHERE x > ?"
    );
    assert!(line["elapsedMs"].as_u64().unwrap() >= 50);
    assert_eq!(line["rowsReturned"], 1);
    assert!(!log.contains("secret"));
}
