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
//!   opened without following a link. On Windows its ACL is left as it is: a
//!   list that a person set, or the one a drive's folders have, is not ours
//!   to change. One in this account's profile is taken, since only this
//!   account, administrators and Windows can make anything there. Elsewhere it
//!   is refused when its list lets other accounts open it.
//! - **Owned by another account:** refused; nothing is changed. On Windows,
//!   outside the profile, the Administrators group counts as this account:
//!   Windows Server gives it what an elevated process makes, and it can read
//!   every account's files already.
//! - **A link** (on Windows also a junction): refused on Unix when the link is
//!   not this account's or root's, and on Windows when it, or one on the way to
//!   the home, is not in the profile. The folder it leads to is judged like the home, but keeps its
//!   own mode or ACL (`dure doctor` says when it is open to other accounts).
//!
//! The CLI keeps the same rule in `cli/lib/app-control-location.mjs`
//! (`ensureAppRoot`), and both refuse the same folders.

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
    /// It exists on a system whose access is not a mode (Windows) and is
    /// closed to other accounts: left as it is.
    Kept,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplicationHomeError {
    #[error("the Dure home {0} belongs to another account")]
    ForeignOwner(PathBuf),
    #[error(
        "other accounts on this computer can open the Dure home {0}; `dure doctor` says what to do"
    )]
    OpenToOthers(PathBuf),
    #[error(
        "{0}, which leads to the Dure home, is a link outside your profile, and other accounts may point it elsewhere; use the folder it leads to, or one in your profile"
    )]
    LinkOutsideProfile(PathBuf),
    #[error("the Dure home {path} can't be kept private: {way_out}")]
    Unkeepable {
        path: PathBuf,
        way_out: &'static str,
    },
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
            ApplicationHomeError::ForeignOwner(_)
            | ApplicationHomeError::OpenToOthers(_)
            | ApplicationHomeError::LinkOutsideProfile(_)
            | ApplicationHomeError::Unkeepable { .. }
            | ApplicationHomeError::UnsafeParent(_) => io::ErrorKind::PermissionDenied,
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
            }) => return Err(not_ours(refused)),
            // Another process made it first: what is there now answers.
            Err(_) => {}
        }
    }
    existing(path)
}

/// Refuses a folder this account does not own. One on a drive without access
/// lists names no real owner, so the drive is the reason to give.
fn not_ours(path: PathBuf) -> ApplicationHomeError {
    #[cfg(windows)]
    if let Some(way_out) = dure_private_files::Entry::behind(&path)
        .ok()
        .and_then(|folder| folder.way_out())
    {
        return ApplicationHomeError::Unkeepable { path, way_out };
    }
    ApplicationHomeError::ForeignOwner(path)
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

/// Refuses a home that a link outside the profile leads to, whether it is there
/// yet or not: whoever can change the link decides which folder is the home.
/// The way to the profile itself is the system's. A drive mounted in a folder
/// is such a link too. Where a link in the profile leads is looked at the same
/// way.
#[cfg(windows)]
fn safe_parent(path: &Path) -> Result<(), ApplicationHomeError> {
    /// How many links may lead on from one another, as Windows has it.
    const MAX_LINKS: usize = 63;
    let mut way = Some(path.to_path_buf());
    for _ in 0..=MAX_LINKS {
        let Some(next) = way else { return Ok(()) };
        way = leads_on(&next)?;
    }
    Err(ApplicationHomeError::LinkOutsideProfile(path.to_path_buf()))
}

/// `path` as Windows compares paths, and as the command line does
/// (`windowsCanonical` in `cli/lib/app-control-location.mjs`): without a
/// `\\?\` prefix, and in any case, one character for one.
#[cfg(windows)]
fn as_compared(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let share = text
        .get(..8)
        .filter(|start| start.eq_ignore_ascii_case(r"\\?\UNC\"));
    let plain = if share.is_some() {
        format!(r"\\{}", &text[8..])
    } else {
        text.strip_prefix(r"\\?\")
            .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(text)
            .to_owned()
    };
    let upper = |character: char| {
        let mut upper = character.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(one), None) => one,
            _ => character,
        }
    };
    Some(plain.chars().map(upper).collect())
}

/// Where the last link on the way to `path` leads, with what follows it.
#[cfg(windows)]
fn leads_on(path: &Path) -> Result<Option<PathBuf>, ApplicationHomeError> {
    // Collected again, it has no `\` at its end, behind which Windows would
    // show what a link leads to and not the link.
    let absolute: PathBuf = std::path::absolute(path)
        .map_err(|error| ApplicationHomeError::io(path, error))?
        .components()
        .collect();
    let profile = dirs::home_dir().and_then(|profile| as_compared(&profile));
    for level in absolute.ancestors() {
        let Some(above) = level.parent() else { break };
        if profile.is_some() && as_compared(level) == profile {
            break;
        }
        match std::fs::symlink_metadata(level) {
            Ok(found) if found.is_symlink() => {
                if !in_profile(above) {
                    return Err(ApplicationHomeError::LinkOutsideProfile(
                        level.to_path_buf(),
                    ));
                }
                let target = std::fs::read_link(level)
                    .map_err(|error| ApplicationHomeError::io(level, error))?;
                let rest = absolute.strip_prefix(level).unwrap_or(Path::new(""));
                return Ok(Some(above.join(target).join(rest)));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(ApplicationHomeError::io(level, error));
            }
            _ => {}
        }
    }
    Ok(None)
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

/// Whether `path` really stands in this account's profile, where only this
/// account, administrators and Windows itself can make anything. The system
/// says which folder that is, not `USERPROFILE`.
#[cfg(windows)]
fn in_profile(path: &Path) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    dirs::home_dir()
        .and_then(|profile| real(&profile))
        .zip(real(path))
        .is_some_and(|(profile, path)| path.starts_with(profile))
}

#[cfg(windows)]
fn existing(path: &Path) -> Result<ApplicationHome, ApplicationHomeError> {
    let error = |error: io::Error| ApplicationHomeError::io(path, error);
    safe_parent(path)?;
    let link = std::fs::symlink_metadata(path).map_err(error)?.is_symlink();
    let folder = match dure_private_files::Entry::behind(path) {
        Ok(folder) => folder,
        // A link to nothing holds nothing yet; writing through it fails on its own.
        Err(missing)
            if missing.kind() == io::ErrorKind::NotFound
                && link
                && std::fs::metadata(path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok(ApplicationHome::Linked);
        }
        Err(other) => return Err(error(other)),
    };
    if !folder.metadata().is_dir() {
        return Err(ApplicationHomeError::NotAFolder(path.to_path_buf()));
    }
    if !in_profile(path) {
        if !folder.is_this_accounts() {
            return Err(not_ours(path.to_path_buf()));
        }
        if folder.others_may_open() {
            return Err(ApplicationHomeError::OpenToOthers(path.to_path_buf()));
        }
    }
    Ok(if link {
        ApplicationHome::Linked
    } else {
        ApplicationHome::Kept
    })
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
mod windows_tests;
