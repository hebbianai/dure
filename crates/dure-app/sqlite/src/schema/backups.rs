//! Full copies of the application store taken before a schema upgrade.
//!
//! An upgrade copies the store at most once, before its first step that
//! rewrites, deletes, or rebuilds data (purely additive single-transaction
//! steps take no copy), and every subsequent step that needs a copy records
//! the same file as its recovery point. Once the store opens cleanly at the
//! current schema, only the newest copy remains, and a running backend removes
//! that one too once the upgrade that used it is [`BACKUP_KEPT_FOR`] old.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStoreErrorV1};
use sqlx::SqlitePool;

use crate::error::{map_sqlx, storage};

#[cfg(test)]
mod tests;

/// How long the newest backup outlives the upgrade that used it.
const BACKUP_KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

static BACKUP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The recovery copy of one upgrade, taken before the first step that needs
/// one and shared by every later step.
pub(super) struct UpgradeBackup<'a> {
    database_path: &'a Path,
    copy: Option<PathBuf>,
}

impl<'a> UpgradeBackup<'a> {
    /// The copy for an upgrade of a store at `schema_version`. An upgrade that
    /// stopped between two steps left no marker, so its copy is found by name:
    /// the store has since left the version it holds, for one not yet reached.
    pub(super) fn new(database_path: &'a Path, schema_version: u32) -> Self {
        Self {
            database_path,
            copy: store_backups(database_path)
                .into_iter()
                .filter(|backup| {
                    backup.name.from_version < schema_version
                        && schema_version < backup.name.to_version
                        && is_recoverable_backup(&backup.path)
                })
                .max()
                .map(|backup| backup.path),
        }
    }

    /// Continues an interrupted step with the copy it recorded, so resuming it
    /// takes no second one.
    pub(super) fn resume(&mut self, recorded: &Path) {
        self.copy = Some(recorded.to_path_buf());
    }

    /// This upgrade's copy, taken now from a store at `from_version` if the
    /// upgrade has none yet.
    pub(super) async fn take(
        &mut self,
        pool: &SqlitePool,
        from_version: u32,
    ) -> Result<PathBuf, DomainStoreErrorV1> {
        if let Some(copy) = &self.copy {
            return Ok(copy.clone());
        }
        let copy = copy_store(pool, self.database_path, from_version).await?;
        self.copy = Some(copy.clone());
        Ok(copy)
    }

    /// Starts the copy's [`BACKUP_KEPT_FOR`] now that the upgrade is through:
    /// one resumed days after it began may have an old copy.
    pub(super) fn finish(&self) {
        if let Some(copy) = &self.copy {
            let _ = std::fs::File::options()
                .append(true)
                .open(copy)
                .and_then(|file| file.set_modified(SystemTime::now()));
        }
    }
}

async fn copy_store(
    pool: &SqlitePool,
    database_path: &Path,
    from_version: u32,
) -> Result<PathBuf, DomainStoreErrorV1> {
    let copy = available_backup_path(database_path, from_version)?;
    let copied = async {
        let mut connection = pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("migration_backup", error))?;
        sqlx::query("VACUUM INTO ?1")
            .bind(backup_path_to_text(&copy)?)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("migration_backup", error))?;
        if !is_recoverable_backup(&copy) {
            return Err(storage(
                "migration_backup_invalid",
                "SQLite did not produce a non-empty backup file",
            ));
        }
        Ok(())
    }
    .await;
    if let Err(error) = copied {
        // A copy cut short (a full disk) would otherwise count as one of the
        // kept backups. The name carries this process's ID and sequence, so
        // nothing else writes it.
        let _ = std::fs::remove_file(&copy);
        return Err(error);
    }
    Ok(copy)
}

/// Removes all but the newest backup of the store at `database_path`. Only
/// called once the store is open at the current schema with no upgrade in
/// progress, so none of them is a recovery point. Files not named as this
/// store's backups are never touched. A backup that cannot be listed or
/// removed stays until the next open.
pub(super) fn prune_backups(database_path: &Path) {
    let mut backups = store_backups(database_path);
    backups.sort_unstable_by(|left, right| right.cmp(left));
    for backup in backups.into_iter().skip(1) {
        let _ = std::fs::remove_file(backup.path);
    }
}

/// Removes the backups of the open store `pool` at `database_path` whose
/// upgrade finished at least [`BACKUP_KEPT_FOR`] ago. Removes none while the
/// store is at another schema or an upgrade is in progress: a newer release
/// may be upgrading it, with one of them as its recovery point.
pub(crate) async fn remove_spent_backups(
    pool: &SqlitePool,
    database_path: &Path,
) -> Result<(), DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("remove_spent_backups", error))?;
    if !super::is_settled_at_current_schema(&mut connection).await? {
        return Ok(());
    }
    drop(connection);
    let database_path = database_path.to_path_buf();
    // Removing a file of several gigabytes can take a while.
    tokio::task::spawn_blocking(move || {
        for backup in store_backups(&database_path) {
            let spent = std::fs::metadata(&backup.path)
                .and_then(|metadata| metadata.modified())
                .is_ok_and(|finished| {
                    finished
                        .elapsed()
                        .is_ok_and(|elapsed| elapsed >= BACKUP_KEPT_FOR)
                });
            if spent {
                let _ = std::fs::remove_file(backup.path);
            }
        }
    })
    .await
    .map_err(|error| storage("remove_spent_backups", error.to_string()))
}

/// Space used by one store's schema-upgrade backup files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreBackupsSummary {
    pub count: usize,
    pub bytes: u64,
}

/// Lists the backup files of `database_path` and sums their sizes on disk.
pub fn migration_backups_summary(database_path: &Path) -> StoreBackupsSummary {
    let mut count = 0;
    let mut bytes = 0_u64;
    for backup in store_backups(database_path) {
        if let Ok(metadata) = std::fs::metadata(&backup.path)
            && metadata.is_file()
        {
            count += 1;
            bytes = bytes.saturating_add(metadata.len());
        }
    }
    StoreBackupsSummary { count, bytes }
}

/// A backup file of one store, ordered by when it was taken.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct StoreBackup {
    name: BackupName,
    path: PathBuf,
}

/// What a backup's file name says, ordered by when it was taken.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BackupName {
    taken_at_ms: u128,
    from_version: u32,
    to_version: u32,
}

fn store_backups(database_path: &Path) -> Vec<StoreBackup> {
    let (Some(directory), Some(database_name)) = (
        database_path.parent(),
        database_path.file_name().and_then(OsStr::to_str),
    ) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = backup_name(database_name, entry.file_name().to_str()?)?;
            entry.file_type().ok()?.is_file().then(|| StoreBackup {
                name,
                path: entry.path(),
            })
        })
        .collect()
}

fn available_backup_path(
    database_path: &Path,
    from_version: u32,
) -> Result<PathBuf, DomainStoreErrorV1> {
    let parent = database_path.parent().ok_or_else(|| {
        storage(
            "invalid_database_path",
            "database path must have a parent directory",
        )
    })?;
    let file_name = database_path
        .file_name()
        .ok_or_else(|| storage("invalid_database_path", "database path must name a file"))?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| storage("clock_before_epoch", error.to_string()))?
        .as_millis();
    let sequence = BACKUP_SEQUENCE.fetch_add(1, Ordering::Relaxed);

    for attempt in 0..100_u32 {
        let mut candidate_name = OsString::from(file_name);
        candidate_name.push(format!(
            ".schema-{from_version}-to-{CURRENT_STORE_SCHEMA_VERSION}.{timestamp}.{}.{sequence}.{attempt}.bak",
            std::process::id(),
        ));
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(storage(
        "backup_name_exhausted",
        "could not allocate a unique migration backup name",
    ))
}

/// Reads the file name `name` as a backup of the store file
/// `database_name`, or `None` if it is not named as one:
/// `<database>.schema-<from>-to-<to>.<unix ms>.<pid>.<sequence>.<attempt>.bak`,
/// as [`available_backup_path`] names it.
fn backup_name(database_name: &str, name: &str) -> Option<BackupName> {
    let fields = name
        .strip_prefix(database_name)?
        .strip_prefix(".schema-")?
        .strip_suffix(".bak")?;
    let [versions, taken_at, process, sequence, attempt] =
        <[&str; 5]>::try_from(fields.split('.').collect::<Vec<_>>()).ok()?;
    let (from, to) = versions.split_once("-to-")?;
    process.parse::<u32>().ok()?;
    sequence.parse::<u64>().ok()?;
    attempt.parse::<u32>().ok()?;
    Some(BackupName {
        taken_at_ms: taken_at.parse().ok()?,
        from_version: from.parse().ok()?,
        to_version: to.parse().ok()?,
    })
}

pub(super) fn backup_path_to_text(path: &Path) -> Result<&str, DomainStoreErrorV1> {
    path.to_str().ok_or_else(|| {
        storage(
            "non_utf8_backup_path",
            "SQLite migration backup path must be valid UTF-8",
        )
    })
}

pub(crate) fn is_recoverable_backup(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}
