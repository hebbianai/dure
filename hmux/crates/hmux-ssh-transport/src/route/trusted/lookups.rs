//! What `ssh-keygen -F` printed for one name in one known_hosts file, kept
//! while that file is byte for byte what it was read from.
//!
//! The desktop looks a Host's keys up for every connection it makes, and
//! `ssh-keygen` is a process of its own per name and file. Its answer depends
//! only on the name and the file's bytes. So a lookup reads the file once,
//! and `ssh-keygen` reads a private copy of exactly those bytes: an answer
//! kept for them can never come from other bytes. It is used again while the
//! file has the same device, inode, size, write time and digest. A run of
//! `ssh-keygen` that failed on a file opened here is not an empty file: it
//! makes the file unreadable, and it is never kept. Nothing here
//! decides trust: the lines are read and judged exactly as without it. Dure's
//! own writes to a trust file forget every answer at once
//! ([`forget_known_host_lookups`]).

use super::{keygen, process};
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// How many answers are kept: a few names per Host, in a few files each.
const MAX_LOOKUPS: usize = 256;
/// A known_hosts file larger than this is read by `ssh-keygen` alone.
const MAX_COPIED_BYTES: u64 = 4 * 1024 * 1024;
/// A longer answer is not kept, so the memo stays a few MiB at most.
const MAX_KEPT_ANSWER_BYTES: usize = 64 * 1024;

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

/// What a lookup could read of a known_hosts file itself.
#[derive(Debug)]
enum Contents {
    /// It could not be opened here. OpenSSH skips a known_hosts file it
    /// cannot open, such as a global one only root may read, so what
    /// `ssh-keygen` makes of it is used as it is, as without a memo.
    Unopened,
    /// It was opened, but it is not a regular file or it is too large to be
    /// read whole here. `ssh-keygen` reads it alone, and nothing is kept.
    Unread,
    /// Its bytes and their state, from one open handle.
    Whole(FileState, Vec<u8>),
}

fn read_whole(file: &Path) -> Contents {
    let mut options = fs::File::options();
    options.read(true);
    // A FIFO put in the file's place must not block the lookup.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let Ok(mut handle) = options.open(file) else {
        return Contents::Unopened;
    };
    let Ok(metadata) = handle.metadata() else {
        return Contents::Unread;
    };
    if !metadata.is_file() || metadata.len() > MAX_COPIED_BYTES {
        return Contents::Unread;
    }
    let mut bytes = Vec::new();
    let read = (&mut handle)
        .take(MAX_COPIED_BYTES + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_COPIED_BYTES {
        return Contents::Unread;
    }
    let (device, inode) = identity(&metadata);
    let state = FileState {
        device,
        inode,
        size: bytes.len() as u64,
        modified: metadata.modified().ok(),
        digest: Sha256::digest(&bytes).into(),
    };
    Contents::Whole(state, bytes)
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
/// so the next lookup asks `ssh-keygen` again whatever the file shows.
pub fn forget_known_host_lookups() {
    lookups().clear();
}

/// The lines `ssh-keygen -F name -f file` prints, from the answer kept for
/// this name and file while the file is unchanged.
pub(super) fn lines_for(name: &str, file: &Path) -> Result<String, String> {
    lines_from(OsStr::new("ssh-keygen"), name, file)
}

/// [`lines_for`], asking `keygen_program`.
fn lines_from(keygen_program: &OsStr, name: &str, file: &Path) -> Result<String, String> {
    let (state, bytes) = match read_whole(file) {
        Contents::Unopened => return search(keygen_program, name, file).map(|found| found.stdout),
        Contents::Unread => return answer(search(keygen_program, name, file)?, file, file),
        Contents::Whole(state, bytes) => (state, bytes),
    };
    let key = (name.to_owned(), file.to_path_buf());
    if let Some(kept) = lookups().get(&key)
        && kept.file == state
    {
        return Ok(kept.stdout.clone());
    }
    let Some(copy) = private_copy(&bytes) else {
        // Without a temporary folder to copy to, the file itself is read, and
        // nothing is kept: its bytes may have changed since.
        return answer(search(keygen_program, name, file)?, file, file);
    };
    let stdout = answer(search(keygen_program, name, &copy)?, &copy, file)?;
    if stdout.len() <= MAX_KEPT_ANSWER_BYTES {
        let mut kept = lookups();
        if kept.len() >= MAX_LOOKUPS && !kept.contains_key(&key) {
            kept.clear();
        }
        kept.insert(
            key,
            Lookup {
                file: state,
                stdout: stdout.clone(),
            },
        );
    }
    Ok(stdout)
}

/// A private copy of `bytes` for `ssh-keygen` to read, closed here first:
/// Windows lets no other program open a file still open for writing. It is
/// removed when dropped.
fn private_copy(bytes: &[u8]) -> Option<tempfile::TempPath> {
    let mut copy = tempfile::NamedTempFile::new().ok()?;
    copy.write_all(bytes).ok()?;
    Some(copy.into_temp_path())
}

/// What `ssh-keygen` printed when it read `read` to its end: it exits 0 when
/// it found the name and 1 when it did not. Any other end, such as a crash,
/// says nothing about the file, which is then unreadable. The reason names
/// `file` where `ssh-keygen` named `read`.
fn answer(found: process::Finished, read: &Path, file: &Path) -> Result<String, String> {
    if matches!(found.status.code(), Some(0 | 1)) {
        return Ok(found.stdout);
    }
    let reason = found
        .stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or_else(
            || found.status.to_string(),
            |line| line.replace(&*read.to_string_lossy(), &file.to_string_lossy()),
        );
    Err(format!("ssh-keygen could not read it ({reason})"))
}

/// How `ssh-keygen -F name -f file` ended.
fn search(keygen_program: &OsStr, name: &str, file: &Path) -> Result<process::Finished, String> {
    let mut search = Command::new(keygen_program);
    search.args(["-F", name, "-f"]).arg(file);
    keygen(search)
}

#[cfg(test)]
mod tests;
