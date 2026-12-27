//! The record of profiles taken out of the catalog
//! (`backend-profile-removals.d/`, #2202): an owner-only directory beside the
//! catalog, with one file per removal, `<profileId>-<removedAtMs>.json`,
//! holding those two fields. `dure profiles remove` adds one before the
//! profile goes, created beside the directory and linked into it, so it never
//! takes another's place; this computer's backend drops the consents and
//! relays given for each recorded profile, then unlinks exactly the files it
//! handled. Nothing is read, changed and written back, so a removal recorded
//! while the backend clears others is never lost. A profile added again under
//! the same ID, pointing where it did and pinning what it did, so starts with
//! none, even when the backend was down meanwhile.

use crate::{DureBackendTransportError, ssh_references, valid_profile_id};
use dure_private_files::Entry;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PROFILE_REMOVALS_DIRECTORY: &str = "backend-profile-removals.d";
/// At most this many removals wait to be handled: the CLI refuses one more,
/// never drops one.
pub const MAX_PROFILE_REMOVALS: usize = 256;
/// More entries than this, which no writer makes, read as a record that
/// can't be read.
const MAX_READ_ENTRIES: usize = 4 * MAX_PROFILE_REMOVALS;
/// A directory read that met an entry being taken out is read again this
/// many times.
const ATTEMPTS: usize = 3;

/// One profile taken out of the catalog, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileRemoval {
    pub profile_id: String,
    pub removed_at_ms: i64,
}

impl ProfileRemoval {
    /// The name of its file in the directory.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!("{}-{}.json", self.profile_id, self.removed_at_ms)
    }
}

fn unreadable() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_profile_removals_unreadable",
        "the record of removed backend profiles can't be read",
    )
}

fn unwritable() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_profile_removals_unwritable",
        "the record of removed backend profiles can't be written",
    )
}

/// The removal an entry named `file_name` holding `source` records, or why
/// it can't be read: its fields must be the ones its name says.
pub(crate) fn parse_profile_removal(
    file_name: &str,
    source: &[u8],
) -> Result<ProfileRemoval, DureBackendTransportError> {
    let removal: ProfileRemoval = serde_json::from_slice(source).map_err(|_| unreadable())?;
    let sound = valid_profile_id(&removal.profile_id)
        && removal.removed_at_ms >= 0
        && removal.file_name() == file_name;
    sound.then_some(removal).ok_or_else(unreadable)
}

fn directory(root: &Path) -> PathBuf {
    root.join(PROFILE_REMOVALS_DIRECTORY)
}

/// The removals waiting to be handled; none where there is no directory.
///
/// # Errors
/// When the record can't be read: the directory isn't this account's alone,
/// or an entry isn't a removal this build reads. Nothing is known to have
/// been handled then.
pub fn profile_removals(root: &Path) -> Result<Vec<ProfileRemoval>, DureBackendTransportError> {
    for _ in 0..ATTEMPTS {
        if let Some(removals) = read_once(root)? {
            return Ok(removals);
        }
    }
    Err(unreadable())
}

/// One read of the directory; `None` when an entry it listed went while it
/// was read, as when the backend takes out what it handled.
fn read_once(root: &Path) -> Result<Option<Vec<ProfileRemoval>>, DureBackendTransportError> {
    let path = directory(root);
    let entry = match Entry::kept_at(&path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Some(Vec::new())),
        Err(_) => return Err(unreadable()),
    };
    if !entry.metadata().is_dir() || !entry.owner_only() {
        return Err(unreadable());
    }
    let mut removals = Vec::new();
    for entry in std::fs::read_dir(&path).map_err(|_| unreadable())? {
        let entry = entry.map_err(|_| unreadable())?;
        if removals.len() == MAX_READ_ENTRIES {
            return Err(unreadable());
        }
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(unreadable)?;
        let entry_path = entry.path();
        match ssh_references::read_catalog(&entry_path) {
            Ok(Some(source)) => removals.push(parse_profile_removal(name, &source)?),
            // Taken out while it was listed.
            Ok(None) => return Ok(None),
            Err(_) if !entry_path.exists() => return Ok(None),
            Err(_) => return Err(unreadable()),
        }
    }
    removals.sort_by_key(ProfileRemoval::file_name);
    Ok(Some(removals))
}

/// Takes `handled` out of the record by unlinking each one's file: any
/// removal recorded since stays.
///
/// # Errors
/// When a file can't be unlinked.
pub fn clear_profile_removals(
    root: &Path,
    handled: &[ProfileRemoval],
) -> Result<(), DureBackendTransportError> {
    let path = directory(root);
    for removal in handled {
        match std::fs::remove_file(path.join(removal.file_name())) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unwritable()),
        }
    }
    if handled.is_empty() {
        return Ok(());
    }
    sync(&path)
}

/// The repair for a record that can't be read: the directory emptied, and
/// made this account's alone again, whatever was in it. Whatever stands in
/// its place that isn't a directory goes. Only after every consent it could
/// name is dropped.
///
/// # Errors
/// When something can't be taken out, or the directory belongs to another
/// account.
pub fn reset_profile_removals(root: &Path) -> Result<(), DureBackendTransportError> {
    let path = directory(root);
    match Entry::at(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(unwritable()),
        // Another account's directory is never emptied from here.
        Ok(entry) if entry.metadata().is_dir() && !entry.is_this_accounts() => Err(unwritable()),
        Ok(entry) if entry.metadata().is_dir() => {
            for entry in std::fs::read_dir(&path).map_err(|_| unwritable())? {
                let entry = entry.map_err(|_| unwritable())?;
                let inside = entry.path();
                if entry.file_type().map_err(|_| unwritable())?.is_dir() {
                    std::fs::remove_dir_all(&inside).map_err(|_| unwritable())?;
                } else {
                    remove_file_or_link(&inside)?;
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                    .map_err(|_| unwritable())?;
            }
            // An access list has no such single step: the empty folder is made
            // again.
            #[cfg(windows)]
            std::fs::remove_dir(&path)
                .and_then(|()| dure_private_files::create_private_directory(&path))
                .map_err(|_| unwritable())?;
            sync(&path)
        }
        Ok(_) => {
            remove_file_or_link(&path)?;
            sync(root)
        }
    }
}

/// Never what a link leads to.
fn remove_file_or_link(path: &Path) -> Result<(), DureBackendTransportError> {
    // Windows removes a link to a folder, a junction too, as a folder.
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        let metadata = std::fs::symlink_metadata(path).map_err(|_| unwritable())?;
        if metadata.file_type().is_symlink_dir() {
            return std::fs::remove_dir(path).map_err(|_| unwritable());
        }
    }
    std::fs::remove_file(path).map_err(|_| unwritable())
}

fn sync(directory: &Path) -> Result<(), DureBackendTransportError> {
    #[cfg(unix)]
    return std::fs::File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| unwritable());
    // Windows keeps a folder's names in its own journal and syncs no folder.
    #[cfg(windows)]
    {
        let _ = directory;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt as _;

    /// Cases the CLI's `backend-profile-removals.mjs` is held to as well.
    fn shared() -> Value {
        serde_json::from_str(include_str!("../testdata/backend-profile-removals.json")).unwrap()
    }

    fn removal(profile_id: &str, removed_at_ms: i64) -> ProfileRemoval {
        ProfileRemoval {
            profile_id: profile_id.to_string(),
            removed_at_ms,
        }
    }

    /// The directory, made as the CLI makes it.
    fn made(root: &Path) -> PathBuf {
        let path = directory(root);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    /// A removal recorded as the CLI records one.
    fn record(root: &Path, removal: &ProfileRemoval) {
        let path = directory(root).join(removal.file_name());
        std::fs::write(&path, serde_json::to_vec(removal).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn shared_entries_are_read_and_refused_alike() {
        let shared = shared();
        for case in shared["accepted"].as_array().unwrap() {
            let expected: ProfileRemoval = serde_json::from_value(case["removal"].clone()).unwrap();
            assert_eq!(
                parse_profile_removal(
                    case["fileName"].as_str().unwrap(),
                    case["entry"].to_string().as_bytes()
                )
                .unwrap(),
                expected
            );
        }
        for case in shared["refused"].as_array().unwrap() {
            let source = case["source"]
                .as_str()
                .map_or_else(|| case["entry"].to_string(), str::to_string);
            assert_eq!(
                parse_profile_removal(case["fileName"].as_str().unwrap(), source.as_bytes())
                    .unwrap_err()
                    .code,
                "backend_profile_removals_unreadable",
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn no_directory_is_none_and_one_another_account_could_write_is_unreadable() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        let path = made(root.path());
        record(root.path(), &removal("gpu-box", 7));
        record(root.path(), &removal("build-box", 5));
        assert_eq!(
            profile_removals(root.path()).unwrap(),
            [removal("build-box", 5), removal("gpu-box", 7)]
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            profile_removals(root.path()).unwrap_err().code,
            "backend_profile_removals_unreadable"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        // An entry that isn't a removal, or that another account could write.
        std::fs::write(path.join("notes.txt"), b"x").unwrap();
        assert!(profile_removals(root.path()).is_err());
        std::fs::remove_file(path.join("notes.txt")).unwrap();
        let entry = path.join(removal("gpu-box", 7).file_name());
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(profile_removals(root.path()).is_err());
    }

    /// The race the record is made for: a removal recorded while the
    /// backend clears the ones it read is kept, beside one recorded again
    /// for a profile it handled.
    #[test]
    fn a_removal_recorded_while_others_are_cleared_is_kept() {
        let root = tempfile::tempdir().unwrap();
        made(root.path());
        record(root.path(), &removal("build-box", 5));
        record(root.path(), &removal("gpu-box", 7));
        let handled = profile_removals(root.path()).unwrap();
        // Recorded between the backend's read and its clear.
        record(root.path(), &removal("tpu-box", 8));
        record(root.path(), &removal("build-box", 9));
        clear_profile_removals(root.path(), &handled).unwrap();
        assert_eq!(
            profile_removals(root.path()).unwrap(),
            [removal("build-box", 9), removal("tpu-box", 8)]
        );
        // Cleared again, or with nothing to clear: nothing more goes.
        clear_profile_removals(root.path(), &handled).unwrap();
        assert_eq!(profile_removals(root.path()).unwrap().len(), 2);
    }

    #[test]
    fn reset_empties_a_record_that_cant_be_read_and_makes_it_owner_only() {
        let root = tempfile::tempdir().unwrap();
        let path = made(root.path());
        record(root.path(), &removal("build-box", 5));
        std::fs::write(path.join("notes.txt"), b"x").unwrap();
        std::fs::create_dir(path.join("nested")).unwrap();
        let unopenable = path.join(removal("gpu-box", 7).file_name());
        std::fs::write(&unopenable, b"{").unwrap();
        std::fs::set_permissions(&unopenable, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(profile_removals(root.path()).is_err());
        reset_profile_removals(root.path()).unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // A file where the directory should be goes; none at all stays none.
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"not a directory").unwrap();
        assert!(profile_removals(root.path()).is_err());
        reset_profile_removals(root.path()).unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        reset_profile_removals(root.path()).unwrap();
    }
}
