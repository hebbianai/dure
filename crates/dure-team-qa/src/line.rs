//! One end of a TLS session that carries frames, and how the session ended.
//!
//! Both scripted ends use it. It reads into a buffer of its own, so a wait
//! that runs out in the middle of a frame loses nothing, and a watch can stop
//! reading to write a `ping` and go on where it was.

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
    /// frame. The relay or the network can do this at will.
    Lost,
    /// Nothing came within the wait.
    TimedOut,
    /// What came is not a frame within the bound.
    Broken(String),
}

pub struct Line<C> {
    tls: StreamOwned<C, TcpStream>,
    /// Bytes read from the session and not yet taken as a frame.
    inbox: Vec<u8>,
}

impl<C, S> Line<C>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    pub(crate) fn new(tls: StreamOwned<C, TcpStream>) -> Self {
        Self {
            tls,
            inbox: Vec::new(),
        }
    }

    pub(crate) fn connection(&self) -> &ConnectionCommon<S> {
        &self.tls.conn
    }

    /// A handle that ends this session from another thread, as the network
    /// would: no `close_notify`.
    ///
    /// # Errors
    /// When the socket can't be duplicated.
    pub fn cutter(&self) -> io::Result<Cutter> {
        Ok(Cutter::new(self.tls.sock.try_clone()?))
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
            .map_err(|_| End::Lost)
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
            let _ = self.tls.sock.set_read_timeout(Some(left));
            let mut buffer = [0; 16 * 1024];
            match self.tls.read(&mut buffer) {
                Ok(0) if self.inbox.is_empty() => return Err(End::Closed),
                Ok(0) => return Err(End::Lost),
                Ok(read) => self.inbox.extend_from_slice(&buffer[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return Err(End::Lost),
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

    /// End the session as only its holder can: `close_notify`, then close.
    pub fn close(mut self) {
        self.tls.conn.send_close_notify();
        let _ = self.tls.flush();
        let _ = self.tls.sock.shutdown(Shutdown::Write);
        // Read on until the other end closes too, or a little while: closing
        // a socket with unread bytes resets it, and a reset could overtake the
        // `close_notify` on the way.
        let _ = self.tls.sock.set_read_timeout(Some(Duration::from_secs(1)));
        let mut sink = [0; 1024];
        while matches!(self.tls.sock.read(&mut sink), Ok(read) if read > 0) {}
    }

    /// End the session as the network would: no `close_notify`.
    pub fn cut(self) {
        let _ = self.tls.sock.shutdown(Shutdown::Both);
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
