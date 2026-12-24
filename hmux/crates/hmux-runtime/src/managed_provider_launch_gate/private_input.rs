//! The PTY spawner closes all inherited descriptors above stderr. Rendezvous
//! in the Host's private runtime directory, then unlink the empty FIFO before
//! sending any bytes. Only the two open pipe ends survive the unlink.
use hmux_runtime_contract::PrivateLaunchInput;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

/// Called in the gate before taking the status lock, so an armed gate always
/// has a reader. A missing writer cannot hang arming or Host-death detection.
pub(super) fn reader(path: &Path) -> io::Result<File> {
    let name = CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: the nul-terminated path is live for the call. Creation is exclusive.
    if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let reader = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let fd = reader.as_raw_fd();
    // SAFETY: the gate owns this open descriptor. Restore blocking reads
    // before the provider inherits it.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(reader)
}

pub(super) fn send(path: &Path, input: &PrivateLaunchInput) -> io::Result<()> {
    let mut writer = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !writer.metadata()?.file_type().is_fifo() {
        return Err(io::Error::other("expected a provider input pipe"));
    }
    fs::remove_file(path)?;
    let bytes = input.as_bytes();
    #[cfg(target_os = "linux")]
    {
        let fd = writer.as_raw_fd();
        // A busy Linux user may have only two pages per pipe. Reserve the
        // validated payload before release. On refusal no provider runs.
        // SAFETY: fd is an open pipe and the byte bound fits a c_int.
        unsafe {
            if libc::fcntl(fd, libc::F_GETPIPE_SZ) < bytes.len() as libc::c_int
                && libc::fcntl(fd, libc::F_SETPIPE_SZ, bytes.len() as libc::c_int) < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
    }
    // Never wait for a reader that cannot exec until this write completes.
    // A short pipe fails the gate before the release marker is published.
    writer.write_all(bytes)
}

/// The gate is a single-threaded wrapper. Its input was opened before the
/// status lock. Leave only descriptor 3 open across exec, with the PTY intact.
pub(super) fn inherit(reader: &File) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    // SAFETY: the source is live, and descriptor 3 belongs to this wrapper.
    let result = unsafe {
        if fd == 3 {
            libc::fcntl(fd, libc::F_SETFD, 0)
        } else {
            libc::dup2(fd, 3)
        }
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
