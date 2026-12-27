//! Opening the store's file: what is there is looked at, then brought to this
//! build's schema, and then the store's own connections open.

use super::*;
use crate::open_steps::{OnOpenStep, OpenStep};

pub(crate) async fn open_database(
    path: &Path,
    on_step: OnOpenStep<'_>,
) -> Result<(SqlitePool, PathBuf, StoreSchemaInfoV1), DomainStoreErrorV1> {
    let path = absolute_database_path(path)?;
    validate_database_path(&path)?;
    on_step(OpenStep::Inspect);
    let found = inspect_existing_database(&path).await?;
    on_step(OpenStep::Migrate {
        from: found.map(|metadata| metadata.schema_info.schema_version),
        to: CURRENT_STORE_SCHEMA_VERSION,
    });

    // Each SQLite connection caches the schema and rechecks it only when a
    // statement names a table or column the cache lacks. A connection that
    // read the schema before a migration step can therefore fail a statement
    // written for the new one ("table has 7 columns but 6 values were
    // supplied", "index already exists"). Migrating on its own pool, closed
    // before the store's pool opens, leaves no such connection behind.
    create_private_file(&path)?;
    let migration_pool = connect_pool(&path).await?;
    let migrated = initialize_or_migrate(&migration_pool, &path).await;
    migration_pool.close().await;
    migrated?;

    on_step(OpenStep::Connect);
    let pool = connect_pool(&path).await?;
    let metadata = match read_pool_metadata(&pool).await {
        Ok(metadata) => metadata,
        Err(error) => {
            pool.close().await;
            return Err(error);
        }
    };
    if let Err(error) = metadata.schema_info.validate_for_current_host() {
        pool.close().await;
        return Err(error);
    }
    if let Some(marker) = metadata.migration {
        pool.close().await;
        return Err(interrupted_migration_error(&marker));
    }
    // At the current schema with no upgrade in progress, earlier backups are
    // no longer recovery points.
    prune_backups(&path);
    Ok((pool, path, metadata.schema_info))
}

/// Makes a missing database file its owner's only. SQLite would give it the
/// umask's mode instead (#4085).
fn create_private_file(path: &Path) -> Result<(), DomainStoreErrorV1> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(io("create_database", error)),
    }
}

async fn connect_pool(path: &Path) -> Result<SqlitePool, DomainStoreErrorV1> {
    SqlitePoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .after_release(|connection, _| Box::pin(release_outside_transaction(connection)))
        .connect_with(writable_connect_options(path))
        .await
        .map_err(|error| map_sqlx("open", error))
}
