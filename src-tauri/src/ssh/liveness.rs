//! How reading a server's key notices that its link went quiet: the OS of the
//! dialled socket drops the connection once data has waited
//! [`UNACKNOWLEDGED_LIMIT`] for an acknowledgement.

use std::{io, net::TcpStream, time::Duration};

/// How long data the server has not acknowledged may wait before the OS gives
/// up on the connection.
const UNACKNOWLEDGED_LIMIT: Duration = Duration::from_secs(30);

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
