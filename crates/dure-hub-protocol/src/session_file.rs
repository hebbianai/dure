//! One explicit file paste into a session's terminal, after the paired-device
//! handshake, and its answer.
//!
//! `StageSessionFileV1` carries the file as one frame of its name and base64
//! bytes ([`read_file`]); `StageSessionFileV2` carries one picture as a raw
//! frame (`prompt_image`). Either way the computer that lists the session
//! saves the picture and hands it to the session itself (#1779). Both are
//! answered with a [`SessionFileResult`]: the path the session's program reads
//! the file by, which the phone types into the terminal, or why not. A V1
//! answer carries no refusal code ([`SessionFileResult::for_v1`]).
use crate::frame::{self, FrameError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const MAX_FILE_BASE64_BYTES: usize = (10 * 1024 * 1024_usize).div_ceil(3) * 4;
pub const MAX_FILE_FRAME_BYTES: usize = MAX_FILE_BASE64_BYTES + 1024;
pub const MAX_RESULT_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionFile {
    pub file_name: String,
    pub data_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionFileResult {
    Saved {
        path: String,
    },
    Refused {
        /// For a person.
        detail: String,
        /// What the phone may branch on, where the computer names it. Only
        /// a `StageSessionFileV2` answer carries one: an older phone reads
        /// no field it does not know, and an older computer names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<SessionFileRefusal>,
    },
}

/// Why a paste was refused, where the computer names it. A code a later
/// build adds reads as [`Self::Unknown`] instead of breaking the answer.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionFileRefusal {
    /// This phone pasted more than the computer takes from one phone in a
    /// while. Nothing was saved, and a later paste may go.
    RateLimited,
    #[serde(other)]
    Unknown,
}

impl SessionFileResult {
    pub fn refused(detail: impl Into<String>) -> Self {
        Self::Refused {
            detail: detail.into(),
            code: None,
        }
    }

    /// A refusal that names why, for a phone that sent `StageSessionFileV2`.
    pub fn refused_with(code: SessionFileRefusal, detail: impl Into<String>) -> Self {
        Self::Refused {
            detail: detail.into(),
            code: Some(code),
        }
    }

    /// This answer as a `StageSessionFileV1` answer: without a refusal's
    /// code, which every phone that sends V1 reads as a field it does not
    /// know and so as no answer at all ([`released_phone`]).
    #[must_use]
    pub fn for_v1(self) -> Self {
        match self {
            Self::Refused { detail, .. } => Self::Refused { detail, code: None },
            saved => saved,
        }
    }
}

/// How the phone that predates refusal codes reads an answer: 0.1.12, the
/// build in the App Store when the hub began answering `StageSessionFileV1`
/// itself (#1779), and every build before it. It knows these fields and no
/// others, so a `StageSessionFileV1` answer must be one it reads
/// ([`SessionFileResult::for_v1`]). This crate checks the answers in
/// `testdata/session-file-v1-answers.json` against it, and the hub's and the
/// backend's tests read every V1 answer they get with it.
#[doc(hidden)]
pub mod released_phone {
    use super::{MAX_RESULT_BYTES, frame};
    use serde::Deserialize;

    /// `SessionFileResult` as that phone reads it.
    #[derive(Debug, Deserialize, PartialEq, Eq)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum Answer {
        Saved { path: String },
        Refused { detail: String },
    }

    /// The answer frame on `reader` as that phone reads it, or `None` where
    /// it reads none.
    pub fn read(reader: &mut impl std::io::Read) -> Option<Answer> {
        frame::read(reader, MAX_RESULT_BYTES).ok()
    }
}

pub fn read_file(reader: &mut impl Read) -> Result<SessionFile, FrameError> {
    let file: SessionFile = frame::read(reader, MAX_FILE_FRAME_BYTES)?;
    validate(&file)?;
    Ok(file)
}

pub fn write_file(writer: &mut impl Write, file: &SessionFile) -> Result<(), String> {
    validate(file).map_err(|error| error.to_string())?;
    let bytes = frame::encode(file, MAX_FILE_FRAME_BYTES).map_err(|error| error.to_string())?;
    writer
        .write_all(&bytes)
        .and_then(|()| writer.flush())
        .map_err(|error| error.to_string())
}

fn validate(file: &SessionFile) -> Result<(), FrameError> {
    if file.file_name.is_empty() || file.file_name.len() > 255 || file.data_b64.is_empty() {
        return Err(FrameError::Malformed("Invalid file payload"));
    }
    if file.data_b64.len() > MAX_FILE_BASE64_BYTES {
        return Err(FrameError::OutOfRange {
            length: file.data_b64.len(),
            limit: MAX_FILE_BASE64_BYTES,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of `testdata/session-file-v1-answers.json`.
    #[derive(Deserialize)]
    struct V1Answer {
        name: String,
        answer: serde_json::Value,
        v1: serde_json::Value,
    }

    fn v1_answers() -> Vec<V1Answer> {
        serde_json::from_str(include_str!("../testdata/session-file-v1-answers.json")).unwrap()
    }

    /// Every answer, as a `StageSessionFileV1` answer, is what the vector
    /// says, and the released phone reads it on the wire.
    #[test]
    fn every_v1_answer_is_one_the_released_phone_reads() {
        for row in v1_answers() {
            let answer: SessionFileResult = serde_json::from_value(row.answer).unwrap();
            let v1 = answer.for_v1();
            assert_eq!(serde_json::to_value(&v1).unwrap(), row.v1, "{}", row.name);
            let framed = frame::encode(&v1, MAX_RESULT_BYTES).unwrap();
            assert!(
                released_phone::read(&mut framed.as_slice()).is_some(),
                "{}",
                row.name
            );
        }
    }

    /// The vector holds a refusal with a code, which the released phone
    /// reads as no answer: what `for_v1` exists for.
    #[test]
    fn a_code_is_what_the_released_phone_cannot_read() {
        let limited = SessionFileResult::refused_with(SessionFileRefusal::RateLimited, "Later");
        let framed = frame::encode(&limited, MAX_RESULT_BYTES).unwrap();
        assert_eq!(released_phone::read(&mut framed.as_slice()), None);
        assert!(
            v1_answers()
                .iter()
                .any(|row| row.answer.get("code").is_some())
        );
    }

    /// A refusal without a code writes exactly what a phone that predates
    /// codes reads, and one with a code round trips; an unknown code reads as
    /// unknown.
    #[test]
    fn a_refusal_code_is_optional_both_ways() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum EarlierResult {
            Saved { path: String },
            Refused { detail: String },
        }
        let plain = serde_json::to_value(SessionFileResult::refused("No")).unwrap();
        assert_eq!(
            plain,
            serde_json::json!({ "kind": "refused", "detail": "No" })
        );
        let earlier: EarlierResult = serde_json::from_value(plain).unwrap();
        assert_eq!(
            earlier,
            EarlierResult::Refused {
                detail: "No".into()
            }
        );

        let limited = SessionFileResult::refused_with(SessionFileRefusal::RateLimited, "Later");
        let value = serde_json::to_value(&limited).unwrap();
        assert_eq!(value["code"], "rate_limited");
        assert_eq!(
            serde_json::from_value::<SessionFileResult>(value).unwrap(),
            limited
        );

        let later: SessionFileResult = serde_json::from_value(serde_json::json!({
            "kind": "refused", "detail": "Later", "code": "a_later_code",
        }))
        .unwrap();
        assert_eq!(
            later,
            SessionFileResult::refused_with(SessionFileRefusal::Unknown, "Later")
        );
    }
}
