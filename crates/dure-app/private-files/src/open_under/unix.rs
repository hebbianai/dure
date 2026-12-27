//! The walk on macOS and Linux: each part is opened relative to the last.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::Entry;
use crate::entry::refused;

/// Opens a folder on the way. Linux need not be allowed to list it.
const FOLDER: libc::c_int = WALK | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
#[cfg(target_os = "linux")]
const WALK: libc::c_int = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const WALK: libc::c_int = libc::O_RDONLY;

pub(super) fn open(
    root: &Path,
    folders: &[&OsStr],
    file_name: &OsStr,
    judge: &dyn Fn(usize, &Entry) -> io::Result<()>,
) -> io::Result<File> {
    let root_path = c_string(root.as_os_str())?;
    // SAFETY: `root_path` is a valid C string for the call.
    let mut folder = File::from(owned(unsafe { libc::open(root_path.as_ptr(), FOLDER) })?);
    judge(0, &Entry::of(&folder)?)?;
    for (above, name) in folders.iter().enumerate() {
        folder = File::from(open_at(folder.as_raw_fd(), name, FOLDER)?);
        judge(above + 1, &Entry::of(&folder)?)?;
    }
    open_at(
        folder.as_raw_fd(),
        file_name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
    )
    .map(File::from)
}

pub(super) fn c_string(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the path holds a NUL"))
}

fn open_at(folder: RawFd, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = c_string(name)?;
    // SAFETY: `folder` is an open folder and `name` a valid C string.
    owned(unsafe { libc::openat(folder, name.as_ptr(), flags) })
}

/// The descriptor an open returned, or why there is none: a link (which
/// `O_NOFOLLOW` refuses) or a part that is not a folder is refused.
fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(match error.raw_os_error() {
            Some(libc::ELOOP | libc::EMLINK) => refused("the path goes through a link"),
            Some(libc::ENOTDIR) => refused("a part of the path is not a folder"),
            _ => error,
        });
    }
    // SAFETY: the open returned a descriptor this function now owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
