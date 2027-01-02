//! Private owner-only per-project account set records (#4643, #3734).
//!
//! Stored in the backend's Dure home at
//! `<dure_home>/project-accounts/<sha256_hex(project_id)>.json`, one file per
//! project. A damaged record holds up only that project and never affects
//! other projects. Removing a project from the project catalog leaves its
//! record intact so re-adding the project restores its set.
//!
//! Locally, only the desktop app's main window writes these files; the local
//! backend only reads them. On a remote SSH server, the backend writes them
//! only on a request signed by the app's key (`project_accounts.signed.v1`).

use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dure_app::{
    AccountKeepRecordV1, AgentIdV1, ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1,
    ProjectIdV1, ProviderIdV1,
};
use dure_private_files::{
    Entry, assert_owner_directory, ensure_owner_subdirectory, open_without_following, replace_file,
    sync_folder,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const KEEPS: &str = "account-keeps";
const DIRECTORY_NAME: &str = "project-accounts";
const PERMITS_DIRECTORY_NAME: &str = "project-accounts-permits";
/// Upper bound for a single project's account set file (256 entries fit well
/// within 64 KiB).
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_PERMIT_BYTES: u64 = 8 * 1024;
/// Maximum lifetime for a local one-time manual-move permit (5 minutes).
pub const MANUAL_MOVE_PERMIT_TTL_MS: i64 = 5 * 60 * 1000;
const MANUAL_MOVE_CLOCK_SKEW_MS: i64 = 60 * 1000;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectAccountsStorageErrorV1 {
    /// An existing record file (or its directory) could not be read or failed
    /// validation/permission checks. Callers must fail closed for this project.
    Unreadable(String),
    /// The record supplied for writing is invalid.
    Invalid(String),
    /// Writing or clearing the private file failed.
    WriteFailed(String),
}

impl std::fmt::Display for ProjectAccountsStorageErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(f, "project account set is unreadable: {reason}"),
            Self::Invalid(reason) => write!(f, "project account set is invalid: {reason}"),
            Self::WriteFailed(reason) => {
                write!(f, "could not write project account set: {reason}")
            }
        }
    }
}

impl std::error::Error for ProjectAccountsStorageErrorV1 {}

/// One entry in [`list_project_accounts`]: either a valid record or a damaged
/// record file whose failure must not hide other projects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectAccountsUnreadableFileV1 {
    pub file_name: String,
    pub error: String,
}

/// Directory storing private per-project account set records inside `dure_home`.
#[must_use]
pub fn project_accounts_dir(dure_home: &Path) -> PathBuf {
    dure_home.join(DIRECTORY_NAME)
}

/// Canonical filename `<sha256_hex(project_id)>.json` for `project_id`.
/// Hashing avoids path traversal, case-insensitive collisions, and Windows
/// reserved device names.
#[must_use]
pub fn project_accounts_path(dure_home: &Path, project_id: &ProjectIdV1) -> PathBuf {
    let digest = Sha256::digest(project_id.as_str().as_bytes());
    project_accounts_dir(dure_home).join(format!("{digest:x}.json"))
}

/// Fast check for either kind of private account restriction under `dure_home`.
///
/// - `Ok(false)`: both directories are absent or private and empty. Callers can return `Unrestricted`
///   immediately without walking parent spawn chains.
/// - `Ok(true)`: at least one entry exists in the private directory.
/// - `Err(Unreadable(_))`: the folder path is a symlink, not a directory, not
///   owner-only, or cannot be read. Callers must fail closed.
pub fn has_any_project_accounts(dure_home: &Path) -> Result<bool, ProjectAccountsStorageErrorV1> {
    let sets = has_records(&project_accounts_dir(dure_home))?;
    Ok(has_records(&dure_home.join(KEEPS))? || sets)
}

fn has_records(dir: &Path) -> Result<bool, ProjectAccountsStorageErrorV1> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProjectAccountsStorageErrorV1::Unreadable(
                    "account record path is not a private directory".into(),
                ));
            }
            assert_owner_directory(dir)
                .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(ProjectAccountsStorageErrorV1::Unreadable(error.to_string())),
    }
    let mut entries = fs::read_dir(dir)
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    Ok(entries.next().is_some())
}

/// Reads the private account set record for `project_id`.
///
/// - `Ok(None)`: no record file exists (project is unrestricted).
/// - `Ok(Some(record))`: record exists and passed all validation, permission,
///   and `project_id` checks. An empty `record.accounts` means NO account is
///   allowed.
/// - `Err(Unreadable(_))`: directory or file exists but is unreadable,
///   corrupt, oversized, a symlink, open to other accounts, or names a
///   different `project_id`. Callers must refuse automatic choices for this
///   project (fail closed).
pub fn read_project_accounts(
    dure_home: &Path,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, ProjectAccountsStorageErrorV1> {
    let dir = project_accounts_dir(dure_home);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProjectAccountsStorageErrorV1::Unreadable(
                    "project-accounts path is not a private directory".into(),
                ));
            }
            assert_owner_directory(&dir)
                .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ProjectAccountsStorageErrorV1::Unreadable(error.to_string())),
    }
    let path = project_accounts_path(dure_home, project_id);
    let Some(record) = read_record_file(&path)? else {
        return Ok(None);
    };
    if record.project_id != *project_id {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record projectId does not match requested project".into(),
        ));
    }
    Ok(Some(record))
}

/// Atomically writes `record` as an owner-only private file under `dure_home`.
pub fn write_project_accounts(
    dure_home: &Path,
    record: &ProjectAllowedAccountsRecordV1,
) -> Result<(), ProjectAccountsStorageErrorV1> {
    let mut record = record.clone();
    record
        .validate()
        .map_err(|code| ProjectAccountsStorageErrorV1::Invalid(code.to_owned()))?;
    record.normalize();

    let dir = ensure_owner_subdirectory(dure_home, DIRECTORY_NAME)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    let path = project_accounts_path(dure_home, &record.project_id);
    let mut bytes = serde_json::to_vec_pretty(&record)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(ProjectAccountsStorageErrorV1::Invalid(
            "project account set exceeds size limit".into(),
        ));
    }
    write_private_atomic(&dir, &path, &bytes, DIRECTORY_NAME)
}

/// Removes the private record for `project_id`, returning the project to
/// unrestricted. Returns `Ok(true)` if a record existed and was removed,
/// `Ok(false)` if no record existed.
pub fn clear_project_accounts(
    dure_home: &Path,
    project_id: &ProjectIdV1,
) -> Result<bool, ProjectAccountsStorageErrorV1> {
    clear_record(
        project_accounts_dir(dure_home),
        project_accounts_path(dure_home, project_id),
        DIRECTORY_NAME,
        "project account set",
    )
}

pub(crate) fn clear_record(
    dir: PathBuf,
    path: PathBuf,
    dir_label: &str,
    record_label: &str,
) -> Result<bool, ProjectAccountsStorageErrorV1> {
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProjectAccountsStorageErrorV1::WriteFailed(format!(
                    "{dir_label} path is not a private directory"
                )));
            }
            assert_owner_directory(&dir)
                .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(ProjectAccountsStorageErrorV1::WriteFailed(
                error.to_string(),
            ));
        }
    }

    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(ProjectAccountsStorageErrorV1::WriteFailed(format!(
                "refusing to remove symlink at {record_label} path"
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(ProjectAccountsStorageErrorV1::WriteFailed(
                error.to_string(),
            ));
        }
    }
    fs::remove_file(&path)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    let _ = sync_folder(&dir);
    Ok(true)
}

/// Lists all project account set records in `dure_home`.
///
/// One corrupt or unreadable file is reported in the second vector without
/// preventing other projects' records from being returned.
pub fn list_project_accounts(
    dure_home: &Path,
) -> Result<
    (
        Vec<ProjectAllowedAccountsRecordV1>,
        Vec<ProjectAccountsUnreadableFileV1>,
    ),
    ProjectAccountsStorageErrorV1,
> {
    let dir = project_accounts_dir(dure_home);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProjectAccountsStorageErrorV1::Unreadable(
                    "project-accounts path is not a private directory".into(),
                ));
            }
            assert_owner_directory(&dir)
                .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(ProjectAccountsStorageErrorV1::Unreadable(error.to_string())),
    }
    let entries = fs::read_dir(&dir)
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    let mut records = Vec::new();
    let mut unreadable = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                unreadable.push(ProjectAccountsUnreadableFileV1 {
                    file_name: String::new(),
                    error: error.to_string(),
                });
                continue;
            }
        };
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.ends_with(".json") || file_name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        match read_record_file(&path) {
            Ok(Some(record)) => {
                let expected = project_accounts_path(dure_home, &record.project_id);
                if expected.file_name() == Some(entry.file_name().as_os_str()) {
                    records.push(record);
                } else {
                    unreadable.push(ProjectAccountsUnreadableFileV1 {
                        file_name,
                        error: "record filename does not match projectId hash".into(),
                    });
                }
            }
            Ok(None) => {}
            Err(error) => unreadable.push(ProjectAccountsUnreadableFileV1 {
                file_name,
                error: error.to_string(),
            }),
        }
    }
    records.sort_by(|left, right| left.project_id.cmp(&right.project_id));
    unreadable.sort_by(|left, right| left.file_name.cmp(&right.file_name));
    Ok((records, unreadable))
}

fn read_record_file(
    path: &Path,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, ProjectAccountsStorageErrorV1> {
    let Some(bytes) = read_private_record(path)? else {
        return Ok(None);
    };
    let record: ProjectAllowedAccountsRecordV1 = serde_json::from_slice(&bytes)
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    record
        .validate()
        .map_err(|code| ProjectAccountsStorageErrorV1::Unreadable(code.to_owned()))?;
    Ok(Some(record))
}

pub(crate) fn read_private_record(
    path: &Path,
) -> Result<Option<Vec<u8>>, ProjectAccountsStorageErrorV1> {
    let mut file = match open_without_following(path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ProjectAccountsStorageErrorV1::Unreadable(error.to_string())),
    };
    let entry = Entry::of(&file)
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    let before = entry.metadata();
    if !before.is_file() {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record is not a regular file".into(),
        ));
    }
    if let Some(why) = entry.way_out() {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(why.to_owned()));
    }
    if !entry.is_this_accounts() {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record is owned by another account".into(),
        ));
    }
    if !is_strictly_private(&entry) {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record permissions must be owner-only".into(),
        ));
    }
    if before.len() > MAX_RECORD_BYTES {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record exceeds 64 KiB limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_RECORD_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    let after = file
        .metadata()
        .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?;
    if bytes.len() as u64 != before.len()
        || after.len() != before.len()
        || after
            .modified()
            .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?
            != before
                .modified()
                .map_err(|error| ProjectAccountsStorageErrorV1::Unreadable(error.to_string()))?
    {
        return Err(ProjectAccountsStorageErrorV1::Unreadable(
            "record changed while being read".into(),
        ));
    }
    Ok(Some(bytes))
}

#[must_use]
pub fn account_keep_path(home: &Path, account: &ProjectAllowedAccountV1) -> PathBuf {
    home.join(KEEPS).join(dure_app::account_keep_filename(
        &account.provider_id,
        &account.account_id,
    ))
}

/// Removing an empty selection does not require decoding a damaged record.
pub fn write_account_keep(
    home: &Path,
    record: &AccountKeepRecordV1,
) -> Result<(), ProjectAccountsStorageErrorV1> {
    record
        .validate()
        .map_err(|why| ProjectAccountsStorageErrorV1::Invalid(why.into()))?;
    let path = account_keep_path(home, &record.account);
    if record.project_ids.is_empty() {
        return clear_record(home.join(KEEPS), path, KEEPS, "account keep").map(|_| ());
    }
    let bytes = serde_json::to_vec(record)
        .map_err(|e| ProjectAccountsStorageErrorV1::Invalid(e.to_string()))?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(ProjectAccountsStorageErrorV1::Invalid(
            "account keep exceeds size limit".into(),
        ));
    }
    let dir = ensure_owner_subdirectory(home, KEEPS)
        .map_err(|e| ProjectAccountsStorageErrorV1::WriteFailed(e.to_string()))?;
    write_private_atomic(&dir, &path, &bytes, KEEPS)
}

/// `None` when the record was removed since its folder was listed.
fn read_keep(path: &Path) -> Result<Option<AccountKeepRecordV1>, String> {
    let Some(bytes) = read_private_record(path).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let record: AccountKeepRecordV1 = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    record.validate()?;
    let expected =
        dure_app::account_keep_filename(&record.account.provider_id, &record.account.account_id);
    if record.project_ids.is_empty() || path.file_name() != Some(expected.as_ref()) {
        return Err("invalid account keep or filename".into());
    }
    Ok(Some(record))
}

pub fn list_account_keeps(
    home: &Path,
) -> Result<
    (
        Vec<AccountKeepRecordV1>,
        Vec<ProjectAccountsUnreadableFileV1>,
    ),
    ProjectAccountsStorageErrorV1,
> {
    let dir = home.join(KEEPS);
    let mut records = Vec::new();
    let mut damaged = Vec::new();
    if has_records(&dir)? {
        let unreadable = |e: io::Error| ProjectAccountsStorageErrorV1::Unreadable(e.to_string());
        for entry in fs::read_dir(&dir).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if !file_name.ends_with(".json") || file_name.starts_with('.') {
                continue;
            }
            match read_keep(&entry.path()) {
                Ok(record) => records.extend(record),
                Err(error) => damaged.push(ProjectAccountsUnreadableFileV1 { file_name, error }),
            }
        }
    }
    records.sort_by(|a, b| a.account.cmp(&b.account));
    damaged.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok((records, damaged))
}

#[cfg(unix)]
fn is_strictly_private(entry: &Entry) -> bool {
    entry.metadata().mode() & 0o077 == 0
}

#[cfg(windows)]
fn is_strictly_private(entry: &Entry) -> bool {
    entry.kept_from_others()
}

pub(crate) fn write_private_atomic(
    dir: &Path,
    path: &Path,
    bytes: &[u8],
    temp_prefix: &str,
) -> Result<(), ProjectAccountsStorageErrorV1> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(ProjectAccountsStorageErrorV1::WriteFailed(
            "refusing to overwrite symlink".into(),
        ));
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".{temp_prefix}-{}-{seq}.tmp", std::process::id()));
    let mut file = create_private_temp(&temp)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    let write_result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temp, path)?;
        let _ = sync_folder(dir);
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(ProjectAccountsStorageErrorV1::WriteFailed(
            error.to_string(),
        ));
    }
    Ok(())
}

/// Exact target bound to a local one-time manual-move permit written by the
/// desktop app's main window after the person confirms moving an agent outside
/// a project's allowed account set.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManualMovePermitTargetV1 {
    Account {
        #[serde(rename = "providerId")]
        provider_id: ProviderIdV1,
        #[serde(rename = "accountId")]
        account_id: String,
    },
    Project {
        #[serde(rename = "projectId")]
        project_id: ProjectIdV1,
    },
}

/// One-time private permit written by the desktop app's main window on this
/// computer to authorize one exact manual move outside a project's account set.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAccountsManualMovePermitV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub target: ManualMovePermitTargetV1,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
}

fn valid_permit_token(token: &str) -> bool {
    (32..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn manual_move_permit_path(dure_home: &Path, token: &str) -> PathBuf {
    let digest = Sha256::digest(token.as_bytes());
    dure_home
        .join(PERMITS_DIRECTORY_NAME)
        .join(format!("{digest:x}.json"))
}

/// Writes an owner-only one-time local manual-move permit under `dure_home`
/// and sweeps any expired permits in the same folder.
pub fn write_manual_move_permit(
    dure_home: &Path,
    token: &str,
    permit: &ProjectAccountsManualMovePermitV1,
) -> Result<(), ProjectAccountsStorageErrorV1> {
    if !valid_permit_token(token)
        || permit.schema_version != 1
        || permit.expires_at_ms <= permit.issued_at_ms
        || permit.expires_at_ms.saturating_sub(permit.issued_at_ms) > MANUAL_MOVE_PERMIT_TTL_MS
    {
        return Err(ProjectAccountsStorageErrorV1::Invalid(
            "manual move permit is invalid".into(),
        ));
    }
    let dir = ensure_owner_subdirectory(dure_home, PERMITS_DIRECTORY_NAME)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    sweep_expired_permits(&dir, permit.issued_at_ms);
    let path = manual_move_permit_path(dure_home, token);
    let mut bytes = serde_json::to_vec(permit)
        .map_err(|error| ProjectAccountsStorageErrorV1::WriteFailed(error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_PERMIT_BYTES {
        return Err(ProjectAccountsStorageErrorV1::Invalid(
            "manual move permit exceeds size limit".into(),
        ));
    }
    write_private_atomic(&dir, &path, &bytes, PERMITS_DIRECTORY_NAME)
}

/// Verifies a local one-time manual-move permit against the exact agent and
/// target. When `consume` is true, removes the permit file on match so it
/// cannot be replayed.
pub fn verify_manual_move_permit(
    dure_home: &Path,
    token: &str,
    agent_id: &AgentIdV1,
    expected_target: &ManualMovePermitTargetV1,
    now_ms: i64,
    consume: bool,
) -> Result<bool, ProjectAccountsStorageErrorV1> {
    if !valid_permit_token(token) {
        return Ok(false);
    }
    let dir = dure_home.join(PERMITS_DIRECTORY_NAME);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Ok(false);
            }
            if assert_owner_directory(&dir).is_err() {
                return Ok(false);
            }
        }
        Err(_) => return Ok(false),
    }
    let path = manual_move_permit_path(dure_home, token);
    let Some(permit) = read_permit_file(&path) else {
        return Ok(false);
    };
    let fresh = permit.schema_version == 1
        && permit.expires_at_ms > permit.issued_at_ms
        && permit.expires_at_ms.saturating_sub(permit.issued_at_ms) <= MANUAL_MOVE_PERMIT_TTL_MS
        && permit.issued_at_ms <= now_ms.saturating_add(MANUAL_MOVE_CLOCK_SKEW_MS)
        && now_ms <= permit.expires_at_ms;
    if !fresh {
        let _ = fs::remove_file(&path);
        return Ok(false);
    }
    if permit.agent_id != *agent_id || permit.target != *expected_target {
        return Ok(false);
    }
    if consume {
        match fs::remove_file(&path) {
            Ok(()) => {
                let _ = sync_folder(&dir);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(ProjectAccountsStorageErrorV1::WriteFailed(
                    error.to_string(),
                ));
            }
        }
    }
    Ok(true)
}

fn read_permit_file(path: &Path) -> Option<ProjectAccountsManualMovePermitV1> {
    let mut file = open_without_following(path, OpenOptions::new().read(true)).ok()?;
    let entry = Entry::of(&file).ok()?;
    let before = entry.metadata();
    if !before.is_file()
        || entry.way_out().is_some()
        || !entry.is_this_accounts()
        || !is_strictly_private(&entry)
        || before.len() > MAX_PERMIT_BYTES
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_PERMIT_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn sweep_expired_permits(dir: &Path, now_ms: i64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten().take(64) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(permit) = read_permit_file(&path)
            && now_ms > permit.expires_at_ms
        {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(unix)]
fn create_private_temp(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn create_private_temp(path: &Path) -> io::Result<fs::File> {
    dure_private_files::create_private_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str) -> ProjectIdV1 {
        ProjectIdV1::new(id).unwrap()
    }

    fn record(id: &str, accounts: Vec<ProjectAllowedAccountV1>) -> ProjectAllowedAccountsRecordV1 {
        ProjectAllowedAccountsRecordV1 {
            schema_version: 1,
            project_id: project(id),
            accounts,
            updated_at_ms: 1_700_000_000_000,
        }
    }

    fn account(provider: &str, id: &str, identity: Option<&str>) -> ProjectAllowedAccountV1 {
        ProjectAllowedAccountV1 {
            provider_id: ProviderIdV1::new(provider).unwrap(),
            account_id: id.to_owned(),
            provider_identity: identity.map(str::to_owned),
        }
    }

    #[test]
    fn has_any_answers_false_when_missing_or_empty_and_refuses_untrusted_folder() {
        let dir = crate::TrustRoot::new().unwrap();
        let home = dir.path();
        assert!(!has_any_project_accounts(home).unwrap());

        // Write then clear: empty private directory still answers false.
        let pid = project("proj-a");
        write_project_accounts(home, &record("proj-a", Vec::new())).unwrap();
        assert!(has_any_project_accounts(home).unwrap());
        clear_project_accounts(home, &pid).unwrap();
        assert!(!has_any_project_accounts(home).unwrap());

        // Symlink folder is refused as unreadable.
        #[cfg(unix)]
        {
            let other = tempfile::tempdir().unwrap();
            let sym_home = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(other.path(), project_accounts_dir(sym_home.path()))
                .unwrap();
            assert!(matches!(
                has_any_project_accounts(sym_home.path()),
                Err(ProjectAccountsStorageErrorV1::Unreadable(_))
            ));
        }

        // Group/world-readable folder is refused as unreadable.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let pa_dir = project_accounts_dir(home);
            fs::set_permissions(&pa_dir, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(
                has_any_project_accounts(home),
                Err(ProjectAccountsStorageErrorV1::Unreadable(_))
            ));
            fs::set_permissions(&pa_dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    #[test]
    fn missing_is_none_empty_is_some_empty_and_clear_restores_none() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let p = project("proj-alpha");

        assert_eq!(read_project_accounts(home, &p).unwrap(), None);

        let empty = record("proj-alpha", Vec::new());
        write_project_accounts(home, &empty).unwrap();
        let read = read_project_accounts(home, &p).unwrap().unwrap();
        assert_eq!(read, empty);
        assert!(read.accounts.is_empty());

        let populated = record(
            "proj-alpha",
            vec![
                account("claude", "work-1", Some("u1\0org1")),
                account("claude", "work-1", Some("u1\0org1")), // duplicate normalized
            ],
        );
        write_project_accounts(home, &populated).unwrap();
        let read = read_project_accounts(home, &p).unwrap().unwrap();
        assert_eq!(read.accounts.len(), 1);

        assert!(clear_project_accounts(home, &p).unwrap());
        assert_eq!(read_project_accounts(home, &p).unwrap(), None);
        assert!(!clear_project_accounts(home, &p).unwrap());
    }

    #[test]
    fn keep_repairs_and_removes_a_damaged_private_record() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let mut record = dure_app::AccountKeepRecordV1 {
            schema_version: 1,
            account: account("claude", "work", Some("user")),
            project_ids: vec![project("notes")],
            updated_at_ms: 0,
        };
        write_account_keep(home, &record).unwrap();
        let path = account_keep_path(home, &record.account);
        assert!(has_any_project_accounts(home).unwrap());
        fs::write(&path, b"bad").unwrap();
        assert_eq!(list_account_keeps(home).unwrap().1.len(), 1);
        write_account_keep(home, &record).unwrap();
        assert_eq!(list_account_keeps(home).unwrap().0, [record.clone()]);
        fs::write(&path, b"bad").unwrap();
        record.project_ids.clear();
        write_account_keep(home, &record).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn damaged_record_refuses_only_that_project() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let good = project("proj-good");
        let bad = project("proj-bad");

        write_project_accounts(
            home,
            &record(
                "proj-good",
                vec![account("claude", "work-1", Some("u1\0org1"))],
            ),
        )
        .unwrap();
        write_project_accounts(
            home,
            &record("proj-bad", vec![account("claude", "work-2", None)]),
        )
        .unwrap();

        // Corrupt proj-bad's file directly.
        fs::write(project_accounts_path(home, &bad), "{corrupt json").unwrap();

        assert!(matches!(
            read_project_accounts(home, &bad),
            Err(ProjectAccountsStorageErrorV1::Unreadable(_))
        ));
        assert!(read_project_accounts(home, &good).unwrap().is_some());

        let (records, unreadable) = list_project_accounts(home).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].project_id, good);
        assert_eq!(unreadable.len(), 1);
    }

    #[test]
    fn wrong_project_id_and_oversized_and_bad_permissions_are_unreadable() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let a = project("proj-a");
        let b = project("proj-b");

        write_project_accounts(home, &record("proj-a", Vec::new())).unwrap();
        // Copy proj-a's file to proj-b's path -> mismatched projectId.
        fs::copy(
            project_accounts_path(home, &a),
            project_accounts_path(home, &b),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(
                project_accounts_path(home, &b),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        assert!(matches!(
            read_project_accounts(home, &b),
            Err(ProjectAccountsStorageErrorV1::Unreadable(_))
        ));

        // Oversized file.
        let big = project("proj-big");
        let big_path = project_accounts_path(home, &big);
        fs::write(&big_path, vec![b' '; (MAX_RECORD_BYTES + 10) as usize]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&big_path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(matches!(
            read_project_accounts(home, &big),
            Err(ProjectAccountsStorageErrorV1::Unreadable(_))
        ));

        // Group/world-readable file on Unix must be refused.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(
                project_accounts_path(home, &a),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            assert!(matches!(
                read_project_accounts(home, &a),
                Err(ProjectAccountsStorageErrorV1::Unreadable(_))
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_record_is_unreadable_and_refused_on_write() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let a = project("proj-symlink");
        write_project_accounts(home, &record("proj-other", Vec::new())).unwrap();
        let target = project_accounts_path(home, &project("proj-other"));
        let link = project_accounts_path(home, &a);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(matches!(
            read_project_accounts(home, &a),
            Err(ProjectAccountsStorageErrorV1::Unreadable(_))
        ));
        assert!(matches!(
            write_project_accounts(home, &record("proj-symlink", Vec::new())),
            Err(ProjectAccountsStorageErrorV1::WriteFailed(_))
        ));
    }

    #[test]
    fn manual_move_permit_matches_exact_target_expires_and_consumes_once() {
        let root = crate::TrustRoot::new().unwrap();
        let home = root.path();
        let agent = AgentIdV1::new("agent-1").unwrap();
        let other_agent = AgentIdV1::new("agent-2").unwrap();
        let target = ManualMovePermitTargetV1::Account {
            provider_id: ProviderIdV1::new("claude").unwrap(),
            account_id: "work-1".into(),
        };
        let other_target = ManualMovePermitTargetV1::Account {
            provider_id: ProviderIdV1::new("claude").unwrap(),
            account_id: "other".into(),
        };
        let token = "0123456789abcdef0123456789abcdef";
        let now = 1_700_000_000_000;
        let permit = ProjectAccountsManualMovePermitV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            target: target.clone(),
            issued_at_ms: now,
            expires_at_ms: now + MANUAL_MOVE_PERMIT_TTL_MS,
        };
        write_manual_move_permit(home, token, &permit).unwrap();

        // Wrong agent or target never matches.
        assert!(
            !verify_manual_move_permit(home, token, &other_agent, &target, now, false).unwrap()
        );
        assert!(
            !verify_manual_move_permit(home, token, &agent, &other_target, now, false).unwrap()
        );
        // Preview check (consume = false) succeeds and leaves the permit intact.
        assert!(
            verify_manual_move_permit(home, token, &agent, &target, now + 1000, false).unwrap()
        );
        // Apply check (consume = true) succeeds once, then replay returns false.
        assert!(verify_manual_move_permit(home, token, &agent, &target, now + 1000, true).unwrap());
        assert!(
            !verify_manual_move_permit(home, token, &agent, &target, now + 1000, true).unwrap()
        );

        // Expired permit is rejected and removed.
        let token2 = "fedcba9876543210fedcba9876543210";
        write_manual_move_permit(home, token2, &permit).unwrap();
        assert!(
            !verify_manual_move_permit(
                home,
                token2,
                &agent,
                &target,
                now + MANUAL_MOVE_PERMIT_TTL_MS + 1,
                false
            )
            .unwrap()
        );
    }
}
