//! Setting a tree of a person's files to private modes, at the app's start.
//!
//! The walk goes by open descriptors, never by path: the root is opened as a
//! folder without following a link, and each entry is opened relative to its
//! folder (`openat`) without following a link, then checked on that
//! descriptor (`fstat`) and changed through it (`fchmod`). A folder swapped
//! for a link while the walk runs is never followed, so nothing outside the
//! tree is changed. Only entries this account owns, on the root's device,
//! are touched, and only their group and other bits are cleared.

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::PARTIAL_PREFIX;

/// How deep the walk goes. The trees it serves are two folders deep.
const MAX_DEPTH: usize = 16;

/// How old a partial file is before the walk takes it for one a writer left.
const STALE_PARTIAL: Duration = Duration::from_secs(60 * 60);

/// What [`tighten`] changed and could not change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tightened {
    pub folders: usize,
    pub files: usize,
    /// Files left as they are because they have other names, which may be
    /// outside the tree.
    pub linked_files: usize,
    /// Partial files a writer that stopped left behind, removed.
    pub reaped: usize,
    /// Entries that could not be opened, read or changed.
    pub failed: usize,
}

/// Clear the group and other bits of every folder and plain file under
/// `root` that this account owns: see the module's header. Nothing is done
/// when `root` is missing or is a link.
#[must_use]
pub fn tighten(root: &Path) -> Tightened {
    let mut tightened = Tightened::default();
    let Ok(path) = CString::new(root.as_os_str().as_bytes()) else {
        tightened.failed += 1;
        return tightened;
    };
    // SAFETY: `path` is a valid C string for the call.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let error = std::io::Error::last_os_error().raw_os_error();
        if !matches!(error, Some(libc::ENOENT | libc::ELOOP | libc::ENOTDIR)) {
            tightened.failed += 1;
        }
        return tightened;
    }
    // SAFETY: `open` returned a descriptor this function now owns.
    let folder = unsafe { OwnedFd::from_raw_fd(fd) };
    let Some(status) = status_of(folder.as_raw_fd()) else {
        tightened.failed += 1;
        return tightened;
    };
    // SAFETY: reads this process's effective user id.
    let owner = unsafe { libc::geteuid() };
    if status.st_uid != owner {
        return tightened;
    }
    let walk = Walk {
        owner,
        device: status.st_dev,
        stale_before: SystemTime::now()
            .checked_sub(STALE_PARTIAL)
            .unwrap_or(SystemTime::UNIX_EPOCH),
    };
    walk.folder(&folder, &status, 0, &mut tightened);
    tightened
}

struct Walk {
    owner: libc::uid_t,
    device: libc::dev_t,
    stale_before: SystemTime,
}

impl Walk {
    fn folder(
        &self,
        folder: &OwnedFd,
        status: &libc::stat,
        depth: usize,
        tightened: &mut Tightened,
    ) {
        clear_open_bits(
            folder.as_raw_fd(),
            status,
            &mut tightened.folders,
            &mut tightened.failed,
        );
        if depth >= MAX_DEPTH {
            tightened.failed += 1;
            return;
        }
        let Some(entries) = Entries::open(folder) else {
            tightened.failed += 1;
            return;
        };
        for name in entries {
            self.entry(folder, &name, depth, tightened);
        }
    }

    fn entry(&self, folder: &OwnedFd, name: &CStr, depth: usize, tightened: &mut Tightened) {
        // SAFETY: `folder` is an open folder and `name` a valid C string.
        let fd = unsafe {
            libc::openat(
                folder.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            // A link is left as it is; anything else is a failure.
            let error = std::io::Error::last_os_error().raw_os_error();
            if !matches!(error, Some(libc::ELOOP | libc::EMLINK | libc::ENOENT)) {
                tightened.failed += 1;
            }
            return;
        }
        // SAFETY: `openat` returned a descriptor this function now owns.
        let entry = unsafe { OwnedFd::from_raw_fd(fd) };
        let Some(status) = status_of(entry.as_raw_fd()) else {
            tightened.failed += 1;
            return;
        };
        if status.st_uid != self.owner || status.st_dev != self.device {
            return;
        }
        match status.st_mode & libc::S_IFMT {
            libc::S_IFDIR => self.folder(&entry, &status, depth + 1, tightened),
            libc::S_IFREG if status.st_nlink > 1 => tightened.linked_files += 1,
            libc::S_IFREG if self.stale_partial(name, &status) => {
                // SAFETY: `folder` is an open folder and `name` a valid C string.
                if unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) } == 0 {
                    tightened.reaped += 1;
                } else {
                    tightened.failed += 1;
                }
            }
            libc::S_IFREG => {
                clear_open_bits(
                    entry.as_raw_fd(),
                    &status,
                    &mut tightened.files,
                    &mut tightened.failed,
                );
            }
            _ => {}
        }
    }

    /// A file a writer left under its partial name an hour or more ago.
    fn stale_partial(&self, name: &CStr, status: &libc::stat) -> bool {
        let modified = SystemTime::UNIX_EPOCH
            + Duration::from_secs(u64::try_from(status.st_mtime).unwrap_or_default());
        name.to_bytes().starts_with(PARTIAL_PREFIX.as_bytes()) && modified < self.stale_before
    }
}

/// Clear the group and other bits of the open entry, if any are set.
fn clear_open_bits(fd: RawFd, status: &libc::stat, changed: &mut usize, failed: &mut usize) {
    // `st_mode` is 16 bits on macOS and 32 on Linux.
    #[allow(clippy::useless_conversion)]
    let mode = u32::from(status.st_mode) & 0o7777;
    if mode & 0o077 == 0 {
        return;
    }
    // SAFETY: `fd` is an open descriptor.
    if unsafe { libc::fchmod(fd, (mode & !0o077) as libc::mode_t) } == 0 {
        *changed += 1;
    } else {
        *failed += 1;
    }
}

pub(crate) fn status_of(fd: RawFd) -> Option<libc::stat> {
    // SAFETY: an all-zero `stat` is valid for the call to fill.
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is an open descriptor and `status` a valid out-pointer.
    (unsafe { libc::fstat(fd, &mut status) } == 0).then_some(status)
}

/// The names in an open folder, read through a descriptor of their own.
pub(crate) struct Entries(*mut libc::DIR);

impl Entries {
    pub(crate) fn open(folder: &OwnedFd) -> Option<Self> {
        // SAFETY: `folder` is an open descriptor; the copy is owned by the
        // listing, and closed with it (or here when the listing fails).
        let copy = unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if copy < 0 {
            return None;
        }
        // SAFETY: `copy` is an open folder descriptor this listing takes.
        let listing = unsafe { libc::fdopendir(copy) };
        if listing.is_null() {
            // SAFETY: `fdopendir` did not take `copy`.
            unsafe { libc::close(copy) };
            return None;
        }
        Some(Self(listing))
    }
}

impl Iterator for Entries {
    type Item = CString;

    fn next(&mut self) -> Option<CString> {
        loop {
            // SAFETY: the listing is open until this value drops.
            let entry = unsafe { libc::readdir(self.0) };
            if entry.is_null() {
                return None;
            }
            // SAFETY: `readdir` returned an entry whose name is a C string.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                return Some(name.to_owned());
            }
        }
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        // SAFETY: the listing was opened by `fdopendir` and is closed once.
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn set(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn clears_group_and_other_bits_once_and_never_through_a_link() {
        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("chat-attachments");
        let folder = tree.join("conversation-1");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("shot.png"), b"x").unwrap();
        fs::write(folder.join("done.png"), b"y").unwrap();
        fs::write(folder.join("read-only.png"), b"z").unwrap();
        set(&tree, 0o755);
        set(&folder, 0o755);
        set(&folder.join("shot.png"), 0o644);
        set(&folder.join("done.png"), 0o600);
        set(&folder.join("read-only.png"), 0o444);
        // A link out of the tree, to a folder and a file that keep their modes.
        let outside = root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        set(&outside, 0o755);
        std::os::unix::fs::symlink(&outside, folder.join("link")).unwrap();
        // A file with another name outside the tree keeps its mode there.
        let shared = root.path().join("shared.txt");
        fs::write(&shared, b"w").unwrap();
        set(&shared, 0o644);
        fs::hard_link(&shared, folder.join("shared.txt")).unwrap();

        assert_eq!(
            tighten(&tree),
            Tightened {
                folders: 2,
                files: 2,
                linked_files: 1,
                ..Tightened::default()
            }
        );
        assert_eq!(mode(&tree), 0o700);
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join("shot.png")), 0o600);
        // Only group and other bits go: the owner's stay as they were.
        assert_eq!(mode(&folder.join("read-only.png")), 0o400);
        assert_eq!(mode(&outside), 0o755);
        assert_eq!(mode(&shared), 0o644);
        // Once is enough.
        assert_eq!(
            tighten(&tree),
            Tightened {
                linked_files: 1,
                ..Tightened::default()
            }
        );
    }

    #[test]
    fn does_nothing_for_a_missing_or_linked_root() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(tighten(&root.path().join("missing")), Tightened::default());
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        set(&target, 0o755);
        let linked = root.path().join("linked");
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        assert_eq!(tighten(&linked), Tightened::default());
        assert_eq!(mode(&target), 0o755);
    }

    #[test]
    fn removes_a_partial_file_left_an_hour_ago_and_keeps_a_fresh_one() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join(format!("{PARTIAL_PREFIX}1-old"));
        let fresh = root.path().join(format!("{PARTIAL_PREFIX}2-new"));
        fs::write(&stale, b"part").unwrap();
        fs::write(&fresh, b"part").unwrap();
        set(&stale, 0o600);
        set(&fresh, 0o600);
        fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
        let tightened = tighten(root.path());
        assert_eq!(tightened.reaped, 1);
        assert!(!stale.exists());
        assert!(fresh.exists());
    }

    /// Only a test run as root can give a file to another account.
    #[test]
    fn leaves_what_another_account_owns() {
        // SAFETY: reads this process's effective user id.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let theirs = root.path().join("theirs.png");
        fs::write(&theirs, b"x").unwrap();
        set(&theirs, 0o644);
        std::os::unix::fs::chown(&theirs, Some(65_534), Some(65_534)).unwrap();
        let _ = tighten(root.path());
        assert_eq!(mode(&theirs), 0o644);
    }
}
