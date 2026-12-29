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
use std::time::Duration;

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
pub(crate) struct ClientStorageSnapshot {
    pub(crate) revision: u64,
    pub(crate) migrated: bool,
    pub(crate) entries: Vec<ClientStorageEntry>,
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
                ClientStorage::open(&path).await.map(Arc::new)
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

fn wal_path_for(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push("-wal");
    PathBuf::from(os)
}

fn wal_size_bytes(db_path: &Path) -> u64 {
    std::fs::metadata(wal_path_for(db_path))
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
    pub(crate) async fn open(path: &Path) -> Result<Self, String> {
        ensure_private_database_file(path)?;
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(BUSY_TIMEOUT);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(|error| format!("client_storage_open: {error}"))?;

        sqlx::query("PRAGMA wal_autocheckpoint = 1000")
            .execute(&pool)
            .await
            .map_err(|error| format!("client_storage_pragma_autocheckpoint: {error}"))?;
        sqlx::query("PRAGMA journal_size_limit = 8388608")
            .execute(&pool)
            .await
            .map_err(|error| format!("client_storage_pragma_journal_limit: {error}"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS client_storage_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .map_err(|error| format!("client_storage_schema_meta: {error}"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS client_storage_kv (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_revision INTEGER NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .map_err(|error| format!("client_storage_schema_kv: {error}"))?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_client_storage_kv_rev
                ON client_storage_kv(updated_revision)",
        )
        .execute(&pool)
        .await
        .map_err(|error| format!("client_storage_schema_kv_idx: {error}"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS client_storage_tombstones (
                key TEXT PRIMARY KEY,
                deleted_revision INTEGER NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .map_err(|error| format!("client_storage_schema_tombstones: {error}"))?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_client_storage_tombstones_rev
                ON client_storage_tombstones(deleted_revision)",
        )
        .execute(&pool)
        .await
        .map_err(|error| format!("client_storage_schema_tombstones_idx: {error}"))?;

        let revision_raw: Option<String> =
            sqlx::query_scalar("SELECT value FROM client_storage_meta WHERE key = ?1")
                .bind(META_REVISION_KEY)
                .fetch_optional(&pool)
                .await
                .map_err(|error| format!("client_storage_read_revision: {error}"))?;
        let revision = revision_raw
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);

        Ok(Self {
            pool,
            db_path: path.to_path_buf(),
            revision: AtomicU64::new(revision),
            commits_since_checkpoint: AtomicU64::new(0),
            write_gate: Mutex::new(()),
        })
    }

    pub(crate) async fn load_all(&self) -> Result<ClientStorageSnapshot, String> {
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

        Ok(ClientStorageSnapshot {
            revision,
            migrated,
            entries,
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

        for entry in entries {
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
    store.load_all().await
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
}
