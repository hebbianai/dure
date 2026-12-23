//! The socket: TCP to the relay, and the relay's introduction to the hub.

use crate::HubClientError;
use crate::timed::{TimedSocket, time_left, unreachable};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayHello, RelayRole,
};
use dure_hub_protocol::{frame, offer};
use std::io::{self, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::{Duration, Instant};

/// How long opening the TCP connection to the relay may take, over all of the
/// addresses its name has. Part of the budget for opening the connection, and
/// shorter, so that a relay nobody reaches is known sooner.
const CONNECT_BUDGET: Duration = Duration::from_secs(10);

/// A socket the relay joined to the hub registered as `server_id`.
///
/// The relay's answer is the last thing read in the clear. Every byte after it
/// is the hub's, and the next layer is [`crate::attach_tls`].
///
/// `budget` starts now and covers this, TLS and the hello
/// ([`crate::OPEN_BUDGET`]). Looking up the relay's name counts as well, but
/// can't be cut short: the system's resolver takes no deadline.
///
/// # Errors
/// [`HubClientError::Relay`] with the relay's own reason when it answered and
/// could not join the two, [`HubClientError::Unreachable`] when it did not
/// answer, [`HubClientError::Protocol`] when its answer is none this build
/// reads.
pub fn dial_relay(
    relay_endpoint: &str,
    server_id: &str,
    budget: Duration,
) -> Result<TimedSocket, HubClientError> {
    let mut stream = dial(relay_endpoint, budget)?;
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

/// A TCP connection to `endpoint` that has `budget` to be opened in.
fn dial(endpoint: &str, budget: Duration) -> Result<TimedSocket, HubClientError> {
    // The rule the pairing offer is read with, so an endpoint that was accepted
    // is one that can be dialled.
    let (host, port) = offer::split_endpoint(endpoint)
        .ok_or_else(|| HubClientError::Unreachable(format!("not an endpoint: {endpoint}")))?;
    let deadline = Instant::now() + budget;
    let addresses = (offer::bare_host(host), port)
        .to_socket_addrs()
        .map_err(unreachable)?;
    // One deadline for all addresses. One each would make a name with both an
    // IPv6 and an IPv4 address wait twice as long.
    let connected_by = deadline.min(Instant::now() + CONNECT_BUDGET);
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the name has no address");
    for address in addresses {
        match connect_before(connected_by, |remaining| {
            TcpStream::connect_timeout(&address, remaining)
        }) {
            Ok(stream) => return Ok(TimedSocket::new(stream, deadline)),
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
        match connect(time_left(deadline)?) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            outcome => return outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OPEN_BUDGET;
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
        let error = dial_relay(&endpoint, "server-1", OPEN_BUDGET).expect_err("rejected");
        relay.join().expect("the relay answered");
        assert!(matches!(error, HubClientError::Protocol(_)), "{error:?}");
    }

    #[test]
    fn an_endpoint_without_a_port_is_named_rather_than_dialled() {
        let error = dial("192.168.0.12", OPEN_BUDGET).expect_err("no port");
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
        dial(&endpoint, OPEN_BUDGET).expect("dialled");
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
