//! A folder's second place: a symbolic link, on Windows a junction, which
//! needs no administrator rights there.
//!
//! An account's folder shows the person's own conversations and skills this
//! way.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::Entry;
use crate::entry::refused;

/// Make `link` a new link to the folder `target`, given by its whole path. On
/// Windows only this account may change where it leads, and it has to reach
/// `target`, which a drive of another computer can't promise. There it is an
/// empty folder for a moment, so one caller at a time makes it.
///
/// # Errors
/// `AlreadyExists` when `link` is there. `PermissionDenied` when `target` is
/// no folder but a link or a file. No link is left then.
pub fn link_folder(target: &Path, link: &Path) -> io::Result<()> {
    if !target.is_absolute() {
        return Err(refused("a folder is linked by its whole path"));
    }
    // With a separator at its end, a link would be looked through.
    let target: &Path = &target.components().collect::<PathBuf>();
    let folder = Entry::at(target)?;
    if folder.is_link() || !folder.metadata().is_dir() {
        return Err(refused("only a real folder can be linked"));
    }
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        hmux_local_platform::private_storage::create_junction(target, link)?;
        reaches(link, &folder).inspect_err(|_| {
            let _ = fs::remove_dir(link);
        })
    }
}

/// `link` is this account's alone, and what opens through it is `folder`.
#[cfg(windows)]
fn reaches(link: &Path, folder: &Entry) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    crate::entry::kept_private(Entry::at(link))?;
    let through = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(link)?;
    if Entry::of(&through)?.id() != folder.id() {
        return Err(refused("the link doesn't reach the folder"));
    }
    Ok(())
}

/// Whether the link `link` leads to `target` by the path [`link_folder`]
/// writes. One that gets there through another link does not count: whoever
/// may change that one would decide where this one leads. So `target` has to be
/// the folder's real path, without a link in it.
///
/// # Errors
/// When `link` is no link, or cannot be read.
pub fn folder_link_leads_to(link: &Path, target: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    return Ok(fs::read_link(link)? == target);
    #[cfg(windows)]
    Ok(hmux_local_platform::private_storage::junction_leads_to(
        link, target,
    )?)
}

/// Remove the link `link`, never what it leads to.
///
/// # Errors
/// `PermissionDenied` when it is no link, else the system's own.
pub fn unlink_folder(link: &Path) -> io::Result<()> {
    if !Entry::at(link)?.is_link() {
        return Err(refused("only a link is removed here"));
    }
    #[cfg(unix)]
    return fs::remove_file(link);
    // Windows removes a link to a folder as a folder, and only the link.
    #[cfg(windows)]
    fs::remove_dir(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary folder by its real path, as a caller gives it.
    fn places() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(base.path()).unwrap();
        let shared = root.join("the person's own");
        fs::create_dir(&shared).unwrap();
        fs::write(shared.join("said.jsonl"), "one").unwrap();
        let account = root.join("account");
        crate::create_private_directory(&account).unwrap();
        (base, shared, account.join("sessions"))
    }

    #[test]
    fn a_link_shows_the_folder_and_goes_without_it() {
        let (_base, shared, link) = places();
        link_folder(&shared, &link).unwrap();
        assert!(Entry::at(&link).unwrap().is_link());
        assert!(folder_link_leads_to(&link, &shared).unwrap());
        assert_eq!(fs::read(link.join("said.jsonl")).unwrap(), b"one");
        fs::write(link.join("new.jsonl"), "two").unwrap();
        assert_eq!(fs::read(shared.join("new.jsonl")).unwrap(), b"two");
        assert_eq!(
            link_folder(&shared, &link).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        unlink_folder(&link).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_dir(&shared).unwrap().count(), 2);
    }

    /// An account that is removed is deleted with everything in its folder.
    #[test]
    fn deleting_the_folder_around_a_link_keeps_what_it_leads_to() {
        let (_base, shared, link) = places();
        link_folder(&shared, &link).unwrap();
        fs::remove_dir_all(link.parent().unwrap()).unwrap();
        assert_eq!(fs::read(shared.join("said.jsonl")).unwrap(), b"one");
    }

    #[test]
    fn only_a_real_folder_is_linked_and_only_a_link_removed() {
        let (_base, shared, link) = places();
        let file = shared.join("said.jsonl");
        let refused = io::ErrorKind::PermissionDenied;
        assert_eq!(link_folder(&file, &link).unwrap_err().kind(), refused);
        let missing = shared.join("missing");
        assert_eq!(
            link_folder(&missing, &link).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(unlink_folder(&shared).unwrap_err().kind(), refused);
        assert_eq!(unlink_folder(&file).unwrap_err().kind(), refused);
        assert!(file.exists());
        folder_link_leads_to(&shared, &shared).unwrap_err();
    }

    #[test]
    fn a_link_to_another_folder_or_through_another_link_does_not_count() {
        let (_base, shared, link) = places();
        let other = shared.with_file_name("other");
        fs::create_dir(&other).unwrap();
        link_folder(&other, &link).unwrap();
        assert!(!folder_link_leads_to(&link, &shared).unwrap());
        unlink_folder(&link).unwrap();
        // Reaches the same folder, by a path with a link in it.
        let detour = shared.with_file_name("detour");
        link_folder(shared.parent().unwrap(), &detour).unwrap();
        let around = detour.join(shared.file_name().unwrap());
        link_folder(&around, &link).unwrap();
        assert_eq!(fs::read(link.join("said.jsonl")).unwrap(), b"one");
        assert!(!folder_link_leads_to(&link, &shared).unwrap());
        // Nor is the link itself linked again, or a path that isn't whole.
        for target in [detour.clone(), detour.join(""), PathBuf::from("detour")] {
            assert_eq!(
                link_folder(&target, &shared.with_file_name("again"))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }
}
