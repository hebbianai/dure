//! The removal on macOS and Linux, by open descriptors.

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::LeftFolders;
use crate::tighten::{Entries, status_of};

impl LeftFolders<'_> {
    pub(super) fn remove_changed_before(&self, parent: &Path, changed_before: SystemTime) -> usize {
        let Ok(path) = CString::new(parent.as_os_str().as_bytes()) else {
            return 0;
        };
        // `parent` itself may be a link, as macOS's `/tmp` is.
        // SAFETY: `path` is a valid C string for the call.
        let Some(parent) = owned(unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        }) else {
            return 0;
        };
        let Some(entries) = Entries::open(&parent) else {
            return 0;
        };
        // Read whole before any is removed.
        let named: Vec<CString> = entries
            .filter(|name| self.is_named(name.to_bytes()))
            .collect();
        named
            .iter()
            .filter(|name| self.remove(&parent, name, changed_before).is_some())
            .count()
    }

    /// Whether `name` in `folder` is one of the writer's files, or a link.
    fn is_writers(&self, folder: &OwnedFd, name: &CStr) -> bool {
        if !self
            .files
            .iter()
            .any(|known| known.as_bytes() == name.to_bytes())
        {
            return false;
        }
        // SAFETY: an all-zero `stat` is valid for the call to fill.
        let mut status: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `folder` is an open folder, `name` a valid C string and
        // `status` a valid out-pointer.
        let read = unsafe {
            libc::fstatat(
                folder.as_raw_fd(),
                name.as_ptr(),
                &mut status,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        read == 0 && matches!(status.st_mode & libc::S_IFMT, libc::S_IFREG | libc::S_IFLNK)
    }

    fn remove(&self, parent: &OwnedFd, name: &CStr, changed_before: SystemTime) -> Option<()> {
        // SAFETY: `parent` is an open folder and `name` a valid C string.
        let folder = owned(unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        let status = status_of(folder.as_raw_fd())?;
        // `st_mode` is 16 bits on macOS and 32 on Linux.
        #[allow(clippy::useless_conversion)]
        let mode = u32::from(status.st_mode) & 0o7777;
        // SAFETY: reads this process's effective user id.
        let ours = status.st_uid == unsafe { libc::geteuid() };
        // Writing a file in it changes the first, and its mode the second.
        let changed = status.st_mtime.max(status.st_ctime);
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(changed).ok()?);
        if !ours || mode != 0o700 || changed >= changed_before {
            return None;
        }
        let files: Vec<CString> = Entries::open(&folder)?.collect();
        // All of them are looked at before the first one goes.
        if !files.iter().all(|file| self.is_writers(&folder, file)) {
            return None;
        }
        for file in &files {
            unlink(&folder, file, 0)?;
        }
        unlink(parent, name, libc::AT_REMOVEDIR)
    }
}

fn unlink(folder: &OwnedFd, name: &CStr, flags: libc::c_int) -> Option<()> {
    // SAFETY: `folder` is an open folder and `name` a valid C string.
    (unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) } == 0).then_some(())
}

fn owned(fd: RawFd) -> Option<OwnedFd> {
    // SAFETY: a descriptor that isn't negative was just opened for the caller.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}
