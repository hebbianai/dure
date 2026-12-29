//! Bounded owner-only records shared by descriptors and backend policy.
use crate::{ControlPlaneError, now_ms};
use dure_private_files::Entry;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, ControlPlaneError> {
    read_bounded(path, 16 * 1024)
}

pub(crate) fn read_bounded(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Option<Vec<u8>>, ControlPlaneError> {
    let mut file = match open_for_read(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let entry = Entry::of(&file)?;
    let metadata = entry.metadata();
    if !private_file(&entry) {
        #[cfg(windows)]
        if entry.way_out().is_some() {
            return Err(refusal(path, &entry).into());
        }
        return Err(ControlPlaneError::Invalid(
            "private record must be an owner-only regular file",
        ));
    }
    if metadata.len() > maximum_bytes {
        return Err(ControlPlaneError::Invalid("private record is too large"));
    }
    let mut source = Vec::with_capacity(metadata.len() as usize);
    let mut bounded = std::io::Read::take(&mut file, maximum_bytes.saturating_add(1));
    std::io::Read::read_to_end(&mut bounded, &mut source)?;
    let after = file.metadata()?;
    if source.len() as u64 != metadata.len()
        || after.len() != metadata.len()
        || after.modified()? != metadata.modified()?
    {
        return Err(ControlPlaneError::Invalid(
            "private record changed while it was read",
        ));
    }
    Ok(Some(source))
}

pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), ControlPlaneError> {
    let mut source =
        serde_json::to_vec(value).map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    source.push(b'\n');
    write_bytes(path, &source)
}

/// Replace `path` with `bytes`, owner-only, durably: a reader sees the old
/// file or the new one whole.
pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), ControlPlaneError> {
    replace_bytes(path, bytes, 0o600)
}

/// `write_bytes` with an owner-only file `mode`, such as an executable's.
pub(crate) fn replace_bytes(path: &Path, bytes: &[u8], mode: u32) -> Result<(), ControlPlaneError> {
    publish(path, bytes, mode, |temporary| replace(temporary, path))
}

/// Create `path` with `bytes`, owner-only and durably, unless something is
/// there already: then it stays as it is and this returns false.
pub(crate) fn create_bytes(path: &Path, bytes: &[u8]) -> Result<bool, ControlPlaneError> {
    publish(path, bytes, 0o600, |temporary| {
        #[cfg(unix)]
        {
            let linked = fs::hard_link(temporary, path);
            fs::remove_file(temporary)?;
            linked
        }
        #[cfg(windows)]
        place_new(temporary, path)
    })
    .map(|()| true)
    .or_else(|error| match error {
        ControlPlaneError::Io(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        error => Err(error),
    })
}

/// Publish without overwriting a concurrent winner. On Windows a hard link
/// would give the published file two names until cleanup, so another reader
/// (or the next backend after a crash) would have to refuse it.
#[cfg(windows)]
pub(crate) fn place_new(temporary: &Path, path: &Path) -> io::Result<()> {
    if !private_file(&Entry::at(temporary)?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    tempfile::TempPath::try_from_path(temporary)?
        .persist_noclobber(path)
        .map_err(|error| error.error)
}

/// Write `bytes` to a new temporary file next to `path`, then `place` it.
fn publish(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    place: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), ControlPlaneError> {
    if mode & 0o077 != 0 {
        return Err(ControlPlaneError::Invalid(
            "private record mode must be owner-only",
        ));
    }
    #[cfg(windows)]
    private_parent(path)?;
    let temporary = path.with_extension(format!("tmp-{}-{}", std::process::id(), now_ms()?));
    #[cfg(windows)]
    let mut file = dure_private_files::create_private_file(&temporary)?;
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        place(&temporary)?;
        sync_directory(
            path.parent()
                .ok_or(ControlPlaneError::Invalid("invalid private record path"))?,
        )?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// The catalog and consent key use an exclusive create with O_NOFOLLOW
/// explicitly set on Unix. Keep those flags and the original I/O errors.
pub(crate) fn create_without_following(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    return OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path);
    #[cfg(windows)]
    {
        private_parent(path)?;
        dure_private_files::create_private_file(path)
    }
}

/// The hub distinguishes ELOOP from a permissions failure. The portable
/// opener maps both to PermissionDenied on Unix.
pub(crate) fn open_for_read(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    return OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    #[cfg(windows)]
    {
        let before = private_parent(path)?;
        let open = || {
            // One an administrator's program left gets this account as its owner.
            Entry::kept_at(path)?;
            dure_private_files::open_without_following(path, OpenOptions::new().read(true))
        };
        let mut file = open();
        // While a writer puts its new file here, Windows lets nobody in.
        for _ in 0..REPLACEMENT_RETRIES {
            match &file {
                Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    file = open();
                }
                _ => break,
            }
        }
        if private_parent(path)?.id() != before.id() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file
    }
}

#[cfg(windows)]
const ERROR_SHARING_VIOLATION: i32 = 32;
#[cfg(windows)]
const REPLACEMENT_RETRIES: u8 = 50;

/// Why `entry` at `path` is refused, with what the person can do about it.
#[cfg(windows)]
pub(crate) fn refusal(path: &Path, entry: &Entry) -> io::Error {
    let why = entry
        .way_out()
        .unwrap_or("it isn't a file or folder of this account alone");
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{}: {why}", path.display()),
    )
}

#[cfg(any(windows, test))]
fn private_parent(path: &Path) -> io::Result<Entry> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = Entry::kept_at(folder)?;
    // Each file in it is checked by itself.
    if !parent.metadata().is_dir() || parent.is_link() || !parent.only_owner_changes() {
        #[cfg(windows)]
        return Err(refusal(folder, &parent));
        #[cfg(unix)]
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(parent)
}

pub(crate) fn private_file(entry: &Entry) -> bool {
    entry.metadata().is_file()
        && !entry.is_link()
        && entry.owner_only()
        && (cfg!(unix) || entry.links() == 1)
}

/// Preserve the underlying I/O error, including the system code.
#[cfg(unix)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    hmux_local_platform::private_storage::sync_directory(path).map_err(Into::into)
}

/// Hmux syncs only folders it made itself. One here may also have been made
/// by hand, and keep others out by the list of the folder it is in.
#[cfg(windows)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    let folder = dure_private_files::open_without_following(path, OpenOptions::new().write(true))?;
    let entry = Entry::of(&folder)?;
    if !entry.metadata().is_dir() || !entry.only_owner_changes() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    folder.sync_all()
}

/// Preserve the original read after the caller's Unix checks.
#[cfg(unix)]
pub(crate) fn read_checked(path: &Path, _: &Entry, _: u64) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Windows reads through the checked handle. Opening by name after
/// checking metadata could otherwise follow a substituted reparse point.
#[cfg(windows)]
pub(crate) fn read_checked(path: &Path, before: &Entry, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = open_for_read(path)?;
    let opened = Entry::of(&file)?;
    if opened.id() != before.id() || !private_file(&opened) || opened.metadata().len() > limit {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

/// Publish a private file in one rename. A link at `target`, or a file others
/// may open, is replaced itself: nothing of it stays.
pub(crate) fn replace(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    private_parent(target)?;
    #[cfg(windows)]
    if !private_file(&Entry::at(source)?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    dure_private_files::replace_file(source, target)
}

/// Windows cannot lock a directory as an ordinary file. Keep a private file
/// in that directory for the lifetime lock and never unlink it on release.
#[cfg(any(windows, test))]
pub(crate) fn open_private_lock(path: &Path) -> io::Result<File> {
    let before = private_parent(path)?;
    let file = hmux_local_platform::private_storage::open_lock_file(path)?;
    let opened = Entry::of(&file)?;
    // A folder moved out and back between observations cannot be detected.
    let after = private_parent(path)?;
    if opened.links() != 1
        || !private_file(&opened)
        || opened.id() != Entry::at(path)?.id()
        || after.id() != before.id()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

/// Windows reports ERROR_LOCK_VIOLATION instead of WouldBlock.
pub(crate) fn lock_contended(error: &io::Error) -> bool {
    error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_a_record_never_clobbers_the_winner_or_leaves_a_second_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("private");
        dure_private_files::create_private_directory(&folder).unwrap();
        let path = folder.join("record");
        assert!(create_bytes(&path, b"first").unwrap());
        let first = Entry::at(&path).unwrap();
        assert!(first.owner_only());
        assert!(!create_bytes(&path, b"second").unwrap());
        let kept = Entry::at(&path).unwrap();
        assert_eq!(kept.id(), first.id());
        assert_eq!(kept.links(), 1);
        assert_eq!(read(&path).unwrap().unwrap(), b"first");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }

    #[test]
    fn a_private_lock_reopens_the_same_file_and_refuses_a_second_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("private");
        dure_private_files::create_private_directory(&folder).unwrap();
        let lock = folder.join("lock");
        let first = open_private_lock(&lock).unwrap();
        let entry = Entry::of(&first).unwrap();
        assert!(entry.owner_only());
        let next = open_private_lock(&lock).unwrap();
        assert_eq!(entry.id(), Entry::of(&next).unwrap().id());
        fs::hard_link(&lock, root.path().join("alias")).unwrap();
        assert!(open_private_lock(&lock).is_err());
    }
}
