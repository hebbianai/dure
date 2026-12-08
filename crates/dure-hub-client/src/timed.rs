//! A socket that has to be done by a given moment.

use crate::HubClientError;
use dure_hub_protocol::hello;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// How long opening a connection may take: the relay's introduction, TLS and
/// the hub's acknowledgement together. The hub gives a caller as long to prove
/// itself (`phone-hub/src/server.rs`, `PRE_AUTH_BUDGET`).
pub const OPEN_BUDGET: Duration = Duration::from_secs(30);

/// How long one read or write may wait. The hub answers inside it, so the value
/// is the protocol's.
const IO_TIMEOUT: Duration = hello::CLIENT_READ_TIMEOUT;

/// A socket and the moment by which what it is used for has to be done: first
/// opening the connection, then each team call or each frame of a watch.
///
/// A socket's own timeout starts again at every read, so a relay that sends a
/// byte now and then could hold a caller for hours. Here every read and write
/// waits at most for what is left until that moment.
#[derive(Debug)]
pub struct TimedSocket {
    stream: TcpStream,
    deadline: Instant,
}

impl TimedSocket {
    pub(crate) fn new(stream: TcpStream, deadline: Instant) -> Self {
        Self { stream, deadline }
    }

    /// What comes next has `budget`, from now.
    pub(crate) fn allow(&mut self, budget: Duration) {
        self.deadline = Instant::now() + budget;
    }

    /// Another handle to the same socket.
    pub(crate) fn second_handle(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }

    /// The plain socket: no deadline, and the protocol's wait for each read and
    /// write.
    pub(crate) fn opened(self) -> TcpStream {
        set_timeouts(&self.stream, IO_TIMEOUT);
        self.stream
    }

    fn arm(&self) -> io::Result<()> {
        set_timeouts(&self.stream, time_left(self.deadline)?.min(IO_TIMEOUT));
        Ok(())
    }
}

/// What is left until `deadline`.
pub(crate) fn time_left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the time for this connection ran out",
        ))
    } else {
        Ok(left)
    }
}

/// macOS refuses to set an option on a socket the other side has reset. Such a
/// socket never waits, and what it already received is still to be read, so a
/// refusal here is no failure.
fn set_timeouts(stream: &TcpStream, wait: Duration) {
    let _ = stream.set_read_timeout(Some(wait));
    let _ = stream.set_write_timeout(Some(wait));
}

impl Read for TimedSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.arm()?;
        self.stream.read(buffer)
    }
}

impl Write for TimedSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.arm()?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(crate) fn unreachable(error: io::Error) -> HubClientError {
    HubClientError::Unreachable(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The other side is there and has written, so only the deadline stops
    /// either direction.
    #[test]
    fn nothing_is_read_or_written_past_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let stream = TcpStream::connect(listener.local_addr().expect("bound")).expect("connected");
        let (mut peer, _) = listener.accept().expect("accepted");
        peer.write_all(b"here").expect("written");

        let mut socket = TimedSocket::new(stream, Instant::now());

        for outcome in [socket.read(&mut [0; 4]), socket.write(b"hello")] {
            assert_eq!(outcome.expect_err("late").kind(), io::ErrorKind::TimedOut);
        }
    }
}
