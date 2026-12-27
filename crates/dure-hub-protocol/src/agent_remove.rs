//! Stopping and removing an Agent from a paired phone.
//!
//! Workspaces, worktrees and conversation history are always preserved: a
//! phone never deletes files or checkouts on the computer. The hub advertises
//! `SessionPresentation::removable` only on rows this computer can remove, so
//! a phone never asks an older computer that predates this request.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_AGENT_REMOVE_VERSION: u16 = 1;

/// What a press on Remove is for, by its `action_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovePress {
    /// Stop and remove the agent.
    Agent,
    /// `start:<startFailedAtMs>:<press>`: remove an agent whose start failed
    /// at that time ([`FailedStart`](crate::personal::FailedStart)), and only
    /// while that is still its last failure. It never stops a running agent.
    FailedStart { at_ms: i64 },
    /// It names a failed start, but no time. Nothing may be removed for it.
    Unreadable,
}

impl RemovePress {
    /// The time is part of the press's key, so that a repeat after a lost
    /// answer stays bound to the failure the person saw.
    #[must_use]
    pub fn read(action_id: &str) -> Self {
        let Some(press) = action_id.strip_prefix("start:") else {
            return Self::Agent;
        };
        press
            .split_once(':')
            .and_then(|(at, _)| at.parse().ok())
            .map_or(Self::Unreadable, |at_ms| Self::FailedStart { at_ms })
    }
}

/// Why the computer did not remove the agent. The phone words each one itself;
/// a reason a newer computer adds reads as [`AgentRemoveRefusal::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentRemoveRefusal {
    /// The request names no agent or action.
    InvalidRequest,
    /// This computer has no such agent.
    AgentUnknown,
    /// It has the agent, but does not remove it for a phone now: another
    /// removal already owns it.
    NotRemovable,
    /// The desktop screen is not attached and no local backend owns the agent.
    ScreenUnreachable,
    /// The desktop client did not answer in time. It may still remove it.
    ScreenSilent,
    /// The backend retained the runtime while trying to stop it.
    SourceRetained,
    /// Removal failed on the computer. Asking again is safe.
    RemoveFailed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentRemoveResult {
    pub hub_agent_remove_version: u16,
    /// The agent was stopped and removed.
    pub removed: bool,
    /// A sentence for a person. The phone branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentRemoveRefusal>,
}

impl HubAgentRemoveResult {
    #[must_use]
    pub fn removed() -> Self {
        Self {
            hub_agent_remove_version: HUB_AGENT_REMOVE_VERSION,
            removed: true,
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: AgentRemoveRefusal) -> Self {
        Self {
            hub_agent_remove_version: HUB_AGENT_REMOVE_VERSION,
            removed: false,
            detail: Some(detail.into()),
            code: Some(code),
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubAgentRemoveResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubAgentRemoveResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "agent removal answer",
    field: "hub_agent_remove_version",
    version: HUB_AGENT_REMOVE_VERSION,
    unreadable: "Could not read the agent removal answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_between_the_two_halves() {
        for sent in [
            HubAgentRemoveResult::removed(),
            HubAgentRemoveResult::refused("No such agent", AgentRemoveRefusal::AgentUnknown),
            HubAgentRemoveResult::refused("Already removed", AgentRemoveRefusal::NotRemovable),
            HubAgentRemoveResult::refused(
                "The backend retained the runtime",
                AgentRemoveRefusal::SourceRetained,
            ),
            HubAgentRemoveResult::refused("Could not remove", AgentRemoveRefusal::RemoveFailed),
        ] {
            let framed = encode(&sent).expect("encode");
            assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
        }
    }

    #[test]
    fn a_press_names_the_failed_start_it_removes() {
        for (action_id, press) in [
            ("press-1", RemovePress::Agent),
            ("restart:1:press-1", RemovePress::Agent),
            ("start:123:press-1", RemovePress::FailedStart { at_ms: 123 }),
            ("start:123:a:b", RemovePress::FailedStart { at_ms: 123 }),
            ("start:", RemovePress::Unreadable),
            ("start:123", RemovePress::Unreadable),
            ("start::press-1", RemovePress::Unreadable),
            ("start:soon:press-1", RemovePress::Unreadable),
            ("start:99999999999999999999:p", RemovePress::Unreadable),
        ] {
            assert_eq!(RemovePress::read(action_id), press, "{action_id}");
        }
    }

    #[test]
    fn an_unknown_refusal_reads_as_unknown() {
        let json = serde_json::json!({
            "hub_agent_remove_version": HUB_AGENT_REMOVE_VERSION,
            "removed": false,
            "detail": "Future refusal",
            "code": "future_reason",
        });
        let parsed: HubAgentRemoveResult = serde_json::from_value(json).expect("parse");
        assert_eq!(parsed.code, Some(AgentRemoveRefusal::Unknown));
    }
}
