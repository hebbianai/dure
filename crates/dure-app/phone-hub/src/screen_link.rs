//! The link between a hub the backend hosts and the desktop's screen.
//!
//! The screen answers what only it can: source control, launches, accounts,
//! settings, staged files, and what it reaches over SSH. The hub reaches it
//! through one owner-only socket, which the screen dials.
//!
//! - [`wire`]: what the two say to each other.
//! - [`hub`]: the hub's half. It greets screens, keeps what the current one
//!   publishes, and asks it for a stream per question.
//! - [`screen`]: the screen's half, in the desktop app.
//! - [`remote_boxes`] and [`chats`]: what the screen reaches over SSH, both
//!   halves of each.
//! - [`key_asks`]: a phone's answer to a server key that waits on the person,
//!   both halves.
//! - [`folder_questions`]: the same for whether a folder may be trusted.
//!
//! The hub answers a phone within the phone's own wait, whatever the screen
//! does: every question has a deadline, and a screen that leaves answers every
//! waiting question at once.

pub mod chats;
pub mod desktop;
pub mod folder_questions;
pub mod hub;
pub mod key_asks;
pub mod remote_boxes;
pub mod screen;
pub mod server_messages;
pub mod wire;

use crate::permission::PhonePermission;
use crate::roundtrip::RoundTrip;
use dure_hub_protocol::frame::FrameError;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// One kind of round trip as it crosses the link: the question as JSON, the
/// answer in the codec the phone reads it with.
pub trait ScreenKind: RoundTrip + Send {
    /// The largest question of this kind.
    const MAX_REQUEST_BYTES: usize = wire::MAX_REQUEST_BYTES;

    fn encode_answer(&self) -> Result<Vec<u8>, FrameError>;

    /// The answer, or `None` when what came is not one.
    fn read_answer(reader: &mut impl Read) -> Option<Self>;
}

/// A stream whose every read and write ends by one moment.
///
/// A socket's own timeout counts from each call, so a peer that sends a byte
/// now and then would hold its reader for as long as it likes.
pub struct UntilStream {
    stream: UnixStream,
    until: Instant,
}

impl UntilStream {
    #[must_use]
    pub fn new(stream: UnixStream, until: Instant) -> Self {
        Self { stream, until }
    }

    /// What is left of the wait. An error once it is over.
    fn left(&self) -> io::Result<Duration> {
        match self.until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(io::ErrorKind::TimedOut.into()),
            left => Ok(left),
        }
    }

    /// What the screen may do for the phone behind the question on this stream: for as
    /// long as the hub keeps the question open.
    #[must_use]
    pub fn permission(&self) -> PhonePermission {
        let question = self.stream.try_clone();
        PhonePermission::given_while(move || {
            question
                .as_ref()
                .is_ok_and(|question| !closed_by_its_peer(question))
        })
    }

    /// One read that waits no longer than `step`, nor past the deadline.
    fn read_within(&self, buffer: &mut [u8], step: Duration) -> io::Result<usize> {
        unless_gone(self.stream.set_read_timeout(Some(self.left()?.min(step))))?;
        (&self.stream).read(buffer)
    }

    /// The stream without a deadline, for what stays open.
    pub fn into_unbounded(self) -> io::Result<UnixStream> {
        unless_gone(self.stream.set_read_timeout(None))?;
        unless_gone(self.stream.set_write_timeout(None))?;
        Ok(self.stream)
    }
}

/// Whether the other end closed the stream. What it still wrote before that counts as
/// open, and nothing is read off.
fn closed_by_its_peer(stream: &UnixStream) -> bool {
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

/// macOS takes no more options on a socket whose peer closed it, also while
/// what the peer wrote last still waits to be read. Nothing blocks on it then,
/// so it needs no timeout.
fn unless_gone(set: io::Result<()>) -> io::Result<()> {
    match set {
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        set => set,
    }
}

impl Read for UntilStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        unless_gone(self.stream.set_read_timeout(Some(self.left()?)))?;
        self.stream.read(buffer)
    }
}

impl Write for UntilStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        unless_gone(self.stream.set_write_timeout(Some(self.left()?)))?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
#[path = "screen_link/link_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "screen_link/round_trip_tests.rs"]
mod round_trip_tests;
