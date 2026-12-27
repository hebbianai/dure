//! Owner-only rendezvous sockets shared by managed provider process drivers.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::Path;

use dure_backend_client::local_stream::{LocalListener, LocalStream};

/// Target `SO_SNDBUF` for driver Unix streams carrying large WebSocket frames.
/// On macOS the default Unix stream send buffer is 8 KiB, which causes
/// tungstenite's `out_buffer.drain(0..len)` to copy O(N^2) bytes on large
/// replies (#3442).
const LARGE_MESSAGE_SEND_BUFFER_BYTES: libc::c_int = 4 * 1024 * 1024;
const MIN_ENLARGED_SEND_BUFFER_BYTES: libc::c_int = 64 * 1024;

pub(crate) fn validate_socket_target(path: &Path) -> Result<(), &'static str> {
    if !path.is_absolute() || fs::symlink_metadata(path).is_ok() {
        return Err("socket_target_invalid");
    }
    let parent = path.parent().ok_or("socket_parent_invalid")?;
    let metadata = fs::symlink_metadata(parent).map_err(|_| "socket_parent_invalid")?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.permissions().mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err("socket_parent_unsafe");
    }
    Ok(())
}

pub(crate) fn bind_endpoint(path: &Path) -> Result<LocalListener, &'static str> {
    let listener = LocalListener::bind(path).map_err(|_| "endpoint_bind_failed")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| "endpoint_permissions_failed")?;
    Ok(listener)
}

/// Whether a socket stands at `path`.
pub(crate) fn is_listening(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}

/// Whether the program this process started serves `path` for this account
/// alone, or nothing while nobody serves it yet.
pub(crate) fn served_by(path: &Path, _program: u32) -> Option<bool> {
    let metadata = fs::symlink_metadata(path).ok()?;
    Some(
        metadata.file_type().is_socket()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0,
    )
}

/// Why nobody can be waited for at an address.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Unfit {
    /// Something else stands there.
    Taken,
    Unusable,
}

/// Whether a provider's own server listens at `path` yet. Its socket is this
/// account's alone from then on.
pub(crate) fn own_listener(path: &Path) -> Result<bool, Unfit> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.file_type().is_socket() && metadata.uid() == unsafe { libc::geteuid() } =>
        {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|_| Unfit::Unusable)?;
            Ok(true)
        }
        Ok(_) => Err(Unfit::Taken),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Unfit::Unusable),
    }
}

pub(crate) fn cleanup_socket(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.file_type().is_socket() && metadata.uid() == unsafe { libc::geteuid() }
    }) {
        let _ = fs::remove_file(path);
    }
}

/// Raises a Unix stream socket's `SO_SNDBUF` up to [`LARGE_MESSAGE_SEND_BUFFER_BYTES`],
/// stepping down by halves if the host caps socket buffers lower, and never
/// shrinking a buffer that is already at least as large. Best-effort: an OS
/// refusal never fails the connection.
pub(crate) fn enlarge_send_buffer(stream: &LocalStream) {
    let fd = stream.as_raw_fd();
    if current_send_buffer(fd).is_some_and(|current| current >= LARGE_MESSAGE_SEND_BUFFER_BYTES) {
        return;
    }
    let mut size = LARGE_MESSAGE_SEND_BUFFER_BYTES;
    while size >= MIN_ENLARGED_SEND_BUFFER_BYTES {
        // SAFETY: `fd` is a live socket descriptor and `size` points to a valid `c_int`.
        let status = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if status == 0 {
            return;
        }
        size /= 2;
    }
}

fn current_send_buffer(fd: std::os::fd::RawFd) -> Option<libc::c_int> {
    let mut current: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `fd` is a live socket descriptor and `current`/`len` are valid out-pointers.
    let status = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&mut current as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    (status == 0 && len as usize == std::mem::size_of::<libc::c_int>()).then_some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enlarge_send_buffer_raises_unix_stream_sndbuf() {
        let (left, _right) = LocalStream::pair().unwrap();
        enlarge_send_buffer(&left);
        let after = current_send_buffer(left.as_raw_fd()).unwrap();
        assert!(
            after >= MIN_ENLARGED_SEND_BUFFER_BYTES,
            "expected SO_SNDBUF >= {MIN_ENLARGED_SEND_BUFFER_BYTES}, got {after}"
        );
    }
}
