//! The client end of a Dure hub: reach it, know it is that hub, greet it.
//!
//! The hub needs no open port for this, and no certificate authority stands
//! behind it. A client reaches it in this order:
//!
//! 1. [`dial_relay`]: the relay joins this socket to one the hub opened. It
//!    carries bytes and can read none of what follows.
//! 2. [`attach_tls`]: TLS end to end with the hub, trusting exactly one
//!    certificate, the one whose fingerprint the [`HubPin`] holds.
//! 3. [`handshake`]: the hello with the caller's credential and the request,
//!    inside that TLS session, and the hub's acknowledgement. Then
//!    [`read_answer`] for what the hub answers, which may be a refusal.
//!
//! [`connect`] is the first two. One deadline covers all three
//! ([`TimedSocket`]): whatever the relay sends, and however slowly, a caller
//! knows within [`OPEN_BUDGET`] whether it has a connection. Looking up the
//! relay's name comes before that, and has only the system's own limit.
//!
//! [`team`] builds the calls of a team organization on these steps.
//!
//! What the credential is, what the request means and what the hub answers
//! after the acknowledgement belong to the caller and to `dure-hub-protocol`.
//!
//! `mobile/src-tauri/src/hub_client.rs` is the phone's own client, which this
//! crate was written from. The phone moves onto this crate in a change that is
//! checked on real devices; [`HubClientError::code`] says what has to change
//! there first.

mod backoff;
mod dial;
mod error;
mod hello;
pub mod invite_link;
pub mod team;
mod timed;
mod tls;

pub use backoff::Backoff;
pub use dial::dial_relay;
pub use error::HubClientError;
pub use hello::{handshake, read_answer};
pub use timed::{OPEN_BUDGET, TimedSocket};
pub use tls::{HubPin, HubStream, TimedStream, attach_tls};

/// Where one hub is reached, and the certificate that proves it is that hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubAddress {
    /// The relay both ends dial, as `host:port`.
    pub relay_endpoint: String,
    /// The name the hub registered with that relay.
    pub server_id: String,
    pub pin: HubPin,
}

/// A TLS session with the hub at `address`, before any credential is sent.
///
/// # Errors
/// When the relay or the hub can't be reached, or what answered is not the
/// pinned hub.
pub fn connect(address: &HubAddress) -> Result<TimedStream, HubClientError> {
    attach_tls(
        dial_relay(&address.relay_endpoint, &address.server_id, OPEN_BUDGET)?,
        &address.pin,
    )
}
