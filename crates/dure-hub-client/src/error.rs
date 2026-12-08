//! Why a hub could not be reached or greeted.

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
    /// The stable name a screen branches on. The phone's client uses the same
    /// names for the same cases.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnusablePin => "hub_unusable_pin",
            Self::Unreachable(_) => "hub_unreachable",
            Self::Relay(RelayUnavailable::Offline) => "hub_computer_offline",
            Self::Relay(_) | Self::Protocol(_) => "hub_protocol",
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
