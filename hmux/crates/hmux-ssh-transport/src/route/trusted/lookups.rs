//! What `ssh-keygen -F` printed for one name in one known_hosts file, kept
//! while that file is byte for byte what it was read from.
//!
//! The desktop looks a Host's keys up for every connection it makes, and
//! `ssh-keygen` is a process of its own per name and file. Its answer depends
//! only on the name and the file's bytes. So a lookup reads the file once,
//! and `ssh-keygen` reads a private copy of exactly those bytes: an answer
//! kept for them can never come from other bytes. It is used again while the
//! file has the same device, inode, size, write time and digest. A run of
//! `ssh-keygen` that failed on bytes read here is not an empty file: it makes
//! the file unreadable, and it is never kept. Nothing here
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

/// A regular file's bytes and their state, from one open handle. `None` when
/// the file cannot be read whole here; then `ssh-keygen` alone reads it, as
/// without a memo.
fn read_whole(file: &Path) -> Option<(FileState, Vec<u8>)> {
    let mut options = fs::File::options();
    options.read(true);
    // A FIFO put in the file's place must not block the lookup.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let mut handle = options.open(file).ok()?;
    let metadata = handle.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_COPIED_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    (&mut handle)
        .take(MAX_COPIED_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_COPIED_BYTES {
        return None;
    }
    let (device, inode) = identity(&metadata);
    let state = FileState {
        device,
        inode,
        size: bytes.len() as u64,
        modified: metadata.modified().ok(),
        digest: Sha256::digest(&bytes).into(),
    };
    Some((state, bytes))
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
    let Some((state, bytes)) = read_whole(file) else {
        // What `ssh-keygen` makes of a file that cannot be read here is used
        // as it is, as without a memo: OpenSSH skips a known_hosts file it
        // cannot open, such as a global one only root may read.
        return search(keygen_program, name, file).map(|found| found.stdout);
    };
    let key = (name.to_owned(), file.to_path_buf());
    if let Some(kept) = lookups().get(&key)
        && kept.file == state
    {
        return Ok(kept.stdout.clone());
    }
    let unreadable = |error: std::io::Error| format!("it could not be copied to be read ({error})");
    let mut copy = tempfile::NamedTempFile::new().map_err(unreadable)?;
    copy.write_all(&bytes).map_err(unreadable)?;
    let found = search(keygen_program, name, copy.path())?;
    // It exits 0 when it found the name and 1 when it did not. Any other end
    // on bytes that were read, such as a crash, says nothing about them.
    if !matches!(found.status.code(), Some(0 | 1)) {
        let reason = found
            .stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(|| found.status.to_string(), str::to_owned);
        return Err(format!("ssh-keygen could not read it ({reason})"));
    }
    let stdout = found.stdout;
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

/// How `ssh-keygen -F name -f file` ended.
fn search(keygen_program: &OsStr, name: &str, file: &Path) -> Result<process::Finished, String> {
    let mut search = Command::new(keygen_program);
    search.args(["-F", name, "-f"]).arg(file);
    keygen(search)
}

#[cfg(test)]
mod tests;
