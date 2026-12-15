//! How a libssh2 session notices that its link went quiet: a laptop slept, a
//! NAT forgot the connection, or a network went away without closing
//! anything.
//!
//! libssh2 never reads a reply to its keepalives, so a keepalive cannot tell
//! this client that the server stopped answering. What it does is put data on
//! the link. libssh2 sends one itself when it is due and a blocking call waits
//! on the socket. Non-blocking work that waits on a quiet remote, such as a
//! command `exec` runs, sends one through [`keep_alive`]. The OS of a dialled
//! socket drops the connection once data has waited [`UNACKNOWLEDGED_LIMIT`]
//! for an acknowledgement ([`bound_unacknowledged`]). The work then fails on
//! the socket about 45 s after the server last answered, instead of waiting
//! for its deadline.

use ssh2::Session;
use std::{io, net::TcpStream, time::Duration};

/// Seconds between keepalives while work waits on a session.
const KEEPALIVE_INTERVAL_S: u32 = 15;
/// How long data the server has not acknowledged may wait before the OS gives
/// up on the connection.
const UNACKNOWLEDGED_LIMIT: Duration = Duration::from_secs(30);

/// Keepalives for `session`, every [`KEEPALIVE_INTERVAL_S`], asking for no
/// reply. libssh2 never reads one, and each reply would stay queued on the
/// session for as long as it lives, every 15 s on a session that blocks for
/// hours.
pub(super) fn configure(session: &Session) {
    session.set_keepalive(false, KEEPALIVE_INTERVAL_S);
}

/// A keepalive on `session` when one is due and its socket has room for it,
/// otherwise nothing. An error means the link is gone.
///
/// libssh2 builds a keepalive in its own stack frame. If the socket took only
/// part of one, libssh2 would keep the rest pending under that frame's address
/// and refuse every other packet until a send from the same address finished
/// it. A keepalive that waits for room goes out whole.
pub(super) fn keep_alive(session: &Session) -> Result<(), String> {
    if !has_room_to_send(session) {
        return Ok(());
    }
    session
        .keepalive_send()
        .map(drop)
        .map_err(|error| format!("keepalive: {error}"))
}

/// Whether `socket` would take a write now. A socket in error is left to the
/// reads and writes that report it.
#[cfg(unix)]
fn has_room_to_send(socket: &impl std::os::fd::AsRawFd) -> bool {
    let mut descriptor = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid `pollfd` for one descriptor, and no wait.
    let ready = unsafe { libc::poll(&raw mut descriptor, 1, 0) };
    ready > 0 && descriptor.revents & libc::POLLOUT != 0
}

#[cfg(windows)]
fn has_room_to_send(socket: &impl std::os::windows::io::AsRawSocket) -> bool {
    use windows::Win32::Networking::WinSock::{WSAPoll, POLLWRNORM, SOCKET, WSAPOLLFD};
    let mut descriptor = WSAPOLLFD {
        fd: SOCKET(socket.as_raw_socket() as usize),
        events: POLLWRNORM,
        revents: Default::default(),
    };
    // SAFETY: one valid `WSAPOLLFD` for one socket, and no wait.
    let ready = unsafe { WSAPoll(&raw mut descriptor, 1, 0) };
    ready > 0 && descriptor.revents.0 & POLLWRNORM.0 != 0
}

/// Has the OS drop `stream`'s connection once data has waited
/// [`UNACKNOWLEDGED_LIMIT`] for an acknowledgement. Where the OS has no such
/// bound, retransmissions keep to its defaults.
pub(super) fn bound_unacknowledged(stream: &TcpStream) -> io::Result<()> {
    platform::bound_unacknowledged(stream, UNACKNOWLEDGED_LIMIT)
}

#[cfg(unix)]
fn set_tcp_option<T>(stream: &TcpStream, name: libc::c_int, value: T) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor is the open socket `stream` owns, and `value`
    // lives for the call with the size passed.
    let result = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            name,
            (&raw const value).cast(),
            std::mem::size_of::<T>() as libc::socklen_t,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod platform {
    use std::{io, net::TcpStream, time::Duration};

    pub(super) fn bound_unacknowledged(stream: &TcpStream, limit: Duration) -> io::Result<()> {
        let milliseconds = libc::c_uint::try_from(limit.as_millis()).unwrap_or(libc::c_uint::MAX);
        super::set_tcp_option(stream, libc::TCP_USER_TIMEOUT, milliseconds)
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod platform {
    use std::{io, net::TcpStream, time::Duration};

    /// `<netinet/tcp.h>`: seconds after which retransmissions stop and the
    /// connection is dropped. The `libc` crate does not name it.
    pub(super) const TCP_RXT_CONNDROPTIME: libc::c_int = 0x80;

    pub(super) fn bound_unacknowledged(stream: &TcpStream, limit: Duration) -> io::Result<()> {
        let seconds = libc::c_int::try_from(limit.as_secs()).unwrap_or(libc::c_int::MAX);
        super::set_tcp_option(stream, TCP_RXT_CONNDROPTIME, seconds)
    }
}

#[cfg(windows)]
mod platform {
    use std::{io, net::TcpStream, os::windows::io::AsRawSocket, time::Duration};
    use windows::Win32::Networking::WinSock::{setsockopt, IPPROTO_TCP, SOCKET, TCP_MAXRT};

    pub(super) fn bound_unacknowledged(stream: &TcpStream, limit: Duration) -> io::Result<()> {
        let seconds = u32::try_from(limit.as_secs()).unwrap_or(u32::MAX);
        // SAFETY: the socket is the open one `stream` owns, and the value is
        // the DWORD `TCP_MAXRT` takes.
        let result = unsafe {
            setsockopt(
                SOCKET(stream.as_raw_socket() as usize),
                IPPROTO_TCP.0,
                TCP_MAXRT,
                Some(&seconds.to_ne_bytes()),
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    windows
)))]
mod platform {
    use std::{io, net::TcpStream, time::Duration};

    pub(super) fn bound_unacknowledged(_: &TcpStream, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod room_tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;

    #[test]
    fn a_keepalive_waits_while_the_send_buffer_is_full() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _peer = listener.accept().unwrap();
        assert!(has_room_to_send(&stream));

        // The peer never reads. Data in flight can still free room as it is
        // acknowledged, so write until the peer's window is closed too and
        // the socket stays without room.
        stream.set_nonblocking(true).unwrap();
        let chunk = [0_u8; 64 * 1024];
        let full = (0..1_000).any(|_| {
            while stream.write(&chunk).is_ok() {}
            !has_room_to_send(&stream) && {
                std::thread::sleep(Duration::from_millis(20));
                !has_room_to_send(&stream)
            }
        });

        assert!(full, "a full send buffer still reported room");
    }
}

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "android", target_os = "macos")
))]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The bound as the OS reports it back, in the unit it takes.
    fn reported(stream: &TcpStream) -> u64 {
        use std::os::fd::AsRawFd;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let name = libc::TCP_USER_TIMEOUT;
        #[cfg(target_os = "macos")]
        let name = platform::TCP_RXT_CONNDROPTIME;
        let mut value: libc::c_uint = 0;
        let mut size = std::mem::size_of_val(&value) as libc::socklen_t;
        // SAFETY: `value` and `size` outlive the call and describe each other.
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::IPPROTO_TCP,
                name,
                (&raw mut value).cast(),
                &raw mut size,
            )
        };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
        u64::from(value)
    }

    #[test]
    fn a_dialled_socket_is_dropped_after_its_unacknowledged_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();

        bound_unacknowledged(&stream).unwrap();

        #[cfg(any(target_os = "linux", target_os = "android"))]
        let expected = UNACKNOWLEDGED_LIMIT.as_millis() as u64;
        #[cfg(target_os = "macos")]
        let expected = UNACKNOWLEDGED_LIMIT.as_secs();
        assert_eq!(reported(&stream), expected);
    }
}
