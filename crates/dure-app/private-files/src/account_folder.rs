//! Whether a folder is this account's, read only, by the rule the Dure home
//! is kept by (`dure-session-runtime`'s `application_home`, #1855): a folder
//! this account owns, or a link this account or root owns that leads to a
//! folder this account owns. That rule's owner also makes and tightens the
//! home; this one changes nothing, for a reader that must not (the Hmux
//! mobile gateway, which links no app state).

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The folder at `path`, followed through a link, when it is this
/// account's by the Dure home's rule; `None` when nothing is there, it is
/// no folder, or another account owns it or the link.
///
/// # Errors
/// When `path` or a link's target cannot be read for another reason.
pub fn this_accounts_folder(path: &Path) -> io::Result<Option<PathBuf>> {
    let link = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // SAFETY: `geteuid` reads this process's effective user id and cannot fail.
    let this_account = unsafe { libc::geteuid() };
    let folder = if link.file_type().is_symlink() {
        if link.uid() != this_account && link.uid() != 0 {
            return Ok(None);
        }
        match std::fs::metadata(path) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    } else {
        link
    };
    if !folder.is_dir() || folder.uid() != this_account {
        return Ok(None);
    }
    std::fs::canonicalize(path).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn takes_a_folder_of_this_account_directly_or_through_a_link() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("dure");
        std::fs::create_dir(&home).unwrap();
        let real = std::fs::canonicalize(&home).unwrap();
        assert_eq!(this_accounts_folder(&home).unwrap(), Some(real.clone()));
        let linked = base.path().join("linked");
        symlink(&home, &linked).unwrap();
        assert_eq!(this_accounts_folder(&linked).unwrap(), Some(real));
    }

    #[test]
    fn takes_nothing_missing_dangling_or_not_a_folder() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(
            this_accounts_folder(&base.path().join("missing")).unwrap(),
            None
        );
        let dangling = base.path().join("dangling");
        symlink(base.path().join("nowhere"), &dangling).unwrap();
        assert_eq!(this_accounts_folder(&dangling).unwrap(), None);
        let file = base.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(this_accounts_folder(&file).unwrap(), None);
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
        assert_eq!(this_accounts_folder(&theirs).unwrap(), None);
        let linked = base.path().join("linked");
        symlink(&theirs, &linked).unwrap();
        assert_eq!(this_accounts_folder(&linked).unwrap(), None);
        // A link another account owns, to this account's folder.
        let mine = base.path().join("mine");
        std::fs::create_dir(&mine).unwrap();
        let their_link = base.path().join("their-link");
        symlink(&mine, &their_link).unwrap();
        std::os::unix::fs::lchown(&their_link, Some(65_534), Some(65_534)).unwrap();
        assert_eq!(this_accounts_folder(&their_link).unwrap(), None);
        assert!(this_accounts_folder(&mine).unwrap().is_some());
    }
}
