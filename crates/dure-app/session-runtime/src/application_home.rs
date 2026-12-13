//! The Dure application home (`~/.dure`, or `DURE_HOME`;
//! [`crate::host_command::application_home_under`]) is private to the account
//! that uses it. This is the one owner of its mode: every path that can
//! create the home calls [`ensure_application_home`] first.
//!
//! - **Missing:** it is created owner-only, with any missing folder above it:
//!   `0700` on Unix, and on Windows a protected DACL for the owner and
//!   SYSTEM, as Hmux creates its own state (`hmux_local_platform`'s private
//!   storage).
//! - **A folder this account owns:** `0700` on Unix, set through a handle
//!   opened without following a link. On Windows its ACL is left as it is.
//! - **Owned by another account:** refused; nothing is changed.
//! - **A link:** left to its target, which keeps its own mode; `dure doctor`
//!   says when that target is open to other accounts.
//!
//! The CLI keeps the same rule in `cli/lib/app-control-location.mjs`
//! (`ensureAppRoot`).

use std::io;
use std::path::{Path, PathBuf};

/// What [`ensure_application_home`] found and did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplicationHome {
    /// It was missing and is created owner-only.
    Created,
    /// It was owner-only already.
    Private,
    /// Other accounts could open it; now only its owner can.
    Tightened,
    /// It is a link, left to its target.
    Linked,
    /// It exists on a system whose access is not a mode (Windows): left as
    /// it is.
    Kept,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplicationHomeError {
    #[error("the Dure home {0} belongs to another account")]
    ForeignOwner(PathBuf),
    #[error("the Dure home {0} is not a folder")]
    NotAFolder(PathBuf),
    #[error("could not keep the Dure home {path} private: {source}")]
    Io { path: PathBuf, source: io::Error },
}

impl ApplicationHomeError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl From<ApplicationHomeError> for io::Error {
    fn from(error: ApplicationHomeError) -> Self {
        let kind = match &error {
            ApplicationHomeError::ForeignOwner(_) => io::ErrorKind::PermissionDenied,
            ApplicationHomeError::NotAFolder(_) => io::ErrorKind::InvalidInput,
            ApplicationHomeError::Io { source, .. } => source.kind(),
        };
        io::Error::new(kind, error)
    }
}

/// Make the application home at `path` private to this account, creating it
/// if it is missing. See the module's header for each case.
///
/// # Errors
/// When the home belongs to another account, is not a folder, or cannot be
/// created or changed.
pub fn ensure_application_home(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    let missing = |path: &Path| {
        std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    if missing(path) {
        match hmux_local_platform::private_storage::create_directory_all(path) {
            Ok(()) => return Ok(ApplicationHome::Created),
            Err(error) if missing(path) => {
                return Err(ApplicationHomeError::io(path, io::Error::other(error)));
            }
            // Another process created it first: what is there now answers.
            Err(_) => {}
        }
    }
    existing(path)
}

#[cfg(unix)]
fn existing(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| ApplicationHomeError::io(path, error))?;
    if metadata.file_type().is_symlink() {
        return Ok(ApplicationHome::Linked);
    }
    if !metadata.is_dir() {
        return Err(ApplicationHomeError::NotAFolder(path.to_path_buf()));
    }
    // Change only the folder that was looked at: never a link put there since.
    let folder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| ApplicationHomeError::io(path, error))?;
    let metadata = folder
        .metadata()
        .map_err(|error| ApplicationHomeError::io(path, error))?;
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
    }
    if metadata.mode() & 0o777 == 0o700 {
        return Ok(ApplicationHome::Private);
    }
    folder
        .set_permissions(std::fs::Permissions::from_mode(0o700))
        .map_err(|error| ApplicationHomeError::io(path, error))?;
    Ok(ApplicationHome::Tightened)
}

#[cfg(not(unix))]
fn existing(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| ApplicationHomeError::io(path, error))?;
    if metadata.file_type().is_symlink() {
        Ok(ApplicationHome::Linked)
    } else if metadata.is_dir() {
        Ok(ApplicationHome::Kept)
    } else {
        Err(ApplicationHomeError::NotAFolder(path.to_path_buf()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn creates_a_missing_home_and_every_folder_above_it_owner_only() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("profiles").join("dure");
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Created
        );
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(home.parent().unwrap()), 0o700);
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Private
        );
    }

    #[test]
    fn makes_an_open_home_owner_only_and_leaves_what_is_inside() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".dure");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("settings.json"), b"{}").unwrap();
        fs::set_permissions(
            home.join("settings.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Tightened
        );
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("settings.json")), 0o644);
    }

    #[test]
    fn leaves_a_linked_home_to_its_target() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let home = root.path().join(".dure");
        std::os::unix::fs::symlink(&target, &home).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Linked
        );
        assert_eq!(mode(&target), 0o755);
    }

    #[test]
    fn refuses_a_home_that_is_not_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".dure");
        fs::write(&home, b"not a folder").unwrap();
        assert!(matches!(
            ensure_application_home(&home),
            Err(ApplicationHomeError::NotAFolder(_))
        ));
    }

    /// Only a test run as root can give a folder to another account.
    #[test]
    fn refuses_a_home_another_account_owns_and_changes_nothing() {
        // SAFETY: reads this process's effective user id.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".dure");
        fs::create_dir(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::chown(&home, Some(65_534), Some(65_534)).unwrap();
        assert!(matches!(
            ensure_application_home(&home),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
        assert_eq!(mode(&home), 0o755);
    }
}
