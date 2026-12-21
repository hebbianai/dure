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

fn bak_files(directory: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".bak"))
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn upgrade_backups(names: &[String]) -> Vec<&String> {
    let prefix = format!("{STORE}.schema-1-to-{CURRENT_STORE_SCHEMA_VERSION}.");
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
async fn an_upgrade_copies_the_store_once_and_keeps_only_the_newest_two_backups() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(STORE);
    v1_store(&path).await;
    seed(root, &format!("{STORE}.schema-51-to-52.1000.7.0.0.bak"));
    seed(root, &format!("{STORE}.schema-52-to-53.2000.7.1.0.bak"));
    let newest_earlier = seed(root, &format!("{STORE}.schema-53-to-54.3000.8.0.0.bak"));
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

    let remaining = bak_files(root);
    let upgrade = upgrade_backups(&remaining);
    assert_eq!(
        upgrade.len(),
        1,
        "one copy for the whole upgrade: {remaining:?}"
    );
    assert_eq!(schema_of(&root.join(upgrade[0])).await, 1);
    let mut expected = vec![upgrade[0].clone(), newest_earlier];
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
    let newest_earlier = seed(root, &format!("{STORE}.schema-52-to-53.2000.7.1.0.bak"));
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_upgrade BEFORE UPDATE OF schema_version ON store_metadata \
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
    assert_eq!((marker.from_version, marker.to_version), (1, 2));
    assert_eq!(schema_of(&marker.backup_path).await, 1);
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

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    store.close().await;
    let mut expected = vec![recorded, newest_earlier];
    expected.sort();
    assert_eq!(bak_files(root), expected);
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
    assert!(super::backup_taken_at(STORE, name).is_some_and(|taken| taken >= before));

    assert_eq!(
        super::backup_taken_at(STORE, &format!("{STORE}.schema-1-to-2.1000.7.0.0.bak")),
        Some(1000)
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
        assert_eq!(super::backup_taken_at(STORE, &other), None, "{other}");
    }
}

#[test]
fn pruning_keeps_the_two_most_recently_taken_and_skips_what_is_not_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root, &format!("{STORE}.schema-3-to-4.300.1.0.0.bak"));
    let newest = seed(root, &format!("{STORE}.schema-1-to-2.900.2.0.0.bak"));
    seed(root, &format!("{STORE}.schema-2-to-3.100.3.0.0.bak"));
    let second = seed(root, &format!("{STORE}.schema-4-to-5.500.4.0.0.bak"));
    let folder = format!("{STORE}.schema-5-to-6.50.5.0.0.bak");
    std::fs::create_dir(root.join(&folder)).unwrap();

    super::prune_backups(&root.join(STORE));

    let mut expected = vec![folder, newest, second];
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
