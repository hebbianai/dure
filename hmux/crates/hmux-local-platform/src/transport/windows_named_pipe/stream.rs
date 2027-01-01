//! A private pipe read and written as a blocking Unix socket is: it can be
//! cloned, each direction has a limit, and shutting it down ends it for every
//! clone and for the other end.

use super::{
    AcceptedWindowsNamedPipe, OperationOutcome, PipeShared, WindowsNamedPipeInterrupt,
    WindowsNamedPipeTransport, into_io, read_once, unread_bytes, write_once,
};
use crate::local_peer_identity::{
    PeerIdentityError, verify_named_pipe_same_user, verify_named_pipe_server_same_user,
};
use crate::transport::TransportInterrupt as _;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::io::{AsHandle as _, AsRawHandle as _};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// One end of a connection whose other end is a program of this account with
/// the same rights. There is no way to one that was not checked.
pub struct PipeStream(Arc<Mutex<End>>);

struct End {
    /// Gone once the stream was shut down. The system closes the pipe as the
    /// last read or write on it returns.
    pipe: Option<Arc<PipeShared>>,
    /// Read to learn who the client is, and not given out yet.
    first: Option<u8>,
    read_limit: Option<Duration>,
    write_limit: Option<Duration>,
}

impl std::fmt::Debug for PipeStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PipeStream")
    }
}

impl PipeStream {
    fn over(pipe: Arc<PipeShared>, first: Option<u8>) -> Self {
        Self(Arc::new(Mutex::new(End {
            pipe: Some(pipe),
            first,
            read_limit: None,
            write_limit: None,
        })))
    }

    fn end(&self) -> MutexGuard<'_, End> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connects to the pipe at `address`, and checks who serves it before
    /// anything can be written to it.
    ///
    /// # Errors
    /// `NotFound` when nothing serves the address, and `PermissionDenied` when
    /// another account does, or a program with other rights.
    pub fn connect(address: impl AsRef<Path>) -> io::Result<Self> {
        let pipe = WindowsNamedPipeTransport::connect_before(address.as_ref(), None)
            .map_err(into_io)?
            .shared;
        verify_named_pipe_server_same_user(pipe.handle.as_raw_handle()).map_err(refused)?;
        Ok(Self::over(pipe, None))
    }

    /// Another handle of the same stream. Its limits are this one's too.
    ///
    /// # Errors
    /// None on Windows.
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self(Arc::clone(&self.0)))
    }

    /// Ends the stream for every clone, also for one that waits in a read. The
    /// other end still reads what was written, then the end.
    ///
    /// A pipe can't end in one direction only, so each `how` ends both.
    ///
    /// # Errors
    /// `NotConnected` when it was shut down before.
    pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
        let pipe = self.end().pipe.take();
        let shared = pipe.ok_or(io::ErrorKind::NotConnected)?;
        WindowsNamedPipeInterrupt { shared }.interrupt();
        Ok(())
    }

    /// How long one read may wait, without an end by default.
    ///
    /// # Errors
    /// None on Windows.
    pub fn set_read_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        self.end().read_limit = limit;
        Ok(())
    }

    /// How long one write may wait, without an end by default. One that runs
    /// out of time ends the stream: part of it may have gone out.
    ///
    /// # Errors
    /// None on Windows.
    pub fn set_write_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        self.end().write_limit = limit;
        Ok(())
    }

    /// Whether the stream ended, here or at the other end. One whose last
    /// bytes wait to be read has not, and nothing is read off.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        let end = self.end();
        end.pipe.as_ref().is_none_or(|pipe| {
            end.first.is_none() && unread_bytes(pipe.handle.as_handle()).is_err()
        })
    }
}

fn refused(error: PeerIdentityError) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, error)
}

impl AcceptedWindowsNamedPipe {
    /// The stream of this client once it is known to be a program of this
    /// account with the same rights. Windows names a client only once
    /// something was read from it, so this waits for its first byte, which the
    /// stream then still gives.
    ///
    /// # Errors
    /// `PermissionDenied` for another client, `UnexpectedEof` for one that left
    /// without a word, and `TimedOut` for one that says nothing by `deadline`.
    pub fn into_stream_before(self, deadline: Instant) -> io::Result<PipeStream> {
        if self.is_restricted() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let pipe = self.transport.shared;
        let mut first = [0];
        let left = deadline.saturating_duration_since(Instant::now());
        match read_once(&pipe, &mut first, Some(left))? {
            OperationOutcome::Bytes(1..) => {}
            OperationOutcome::TimedOut => return Err(io::ErrorKind::TimedOut.into()),
            OperationOutcome::Bytes(0) | OperationOutcome::Eof | OperationOutcome::Interrupted => {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        verify_named_pipe_same_user(pipe.handle.as_raw_handle()).map_err(refused)?;
        Ok(PipeStream::over(pipe, Some(first[0])))
    }
}

impl Read for &PipeStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(at_first) = buffer.first_mut() else {
            return Ok(0);
        };
        let (pipe, limit) = {
            let mut end = self.end();
            let Some(pipe) = end.pipe.clone() else {
                return Ok(0);
            };
            if let Some(first) = end.first.take() {
                *at_first = first;
                return Ok(1);
            }
            (pipe, end.read_limit)
        };
        match read_once(&pipe, buffer, limit)? {
            OperationOutcome::Bytes(read) => Ok(read),
            OperationOutcome::Eof | OperationOutcome::Interrupted => Ok(0),
            OperationOutcome::TimedOut => Err(io::ErrorKind::TimedOut.into()),
        }
    }
}

impl Write for &PipeStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let (pipe, limit) = {
            let end = self.end();
            let pipe = end.pipe.clone().ok_or(io::ErrorKind::BrokenPipe)?;
            (pipe, end.write_limit)
        };
        match write_once(&pipe, bytes, limit)? {
            OperationOutcome::Bytes(written) => Ok(written),
            OperationOutcome::Eof | OperationOutcome::Interrupted => {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            OperationOutcome::TimedOut => {
                let _ = self.shutdown(Shutdown::Both);
                Err(io::ErrorKind::TimedOut.into())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for PipeStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buffer)
    }
}

impl Write for PipeStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&*self).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::WindowsNamedPipeListener;
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    const SOON: Duration = Duration::from_secs(10);

    fn address() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\hmux-stream-{}-{next}", std::process::id()).into()
    }

    /// The server's end, then the client's, of a connection that said nothing.
    fn pair() -> (PipeStream, PipeStream) {
        let address = address();
        let mut listener = WindowsNamedPipeListener::bind(&address).unwrap();
        let mut client = PipeStream::connect(&address).unwrap();
        client.write_all(&[7]).unwrap();
        let accepted = listener.accept_before(None).unwrap();
        let mut server = accepted
            .into_stream_before(Instant::now() + SOON)
            .expect("a program of this account");
        assert!(!server.has_ended(), "its first byte waits");
        let mut first = [0];
        assert_eq!(server.read(&mut first).unwrap(), 1);
        assert_eq!(first, [7], "the byte that named the client is not lost");
        (server, client)
    }

    fn both_ways(each: impl Fn(PipeStream, PipeStream)) {
        let (server, client) = pair();
        each(server, client);
        let (server, client) = pair();
        each(client, server);
    }

    #[test]
    fn what_was_written_is_read_after_the_writer_ended() {
        both_ways(|mut one, mut other| {
            one.write_all(b"the last words").unwrap();
            one.shutdown(Shutdown::Both).unwrap();
            assert!(one.has_ended());
            assert!(!other.has_ended(), "its words wait");
            let mut said = String::new();
            other.read_to_string(&mut said).unwrap();
            assert_eq!(said, "the last words");
            assert!(other.has_ended());
            let error = other.write_all(b"too late").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        });
    }

    #[test]
    fn a_shutdown_ends_a_read_of_another_clone_and_of_the_other_end() {
        both_ways(|one, mut other| {
            let mut waits = one.try_clone().unwrap();
            let reads = thread::spawn(move || waits.read(&mut [0]).unwrap());
            let reads_there = thread::spawn(move || {
                let read = other.read(&mut [0]).unwrap();
                (read, other.has_ended())
            });
            thread::sleep(Duration::from_millis(100));
            one.shutdown(Shutdown::Write).unwrap();
            assert_eq!(reads.join().unwrap(), 0);
            assert_eq!(reads_there.join().unwrap(), (0, true));
            assert_eq!((&one).read(&mut [0]).unwrap(), 0);
            let error = (&one).write(&[1]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            let again = one.shutdown(Shutdown::Both).unwrap_err();
            assert_eq!(again.kind(), io::ErrorKind::NotConnected);
        });
    }

    #[test]
    fn a_stream_ends_as_its_last_clone_is_dropped() {
        both_ways(|one, mut other| {
            let clone = one.try_clone().unwrap();
            drop(one);
            other
                .set_read_timeout(Some(Duration::from_millis(50)))
                .unwrap();
            let waits = other.read(&mut [0]).unwrap_err();
            assert_eq!(waits.kind(), io::ErrorKind::TimedOut);
            assert!(!other.has_ended());
            drop(clone);
            other.set_read_timeout(Some(SOON)).unwrap();
            assert_eq!(other.read(&mut [0]).unwrap(), 0);
        });
    }

    #[test]
    fn a_read_waits_as_long_as_its_limit_and_loses_nothing() {
        both_ways(|one, mut other| {
            let limits = other.try_clone().unwrap();
            limits
                .set_read_timeout(Some(Duration::from_millis(50)))
                .unwrap();
            for _ in 0..3 {
                let error = other.read(&mut [0]).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            }
            (&one).write_all(&[1, 2, 3]).unwrap();
            let mut said = [0; 3];
            other.read_exact(&mut said).unwrap();
            assert_eq!(said, [1, 2, 3]);
        });
    }

    #[test]
    fn a_write_that_nobody_reads_ends_the_stream_at_its_limit() {
        both_ways(|mut one, other| {
            one.set_write_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            let much = vec![0; 1024 * 1024];
            let error = one.write_all(&much).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(one.has_ended());
            drop(other);
        });
    }

    #[test]
    fn both_directions_work_at_once() {
        both_ways(|one, other| {
            let much: Vec<u8> = (0..1024 * 1024_u32).map(|at| at.to_le_bytes()[0]).collect();
            thread::scope(|scope| {
                for stream in [&one, &other] {
                    let (mut writes, mut reads) = (stream, stream);
                    scope.spawn({
                        let much = &much;
                        move || writes.write_all(much).unwrap()
                    });
                    scope.spawn({
                        let much = &much;
                        move || {
                            let mut said = vec![0; much.len()];
                            reads.read_exact(&mut said).unwrap();
                            assert!(said == *much, "in order and whole");
                        }
                    });
                }
            });
        });
    }

    #[test]
    fn a_client_that_says_nothing_is_not_waited_for_without_end() {
        let address = address();
        let mut listener = WindowsNamedPipeListener::bind(&address).unwrap();
        let client = PipeStream::connect(&address).unwrap();
        let accepted = listener.accept_before(None).unwrap();
        let soon = Instant::now() + Duration::from_millis(50);
        let error = accepted.into_stream_before(soon).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(client.has_ended());

        let client = PipeStream::connect(&address).unwrap();
        let accepted = listener.accept_before(None).unwrap();
        drop(client);
        let error = accepted
            .into_stream_before(Instant::now() + SOON)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn nobody_serves_an_address_without_a_pipe() {
        let error = PipeStream::connect(address()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
