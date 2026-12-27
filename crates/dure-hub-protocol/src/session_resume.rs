//! One press on the last conversation of a terminal that exited unexpectedly.
use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};

/// The catalog generation the phone saw. Only the backend supplies launch settings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResumeSession {
    pub box_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub terminal_epoch: String,
    pub agent_id: String,
    pub action_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ResumeOutcome {
    Resumed {
        session_id: String,
    },
    AlreadyResumed {
        session_id: String,
    },
    Removed,
    Refused,
    #[serde(other)]
    Failed,
}

const DOCUMENT: Document = Document {
    name: "resume answer",
    field: "hub_session_resume_version",
    version: 1,
    unreadable: "Could not read the resume answer",
};

/// # Errors
/// The answer must fit a greeting frame.
pub fn encode(answer: ResumeOutcome) -> Result<Vec<u8>, FrameError> {
    #[derive(Serialize)]
    struct Answer {
        hub_session_resume_version: u16,
        #[serde(flatten)]
        answer: ResumeOutcome,
    }
    frame::encode(
        &Answer {
            hub_session_resume_version: DOCUMENT.version,
            answer,
        },
        MAX_HELLO_BYTES,
    )
}

/// # Errors
/// Refuses a broken frame or an unsupported version.
pub fn read(reader: &mut impl std::io::Read) -> Result<ResumeOutcome, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resume_answers_cross_the_wire() {
        use ResumeOutcome::*;
        for (answer, tag) in [
            (
                Resumed {
                    session_id: "new".into(),
                },
                "resumed",
            ),
            (
                AlreadyResumed {
                    session_id: "other".into(),
                },
                "already_resumed",
            ),
            (Removed, "removed"),
            (Refused, "refused"),
            (Failed, "failed"),
        ] {
            let frame = encode(answer.clone()).unwrap();
            let wire: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
            assert_eq!(wire["hub_session_resume_version"], 1);
            assert_eq!(wire["outcome"], tag);
            assert_eq!(read(&mut frame.as_slice()).unwrap(), answer);
        }
    }
}
