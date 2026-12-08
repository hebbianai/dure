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
        stream.sock.allow(host.clocks.call.min(TEAM_CALL_DEADLINE));
        let mut session = Self {
            stream,
            open: Vec::new(),
        };
        session.open = session.read("open", MAX_TEAM_REQUEST_BYTES)?;
        Ok(session)
    }

    /// The next frame, which has to be the one named `expected`. A refusal may
    /// come in place of any of them, so no `limit` is below a refusal's.
    fn read(&mut self, expected: &str, limit: usize) -> Result<Vec<u8>, HubClientError> {
        let answer = next_answer(&mut self.stream, limit)?;
        match frame_name(&answer) {
            Some(name) if name == expected => Ok(answer),
            name => Err(HubClientError::Protocol(format!(
                "the host sent {name:?} where {expected:?} belongs"
            ))),
        }
    }

    fn write(&mut self, frames: &[(&[u8], usize)]) -> Result<(), HubClientError> {
        write_frames(&mut self.stream, frames)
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
    // A host may refuse and close before it has read everything. Its refusal has
    // arrived by then, and the read that follows every write finds it, or finds
    // the connection lost.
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
        self.0.read("answer", MAX_TEAM_PAGE_BYTES)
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
        self.0.read("reply", MAX_TEAM_REQUEST_BYTES)
    }
}

/// The first half of a join. An error up to here spent nothing.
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
        let challenge = self.0.read("challenge", MAX_TEAM_REQUEST_BYTES)?;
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
        self.0.read("joined", MAX_TEAM_REQUEST_BYTES)
    }
}

/// What a watch was told. Each holds its frame as the host wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchFrame {
    /// Something this watcher may read changed.
    Watched(Vec<u8>),
    /// Nothing did. It carries a newer cursor.
    Quiet(Vec<u8>),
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
            stream.sock.allow(self.clocks.call.min(TEAM_CALL_DEADLINE));
            if self.pinged.elapsed() >= self.clocks.ping.min(TEAM_PING_INTERVAL) {
                write_frames(stream, &[(PING, MAX_TEAM_SMALL_BYTES)])?;
                self.pinged = Instant::now();
            }
            let frame = next_answer(stream, MAX_TEAM_PAGE_BYTES)?;
            match frame_name(&frame).as_deref() {
                Some("watched") => return Ok(WatchFrame::Watched(frame)),
                Some("quiet") => return Ok(WatchFrame::Quiet(frame)),
                // A later host's frame, which this client has no use for.
                Some(_) => {}
                None => return Err(HubClientError::Protocol("a frame without a name".into())),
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

    /// A host that closed after it wrote: what it wrote can be read, and nothing
    /// can be written to it.
    struct Closed<'a>(&'a [u8]);

    impl io::Read for Closed<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl io::Write for Closed<'_> {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_frame_that_cannot_be_written_does_not_hide_the_refusal_that_came_first() {
        let refusal = br#"{"frame":"refused"}"#;
        let framed = frame::encode_bytes(refusal, MAX_TEAM_REQUEST_BYTES).expect("encodes");
        let mut host = Closed(&framed);

        write_frames(&mut host, &[(PING, MAX_TEAM_SMALL_BYTES)]).expect("left to the read");

        let answer = next_answer(&mut host, MAX_TEAM_REQUEST_BYTES);
        assert_eq!(answer, Err(HubClientError::Refused(refusal.to_vec())));
    }
}
