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

/// Only actionable failures the phone can word without account or folder details.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResumeReason {
    AccountUnavailable,
    FolderGone,
}

fn known_reason<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ResumeReason>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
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
    Failed {
        #[serde(
            default,
            deserialize_with = "known_reason",
            skip_serializing_if = "Option::is_none"
        )]
        reason: Option<ResumeReason>,
    },
    /// A newer computer's outcome still reaches the phone as an ordinary failure.
    #[serde(other, rename(serialize = "failed"))]
    Unknown,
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
    fn failed_resume_keeps_known_reasons_and_ignores_future_ones() {
        for reason in [
            None,
            Some("account_unavailable"),
            Some("folder_gone"),
            Some("future"),
        ] {
            let mut wire = serde_json::json!({"hub_session_resume_version":1,"outcome":"failed"});
            if let Some(reason) = reason {
                wire["reason"] = serde_json::json!(reason);
            }
            let frame = frame::encode(&wire, MAX_HELLO_BYTES).unwrap();
            let answer = read(&mut frame.as_slice()).unwrap();
            if reason == Some("future") {
                wire.as_object_mut().unwrap().remove("reason");
            }
            let encoded = encode(answer).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&encoded[4..]).unwrap(),
                wire
            );
        }
    }

    #[test]
    fn older_phones_ignore_the_reason_and_newer_outcomes_still_read_as_failed() {
        #[derive(Deserialize, PartialEq, Debug)]
        #[serde(tag = "outcome", rename_all = "snake_case")]
        enum Older {
            Refused,
            #[serde(other)]
            Failed,
        }
        let frame = encode(ResumeOutcome::Failed {
            reason: Some(ResumeReason::FolderGone),
        })
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Older>(&frame[4..]).unwrap(),
            Older::Failed
        );
        let future = serde_json::json!({"hub_session_resume_version":1,"outcome":"future","reason":"account_unavailable"});
        let frame = frame::encode(&future, MAX_HELLO_BYTES).unwrap();
        assert_eq!(
            serde_json::to_value(read(&mut frame.as_slice()).unwrap()).unwrap(),
            serde_json::json!({"outcome":"failed"})
        );
    }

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
            (Failed { reason: None }, "failed"),
        ] {
            let frame = encode(answer.clone()).unwrap();
            let wire: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
            assert_eq!(wire["hub_session_resume_version"], 1);
            assert_eq!(wire["outcome"], tag);
            assert_eq!(read(&mut frame.as_slice()).unwrap(), answer);
        }
    }
}
