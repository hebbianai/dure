//! Whether a folder is this account's, read only, by the rule the Dure home
//! is kept by (`dure-session-runtime`'s `application_home`, #1855): a folder
//! this account owns, or a link this account or root owns that leads to a
//! folder this account owns. That rule's owner also makes and tightens the
//! home; this one changes nothing, for a reader that must not (the Hmux
//! mobile gateway, which links no app state).

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Whether the folder at `path`, followed through a link, is this account's
/// by the Dure home's rule: `false` when nothing is there, it is no folder,
/// or another account owns it or the link. The caller keeps using `path` as
/// it is, as the writers that name files below it do.
///
/// # Errors
/// When `path` or a link's target cannot be read for another reason.
pub fn is_this_accounts_folder(path: &Path) -> io::Result<bool> {
    let link = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    let this_account = unsafe { libc::geteuid() };
    let folder = if link.file_type().is_symlink() {
        if link.uid() != this_account && link.uid() != 0 {
            return Ok(false);
        }
        match std::fs::metadata(path) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    } else {
        link
    };
    Ok(folder.is_dir() && folder.uid() == this_account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn this_accounts(path: &Path) -> bool {
        is_this_accounts_folder(path).unwrap()
    }

    #[test]
    fn takes_a_folder_of_this_account_directly_or_through_a_link() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("dure");
        std::fs::create_dir(&home).unwrap();
        assert!(this_accounts(&home));
        let linked = base.path().join("linked");
        symlink(&home, &linked).unwrap();
        assert!(this_accounts(&linked));
    }

    #[test]
    fn takes_nothing_missing_dangling_or_not_a_folder() {
        let base = tempfile::tempdir().unwrap();
        assert!(!this_accounts(&base.path().join("missing")));
        let dangling = base.path().join("dangling");
        symlink(base.path().join("nowhere"), &dangling).unwrap();
        assert!(!this_accounts(&dangling));
        let file = base.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(!this_accounts(&file));
    }

    /// Any run but root's: a folder the system owns, directly or through a
    /// link of this account's.
    #[test]
    fn takes_no_folder_the_system_owns() {
        // SAFETY: `geteuid` cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let system = Path::new("/usr");
        assert_eq!(std::fs::metadata(system).unwrap().uid(), 0);
        assert!(!this_accounts(system));
        let base = tempfile::tempdir().unwrap();
        let linked = base.path().join("linked");
        symlink(system, &linked).unwrap();
        assert!(!this_accounts(&linked));
    }

    /// Only a test run as root can give a folder to another account.
    #[test]
    fn takes_no_folder_another_account_owns_directly_or_through_a_link() {
        // SAFETY: `geteuid` cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let theirs = base.path().join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        std::os::unix::fs::chown(&theirs, Some(65_534), Some(65_534)).unwrap();
        // As root, this account is root: the folder is another's.
        assert!(!this_accounts(&theirs));
        let linked = base.path().join("linked");
        symlink(&theirs, &linked).unwrap();
        assert!(!this_accounts(&linked));
        // A link another account owns, to this account's folder.
        let mine = base.path().join("mine");
        std::fs::create_dir(&mine).unwrap();
        let their_link = base.path().join("their-link");
        symlink(&mine, &their_link).unwrap();
        std::os::unix::fs::lchown(&their_link, Some(65_534), Some(65_534)).unwrap();
        assert!(!this_accounts(&their_link));
        assert!(this_accounts(&mine));
    }
}
