//! One end of a TLS session that carries frames, and how the session ended.
//!
//! Both scripted ends use it. It reads into a buffer of its own, so a wait
//! that runs out in the middle of a frame loses nothing, and a watch can stop
//! reading to write a `ping` and go on where it was.

use crate::socket::Socket;
use dure_hub_protocol::frame;
use rustls::{ConnectionCommon, SideData, StreamOwned};
use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, TcpStream};
use std::ops::DerefMut;
use std::time::{Duration, Instant};

/// How a session ended, as the end that reads it can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The other end sent a TLS `close_notify`, between two frames. Only the
    /// holder of the session's key can do this.
    Closed,
    /// The connection ended without `close_notify`, or in the middle of a
    /// frame. The relay or the network can do this at will. What this end saw
    /// of it is for the report.
    Lost(String),
    /// Nothing came within the wait.
    TimedOut,
    /// What came is not a frame within the bound.
    Broken(String),
}

pub struct Line<C> {
    tls: StreamOwned<C, Socket>,
    /// Bytes read from the session and not yet taken as a frame.
    inbox: Vec<u8>,
}

impl<C, S> Line<C>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    pub(crate) fn new(tls: StreamOwned<C, Socket>) -> Self {
        Self {
            tls,
            inbox: Vec::new(),
        }
    }

    pub(crate) fn connection(&self) -> &ConnectionCommon<S> {
        &self.tls.conn
    }

    /// Write one frame of at most `limit` bytes, exactly as given.
    ///
    /// # Errors
    /// [`End::Broken`] when the frame is over `limit`, [`End::Lost`] when the
    /// connection is gone.
    pub fn write(&mut self, bytes: &[u8], limit: usize) -> Result<(), End> {
        let framed =
            frame::encode_bytes(bytes, limit).map_err(|error| End::Broken(error.to_string()))?;
        self.write_raw(&framed)
    }

    /// Write bytes that are not a frame of this contract: a hello, or
    /// something broken on purpose.
    ///
    /// # Errors
    /// [`End::Lost`] when the connection is gone.
    pub fn write_raw(&mut self, bytes: &[u8]) -> Result<(), End> {
        self.tls
            .write_all(bytes)
            .and_then(|()| self.tls.flush())
            .map_err(|error| End::Lost(error.to_string()))
    }

    /// The next frame, waiting at most `wait` for it.
    ///
    /// # Errors
    /// How the session ended instead, [`End::TimedOut`] among them.
    pub fn read(&mut self, limit: usize, wait: Duration) -> Result<Vec<u8>, End> {
        self.poll(limit, wait)?.ok_or(End::TimedOut)
    }

    /// The next frame if one comes within `wait`, and `None` if none does.
    ///
    /// # Errors
    /// How the session ended.
    pub fn poll(&mut self, limit: usize, wait: Duration) -> Result<Option<Vec<u8>>, End> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(frame) = self.take(limit)? {
                return Ok(Some(frame));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let _ = self.tls.sock.0.set_read_timeout(Some(left));
            let mut buffer = [0; 16 * 1024];
            match self.tls.read(&mut buffer) {
                Ok(0) if self.inbox.is_empty() => return Err(End::Closed),
                Ok(0) => return Err(End::Lost("closed in the middle of a frame".to_string())),
                Ok(read) => self.inbox.extend_from_slice(&buffer[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(End::Lost(error.to_string())),
            }
        }
    }

    /// A whole frame from the buffer, if one is there.
    fn take(&mut self, limit: usize) -> Result<Option<Vec<u8>>, End> {
        let Some(prefix) = self.inbox.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*prefix) as usize;
        if length == 0 || length > limit {
            return Err(End::Broken(format!(
                "a frame of {length} bytes where at most {limit} may come"
            )));
        }
        if self.inbox.len() < 4 + length {
            return Ok(None);
        }
        let frame = self.inbox[4..4 + length].to_vec();
        self.inbox.drain(..4 + length);
        Ok(Some(frame))
    }

    /// End the session as only its holder can: `close_notify`, bounded drain,
    /// write-half shutdown, then close.
    ///
    /// Draining unread peer bytes before `Shutdown::Write` keeps a relay pipe
    /// (`dure-relay`) open while the peer reads the final frame and
    /// `close_notify` and absorbs any pipelined frames so closing the socket
    /// does not trigger a TCP reset that discards `revoked` on Windows.
    pub fn close(mut self) {
        self.tls.conn.send_close_notify();
        if self.tls.flush().is_ok() {
            drain_after_close_notify(
                &mut self.tls.sock.0,
                CLOSE_DRAIN_TIMEOUT,
                MAX_CLOSE_DRAIN_BYTES,
            );
        }
        let _ = self.tls.sock.0.shutdown(Shutdown::Write);
    }

    /// End the session as the network would: no `close_notify`.
    pub fn cut(self) {
        let _ = self.tls.sock.0.shutdown(Shutdown::Both);
    }
}

/// How long [`Line::close`] drains unread peer bytes after flushing
/// `close_notify`, matching the real host's `team_gate::end_in_order`.
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

/// Maximum bytes [`Line::close`] drains before shutting down the write half and
/// closing the socket, so a streaming peer cannot pin the close path.
const MAX_CLOSE_DRAIN_BYTES: usize = 128 * 1024;

fn drain_after_close_notify(socket: &mut TcpStream, timeout: Duration, max_bytes: usize) {
    let deadline = Instant::now() + timeout;
    let mut drained = 0;
    let mut sink = [0; 1024];
    while drained < max_bytes {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if left.is_zero() {
            break;
        }
        if socket.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match socket.read(&mut sink) {
            Ok(0) => break,
            Ok(read) => drained = drained.saturating_add(read),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// Ends a session from another thread, without `close_notify`.
pub struct Cutter(TcpStream);

impl Cutter {
    pub(crate) fn new(socket: TcpStream) -> Self {
        Self(socket)
    }

    pub fn cut(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn drain_stops_within_its_byte_bound_when_a_peer_keeps_writing() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        let address = listener.local_addr().expect("bound");
        let writer = thread::spawn(move || {
            let mut peer = TcpStream::connect(address).expect("connected");
            let chunk = [b'x'; 4096];
            while peer.write_all(&chunk).is_ok() {}
        });
        let (mut server, _) = listener.accept().expect("accepted");
        let started = Instant::now();
        drain_after_close_notify(&mut server, Duration::from_secs(5), 8 * 1024);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "drain did not stop at its byte bound"
        );
        drop(server);
        writer.join().expect("writer finished");
    }

    #[test]
    fn drain_stops_within_its_timeout_when_a_peer_stays_open() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        let address = listener.local_addr().expect("bound");
        let _peer = TcpStream::connect(address).expect("connected");
        let (mut server, _) = listener.accept().expect("accepted");
        let started = Instant::now();
        drain_after_close_notify(&mut server, Duration::from_millis(80), 8 * 1024);
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(60), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }
}
