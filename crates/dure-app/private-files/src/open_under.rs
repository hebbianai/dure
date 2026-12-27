//! Opening a person's file inside a folder of theirs, by descriptor. The
//! folder is opened without following a link, then each part of the path
//! below it relative to the last (`openat`), again without following a link;
//! Windows compares the open file's own path instead. So a folder swapped for
//! a link while the walk runs is never followed out of the tree. The file must
//! be a plain file this account owns, checked on the descriptor that is then
//! read (`fstat`).

use std::fs::File;
use std::io;
use std::path::{Component, Path};

use crate::Entry;
use crate::entry::refused;

/// The most parts a path below the folder may have.
const MAX_DEPTH: usize = 16;

/// Open the plain file at `relative` under `root` for reading.
///
/// `relative` must name plain parts only: no root, `.`, `..` or prefix, else
/// `InvalidInput`. `PermissionDenied` when `root` or any part is a link, a
/// part on the way is not a folder, or the file is not a plain file this
/// account owns. A missing part is `NotFound`.
pub fn open_owned_file_under(root: &Path, relative: &Path) -> io::Result<File> {
    if relative.components().count() > MAX_DEPTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is too deep",
        ));
    }
    open_owned_file_judged(root, relative, |_, _| Ok(()))
}

/// [`open_owned_file_under`], where `judge` also has a say about each folder
/// on the way: `root` first, as 0, then each one below it by its depth, as it
/// stands open. What `judge` refuses is not walked through. From `/` as the
/// `root`, no link is followed anywhere, and the path may be as deep as one of
/// the system's.
///
/// # Errors
/// Those of [`open_owned_file_under`], and what `judge` answers.
pub fn open_owned_file_judged(
    root: &Path,
    relative: &Path,
    judge: impl Fn(usize, &Entry) -> io::Result<()>,
) -> io::Result<File> {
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
    let file = imp::open(root, folders, file_name, &judge)?;
    let entry = Entry::of(&file)?;
    if !entry.metadata().is_file() {
        return Err(refused("the path names no plain file"));
    }
    if !entry.is_this_accounts() {
        return Err(refused("another account owns the file"));
    }
    Ok(file)
}

#[cfg(windows)]
#[path = "open_under/windows.rs"]
mod imp;
#[cfg(all(test, windows))]
pub(crate) use imp::same_path;
#[cfg(unix)]
#[path = "open_under/unix.rs"]
mod imp;

#[cfg(all(test, unix))]
mod tests {
    use super::imp::c_string;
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
    fn asks_about_each_folder_on_the_way() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("a/b")).unwrap();
        fs::write(root.path().join("a/b/picture.png"), "picture").unwrap();
        let path = Path::new("a/b/picture.png");
        for last in 0..3 {
            let asked = std::cell::RefCell::new(Vec::new());
            let opened = open_owned_file_judged(root.path(), path, |depth, folder| {
                asked.borrow_mut().push(depth);
                assert!(folder.metadata().is_dir());
                if depth == last {
                    return Err(refused("not here"));
                }
                Ok(())
            });
            assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(asked.into_inner(), (0..=last).collect::<Vec<_>>());
        }
        assert!(open_owned_file_judged(root.path(), path, |_, _| Ok(())).is_ok());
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
