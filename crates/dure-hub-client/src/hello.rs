//! The first exchange inside the TLS session.

use crate::{HubClientError, HubStream};
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::{self, HelloError, HubHelloAck, HubRequest};
use std::io::{self, Read, Write};

/// Greet the hub with `credential`, ask for `request`, and read who the hub
/// takes this caller for. What the request is answered with follows on
/// `stream`.
///
/// It takes the TLS session [`crate::attach_tls`] gives, not any stream, so
/// leaving that step out and sending the credential to the relay in the clear
/// does not compile.
///
/// # Errors
/// [`HubClientError::Refused`] when the hub closed instead of answering.
pub fn handshake<S: Read + Write>(
    stream: &mut HubStream<S>,
    credential: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    greet(stream, credential, request)
}

fn greet(
    stream: &mut (impl Read + Write),
    credential: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    let greeting = hello::encode_hello_for(credential, request)?;
    stream
        .write_all(&greeting)
        .and_then(|()| stream.flush())
        .map_err(|error| HubClientError::Unreachable(error.to_string()))?;
    hello::read_ack(&mut EndsOnDrop(stream)).map_err(|error| match error {
        HelloError::Frame(FrameError::Closed) => HubClientError::Refused,
        HelloError::Frame(error) => error.into(),
        HelloError::UnsupportedVersion { .. } => HubClientError::Protocol(error.to_string()),
    })
}

/// Reads a TLS session the other side dropped as one that ended.
///
/// A hub refuses by dropping the connection, without TLS's closing alert, and
/// rustls reports that as `UnexpectedEof`. The alert guards an answer whose end
/// is the end of the stream. A frame says its own length, so one cut short is
/// still found.
struct EndsOnDrop<'a, S>(&'a mut S);

impl<S: Read> Read for EndsOnDrop<'_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            outcome => outcome,
        }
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
        received: Vec<u8>,
    }

    impl ScriptedHub {
        fn answering(answers: Vec<u8>, end: Option<io::ErrorKind>) -> Self {
            Self {
                answers: answers.into(),
                end,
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
    }

    #[test]
    fn a_hub_that_closes_instead_of_answering_refused() {
        for end in [None, Some(io::ErrorKind::UnexpectedEof)] {
            let mut hub = ScriptedHub::answering(Vec::new(), end);
            assert_eq!(ask(&mut hub), Err(HubClientError::Refused), "{end:?}");
        }
    }

    /// A wait that ran out and an answer cut short say something about the
    /// network, and nothing about whether this caller is accepted.
    #[test]
    fn an_answer_that_stops_midway_or_never_comes_is_no_refusal() {
        let cut = ack()[..9].to_vec();
        for (answers, end) in [
            (cut, Some(io::ErrorKind::UnexpectedEof)),
            (Vec::new(), Some(io::ErrorKind::TimedOut)),
            (Vec::new(), Some(io::ErrorKind::ConnectionReset)),
        ] {
            let outcome = ask(&mut ScriptedHub::answering(answers, end));
            assert!(
                matches!(outcome, Err(HubClientError::Unreachable(_))),
                "{end:?}: {outcome:?}"
            );
        }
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
