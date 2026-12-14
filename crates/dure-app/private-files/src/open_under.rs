//! Opening a person's file inside a folder of theirs, by descriptor. The
//! folder is opened without following a link, then each part of the path
//! below it relative to the last (`openat`), again without following a link,
//! so a folder swapped for a link while the walk runs is never followed out
//! of the tree. The file must be a plain file this account owns, checked on
//! the descriptor that is then read (`fstat`).

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

/// The most parts a path below the folder may have.
const MAX_DEPTH: usize = 16;

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why.to_string())
}

/// Open the plain file at `relative` under `root` for reading.
///
/// `relative` must name plain parts only: no root, `.`, `..` or prefix, else
/// `InvalidInput`. `PermissionDenied` when `root` or any part is a link, a
/// part on the way is not a folder, or the file is not a plain file this
/// account owns. A missing part is `NotFound`.
pub fn open_owned_file_under(root: &Path, relative: &Path) -> io::Result<File> {
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => parts.push(name),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the path names more than plain parts",
                ));
            }
        }
    }
    let Some((file_name, folders)) = parts.split_last() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path names no file",
        ));
    };
    if parts.len() > MAX_DEPTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is too deep",
        ));
    }
    let root_path = c_string(root.as_os_str())?;
    // SAFETY: `root_path` is a valid C string for the call.
    let mut folder = owned(unsafe {
        libc::open(
            root_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })?;
    for name in folders {
        folder = open_at(
            folder.as_raw_fd(),
            name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )?;
    }
    let file = open_at(
        folder.as_raw_fd(),
        file_name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
    )?;
    // SAFETY: an all-zero `stat` is valid for the call to fill.
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `file` is an open descriptor and `status` a valid out-pointer.
    if unsafe { libc::fstat(file.as_raw_fd(), &mut status) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if status.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(refused("the path names no plain file"));
    }
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    if status.st_uid != unsafe { libc::geteuid() } {
        return Err(refused("another account owns the file"));
    }
    Ok(File::from(file))
}

fn c_string(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the path holds a NUL"))
}

fn open_at(folder: RawFd, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = c_string(name)?;
    // SAFETY: `folder` is an open folder and `name` a valid C string.
    owned(unsafe { libc::openat(folder, name.as_ptr(), flags) })
}

/// The descriptor an open returned, or why there is none: a link (which
/// `O_NOFOLLOW` refuses) or a part that is not a folder is refused.
fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(match error.raw_os_error() {
            Some(libc::ELOOP | libc::EMLINK) => refused("the path goes through a link"),
            Some(libc::ENOTDIR) => refused("a part of the path is not a folder"),
            _ => error,
        });
    }
    // SAFETY: the open returned a descriptor this function now owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::symlink;

    fn read(root: &Path, relative: &str) -> io::Result<String> {
        let mut text = String::new();
        open_owned_file_under(root, Path::new(relative))?.read_to_string(&mut text)?;
        Ok(text)
    }

    fn kind(result: io::Result<String>) -> io::ErrorKind {
        result.expect_err("refused").kind()
    }

    #[test]
    fn opens_a_plain_file_of_this_account_in_a_nested_folder() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("phone-1")).unwrap();
        fs::write(root.path().join("phone-1/0-image.png"), "picture").unwrap();
        assert_eq!(read(root.path(), "phone-1/0-image.png").unwrap(), "picture");
        assert_eq!(
            kind(read(root.path(), "phone-1/missing.png")),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn names_plain_parts_only() {
        let root = tempfile::tempdir().unwrap();
        for relative in [
            "../secret.png",
            "phone-1/../0-image.png",
            "/etc/passwd",
            "./0-image.png",
            "",
        ] {
            assert_eq!(
                kind(read(root.path(), relative)),
                io::ErrorKind::InvalidInput,
                "{relative:?}"
            );
        }
    }

    #[test]
    fn refuses_a_link_anywhere_on_the_way() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("chat-attachments");
        let elsewhere = base.path().join("elsewhere");
        fs::create_dir_all(root.join("phone-1")).unwrap();
        fs::create_dir_all(elsewhere.join("inner")).unwrap();
        fs::write(elsewhere.join("inner/0-image.png"), "theirs").unwrap();
        fs::write(elsewhere.join("0-image.png"), "theirs").unwrap();
        // The file itself, a folder mid-path swapped for a link, and the folder.
        symlink(
            elsewhere.join("0-image.png"),
            root.join("phone-1/linked.png"),
        )
        .unwrap();
        symlink(&elsewhere, root.join("swapped")).unwrap();
        for relative in [
            "phone-1/linked.png",
            "swapped/inner/0-image.png",
            "swapped/0-image.png",
        ] {
            assert_eq!(
                kind(read(&root, relative)),
                io::ErrorKind::PermissionDenied,
                "{relative}"
            );
        }
        let linked_root = base.path().join("linked-root");
        symlink(&elsewhere, &linked_root).unwrap();
        assert_eq!(
            kind(read(&linked_root, "0-image.png")),
            io::ErrorKind::PermissionDenied
        );
    }

    /// Not only a link out of the folder: one that stays inside it is
    /// refused too, where a check of the resolved path would let it pass.
    #[test]
    fn refuses_a_link_that_stays_inside_the_folder() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("chat-attachments");
        fs::create_dir_all(root.join("phone-1")).unwrap();
        fs::write(root.join("phone-1/0-image.png"), "picture").unwrap();
        symlink("phone-1", root.join("phone-2")).unwrap();
        symlink("0-image.png", root.join("phone-1/alias.png")).unwrap();
        assert_eq!(read(&root, "phone-1/0-image.png").unwrap(), "picture");
        for relative in ["phone-2/0-image.png", "phone-1/alias.png"] {
            assert_eq!(
                kind(read(&root, relative)),
                io::ErrorKind::PermissionDenied,
                "{relative}"
            );
        }
    }

    /// Any run: a plain file the system owns, reached without a link.
    #[test]
    fn refuses_a_file_the_system_owns() {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        // On macOS `/etc` itself is a link to this folder.
        let folder = Path::new(if cfg!(target_os = "macos") {
            "/private/etc"
        } else {
            "/etc"
        });
        let owned_by_root = fs::symlink_metadata(folder.join("passwd"))
            .is_ok_and(|status| status.is_file() && status.uid() == 0);
        assert!(owned_by_root, "this system keeps no root-owned passwd file");
        assert_eq!(
            kind(read(folder, "passwd")),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn refuses_what_is_not_a_plain_file() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("folder")).unwrap();
        let fifo = c_string(root.path().join("fifo").as_os_str()).unwrap();
        // SAFETY: `fifo` is a valid C string for the call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        fs::write(root.path().join("file"), "x").unwrap();
        for relative in ["folder", "fifo", "file/inside"] {
            assert_eq!(
                kind(read(root.path(), relative)),
                io::ErrorKind::PermissionDenied,
                "{relative}"
            );
        }
    }

    /// Only a test run as root can give a file to another account.
    #[test]
    fn refuses_a_file_another_account_owns() {
        // SAFETY: `geteuid` cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("0-image.png");
        fs::write(&file, "theirs").unwrap();
        std::os::unix::fs::chown(&file, Some(65_534), Some(65_534)).unwrap();
        assert_eq!(
            kind(read(root.path(), "0-image.png")),
            io::ErrorKind::PermissionDenied
        );
    }
}
