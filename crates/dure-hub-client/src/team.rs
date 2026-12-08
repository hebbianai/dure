//! The team calls: one query, one command, one join, and the watch.
//!
//! Each opens a connection of its own to the organization's host, proves the
//! caller with a token signed over that TLS session, and moves the frames of the
//! team contract as bytes. What is in them, and what a refusal means, belongs to
//! the contract and the caller. This module knows their order, their names and
//! their bounds (contract section 9).
//!
//! Nothing here tries again. What may be repeated depends on the call, and
//! [`crate::Backoff`] says how long to wait:
//! - a query may be asked again;
//! - a command only with the same client id and the same bytes;
//! - a join never, once [`JoinCall::commit`] was called;
//! - a watch from its last cursor.

use crate::hello::{frame_name, greet, next_answer};
use crate::{HubAddress, HubClientError, TimedStream, connect};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::team::{
    HELLO_EXPORTER_LABEL, MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES,
    SessionValue, TEAM_CALL_DEADLINE, TEAM_PING_INTERVAL,
};
use std::io;
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

/// One organization at its host.
#[derive(Clone, Debug)]
pub struct TeamHost {
    pub address: HubAddress,
    pub organization_id: String,
    pub clocks: TeamClocks,
}

/// How long the client's side allows. The contract's values are the most that
/// is ever used: a larger one counts as the contract's.
#[derive(Clone, Copy, Debug)]
pub struct TeamClocks {
    /// A whole call from the acknowledgement, and one frame of a watch.
    pub call: Duration,
    /// Between two pings on a watch.
    pub ping: Duration,
}

impl TeamClocks {
    fn call(&self) -> Duration {
        self.call.min(TEAM_CALL_DEADLINE)
    }

    fn ping(&self) -> Duration {
        self.ping.min(TEAM_PING_INTERVAL)
    }
}

impl Default for TeamClocks {
    fn default() -> Self {
        Self {
            call: TEAM_CALL_DEADLINE,
            ping: TEAM_PING_INTERVAL,
        }
    }
}

/// A connection the host opened for one call.
struct Session {
    stream: TimedStream,
    /// The host's `open` frame.
    open: Vec<u8>,
}

impl Session {
    /// Connect, greet with the token `sign` makes for this session, and read the
    /// host's `open` frame.
    ///
    /// Signing is the last thing before the hello is written, and counts against
    /// the time to open: the host waits no longer than that for a hello.
    fn open(
        host: &TeamHost,
        request: HubRequest,
        sign: impl FnOnce(&SessionValue) -> Result<String, String>,
    ) -> Result<Self, HubClientError> {
        let mut stream = connect(&host.address)?;
        let value = stream
            .conn
            .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
            .map_err(|error| HubClientError::Protocol(error.to_string()))?;
        let token = sign(&value).map_err(HubClientError::NotSigned)?;
        greet(&mut stream, &token, request)?;
        stream.sock.allow(host.clocks.call());
        let mut session = Self {
            stream,
            open: Vec::new(),
        };
        session.open = session.read("open")?;
        Ok(session)
    }

    /// The next frame, which has to be the one named `expected`.
    fn read(&mut self, expected: &str) -> Result<Vec<u8>, HubClientError> {
        let (name, answer) = receive(&mut self.stream, bound_of(expected))?;
        if name == expected {
            Ok(answer)
        } else {
            // Without what it sent: that can be a page, and this is for a log.
            Err(HubClientError::Protocol(format!(
                "the host sent something else where its {expected:?} frame belongs"
            )))
        }
    }

    fn write(&mut self, frames: &[(&[u8], usize)]) -> Result<(), HubClientError> {
        write_frames(&mut self.stream, frames)
    }
}

/// The most a host may write in a frame of this name (9.5). One this client does
/// not know comes only on a watch, whose frames are pages.
fn bound_of(name: &str) -> usize {
    match name {
        "open" | "joined" | "quiet" => MAX_TEAM_SMALL_BYTES,
        "refused" | "reply" | "challenge" => MAX_TEAM_REQUEST_BYTES,
        _ => MAX_TEAM_PAGE_BYTES,
    }
}

/// The next frame and its name, or the refusal it is.
///
/// A refusal may come in place of any frame, so the larger bound of the two is
/// read with. The frame that came then has to keep its own.
fn receive(stream: &mut TimedStream, limit: usize) -> Result<(String, Vec<u8>), HubClientError> {
    let (frame, refused) = match next_answer(stream, limit.max(MAX_TEAM_REQUEST_BYTES)) {
        Ok(frame) => (frame, false),
        Err(HubClientError::Refused(frame)) => (frame, true),
        Err(error) => return Err(error),
    };
    let Some(name) = frame_name(&frame) else {
        return Err(HubClientError::Protocol(
            "the host sent a frame without a name".into(),
        ));
    };
    if frame.len() > bound_of(&name) {
        return Err(HubClientError::Protocol(
            "the host sent a frame over its bound".into(),
        ));
    }
    if refused {
        Err(HubClientError::Refused(frame))
    } else {
        Ok((name, frame))
    }
}

/// Write each frame with its bound. Nothing is written when one is over it.
fn write_frames(
    stream: &mut impl io::Write,
    frames: &[(&[u8], usize)],
) -> Result<(), HubClientError> {
    let mut framed = Vec::new();
    for (body, limit) in frames {
        framed.extend(frame::encode_bytes(body, *limit)?);
    }
    // A host may refuse and close before it has read everything. The read that
    // follows every write finds that refusal, or finds the connection lost.
    let _ = stream.write_all(&framed).and_then(|()| stream.flush());
    Ok(())
}

/// One question.
pub struct QueryCall(Session);

impl QueryCall {
    /// # Errors
    /// As for every call: [`HubClientError::Refused`] when the host said no,
    /// [`HubClientError::Silent`] when it closed on this caller without a word,
    /// [`HubClientError::NotSigned`] when `sign` gave no token.
    pub fn open(
        host: &TeamHost,
        sign: impl FnOnce(&SessionValue) -> Result<String, String>,
    ) -> Result<Self, HubClientError> {
        let organization_id = host.organization_id.clone();
        Session::open(host, HubRequest::TeamQueryV1 { organization_id }, sign).map(Self)
    }

    /// The host's `open` frame.
    #[must_use]
    pub fn opened(&self) -> &[u8] {
        &self.0.open
    }

    /// Write the `query` frame and read the `answer` frame.
    ///
    /// # Errors
    /// [`HubClientError::Refused`] when the host refused the question.
    pub fn ask(mut self, query: &[u8]) -> Result<Vec<u8>, HubClientError> {
        self.0.write(&[(query, MAX_TEAM_REQUEST_BYTES)])?;
        self.0.read("answer")
    }
}

/// One change. Whatever asks the person for their presence comes before it: the
/// call has a minute, and a prompt may wait longer.
pub struct CommandCall(Session);

impl CommandCall {
    /// # Errors
    /// As [`QueryCall::open`].
    pub fn open(
        host: &TeamHost,
        client_id: &str,
        sign: impl FnOnce(&SessionValue) -> Result<String, String>,
    ) -> Result<Self, HubClientError> {
        let request = HubRequest::TeamCommandV1 {
            organization_id: host.organization_id.clone(),
            client_id: client_id.to_string(),
        };
        Session::open(host, request, sign).map(Self)
    }

    /// The host's `open` frame.
    #[must_use]
    pub fn opened(&self) -> &[u8] {
        &self.0.open
    }

    /// Write the `command` frame and its `attestation`, and read the `reply`.
    ///
    /// # Errors
    /// [`HubClientError::Refused`] when the host refused the change. After any
    /// other error it may have happened: send it again only as it was.
    pub fn send(mut self, command: &[u8], attestation: &[u8]) -> Result<Vec<u8>, HubClientError> {
        self.0.write(&[
            (command, MAX_TEAM_REQUEST_BYTES),
            (attestation, MAX_TEAM_SMALL_BYTES),
        ])?;
        self.0.read("reply")
    }
}

/// The first half of a join.
///
/// When [`Self::open`] fails, frame 1 was not written and the link may be used
/// again. Each such try may still use one of the ten hellos the host gives an
/// invite, also when its answer was lost on the way. So the caller has to cap how
/// often it tries one link.
pub struct JoinCall(Session);

impl JoinCall {
    /// `sign` signs with the invite's key.
    ///
    /// # Errors
    /// As [`QueryCall::open`].
    pub fn open(
        host: &TeamHost,
        sign: impl FnOnce(&SessionValue) -> Result<String, String>,
    ) -> Result<Self, HubClientError> {
        let organization_id = host.organization_id.clone();
        Session::open(host, HubRequest::TeamJoinV1 { organization_id }, sign).map(Self)
    }

    /// Write the `commit` frame and read the host's `challenge`.
    ///
    /// This spends the invite. Record the link as spent before calling it, and
    /// never join with that link again, whatever comes back.
    ///
    /// # Errors
    /// [`HubClientError::Refused`] when the host refused the join.
    pub fn commit(mut self, commit: &[u8]) -> Result<(Vec<u8>, JoinRequest), HubClientError> {
        self.0.write(&[(commit, MAX_TEAM_SMALL_BYTES)])?;
        let challenge = self.0.read("challenge")?;
        Ok((challenge, JoinRequest(self.0)))
    }
}

/// The second half of a join, once the host has named this device.
pub struct JoinRequest(Session);

impl JoinRequest {
    /// Write the `request` frame and read the host's `joined`.
    ///
    /// # Errors
    /// [`HubClientError::Refused`] when the host refused the join. After any
    /// other error the host may hold it: ask as the device the challenge named.
    pub fn request(mut self, request: &[u8]) -> Result<Vec<u8>, HubClientError> {
        self.0.write(&[(request, MAX_TEAM_REQUEST_BYTES)])?;
        self.0.read("joined")
    }
}

/// What a watch was told. Each holds its frame as the host wrote it.
#[derive(Clone, PartialEq, Eq)]
pub enum WatchFrame {
    /// Something this watcher may read changed.
    Watched(Vec<u8>),
    /// Nothing did. It carries a newer cursor.
    Quiet(Vec<u8>),
}

/// Without the frame. It holds people's messages and the watch's cursor, and a
/// `{:?}` ends up in a log.
impl std::fmt::Debug for WatchFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, frame) = match self {
            Self::Watched(frame) => ("Watched", frame),
            Self::Quiet(frame) => ("Quiet", frame),
        };
        write!(formatter, "{name}({} bytes)", frame.len())
    }
}

/// The open stream of one organization's events.
pub struct Watch {
    session: Session,
    clocks: TeamClocks,
    pinged: Instant,
}

impl Watch {
    /// Open the stream and write the `watch` frame, which holds the cursor to go
    /// on from.
    ///
    /// # Errors
    /// As [`QueryCall::open`].
    pub fn open(
        host: &TeamHost,
        watch: &[u8],
        sign: impl FnOnce(&SessionValue) -> Result<String, String>,
    ) -> Result<Self, HubClientError> {
        let organization_id = host.organization_id.clone();
        let mut session = Session::open(host, HubRequest::TeamWatchV1 { organization_id }, sign)?;
        session.write(&[(watch, MAX_TEAM_SMALL_BYTES)])?;
        Ok(Self {
            session,
            clocks: host.clocks,
            pinged: Instant::now(),
        })
    }

    /// The host's `open` frame.
    #[must_use]
    pub fn opened(&self) -> &[u8] {
        &self.session.open
    }

    /// Wait for the next frame. Call it again at once: the host speaks every
    /// few seconds, and this is also what writes the ping it waits for.
    ///
    /// # Errors
    /// [`HubClientError::Refused`] when the host ended the watch.
    /// [`HubClientError::ConnectionLost`] and [`HubClientError::Unreachable`]
    /// say nothing about this device's standing: watch again from the last
    /// cursor.
    pub fn next_frame(&mut self) -> Result<WatchFrame, HubClientError> {
        let stream = &mut self.session.stream;
        loop {
            stream.sock.allow(self.clocks.call());
            if self.pinged.elapsed() >= self.clocks.ping() {
                write_frames(stream, &[(PING, MAX_TEAM_SMALL_BYTES)])?;
                self.pinged = Instant::now();
            }
            let (name, frame) = receive(stream, MAX_TEAM_PAGE_BYTES)?;
            match name.as_str() {
                "watched" => return Ok(WatchFrame::Watched(frame)),
                "quiet" => return Ok(WatchFrame::Quiet(frame)),
                // A later host's frame, which this client has no use for.
                _ => {}
            }
        }
    }

    /// A handle that ends this watch from another thread.
    ///
    /// # Errors
    /// When the system gives no second handle to the socket.
    pub fn closer(&self) -> io::Result<WatchCloser> {
        self.session.stream.sock.second_handle().map(WatchCloser)
    }
}

/// A [`WatchCloser`] is a second handle to the socket, and would keep the host
/// serving a watch that nobody reads.
impl Drop for Watch {
    fn drop(&mut self) {
        self.session.stream.sock.close();
    }
}

const PING: &[u8] = br#"{"frame":"ping"}"#;

/// Ends a [`Watch`] that another thread waits in.
pub struct WatchCloser(TcpStream);

impl WatchCloser {
    /// The waiting [`Watch::next_frame`] returns [`HubClientError::ConnectionLost`].
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_frame_is_printed_without_what_is_in_it() {
        let frame = br#"{"frame":"quiet","cursor":"c-secret"}"#.to_vec();
        assert_eq!(format!("{:?}", WatchFrame::Quiet(frame)), "Quiet(37 bytes)");
    }

    #[test]
    fn a_caller_can_shorten_the_contracts_clocks_and_not_lengthen_them() {
        let longer = TeamClocks {
            call: TEAM_CALL_DEADLINE * 2,
            ping: TEAM_PING_INTERVAL * 2,
        };
        assert_eq!(longer.call(), TEAM_CALL_DEADLINE);
        assert_eq!(longer.ping(), TEAM_PING_INTERVAL);
        let shorter = TeamClocks {
            call: Duration::from_secs(3),
            ping: Duration::from_secs(2),
        };
        assert_eq!(shorter.call(), Duration::from_secs(3));
        assert_eq!(shorter.ping(), Duration::from_secs(2));
    }
}
