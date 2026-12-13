//! A socket that can be waited on for a while and then used on.

use std::io::{self, IoSlice, Read, Write};
use std::net::TcpStream;

/// What Winsock says now and then, instead of that the wait ran out, when bytes
/// arrive at the moment a receive runs into its timeout (`WSA_IO_PENDING`). The
/// receive is over, and those bytes are gone with it.
const WINSOCK_STILL_PENDING: i32 = 997;

/// A TCP socket on which a read that runs into its timeout says so, and loses
/// nothing.
///
/// On Windows neither holds for a plain socket (see [`WINSOCK_STILL_PENDING`]),
/// and a watch reads again after every wait that ran out. So the wait here is
/// a peek, which takes nothing, and bytes are taken only once they are there.
pub(crate) struct Socket(pub(crate) TcpStream);

impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.peek(&mut [0]).map_err(wait_error)?;
        self.0.read(buffer)
    }
}

impl Write for Socket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    /// rustls hands over all it has to send at once, and it goes as one.
    fn write_vectored(&mut self, buffers: &[IoSlice<'_>]) -> io::Result<usize> {
        self.0.write_vectored(buffers)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Why a wait for bytes ended without any.
fn wait_error(error: io::Error) -> io::Error {
    if cfg!(windows) && error.raw_os_error() == Some(WINSOCK_STILL_PENDING) {
        io::ErrorKind::TimedOut.into()
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn a_wait_that_ran_out_takes_nothing_from_what_comes_later() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        let mut peer =
            TcpStream::connect(listener.local_addr().expect("bound")).expect("connected");
        let (stream, _) = listener.accept().expect("accepted");
        let mut socket = Socket(stream);
        let mut came = [0; 8];

        let wait = |socket: &Socket, wait| socket.0.set_read_timeout(Some(wait)).expect("set");
        wait(&socket, Duration::from_millis(20));
        let ran_out = socket.read(&mut came).expect_err("nothing was written");
        assert!(
            matches!(
                ran_out.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ),
            "{ran_out:?}"
        );

        peer.write_all(b"ping").expect("written");
        wait(&socket, Duration::from_secs(20));
        assert_eq!(socket.read(&mut came).expect("read"), 4);
        assert_eq!(&came[..4], b"ping");
        drop(peer);
        assert_eq!(socket.read(&mut came).expect("the end"), 0);
    }

    /// Winsock gives this answer about once in a hundred thousand waits, so it
    /// is made here. No other system says this of a wait, so there the error
    /// stays as it is.
    #[test]
    fn winsocks_other_answer_to_a_wait_that_ran_out_is_a_timeout() {
        let pending = wait_error(io::Error::from_raw_os_error(WINSOCK_STILL_PENDING));
        assert_eq!(pending.kind() == io::ErrorKind::TimedOut, cfg!(windows));

        let reset = wait_error(io::ErrorKind::ConnectionReset.into());
        assert_eq!(reset.kind(), io::ErrorKind::ConnectionReset);
    }
}
