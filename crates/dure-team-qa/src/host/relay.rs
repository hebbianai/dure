//! The host's half of the relay: register a server id, take each connection
//! the relay announces, or decline it.
//!
//! The steps are `crates/dure-app/phone-hub/src/relay_dial.rs`'s, which this
//! does not link: that crate is the hub of a machine's agents, and a script
//! that stands in for a host needs only these few frames.

use super::identity::HostIdentity;
use dure_hub_protocol::frame;
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayProof, RelayRole, decode_nonce, encode_bytes, registration_transcript,
};
use std::io::{self, Write as _};
use std::net::TcpStream;

/// Register `identity` as `server_id`. The control connection that comes
/// back carries the relay's events; closing it leaves the relay.
///
/// # Errors
/// When the relay can't be reached or does not take the registration.
pub fn register(
    relay_endpoint: &str,
    server_id: &str,
    identity: &HostIdentity,
) -> io::Result<TcpStream> {
    let mut control = greet(relay_endpoint, RelayRole::HubControl, server_id, None)?;
    let challenge: RelayChallenge = read(&mut control)?;
    let nonce = decode_nonce(&challenge.nonce).map_err(io::Error::other)?;
    let proof = RelayProof {
        certificate_der: encode_bytes(identity.certificate()),
        signature: encode_bytes(&identity.sign(&registration_transcript(server_id, &nonce))),
    };
    write(&mut control, &proof)?;
    match read(&mut control)? {
        RelayControlEvent::Registered => Ok(control),
        other => Err(io::Error::other(format!(
            "the relay did not register {server_id}: {other:?}"
        ))),
    }
}

/// The next connection the relay announces on `control`, by its id. `None`
/// once the control connection has ended.
pub fn next_incoming(control: &mut TcpStream) -> Option<String> {
    loop {
        match frame::read(control, MAX_RELAY_FRAME_BYTES) {
            Ok(RelayControlEvent::Incoming { connection_id }) => return Some(connection_id),
            Ok(_) => {}
            Err(frame::FrameError::TimedOut) => {}
            Err(_) => return None,
        }
    }
}

/// Take the announced connection: the socket that comes back carries the
/// client's bytes.
///
/// # Errors
/// When the relay can't be reached, or the client is gone.
pub fn accept(relay_endpoint: &str, server_id: &str, connection_id: &str) -> io::Result<TcpStream> {
    let mut data = greet(
        relay_endpoint,
        RelayRole::HubData,
        server_id,
        Some(connection_id),
    )?;
    match read(&mut data)? {
        RelayAnswer::Paired => Ok(data),
        RelayAnswer::Unavailable { reason } => Err(io::Error::other(format!(
            "the relay could not pair {connection_id}: {reason:?}"
        ))),
    }
}

/// Decline the announced connection before TLS: the relay answers the
/// waiting client `busy` (contract 9.6).
///
/// # Errors
/// When the relay can't be reached.
pub fn decline(relay_endpoint: &str, server_id: &str, connection_id: &str) -> io::Result<()> {
    greet(
        relay_endpoint,
        RelayRole::HubDecline,
        server_id,
        Some(connection_id),
    )
    .map(drop)
}

fn greet(
    relay_endpoint: &str,
    role: RelayRole,
    server_id: &str,
    connection_id: Option<&str>,
) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(relay_endpoint)?;
    write(
        &mut stream,
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role,
            server_id: server_id.to_string(),
            connection_id: connection_id.map(str::to_string),
        },
    )?;
    Ok(stream)
}

fn write(stream: &mut TcpStream, document: &impl serde::Serialize) -> io::Result<()> {
    let framed = frame::encode(document, MAX_RELAY_FRAME_BYTES).map_err(io::Error::other)?;
    stream.write_all(&framed)
}

fn read<T: serde::de::DeserializeOwned>(stream: &mut TcpStream) -> io::Result<T> {
    frame::read(stream, MAX_RELAY_FRAME_BYTES).map_err(io::Error::other)
}
