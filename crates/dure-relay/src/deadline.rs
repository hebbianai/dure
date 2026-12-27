//! Reading from a connection until one moment: for a connection that hasn't said
//! who it is yet, and for a control connection's ping interval.

use std::io::{ErrorKind, Read, Result};
use std::net::TcpStream;
use std::time::Instant;

/// Reads a connection until `deadline` and not past it, however many reads that
/// takes. A read timeout alone starts again with every byte that arrives.
pub(crate) struct ReadUntil<'a> {
    pub(crate) stream: &'a TcpStream,
    pub(crate) deadline: Instant,
}

impl Read for ReadUntil<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buffer)
    }
}
