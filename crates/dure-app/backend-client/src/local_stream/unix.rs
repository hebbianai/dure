//! The Unix socket behind [`LocalStream`].

use std::io;
use std::os::fd::AsRawFd as _;
use std::path::Path;

use tokio::io::{AsyncReadExt as _, Interest};
pub use tokio::net::UnixStream as LocalStream;
pub use tokio::net::unix::{OwnedReadHalf as LocalReadHalf, OwnedWriteHalf as LocalWriteHalf};

use super::UncheckedStream;
use crate::WipedBytes;

/// Serves the socket at a path. The file stays when the listener goes.
#[derive(Debug)]
pub struct LocalListener(tokio::net::UnixListener);

impl LocalListener {
    /// Takes `path`, where nothing may be yet.
    ///
    /// # Errors
    /// `AddrInUse` when something is.
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        tokio::net::UnixListener::bind(path).map(Self)
    }

    /// The next client.
    ///
    /// # Errors
    /// As the system's `accept`.
    pub async fn accept(&self) -> io::Result<UncheckedStream> {
        let (stream, _) = self.0.accept().await?;
        Ok(stream.into())
    }
}

pub async fn first_line(
    stream: &mut LocalStream,
    line: &mut Vec<u8>,
    limit: usize,
) -> io::Result<()> {
    let mut peek = WipedBytes(vec![0; 8192]);
    while line.len() < limit {
        let size = peek.0.len().min(limit - line.len());
        let n = stream
            .async_io(Interest::READABLE, || {
                // SAFETY: the stream holds the descriptor open, and size fits
                // the writable slice for the duration of the nonblocking peek.
                let got = unsafe {
                    libc::recv(
                        stream.as_raw_fd(),
                        peek.0.as_mut_ptr().cast(),
                        size,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    )
                };
                usize::try_from(got).map_err(|_| io::Error::last_os_error())
            })
            .await?;
        if n == 0 {
            break;
        }
        let used = peek.0[..n]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(n, |i| i + 1);
        let start = line.len();
        line.resize(start + used, 0);
        stream.read_exact(&mut line[start..]).await?;
        if line.ends_with(b"\n") {
            break;
        }
    }
    Ok(())
}

pub async fn other_end_left(stream: &LocalStream) -> bool {
    stream
        .ready(Interest::WRITABLE)
        .await
        .is_ok_and(|ready| ready.is_write_closed())
}

pub fn nothing_waits(stream: &LocalStream) -> bool {
    let mut byte = [0_u8];
    // SAFETY: the stream holds the descriptor open, and the one byte is
    // writable for the duration of this nonblocking peek.
    let got = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            byte.as_mut_ptr().cast(),
            byte.len(),
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    got < 0 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
}
