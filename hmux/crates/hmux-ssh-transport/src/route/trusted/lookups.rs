//! What `ssh-keygen -F` printed for one name in one known_hosts file, kept
//! while that file is byte for byte what it was read from.
//!
//! The desktop looks a Host's keys up for every connection it makes, and
//! `ssh-keygen` is a process of its own per name and file. Its answer depends
//! only on the name and the file's bytes, so a lookup reads the file and asks
//! again only when the bytes, or the file's device, inode, size or write time,
//! changed. A file that changed while `ssh-keygen` read it keeps nothing, so
//! an answer is never kept for bytes it did not come from. Nothing here
//! decides trust: the lines are read and judged exactly as without it. Dure's
//! own writes to a trust file forget every answer at once
//! ([`forget_known_host_lookups`]).

use super::{keygen, process};
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// How many answers are kept: a few names per Host, in a few files each.
const MAX_LOOKUPS: usize = 256;
/// A known_hosts file larger than this is read by `ssh-keygen` alone.
const MAX_HASHED_BYTES: u64 = 16 * 1024 * 1024;

/// A known_hosts file as one read saw it: where it lives on disk, its size and
/// write time, and a digest of its bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
struct FileState {
    device: u64,
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
    digest: [u8; 32],
}

impl FileState {
    /// `None` when the file cannot be read whole here; then `ssh-keygen`
    /// alone decides, as without a memo.
    fn of(file: &Path) -> Option<Self> {
        let metadata = fs::metadata(file).ok()?;
        if metadata.len() > MAX_HASHED_BYTES {
            return None;
        }
        let bytes = fs::read(file).ok()?;
        let (device, inode) = identity(&metadata);
        Some(Self {
            device,
            inode,
            size: bytes.len() as u64,
            modified: metadata.modified().ok(),
            digest: Sha256::digest(&bytes).into(),
        })
    }
}

#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn identity(_metadata: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

struct Lookup {
    file: FileState,
    stdout: String,
}

static LOOKUPS: LazyLock<Mutex<HashMap<(String, PathBuf), Lookup>>> = LazyLock::new(Mutex::default);

fn lookups() -> MutexGuard<'static, HashMap<(String, PathBuf), Lookup>> {
    LOOKUPS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets every answer kept. Called after Dure itself writes a trust file,
/// so the next lookup reads it again whatever the file shows.
pub fn forget_known_host_lookups() {
    lookups().clear();
}

/// The lines `ssh-keygen -F name -f file` prints, from the answer kept for
/// this name and file while the file is unchanged.
pub(super) fn lines_for(name: &str, file: &Path) -> Result<String, String> {
    let key = (name.to_owned(), file.to_path_buf());
    let before = FileState::of(file);
    if let Some(before) = &before
        && let Some(kept) = lookups().get(&key)
        && kept.file == *before
    {
        return Ok(kept.stdout.clone());
    }
    #[cfg(test)]
    tests::asked(file);
    let mut search = Command::new("ssh-keygen");
    search.args(["-F", name, "-f"]).arg(file);
    let found: process::Finished = keygen(search)?;
    // Kept only for the bytes `ssh-keygen` read: the same before and after.
    if let Some(before) = before
        && FileState::of(file).is_some_and(|after| after == before)
    {
        let mut kept = lookups();
        if kept.len() >= MAX_LOOKUPS && !kept.contains_key(&key) {
            kept.clear();
        }
        kept.insert(
            key,
            Lookup {
                file: before,
                stdout: found.stdout.clone(),
            },
        );
    }
    Ok(found.stdout)
}

#[cfg(test)]
mod tests;
