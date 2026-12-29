use dure_app_sqlite::SqliteDomainStore;

/// Removes every receipt nothing asks for from the store at `path`.
pub(crate) async fn trim_receipts(path: &std::path::Path) {
    let store = SqliteDomainStore::open(path).await.unwrap();
    let mut trim = dure_app_sqlite::WriteReceiptTrim::default();
    while store.trim_write_receipts(&mut trim, 0).await.unwrap()
        == dure_app_sqlite::WriteReceiptTrimStep::More
    {}
    store.close().await;

    use sqlx::Connection;
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(path);
    let mut connection = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let oldest: i64 =
        sqlx::query_scalar("SELECT MIN(provider_sequence) FROM agent_timeline_source_receipts")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert!(oldest > 1, "the first event's receipt is still there");
}
