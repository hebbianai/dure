//! The person read an agent's results on the phone (#2056): its read mark
//! rises on the backend that hosts the agent, which the desktop reads too.
//!
//! # Why the hub applies it
//!
//! The mark is the agent's backend's record, not the desktop client's. The
//! hub that backend hosts writes it there itself, with or without a screen,
//! and lists the rows it does that for (`mark_read` on a catalog row). A
//! hub that does not list a row is not asked.
//!
//! # Why no press name
//!
//! A mark only rises, so asking again after a lost answer changes nothing.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_AGENT_READ_VERSION: u16 = 1;

/// Why a hub did not raise a mark. The phone words each one itself; a reason
/// a newer hub adds reads as [`AgentReadRefusal::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentReadRefusal {
    /// The request names no agent or no turn count, or a turn past what a
    /// mark holds.
    InvalidRequest,
    /// The agent's backend does not know the agent, or removed it.
    AgentUnknown,
    /// The agent's backend runs no runtime of the agent, so it counts none of
    /// its turns and keeps no mark it can't check. Asking again fails the
    /// same way while that lasts.
    Uncounted,
    /// The agent's backend could not take it now. Asking again is safe.
    Unavailable,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentReadResult {
    pub hub_agent_read_version: u16,
    /// The backend took the mark: it reads as far as asked, or as far as the
    /// agent has finished when that is less.
    pub applied: bool,
    /// The count's mark as the backend holds it now, which a repeated or
    /// late request leaves higher than it asked, and a request past the
    /// turns the agent has finished leaves lower: a mark is held to those.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_through: Option<u64>,
    /// A sentence for a person. The phone branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentReadRefusal>,
}

impl HubAgentReadResult {
    #[must_use]
    pub fn applied(read_through: u64) -> Self {
        Self {
            hub_agent_read_version: HUB_AGENT_READ_VERSION,
            applied: true,
            read_through: Some(read_through),
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: AgentReadRefusal) -> Self {
        Self {
            hub_agent_read_version: HUB_AGENT_READ_VERSION,
            applied: false,
            read_through: None,
            detail: Some(detail.into()),
            code: Some(code),
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubAgentReadResult) -> Result<Vec<u8>, FrameError> {
    // A flag, a number and a short sentence: the greeting's limit is plenty.
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubAgentReadResult, AgentReadError> {
    let payload = frame::read_bytes(reader, MAX_HELLO_BYTES)?;
    // The loose probe reads the version first, so a document from another
    // version says "update one side" rather than "malformed".
    let probe: VersionProbe = serde_json::from_slice(&payload)
        .map_err(|_| AgentReadError::Frame(FrameError::Malformed("Missing version")))?;
    if probe.hub_agent_read_version != HUB_AGENT_READ_VERSION {
        return Err(AgentReadError::UnsupportedVersion {
            found: probe.hub_agent_read_version,
        });
    }
    serde_json::from_slice(&payload).map_err(|_| {
        AgentReadError::Frame(FrameError::Malformed("Could not read the read mark answer"))
    })
}

#[derive(Deserialize)]
struct VersionProbe {
    hub_agent_read_version: u16,
}

#[derive(Debug)]
pub enum AgentReadError {
    Frame(FrameError),
    UnsupportedVersion { found: u16 },
}

impl From<FrameError> for AgentReadError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl std::fmt::Display for AgentReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(error) => write!(formatter, "{error}"),
            Self::UnsupportedVersion { found } => write!(
                formatter,
                "This computer speaks read mark answer version {found}. Update one side"
            ),
        }
    }
}

impl std::error::Error for AgentReadError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_between_the_two_halves() {
        for sent in [
            HubAgentReadResult::applied(4),
            HubAgentReadResult::refused("No such agent", AgentReadRefusal::AgentUnknown),
            HubAgentReadResult::refused("Try again", AgentReadRefusal::Unavailable),
        ] {
            let framed = encode(&sent).expect("encode");
            assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
        }
    }

    #[test]
    fn a_newer_refusal_reads_as_unknown_and_another_version_is_refused() {
        let newer: HubAgentReadResult = serde_json::from_value(serde_json::json!({
            "hub_agent_read_version": 1,
            "applied": false,
            "code": "busy_elsewhere",
        }))
        .unwrap();
        assert_eq!(newer.code, Some(AgentReadRefusal::Unknown));
        let other = frame::encode(
            &serde_json::json!({ "hub_agent_read_version": 2, "applied": true }),
            MAX_HELLO_BYTES,
        )
        .unwrap();
        assert!(matches!(
            read(&mut other.as_slice()),
            Err(AgentReadError::UnsupportedVersion { found: 2 })
        ));
    }
}
