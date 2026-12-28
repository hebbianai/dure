//! A durable retirement occupies the native claim name before stored data is removed.
use super::*;
use evidence::LockedFile;
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};

// This lock coordinates retirement attempts only. Native startup is fenced
// by the same exclusive claim pathname, including after a process crash.
const RETIREMENT_BUSY: &str = "browser_profile_deletion_in_progress";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RetirementClaim {
    schema_version: u32,
    kind: RetirementKind,
    profile_id: BrowserProfileIdV1,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum RetirementKind {
    StorageRetirement,
}

fn claim(root: &Path, id: &BrowserProfileIdV1) -> Result<LockedFile, BrowserEngineError> {
    let path = root.join("native-claim.json");
    let expected = RetirementClaim {
        schema_version: 1,
        kind: RetirementKind::StorageRetirement,
        profile_id: id.clone(),
    };
    let mut staged = stage_file(root).map_err(storage_unavailable)?;
    staged
        .write_all(&serde_json::to_vec(&expected).map_err(storage_unavailable)?)
        .map_err(storage_unavailable)?;
    staged.as_file().sync_all().map_err(storage_unavailable)?;
    evidence::lock(staged.as_file(), RETIREMENT_BUSY)?;
    let file = match staged.persist_noclobber(&path) {
        Ok(file) => LockedFile::held(file),
        Err(failure) if failure.error.kind() == std::io::ErrorKind::AlreadyExists => {
            drop(failure);
            let file = open_without_following(&path, OpenOptions::new().read(true).write(true))
                .map_err(storage_unavailable)?;
            LockedFile::acquire(file, RETIREMENT_BUSY)?
        }
        Err(failure) => return Err(storage_unavailable(failure)),
    };
    if !evidence::named_file(&file, &path)
        .map_err(storage_unavailable)?
        .owner_only()
    {
        return Err(BrowserEngineError::before(
            "browser_profile_storage_unavailable",
        ));
    }
    let mut reader: &File = &file;
    reader
        .seek(SeekFrom::Start(0))
        .map_err(storage_unavailable)?;
    let mut bytes = Vec::new();
    reader
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(storage_unavailable)?;
    if bytes.len() > 4096
        || serde_json::from_slice::<RetirementClaim>(&bytes)
            .ok()
            .as_ref()
            != Some(&expected)
    {
        // A native or malformed claim is not evidence that its process exited.
        return Err(BrowserEngineError::before(
            "browser_profile_exit_unconfirmed",
        ));
    }
    sync_directory(root).map_err(storage_unavailable)?;
    Ok(file)
}

/// The catalog must be Retiring and every retained native owner closed first.
/// The permanent claim also fences a stale startup admitted by another backend.
pub fn retire_storage(directory: &Path, id: &BrowserProfileIdV1) -> Result<(), BrowserEngineError> {
    let root = storage_root(directory, id)?;
    let retained = claim(&root, id)?;
    fn error(_: impl std::fmt::Debug) -> BrowserEngineError {
        BrowserEngineError::after("browser_profile_storage_retirement_unconfirmed")
    }
    for entry in fs::read_dir(&root).map_err(error)? {
        let entry = entry.map_err(error)?;
        if entry.file_name() == "native-claim.json" {
            continue;
        }
        if entry.file_type().map_err(error)?.is_dir() {
            // std's removal unlinks nested symlinks; it does not follow them.
            fs::remove_dir_all(entry.path()).map_err(error)?;
        } else {
            fs::remove_file(entry.path()).map_err(error)?;
        }
    }
    evidence::named_file(&retained, &root.join("native-claim.json")).map_err(error)?;
    sync_directory(&root).map_err(error)
}

#[cfg(test)]
mod tests;
