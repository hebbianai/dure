//! One load change, on either open chat's existing watch. An omitted field
//! leaves the last reading alone. An explicit null clears it.
use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLoad {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<LongLine>,
    pub can_handover: bool,
    pub can_compact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<Handover>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_off: Option<HandOff>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandOff {
    pub name: String,
    pub work: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongLine {
    pub episode: String,
    pub held_up_seconds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handover {
    pub episode: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LoadUpdate {
    #[default]
    Same,
    Changed(Option<AgentLoad>),
}

impl LoadUpdate {
    #[must_use]
    pub fn unchanged(&self) -> bool {
        matches!(self, Self::Same)
    }
}

impl<'de> Deserialize<'de> for LoadUpdate {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        Option::deserialize(reader).map(Self::Changed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContextRequest {
    Handover { action_id: String },
    Compact { action_id: String },
    Cancel { episode: String },
    Resend { episode: String },
    Dismiss { episode: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextOutcome {
    Accepted,
    Refused,
    Stale,
    Busy,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextResult {
    pub hub_agent_context_version: u16,
    pub outcome: ContextOutcome,
}

impl ContextResult {
    #[must_use]
    pub fn new(outcome: ContextOutcome) -> Self {
        Self {
            hub_agent_context_version: DOCUMENT.version,
            outcome,
        }
    }
}

/// # Errors
/// Returns a framing error for an oversized or unreadable answer.
pub fn encode(answer: &ContextResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(answer, MAX_HELLO_BYTES)
}

/// # Errors
/// Rejects a broken frame or an unsupported version.
pub fn read(reader: &mut impl std::io::Read) -> Result<ContextResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "agent context answer",
    field: "hub_agent_context_version",
    version: 1,
    unreadable: "Could not read the agent context answer",
};

#[test]
fn child_hand_off_count_survives_the_watch_and_is_optional() {
    for workers in [None, Some(3)] {
        let mut load = serde_json::json!({"can_handover":false,"can_compact":false,
            "hand_off":{"name":"Sam","work":"Review the tests"}});
        if let Some(n) = workers {
            load["hand_off"]["workers"] = serde_json::json!(n);
        }
        let read: AgentLoad = serde_json::from_value(load.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), load);
    }
}
