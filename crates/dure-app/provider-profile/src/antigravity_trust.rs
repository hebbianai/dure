//! The folders Antigravity's CLI (`agy`) trusts, in its own record.

use std::fs::{File, Permissions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    FaultInjection, OverlayTransaction, atomic_replace_regular_file, read_settings_file,
    require_owned_real_directory,
};

/// The largest settings or ledger document read; agy's is a few kilobytes.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

const TRUSTED_FOLDERS: &str = "trustedWorkspaces";
const LEDGER_DIR: &str = "worktree-trust";
const LEDGER_FILE: &str = "antigravity.json";
const LEDGER_SCHEMA_VERSION: u16 = 1;

/// How long an agent's start or cleanup waits for another's write to settings.
const LOCK_WAIT: Duration = Duration::from_secs(10);

type SettingsSnapshot = (Vec<u8>, super::FileGeneration);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TrustLedger {
    schema_version: u16,
    entries: Vec<TrustLedgerEntry>,
}

impl TrustLedger {
    fn empty() -> Self {
        Self {
            schema_version: LEDGER_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TrustLedgerEntry {
    /// Canonical path to agy's `settings.json` where Dure wrote `entry`.
    settings: String,
    /// The exact text Dure added to agy's `trustedWorkspaces`.
    entry: String,
    /// Canonical path of the repository's main folder whose trust was inherited.
    repository: String,
    /// Device ID (`st_dev`) of the worktree directory when Dure wrote `entry`.
    device: u64,
    /// Inode number (`st_ino`) of the worktree directory when Dure wrote `entry`.
    inode: u64,
}

fn ledger_dir(dure_home: &Path) -> PathBuf {
    dure_home.join(LEDGER_DIR)
}

fn ledger_file(dure_home: &Path) -> PathBuf {
    ledger_dir(dure_home).join(LEDGER_FILE)
}

/// Whether agy trusts `workspace`: its `settings.json` lists that exact folder
/// in `trustedWorkspaces`, where agy records each folder a person trusts at
/// its prompt. agy 1.5.30 asks again in a folder below a trusted one, so a
/// listed parent does not count. A missing record trusts nothing. This never
/// accepts the prompt itself.
pub(crate) fn workspace_trusted(settings: &Path, workspace: &Path) -> Result<bool, String> {
    let source = match std::fs::metadata(settings) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
        Ok(metadata) if !metadata.is_file() || metadata.len() > MAX_SETTINGS_BYTES => {
            return Err("agy settings are not a readable settings file".into());
        }
        Ok(_) => std::fs::read(settings).map_err(|error| error.to_string())?,
    };
    let document: Value = serde_json::from_slice(&source).map_err(|error| error.to_string())?;
    let workspace = resolved(workspace)?;
    Ok(trusted_folders(&document)?
        .iter()
        .any(|entry| canonical(entry) == workspace))
}

/// Adds `worktree` to the folders agy trusts when it already trusts
/// `repository`, the main folder of the repository that `worktree` is a linked
/// worktree of, and records ownership (with the directory's device and inode)
/// in `dure_home`'s ledger so Dure removes only entries it added (#3485).
///
/// The inside-main-folder rule remains the default: a worktree inside
/// `repository` inherits trust directly. A worktree outside `repository`
/// inherits trust only when its parent directory belongs to the current user
/// and cannot be written by others (no group/world write and no sticky bit),
/// so no other local user can plant a folder at that path between an external
/// removal and the next prune.
///
/// The repository's own worktree record must name `worktree` back
/// (`dure_git_checkout::linked_worktree_repository`); a folder with a planted
/// `.git` file gets nothing.
///
/// Only that entry is added. A settings file that is not the user's own
/// regular file under one name, or that changes meanwhile, is left as it is.
pub(crate) fn carry_repository_trust(
    settings: &Path,
    dure_home: &Path,
    repository: &Path,
    worktree: &Path,
) -> Result<bool, String> {
    carry_with_hook(settings, dure_home, repository, worktree, LOCK_WAIT, || {})
}

fn carry_with_hook(
    settings: &Path,
    dure_home: &Path,
    repository: &Path,
    worktree: &Path,
    lock_wait: Duration,
    before_publish: impl FnOnce(),
) -> Result<bool, String> {
    if !settings.try_exists().map_err(|error| error.to_string())? {
        return Ok(false);
    }
    let (repository, worktree) = (resolved(repository)?, resolved(worktree)?);
    // The repository's own worktree record must name this folder back; a
    // planted `.git` file alone proves nothing.
    if dure_git_checkout::linked_worktree_repository(&worktree).as_deref()
        != Some(repository.as_path())
    {
        return Ok(false);
    }
    let inside = worktree.starts_with(&repository);
    let wt_meta =
        std::fs::symlink_metadata(&worktree).map_err(|_| "workspace is unavailable".to_string())?;
    let euid = unsafe { libc::geteuid() };
    if !wt_meta.is_dir() || wt_meta.file_type().is_symlink() || wt_meta.uid() != euid {
        return Err("the worktree is not a user-owned directory".into());
    }
    if !inside {
        require_private_parent(&worktree, euid)?;
    }

    let [Some(repository_str), Some(worktree_str)] = [repository.to_str(), worktree.to_str()]
    else {
        return Err("a folder's path is not valid Unicode".into());
    };
    let settings_folder = settings.parent().ok_or("agy settings have no folder")?;
    let settings_name = settings.file_name().ok_or("agy settings have no file name")?;

    // Global lock order: ledger folder first, then agy settings folder, so
    // concurrent carry, revoke and prune operations can never deadlock.
    let _ledger_lock = lock_ledger_folder(dure_home, true, lock_wait)?;
    let canonical_settings_folder =
        require_owned_real_directory(settings_folder, "agy settings folder")?;
    let _settings_lock = lock_directory(&canonical_settings_folder, "agy settings", lock_wait)?;
    let canonical_settings = canonical_settings_folder.join(settings_name);
    let settings_str = canonical_settings
        .to_str()
        .ok_or("agy settings path is not valid Unicode")?;

    let Some(before) = read_settings_file(settings)? else {
        return Ok(false);
    };
    let (source, generation) = &before;
    if source.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("agy settings are not a readable settings file".into());
    }
    if generation.link_count != 1 {
        return Err(
            "agy settings have another hard link, which a new file would leave behind".into(),
        );
    }
    let mut document: Value = serde_json::from_slice(source).map_err(|error| error.to_string())?;
    let trusted = trusted_folders(&document)?;
    // If the worktree is already trusted (e.g. by the person), do nothing and
    // never claim ownership in the ledger.
    if trusted.contains(&worktree_str) || !trusted.contains(&repository_str) {
        return Ok(false);
    }

    // Record Dure ownership (including device + inode) in the ledger BEFORE
    // modifying agy's settings so a crash right after writing settings never
    // orphans an entry.
    let ledger_path = ledger_file(dure_home);
    let (mut ledger, ledger_before) = read_ledger(&ledger_path)?;
    let entry = TrustLedgerEntry {
        settings: settings_str.to_owned(),
        entry: worktree_str.to_owned(),
        repository: repository_str.to_owned(),
        device: wt_meta.dev(),
        inode: wt_meta.ino(),
    };
    let added_to_ledger = if ledger.entries.contains(&entry) {
        false
    } else {
        ledger.entries.push(entry.clone());
        write_ledger(&ledger_path, &ledger, ledger_before.as_ref())?;
        true
    };

    if let Some(entries) = document
        .get_mut(TRUSTED_FOLDERS)
        .and_then(Value::as_array_mut)
    {
        entries.push(worktree_str.into());
    }
    let write_result = write_settings_atomic(settings, &document, &before, before_publish);
    if let Err(error) = write_result {
        if added_to_ledger {
            // Best-effort rollback so the ledger does not claim an entry that
            // was never written into agy's settings.
            if let Ok((mut current, current_before)) = read_ledger(&ledger_path) {
                current.entries.retain(|existing| existing != &entry);
                let _ = write_ledger(&ledger_path, &current, current_before.as_ref());
            }
        }
        return Err(error);
    }
    Ok(true)
}

/// Outside-project worktrees inherit trust only when their parent folder
/// belongs to the current user and cannot be written by others (no group/world
/// write and no sticky bit, such as `/tmp`).
fn require_private_parent(worktree: &Path, euid: u32) -> Result<(), String> {
    let parent = worktree
        .parent()
        .ok_or_else(|| "the worktree has no parent folder".to_string())?;
    let meta = std::fs::symlink_metadata(parent)
        .map_err(|_| "the worktree's parent folder is unavailable".to_string())?;
    let mode = meta.mode();
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.uid() != euid
        || (mode & 0o022) != 0
        || (mode & 0o1000) != 0
    {
        return Err("the worktree's parent folder is shared or writable by others".into());
    }
    Ok(())
}

/// Removes the trust entry Dure itself added for `worktree` (and prunes any
/// stale entries whose directory changed inode or is no longer linked to its
/// recorded repository), leaving every person-added entry, unknown field, and
/// file mode untouched (#3485).
///
/// Works even after `worktree` has already been deleted from disk. Returns
/// `Ok(true)` if an entry was removed from agy's settings, `Ok(false)` if Dure
/// had no recorded entry to remove, and `Err` (preserving the ledger record
/// for retry) when agy's settings could not be safely updated.
pub(crate) fn revoke_worktree_trust(dure_home: &Path, worktree: &Path) -> Result<bool, String> {
    revoke_with_hook(dure_home, worktree, LOCK_WAIT, || {})
}

fn revoke_with_hook(
    dure_home: &Path,
    worktree: &Path,
    lock_wait: Duration,
    before_publish: impl FnMut(),
) -> Result<bool, String> {
    let ledger_path = ledger_file(dure_home);
    if !ledger_path.try_exists().map_err(|error| error.to_string())? {
        return Ok(false);
    }
    let resolved_worktree = resolve_existing_or_removed(worktree)?;
    let worktree_str = resolved_worktree
        .to_str()
        .ok_or("a folder's path is not valid Unicode")?;
    let raw_worktree_str = worktree.to_str();

    let _ledger_lock = lock_ledger_folder(dure_home, false, lock_wait)?;
    let (ledger, ledger_before) = read_ledger(&ledger_path)?;
    let (to_remove, mut remaining): (Vec<_>, Vec<_>) =
        ledger.entries.into_iter().partition(|entry| {
            entry.entry == worktree_str
                || raw_worktree_str.is_some_and(|raw| entry.entry == raw)
                || !entry_still_valid(entry)
        });
    if to_remove.is_empty() {
        return Ok(false);
    }

    let mut before_publish = before_publish;
    let mut any_removed = false;
    let mut ledger_changed = false;
    let mut errors = Vec::new();
    for entry in to_remove {
        match remove_entry_from_settings(
            Path::new(&entry.settings),
            &entry.entry,
            lock_wait,
            &mut before_publish,
        ) {
            Ok(removed) => {
                any_removed |= removed;
                ledger_changed = true;
            }
            Err(error) => {
                errors.push(format!("{}: {error}", entry.settings));
                remaining.push(entry);
            }
        }
    }

    if ledger_changed {
        let updated = TrustLedger {
            schema_version: LEDGER_SCHEMA_VERSION,
            entries: remaining,
        };
        write_ledger(&ledger_path, &updated, ledger_before.as_ref())?;
    }

    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(any_removed)
}

/// Removes trust entries Dure added for worktrees that were deleted or replaced
/// outside Dure (e.g. via plain `git worktree remove` or `rm -rf`) (#3485).
///
/// An entry is kept ONLY while the folder at its path is the exact same
/// directory (same device and inode), the repository's own worktree record
/// names it back (`dure_git_checkout::linked_worktree_repository`), and its
/// main folder is the recorded repository. Anything else removes Dure's entry,
/// and only that entry.
pub(crate) fn prune_removed_worktree_trust(dure_home: &Path) -> Result<usize, String> {
    prune_with_hook(dure_home, LOCK_WAIT, || {})
}

fn prune_with_hook(
    dure_home: &Path,
    lock_wait: Duration,
    before_publish: impl FnMut(),
) -> Result<usize, String> {
    let ledger_path = ledger_file(dure_home);
    if !ledger_path.try_exists().map_err(|error| error.to_string())? {
        return Ok(0);
    }
    let _ledger_lock = lock_ledger_folder(dure_home, false, lock_wait)?;
    let (ledger, ledger_before) = read_ledger(&ledger_path)?;
    if ledger.entries.is_empty() {
        return Ok(0);
    }

    let mut before_publish = before_publish;
    let mut remaining = Vec::with_capacity(ledger.entries.len());
    let mut removed_count = 0usize;
    let mut ledger_changed = false;
    let mut errors = Vec::new();
    for entry in ledger.entries {
        if entry_still_valid(&entry) {
            remaining.push(entry);
            continue;
        }
        match remove_entry_from_settings(
            Path::new(&entry.settings),
            &entry.entry,
            lock_wait,
            &mut before_publish,
        ) {
            Ok(removed) => {
                if removed {
                    removed_count += 1;
                }
                ledger_changed = true;
            }
            Err(error) => {
                errors.push(format!("{}: {error}", entry.settings));
                remaining.push(entry);
            }
        }
    }

    if ledger_changed {
        let updated = TrustLedger {
            schema_version: LEDGER_SCHEMA_VERSION,
            entries: remaining,
        };
        write_ledger(&ledger_path, &updated, ledger_before.as_ref())?;
    }

    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(removed_count)
}

/// Whether a ledger entry still refers to the exact same directory (same device
/// and inode) that the recorded repository names back as one of its linked
/// worktrees.
fn entry_still_valid(entry: &TrustLedgerEntry) -> bool {
    let worktree = Path::new(&entry.entry);
    let Ok(meta) = std::fs::symlink_metadata(worktree) else {
        return false;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    if meta.dev() != entry.device || meta.ino() != entry.inode {
        return false;
    }
    dure_git_checkout::linked_worktree_repository(worktree).as_deref()
        == Some(Path::new(&entry.repository))
}

fn remove_entry_from_settings(
    settings: &Path,
    worktree: &str,
    lock_wait: Duration,
    before_publish: &mut impl FnMut(),
) -> Result<bool, String> {
    if !settings.try_exists().map_err(|error| error.to_string())? {
        return Ok(false);
    }
    let folder = settings.parent().ok_or("agy settings have no folder")?;
    let canonical_folder = require_owned_real_directory(folder, "agy settings folder")?;
    let _lock = lock_directory(&canonical_folder, "agy settings", lock_wait)?;

    let Some(before) = read_settings_file(settings)? else {
        return Ok(false);
    };
    let (source, generation) = &before;
    if source.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("agy settings are not a readable settings file".into());
    }
    if generation.link_count != 1 {
        return Err(
            "agy settings have another hard link, which a new file would leave behind".into(),
        );
    }
    let mut document: Value = serde_json::from_slice(source).map_err(|error| error.to_string())?;
    let trusted = trusted_folders(&document)?;
    if !trusted.contains(&worktree) {
        return Ok(false);
    }
    if let Some(entries) = document
        .get_mut(TRUSTED_FOLDERS)
        .and_then(Value::as_array_mut)
    {
        entries.retain(|entry| entry.as_str() != Some(worktree));
    }
    write_settings_atomic(settings, &document, &before, before_publish)?;
    Ok(true)
}

fn write_settings_atomic(
    settings: &Path,
    document: &Value,
    before: &SettingsSnapshot,
    before_publish: impl FnOnce(),
) -> Result<(), String> {
    let (source, generation) = before;
    let mut next = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    if source.ends_with(b"\n") {
        next.push(b'\n');
    }
    let mut transaction = OverlayTransaction::default();
    atomic_replace_regular_file(
        settings,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| {
            file.write_all(&next)
                .and_then(|()| {
                    file.set_permissions(Permissions::from_mode(generation.mode & 0o7777))
                })
                .map_err(|error| error.to_string())
        },
        || {
            before_publish();
            if read_settings_file(settings)?.as_ref() == Some(before) {
                Ok(())
            } else {
                Err("agy settings changed meanwhile".into())
            }
        },
    )?;
    // The file is in place. A backup that can't be removed is a leftover.
    let _ = transaction.commit();
    Ok(())
}

fn lock_ledger_folder(
    dure_home: &Path,
    create: bool,
    lock_wait: Duration,
) -> Result<File, String> {
    let dir = ledger_dir(dure_home);
    if create {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|error| format!("worktree trust ledger folder: {error}"))?;
    }
    let canonical = require_owned_real_directory(&dir, "worktree trust ledger folder")?;
    lock_directory(&canonical, "worktree trust ledger", lock_wait)
}

fn lock_directory(folder: &Path, label: &str, lock_wait: Duration) -> Result<File, String> {
    // The lock is on the folder itself, so it needs no lock file among agy's.
    let lock = File::open(folder).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + lock_wait;
    while let Err(error) = lock.try_lock_exclusive() {
        if error.kind() != std::io::ErrorKind::WouldBlock || Instant::now() >= deadline {
            return Err(format!("{label} are in use: {error}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(lock)
}

fn read_ledger(path: &Path) -> Result<(TrustLedger, Option<SettingsSnapshot>), String> {
    let Some(before) = read_settings_file(path)? else {
        return Ok((TrustLedger::empty(), None));
    };
    let (source, generation) = &before;
    if source.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("worktree trust ledger is not a readable file".into());
    }
    if generation.link_count != 1 {
        return Err(
            "worktree trust ledger has another hard link, which a new file would leave behind"
                .into(),
        );
    }
    let ledger: TrustLedger = serde_json::from_slice(source).map_err(|error| error.to_string())?;
    if ledger.schema_version != LEDGER_SCHEMA_VERSION {
        return Err(format!(
            "unsupported worktree trust ledger schemaVersion {}",
            ledger.schema_version
        ));
    }
    Ok((ledger, Some(before)))
}

fn write_ledger(
    path: &Path,
    ledger: &TrustLedger,
    before: Option<&SettingsSnapshot>,
) -> Result<(), String> {
    let mut next = serde_json::to_vec_pretty(ledger).map_err(|error| error.to_string())?;
    next.push(b'\n');
    let mut transaction = OverlayTransaction::default();
    atomic_replace_regular_file(
        path,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| {
            file.write_all(&next)
                .and_then(|()| file.set_permissions(Permissions::from_mode(0o600)))
                .map_err(|error| error.to_string())
        },
        || {
            if read_settings_file(path)?.as_ref() == before {
                Ok(())
            } else {
                Err("worktree trust ledger changed meanwhile".into())
            }
        },
    )?;
    let _ = transaction.commit();
    Ok(())
}

fn trusted_folders(document: &Value) -> Result<Vec<&str>, String> {
    match document.get(TRUSTED_FOLDERS) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()
            .ok_or_else(|| "agy trustedWorkspaces lists a value that is not a path".into()),
        Some(_) => Err("agy trustedWorkspaces is not a list".into()),
    }
}

fn resolved(folder: &Path) -> Result<PathBuf, String> {
    folder
        .canonicalize()
        .map_err(|_| "workspace is unavailable".to_string())
}

/// Resolves `folder` to its canonical path even after `folder` itself has been
/// removed from disk, by canonicalizing its nearest existing ancestor and
/// appending the remaining normal components.
fn resolve_existing_or_removed(folder: &Path) -> Result<PathBuf, String> {
    if let Ok(canonical) = folder.canonicalize() {
        return Ok(canonical);
    }
    let mut tail = Vec::new();
    let mut cursor = folder;
    while let Some(name) = cursor.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        if let Ok(canonical_parent) = parent.canonicalize() {
            let mut result = canonical_parent;
            for part in tail.into_iter().rev() {
                if !matches!(
                    Path::new(&part).components().next(),
                    Some(Component::Normal(_))
                ) {
                    return Err("workspace path is invalid".into());
                }
                result.push(part);
            }
            return Ok(result);
        }
        cursor = parent;
    }
    Ok(folder.to_path_buf())
}

/// A recorded folder as the file system names it now; one that no longer
/// exists keeps its recorded spelling.
fn canonical(path: &str) -> PathBuf {
    Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(repository: &Path, arguments: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(arguments)
            .current_dir(repository)
            .status();
        assert!(status.unwrap().success(), "git {arguments:?}");
    }

    fn trusted(settings: &str, workspace: &Path, root: &Path) -> Result<bool, String> {
        let file = root.join("settings.json");
        std::fs::write(&file, settings).unwrap();
        workspace_trusted(&file, workspace)
    }

    #[test]
    fn only_the_listed_folder_itself_is_trusted() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("parent/project");
        std::fs::create_dir_all(&project).unwrap();
        let listed =
            |folder: &Path| format!(r#"{{"trustedWorkspaces":[{}]}}"#, serde_json::json!(folder));
        assert_eq!(trusted(&listed(&project), &project, root.path()), Ok(true));
        // agy 1.5.30 asks again below a trusted folder.
        assert_eq!(
            trusted(&listed(&root.path().join("parent")), &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(&listed(&project.join("child")), &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(r#"{"trustedWorkspaces":[]}"#, &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            trusted(r#"{"colorScheme":"dark"}"#, &project, root.path()),
            Ok(false)
        );
        assert_eq!(
            workspace_trusted(&root.path().join("missing.json"), &project),
            Ok(false)
        );
    }

    #[test]
    fn an_unreadable_record_claims_nothing() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        for settings in [
            "not json",
            r#"{"trustedWorkspaces":"/"}"#,
            r#"{"trustedWorkspaces":[1]}"#,
        ] {
            assert!(
                trusted(settings, &project, root.path()).is_err(),
                "{settings}"
            );
        }
        assert!(workspace_trusted(root.path(), &project).is_err());
    }

    /// A real Git repository and a linked worktree inside it, a disposable
    /// `dure_home`, and agy's settings with `trusted` in them, as agy lays
    /// them out. `parent` is created mode `0o700` (user-owned, private).
    struct Home {
        _root: tempfile::TempDir,
        base: PathBuf,
        dure_home: PathBuf,
        repository: PathBuf,
        worktree: PathBuf,
        settings: PathBuf,
    }

    impl Home {
        fn trusting(trusted: impl FnOnce(&Path) -> PathBuf) -> Self {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().canonicalize().unwrap();
            let dure_home = base.join("dure");
            let parent = base.join("parent");
            std::fs::create_dir(&parent).unwrap();
            std::fs::set_permissions(&parent, Permissions::from_mode(0o700)).unwrap();
            let repository = parent.join("project");
            std::fs::create_dir(&repository).unwrap();
            git(&repository, &["init", "--quiet"]);
            git(&repository, &["commit", "--quiet", "--allow-empty", "-m", "start"]);
            git(
                &repository,
                &["worktree", "add", "--quiet", "-b", "task", ".worktrees/task"],
            );
            let worktree = repository.join(".worktrees/task");
            let settings = base.join("agy/settings.json");
            std::fs::create_dir(settings.parent().unwrap()).unwrap();
            let document = serde_json::json!({
                "keepMe": {"nested": [1, null, "x"]},
                "modelProvider": "gemini",
                "trustedWorkspaces": [trusted(&base)],
            });
            std::fs::write(
                &settings,
                format!("{}\n", serde_json::to_string_pretty(&document).unwrap()),
            )
            .unwrap();
            std::fs::set_permissions(&settings, Permissions::from_mode(0o640)).unwrap();
            Self {
                _root: root,
                base,
                dure_home,
                repository,
                worktree,
                settings,
            }
        }

        fn trusting_the_repository() -> Self {
            Self::trusting(|base| base.join("parent/project"))
        }

        fn add_worktree(&self, branch: &str, target: &Path) -> PathBuf {
            git(
                &self.repository,
                &["worktree", "add", "--quiet", "-b", branch, target.to_str().unwrap()],
            );
            target.canonicalize().unwrap()
        }

        fn carry(&self) -> Result<bool, String> {
            carry_repository_trust(
                &self.settings,
                &self.dure_home,
                &self.repository,
                &self.worktree,
            )
        }

        fn carry_at(&self, worktree: &Path) -> Result<bool, String> {
            carry_repository_trust(&self.settings, &self.dure_home, &self.repository, worktree)
        }

        fn revoke(&self, worktree: &Path) -> Result<bool, String> {
            revoke_worktree_trust(&self.dure_home, worktree)
        }

        fn text(&self) -> String {
            std::fs::read_to_string(&self.settings).unwrap()
        }

        fn files(&self) -> usize {
            std::fs::read_dir(self.settings.parent().unwrap())
                .unwrap()
                .count()
        }
    }

    #[test]
    fn a_trusted_repository_carries_its_trust_to_a_worktree_and_changes_nothing_else() {
        let home = Home::trusting_the_repository();
        assert_eq!(workspace_trusted(&home.settings, &home.worktree), Ok(false));
        let before: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(home.carry(), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &home.worktree), Ok(true));

        let mut expected = before;
        expected["trustedWorkspaces"] = serde_json::json!([home.repository, home.worktree]);
        assert_eq!(
            home.text(),
            format!("{}\n", serde_json::to_string_pretty(&expected).unwrap())
        );
        let mode = std::fs::metadata(&home.settings).unwrap().permissions();
        assert_eq!(mode.mode() & 0o7777, 0o640);
        assert_eq!(home.files(), 1, "no lock, backup or temporary file stays");

        // Already there: the file is not written again.
        let generation = |path: &Path| read_settings_file(path).unwrap().unwrap().1;
        let written = generation(&home.settings);
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(generation(&home.settings), written);
    }

    #[test]
    fn only_the_repository_itself_gives_its_worktree_trust() {
        type Entry = fn(&Path) -> PathBuf;
        let others: [Entry; 3] = [
            |base| base.join("parent"),
            |base| base.join("parent/project/.worktrees/other"),
            |base| base.join("elsewhere"),
        ];
        for entry in others {
            let home = Home::trusting(entry);
            let before = home.text();
            assert_eq!(home.carry(), Ok(false), "{before}");
            assert_eq!(home.text(), before);
        }
        let home = Home::trusting_the_repository();
        std::fs::remove_file(&home.settings).unwrap();
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(home.files(), 0, "no record is made where agy has none");
    }

    #[test]
    fn an_outside_worktree_in_a_private_parent_inherits_trust_and_removal_deletes_only_dures_entry()
    {
        let home = Home::trusting_the_repository();
        let user_entry = home.add_worktree("user-wt", &home.repository.with_file_name("user-wt"));
        let beside = home.add_worktree("beside", &home.repository.with_file_name("beside"));

        // Seed a person's own entry alongside the trusted repository.
        let mut initial: Value = serde_json::from_str(&home.text()).unwrap();
        initial[TRUSTED_FOLDERS] = serde_json::json!([home.repository, user_entry]);
        std::fs::write(
            &home.settings,
            format!("{}\n", serde_json::to_string_pretty(&initial).unwrap()),
        )
        .unwrap();
        std::fs::set_permissions(&home.settings, Permissions::from_mode(0o640)).unwrap();

        // Outside worktree in a private user-owned parent inherits trust and is
        // recorded as Dure's own (with its device and inode).
        assert_eq!(home.carry_at(&beside), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &beside), Ok(true));

        // Person's own entry is already trusted: Dure writes nothing and never claims ownership.
        assert_eq!(home.carry_at(&user_entry), Ok(false));

        // Remove `beside` as `git worktree remove` does, then revoke.
        git(
            &home.repository,
            &["worktree", "remove", beside.to_str().unwrap()],
        );
        assert_eq!(home.revoke(&beside), Ok(true));

        // Only Dure's entry was removed; repository, person's entry, unknown fields, and mode stay.
        assert_eq!(
            home.text(),
            format!("{}\n", serde_json::to_string_pretty(&initial).unwrap())
        );
        let mode = std::fs::metadata(&home.settings).unwrap().permissions();
        assert_eq!(mode.mode() & 0o7777, 0o640);
        assert_eq!(home.files(), 1, "no lock, backup or temporary file stays");

        // Even if the person's own worktree is removed and revoke/prune runs,
        // the person's own entry is NEVER removed.
        git(
            &home.repository,
            &["worktree", "remove", user_entry.to_str().unwrap()],
        );
        let generation = |path: &Path| read_settings_file(path).unwrap().unwrap().1;
        let before_user_revoke = generation(&home.settings);
        assert_eq!(home.revoke(&user_entry), Ok(false));
        assert_eq!(prune_removed_worktree_trust(&home.dure_home), Ok(0));
        assert_eq!(generation(&home.settings), before_user_revoke);
        let after: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(
            after[TRUSTED_FOLDERS],
            serde_json::json!([home.repository, user_entry])
        );
    }

    #[test]
    fn a_shared_or_writable_parent_gets_no_entry() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        for (name, mode) in [
            ("group-writable", 0o770),
            ("world-writable", 0o777),
            ("sticky-private", 0o1700),
            ("sticky-shared", 0o1777),
        ] {
            let shared_parent = home.base.join(name);
            std::fs::create_dir(&shared_parent).unwrap();
            std::fs::set_permissions(&shared_parent, Permissions::from_mode(mode)).unwrap();
            let worktree = home.add_worktree(name, &shared_parent.join("wt"));
            assert_eq!(
                home.carry_at(&worktree),
                Err("the worktree's parent folder is shared or writable by others".into()),
                "{name} ({mode:#o})"
            );
            assert_eq!(workspace_trusted(&home.settings, &worktree), Ok(false));
        }
        assert_eq!(home.text(), before);

        // Inside-main-folder remains the default even if `.worktrees` is group-writable.
        std::fs::set_permissions(
            home.repository.join(".worktrees"),
            Permissions::from_mode(0o770),
        )
        .unwrap();
        assert_eq!(home.carry(), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &home.worktree), Ok(true));
    }

    #[test]
    fn a_planted_git_file_without_the_repository_naming_it_back_gets_nothing() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        let planted = home.repository.with_file_name("planted");
        std::fs::create_dir(&planted).unwrap();
        // Point its `.git` file at the real worktree record of `.worktrees/task`,
        // whose `gitdir` names `.worktrees/task/.git`, NOT `planted/.git`.
        let real_record = home.repository.join(".git/worktrees/task");
        std::fs::write(
            planted.join(".git"),
            format!("gitdir: {}\n", real_record.display()),
        )
        .unwrap();
        assert_eq!(home.carry_at(&planted), Ok(false));
        assert_eq!(workspace_trusted(&home.settings, &planted), Ok(false));
        assert_eq!(home.text(), before);
    }

    #[test]
    fn a_replaced_folder_at_the_same_path_with_a_new_inode_loses_the_entry() {
        let home = Home::trusting_the_repository();
        let beside = home.add_worktree("beside", &home.repository.with_file_name("beside"));
        let original_inode = std::fs::symlink_metadata(&beside).unwrap().ino();
        assert_eq!(home.carry_at(&beside), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &beside), Ok(true));

        // Remove `beside` outside Dure, then place a NEW directory at the exact
        // same path — even one that is a valid linked worktree of the same
        // repository, so path-based Git checks alone would still pass.
        git(
            &home.repository,
            &["worktree", "remove", beside.to_str().unwrap()],
        );
        let replaced = home.add_worktree("beside-replaced", &beside);
        assert_eq!(replaced, beside);
        // Ensure the new directory got a different inode (create a placeholder
        // first if the filesystem ever recycled the inode immediately).
        if std::fs::symlink_metadata(&replaced).unwrap().ino() == original_inode {
            let hold = home.repository.with_file_name("inode-hold");
            git(
                &home.repository,
                &["worktree", "remove", replaced.to_str().unwrap()],
            );
            std::fs::create_dir(&hold).unwrap();
            let _ = home.add_worktree("beside-replaced-2", &beside);
        }
        assert_ne!(
            std::fs::symlink_metadata(&beside).unwrap().ino(),
            original_inode
        );
        assert_eq!(
            dure_git_checkout::linked_worktree_repository(&beside).as_deref(),
            Some(home.repository.as_path())
        );

        // Because device/inode changed, pruning MUST remove Dure's old entry.
        assert_eq!(prune_removed_worktree_trust(&home.dure_home), Ok(1));
        assert_eq!(workspace_trusted(&home.settings, &beside), Ok(false));
        let document: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(document[TRUSTED_FOLDERS], serde_json::json!([home.repository]));
    }

    #[test]
    fn a_link_that_was_trusted_gives_no_trust_to_where_it_leads_now() {
        let home = Home::trusting(|base| base.join("link"));
        let link = home.base.join("link");
        std::os::unix::fs::symlink(&home.repository, link).unwrap();
        let before = home.text();
        assert_eq!(home.carry(), Ok(false));
        assert_eq!(home.text(), before);
    }

    #[test]
    fn a_project_opened_through_a_link_is_recorded_under_its_own_path() {
        let home = Home::trusting_the_repository();
        let link = home.repository.with_file_name("link");
        std::os::unix::fs::symlink(&home.repository, &link).unwrap();
        let worktree = link.join(".worktrees/task");
        assert_eq!(
            carry_repository_trust(&home.settings, &home.dure_home, &link, &worktree),
            Ok(true)
        );
        let document: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(
            document[TRUSTED_FOLDERS],
            serde_json::json!([home.repository, home.worktree])
        );
    }

    #[test]
    fn settings_another_process_holds_are_left_after_a_short_wait() {
        let home = Home::trusting_the_repository();
        let before = home.text();
        let held = File::open(home.settings.parent().unwrap()).unwrap();
        held.lock_exclusive().unwrap();
        let wait = Duration::from_millis(50);
        let refused = carry_with_hook(
            &home.settings,
            &home.dure_home,
            &home.repository,
            &home.worktree,
            wait,
            || {},
        )
        .unwrap_err();
        assert!(refused.starts_with("agy settings are in use"), "{refused}");
        assert_eq!(home.text(), before);
    }

    #[test]
    fn settings_that_change_meanwhile_are_left_as_they_are() {
        let home = Home::trusting_the_repository();
        let theirs = r#"{"trustedWorkspaces":[],"colorScheme":"dark"}"#;
        let refused = carry_with_hook(
            &home.settings,
            &home.dure_home,
            &home.repository,
            &home.worktree,
            LOCK_WAIT,
            || std::fs::write(&home.settings, theirs).unwrap(),
        );
        assert_eq!(refused, Err("agy settings changed meanwhile".into()));
        assert_eq!(home.text(), theirs);
        assert_eq!(home.files(), 1);
        // Failed carry rolled back its ledger claim.
        assert_eq!(home.revoke(&home.worktree), Ok(false));
    }

    #[test]
    fn revocation_refuses_concurrent_change_and_non_regular_settings_without_hiding_failure() {
        let home = Home::trusting_the_repository();
        let beside = home.add_worktree("beside", &home.repository.with_file_name("beside"));
        assert_eq!(home.carry_at(&beside), Ok(true));

        // Concurrent modification during revoke refuses and keeps the ledger entry for retry.
        let theirs = serde_json::json!({
            "trustedWorkspaces": [home.repository, beside, "/user/other"],
            "colorScheme": "dark",
        })
        .to_string();
        let refused = revoke_with_hook(&home.dure_home, &beside, LOCK_WAIT, || {
            std::fs::write(&home.settings, &theirs).unwrap()
        });
        assert!(
            refused
                .as_ref()
                .is_err_and(|error| error.contains("agy settings changed meanwhile")),
            "{refused:?}"
        );
        assert_eq!(home.text(), theirs);
        assert_eq!(home.files(), 1);

        // Symlinked settings refuses revoke without touching the symlink target.
        let target = home.settings.with_file_name("dotfiles.json");
        std::fs::rename(&home.settings, &target).unwrap();
        std::os::unix::fs::symlink(&target, &home.settings).unwrap();
        assert!(home.revoke(&beside).is_err());
        assert!(home.settings.is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), theirs);

        // Once settings is back to a regular owned file, the retained ledger
        // entry lets retry remove Dure's entry cleanly while preserving `/user/other`.
        std::fs::remove_file(&home.settings).unwrap();
        std::fs::rename(&target, &home.settings).unwrap();
        assert_eq!(home.revoke(&beside), Ok(true));
        let final_doc: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(
            final_doc[TRUSTED_FOLDERS],
            serde_json::json!([home.repository, "/user/other"])
        );
        assert_eq!(final_doc["colorScheme"], "dark");
    }

    #[test]
    fn settings_that_are_not_the_users_own_file_are_left_as_they_are() {
        let home = Home::trusting_the_repository();
        let target = home.settings.with_file_name("dotfiles.json");
        std::fs::rename(&home.settings, &target).unwrap();
        std::os::unix::fs::symlink(&target, &home.settings).unwrap();
        let before = home.text();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), before);
        assert!(home.settings.is_symlink());

        let home = Home::trusting_the_repository();
        let other = home.settings.with_file_name("dotfiles.json");
        std::fs::hard_link(&home.settings, &other).unwrap();
        let before = home.text();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), before);

        let home = Home::trusting_the_repository();
        std::fs::write(&home.settings, "not json").unwrap();
        assert!(home.carry().is_err());
        assert_eq!(home.text(), "not json");
    }

    #[test]
    fn a_worktree_removed_or_replaced_with_planted_git_outside_dure_has_its_trust_pruned() {
        let home = Home::trusting_the_repository();
        let active = home.add_worktree("active", &home.repository.with_file_name("active-outside"));
        let gone = home.add_worktree("gone", &home.repository.with_file_name("gone-outside"));
        let planted = home.add_worktree("planted", &home.repository.with_file_name("planted-outside"));

        for wt in [&active, &gone, &planted] {
            assert_eq!(home.carry_at(wt), Ok(true));
        }

        // Remove `gone` via plain git outside Dure.
        git(
            &home.repository,
            &["worktree", "remove", gone.to_str().unwrap()],
        );
        // Remove `planted` externally and plant an unrelated folder with a fake
        // `.git` pointer at the same path.
        git(
            &home.repository,
            &["worktree", "remove", planted.to_str().unwrap()],
        );
        std::fs::create_dir(&planted).unwrap();
        std::fs::write(
            planted.join(".git"),
            format!(
                "gitdir: {}\n",
                home.repository.join(".git/worktrees/active").display()
            ),
        )
        .unwrap();

        assert_eq!(prune_removed_worktree_trust(&home.dure_home), Ok(2));
        let document: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(
            document[TRUSTED_FOLDERS],
            serde_json::json!([home.repository, active])
        );
        assert_eq!(workspace_trusted(&home.settings, &active), Ok(true));
        assert_eq!(workspace_trusted(&home.settings, &planted), Ok(false));

        // Second prune does nothing because only the active worktree remains.
        assert_eq!(prune_removed_worktree_trust(&home.dure_home), Ok(0));
    }

    #[test]
    fn agents_that_start_at_once_each_record_their_worktree() {
        let home = Home::trusting_the_repository();
        let worktrees: Vec<PathBuf> = (0..4)
            .map(|index| {
                home.add_worktree(
                    &format!("task-{index}"),
                    &home.repository.with_file_name(format!("task-{index}")),
                )
            })
            .collect();
        std::thread::scope(|scope| {
            for worktree in &worktrees {
                let home = &home;
                scope.spawn(move || {
                    assert_eq!(
                        carry_repository_trust(
                            &home.settings,
                            &home.dure_home,
                            &home.repository,
                            worktree
                        ),
                        Ok(true)
                    );
                });
            }
        });
        for worktree in &worktrees {
            assert_eq!(workspace_trusted(&home.settings, worktree), Ok(true));
        }
        // Concurrent revocations remove every Dure entry cleanly.
        std::thread::scope(|scope| {
            for worktree in &worktrees {
                let home = &home;
                scope.spawn(move || {
                    assert_eq!(revoke_worktree_trust(&home.dure_home, worktree), Ok(true));
                });
            }
        });
        let document: Value = serde_json::from_str(&home.text()).unwrap();
        assert_eq!(document[TRUSTED_FOLDERS], serde_json::json!([home.repository]));
    }
}
