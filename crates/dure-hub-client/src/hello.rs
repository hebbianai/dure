//! What is said inside the TLS session: the hello, and reading the answer.

use crate::timed::unreachable;
use crate::{HubClientError, HubStream, TimedStream};
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::hello::{self, HelloError, HubHelloAck, HubRequest};
use rustls::StreamOwned;
use serde::Deserialize;
use std::io::{self, Read, Write};

/// Greet the hub with `credential`, ask for `request`, and read who the hub
/// takes this caller for. The session comes back without the deadline it was
/// opened under, and what the request is answered with follows on it.
///
/// It takes the TLS session [`crate::attach_tls`] gives, not any stream, so
/// leaving that step out and sending the credential to the relay in the clear
/// does not compile.
///
/// # Errors
/// [`HubClientError::Silent`] when the hub closed on this caller,
/// [`HubClientError::ConnectionLost`] when the connection ended any other way.
pub fn handshake(
    mut stream: TimedStream,
    credential: &str,
    request: HubRequest,
) -> Result<(HubHelloAck, HubStream), HubClientError> {
    let ack = greet(&mut stream, credential, request)?;
    let StreamOwned { conn, sock } = stream;
    Ok((ack, StreamOwned::new(conn, sock.opened())))
}

/// Like [`handshake`], using the phone app's greeting
/// (`hello::encode_phone_hello_for`), which opts into removal notices and
/// declares that the phone reports its held Hosts.
///
/// # Errors
/// [`HubClientError::Silent`] when the hub closed on this caller,
/// [`HubClientError::ConnectionLost`] when the connection ended any other way.
pub fn handshake_phone(
    mut stream: TimedStream,
    token: &str,
    request: HubRequest,
) -> Result<(HubHelloAck, HubStream), HubClientError> {
    let ack = greet_phone(&mut stream, token, request)?;
    let StreamOwned { conn, sock } = stream;
    Ok((ack, StreamOwned::new(conn, sock.opened())))
}

/// Send the phone app's greeting on a pinned TLS session and read the hub's
/// acknowledgement, keeping the opening deadline active on `stream`.
///
/// Takes [`TimedStream`] rather than a plain stream so a credential cannot be
/// sent before certificate pinning completes.
///
/// # Errors
/// [`HubClientError::Silent`] when the hub closed cleanly before any
/// acknowledgement, [`HubClientError::ConnectionLost`] when the connection
/// ended any other way.
pub fn greet_phone(
    stream: &mut TimedStream,
    token: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    greet_phone_on(stream, token, request)
}

pub(crate) fn greet_phone_on(
    stream: &mut (impl Read + Write),
    token: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    send_greeting(stream, hello::encode_phone_hello_for(token, request)?)
}

pub(crate) fn greet(
    stream: &mut (impl Read + Write),
    credential: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    send_greeting(stream, hello::encode_hello_for(credential, request)?)
}

fn send_greeting(
    stream: &mut (impl Read + Write),
    greeting: Vec<u8>,
) -> Result<HubHelloAck, HubClientError> {
    stream
        .write_all(&greeting)
        .and_then(|()| stream.flush())
        .map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => unreachable(error),
            _ => HubClientError::ConnectionLost,
        })?;
    hello::read_ack(stream).map_err(|error| match error {
        // Only the hub can end its session in order, and it wrote nothing.
        HelloError::Frame(FrameError::Closed) => HubClientError::Silent,
        HelloError::Frame(error) => after_hello(error),
        HelloError::UnsupportedVersion { .. } => HubClientError::Protocol(error.to_string()),
    })
}

/// The next frame the hub wrote after its acknowledgement, at most `limit`
/// bytes, exactly as it was written.
///
/// It reads the session [`handshake`] gives, not any stream: what a relay
/// writes outside that session must never count as the hub's refusal.
///
/// # Errors
/// [`HubClientError::Refused`] when that frame is the hub's refusal,
/// [`HubClientError::ConnectionLost`] when the connection ended instead.
pub fn read_answer(stream: &mut HubStream, limit: usize) -> Result<Vec<u8>, HubClientError> {
    next_answer(stream, limit)
}

pub(crate) fn next_answer(stream: &mut impl Read, limit: usize) -> Result<Vec<u8>, HubClientError> {
    let answer = frame::read_bytes(stream, limit).map_err(after_hello)?;
    // Why it refuses is the team contract's and is not read here.
    if frame_name(&answer).as_deref() == Some("refused") {
        Err(HubClientError::Refused(answer))
    } else {
        Ok(answer)
    }
}

/// What a frame of the team contract says it is. A frame is an object: serde would
/// also read the name from an array that holds one string.
pub(crate) fn frame_name(frame: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Named {
        frame: String,
    }
    if frame.trim_ascii_start().first() != Some(&b'{') {
        return None;
    }
    serde_json::from_slice::<Named>(frame)
        .ok()
        .map(|named| named.frame)
}

/// Once the hello is out, an ended connection is an answer that got lost.
fn after_hello(error: FrameError) -> HubClientError {
    match error {
        FrameError::Closed | FrameError::Truncated(_) => HubClientError::ConnectionLost,
        error => error.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A hub that answers each read with the next of `answers`, then `end`.
    struct ScriptedHub {
        answers: VecDeque<u8>,
        end: Option<io::ErrorKind>,
        refuses_writes: Option<io::ErrorKind>,
        received: Vec<u8>,
    }

    impl ScriptedHub {
        fn answering(answers: Vec<u8>, end: Option<io::ErrorKind>) -> Self {
            Self {
                answers: answers.into(),
                end,
                refuses_writes: None,
                received: Vec::new(),
            }
        }
    }

    impl Read for ScriptedHub {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.end {
                Some(kind) if self.answers.is_empty() => Err(kind.into()),
                _ => self.answers.read(buffer),
            }
        }
    }

    impl Write for ScriptedHub {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if let Some(kind) = self.refuses_writes {
                return Err(kind.into());
            }
            self.received.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn ask(hub: &mut ScriptedHub) -> Result<HubHelloAck, HubClientError> {
        greet(hub, "credential-1", HubRequest::LaunchOffer)
    }

    fn ack() -> Vec<u8> {
        hello::encode_ack("device-1", "My laptop").expect("encodes")
    }

    #[test]
    fn the_hub_reads_the_credential_and_the_request_that_were_sent() {
        let mut hub = ScriptedHub::answering(ack(), None);
        assert_eq!(ask(&mut hub).expect("acknowledged").device_id, "device-1");
        let received = hello::read_hello(&mut hub.received.as_slice()).expect("a hello");
        assert_eq!(received.token, "credential-1");
        assert_eq!(received.request, HubRequest::LaunchOffer);
        assert!(!received.removal_notice && !received.tells_held_hosts);
    }

    #[test]
    fn the_phone_greeting_declares_removal_notice_and_held_hosts() {
        let mut hub = ScriptedHub::answering(ack(), None);
        let answered =
            greet_phone_on(&mut hub, "token-1", HubRequest::Catalog).expect("acknowledged");
        assert_eq!(answered.device_id, "device-1");
        let received = hello::read_hello(&mut hub.received.as_slice()).expect("a hello");
        assert_eq!(received.token, "token-1");
        assert_eq!(received.request, HubRequest::Catalog);
        assert!(received.removal_notice && received.tells_held_hosts);
    }

    /// However else it ends, and however much of the answer came.
    #[test]
    fn a_connection_that_ends_after_the_hello_is_lost_unless_the_hub_closed_it() {
        let cut = Some(io::ErrorKind::UnexpectedEof);
        let reset = Some(io::ErrorKind::ConnectionReset);
        let part = ack()[..9].to_vec();
        for (answers, end, error) in [
            (Vec::new(), None, HubClientError::Silent),
            (Vec::new(), cut, HubClientError::ConnectionLost),
            (Vec::new(), reset, HubClientError::ConnectionLost),
            (part.clone(), None, HubClientError::ConnectionLost),
            (part.clone(), cut, HubClientError::ConnectionLost),
            (part, reset, HubClientError::ConnectionLost),
        ] {
            let outcome = ask(&mut ScriptedHub::answering(answers, end));
            assert_eq!(outcome, Err(error), "{end:?}");
        }
    }

    #[test]
    fn a_hub_that_does_not_take_or_answer_the_hello_in_time_is_unreachable() {
        let timed_out = Some(io::ErrorKind::TimedOut);
        let silent = ScriptedHub::answering(Vec::new(), timed_out);
        let mut stuck = ScriptedHub::answering(ack(), None);
        stuck.refuses_writes = timed_out;
        for mut hub in [silent, stuck] {
            let outcome = ask(&mut hub);
            assert!(
                matches!(outcome, Err(HubClientError::Unreachable(_))),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn a_connection_that_ends_while_the_hello_is_written_is_lost() {
        for kind in [io::ErrorKind::BrokenPipe, io::ErrorKind::ConnectionReset] {
            let mut hub = ScriptedHub::answering(ack(), None);
            hub.refuses_writes = Some(kind);
            assert_eq!(ask(&mut hub), Err(HubClientError::ConnectionLost));
        }
    }

    fn answered(body: &[u8]) -> Result<Vec<u8>, HubClientError> {
        let mut framed = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        framed.extend_from_slice(body);
        next_answer(&mut framed.as_slice(), 1024)
    }

    #[test]
    fn only_a_frame_named_refused_is_a_refusal() {
        let refusal = br#"{ "frame": "refused", "document": { "refused": "frozen" } }"#;
        assert_eq!(
            answered(refusal),
            Err(HubClientError::Refused(refusal.to_vec()))
        );
        for other in [
            br#"{"frame":"answer","document":{"refused":"frozen"}}"#.as_slice(),
            br#"{"refused":"frozen"}"#,
            br#""refused""#,
            b"refused",
            br#"["refused"]"#,
            br#" [ "refused", { "refused": "frozen" } ]"#,
            b"7",
        ] {
            assert_eq!(answered(other), Ok(other.to_vec()));
        }
    }

    #[test]
    fn only_an_object_has_a_frames_name() {
        let object = b" \n{ \"uses\": 1, \"frame\": \"open\" }";
        assert_eq!(frame_name(object).as_deref(), Some("open"));
        for other in [br#"["open"]"#.as_slice(), b"7", br#""open""#, b"{}", b""] {
            assert_eq!(frame_name(other), None);
        }
    }

    /// Half of a refusal is a lost connection: nobody said no.
    #[test]
    fn a_refusal_cut_short_is_lost() {
        let body = br#"{"frame":"refused"}"#;
        let mut framed = u32::try_from(body.len() + 1)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        framed.extend_from_slice(body);
        assert_eq!(
            next_answer(&mut framed.as_slice(), 1024),
            Err(HubClientError::ConnectionLost)
        );
    }

    #[test]
    fn an_answer_that_is_no_acknowledgement_is_a_protocol_error() {
        let mut answer = 2_u32.to_be_bytes().to_vec();
        answer.extend_from_slice(b"{}");
        let outcome = ask(&mut ScriptedHub::answering(answer, None));
        assert!(
            matches!(outcome, Err(HubClientError::Protocol(_))),
            "{outcome:?}"
        );
    }
}
