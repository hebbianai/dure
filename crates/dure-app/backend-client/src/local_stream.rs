//! The local connection between a backend and its clients on one computer: a
//! Unix socket, and on Windows a named pipe that only this account and the
//! system may open.

use std::io;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

pub use platform::{LocalListener, LocalReadHalf, LocalStream, LocalWriteHalf};
#[cfg(windows)]
pub use windows::{BACKEND_PIPES, is_pipe_of_a_backend};

/// A client that a listener accepted, before its account is known. The check
/// is all it can do, so nobody else's request is ever read, or acted on.
#[derive(Debug)]
pub struct UncheckedStream(LocalStream);

impl From<LocalStream> for UncheckedStream {
    fn from(stream: LocalStream) -> Self {
        Self(stream)
    }
}

impl UncheckedStream {
    /// The stream of a client that belongs to this account. Windows names a
    /// client only once something was read from it, so there this waits for
    /// its first byte, which the stream then still gives: the caller sets the
    /// limit.
    ///
    /// # Errors
    /// `PermissionDenied` with the [`PeerRefused`] for another client, and
    /// `UnexpectedEof` when it left without a word.
    pub async fn check(self) -> io::Result<LocalStream> {
        #[cfg(unix)]
        let stream = self.0;
        #[cfg(windows)]
        let mut stream = self.0;
        #[cfg(windows)]
        stream.wait_until_named().await?;
        comes_from_this_account(&stream)
            .map_err(|refused| io::Error::new(io::ErrorKind::PermissionDenied, refused))?;
        Ok(stream)
    }
}

/// Why the other end of a connection is not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerRefused {
    /// It belongs to another account.
    OtherAccount,
    /// One side runs as administrator on Windows and the other does not.
    OtherRights,
    /// It could not be asked, as when it has just ended.
    Unknown,
}

impl std::fmt::Display for PeerRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::OtherAccount => "the other end belongs to another account",
            Self::OtherRights => {
                "one side runs as administrator and the other does not; start both the same way"
            }
            Self::Unknown => "whose the other end is could not be checked",
        })
    }
}

impl std::error::Error for PeerRefused {}

/// Connects to a program of this account at `address`. Other accounts are kept
/// out of the folder a socket is in; a pipe has none, so there the server is
/// checked before anything is written to it.
///
/// # Errors
/// As [`LocalStream::connect`], and `PermissionDenied` when another account
/// serves the pipe.
pub async fn connect_to_own(address: impl AsRef<std::path::Path>) -> std::io::Result<LocalStream> {
    let stream = LocalStream::connect(address).await?;
    #[cfg(windows)]
    serves_this_account(&stream)
        .map_err(|refused| std::io::Error::new(std::io::ErrorKind::PermissionDenied, refused))?;
    Ok(stream)
}

/// The server a client connected to belongs to this account. Asked before
/// anything is written to it.
///
/// # Errors
/// When it does not, or on Windows runs with other rights.
pub fn serves_this_account(stream: &LocalStream) -> Result<(), PeerRefused> {
    #[cfg(unix)]
    return same_user(stream);
    #[cfg(windows)]
    stream.verify_server()
}

/// The client a listener accepted belongs to this account. Windows promises an
/// answer only once something was read from it.
pub(crate) fn comes_from_this_account(stream: &LocalStream) -> Result<(), PeerRefused> {
    #[cfg(unix)]
    return same_user(stream);
    #[cfg(windows)]
    stream.verify_client()
}

#[cfg(unix)]
fn same_user(stream: &LocalStream) -> Result<(), PeerRefused> {
    let peer = stream.peer_cred().map_err(|_| PeerRefused::Unknown)?;
    of_this_account(peer.uid())
}

#[cfg(unix)]
fn of_this_account(uid: u32) -> Result<(), PeerRefused> {
    // SAFETY: `geteuid` reads this process's effective user id and cannot
    // fail.
    if uid == unsafe { libc::geteuid() } {
        Ok(())
    } else {
        Err(PeerRefused::OtherAccount)
    }
}

/// Reads the first line into `line`, `limit` bytes at most, and leaves what
/// follows on the stream. A first request can carry a secret, so this keeps no
/// copy of it; on Windows tokio's own read buffer may. A line that ends early
/// was cut at the limit, or its client left.
pub use platform::first_line;
/// Whether the other end is open and has sent nothing that is still unread on
/// `stream`, without waiting. On Windows a byte that is only just arriving
/// may be missed.
pub use platform::nothing_waits;
/// Whether the other end closed `stream`. One that only finished sending is
/// still there.
pub use platform::other_end_left;

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_this_accounts_other_end_is_taken() {
        // SAFETY: `geteuid` cannot fail.
        let us = unsafe { libc::geteuid() };
        assert_eq!(of_this_account(us), Ok(()));
        assert_eq!(
            of_this_account(us.wrapping_add(1)),
            Err(PeerRefused::OtherAccount)
        );
    }

    #[cfg(unix)]
    async fn ends() -> (LocalStream, UncheckedStream) {
        let (client, server) = LocalStream::pair().unwrap();
        (client, server.into())
    }

    #[cfg(windows)]
    async fn ends() -> (LocalStream, UncheckedStream) {
        let mut name = [0_u8; 16];
        getrandom::fill(&mut name).unwrap();
        let address = format!(r"\\.\pipe\dure-test-{:x}", u128::from_ne_bytes(name));
        let listener = LocalListener::bind(&address).unwrap();
        let client = LocalStream::connect(&address).await.unwrap();
        (client, listener.accept().await.unwrap())
    }

    #[tokio::test]
    async fn the_first_line_leaves_the_following_request_on_the_stream() {
        let (mut client, server) = ends().await;
        // The first line alone can exceed the socket's send buffer on macOS.
        let send = async {
            let line = "x".repeat(8192);
            client
                .write_all(format!("{line}\nnext\n").as_bytes())
                .await
                .unwrap();
            client
        };
        let receive = async {
            let mut stream = server.check().await.unwrap();
            let mut first = Vec::with_capacity(10_000);
            first_line(&mut stream, &mut first, 10_000).await.unwrap();
            (stream, first.len())
        };
        let (client, (stream, first)) = tokio::join!(send, receive);
        assert_eq!(first, 8193);
        let mut next = String::new();
        BufReader::new(stream).read_line(&mut next).await.unwrap();
        assert_eq!(next, "next\n");
        drop(client);
    }

    #[tokio::test]
    async fn the_first_line_is_cut_at_its_limit() {
        let (mut client, server) = ends().await;
        client.write_all(b"longer than that\n").await.unwrap();
        let mut stream = server.check().await.unwrap();
        let mut first = Vec::new();
        first_line(&mut stream, &mut first, 6).await.unwrap();
        assert_eq!(first, b"longer");
    }
}
