//! Folders and files only this account can open: made, or checked and refused.
//! Unlike [`crate::is_this_accounts_folder`], a link is refused, and so is
//! anything its group or others can reach.

use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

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
#[must_use]
pub fn owner_only(metadata: &Metadata) -> bool {
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
}

/// # Errors
/// When `path` is missing, a link, no folder, or not [`owner_only`].
pub fn assert_owner_directory(path: &Path) -> Result<(), NotOwnerOnly> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(NotOwnerOnly::Refused(
            "backend root must be a non-symlink directory",
        ));
    }
    if !owner_only(&metadata) {
        return Err(NotOwnerOnly::Refused("backend root must be owner-only"));
    }
    Ok(())
}

/// # Errors
/// When `path` is missing, a link, no plain file, or not [`owner_only`].
pub fn assert_owner_regular_file(path: &Path) -> Result<(), NotOwnerOnly> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(NotOwnerOnly::Refused(
            "backend database must be a regular file",
        ));
    }
    if !owner_only(&metadata) {
        return Err(NotOwnerOnly::Refused("backend database must be owner-only"));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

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
