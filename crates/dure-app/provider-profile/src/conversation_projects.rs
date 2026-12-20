//! The projects a provider's conversations belong to, for accounts that share
//! their conversations (#2046).
//!
//! agy finds the project a conversation names in the account it runs on, and
//! doesn't go on in the conversation without a record of it. The same record
//! holds what the person allowed in the project there: permissions, folders it
//! may write to, a setup script. So no record is shared, copied or changed. A
//! missing one is made with the project's ID and name only, as agy makes it
//! for a new project, and agy asks for the rest on that account.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::conversation_files::{entries, rename_noreplace};
use super::unique_sidecar_path;

/// The largest record read; agy's are a few kilobytes.
const MAX_RECORD_BYTES: u64 = 1024 * 1024;

/// What one account may learn of another's project. Every other field of a
/// record stays unread.
#[derive(Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
struct Project {
    id: String,
    #[serde(default)]
    name: String,
    /// Empty, as in a project that is new to agy.
    #[serde(skip_deserializing)]
    project_resources: Resources,
}

#[derive(Default, Serialize)]
struct Resources {}

/// Makes a record in `to` of each project only `from` has one of.
pub(super) fn introduce(from: &Path, to: &Path) -> std::io::Result<()> {
    for file in entries(from)? {
        let record = to.join(&file);
        if std::fs::symlink_metadata(&record).is_ok() {
            continue;
        }
        if let Some(project) = read(&from.join(&file)) {
            create(&record, &project)?;
        }
    }
    Ok(())
}

/// The project a file is the record of; none for any other file.
fn read(path: &Path) -> Option<Project> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return None;
    }
    let mut text = Vec::new();
    file.take(MAX_RECORD_BYTES).read_to_end(&mut text).ok()?;
    let project: Project = serde_json::from_slice(&text).ok()?;
    (path.file_name()?.to_str()? == format!("{}.json", project.id)).then_some(project)
}

/// Gives `project` its record at once or not at all. One that came there
/// meanwhile stays.
fn create(record: &Path, project: &Project) -> std::io::Result<()> {
    if let Some(folder) = record.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let unfinished = unique_sidecar_path(record, "project").map_err(std::io::Error::other)?;
    let made = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&unfinished)
        .and_then(|mut file| {
            file.write_all(&serde_json::to_vec_pretty(project)?)?;
            file.sync_all()
        })
        .and_then(|()| rename_noreplace(&unfinished, record));
    match made {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&unfinished);
            if error.kind() == ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}
