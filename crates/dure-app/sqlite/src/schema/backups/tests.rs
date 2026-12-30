use super::super::*;
use crate::SqliteDomainStore;
use dure_app::DomainStore;
use std::time::{SystemTime, UNIX_EPOCH};

const STORE: &str = "domain.sqlite";

async fn v1_store(path: &Path) {
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(path))
        .await
        .unwrap();
    execute_statements(&mut connection, V1_SCHEMA_STATEMENTS, "test_fixture")
        .await
        .unwrap();
    for statement in [
        "INSERT INTO store_metadata (singleton, schema_version, min_reader_version, min_writer_version) VALUES (1, 1, 1, 1)",
        "PRAGMA wal_checkpoint(TRUNCATE)",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    connection.close().await.unwrap();
}

fn seed(directory: &Path, name: &str) -> String {
    std::fs::write(directory.join(name), b"an earlier copy").unwrap();
    name.into()
}

fn finished_ago(backup: &Path, ago: Duration) {
    std::fs::File::options()
        .append(true)
        .open(backup)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
}

fn bak_files(directory: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".bak"))
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn upgrade_backups(names: &[String], from_version: u32) -> Vec<&String> {
    let prefix = format!("{STORE}.schema-{from_version}-to-{CURRENT_STORE_SCHEMA_VERSION}.");
    names
        .iter()
        .filter(|name| name.starts_with(&prefix))
        .collect()
}

async fn schema_of(path: &Path) -> u32 {
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let mut connection = SqliteConnection::connect_with(&options).await.unwrap();
    let metadata = read_metadata(&mut connection).await.unwrap();
    connection.close().await.unwrap();
    metadata.schema_info.schema_version
}

#[tokio::test]
async fn an_upgrade_copies_the_store_once_and_keeps_only_its_own_copy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    v1_store(&path).await;
    seed(root, &format!("{STORE}.schema-51-to-52.1000.7.0.0.bak"));
    seed(root, &format!("{STORE}.schema-52-to-53.2000.7.1.0.bak"));
    seed(root, &format!("{STORE}.schema-53-to-54.3000.8.0.0.bak"));
    let unrelated = [
        seed(root, &format!("{STORE}.manual.bak")),
        seed(root, &format!("{STORE}.schema-1-to-2.bak")),
        seed(root, "other.sqlite.schema-1-to-2.1000.7.0.0.bak"),
    ];

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    store.close().await;

    // Steps 1 -> 2 and 2 -> 3 only add tables; step 3 -> 4 seeds rows and is
    // the first step that takes a whole-store copy.
    let remaining = bak_files(root);
    let upgrade = upgrade_backups(&remaining, 3);
    assert_eq!(
        upgrade.len(),
        1,
        "one copy for the whole upgrade: {remaining:?}"
    );
    assert_eq!(schema_of(&root.join(upgrade[0])).await, 3);
    let mut expected = vec![upgrade[0].clone()];
    expected.extend(unrelated);
    expected.sort();
    assert_eq!(remaining, expected);
}

#[tokio::test]
async fn a_failed_upgrade_keeps_every_backup_and_its_resumption_reuses_the_recorded_copy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    v1_store(&path).await;
    seed(root, &format!("{STORE}.schema-51-to-52.1000.7.0.0.bak"));
    seed(root, &format!("{STORE}.schema-52-to-53.2000.7.1.0.bak"));
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    // Fault step 3 -> 4, the first step that writes rows and therefore takes a
    // pre-migration backup and records a recovery marker.
    sqlx::query(
        "CREATE TRIGGER fail_upgrade BEFORE UPDATE OF schema_version ON store_metadata \
         WHEN NEW.schema_version = 4 \
         BEGIN SELECT RAISE(ABORT, 'fault-injected upgrade failure'); END",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    assert!(SqliteDomainStore::open(&path).await.is_err());
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    let marker = read_metadata(&mut connection)
        .await
        .unwrap()
        .migration
        .expect("the failed step leaves its marker");
    assert_eq!((marker.from_version, marker.to_version), (3, 4));
    assert_eq!(schema_of(&marker.backup_path).await, 3);
    let recorded = marker
        .backup_path
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        bak_files(root).len(),
        3,
        "nothing is pruned after a failure"
    );
    sqlx::query("DROP TRIGGER fail_upgrade")
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();
    finished_ago(&marker.backup_path, super::BACKUP_KEPT_FOR);

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    store.remove_spent_migration_backups().await.unwrap();
    store.close().await;
    assert_eq!(
        bak_files(root),
        vec![recorded],
        "the day starts when the upgrade finishes, not when its copy was taken"
    );
}

#[tokio::test]
async fn a_backup_goes_a_day_after_its_upgrade_unless_another_upgrade_is_under_way() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let unrelated = seed(root, &format!("{STORE}.manual.bak"));
    finished_ago(&root.join(&unrelated), super::BACKUP_KEPT_FOR);
    let backup = seed(root, &format!("{STORE}.schema-88-to-89.1000.7.0.0.bak"));
    let mut both = vec![unrelated.clone(), backup.clone()];
    both.sort();

    finished_ago(
        &root.join(&backup),
        super::BACKUP_KEPT_FOR - Duration::from_secs(60),
    );
    store.remove_spent_migration_backups().await.unwrap();
    assert_eq!(bak_files(root), both, "kept for the whole day");

    finished_ago(&root.join(&backup), super::BACKUP_KEPT_FOR);
    sqlx::query("UPDATE store_metadata SET schema_version = ?1")
        .bind(CURRENT_STORE_SCHEMA_VERSION + 1)
        .execute(&store.pool)
        .await
        .unwrap();
    store.remove_spent_migration_backups().await.unwrap();
    assert_eq!(bak_files(root), both, "a newer release is upgrading");

    sqlx::query("UPDATE store_metadata SET schema_version = ?1")
        .bind(CURRENT_STORE_SCHEMA_VERSION)
        .execute(&store.pool)
        .await
        .unwrap();
    super::super::record_migration_marker(
        &store.pool,
        &root.join(&backup),
        CURRENT_STORE_SCHEMA_VERSION,
        CURRENT_STORE_SCHEMA_VERSION + 1,
    )
    .await
    .unwrap();
    store.remove_spent_migration_backups().await.unwrap();
    assert_eq!(bak_files(root), both, "an upgrade may still need it");

    sqlx::query(
        "UPDATE store_metadata SET migration_from_version = NULL, \
         migration_to_version = NULL, migration_backup_path = NULL",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.remove_spent_migration_backups().await.unwrap();
    store.close().await;
    assert_eq!(bak_files(root), vec![unrelated]);
}

#[tokio::test]
async fn an_upgrade_stopped_between_two_steps_goes_on_with_the_copy_it_took() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    v1_store(&path).await;
    // Fault step 4 -> 5: 3 -> 4 has taken its copy and committed.
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_upgrade BEFORE UPDATE OF schema_version ON store_metadata \
         WHEN NEW.schema_version = 5 \
         BEGIN SELECT RAISE(ABORT, 'fault-injected upgrade failure'); END",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    assert!(SqliteDomainStore::open(&path).await.is_err());
    // What a stop right after 3 -> 4 committed leaves: no marker.
    for statement in [
        "DROP TRIGGER fail_upgrade",
        "UPDATE store_metadata SET migration_from_version = NULL, \
         migration_to_version = NULL, migration_backup_path = NULL",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    connection.close().await.unwrap();
    assert_eq!(schema_of(&path).await, 4);
    let taken = bak_files(root);
    assert_eq!(upgrade_backups(&taken, 3).len(), 1, "{taken:?}");
    finished_ago(&root.join(&taken[0]), super::BACKUP_KEPT_FOR);

    let store = SqliteDomainStore::open(&path).await.unwrap();
    store.remove_spent_migration_backups().await.unwrap();
    store.close().await;
    assert_eq!(bak_files(root), taken, "the store as it was before");
}

#[test]
fn an_upgrade_goes_on_only_with_a_copy_of_its_own_that_can_be_recovered() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    let own = seed(root, &format!("{STORE}.schema-50-to-60.2000.7.0.0.bak"));
    seed(root, &format!("{STORE}.schema-55-to-60.3000.7.0.0.bak"));
    seed(root, &format!("{STORE}.schema-50-to-55.4000.7.0.0.bak"));
    let empty = format!("{STORE}.schema-54-to-60.5000.7.0.0.bak");
    std::fs::write(root.join(empty), b"").unwrap();

    assert_eq!(
        super::UpgradeBackup::new(&path, 55).copy,
        Some(root.join(own))
    );
}

#[test]
fn backup_names_round_trip_and_nothing_else_reads_as_a_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(STORE);
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let named = super::available_backup_path(&path, 7).unwrap();
    let name = named.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with(&format!(
        "{STORE}.schema-7-to-{CURRENT_STORE_SCHEMA_VERSION}."
    )));
    assert!(super::backup_name(STORE, name).is_some_and(|read| read.taken_at_ms >= before));

    assert_eq!(
        super::backup_name(STORE, &format!("{STORE}.schema-1-to-2.1000.7.0.0.bak")),
        Some(super::BackupName {
            taken_at_ms: 1000,
            from_version: 1,
            to_version: 2,
        })
    );
    for other in [
        "other.sqlite.schema-1-to-2.1000.7.0.0.bak".to_owned(),
        format!("{STORE}.schema-1-to-2.bak"),
        format!("{STORE}.schema-1-to-2.1000.7.0.bak"),
        format!("{STORE}.schema-1-to-2.1000.7.0.0.0.bak"),
        format!("{STORE}.schema-1-2.1000.7.0.0.bak"),
        format!("{STORE}.schema-1-to-2.soon.7.0.0.bak"),
        format!("{STORE}.schema-1-to-2.1000.7.0.0.bak-journal"),
        format!("{STORE}.manual.bak"),
    ] {
        assert_eq!(super::backup_name(STORE, &other), None, "{other}");
    }
}

#[test]
fn pruning_keeps_the_most_recently_taken_and_skips_what_is_not_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root, &format!("{STORE}.schema-3-to-4.300.1.0.0.bak"));
    let newest = seed(root, &format!("{STORE}.schema-1-to-2.900.2.0.0.bak"));
    seed(root, &format!("{STORE}.schema-2-to-3.100.3.0.0.bak"));
    seed(root, &format!("{STORE}.schema-4-to-5.500.4.0.0.bak"));
    let folder = format!("{STORE}.schema-5-to-6.50.5.0.0.bak");
    std::fs::create_dir(root.join(&folder)).unwrap();

    super::prune_backups(&root.join(STORE));

    let mut expected = vec![folder, newest];
    expected.sort();
    assert_eq!(bak_files(root), expected);
}

#[tokio::test]
async fn a_copy_that_fails_part_way_leaves_no_file_behind() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(STORE);
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    for statement in [
        "PRAGMA journal_mode = DELETE",
        "CREATE TABLE filler (body BLOB NOT NULL)",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) \
         INSERT INTO filler SELECT randomblob(2000) FROM n",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();
    // Overwrite a leaf page in the middle of the table, so the copy fails
    // after it has started writing.
    let mut bytes = std::fs::read(&path).unwrap();
    let page = usize::try_from(page_size).unwrap();
    bytes[page * 50..page * 51].fill(0xFF);
    std::fs::write(&path, bytes).unwrap();
    let pool =
        SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path).read_only(true))
            .await
            .unwrap();

    let error = super::copy_store(&pool, &path, 1).await.unwrap_err();
    pool.close().await;

    assert!(
        matches!(error, DomainStoreErrorV1::Storage { .. }),
        "{error}"
    );
    assert_eq!(bak_files(directory.path()), Vec::<String>::new());
}

async fn seed_v89_store(path: &Path, message_rows: i64) {
    let store = SqliteDomainStore::open(path).await.unwrap();
    let mut connection = store.pool.acquire().await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *connection)
        .await
        .unwrap();
    for statement in [
        "INSERT INTO projects (project_id, root_path, display_name, created_at_ms, updated_at_ms) \
         VALUES ('proj-1', '/tmp/proj-1', 'Project 1', 1, 1)",
        "INSERT INTO workspaces (workspace_id, project_id, root_path, base_commit_sha, created_at_ms, updated_at_ms) \
         VALUES ('ws-1', 'proj-1', '/tmp/proj-1', NULL, 1, 1)",
        "INSERT INTO agents (agent_id, workspace_id, provider_id, display_name, created_at_ms, updated_at_ms) \
         VALUES ('agent-1', 'ws-1', 'claude', 'Agent 1', 1, 1)",
        "INSERT INTO agent_interaction_sessions ( \
             interaction_session_id, schema_version, agent_id, provider_id, execution_profile_json, \
             provider_conversation_ref, runtime_generation, provider_epoch, timeline_epoch, \
             binding_revision, history_complete, created_at_ms, updated_at_ms \
         ) VALUES ('sess-1', 1, 'agent-1', 'claude', '{}', NULL, 'gen-1', 'pe-1', 'te-1', 1, 1, 1, 1)",
        "INSERT INTO agent_timeline_rows ( \
             interaction_session_id, timeline_epoch, sequence, item_id, turn_id, client_message_id, \
             provider_message_id, body_json, created_at_ms \
         ) VALUES ( \
             'sess-1', 'te-1', 1, 'lifecycle-1', 'turn-1', 'cm-1', NULL, \
             '{\"type\":\"lifecycle\",\"state\":\"running\"}', 1 \
         )",
    ] {
        sqlx::query(statement)
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    if message_rows > 0 {
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS ( \
                 SELECT 2 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1 \
             ) \
             INSERT INTO agent_timeline_rows ( \
                 interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms \
             ) \
             SELECT 'sess-1', 'te-1', n, 'msg-' || n, \
                 json_object('type', 'message', 'role', 'assistant', 'markdown', printf('%8192s', 'history')), \
                 n \
             FROM numbers",
        )
        .bind(message_rows + 1)
        .execute(&mut *connection)
        .await
        .unwrap();
    }
    for statement in [
        "DROP INDEX agent_timeline_rows_lifecycle",
        "DROP INDEX agent_timeline_rows_lifecycle_sequence",
        "DROP INDEX agent_timeline_rows_user_messages",
        "DROP INDEX agent_timeline_rows_history_boundary",
        "ALTER TABLE agent_timeline_rows DROP COLUMN lifecycle_state",
        "ALTER TABLE agent_timeline_rows DROP COLUMN body_type",
        "UPDATE store_metadata SET schema_version = 89 WHERE singleton = 1",
        "COMMIT",
    ] {
        sqlx::query(statement)
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);
    store.close().await;
}

#[tokio::test]
async fn an_additive_step_on_a_seeded_store_finishes_without_a_copy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    seed_v89_store(&path, 2_000).await;
    let earlier_backup = seed(root, &format!("{STORE}.schema-58-to-59.3000.8.0.0.bak"));
    assert!(
        std::fs::metadata(&path).unwrap().len() > 10 * 1024 * 1024,
        "fixture should be a multi-megabyte seeded store"
    );

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_timeline_rows")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(row_count, 2_001);
    let index_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_schema \
         WHERE type = 'index' AND name IN ( \
             'agent_timeline_rows_lifecycle', 'agent_timeline_rows_lifecycle_sequence' \
         )",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(index_count, 2);
    store.close().await;

    assert_eq!(
        bak_files(root),
        vec![earlier_backup],
        "additive step must take no whole-store copy and keep earlier backups"
    );
}

#[tokio::test]
async fn a_failed_additive_step_leaves_the_store_at_the_old_version_without_a_copy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    seed_v89_store(&path, 500).await;
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_additive BEFORE UPDATE OF schema_version ON store_metadata \
         WHEN NEW.schema_version = 90 \
         BEGIN SELECT RAISE(ABORT, 'fault-injected additive failure'); END",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    assert!(SqliteDomainStore::open(&path).await.is_err());
    assert_eq!(
        bak_files(root),
        Vec::<String>::new(),
        "failed additive step must create no backup file"
    );
    SqliteDomainStore::preflight(&path)
        .await
        .expect("rolled-back additive step leaves no interrupted-migration marker");

    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    let metadata = read_metadata(&mut connection).await.unwrap();
    assert_eq!(metadata.schema_info.schema_version, 89);
    assert!(metadata.migration.is_none());
    let added_columns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_xinfo('agent_timeline_rows') \
         WHERE name IN ('body_type', 'lifecycle_state')",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(added_columns, 0, "added columns must roll back on failure");
    let added_indexes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_schema \
         WHERE type = 'index' AND name IN ( \
             'agent_timeline_rows_lifecycle', 'agent_timeline_rows_lifecycle_sequence' \
         )",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(added_indexes, 0, "added indexes must roll back on failure");
    let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_timeline_rows")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(row_count, 501);
    sqlx::query("DROP TRIGGER fail_additive")
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();

    let recovered = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        recovered.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let recovered_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_timeline_rows")
        .fetch_one(&recovered.pool)
        .await
        .unwrap();
    assert_eq!(recovered_rows, 501);
    recovered.close().await;
    assert_eq!(bak_files(root), Vec::<String>::new());
}

#[tokio::test]
async fn a_multi_step_additive_upgrade_takes_no_copy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    seed_v89_store(&path, 100).await;
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    for statement in [
        "DROP INDEX agents_given_name_idx",
        "ALTER TABLE agents DROP COLUMN given_name",
        "ALTER TABLE agents DROP COLUMN named_by",
        "DROP TABLE remote_servers",
        "DROP TABLE remote_manager_choices",
        "ALTER TABLE agent_runtime_closes DROP COLUMN resting_turn_json",
        "UPDATE store_metadata SET schema_version = 86 WHERE singleton = 1",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    connection.close().await.unwrap();

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_timeline_rows")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(row_count, 101);
    store.close().await;
    assert_eq!(
        bak_files(root),
        Vec::<String>::new(),
        "upgrading through purely additive steps (86 -> 90) must take no copy"
    );
}

#[test]
fn migration_backups_summary_counts_only_this_stores_backups() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    assert_eq!(
        super::migration_backups_summary(&path),
        super::StoreBackupsSummary { count: 0, bytes: 0 }
    );
    std::fs::write(
        root.join(format!("{STORE}.schema-51-to-52.1000.7.0.0.bak")),
        vec![1_u8; 100],
    )
    .unwrap();
    std::fs::write(
        root.join(format!("{STORE}.schema-52-to-53.2000.7.1.0.bak")),
        vec![2_u8; 250],
    )
    .unwrap();
    std::fs::write(root.join(format!("{STORE}.manual.bak")), vec![3_u8; 999]).unwrap();
    std::fs::write(
        root.join("other.sqlite.schema-1-to-2.1000.7.0.0.bak"),
        vec![4_u8; 999],
    )
    .unwrap();
    assert_eq!(
        super::migration_backups_summary(&path),
        super::StoreBackupsSummary {
            count: 2,
            bytes: 350,
        }
    );
}

#[tokio::test]
async fn needs_schema_upgrade_reports_older_stores_even_during_wal_write_transaction() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(STORE);

    // Missing and empty files need no upgrade.
    assert!(!SqliteDomainStore::needs_schema_upgrade(&path).await);
    std::fs::write(&path, b"").unwrap();
    assert!(!SqliteDomainStore::needs_schema_upgrade(&path).await);
    std::fs::remove_file(&path).unwrap();

    // An older v89 store reports an upgrade is needed, even while a migration
    // holds a WAL BEGIN IMMEDIATE write transaction.
    seed_v89_store(&path, 10).await;
    assert!(SqliteDomainStore::needs_schema_upgrade(&path).await);

    let mut writer = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut writer)
        .await
        .unwrap();
    assert!(
        SqliteDomainStore::needs_schema_upgrade(&path).await,
        "read-only probe must observe older committed schema while a WAL migration transaction is active"
    );
    sqlx::query("ROLLBACK").execute(&mut writer).await.unwrap();
    writer.close().await.unwrap();

    // Once upgraded to the current schema, needs_schema_upgrade returns false.
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert!(!SqliteDomainStore::needs_schema_upgrade(&path).await);
    store.close().await;

    // A schema newer than this host is not reported as needing an upgrade.
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE store_metadata SET schema_version = ?1, min_reader_version = ?1, min_writer_version = ?1 WHERE singleton = 1",
    )
    .bind(CURRENT_STORE_SCHEMA_VERSION + 1)
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();
    assert!(!SqliteDomainStore::needs_schema_upgrade(&path).await);
}
