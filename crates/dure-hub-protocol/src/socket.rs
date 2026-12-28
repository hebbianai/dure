//! How this side ends a connection that another of its threads may wait on.

use std::io;
use std::net::{Shutdown, TcpStream};

/// End the connection for every handle to it, and wake a thread of this process
/// that waits to read from it or to write to it.
///
/// On Windows a shutdown leaves a read that waits already where it is, until its
/// time is over. It is cancelled there. A read that comes later finds the
/// connection ended. An error says that it had ended before.
pub fn end_connection(stream: &TcpStream) -> io::Result<()> {
    let ended = stream.shutdown(Shutdown::Both);
    #[cfg(windows)]
    windows::cancel_what_waits(stream);
    ended
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::net::TcpStream;
    use std::os::windows::io::AsRawSocket as _;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelIoEx(file: *mut c_void, overlapped: *const c_void) -> i32;
    }

    pub(super) fn cancel_what_waits(stream: &TcpStream) {
        // SAFETY: the socket is open for as long as `stream` is borrowed, and no
        // memory is handed over. It only ends calls of this process. That none
        // waited is no error.
        unsafe { CancelIoEx(stream.as_raw_socket() as *mut c_void, std::ptr::null()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Its peer says nothing, and its own limit is far away.
    #[test]
    fn a_read_that_waits_ends_with_the_connection() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        for waited in [0, 1, 20] {
            for limit in [None, Some(Duration::from_secs(60))] {
                let mut reader = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
                let _peer = listener.accept().unwrap();
                reader.set_read_timeout(limit).unwrap();
                let end = reader.try_clone().unwrap();
                let (said, read) = mpsc::channel();
                std::thread::spawn(move || {
                    said.send(None).unwrap();
                    said.send(Some(matches!(reader.read(&mut [0]), Ok(0) | Err(_))))
                        .unwrap();
                });
                assert_eq!(read.recv().unwrap(), None);
                std::thread::sleep(Duration::from_millis(waited));
                end_connection(&end).unwrap();
                let woken = read.recv_timeout(Duration::from_secs(10));
                assert_eq!(woken, Ok(Some(true)), "after {waited} ms, limit {limit:?}");
            }
        }
    }
}
