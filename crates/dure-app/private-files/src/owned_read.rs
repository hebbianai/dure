//! Reading a small file a person wrote to steer Dure, such as where phone
//! alerts go (`dure-phone-hub`'s `push/address.rs`), only when it can be
//! trusted to say what this account wrote.
//!
//! The file is opened without following a link and without waiting on a
//! pipe, then checked on that descriptor: a plain file this account owns,
//! that no other account may write. It is read whole up to a cap, and read
//! again for its size and time afterwards, so a file that changed while it
//! was read is refused rather than half taken.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read as _};
use std::path::Path;

use crate::Entry;
use crate::entry::{open_without_following, refused};

fn unusable(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

/// The whole of the file at `path`, at most `maximum_bytes`.
///
/// `NotFound` when nothing is there. `PermissionDenied` when `path` is a
/// link (also one that leads nowhere), not a plain file, owned by another
/// account, or writable by its group or by others (on Windows, open to them at all). `InvalidData` when it is
/// larger than `maximum_bytes` or changed while it was read.
pub fn read_owned_file(path: &Path, maximum_bytes: u64) -> io::Result<Vec<u8>> {
    let mut file = open_without_following(path, OpenOptions::new().read(true))?;
    let entry = Entry::of(&file)?;
    let before = entry.metadata();
    if !before.is_file() {
        return Err(refused("the path names no plain file"));
    }
    if !entry.is_this_accounts() {
        return Err(refused("another account owns the file"));
    }
    if let Some(why) = open_to_others(&entry) {
        return Err(refused(why));
    }
    if before.len() > maximum_bytes {
        return Err(unusable("the file is too large"));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if !unchanged(&file, before, bytes.len())? {
        return Err(unusable("the file changed while it was read"));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_to_others(entry: &Entry) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt as _;
    (entry.metadata().mode() & 0o022 != 0).then_some("another account may write the file")
}

/// On Windows a file others may open at all is refused, also where they could
/// only read it: nothing Dure reads this way is meant for them.
#[cfg(windows)]
fn open_to_others(entry: &Entry) -> Option<&'static str> {
    (!entry.kept_from_others()).then(|| {
        entry
            .way_out()
            .unwrap_or("another account may open the file")
    })
}

fn unchanged(file: &File, before: &Metadata, read: usize) -> io::Result<bool> {
    let after = file.metadata()?;
    Ok(read as u64 == before.len()
        && after.len() == before.len()
        && after.modified()? == before.modified()?)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn kind(result: io::Result<Vec<u8>>) -> io::ErrorKind {
        result.expect_err("refused").kind()
    }

    fn write(path: &Path, bytes: &[u8], mode: u32) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn reads_a_plain_file_of_this_account_that_only_it_may_write() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        for mode in [0o600, 0o644, 0o400] {
            write(&path, b"{}", mode);
            assert_eq!(read_owned_file(&path, 16).unwrap(), b"{}", "{mode:o}");
        }
        assert_eq!(
            kind(read_owned_file(&folder.path().join("missing"), 16)),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn refuses_a_file_others_may_write_a_link_or_a_folder() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        for mode in [0o620, 0o602, 0o666] {
            write(&path, b"{}", mode);
            assert_eq!(
                kind(read_owned_file(&path, 16)),
                io::ErrorKind::PermissionDenied,
                "{mode:o}"
            );
        }
        write(&path, b"{}", 0o600);
        let link = folder.path().join("link.json");
        symlink(&path, &link).unwrap();
        assert_eq!(
            kind(read_owned_file(&link, 16)),
            io::ErrorKind::PermissionDenied
        );
        // A link that leads nowhere is still a link, not a missing file.
        let dangling = folder.path().join("dangling.json");
        symlink(folder.path().join("nowhere"), &dangling).unwrap();
        assert_eq!(
            kind(read_owned_file(&dangling, 16)),
            io::ErrorKind::PermissionDenied
        );
        let inner = folder.path().join("folder.json");
        fs::create_dir(&inner).unwrap();
        assert_eq!(
            kind(read_owned_file(&inner, 16)),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn refuses_a_file_past_its_cap_and_waits_on_no_pipe() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        write(&path, &[b'x'; 17], 0o600);
        assert_eq!(kind(read_owned_file(&path, 16)), io::ErrorKind::InvalidData);
        assert_eq!(read_owned_file(&path, 17).unwrap().len(), 17);
        let pipe = folder.path().join("pipe.json");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a valid C string for the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert_eq!(
            kind(read_owned_file(&pipe, 16)),
            io::ErrorKind::PermissionDenied
        );
    }
}
