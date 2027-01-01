//! One connection between the hub and the app's screen on this computer.
//!
//! On Windows it is a pipe. Each end has checked that the other is a program of
//! this account with the same rights before anything is said, as the app and the
//! backend do. A pipe can't end in one direction only, so a shutdown ends both.

#[cfg(windows)]
pub use hmux_local_platform::transport::windows_named_pipe::PipeStream as LinkStream;
#[cfg(unix)]
pub use std::os::unix::net::UnixStream as LinkStream;

/// Whether the other end closed the stream. What it still wrote before that counts as
/// open, and nothing is read off.
#[cfg(unix)]
pub(super) fn closed_by_its_peer(stream: &LinkStream) -> bool {
    use std::io;
    use std::os::fd::AsRawFd as _;
    let mut byte = 0_u8;
    // SAFETY: the descriptor is open for as long as `stream` is borrowed, and one byte
    // is written into `byte` at most.
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            std::ptr::from_mut(&mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    let waits = || {
        matches!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        )
    };
    read == 0 || (read < 0 && !waits())
}

/// Whether the other end closed the stream. What it still wrote before that counts as
/// open, and nothing is read off.
#[cfg(windows)]
pub(super) fn closed_by_its_peer(stream: &LinkStream) -> bool {
    stream.has_ended()
}
