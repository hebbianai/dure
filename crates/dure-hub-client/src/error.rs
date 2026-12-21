//! Why a hub could not be reached or greeted.

use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::relay::RelayUnavailable;

/// The cases a caller acts on differently. The text is for logs: a screen
/// branches on [`HubClientError::code`] and shows its own words.
#[derive(Debug, PartialEq, Eq)]
pub enum HubClientError {
    /// What was stored as the hub's fingerprint is not one. Found before a
    /// socket is opened.
    UnusablePin,
    /// The relay or the hub did not answer, or the connection ended midway.
    Unreachable(String),
    /// The relay answered, and did not join this connection to the hub.
    Relay(RelayUnavailable),
    /// What answered is not the pinned hub: another certificate, the right
    /// certificate without its key, or no TLS this client accepts.
    NotThisHub(String),
    /// The other side speaks a version this build does not, or broke a frame.
    Protocol(String),
    /// The connection ended after the hello was sent, without an answer.
    ///
    /// Try again. The relay or the network can do this at will, so it says
    /// nothing about this caller, and nothing may be deleted because of it.
    ConnectionLost,
    /// The hub closed the session in order, with TLS's closing alert, before it
    /// wrote anything: it does not serve this caller, and says no more.
    ///
    /// The alert comes from the pinned hub and nobody on the way can make one,
    /// so it is an answer, and what it allows is the greeting's contract's:
    ///
    /// - On a **phone's** greeting it is the hub's removal notice (#1417). A
    ///   phone hub sends it only for a token it removed, and only when the
    ///   greeting asked for `removal_notice` (`end_unaccepted` in
    ///   `crates/dure-app/phone-hub/src/listener.rs`). The phone drops what that
    ///   computer granted it on it (`mobile/src-tauri/src/unpair.rs`).
    /// - Every other unaccepted greeting, an unknown or lost token included,
    ///   ends without the alert and reads as [`Self::ConnectionLost`]. A reset
    ///   computer has a new identity and fails the pin first
    ///   ([`Self::NotThisHub`]). Neither may cost a pairing.
    /// - On a team hello it is the host's silence ([`crate::team`]).
    ///
    /// A refusal frame ([`Self::Refused`]) comes only after the
    /// acknowledgement, never on the greeting.
    Silent,
    /// The caller's signer gave no token for the hello. Nothing was sent.
    NotSigned(String),
    /// The hub answered that it refuses, in a frame of its own inside the
    /// pinned session. Holds that frame as the hub wrote it.
    ///
    /// The only answer a pairing or a membership may be deleted on, and never
    /// on its own: a hub that is busy refuses the same way. The frame says why,
    /// and the contract it belongs to says what that reason allows.
    Refused(Vec<u8>),
}

impl HubClientError {
    /// The stable name a screen branches on. The names are the phone's client's,
    /// with these differences, which the phone has to take up before it uses
    /// this crate:
    ///
    /// - `hub_connection_lost`, `hub_silent` and `hub_not_signed` are new, and
    ///   the phone's lists of codes (whether a queued message was sent, for one)
    ///   do not know them.
    /// - A hub that is asleep or full, the relay's `Timeout` and `Busy`, is
    ///   `hub_unreachable` here and `hub_protocol` there.
    /// - `hub_refused` is an explicit refusal here and nothing else. The phone
    ///   gives it to what is `hub_silent` here, and deletes its pairing on it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnusablePin => "hub_unusable_pin",
            Self::Unreachable(_)
            | Self::Relay(RelayUnavailable::Timeout | RelayUnavailable::Busy) => "hub_unreachable",
            Self::Relay(RelayUnavailable::Offline) => "hub_computer_offline",
            Self::Relay(RelayUnavailable::Unknown) | Self::Protocol(_) => "hub_protocol",
            Self::NotThisHub(_) => "hub_not_this_machine",
            Self::ConnectionLost => "hub_connection_lost",
            Self::Silent => "hub_silent",
            Self::NotSigned(_) => "hub_not_signed",
            Self::Refused(_) => "hub_refused",
        }
    }
}

impl std::fmt::Display for HubClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnusablePin => formatter.write_str("the stored hub fingerprint is not usable"),
            Self::Unreachable(detail) => {
                write!(formatter, "the hub could not be reached: {detail}")
            }
            Self::Relay(reason) => {
                write!(formatter, "the relay could not reach the hub: {reason:?}")
            }
            Self::NotThisHub(detail) => {
                write!(formatter, "what answered is not the pinned hub: {detail}")
            }
            Self::Protocol(detail) => formatter.write_str(detail),
            Self::ConnectionLost => {
                formatter.write_str("the connection to the hub ended without an answer")
            }
            Self::Silent => formatter.write_str("the hub does not serve this caller"),
            Self::NotSigned(detail) => write!(formatter, "the hello was not signed: {detail}"),
            Self::Refused(_) => formatter.write_str("the hub refused"),
        }
    }
}

impl std::error::Error for HubClientError {}

impl From<FrameError> for HubClientError {
    /// A frame that did not arrive is the network's. One that did and can't be
    /// read was written by something that speaks another version.
    fn from(error: FrameError) -> Self {
        match error {
            FrameError::Closed | FrameError::TimedOut | FrameError::Truncated(_) => {
                Self::Unreachable(error.to_string())
            }
            FrameError::OutOfRange { .. } | FrameError::Malformed(_) => {
                Self::Protocol(error.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what can pass on its own is named as a network state.
    #[test]
    fn a_relay_reason_is_named_by_what_can_be_done_about_it() {
        for (reason, code) in [
            (RelayUnavailable::Offline, "hub_computer_offline"),
            (RelayUnavailable::Timeout, "hub_unreachable"),
            (RelayUnavailable::Busy, "hub_unreachable"),
            (RelayUnavailable::Unknown, "hub_protocol"),
        ] {
            assert_eq!(HubClientError::Relay(reason).code(), code, "{reason:?}");
        }
    }
}
