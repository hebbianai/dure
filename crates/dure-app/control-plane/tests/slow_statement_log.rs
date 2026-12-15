//! A store connection's slow statement reaches the backend's slow-statement
//! log by its shape alone. Its own test process, as the log takes the
//! process's reports.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use dure_app_sqlite::slow_statements;
use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;

#[tokio::test]
async fn a_slow_statement_of_a_store_connection_is_logged_by_its_shape() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dure_control_plane::slow_statement_log::install(root.path()).unwrap();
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
    let log = fs::read_to_string(root.path().join("logs/slow-statements.log")).unwrap();
    let lines = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    let counted = lines
        .iter()
        .find(|line| {
            line["statement"]
                .as_str()
                .is_some_and(|statement| statement.starts_with("WITH RECURSIVE counted"))
        })
        .unwrap_or_else(|| panic!("{log}"));
    assert_eq!(
        counted["statement"],
        "WITH RECURSIVE counted(x) AS (SELECT ? UNION ALL SELECT x + ? FROM counted \
         LIMIT ?) SELECT count(*) FROM counted WHERE x > ?"
    );
    assert!(counted["elapsedMs"].as_u64().unwrap() >= 50);
    assert_eq!(counted["rowsReturned"], 1);
    assert!(!log.contains("secret"));
}
