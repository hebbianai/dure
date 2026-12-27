//! The person chose on the phone for an agent that waits to go on by itself
//! after a passing fault (#4529): it goes on now, or stays stopped.
//!
//! # What the request names
//!
//! Only the wait it means, by its attempt, and the choice
//! (`HubRequest::SettleFaultV1`). The computer finds the agent itself, and the
//! choice counts only while that very attempt waits.
//!
//! # Why no press name
//!
//! The attempt is one: the same choice again changes nothing, and a choice
//! for one that is over is answered [`FaultChoiceOutcome::Over`].

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_FAULT_CHOICE_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FaultChoiceOutcome {
    /// The choice holds for the attempt.
    Settled,
    /// No such attempt waits any more: the agent went on, stayed stopped or
    /// got a message meanwhile. Nothing changed.
    Over,
    /// The computer could not take it now. Asking again is safe. A newer
    /// computer's outcome reads as this one.
    #[serde(other)]
    Unavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubFaultChoiceResult {
    pub hub_fault_choice_version: u16,
    pub outcome: FaultChoiceOutcome,
}

impl HubFaultChoiceResult {
    #[must_use]
    pub fn new(outcome: FaultChoiceOutcome) -> Self {
        Self {
            hub_fault_choice_version: HUB_FAULT_CHOICE_VERSION,
            outcome,
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubFaultChoiceResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubFaultChoiceResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "recovery choice answer",
    field: "hub_fault_choice_version",
    version: HUB_FAULT_CHOICE_VERSION,
    unreadable: "Could not read the recovery choice answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_and_a_newer_outcome_reads_as_unavailable() {
        for outcome in [
            FaultChoiceOutcome::Settled,
            FaultChoiceOutcome::Over,
            FaultChoiceOutcome::Unavailable,
        ] {
            let sent = HubFaultChoiceResult::new(outcome);
            let framed = encode(&sent).expect("encode");
            assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
        }
        let newer: HubFaultChoiceResult = serde_json::from_value(serde_json::json!({
            "hub_fault_choice_version": 1,
            "outcome": "later",
        }))
        .unwrap();
        assert_eq!(newer.outcome, FaultChoiceOutcome::Unavailable);
    }
}
