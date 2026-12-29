//! Folders and files only this account can open: made, or checked and refused.
//! Unlike [`crate::is_this_accounts_folder`], a link is refused, and so is
//! anything its group or others can reach.

#[cfg(unix)]
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

use crate::Entry;

/// Why a folder or file is not taken as this account's alone.
#[derive(Debug)]
pub enum NotOwnerOnly {
    /// It could not be read or made.
    Io(io::Error),
    /// It is a link or of another kind, or others can open it.
    Refused(&'static str),
}

impl std::fmt::Display for NotOwnerOnly {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Refused(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for NotOwnerOnly {}

impl From<io::Error> for NotOwnerOnly {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Whether what `metadata` describes is this account's, with no access for
/// its group or others.
#[cfg(unix)]
#[must_use]
pub fn owner_only(metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
}

/// On Windows a folder that only lacks this account as its owner gets it.
///
/// # Errors
/// When `path` is missing, a link, no folder, or not [`Entry::owner_only`].
pub fn assert_owner_directory(path: &Path) -> Result<(), NotOwnerOnly> {
    let entry = Entry::kept_at(path)?;
    if !entry.metadata().is_dir() || entry.is_link() {
        return Err(NotOwnerOnly::Refused(
            "backend root must be a non-symlink directory",
        ));
    }
    refuse_others(&entry, "backend root must be owner-only")
}

/// The folder `path`, of which [`Entry::only_owner_changes`] holds. It is for
/// one whose files are each checked too, such as Dure's own at the top of the
/// profile. On macOS and Linux this is [`assert_owner_directory`].
///
/// # Errors
/// When `path` is missing, a link, no folder, another account's, or others may
/// change it.
pub fn assert_only_owner_writes(path: &Path) -> Result<(), NotOwnerOnly> {
    #[cfg(unix)]
    return assert_owner_directory(path);
    #[cfg(windows)]
    {
        let entry = Entry::at(path)?;
        if !entry.metadata().is_dir() || entry.is_link() {
            return Err(NotOwnerOnly::Refused("it must be a folder and no link"));
        }
        if entry.only_owner_changes() {
            return Ok(());
        }
        Err(NotOwnerOnly::Refused(
            entry
                .way_out()
                .unwrap_or("other accounts may change what is in it"),
        ))
    }
}

/// On Windows a file that only lacks this account as its owner gets it.
///
/// # Errors
/// When `path` is missing, a link, no plain file, or not [`Entry::owner_only`].
pub fn assert_owner_regular_file(path: &Path) -> Result<(), NotOwnerOnly> {
    let entry = Entry::kept_at(path)?;
    if !entry.metadata().is_file() || entry.is_link() {
        return Err(NotOwnerOnly::Refused(
            "backend database must be a regular file",
        ));
    }
    refuse_others(&entry, "backend database must be owner-only")
}

fn refuse_others(entry: &Entry, why: &'static str) -> Result<(), NotOwnerOnly> {
    if entry.owner_only() {
        return Ok(());
    }
    Err(NotOwnerOnly::Refused(entry.way_out().unwrap_or(why)))
}

/// The canonical path of the folder `name` in `parent`, made private if it
/// is missing.
///
/// # Errors
/// When it cannot be made, or one that exists fails [`assert_owner_directory`].
pub fn ensure_owner_subdirectory(parent: &Path, name: &str) -> Result<PathBuf, NotOwnerOnly> {
    let path = parent.join(name);
    match crate::create_private_directory(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    assert_owner_directory(&path)?;
    Ok(path.canonicalize()?)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt, symlink};

    /// Whoever runs the tests as root owns `/` too.
    #[test]
    fn a_folder_of_another_account_is_not_this_ones() {
        // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let entry = crate::Entry::at(Path::new("/")).unwrap();
        assert!(!entry.is_this_accounts() && !entry.owner_only());
        assert!(assert_owner_directory(Path::new("/")).is_err());
    }

    #[test]
    fn makes_a_private_folder_and_takes_it_again() {
        let base = tempfile::tempdir().unwrap();
        let made = ensure_owner_subdirectory(base.path(), "kept").unwrap();
        assert_eq!(fs::metadata(&made).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            ensure_owner_subdirectory(base.path(), "kept").unwrap(),
            made
        );
    }

    #[test]
    fn refuses_links_and_what_others_can_open() {
        let base = tempfile::tempdir().unwrap();
        let folder = ensure_owner_subdirectory(base.path(), "kept").unwrap();
        symlink(&folder, base.path().join("linked")).unwrap();
        let file = folder.join("file");
        drop(crate::create_private_file(&file).unwrap());
        symlink(&file, folder.join("linked-file")).unwrap();
        assert!(assert_owner_regular_file(&file).is_ok());

        let refused = |result| matches!(result, Err(NotOwnerOnly::Refused(_)));
        assert!(refused(
            ensure_owner_subdirectory(base.path(), "linked").map(drop)
        ));
        assert!(refused(assert_owner_regular_file(
            &folder.join("linked-file")
        )));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(refused(assert_owner_regular_file(&file)));
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(refused(assert_owner_directory(&folder)));
        assert!(matches!(
            assert_owner_directory(&base.path().join("missing")),
            Err(NotOwnerOnly::Io(error)) if error.kind() == io::ErrorKind::NotFound
        ));
    }
}
