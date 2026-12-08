//! The socket: TCP to the relay, and the relay's introduction to the hub.

use crate::HubClientError;
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayHello, RelayRole,
};
use dure_hub_protocol::{frame, hello, offer};
use std::io::{self, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::{Duration, Instant};

/// How long opening the TCP connection to the relay may take, over all of the
/// addresses its name has.
const CONNECT_BUDGET: Duration = Duration::from_secs(10);

/// How long one read or write may wait once the socket is open. The hub
/// answers inside it, so the value is the protocol's.
const IO_TIMEOUT: Duration = hello::CLIENT_READ_TIMEOUT;

/// A socket the relay joined to the hub registered as `server_id`.
///
/// The relay's answer is the last thing read in the clear. Every byte after it
/// is the hub's, and the next layer is [`crate::attach_tls`].
///
/// # Errors
/// [`HubClientError::Relay`] with the relay's own reason when it answered and
/// could not join the two, [`HubClientError::Unreachable`] when it did not
/// answer, [`HubClientError::Protocol`] when its answer is none this build
/// reads.
pub fn dial_relay(relay_endpoint: &str, server_id: &str) -> Result<TcpStream, HubClientError> {
    let mut stream = dial(relay_endpoint)?;
    let greeting = frame::encode(
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::Client,
            server_id: server_id.to_string(),
            connection_id: None,
        },
        MAX_RELAY_FRAME_BYTES,
    )?;
    stream.write_all(&greeting).map_err(unreachable)?;
    match frame::read(&mut stream, MAX_RELAY_FRAME_BYTES)? {
        RelayAnswer::Paired => Ok(stream),
        RelayAnswer::Unavailable { reason } => Err(HubClientError::Relay(reason)),
    }
}

/// A TCP connection to `endpoint`, with this client's read and write waits.
fn dial(endpoint: &str) -> Result<TcpStream, HubClientError> {
    // The rule the pairing offer is read with, so an endpoint that was accepted
    // is one that can be dialled.
    let (host, port) = offer::split_endpoint(endpoint)
        .ok_or_else(|| HubClientError::Unreachable(format!("not an endpoint: {endpoint}")))?;
    // Outside the budget: the system's resolver takes no deadline.
    let addresses = (offer::bare_host(host), port)
        .to_socket_addrs()
        .map_err(unreachable)?;
    // One deadline for all addresses. One each would make a name with both an
    // IPv6 and an IPv4 address wait twice as long.
    let deadline = Instant::now() + CONNECT_BUDGET;
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the name has no address");
    for address in addresses {
        match connect_before(deadline, |remaining| {
            TcpStream::connect_timeout(&address, remaining)
        }) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(IO_TIMEOUT))
                    .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
                    .map_err(unreachable)?;
                return Ok(stream);
            }
            // The next address may be the one this network reaches.
            Err(error) => last = error,
        }
    }
    Err(unreachable(last))
}

/// Call `connect` with the time left, again when a signal interrupted it.
fn connect_before<T>(
    deadline: Instant,
    mut connect: impl FnMut(Duration) -> io::Result<T>,
) -> io::Result<T> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the connection deadline passed",
            ));
        }
        match connect(remaining) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            outcome => return outcome,
        }
    }
}

fn unreachable(error: io::Error) -> HubClientError {
    HubClientError::Unreachable(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::relay::{RelayControlEvent, RelayRejection};

    /// A relay of another version says so in a frame of its own. Trying again
    /// does not help, so it must not read as a lost network.
    #[test]
    fn a_relay_that_refuses_this_version_is_a_protocol_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let endpoint = listener.local_addr().expect("bound").to_string();
        let relay = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("a client");
            let _: RelayHello = frame::read(&mut stream, MAX_RELAY_FRAME_BYTES).expect("a hello");
            let rejected = RelayControlEvent::Rejected {
                reason: RelayRejection::UnsupportedVersion,
            };
            let framed = frame::encode(&rejected, MAX_RELAY_FRAME_BYTES).expect("encodes");
            stream.write_all(&framed).expect("answered");
        });
        let error = dial_relay(&endpoint, "server-1").expect_err("rejected");
        relay.join().expect("the relay answered");
        assert!(matches!(error, HubClientError::Protocol(_)), "{error:?}");
    }

    #[test]
    fn an_endpoint_without_a_port_is_named_rather_than_dialled() {
        let error = dial("192.168.0.12").expect_err("no port");
        assert_eq!(
            error,
            HubClientError::Unreachable("not an endpoint: 192.168.0.12".to_string())
        );
    }

    /// The brackets are how an IPv6 address is written next to a port, and no
    /// part of the address the system is asked to dial.
    #[test]
    fn a_bracketed_ipv6_endpoint_is_dialled() {
        let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else {
            return; // This machine has no IPv6 loopback.
        };
        let endpoint = listener.local_addr().expect("bound").to_string();
        assert!(endpoint.starts_with("[::1]:"), "{endpoint}");
        let stream = dial(&endpoint).expect("dialled");
        assert_eq!(stream.read_timeout().expect("set"), Some(IO_TIMEOUT));
        assert_eq!(stream.write_timeout().expect("set"), Some(IO_TIMEOUT));
    }

    #[test]
    fn an_interrupted_connect_is_retried_under_the_same_deadline() {
        let mut attempts = 0;
        let connected = connect_before(Instant::now() + Duration::from_secs(60), |_| {
            attempts += 1;
            if attempts == 1 {
                Err(io::Error::from(io::ErrorKind::Interrupted))
            } else {
                Ok("connected")
            }
        });
        assert_eq!(connected.expect("retried"), "connected");
        assert_eq!(attempts, 2);
    }

    #[test]
    fn a_deadline_that_has_passed_connects_nothing() {
        let outcome: io::Result<()> =
            connect_before(Instant::now(), |_| panic!("the deadline had passed"));
        assert_eq!(outcome.expect_err("passed").kind(), io::ErrorKind::TimedOut);
    }
}
