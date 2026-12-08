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
    /// The hub closed the connection instead of acknowledging the hello.
    ///
    /// A hub tells a caller it does not accept nothing at all, so this is what
    /// a refusal looks like. It proves none: a hub or a relay that stops at
    /// that moment looks the same. Nothing may be deleted because of it.
    Refused,
}

impl HubClientError {
    /// The stable name a screen branches on, from the names the phone's client
    /// uses.
    ///
    /// Two cases differ from the phone's:
    /// - A hub that drops the connection after the hello is `hub_refused` here
    ///   and `hub_unreachable` there. The phone deletes its pairing on
    ///   `hub_refused`, so that deletion has to go before the phone uses this
    ///   crate: a hub or a relay that restarts at that moment would erase it.
    /// - A hub that is asleep or full (the relay's `Timeout` and `Busy`) is
    ///   `hub_unreachable` here, as trying again later can help.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnusablePin => "hub_unusable_pin",
            Self::Unreachable(_)
            | Self::Relay(RelayUnavailable::Timeout | RelayUnavailable::Busy) => "hub_unreachable",
            Self::Relay(RelayUnavailable::Offline) => "hub_computer_offline",
            Self::Relay(RelayUnavailable::Unknown) | Self::Protocol(_) => "hub_protocol",
            Self::NotThisHub(_) => "hub_not_this_machine",
            Self::Refused => "hub_refused",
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
            Self::Refused => formatter.write_str("the hub closed the connection without answering"),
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
