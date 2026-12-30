use dure_app_sqlite::SqliteDomainStore;

/// Puts `store` in a state its own rules lead to only by a longer way.
pub async fn sql(store: &SqliteDomainStore, statement: &'static str) {
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(statement).execute(&pool).await.unwrap();
    pool.close().await;
}
