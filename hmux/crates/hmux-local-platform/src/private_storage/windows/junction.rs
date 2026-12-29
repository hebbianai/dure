//! Junctions: a folder's second place on this computer. Unlike a symbolic
//! link, one needs no administrator rights and no developer mode.

use super::{StorageError, create_new_directory, open_path_handle};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::GENERIC_WRITE;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

/// Makes `link` a new junction to the folder `target`, given by its whole path
/// on a drive of this computer. Whether anything is there isn't checked, nor
/// whether the letter stands for another computer's drive.
///
/// Only this account and the system may change where it leads: it is made as a
/// folder with their list, then turned into the link. A process that stops in
/// between leaves a folder, never a link to somewhere else. So does one that
/// fails after another program put something into that folder.
pub fn create_junction(target: &Path, link: &Path) -> Result<(), StorageError> {
    let failed = |error| StorageError::io("create a junction", link, error);
    let content = reparse_content(&drive_path(target).map_err(failed)?).map_err(failed)?;
    create_new_directory(link)?;
    turn_into_junction(link, &content).inspect_err(|_| {
        let _ = fs::remove_dir(link);
    })
}

/// Whether the link `link` leads to `target` by the very path
/// [`create_junction`] writes. One that gets there another way, through a
/// second link for example, does not count.
pub fn junction_leads_to(link: &Path, target: &Path) -> Result<bool, StorageError> {
    let failed = |error| StorageError::io("read a junction", link, error);
    let target = drive_path(target).map_err(failed)?;
    // A path that is long, or that Windows would write otherwise, comes back
    // with the `\\?\` that `drive_path` takes off.
    let found = fs::read_link(link).map_err(failed)?;
    Ok(drive_path(&found).is_ok_and(|found| found.as_os_str() == target.as_os_str()))
}

fn turn_into_junction(link: &Path, content: &[u8]) -> Result<(), StorageError> {
    let handle = open_path_handle(
        link,
        GENERIC_WRITE,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        "open a new junction",
    )?;
    let mut returned = 0;
    // SAFETY: the handle is live, `content` is readable for the length given,
    // and this call writes nothing back but the count.
    let set = unsafe {
        DeviceIoControl(
            handle.raw(),
            FSCTL_SET_REPARSE_POINT,
            content.as_ptr().cast(),
            u32::try_from(content.len()).expect("a junction's content fits u32"),
            null_mut(),
            0,
            &raw mut returned,
            null_mut(),
        )
    };
    if set == 0 {
        return Err(StorageError::io(
            "create a junction",
            link,
            io::Error::last_os_error(),
        ));
    }
    Ok(())
}

/// `path` as `C:\folder`, without the `\\?\` that `canonicalize` puts before it.
fn drive_path(path: &Path) -> io::Result<PathBuf> {
    let refused = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a junction leads only to a whole path on a drive of this computer",
        )
    };
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(refused());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(refused());
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(refused());
    }
    let drive = char::from(drive.to_ascii_uppercase());
    let mut plain = OsString::from(format!(r"{drive}:\"));
    for (index, part) in parts.enumerate() {
        let Component::Normal(name) = part else {
            return Err(refused());
        };
        if index > 0 {
            plain.push(r"\");
        }
        plain.push(name);
    }
    Ok(plain.into())
}

/// The mount point form of Windows' `REPARSE_DATA_BUFFER`: a header, then the
/// path the system follows and the one it shows, each with its end.
fn reparse_content(target: &Path) -> io::Result<Vec<u8>> {
    /// Before the paths: where each starts and how long it is.
    const PLACES: usize = 8;
    /// Before what the length in it counts: the tag, that length and a gap.
    const HEADER: usize = 8;
    let shown = target.as_os_str().encode_wide().collect::<Vec<_>>();
    let followed = r"\??\"
        .encode_utf16()
        .chain(shown.iter().copied())
        .collect::<Vec<_>>();
    let bytes = |units: usize| units * size_of::<u16>();
    let length = PLACES + bytes(followed.len() + 1 + shown.len() + 1);
    if shown.contains(&0) || HEADER + length > MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is too long for a junction, or has a NUL in it",
        ));
    }
    let short = |value: usize| {
        u16::try_from(value)
            .expect("within the size checked above")
            .to_le_bytes()
    };
    let mut content = Vec::with_capacity(HEADER + length);
    content.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for value in [
        length,
        0,
        0,
        bytes(followed.len()),
        bytes(followed.len() + 1),
        bytes(shown.len()),
    ] {
        content.extend(short(value));
    }
    for unit in followed.into_iter().chain([0]).chain(shown).chain([0]) {
        content.extend(unit.to_le_bytes());
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_path_on_a_drive_is_taken() {
        for (given, plain) in [
            (r"C:\Users\a b\.codex", r"C:\Users\a b\.codex"),
            (r"\\?\C:\Users\a b\.codex", r"C:\Users\a b\.codex"),
            (r"c:/Users/x/", r"C:\Users\x"),
            (r"D:\", r"D:\"),
        ] {
            let path = drive_path(Path::new(given)).unwrap();
            assert_eq!(path.as_os_str(), plain, "{given}");
        }
        for given in [
            r"folder",
            r"C:folder",
            r"\folder",
            r"C:\one\..\two",
            r"\\server\share\folder",
            r"\\?\UNC\server\share\folder",
            r"\\.\pipe\name",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\folder",
        ] {
            let error = drive_path(Path::new(given)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{given}");
        }
    }

    #[test]
    fn a_junction_is_known_again_by_any_path_it_can_have() {
        let base = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(base.path()).unwrap();
        let mut long = base.clone();
        while long.as_os_str().len() < 300 {
            long.push("a".repeat(60));
        }
        for (index, target) in [
            base.join("plain"),
            base.join("with a dot at its end."),
            base.join("aux"),
            long,
        ]
        .into_iter()
        .enumerate()
        {
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("in it"), "x").unwrap();
            let link = base.join(format!("link-{index}"));
            create_junction(&target, &link).unwrap();
            assert_eq!(fs::read(link.join("in it")).unwrap(), b"x");
            assert!(junction_leads_to(&link, &target).unwrap(), "{target:?}");
            assert!(!junction_leads_to(&link, &base).unwrap(), "{target:?}");
        }
    }

    /// Something is in the folder by then: it stays, and is no link.
    #[test]
    fn a_folder_that_is_not_empty_does_not_become_a_link() {
        let base = tempfile::tempdir().unwrap();
        let folder = base.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("in it"), "x").unwrap();
        let content = reparse_content(&drive_path(base.path()).unwrap()).unwrap();
        turn_into_junction(&folder, &content).unwrap_err();
        assert_eq!(fs::read(folder.join("in it")).unwrap(), b"x");
    }

    #[test]
    fn a_path_without_room_leaves_nothing() {
        let base = tempfile::tempdir().unwrap();
        let link = base.path().join("link");
        let long = format!(r"C:\{}", "a".repeat(9_000));
        create_junction(Path::new(&long), &link).unwrap_err();
        assert!(!super::super::super::path_entry_exists(&link).unwrap());
    }
}
