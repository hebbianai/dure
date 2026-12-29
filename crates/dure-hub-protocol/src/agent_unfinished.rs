//! Dismissing an unfinished-agent notice from the phone ("It's fine", #4859).
//!
//! # What the request names
//!
//! The agent id and the episode key the catalog row carried
//! (`HubRequest::DismissUnfinishedV1`). Dismissal is durable and idempotent
//! per `(agent_id, episode)`: repeating the same press changes nothing.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_AGENT_UNFINISHED_DISMISS_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DismissUnfinishedOutcome {
    /// The episode is dismissed on the backend (or was already dismissed).
    Dismissed,
    /// The agent or episode could not be accepted as requested.
    Refused,
    /// The computer could not record it right now. Retrying is safe. A newer
    /// computer's outcome reads as this one.
    #[serde(other)]
    Unavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubDismissUnfinishedResult {
    pub hub_agent_unfinished_dismiss_version: u16,
    pub outcome: DismissUnfinishedOutcome,
}

impl HubDismissUnfinishedResult {
    #[must_use]
    pub fn new(outcome: DismissUnfinishedOutcome) -> Self {
        Self {
            hub_agent_unfinished_dismiss_version: HUB_AGENT_UNFINISHED_DISMISS_VERSION,
            outcome,
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubDismissUnfinishedResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubDismissUnfinishedResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "unfinished dismissal answer",
    field: "hub_agent_unfinished_dismiss_version",
    version: HUB_AGENT_UNFINISHED_DISMISS_VERSION,
    unreadable: "Could not read the unfinished dismissal answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_and_a_newer_outcome_reads_as_unavailable() {
        for outcome in [
            DismissUnfinishedOutcome::Dismissed,
            DismissUnfinishedOutcome::Refused,
            DismissUnfinishedOutcome::Unavailable,
        ] {
            let sent = HubDismissUnfinishedResult::new(outcome);
            let framed = encode(&sent).expect("encode");
            assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
        }
        let newer: HubDismissUnfinishedResult = serde_json::from_value(serde_json::json!({
            "hub_agent_unfinished_dismiss_version": 1,
            "outcome": "future_outcome",
            "extra_field": true,
        }))
        .unwrap();
        assert_eq!(newer.outcome, DismissUnfinishedOutcome::Unavailable);
    }
}
