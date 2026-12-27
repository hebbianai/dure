//! The local connection between a backend and its clients on one computer: a
//! Unix socket, and on Windows a named pipe that only this account and the
//! system may open.

#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use tokio::net::{UnixListener as LocalListener, UnixStream as LocalStream};
#[cfg(windows)]
pub use windows::{LocalListener, LocalStream};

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

/// The client a listener accepted belongs to this account. Asked once its
/// first request was read, and before that is acted on: Windows promises an
/// answer only then.
///
/// # Errors
/// As [`serves_this_account`].
pub fn comes_from_this_account(stream: &LocalStream) -> Result<(), PeerRefused> {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
}
