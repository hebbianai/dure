//! One connection between the hub and the app's screen on this computer.
//!
//! Dure on Windows hosts no hub yet: there the type has no value, so nothing
//! that needs a connection can run.

#[cfg(windows)]
pub use nothing_yet::LinkStream;
#[cfg(unix)]
pub use std::os::unix::net::UnixStream as LinkStream;

/// Whether the other end closed the stream. What it still wrote before that counts as
/// open, and nothing is read off.
#[cfg(unix)]
pub(super) fn closed_by_its_peer(stream: &LinkStream) -> bool {
    use std::io;
    use std::os::fd::AsRawFd as _;
    let mut byte = 0_u8;
    // SAFETY: the descriptor is open for as long as `stream` is borrowed, and one byte
    // is written into `byte` at most.
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            std::ptr::from_mut(&mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    let waits = || {
        matches!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        )
    };
    read == 0 || (read < 0 && !waits())
}

#[cfg(windows)]
pub(super) use nothing_yet::closed_by_its_peer;

#[cfg(windows)]
mod nothing_yet {
    use std::convert::Infallible;
    use std::io::{self, Read, Write};
    use std::net::Shutdown;
    use std::path::Path;
    use std::time::Duration;

    #[derive(Debug)]
    pub struct LinkStream(Infallible);

    impl LinkStream {
        pub fn connect(_path: impl AsRef<Path>) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn try_clone(&self) -> io::Result<Self> {
            match self.0 {}
        }

        pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
            match self.0 {}
        }

        pub fn set_nonblocking(&self, _on: bool) -> io::Result<()> {
            match self.0 {}
        }

        pub fn set_read_timeout(&self, _limit: Option<Duration>) -> io::Result<()> {
            match self.0 {}
        }

        pub fn set_write_timeout(&self, _limit: Option<Duration>) -> io::Result<()> {
            match self.0 {}
        }
    }

    impl Read for LinkStream {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            match self.0 {}
        }
    }

    impl Read for &LinkStream {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            match self.0 {}
        }
    }

    impl Write for LinkStream {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            match self.0 {}
        }

        fn flush(&mut self) -> io::Result<()> {
            match self.0 {}
        }
    }

    impl Write for &LinkStream {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            match self.0 {}
        }

        fn flush(&mut self) -> io::Result<()> {
            match self.0 {}
        }
    }

    pub fn closed_by_its_peer(stream: &LinkStream) -> bool {
        match stream.0 {}
    }
}
