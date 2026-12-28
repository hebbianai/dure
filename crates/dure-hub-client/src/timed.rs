//! A socket that has to be done by a given moment.

use crate::HubClientError;
use dure_hub_protocol::{hello, socket::end_connection};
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

    /// End the connection for every handle to it.
    pub(crate) fn close(&self) {
        let _ = end_connection(&self.stream);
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

    /// Once the hello is out, a caller hears only that the connection was lost.
    /// What the system said is written here, with how close it was to the
    /// deadline. A read that finds the end of the connection is no error, and
    /// writes nothing.
    fn log(&self, doing: &str, error: &io::Error) {
        if !is_a_wait(error) {
            let left = self.deadline.saturating_duration_since(Instant::now());
            eprintln!(
                "[hub] The connection failed while {doing}, {left:?} before its deadline: {error} ({:?})",
                error.kind()
            );
        }
    }
}

/// The wait was over or a signal came. A caller is told of the first as a hub
/// that did not answer, not as a lost connection.
fn is_a_wait(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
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
        self.stream
            .read(buffer)
            .inspect_err(|error| self.log("reading", error))
    }
}

impl Write for TimedSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.arm()?;
        // Linux tells of a reset once, so this may be the only word of it.
        let written = self
            .stream
            .write(buffer)
            .inspect_err(|error| self.log("writing", error));
        match written {
            // The other side has gone. What it wrote before may still be here to
            // read, and rustls would hold on to these bytes and fail every read
            // over them. Everything written is followed by a read, which finds
            // either that answer or the end of the connection.
            Err(error) if has_gone(&error) => Ok(buffer.len()),
            outcome => outcome,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn has_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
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

    /// An open connection has the protocol's wait, whatever was left to open it.
    #[test]
    fn an_opened_socket_waits_as_long_as_the_protocol_says() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let stream = TcpStream::connect(listener.local_addr().expect("bound")).expect("connected");
        let left = Duration::from_millis(100);
        let mut socket = TimedSocket::new(stream, Instant::now() + left);
        socket
            .write_all(b"hello")
            .expect("written under the deadline");

        let opened = socket.opened();

        let wait = Some(hello::CLIENT_READ_TIMEOUT);
        assert_eq!(opened.read_timeout().expect("set"), wait);
        assert_eq!(opened.write_timeout().expect("set"), wait);
    }

    /// The peer answers and goes without reading, so the connection is reset
    /// and the second write fails. Windows drops what had arrived, so there the
    /// read finds the end instead.
    #[test]
    fn what_a_peer_wrote_before_it_went_is_read_after_writes_to_it_failed() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let stream = TcpStream::connect(listener.local_addr().expect("bound")).expect("connected");
        let (mut peer, _) = listener.accept().expect("accepted");
        peer.write_all(b"no").expect("answered");
        drop(peer);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut socket = TimedSocket::new(stream, deadline);

        for _ in 0..3 {
            assert_eq!(socket.write(b"hello").expect("passed over"), 5);
            std::thread::sleep(Duration::from_millis(50));
        }

        let mut answer = [0; 2];
        let read = socket.read(&mut answer);
        assert!(matches!(read, Ok(2)) || cfg!(windows), "{read:?}");
    }
}
