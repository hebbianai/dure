//! Owner-only local files shared by discovery and durable runtime state.
//!
//! Callers own transaction locks, file sync before replacement, and directory
//! sync after publication. These operations do not publish session transitions.

mod error;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub use error::{SecurityViolation, StorageError};
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

pub use platform::{
    create_directory, open_existing_file, open_existing_lock_file, open_lock_file, open_new_file,
    replace_file, sync_directory, validate_directory,
};
#[cfg(windows)]
pub use windows::{
    EntryAccess, EntryFacts, PathOwner, WindowsFileFacts, close_entry, closing_command,
    create_junction, create_new_directory, create_new_file, directory_identity, entry_facts,
    file_facts, final_path, junction_leads_to, keep_entry_access, open_entry, open_entry_to_close,
    open_entry_to_own, own_entry,
};

use std::fs::{self, File};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrivateFileIdentity {
    pub volume: u64,
    pub object: u64,
}

/// File identity and metadata from one validated path observation. Callers
/// still own transaction locks and revalidate identity before mutating files.
#[derive(Debug)]
pub struct PrivateFileMetadata {
    pub identity: PrivateFileIdentity,
    pub metadata: fs::Metadata,
}

pub fn file_metadata(path: &Path) -> Result<PrivateFileMetadata, StorageError> {
    platform::private_file_metadata(path)
}

/// A private directory's identity and metadata from one validated observation.
pub fn directory_metadata(path: &Path) -> Result<PrivateFileMetadata, StorageError> {
    platform::private_directory_metadata(path)
}

pub fn file_identity(path: &Path) -> Result<PrivateFileIdentity, StorageError> {
    let (volume, object) = platform::private_file_identity(path)?;
    Ok(PrivateFileIdentity { volume, object })
}

pub fn open_file_identity(path: &Path, file: &File) -> Result<PrivateFileIdentity, StorageError> {
    let (volume, object) = platform::open_private_file_identity(path, file)?;
    Ok(PrivateFileIdentity { volume, object })
}

/// Bounds the retries of a reader outside its writers' lock. A writer syncs
/// before and after its rename, so a retry normally finds the entry settled;
/// a path that keeps changing past the bound stays a reported failure.
const MAX_CURRENT_FILE_OPEN_ATTEMPTS: usize = 3;

/// Opens the current generation of a private file that writers publish only
/// with [`replace_file`], for a reader that does not hold the writers' lock.
///
/// A publication between the path check and the open is the writers' normal
/// atomic replacement, not tampering, so the open is retried a bounded number
/// of times. Every attempt still validates the file it actually opened. Any
/// other failure, and a replacement that outlasts the bound, is returned as is.
pub fn open_current_file(path: &Path) -> Result<File, StorageError> {
    retry_atomic_replacement_open(|| open_existing_file(path))
}

fn retry_atomic_replacement_open<T>(
    mut open: impl FnMut() -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let mut attempt = 1;
    loop {
        match open() {
            Err(error)
                if error.is_atomic_replacement_open()
                    && attempt < MAX_CURRENT_FILE_OPEN_ATTEMPTS =>
            {
                attempt += 1;
                std::thread::yield_now();
            }
            result => return result,
        }
    }
}

pub fn path_entry_exists(path: &Path) -> Result<bool, StorageError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(StorageError::io("inspect path entry", path, error)),
    }
}

/// Creates `path` and every missing ancestor as a private directory, from the
/// top down, and validates whatever already existed at the end.
///
/// A freshly provisioned server has none of the state tree yet — not the
/// discovery root, not its parent, not `~/.dure` above that — and the first
/// launch there must not fail on whichever ancestor happens to be missing.
/// Each created level goes through [`create_directory`] so every one
/// of them carries the private mode, not only the leaf.
pub fn create_directory_all(path: &Path) -> Result<(), StorageError> {
    let mut missing = Vec::new();
    let mut candidate = Some(path);
    while let Some(current) = candidate {
        if current.as_os_str().is_empty() || path_entry_exists(current)? {
            break;
        }
        missing.push(current);
        candidate = current.parent();
    }
    for current in missing.into_iter().rev() {
        create_directory(current)?;
    }
    validate_directory(path)
}

#[cfg(test)]
mod tests;
