//! Native SQLite store for desktop client UI state (`<control_dir>/client-state/client-state.sqlite3`).
//!
//! Storing client state in bundled SQLite owned by the desktop app removes all
//! large and changing keys from WebKit `localStorage`, avoiding WebKit's macOS
//! `SQLiteStorageArea` WAL checkpoint lock (#5271) and letting the frontend
//! commit only changed rows in one atomic transaction instead of rewriting the
//! entire serialized workspace blob on every change.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use tauri::{AppHandle, Emitter, Manager, Runtime, State, Webview};
use tokio::sync::{Mutex, OnceCell};

use crate::full_window::shows_own_page;
use crate::quick_message::QUICK_MESSAGE_LABEL;

pub(crate) const CLIENT_STORAGE_CHANGED_EVENT: &str = "dure://client-storage/changed";

const CLIENT_STATE_DIR_NAME: &str = "client-state";
const CLIENT_STATE_DB_NAME: &str = "client-state.sqlite3";
const META_REVISION_KEY: &str = "revision";
const META_MIGRATED_KEY: &str = "migrated_from_localstorage";

const MAX_KEY_BYTES: usize = 1024;
const MAX_VALUE_BYTES: usize = 16 * 1024 * 1024;
const MAX_BATCH_OPS: usize = 4096;
const MAX_BATCH_BYTES: usize = 32 * 1024 * 1024;
const MAX_MIGRATE_VALUE_BYTES: usize = 32 * 1024 * 1024;
const MAX_MIGRATE_OPS: usize = 50_000;
const MAX_MIGRATE_BYTES: usize = 128 * 1024 * 1024;
const MAX_TOTAL_KEYS: i64 = 50_000;
const MAX_EVENT_PAYLOAD_BYTES: usize = 256 * 1024;
const APP_STATE_KEY: &str = "agent-ide";
const APP_STATE_GRANULAR_PREFIX: &str = "agent-ide:v2:";

static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

const DELTA_SYNC_WINDOW_REVISIONS: u64 = 256;
const TOMBSTONE_RETENTION_REVISIONS: u64 = 512;
const CHECKPOINT_COMMIT_INTERVAL: u64 = 64;
const CHECKPOINT_WAL_BYTES_THRESHOLD: u64 = 4 * 1024 * 1024;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_CHECKPOINT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClientStorageEntry {
    pub(crate) key: String,
    pub(crate) value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientStorageDamageRecovery {
    pub(crate) backup_restored: bool,
    pub(crate) quarantine_file_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) snapshot_file_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientStorageSnapshot {
    pub(crate) revision: u64,
    pub(crate) migrated: bool,
    pub(crate) entries: Vec<ClientStorageEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) recovered_from_damage: Option<ClientStorageDamageRecovery>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientStorageSync {
    pub(crate) revision: u64,
    pub(crate) mode: &'static str,
    pub(crate) set: Vec<ClientStorageEntry>,
    pub(crate) delete: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientStorageCommitReceipt {
    pub(crate) revision: u64,
    pub(crate) changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientStorageMigrateReceipt {
    pub(crate) migrated: bool,
    pub(crate) revision: u64,
    pub(crate) entries: Vec<ClientStorageEntry>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientStorageChangedEvent {
    source_window_label: String,
    revision: u64,
    reload: bool,
    set: Vec<ClientStorageEntry>,
    delete: Vec<String>,
}

#[derive(Default)]
pub(crate) struct ClientStorageState {
    store: OnceCell<Arc<ClientStorage>>,
}

impl ClientStorageState {
    async fn get_or_open(&self) -> Result<Arc<ClientStorage>, String> {
        self.store
            .get_or_try_init(|| async {
                let path = default_database_path()?;
                let snapshot_dir = crate::app_state_snapshot::snapshot_directory_existing();
                ClientStorage::open_or_recover(&path, snapshot_dir.as_deref())
                    .await
                    .map(Arc::new)
            })
            .await
            .map(Arc::clone)
    }

    fn get_if_open(&self) -> Option<Arc<ClientStorage>> {
        self.store.get().map(Arc::clone)
    }

    #[cfg(test)]
    fn with_store(store: Arc<ClientStorage>) -> Self {
        let cell = OnceCell::new();
        let _ = cell.set(store);
        Self { store: cell }
    }
}

pub(crate) struct ClientStorage {
    pool: SqlitePool,
    db_path: PathBuf,
    revision: AtomicU64,
    commits_since_checkpoint: AtomicU64,
    write_gate: Mutex<()>,
    recovery_notice: std::sync::Mutex<Option<ClientStorageDamageRecovery>>,
}

enum OpenStoreError {
    /// Permanent SQLite file corruption (`SQLITE_CORRUPT`, `SQLITE_NOTADB`,
    /// or failed `PRAGMA quick_check`). Safe to quarantine and rebuild.
    Corrupt(String),
    /// Transient or environmental failure (`SQLITE_BUSY`, `SQLITE_FULL`,
    /// `SQLITE_IOERR`, permissions, symlinks, etc.). Must NEVER move a good file.
    Other(String),
}

fn is_corrupt_sqlite_code(code: &str) -> bool {
    let Ok(numeric) = code.parse::<u32>() else {
        return false;
    };
    let primary = numeric & 0xff;
    // 11 = SQLITE_CORRUPT, 26 = SQLITE_NOTADB.
    // Transient/environmental codes (5 BUSY, 6 LOCKED, 8 READONLY, 10 IOERR,
    // 13 FULL, 14 CANTOPEN, 3 PERM, 7 NOMEM) return false.
    primary == 11 || primary == 26
}

fn is_corrupt_sqlite_error(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(db_err) => {
            if let Some(code) = db_err.code() {
                return is_corrupt_sqlite_code(code.as_ref());
            }
            let message = db_err.message().to_ascii_lowercase();
            message.contains("database disk image is malformed")
                || message.contains("file is not a database")
        }
        _ => false,
    }
}

fn classify_sqlx_open_error(context: &str, error: sqlx::Error) -> OpenStoreError {
    let message = format!("{context}: {error}");
    if is_corrupt_sqlite_error(&error) {
        OpenStoreError::Corrupt(message)
    } else {
        OpenStoreError::Other(message)
    }
}

fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn quarantine_damaged_database(
    db_path: &Path,
) -> Result<(String, Vec<(PathBuf, PathBuf)>), String> {
    let parent = db_path
        .parent()
        .ok_or_else(|| "client_storage_quarantine_parent_missing".to_owned())?;
    let seq = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let quarantine_name = format!(
        "client-state.corrupt-{}-{}-{seq}.sqlite3",
        unix_timestamp_ms(),
        std::process::id(),
    );
    let quarantine_path = parent.join(&quarantine_name);
    // Move the DB and its WAL/SHM sidecars via `replace_file` (which retries
    // Windows ERROR_SHARING_VIOLATION / ERROR_ACCESS_DENIED while SQLite's
    // background worker closes handles). Roll back already-moved files on any
    // partial failure so a retry never opens an empty DB next to stale sidecars.
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let src = if suffix.is_empty() {
            db_path.to_path_buf()
        } else {
            sidecar_path(db_path, suffix)
        };
        let dst = if suffix.is_empty() {
            quarantine_path.clone()
        } else {
            sidecar_path(&quarantine_path, suffix)
        };
        match dure_private_files::replace_file(&src, &dst) {
            Ok(()) => moved.push((src, dst)),
            Err(error) if !suffix.is_empty() && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                for (orig, moved_dst) in moved.into_iter().rev() {
                    let _ = dure_private_files::replace_file(&moved_dst, &orig);
                }
                let label = if suffix.is_empty() {
                    "client_storage_quarantine_rename".to_owned()
                } else {
                    format!("client_storage_quarantine_sidecar{suffix}")
                };
                return Err(format!("{label}: {error}"));
            }
        }
    }
    Ok((quarantine_name, moved))
}

fn restore_quarantined_database(db_path: &Path, moved: Vec<(PathBuf, PathBuf)>) {
    for suffix in ["", "-wal", "-shm"] {
        let fresh = if suffix.is_empty() {
            db_path.to_path_buf()
        } else {
            sidecar_path(db_path, suffix)
        };
        let _ = std::fs::remove_file(fresh);
    }
    for (orig, moved_dst) in moved.into_iter().rev() {
        let _ = dure_private_files::replace_file(&moved_dst, &orig);
    }
}

fn default_database_path() -> Result<PathBuf, String> {
    let channel = crate::app_channel::current()
        .map_err(|error| format!("client_storage_channel: {error}"))?;
    let dir =
        dure_private_files::ensure_owner_subdirectory(&channel.control_dir, CLIENT_STATE_DIR_NAME)
            .map_err(|error| format!("client_storage_dir: {error}"))?;
    Ok(dir.join(CLIENT_STATE_DB_NAME))
}

fn ensure_private_database_file(path: &Path) -> Result<(), String> {
    match dure_private_files::create_private_file(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("client_storage_create: {error}")),
    }
    dure_private_files::assert_owner_regular_file(path)
        .map_err(|error| format!("client_storage_owner: {error}"))
}

fn wal_size_bytes(db_path: &Path) -> u64 {
    std::fs::metadata(sidecar_path(db_path, "-wal"))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err("client_storage_invalid_key".to_owned());
    }
    Ok(())
}

fn validate_batch_with_limits(
    set: &[ClientStorageEntry],
    delete: &[String],
    max_ops: usize,
    max_value_bytes: usize,
    max_batch_bytes: usize,
) -> Result<usize, String> {
    if set.len().saturating_add(delete.len()) > max_ops {
        return Err("client_storage_batch_too_many_ops".to_owned());
    }
    let mut total_bytes: usize = 0;
    for entry in set {
        validate_key(&entry.key)?;
        if entry.value.len() > max_value_bytes {
            return Err("client_storage_value_too_large".to_owned());
        }
        total_bytes = total_bytes
            .saturating_add(entry.key.len())
            .saturating_add(entry.value.len());
    }
    for key in delete {
        validate_key(key)?;
        total_bytes = total_bytes.saturating_add(key.len());
    }
    if total_bytes > max_batch_bytes {
        return Err("client_storage_batch_too_large".to_owned());
    }
    Ok(total_bytes)
}

fn validate_batch(set: &[ClientStorageEntry], delete: &[String]) -> Result<usize, String> {
    validate_batch_with_limits(set, delete, MAX_BATCH_OPS, MAX_VALUE_BYTES, MAX_BATCH_BYTES)
}

fn validate_migrate_batch(entries: &[ClientStorageEntry]) -> Result<usize, String> {
    validate_batch_with_limits(
        entries,
        &[],
        MAX_MIGRATE_OPS,
        MAX_MIGRATE_VALUE_BYTES,
        MAX_MIGRATE_BYTES,
    )
}

fn is_quick_message_url(url: &tauri::Url) -> bool {
    url.query_pairs().any(|(key, _)| key == "quickMessage")
}

fn caller_can_read<R: Runtime>(webview: &Webview<R>) -> bool {
    shows_own_page(webview)
}

fn caller_can_write<R: Runtime>(webview: &Webview<R>) -> bool {
    if !shows_own_page(webview) {
        return false;
    }
    if webview.label() == QUICK_MESSAGE_LABEL {
        return false;
    }
    !webview.url().is_ok_and(|url| is_quick_message_url(&url))
}

impl ClientStorage {
    #[cfg(test)]
    pub(crate) async fn open(path: &Path) -> Result<Self, String> {
        Self::open_raw(path, BUSY_TIMEOUT)
            .await
            .map_err(|error| match error {
                OpenStoreError::Corrupt(msg) | OpenStoreError::Other(msg) => msg,
            })
    }

    pub(crate) async fn open_or_recover(
        path: &Path,
        snapshot_dir: Option<&Path>,
    ) -> Result<Self, String> {
        Self::open_or_recover_with_timeout(path, snapshot_dir, BUSY_TIMEOUT).await
    }

    async fn open_or_recover_with_timeout(
        path: &Path,
        snapshot_dir: Option<&Path>,
        busy_timeout: Duration,
    ) -> Result<Self, String> {
        match Self::open_raw(path, busy_timeout).await {
            Ok(store) => Ok(store),
            Err(OpenStoreError::Other(message)) => Err(message),
            Err(OpenStoreError::Corrupt(reason)) => {
                let restored =
                    snapshot_dir.and_then(crate::app_state_snapshot::read_newest_valid_snapshot_in);
                let (quarantine_file_name, moved) = quarantine_damaged_database(path)?;
                let store = match Self::open_raw(path, busy_timeout).await {
                    Ok(store) => store,
                    Err(error) => {
                        restore_quarantined_database(path, moved);
                        let msg = match error {
                            OpenStoreError::Corrupt(msg) | OpenStoreError::Other(msg) => msg,
                        };
                        return Err(msg);
                    }
                };

                // Keep `migrated` unset so the frontend still imports the remaining
                // non-`agent-ide` keys from WebKit's untouched copy (and `agent-ide`
                // from WebKit only when no valid backup existed in `backups/app-state`).
                let (backup_restored, snapshot_file_name) =
                    if let Some((name, contents)) = restored {
                        let seed_result: Result<(), String> = async {
                            let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.map_err(
                                |error| format!("client_storage_recover_begin: {error}"),
                            )?;
                            sqlx::query(
                                "INSERT INTO client_storage_kv(key, value, updated_revision)
                             VALUES (?1, ?2, 1)
                             ON CONFLICT(key) DO UPDATE SET
                                 value = excluded.value,
                                 updated_revision = 1",
                            )
                            .bind(APP_STATE_KEY)
                            .bind(&contents)
                            .execute(&mut *tx)
                            .await
                            .map_err(|error| format!("client_storage_recover_seed: {error}"))?;
                            write_meta(&mut tx, META_REVISION_KEY, "1").await?;
                            tx.commit().await.map_err(|error| {
                                format!("client_storage_recover_commit: {error}")
                            })?;
                            Ok(())
                        }
                        .await;
                        if let Err(seed_error) = seed_result {
                            store.pool.close().await;
                            restore_quarantined_database(path, moved);
                            return Err(seed_error);
                        }
                        store.revision.store(1, Ordering::Release);
                        store.checkpoint_truncate_locked().await;
                        (true, Some(name))
                    } else {
                        (false, None)
                    };

                eprintln!(
                    "[client_storage] damaged database ({reason}) kept aside at {quarantine_file_name} (backup_restored={backup_restored})"
                );
                *store
                    .recovery_notice
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(ClientStorageDamageRecovery {
                        backup_restored,
                        quarantine_file_name,
                        snapshot_file_name,
                    });
                Ok(store)
            }
        }
    }

    async fn open_raw(path: &Path, busy_timeout: Duration) -> Result<Self, OpenStoreError> {
        ensure_private_database_file(path).map_err(OpenStoreError::Other)?;
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(busy_timeout);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_open", error))?;

        let check_result = async {
            let integrity: String = sqlx::query_scalar("PRAGMA quick_check(1)")
                .fetch_one(&pool)
                .await
                .map_err(|error| classify_sqlx_open_error("client_storage_quick_check", error))?;
            if !integrity.eq_ignore_ascii_case("ok") {
                return Err(OpenStoreError::Corrupt(format!(
                    "client_storage_quick_check_failed: {integrity}"
                )));
            }

            sqlx::query("PRAGMA wal_autocheckpoint = 1000")
                .execute(&pool)
                .await
                .map_err(|error| {
                    classify_sqlx_open_error("client_storage_pragma_autocheckpoint", error)
                })?;
            sqlx::query("PRAGMA journal_size_limit = 8388608")
                .execute(&pool)
                .await
                .map_err(|error| {
                    classify_sqlx_open_error("client_storage_pragma_journal_limit", error)
                })?;

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS client_storage_meta (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )",
            )
            .execute(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_schema_meta", error))?;

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS client_storage_kv (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    updated_revision INTEGER NOT NULL
                )",
            )
            .execute(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_schema_kv", error))?;

            sqlx::query(
                "CREATE INDEX IF NOT EXISTS idx_client_storage_kv_rev
                    ON client_storage_kv(updated_revision)",
            )
            .execute(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_schema_kv_idx", error))?;

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS client_storage_tombstones (
                    key TEXT PRIMARY KEY,
                    deleted_revision INTEGER NOT NULL
                )",
            )
            .execute(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_schema_tombstones", error))?;

            sqlx::query(
                "CREATE INDEX IF NOT EXISTS idx_client_storage_tombstones_rev
                    ON client_storage_tombstones(deleted_revision)",
            )
            .execute(&pool)
            .await
            .map_err(|error| {
                classify_sqlx_open_error("client_storage_schema_tombstones_idx", error)
            })?;

            // Verify every table row and overflow page is readable at startup so
            // mid-file corruption is caught and recovered before `load_all()`.
            let _kv_bytes: i64 = sqlx::query_scalar(
                "SELECT COALESCE(SUM(length(key) + length(value)), 0) FROM client_storage_kv",
            )
            .fetch_one(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_verify_kv", error))?;
            let _meta_bytes: i64 = sqlx::query_scalar(
                "SELECT COALESCE(SUM(length(key) + length(value)), 0) FROM client_storage_meta",
            )
            .fetch_one(&pool)
            .await
            .map_err(|error| classify_sqlx_open_error("client_storage_verify_meta", error))?;

            let revision_raw: Option<String> =
                sqlx::query_scalar("SELECT value FROM client_storage_meta WHERE key = ?1")
                    .bind(META_REVISION_KEY)
                    .fetch_optional(&pool)
                    .await
                    .map_err(|error| {
                        classify_sqlx_open_error("client_storage_read_revision", error)
                    })?;
            Ok(revision_raw
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0))
        }
        .await;

        let revision = match check_result {
            Ok(rev) => rev,
            Err(error) => {
                pool.close().await;
                return Err(error);
            }
        };

        Ok(Self {
            pool,
            db_path: path.to_path_buf(),
            revision: AtomicU64::new(revision),
            commits_since_checkpoint: AtomicU64::new(0),
            write_gate: Mutex::new(()),
            recovery_notice: std::sync::Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) async fn load_all(&self) -> Result<ClientStorageSnapshot, String> {
        self.load_all_with_notice(true).await
    }

    pub(crate) async fn load_all_with_notice(
        &self,
        consume_notice: bool,
    ) -> Result<ClientStorageSnapshot, String> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| format!("client_storage_load_begin: {error}"))?;

        let revision = read_meta_u64(&mut tx, META_REVISION_KEY).await?;
        let migrated = read_meta_str(&mut tx, META_MIGRATED_KEY).await?.as_deref() == Some("1");
        let entries = read_all_entries(&mut tx).await?;
        tx.commit()
            .await
            .map_err(|error| format!("client_storage_load_commit: {error}"))?;

        // While `!migrated`, peek the notice rather than consuming it so a
        // transient frontend error before migration completes (e.g. reload
        // from `<RenderFailure />`) does not lose the recovery notice. Once
        // migration or a subsequent commit succeeds, the notice is cleared.
        let recovered_from_damage = if consume_notice {
            let mut guard = self
                .recovery_notice
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if migrated {
                guard.take()
            } else {
                guard.clone()
            }
        } else {
            None
        };

        Ok(ClientStorageSnapshot {
            revision,
            migrated,
            entries,
            recovered_from_damage,
        })
    }

    pub(crate) async fn sync_since(
        &self,
        since_revision: u64,
    ) -> Result<ClientStorageSync, String> {
        let current = self.revision.load(Ordering::Acquire);
        if since_revision == current {
            return Ok(ClientStorageSync {
                revision: current,
                mode: "noop",
                set: Vec::new(),
                delete: Vec::new(),
            });
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| format!("client_storage_sync_begin: {error}"))?;
        let revision = read_meta_u64(&mut tx, META_REVISION_KEY).await?;
        if since_revision == revision {
            tx.commit()
                .await
                .map_err(|error| format!("client_storage_sync_commit: {error}"))?;
            return Ok(ClientStorageSync {
                revision,
                mode: "noop",
                set: Vec::new(),
                delete: Vec::new(),
            });
        }

        if since_revision > 0
            && since_revision < revision
            && revision.saturating_sub(since_revision) <= DELTA_SYNC_WINDOW_REVISIONS
        {
            let since_i64 = i64::try_from(since_revision).unwrap_or(i64::MAX);
            let set_rows = sqlx::query(
                "SELECT key, value FROM client_storage_kv WHERE updated_revision > ?1 ORDER BY key",
            )
            .bind(since_i64)
            .fetch_all(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_sync_set: {error}"))?;
            let set = set_rows
                .into_iter()
                .map(|row| ClientStorageEntry {
                    key: row.get(0),
                    value: row.get(1),
                })
                .collect();

            let delete_rows = sqlx::query(
                "SELECT key FROM client_storage_tombstones WHERE deleted_revision > ?1 ORDER BY key",
            )
            .bind(since_i64)
            .fetch_all(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_sync_delete: {error}"))?;
            let delete = delete_rows.into_iter().map(|row| row.get(0)).collect();

            tx.commit()
                .await
                .map_err(|error| format!("client_storage_sync_commit: {error}"))?;
            return Ok(ClientStorageSync {
                revision,
                mode: "delta",
                set,
                delete,
            });
        }

        let entries = read_all_entries(&mut tx).await?;
        tx.commit()
            .await
            .map_err(|error| format!("client_storage_sync_commit: {error}"))?;
        Ok(ClientStorageSync {
            revision,
            mode: "full",
            set: entries,
            delete: Vec::new(),
        })
    }

    pub(crate) async fn commit(
        &self,
        set: Vec<ClientStorageEntry>,
        delete: Vec<String>,
    ) -> Result<(u64, Vec<ClientStorageEntry>, Vec<String>, usize), String> {
        let _input_bytes = validate_batch(&set, &delete)?;
        if set.is_empty() && delete.is_empty() {
            return Ok((self.revision.load(Ordering::Acquire), set, delete, 0));
        }

        let _guard = self.write_gate.lock().await;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| format!("client_storage_commit_begin: {error}"))?;

        let current = read_meta_u64(&mut tx, META_REVISION_KEY).await?;
        let next_revision = current.saturating_add(1);
        let next_rev_i64 = i64::try_from(next_revision)
            .map_err(|_| "client_storage_revision_overflow".to_owned())?;

        // Deduplicate `set` (last-write-wins) so each key appears at most once
        // in SQLite and in the broadcast event.
        let mut deduped_sets: Vec<ClientStorageEntry> = Vec::with_capacity(set.len());
        let mut seen_set_keys = HashSet::with_capacity(set.len());
        for entry in set.into_iter().rev() {
            if seen_set_keys.insert(entry.key.clone()) {
                deduped_sets.push(entry);
            }
        }
        deduped_sets.reverse();

        // Track keys being set so a key present in both `delete` and `set` ends up set
        // without a conflicting tombstone.
        let mut effective_deletes = Vec::new();
        let mut seen_delete_keys = HashSet::with_capacity(delete.len());
        for key in &delete {
            if seen_set_keys.contains(key) || !seen_delete_keys.insert(key.as_str()) {
                continue;
            }
            let affected = sqlx::query("DELETE FROM client_storage_kv WHERE key = ?1")
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("client_storage_delete: {error}"))?
                .rows_affected();
            if affected > 0 {
                sqlx::query(
                    "INSERT INTO client_storage_tombstones(key, deleted_revision)
                     VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET deleted_revision = excluded.deleted_revision",
                )
                .bind(key)
                .bind(next_rev_i64)
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("client_storage_tombstone: {error}"))?;
                effective_deletes.push(key.clone());
            }
        }

        let mut effective_sets = Vec::new();
        for entry in deduped_sets {
            let existing: Option<String> =
                sqlx::query_scalar("SELECT value FROM client_storage_kv WHERE key = ?1")
                    .bind(&entry.key)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|error| format!("client_storage_read_existing: {error}"))?;
            if existing.as_deref() == Some(entry.value.as_str()) {
                continue;
            }
            sqlx::query(
                "INSERT INTO client_storage_kv(key, value, updated_revision)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value = excluded.value,
                     updated_revision = excluded.updated_revision",
            )
            .bind(&entry.key)
            .bind(&entry.value)
            .bind(next_rev_i64)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_upsert: {error}"))?;
            sqlx::query("DELETE FROM client_storage_tombstones WHERE key = ?1")
                .bind(&entry.key)
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("client_storage_clear_tombstone: {error}"))?;
            effective_sets.push(entry);
        }

        if effective_sets.is_empty() && effective_deletes.is_empty() {
            tx.rollback()
                .await
                .map_err(|error| format!("client_storage_noop_rollback: {error}"))?;
            return Ok((current, effective_sets, effective_deletes, 0));
        }

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_storage_kv")
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_count: {error}"))?;
        if count > MAX_TOTAL_KEYS {
            return Err("client_storage_key_limit_exceeded".to_owned());
        }

        write_meta(&mut tx, META_REVISION_KEY, &next_revision.to_string()).await?;
        let prune_before = next_revision.saturating_sub(TOMBSTONE_RETENTION_REVISIONS);
        if prune_before > 0 {
            let prune_i64 = i64::try_from(prune_before).unwrap_or(i64::MAX);
            sqlx::query("DELETE FROM client_storage_tombstones WHERE deleted_revision <= ?1")
                .bind(prune_i64)
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("client_storage_prune_tombstones: {error}"))?;
        }

        tx.commit()
            .await
            .map_err(|error| format!("client_storage_commit: {error}"))?;
        self.revision.store(next_revision, Ordering::Release);
        // Once a writable window starts committing (e.g. backup restored while
        // WebKit was unreadable), the recovery notice has already been shown.
        self.recovery_notice
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();

        let commits = self.commits_since_checkpoint.fetch_add(1, Ordering::AcqRel) + 1;
        if commits >= CHECKPOINT_COMMIT_INTERVAL
            || wal_size_bytes(&self.db_path) >= CHECKPOINT_WAL_BYTES_THRESHOLD
        {
            self.checkpoint_truncate_locked().await;
        }

        let effective_bytes = effective_sets
            .iter()
            .fold(0usize, |acc, item| {
                acc.saturating_add(item.key.len())
                    .saturating_add(item.value.len())
            })
            .saturating_add(
                effective_deletes
                    .iter()
                    .fold(0usize, |acc, key| acc.saturating_add(key.len())),
            );

        Ok((
            next_revision,
            effective_sets,
            effective_deletes,
            effective_bytes,
        ))
    }

    pub(crate) async fn migrate_from_webview(
        &self,
        entries: Vec<ClientStorageEntry>,
    ) -> Result<ClientStorageMigrateReceipt, String> {
        validate_migrate_batch(&entries)?;
        let _guard = self.write_gate.lock().await;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| format!("client_storage_migrate_begin: {error}"))?;

        let already = read_meta_str(&mut tx, META_MIGRATED_KEY).await?.as_deref() == Some("1");
        if already {
            let revision = read_meta_u64(&mut tx, META_REVISION_KEY).await?;
            let current_entries = read_all_entries(&mut tx).await?;
            tx.commit()
                .await
                .map_err(|error| format!("client_storage_migrate_read_commit: {error}"))?;
            return Ok(ClientStorageMigrateReceipt {
                migrated: false,
                revision,
                entries: current_entries,
            });
        }

        let current = read_meta_u64(&mut tx, META_REVISION_KEY).await?;
        let next_revision = current.saturating_add(1);
        let next_rev_i64 = i64::try_from(next_revision)
            .map_err(|_| "client_storage_revision_overflow".to_owned())?;

        // If `backups/app-state` already seeded `agent-ide` after database damage,
        // keep that newer copy ahead of any older WebKit `agent-ide` while still
        // importing the remaining non-`agent-ide` keys from WebKit.
        let has_existing_app_state: i64 = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM client_storage_kv
                WHERE key = ?1 OR key GLOB 'agent-ide:v2:*'
            )",
        )
        .bind(APP_STATE_KEY)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("client_storage_migrate_check_app: {error}"))?;

        for entry in entries {
            if has_existing_app_state != 0
                && (entry.key == APP_STATE_KEY || entry.key.starts_with(APP_STATE_GRANULAR_PREFIX))
            {
                continue;
            }
            sqlx::query(
                "INSERT INTO client_storage_kv(key, value, updated_revision)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO NOTHING",
            )
            .bind(&entry.key)
            .bind(&entry.value)
            .bind(next_rev_i64)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_migrate_upsert: {error}"))?;
        }

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM client_storage_kv")
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("client_storage_migrate_count: {error}"))?;
        if count > MAX_TOTAL_KEYS {
            return Err("client_storage_key_limit_exceeded".to_owned());
        }

        write_meta(&mut tx, META_MIGRATED_KEY, "1").await?;
        write_meta(&mut tx, META_REVISION_KEY, &next_revision.to_string()).await?;
        let all_entries = read_all_entries(&mut tx).await?;
        tx.commit()
            .await
            .map_err(|error| format!("client_storage_migrate_commit: {error}"))?;
        self.revision.store(next_revision, Ordering::Release);
        self.recovery_notice
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.checkpoint_truncate_locked().await;

        Ok(ClientStorageMigrateReceipt {
            migrated: true,
            revision: next_revision,
            entries: all_entries,
        })
    }

    async fn checkpoint_truncate_locked(&self) {
        if let Ok(row) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_one(&self.pool)
            .await
        {
            let busy: i64 = row.try_get(0).unwrap_or(1);
            if busy == 0 {
                self.commits_since_checkpoint.store(0, Ordering::Release);
            }
        }
    }

    pub(crate) async fn close(&self) {
        let _guard = self.write_gate.lock().await;
        self.checkpoint_truncate_locked().await;
        self.pool.close().await;
    }
}

async fn read_meta_str(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &str,
) -> Result<Option<String>, String> {
    sqlx::query_scalar("SELECT value FROM client_storage_meta WHERE key = ?1")
        .bind(key)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| format!("client_storage_meta_read: {error}"))
}

async fn read_meta_u64(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &str,
) -> Result<u64, String> {
    Ok(read_meta_str(tx, key)
        .await?
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0))
}

async fn write_meta(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &str,
    value: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO client_storage_meta(key, value)
         VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("client_storage_meta_write: {error}"))?;
    Ok(())
}

async fn read_all_entries(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<Vec<ClientStorageEntry>, String> {
    let rows = sqlx::query("SELECT key, value FROM client_storage_kv ORDER BY key")
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| format!("client_storage_read_all: {error}"))?;
    Ok(rows
        .into_iter()
        .map(|row| ClientStorageEntry {
            key: row.get(0),
            value: row.get(1),
        })
        .collect())
}

#[tauri::command]
pub(crate) async fn client_storage_load_all<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, ClientStorageState>,
) -> Result<ClientStorageSnapshot, String> {
    if !caller_can_read(&webview) {
        return Err("client_storage_own_page_required".to_owned());
    }
    let store = state.get_or_open().await?;
    store.load_all_with_notice(caller_can_write(&webview)).await
}

#[tauri::command]
pub(crate) async fn client_storage_sync_since<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, ClientStorageState>,
    since_revision: u64,
) -> Result<ClientStorageSync, String> {
    if !caller_can_read(&webview) {
        return Err("client_storage_own_page_required".to_owned());
    }
    let store = state.get_or_open().await?;
    store.sync_since(since_revision).await
}

#[tauri::command]
pub(crate) async fn client_storage_commit<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, ClientStorageState>,
    set: Vec<ClientStorageEntry>,
    delete: Vec<String>,
) -> Result<ClientStorageCommitReceipt, String> {
    if !caller_can_write(&webview) {
        return Err("client_storage_writable_window_required".to_owned());
    }
    let store = state.get_or_open().await?;
    let (revision, effective_sets, effective_deletes, total_bytes) =
        store.commit(set, delete).await?;
    let changed = !effective_sets.is_empty() || !effective_deletes.is_empty();
    if changed {
        let reload = total_bytes > MAX_EVENT_PAYLOAD_BYTES;
        let payload = ClientStorageChangedEvent {
            source_window_label: webview.label().to_owned(),
            revision,
            reload,
            set: if reload { Vec::new() } else { effective_sets },
            delete: if reload {
                Vec::new()
            } else {
                effective_deletes
            },
        };
        let _ = webview
            .app_handle()
            .emit(CLIENT_STORAGE_CHANGED_EVENT, payload);
    }
    Ok(ClientStorageCommitReceipt { revision, changed })
}

#[tauri::command]
pub(crate) async fn client_storage_migrate_from_webview<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, ClientStorageState>,
    entries: Vec<ClientStorageEntry>,
) -> Result<ClientStorageMigrateReceipt, String> {
    if !caller_can_write(&webview) {
        return Err("client_storage_writable_window_required".to_owned());
    }
    let store = state.get_or_open().await?;
    let receipt = store.migrate_from_webview(entries).await?;
    if receipt.migrated {
        let _ = webview.app_handle().emit(
            CLIENT_STORAGE_CHANGED_EVENT,
            ClientStorageChangedEvent {
                source_window_label: webview.label().to_owned(),
                revision: receipt.revision,
                reload: true,
                set: Vec::new(),
                delete: Vec::new(),
            },
        );
    }
    Ok(receipt)
}

pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.manage(ClientStorageState::default())
}

pub(crate) fn shutdown<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<ClientStorageState>() else {
        return;
    };
    let Some(store) = state.get_if_open() else {
        return;
    };
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(SHUTDOWN_CHECKPOINT_TIMEOUT, store.close()).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, value: &str) -> ClientStorageEntry {
        ClientStorageEntry {
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    #[tokio::test]
    async fn commits_atomically_and_serves_noop_delta_and_full_syncs() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join(CLIENT_STATE_DB_NAME);
        let store = ClientStorage::open(&db_path).await.unwrap();

        let initial = store.load_all().await.unwrap();
        assert_eq!(initial.revision, 0);
        assert!(!initial.migrated);
        assert!(initial.entries.is_empty());

        let (r1, sets, deletes, _) = store
            .commit(
                vec![entry("k1", "v1"), entry("k2", "v2")],
                vec!["missing".to_owned()],
            )
            .await
            .unwrap();
        assert_eq!(r1, 1);
        assert_eq!(sets.len(), 2);
        assert!(deletes.is_empty());

        // Identical write is a no-op and does not advance revision.
        let (r_noop, noop_sets, noop_deletes, _) = store
            .commit(vec![entry("k1", "v1")], Vec::new())
            .await
            .unwrap();
        assert_eq!(r_noop, 1);
        assert!(noop_sets.is_empty());
        assert!(noop_deletes.is_empty());

        // Sync at current revision returns noop.
        let sync_noop = store.sync_since(1).await.unwrap();
        assert_eq!(sync_noop.mode, "noop");
        assert_eq!(sync_noop.revision, 1);

        // Update k1 and delete k2 in one atomic transaction.
        let (r2, _, _, _) = store
            .commit(vec![entry("k1", "v1-next")], vec!["k2".to_owned()])
            .await
            .unwrap();
        assert_eq!(r2, 2);

        let delta = store.sync_since(1).await.unwrap();
        assert_eq!(delta.mode, "delta");
        assert_eq!(delta.revision, 2);
        assert_eq!(delta.set, vec![entry("k1", "v1-next")]);
        assert_eq!(delta.delete, vec!["k2".to_owned()]);

        // Same key in both `set` and `delete` ends up set with no tombstone.
        let (r3, s3, d3, _) = store
            .commit(vec![entry("k1", "v1-again")], vec!["k1".to_owned()])
            .await
            .unwrap();
        assert_eq!(r3, 3);
        assert_eq!(s3, vec![entry("k1", "v1-again")]);
        assert!(d3.is_empty());

        // sync_since(0) always serves a full snapshot so pre-migration peers drop stale keys.
        let from_zero = store.sync_since(0).await.unwrap();
        assert_eq!(from_zero.mode, "full");
        assert_eq!(from_zero.revision, 3);
        assert_eq!(from_zero.set, vec![entry("k1", "v1-again")]);

        // Re-opening persists all committed entries across app restarts.
        store.close().await;
        let reopened = ClientStorage::open(&db_path).await.unwrap();
        let loaded = reopened.load_all().await.unwrap();
        assert_eq!(loaded.revision, 3);
        assert_eq!(loaded.entries, vec![entry("k1", "v1-again")]);
        reopened.close().await;
    }

    #[tokio::test]
    async fn migration_is_atomic_and_idempotent_across_concurrent_callers() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join(CLIENT_STATE_DB_NAME);
        let store = Arc::new(ClientStorage::open(&db_path).await.unwrap());

        let s1 = Arc::clone(&store);
        let s2 = Arc::clone(&store);
        let (a, b) = tokio::join!(
            async move {
                s1.migrate_from_webview(vec![entry("agent-ide:v2:meta", r#"{"winner":"a"}"#)])
                    .await
                    .unwrap()
            },
            async move {
                s2.migrate_from_webview(vec![entry("agent-ide:v2:meta", r#"{"winner":"b"}"#)])
                    .await
                    .unwrap()
            }
        );

        // Exactly one caller performs migration; both observe the winning data.
        assert_ne!(a.migrated, b.migrated);
        assert_eq!(a.revision, 1);
        assert_eq!(b.revision, 1);
        assert_eq!(a.entries, b.entries);
        assert_eq!(a.entries.len(), 1);
        store.close().await;
    }

    #[tokio::test]
    async fn keeps_wal_bounded_and_truncates_across_thousands_of_commits() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join(CLIENT_STATE_DB_NAME);
        let store = ClientStorage::open(&db_path).await.unwrap();

        let payload = "x".repeat(16 * 1024);
        let mut max_wal_bytes: u64 = 0;
        // 1,024 commits * 16 KB = ~16 MB written; WAL must stay bounded by checkpointing.
        for i in 0..1024u64 {
            let key = format!("agent-ide:v2:agent:a-{}", i % 100);
            let value = format!("{{\"seq\":{i},\"pad\":\"{payload}\"}}");
            store
                .commit(vec![entry(&key, &value)], Vec::new())
                .await
                .unwrap();
            let wal = wal_size_bytes(&db_path);
            if wal > max_wal_bytes {
                max_wal_bytes = wal;
            }
        }
        // Multiple of CHECKPOINT_COMMIT_INTERVAL (64): latest commit truncated WAL to 0.
        assert_eq!(wal_size_bytes(&db_path), 0);
        assert!(
            max_wal_bytes < 8 * 1024 * 1024,
            "WAL grew unexpectedly large: {max_wal_bytes} bytes"
        );

        // After > DELTA_SYNC_WINDOW_REVISIONS commits, sync_since(1) falls back to full.
        let full = store.sync_since(1).await.unwrap();
        assert_eq!(full.mode, "full");
        assert_eq!(full.revision, 1024);
        assert_eq!(full.set.len(), 100);
        store.close().await;
    }

    #[tokio::test]
    async fn creates_database_owner_only_and_rejects_invalid_inputs_and_quick_message_url() {
        let dir = tempfile::tempdir().unwrap();
        let db_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), CLIENT_STATE_DIR_NAME)
                .unwrap();
        let db_path = db_dir.join(CLIENT_STATE_DB_NAME);
        let store = ClientStorage::open(&db_path).await.unwrap();
        assert!(dure_private_files::Entry::at(&db_path)
            .unwrap()
            .owner_only());

        assert!(store
            .commit(vec![entry("", "v")], Vec::new())
            .await
            .is_err());
        assert!(store
            .commit(vec![entry(&"k".repeat(MAX_KEY_BYTES + 1), "v")], Vec::new())
            .await
            .is_err());
        assert!(store
            .commit(
                (0..=MAX_BATCH_OPS)
                    .map(|i| entry(&format!("k-{i}"), "v"))
                    .collect(),
                Vec::new(),
            )
            .await
            .is_err());
        assert!(is_quick_message_url(
            &tauri::Url::parse("tauri://localhost/index.html?quickMessage=1").unwrap()
        ));
        assert!(is_quick_message_url(
            &tauri::Url::parse("tauri://localhost/index.html?quick%4dessage=1").unwrap()
        ));
        assert!(!is_quick_message_url(
            &tauri::Url::parse("tauri://localhost/index.html?desktop=desk-1").unwrap()
        ));

        #[cfg(unix)]
        {
            let link_path = db_dir.join("linked.sqlite3");
            std::os::unix::fs::symlink(&db_path, &link_path).unwrap();
            assert!(ClientStorage::open(&link_path).await.is_err());
        }
        store.close().await;
    }

    #[test]
    fn enforces_own_page_and_quick_message_read_only_command_boundaries() {
        use crate::full_window::test_support::{self, answer, invoke_from, window};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let db_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), CLIENT_STATE_DIR_NAME)
                .unwrap();
        let db_path = db_dir.join(CLIENT_STATE_DB_NAME);
        let store =
            Arc::new(tauri::async_runtime::block_on(ClientStorage::open(&db_path)).unwrap());

        let app = test_support::app(
            tauri::test::mock_builder()
                .manage(ClientStorageState::with_store(Arc::clone(&store)))
                .invoke_handler(tauri::generate_handler![
                    client_storage_load_all,
                    client_storage_sync_since,
                    client_storage_commit,
                    client_storage_migrate_from_webview,
                ]),
        );
        let main = app.get_webview_window("main").expect("main window");
        let quick = window(&app, QUICK_MESSAGE_LABEL);

        // External origins are rejected on all 4 commands.
        let external = "https://evil.example/index.html";
        assert!(invoke_from(&main, external, "client_storage_load_all", json!({})).is_err());
        assert!(invoke_from(
            &main,
            external,
            "client_storage_sync_since",
            json!({ "sinceRevision": 0 })
        )
        .is_err());
        assert!(invoke_from(
            &main,
            external,
            "client_storage_commit",
            json!({ "set": [], "delete": [] })
        )
        .is_err());
        assert!(invoke_from(
            &main,
            external,
            "client_storage_migrate_from_webview",
            json!({ "entries": [] })
        )
        .is_err());

        // Main window can commit and receive changed=true, then no-op with changed=false.
        let first = answer(
            &main,
            "client_storage_commit",
            json!({ "set": [{ "key": "k", "value": "v1" }], "delete": [] }),
        )
        .unwrap();
        assert_eq!(first["revision"], 1);
        assert_eq!(first["changed"], true);

        let noop = answer(
            &main,
            "client_storage_commit",
            json!({ "set": [{ "key": "k", "value": "v1" }], "delete": [] }),
        )
        .unwrap();
        assert_eq!(noop["revision"], 1);
        assert_eq!(noop["changed"], false);

        // Quick-message window can read/sync, but cannot commit or migrate.
        let quick_loaded = answer(&quick, "client_storage_load_all", json!({})).unwrap();
        assert_eq!(quick_loaded["revision"], 1);
        assert!(answer(
            &quick,
            "client_storage_sync_since",
            json!({ "sinceRevision": 1 })
        )
        .is_ok());
        assert!(answer(
            &quick,
            "client_storage_commit",
            json!({ "set": [{ "key": "k", "value": "v2" }], "delete": [] }),
        )
        .is_err());
        assert!(answer(
            &quick,
            "client_storage_migrate_from_webview",
            json!({ "entries": [] }),
        )
        .is_err());

        tauri::async_runtime::block_on(store.close());
    }

    #[tokio::test]
    async fn recovers_damaged_database_without_deleting_it_and_restores_newest_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let db_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), CLIENT_STATE_DIR_NAME)
                .unwrap();
        let backup_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), "backups-app-state").unwrap();
        let db_path = db_dir.join(CLIENT_STATE_DB_NAME);

        // Write two owner-only snapshots; the newer one must win over both the older
        // backup and any weeks-old legacy WebKit `agent-ide` copy.
        let older_json = r#"{"version":16,"state":{"agents":[{"id":"old"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        let newer_json = r#"{"version":16,"state":{"agents":[{"id":"newest-agent"}],"accounts":[],"projects":[],"layouts":{"desk-1":{"panels":{}}}}}"#;
        let older_path = backup_dir.join("agent-ide-1000.json");
        let newer_path = backup_dir.join("agent-ide-2000.json");
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &older_path,
            older_json.as_bytes(),
            0o600,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &newer_path,
            newer_json.as_bytes(),
            0o600,
        )
        .unwrap();

        // Verify `quarantine_damaged_database` moves the DB and its `-wal`/`-shm`
        // sidecars together without deleting any of them.
        let sidecar_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), "sidecar-quarantine")
                .unwrap();
        let sidecar_db = sidecar_dir.join(CLIENT_STATE_DB_NAME);
        let corrupt_wal = b"corrupt wal sidecar bytes";
        let corrupt_shm = b"corrupt shm sidecar bytes";
        crate::managed_hooks::write_owner_only_file(
            &sidecar_dir,
            &sidecar_db,
            b"corrupt-db",
            0o600,
        )
        .unwrap();
        crate::managed_hooks::write_owner_only_file(
            &sidecar_dir,
            &sidecar_path(&sidecar_db, "-wal"),
            corrupt_wal,
            0o600,
        )
        .unwrap();
        crate::managed_hooks::write_owner_only_file(
            &sidecar_dir,
            &sidecar_path(&sidecar_db, "-shm"),
            corrupt_shm,
            0o600,
        )
        .unwrap();
        let (sidecar_q_name, _) = quarantine_damaged_database(&sidecar_db).unwrap();
        let sidecar_q_path = sidecar_dir.join(&sidecar_q_name);
        assert_eq!(std::fs::read(&sidecar_q_path).unwrap(), b"corrupt-db");
        assert_eq!(
            std::fs::read(sidecar_path(&sidecar_q_path, "-wal")).unwrap(),
            corrupt_wal
        );
        assert_eq!(
            std::fs::read(sidecar_path(&sidecar_q_path, "-shm")).unwrap(),
            corrupt_shm
        );
        assert!(!sidecar_db.exists());
        assert!(!sidecar_path(&sidecar_db, "-wal").exists());
        assert!(!sidecar_path(&sidecar_db, "-shm").exists());

        // Corrupt database file (non-SQLite garbage): must be set aside intact
        // and rebuilt from the newest valid `backups/app-state` snapshot.
        let corrupt_bytes = b"not a valid sqlite database payload - keep me intact";
        crate::managed_hooks::write_owner_only_file(&db_dir, &db_path, corrupt_bytes, 0o600)
            .unwrap();

        let recovered = ClientStorage::open_or_recover(&db_path, Some(&backup_dir))
            .await
            .unwrap();
        // A read-only window (`consume_notice = false`, e.g. quick-message) must
        // neither receive nor clear the pending recovery notice.
        let readonly_snapshot = recovered.load_all_with_notice(false).await.unwrap();
        assert!(readonly_snapshot.recovered_from_damage.is_none());

        let snapshot = recovered.load_all().await.unwrap();
        // `migrated` stays false so the untouched WebKit store can still supply the rest.
        assert!(!snapshot.migrated);
        assert_eq!(snapshot.entries, vec![entry(APP_STATE_KEY, newer_json)]);
        let notice = snapshot
            .recovered_from_damage
            .expect("recovery notice must be reported");
        assert!(notice.backup_restored);
        assert_eq!(
            notice.snapshot_file_name.as_deref(),
            Some("agent-ide-2000.json")
        );

        // Before migration finishes, a retry `load_all()` still carries the notice
        // so reloading after a transient frontend error does not lose it.
        let retry_snapshot = recovered.load_all().await.unwrap();
        assert_eq!(retry_snapshot.recovered_from_damage, Some(notice.clone()));

        // Damaged file was kept aside intact (never deleted).
        let quarantine_path = db_dir.join(&notice.quarantine_file_name);
        assert!(quarantine_path.is_file());
        assert_eq!(std::fs::read(&quarantine_path).unwrap(), corrupt_bytes);

        // Legacy WebKit migration runs next: `backups/app-state` keeps `agent-ide`
        // (ignoring weeks-old WebKit `agent-ide` / `agent-ide:v2:*`), while the
        // remaining legacy keys (such as `agent-ide-stats`) ARE imported.
        let merged = recovered
            .migrate_from_webview(vec![
                entry(
                    APP_STATE_KEY,
                    r#"{"version":16,"state":{"agents":[{"id":"weeks-old"}]}}"#,
                ),
                entry("agent-ide:v2:meta", r#"{"version":16,"state":{}}"#),
                entry("agent-ide-stats", r#"{"agentsStarted":42}"#),
            ])
            .await
            .unwrap();
        assert!(merged.migrated);
        assert_eq!(
            merged.entries,
            vec![
                entry(APP_STATE_KEY, newer_json),
                entry("agent-ide-stats", r#"{"agentsStarted":42}"#),
            ]
        );
        // Once migration finishes, later windows / full resyncs do not re-toast.
        let post_migrate_snapshot = recovered.load_all().await.unwrap();
        assert!(post_migrate_snapshot.recovered_from_damage.is_none());

        // Write a large (>16 KB) value so SQLite allocates overflow pages, then
        // close cleanly so all pages are in the main DB file.
        recovered
            .commit(
                vec![entry("large-overflow", &"x".repeat(20_000))],
                Vec::new(),
            )
            .await
            .unwrap();
        recovered.close().await;

        // Corrupt an overflow page at the tail of the DB file with NO backup in
        // `backups/app-state`: `migrated` stays false so WebKit supplies both
        // `agent-ide` and the rest as fallback.
        let empty_backups =
            dure_private_files::ensure_owner_subdirectory(dir.path(), "empty-backups").unwrap();
        let mut raw_db = std::fs::read(&db_path).unwrap();
        assert!(raw_db.len() >= 16_384);
        let corrupt_start = raw_db.len() - 4096;
        raw_db[corrupt_start..].fill(0xFF);
        std::fs::write(&db_path, &raw_db).unwrap();

        let reset = ClientStorage::open_or_recover(&db_path, Some(&empty_backups))
            .await
            .unwrap();
        let reset_snapshot = reset.load_all().await.unwrap();
        assert!(!reset_snapshot.migrated);
        assert!(reset_snapshot.entries.is_empty());
        let reset_notice = reset_snapshot
            .recovered_from_damage
            .expect("reset recovery notice must be reported");
        assert!(!reset_notice.backup_restored);
        assert!(reset_notice.snapshot_file_name.is_none());
        assert!(db_dir.join(&reset_notice.quarantine_file_name).is_file());

        // With no snapshot backup, WebKit's `agent-ide` fallback IS accepted.
        let fallback = reset
            .migrate_from_webview(vec![
                entry(
                    "agent-ide:v2:meta",
                    r#"{"version":16,"state":{"fallback":true}}"#,
                ),
                entry("agent-ide-stats", r#"{"agentsStarted":7}"#),
            ])
            .await
            .unwrap();
        assert!(fallback.migrated);
        assert_eq!(fallback.entries.len(), 2);
        reset.close().await;
    }

    #[tokio::test]
    async fn does_not_set_aside_healthy_database_on_transient_busy_or_full_errors() {
        // Error code classification: transient/environmental errors are NEVER treated as corruption.
        assert!(is_corrupt_sqlite_code("11")); // SQLITE_CORRUPT
        assert!(is_corrupt_sqlite_code("267")); // SQLITE_CORRUPT_VTAB (primary 11)
        assert!(is_corrupt_sqlite_code("26")); // SQLITE_NOTADB
        assert!(!is_corrupt_sqlite_code("5")); // SQLITE_BUSY
        assert!(!is_corrupt_sqlite_code("6")); // SQLITE_LOCKED
        assert!(!is_corrupt_sqlite_code("13")); // SQLITE_FULL
        assert!(!is_corrupt_sqlite_code("10")); // SQLITE_IOERR
        assert!(!is_corrupt_sqlite_code("8")); // SQLITE_READONLY
        assert!(!is_corrupt_sqlite_code("14")); // SQLITE_CANTOPEN

        let dir = tempfile::tempdir().unwrap();
        let db_dir =
            dure_private_files::ensure_owner_subdirectory(dir.path(), CLIENT_STATE_DIR_NAME)
                .unwrap();
        let db_path = db_dir.join(CLIENT_STATE_DB_NAME);

        // Create a healthy populated DB first.
        let initial = ClientStorage::open(&db_path).await.unwrap();
        initial
            .commit(vec![entry("precious", "must-survive")], Vec::new())
            .await
            .unwrap();
        initial.close().await;

        // Hold an exclusive SQLite lock (`locking_mode = EXCLUSIVE`) from another
        // connection so opening hits `SQLITE_BUSY` even in WAL mode.
        let locker_opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .busy_timeout(Duration::from_secs(5));
        let locker = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(locker_opts)
            .await
            .unwrap();
        sqlx::query("PRAGMA locking_mode = EXCLUSIVE")
            .execute(&locker)
            .await
            .unwrap();
        let mut exclusive_tx = locker.begin_with("BEGIN EXCLUSIVE").await.unwrap();
        sqlx::query("INSERT INTO client_storage_meta(key, value) VALUES ('lock_probe', '1')")
            .execute(&mut *exclusive_tx)
            .await
            .unwrap();

        let busy_result =
            ClientStorage::open_or_recover_with_timeout(&db_path, None, Duration::from_millis(50))
                .await;
        let busy_err = busy_result
            .err()
            .expect("expected SQLITE_BUSY error while exclusively locked");
        assert!(
            busy_err.to_ascii_lowercase().contains("locked")
                || busy_err.to_ascii_lowercase().contains("busy"),
            "unexpected error while exclusively locked: {busy_err}"
        );

        // Good database must NOT have been quarantined or touched.
        let quarantined: Vec<_> = std::fs::read_dir(&db_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("client-state.corrupt-")
            })
            .collect();
        assert!(
            quarantined.is_empty(),
            "healthy DB was quarantined on SQLITE_BUSY: {quarantined:?}"
        );

        // Release lock and confirm original database opens cleanly with all data intact.
        exclusive_tx.rollback().await.unwrap();
        locker.close().await;

        let reopened = ClientStorage::open_or_recover(&db_path, None)
            .await
            .unwrap();
        let loaded = reopened.load_all().await.unwrap();
        assert!(loaded.recovered_from_damage.is_none());
        assert_eq!(loaded.entries, vec![entry("precious", "must-survive")]);
        reopened.close().await;

        // A symlink at the database path is an ownership/security failure, NOT
        // corruption, so `open_or_recover` must refuse without quarantining it.
        #[cfg(unix)]
        {
            let link_dir =
                dure_private_files::ensure_owner_subdirectory(dir.path(), "symlink-check").unwrap();
            let link_path = link_dir.join(CLIENT_STATE_DB_NAME);
            std::os::unix::fs::symlink(&db_path, &link_path).unwrap();
            assert!(ClientStorage::open_or_recover(&link_path, None)
                .await
                .is_err());
            assert!(link_path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink());
        }
    }
}
