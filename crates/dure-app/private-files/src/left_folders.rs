//! Removing the folders a writer of temporary files left when its process
//! ended first.
//!
//! Like [`crate::tighten`], this goes by open descriptors, never by path:
//! each folder is opened without following a link, checked on that descriptor
//! (`fstat`), and emptied by name relative to it (`unlinkat`). It is never
//! recursive. Only a folder this account owns, private to it (`0700`), named
//! as the writer names one, old enough and holding nothing but the writer's
//! own file names is taken. A link among them goes, and its target stays.

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::tighten::{Entries, status_of};

/// How many letters or digits a temporary folder's name ends in, as Rust's
/// `tempfile` and Node's `mkdtemp` both make it.
const RANDOM_LENGTH: usize = 6;

/// The folders one writer makes.
#[derive(Clone, Copy, Debug)]
pub struct LeftFolders<'a> {
    /// What their names start with, before the random end.
    pub prefix: &'a str,
    /// Every file name the writer gives one.
    pub files: &'a [&'a str],
    /// How long ago a folder must last have changed to count as left.
    pub unchanged_for: Duration,
}

impl LeftFolders<'_> {
    /// Removes those in `parent`, and returns how many. One that does not
    /// match in every way, or can't be read, is left as it is.
    #[must_use]
    pub fn remove_from(&self, parent: &Path) -> usize {
        let Some(changed_before) = SystemTime::now().checked_sub(self.unchanged_for) else {
            return 0;
        };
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
        let named: Vec<CString> = entries.filter(|name| self.is_named(name)).collect();
        named
            .iter()
            .filter(|name| self.remove(&parent, name, changed_before).is_some())
            .count()
    }

    fn is_named(&self, name: &CStr) -> bool {
        name.to_bytes()
            .strip_prefix(self.prefix.as_bytes())
            .is_some_and(|random| {
                random.len() == RANDOM_LENGTH && random.iter().all(u8::is_ascii_alphanumeric)
            })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// A folder as the writer leaves one, holding `files`.
    fn left(parent: &Path, name: &str, files: &[&str]) -> PathBuf {
        let folder = parent.join(name);
        fs::create_dir(&folder).unwrap();
        for file in files {
            fs::write(folder.join(file), b"fixture").unwrap();
        }
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        folder
    }

    /// What the writer makes, taken as soon as it is there: a test can't
    /// set a folder's change time back.
    fn any_age() -> LeftFolders<'static> {
        LeftFolders {
            prefix: "left-",
            files: &["one", "two"],
            unchanged_for: Duration::ZERO,
        }
    }

    /// The change time has whole seconds, so wait for the next one.
    fn let_a_second_pass() {
        std::thread::sleep(Duration::from_millis(1_100));
    }

    #[test]
    fn takes_the_writers_own_folders_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path();
        left(parent, "left-Ab3dE6", &["one", "two"]);
        left(parent, "left-000000", &[]);
        let outside = parent.join("outside");
        fs::write(&outside, b"stays").unwrap();
        let linked = left(parent, "left-LinkIn", &["one"]);
        symlink(&outside, linked.join("two")).unwrap();

        let kept = [
            left(parent, "left-unknown", &["one"]),
            left(parent, "left-a-b3dE", &["one"]),
            left(parent, "other-Ab3dE6", &["one"]),
            left(parent, "left-Extra1", &["one", "three"]),
            left(parent, "left-Nested", &["one"]),
            left(parent, "left-OpenTo", &["one"]),
        ];
        fs::create_dir(kept[4].join("two")).unwrap();
        fs::write(kept[4].join("two/deep"), b"stays").unwrap();
        fs::set_permissions(&kept[5], fs::Permissions::from_mode(0o750)).unwrap();
        let elsewhere = left(parent, "elsewhere", &["one"]);
        symlink(&elsewhere, parent.join("left-Linked")).unwrap();
        fs::write(parent.join("left-AFile1"), b"stays").unwrap();
        let_a_second_pass();

        assert_eq!(any_age().remove_from(parent), 3);
        for gone in ["left-Ab3dE6", "left-000000", "left-LinkIn"] {
            assert!(!parent.join(gone).exists(), "{gone}");
        }
        assert_eq!(fs::read(&outside).unwrap(), b"stays");
        for kept in &kept {
            assert!(kept.is_dir(), "{}", kept.display());
        }
        assert!(kept[3].join("three").exists() && kept[3].join("one").exists());
        assert_eq!(fs::read(kept[4].join("two/deep")).unwrap(), b"stays");
        assert!(kept[4].join("one").exists());
        assert!(elsewhere.join("one").exists());
        assert!(parent.join("left-Linked").is_symlink());
        assert!(parent.join("left-AFile1").is_file());
    }

    #[test]
    fn a_folder_made_today_stays() {
        let root = tempfile::tempdir().unwrap();
        let today = left(root.path(), "left-Ab3dE6", &["one"]);
        // Set back, as a copy would be; its change time still tells.
        fs::File::open(&today)
            .unwrap()
            .set_modified(SystemTime::now() - 10 * DAY)
            .unwrap();
        let day_old = LeftFolders {
            unchanged_for: DAY,
            ..any_age()
        };
        assert_eq!(day_old.remove_from(root.path()), 0);
        assert!(today.join("one").exists());
    }

    #[test]
    fn a_parent_that_is_not_there_has_none() {
        assert_eq!(any_age().remove_from(Path::new("/nonexistent/parent")), 0);
    }
}
