//! The Dure application home (`~/.dure`, or `DURE_HOME`;
//! [`crate::host_command::application_home_under`]) is private to the account
//! that uses it. This is the one owner of its mode: every path that can
//! create the home calls [`ensure_application_home`] first.
//!
//! - **Missing:** it is created owner-only, with any missing folder above it:
//!   `0700` on Unix, and on Windows a protected DACL for the owner and
//!   SYSTEM, as Hmux creates its own state (`hmux_local_platform`'s private
//!   storage), which checks each level it makes. On Unix the folder it is
//!   created in must be this account's or root's, and not open to others'
//!   writing unless it is sticky (`/tmp`); otherwise it is refused.
//!   On Windows each folder's two entries are inherited by what is made in
//!   it.
//! - **A folder this account owns:** `0700` on Unix, set through a handle
//!   opened without following a link. On Windows its ACL is left as it is.
//! - **Owned by another account:** refused; nothing is changed. On Windows
//!   the Administrators group counts as this account: Windows Server gives it
//!   what an elevated process makes, and it can read every account's files
//!   already. A folder LocalSystem owns is refused.
//! - **A link** (on Windows also a junction): refused when the link is not
//!   this account's or root's (on Windows, LocalSystem's or the
//!   Administrators group's), or the folder it leads to is not this
//!   account's; otherwise left to its target, which keeps its own mode or
//!   ACL (`dure doctor` says when that target is open to other accounts).
//!
//! The CLI keeps the same rule in `cli/lib/app-control-location.mjs`
//! (`ensureAppRoot`).

use hmux_local_platform::private_storage::{SecurityViolation, StorageError};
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
    #[error("the folder {0} the Dure home would be made in is open to other accounts")]
    UnsafeParent(PathBuf),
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
            ApplicationHomeError::ForeignOwner(_) | ApplicationHomeError::UnsafeParent(_) => {
                io::ErrorKind::PermissionDenied
            }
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
        safe_parent(path)?;
        match hmux_local_platform::private_storage::create_directory_all(path) {
            Ok(()) => return Ok(ApplicationHome::Created),
            Err(error) if missing(path) => {
                return Err(ApplicationHomeError::io(path, io::Error::other(error)));
            }
            // Another account made it, or a folder above it, first.
            Err(StorageError::Security {
                path: refused,
                violation:
                    SecurityViolation::WindowsOwnerMismatch | SecurityViolation::WrongOwner { .. },
            }) => return Err(ApplicationHomeError::ForeignOwner(refused)),
            // Another process made it first: what is there now answers.
            Err(_) => {}
        }
    }
    existing(path)
}

/// This process's effective user id.
#[cfg(unix)]
fn effective_uid() -> u32 {
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    unsafe { libc::geteuid() }
}

/// This account or root: who may own what the home stands in or behind.
#[cfg(unix)]
fn trusted(uid: u32) -> bool {
    uid == 0 || uid == effective_uid()
}

/// The folder a missing home is made in, its nearest existing ancestor:
/// this account's or root's, through a link and the link itself, and not
/// open to others' writing unless it is sticky.
#[cfg(unix)]
fn safe_parent(path: &Path) -> Result<(), ApplicationHomeError> {
    use std::os::unix::fs::MetadataExt;

    let Some(mut parent) = path.parent() else {
        return Ok(());
    };
    while std::fs::symlink_metadata(parent).is_err() {
        match parent.parent() {
            Some(above) if !above.as_os_str().is_empty() => parent = above,
            _ => return Ok(()),
        }
    }
    let link = std::fs::symlink_metadata(parent)
        .map_err(|error| ApplicationHomeError::io(parent, error))?;
    let folder =
        std::fs::metadata(parent).map_err(|error| ApplicationHomeError::io(parent, error))?;
    let shared = folder.mode() & 0o002 != 0 && folder.mode() & 0o1000 == 0;
    if !trusted(link.uid()) || !trusted(folder.uid()) || shared {
        return Err(ApplicationHomeError::UnsafeParent(parent.to_path_buf()));
    }
    Ok(())
}

#[cfg(not(unix))]
fn safe_parent(_path: &Path) -> Result<(), ApplicationHomeError> {
    Ok(())
}

#[cfg(unix)]
fn existing(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| ApplicationHomeError::io(path, error))?;
    if metadata.file_type().is_symlink() {
        return linked(path, &metadata);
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
    if metadata.uid() != effective_uid() {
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

/// A link at the home: this account's or root's, to a folder this account
/// owns. The folder's mode is left as it is.
#[cfg(unix)]
fn linked(path: &Path, link: &std::fs::Metadata) -> Result<ApplicationHome, ApplicationHomeError> {
    use std::os::unix::fs::MetadataExt;

    if !trusted(link.uid()) {
        return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
    }
    let folder = match std::fs::metadata(path) {
        Ok(folder) => folder,
        // A link to nothing holds nothing yet; writing through it fails on its own.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ApplicationHome::Linked);
        }
        Err(error) => return Err(ApplicationHomeError::io(path, error)),
    };
    if !folder.is_dir() {
        return Err(ApplicationHomeError::NotAFolder(path.to_path_buf()));
    }
    if folder.uid() != effective_uid() {
        return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
    }
    Ok(ApplicationHome::Linked)
}

/// This account or the Administrators group: who may own the home, or the
/// folder a link at it leads to.
#[cfg(windows)]
fn owns_home(owner: hmux_local_platform::private_storage::PathOwner) -> bool {
    use hmux_local_platform::private_storage::PathOwner;
    matches!(owner, PathOwner::CurrentUser | PathOwner::Administrators)
}

/// Those, or LocalSystem, as root on Unix: who may own a link at the home.
#[cfg(windows)]
fn owns_link(owner: hmux_local_platform::private_storage::PathOwner) -> bool {
    owns_home(owner) || owner == hmux_local_platform::private_storage::PathOwner::LocalSystem
}

/// The owner of `path`, or with `follow` of what a link there leads to.
#[cfg(windows)]
fn owner_facts(
    path: &Path,
    follow: bool,
) -> Result<hmux_local_platform::private_storage::PathOwnerFacts, StorageError> {
    hmux_local_platform::private_storage::path_owner(path, follow)
}

#[cfg(windows)]
fn existing(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    let unreadable = |error: StorageError| ApplicationHomeError::io(path, io::Error::other(error));
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| ApplicationHomeError::io(path, error))?;
    if metadata.file_type().is_symlink() {
        if !owns_link(owner_facts(path, false).map_err(unreadable)?.owner) {
            return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
        }
        let folder = match owner_facts(path, true) {
            Ok(folder) => folder,
            // A link to nothing holds nothing yet; writing through it fails on its own.
            Err(StorageError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(ApplicationHome::Linked);
            }
            Err(error) => return Err(unreadable(error)),
        };
        if !folder.directory {
            return Err(ApplicationHomeError::NotAFolder(path.to_path_buf()));
        }
        if !owns_home(folder.owner) {
            return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
        }
        return Ok(ApplicationHome::Linked);
    }
    if !metadata.is_dir() {
        return Err(ApplicationHomeError::NotAFolder(path.to_path_buf()));
    }
    if !owns_home(owner_facts(path, false).map_err(unreadable)?.owner) {
        return Err(ApplicationHomeError::ForeignOwner(path.to_path_buf()));
    }
    Ok(ApplicationHome::Kept)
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

    #[test]
    fn makes_a_home_only_in_a_folder_no_other_account_can_change() {
        let root = tempfile::tempdir().unwrap();
        let open = root.path().join("shared");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        let home = open.join("a").join("dure");
        assert!(matches!(
            ensure_application_home(&home),
            Err(ApplicationHomeError::UnsafeParent(_))
        ));
        assert!(!open.join("a").exists());
        // Sticky, as /tmp is: others cannot remove or rename what is made there.
        fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Created
        );
    }

    /// Only a test run as root can give a folder or a link to another account.
    #[test]
    fn refuses_a_link_another_account_made_or_leads_to() {
        if effective_uid() != 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let theirs = root.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        fs::set_permissions(&theirs, fs::Permissions::from_mode(0o777)).unwrap();
        std::os::unix::fs::chown(&theirs, Some(65_534), Some(65_534)).unwrap();
        let home = root.path().join(".dure");
        std::os::unix::fs::symlink(&theirs, &home).unwrap();
        assert!(matches!(
            ensure_application_home(&home),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
        assert_eq!(mode(&theirs), 0o777);

        let mine = root.path().join("mine");
        fs::create_dir(&mine).unwrap();
        let made_by_them = root.path().join("dure-link");
        std::os::unix::fs::symlink(&mine, &made_by_them).unwrap();
        std::os::unix::fs::lchown(&made_by_them, Some(65_534), Some(65_534)).unwrap();
        assert!(matches!(
            ensure_application_home(&made_by_them),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
        // A folder above that belongs to another account.
        let foreign_parent = root.path().join("their-profiles");
        fs::create_dir(&foreign_parent).unwrap();
        std::os::unix::fs::chown(&foreign_parent, Some(65_534), Some(65_534)).unwrap();
        assert!(matches!(
            ensure_application_home(&foreign_parent.join("dure")),
            Err(ApplicationHomeError::UnsafeParent(_))
        ));
    }

    /// Only a test run as root can give a folder to another account.
    #[test]
    fn refuses_a_home_another_account_owns_and_changes_nothing() {
        if effective_uid() != 0 {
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use hmux_local_platform::private_storage::{PathOwner, validate_directory};
    use std::fs;

    fn system32(program: &str) -> PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        Path::new(&root).join("System32").join(program)
    }

    /// Give `path` to `sid` with icacls. Only an elevated test run may.
    fn give_owner(path: &Path, sid: &str) -> bool {
        std::process::Command::new(system32("icacls.exe"))
            .arg(path)
            .args(["/setowner", sid, "/L"])
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn junction(link: &Path, target: &Path) {
        let made = std::process::Command::new(system32("cmd.exe"))
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[test]
    fn creates_a_missing_home_and_every_folder_above_it_owner_only() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("profiles").join("dure");
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Created
        );
        validate_directory(&home).unwrap();
        validate_directory(home.parent().unwrap()).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Kept
        );
    }

    #[test]
    fn keeps_a_home_this_account_made_and_leaves_its_acl() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".dure");
        fs::create_dir(&home).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Kept
        );
        // Its inherited ACL is left as it is.
        assert!(validate_directory(&home).is_err());
    }

    #[test]
    fn leaves_a_junction_to_a_folder_of_this_account() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        let home = root.path().join(".dure");
        junction(&home, &target);
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Linked
        );
        fs::remove_dir(&target).unwrap();
        assert_eq!(
            ensure_application_home(&home).unwrap(),
            ApplicationHome::Linked
        );
    }

    #[test]
    fn refuses_a_home_that_is_not_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".dure");
        fs::write(&home, b"").unwrap();
        assert!(matches!(
            ensure_application_home(&home),
            Err(ApplicationHomeError::NotAFolder(_))
        ));
    }

    /// Only an elevated test run can give a folder or a junction away.
    #[test]
    fn refuses_a_folder_or_junction_another_account_owns() {
        let root = tempfile::tempdir().unwrap();
        let theirs = root.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        if !give_owner(&theirs, "*S-1-5-32-545") {
            eprintln!("skipped: giving a folder away needs an elevated test run");
            return;
        }
        assert!(matches!(
            ensure_application_home(&theirs),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
        let to_theirs = root.path().join("to-theirs");
        junction(&to_theirs, &theirs);
        assert!(matches!(
            ensure_application_home(&to_theirs),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));

        let mine = root.path().join("mine");
        fs::create_dir(&mine).unwrap();
        let made_by_them = root.path().join("made-by-them");
        junction(&made_by_them, &mine);
        assert!(give_owner(&made_by_them, "*S-1-5-32-545"));
        assert_eq!(
            hmux_local_platform::private_storage::path_owner(&made_by_them, false)
                .unwrap()
                .owner,
            PathOwner::Other
        );
        assert!(matches!(
            ensure_application_home(&made_by_them),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));

        // What an elevated process makes on Windows Server.
        let administrators = root.path().join("administrators");
        fs::create_dir(&administrators).unwrap();
        assert!(give_owner(&administrators, "*S-1-5-32-544"));
        assert_eq!(
            ensure_application_home(&administrators).unwrap(),
            ApplicationHome::Kept
        );
        // LocalSystem may own a link, as root may on Unix, but not the home.
        let systems = root.path().join("systems");
        fs::create_dir(&systems).unwrap();
        assert!(give_owner(&systems, "*S-1-5-18"));
        assert!(matches!(
            ensure_application_home(&systems),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
        let made_by_system = root.path().join("made-by-system");
        junction(&made_by_system, &mine);
        assert!(give_owner(&made_by_system, "*S-1-5-18"));
        assert_eq!(
            ensure_application_home(&made_by_system).unwrap(),
            ApplicationHome::Linked
        );
    }
}
