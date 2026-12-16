//! The record of profiles taken out of the catalog
//! (`backend-profile-removals.json`, #2202). `dure profiles remove` adds a
//! profile to it before the profile goes; this computer's backend drops the
//! consents and relays given for each recorded profile, then takes out what
//! it handled. A profile added again under the same ID, pointing where it
//! did and pinning what it did, so starts with none, even when the backend
//! was down meanwhile. It holds profile IDs and times only.

use crate::{DureBackendTransportError, ssh_references, valid_profile_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::Path;

pub const PROFILE_REMOVALS_FILE: &str = "backend-profile-removals.json";
/// At most this many removals wait to be handled: more is refused, never
/// dropped.
pub const MAX_PROFILE_REMOVALS: usize = 256;
const KIND: &str = "dure.backend_profile_removals";
const SCHEMA_VERSION: u16 = 1;
/// Far more than `MAX_PROFILE_REMOVALS` removals take.
const MAX_RECORD_BYTES: u64 = 64 * 1024;
/// A record another writer replaced while it was read or written is read
/// again this many times.
const ATTEMPTS: usize = 3;

/// One profile taken out of the catalog, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileRemoval {
    pub profile_id: String,
    pub removed_at_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u16,
    kind: String,
    removals: Vec<ProfileRemoval>,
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

/// The removals `source` records, or why it can't be read.
pub(crate) fn parse_profile_removals(
    source: &[u8],
) -> Result<Vec<ProfileRemoval>, DureBackendTransportError> {
    let record: Record = serde_json::from_slice(source).map_err(|_| unreadable())?;
    let mut ids = BTreeSet::new();
    let sound = record.schema_version == SCHEMA_VERSION
        && record.kind == KIND
        && record.removals.len() <= MAX_PROFILE_REMOVALS
        && record.removals.iter().all(|removal| {
            valid_profile_id(&removal.profile_id)
                && removal.removed_at_ms >= 0
                && ids.insert(removal.profile_id.as_str())
        });
    sound.then_some(record.removals).ok_or_else(unreadable)
}

fn record_source(removals: &[ProfileRemoval]) -> Vec<u8> {
    let mut source = serde_json::to_vec_pretty(&Record {
        schema_version: SCHEMA_VERSION,
        kind: KIND.to_string(),
        removals: removals.to_vec(),
    })
    .expect("a record serializes");
    source.push(b'\n');
    source
}

/// The record under `root` as read, `None` where there is none, with its
/// removals. One replaced while it was read is read again.
fn read(root: &Path) -> Result<(Option<Vec<u8>>, Vec<ProfileRemoval>), DureBackendTransportError> {
    let path = root.join(PROFILE_REMOVALS_FILE);
    for _ in 0..ATTEMPTS {
        match ssh_references::read_catalog(&path) {
            Ok(None) => return Ok((None, Vec::new())),
            Ok(Some(source)) => {
                let removals = parse_profile_removals(&source)?;
                return Ok((Some(source), removals));
            }
            Err(_) => {}
        }
    }
    Err(unreadable())
}

/// The removals waiting to be handled; none where there is no record.
///
/// # Errors
/// When the record can't be read: it isn't an owner-only file, or its
/// format is one this build doesn't read. Nothing is known to have been
/// handled then.
pub fn profile_removals(root: &Path) -> Result<Vec<ProfileRemoval>, DureBackendTransportError> {
    read(root).map(|(_, removals)| removals)
}

/// Takes `handled` out of the record, keeping any removal added since they
/// were read.
///
/// # Errors
/// When the record can't be read or written, or kept changing.
pub fn clear_profile_removals(
    root: &Path,
    handled: &[ProfileRemoval],
) -> Result<(), DureBackendTransportError> {
    for _ in 0..ATTEMPTS {
        let (source, removals) = read(root)?;
        let Some(source) = source else { return Ok(()) };
        let kept: Vec<ProfileRemoval> = removals
            .iter()
            .filter(|removal| !handled.contains(removal))
            .cloned()
            .collect();
        if kept.len() == removals.len() {
            return Ok(());
        }
        match replace(root, &record_source(&kept), Some(&source)) {
            Err(Replace::Changed) => {}
            other => return other.map_err(|_| unwritable()),
        }
    }
    Err(unwritable())
}

/// The repair for a record that can't be read: an empty one renamed into its
/// place, whatever is there and whoever could read it, without reading it.
/// Only after every consent it could name is dropped.
///
/// # Errors
/// When nothing can be renamed into its place: a directory there, or a
/// folder this account can't write.
pub fn reset_profile_removals(root: &Path) -> Result<(), DureBackendTransportError> {
    let written = staged(root, &record_source(&[])).map_err(|_| unwritable())?;
    publish(root, written).map_err(|_| unwritable())
}

enum Replace {
    Changed,
    Failed,
}

/// Writes `source` as the record under `root`, owner-only, in place of
/// `expected` (`None`: none may be there): refused when it changed since.
/// Like the CLI's writer, it checks and then renames: two writers in the same
/// instant can both pass the check.
fn replace(root: &Path, source: &[u8], expected: Option<&[u8]>) -> Result<(), Replace> {
    let written = staged(root, source).map_err(|_| Replace::Failed)?;
    if current(&root.join(PROFILE_REMOVALS_FILE))?.as_deref() != expected {
        return Err(Replace::Changed);
    }
    publish(root, written).map_err(|_| Replace::Failed)
}

/// `source` in a new owner-only file beside the record, on the disk.
fn staged(root: &Path, source: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    let mut written = tempfile::Builder::new()
        .prefix(".backend-profile-removals-")
        .suffix(".tmp")
        .tempfile_in(root)?;
    written.write_all(source)?;
    written.as_file().sync_all()?;
    Ok(written)
}

/// `written` renamed into the record's place, and the rename on the disk.
fn publish(root: &Path, written: tempfile::NamedTempFile) -> std::io::Result<()> {
    written
        .persist(root.join(PROFILE_REMOVALS_FILE))
        .map_err(|error| error.error)?;
    std::fs::File::open(root)?.sync_all()
}

/// The record's bytes as they are now, `None` where there is none: only a
/// regular file's, opened without following a link or waiting on a pipe.
/// Anything else counts as changed.
fn current(path: &Path) -> Result<Option<Vec<u8>>, Replace> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Replace::Failed),
        Ok(metadata) if !metadata.is_file() => return Err(Replace::Changed),
        Ok(_) => {}
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| Replace::Changed)?;
    let mut source = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|_| Replace::Failed)?;
    Ok(Some(source))
}

#[cfg(test)]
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

    fn write(root: &Path, source: &[u8], mode: u32) {
        let path = root.join(PROFILE_REMOVALS_FILE);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn shared_records_are_read_and_refused_alike() {
        let shared = shared();
        let accepted = &shared["accepted"];
        let expected: Vec<ProfileRemoval> =
            serde_json::from_value(accepted["removals"].clone()).unwrap();
        assert_eq!(
            parse_profile_removals(accepted["record"].to_string().as_bytes()).unwrap(),
            expected
        );
        for case in shared["refused"].as_array().unwrap() {
            let source = case["source"]
                .as_str()
                .map_or_else(|| case["record"].to_string(), str::to_string);
            assert_eq!(
                parse_profile_removals(source.as_bytes()).unwrap_err().code,
                "backend_profile_removals_unreadable",
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn no_record_is_none_and_one_another_account_could_write_is_unreadable() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        write(
            root.path(),
            &record_source(&[removal("build-box", 5)]),
            0o600,
        );
        assert_eq!(
            profile_removals(root.path()).unwrap(),
            [removal("build-box", 5)]
        );
        write(
            root.path(),
            &record_source(&[removal("build-box", 5)]),
            0o644,
        );
        assert_eq!(
            profile_removals(root.path()).unwrap_err().code,
            "backend_profile_removals_unreadable"
        );
    }

    #[test]
    fn clearing_takes_out_what_was_handled_and_keeps_what_came_since() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            &record_source(&[removal("build-box", 5), removal("gpu-box", 7)]),
            0o600,
        );
        // build-box was removed again after the backend read it.
        write(
            root.path(),
            &record_source(&[removal("build-box", 9), removal("gpu-box", 7)]),
            0o600,
        );
        clear_profile_removals(
            root.path(),
            &[removal("build-box", 5), removal("gpu-box", 7)],
        )
        .unwrap();
        assert_eq!(
            profile_removals(root.path()).unwrap(),
            [removal("build-box", 9)]
        );
        let mode = std::fs::metadata(root.path().join(PROFILE_REMOVALS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // Nothing to clear writes nothing; no record stays none.
        let empty = tempfile::tempdir().unwrap();
        clear_profile_removals(empty.path(), &[removal("build-box", 5)]).unwrap();
        assert!(!empty.path().join(PROFILE_REMOVALS_FILE).exists());
    }

    #[test]
    fn reset_puts_an_empty_record_in_place_of_one_that_cant_be_read() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), b"{not json", 0o644);
        assert!(profile_removals(root.path()).is_err());
        reset_profile_removals(root.path()).unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        // One this account can't even open.
        write(root.path(), b"{not json", 0o000);
        reset_profile_removals(root.path()).unwrap();
        assert_eq!(profile_removals(root.path()).unwrap(), []);
        // And where there was none.
        let none = tempfile::tempdir().unwrap();
        reset_profile_removals(none.path()).unwrap();
        assert_eq!(profile_removals(none.path()).unwrap(), []);
    }
}
