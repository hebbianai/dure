//! A folder an agent waits to be allowed to start in, shown on the person's own
//! paired phone, and the phone's answer (#3460).
//!
//! # Who decides what
//!
//! The backend holds the start, and the desktop app alone writes trust into a
//! provider's own record. The app builds each [`HubFolderQuestion`] from what
//! the backend holds; its main window adds only the names the person
//! knows the provider, the account and the asking Agent by. The hub serves the questions in its catalog and carries a
//! phone's [`FolderAnswer`] to the app, which checks it against the start that
//! waits now before anything else.
//!
//! # Compatibility
//!
//! Additive: the catalog's `folder_questions` and `folder_answer` are skipped
//! when empty, so an older phone never sees them, and an older hub reads
//! `folder_answer_v1` as `HubRequest::Unsupported`. The phone sends an answer
//! only where the catalog says `folder_answer`.
//!
//! The starts that wait on a server come in a field of their own, the catalog's
//! `server_folder_questions` (#4448). A phone, or a hub, from before it would
//! take one for the computer's own folder, so it must not see it at all.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version of [`HubFolderAnswerResult`] this build speaks.
pub const HUB_FOLDER_ANSWER_VERSION: u16 = 1;

/// The most questions a catalog carries, oldest first.
pub const MAX_FOLDER_QUESTIONS: usize = 16;

/// The longest folder a catalog carries, in bytes. A longer one is answered on
/// the computer: the phone shows a folder whole or not at all.
pub const MAX_FOLDER_QUESTION_PATH_BYTES: usize = 4096;

/// The longest name of an account or an Agent, in code points.
pub const MAX_FOLDER_QUESTION_NAME_CODE_POINTS: usize = 128;

/// The server a start waits on, which the computer has as a backend.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderQuestionServer {
    /// What the computer calls it by: the phone sends it back with its answer.
    pub id: String,
    /// The server by the name the person knows.
    pub name: String,
}

/// One start that waits, as the phone shows it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubFolderQuestion {
    /// The start's operation, which names the question.
    pub operation_id: String,
    /// The whole canonical path.
    pub folder: String,
    pub provider_id: String,
    /// The provider by the name the person knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// The account's folder in the Dure home. None is the person's own login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The account by the name the person knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    /// The Agent that would start there.
    pub agent_name: String,
    /// The Agent that asked for the start. None where the person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The schedule whose run the start is, by its name. Ending the start with
    /// Don't trust pauses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// The Agent runs already: the question is about its move to the provider,
    /// and Don't trust leaves it where it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moves: bool,
    /// The start's account is gone, so it can only be ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_gone: bool,
    /// Where the start waits. None: on the computer itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<FolderQuestionServer>,
}

/// A phone's answer to one question, as `HubRequest::FolderAnswerV1` carries
/// it: the question by its operation, and what the phone showed the person.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderAnswer {
    pub operation_id: String,
    pub folder: String,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The [`FolderQuestionServer::id`] of a start that waits on a server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Trust the folder, or end the start.
    pub trust: bool,
}

/// What became of an answer. The phone words each one itself; an outcome a
/// newer app adds reads as [`FolderAnswerOutcome::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderAnswerOutcome {
    /// The folder is trusted, and the start goes on.
    Trusted,
    /// The start ended and nothing was trusted.
    Ended,
    /// No start waits for this answer any more: read the catalog again.
    Stale,
    /// The person has not allowed this phone to answer for them. The start still
    /// waits, and once they allow it the phone may answer it.
    PhoneNotAllowed,
    /// The app couldn't do it, so nothing was trusted and the start still
    /// waits.
    Refused,
    /// No answer came in time, or the server was lost on the way: the folder may
    /// be trusted or the start ended. The catalog says whether it still asks. An
    /// older phone reads it as [`FolderAnswerOutcome::Unknown`], and reads that.
    Unconfirmed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubFolderAnswerResult {
    pub hub_folder_answer_version: u16,
    pub outcome: FolderAnswerOutcome,
}

impl HubFolderAnswerResult {
    #[must_use]
    pub fn new(outcome: FolderAnswerOutcome) -> Self {
        Self {
            hub_folder_answer_version: HUB_FOLDER_ANSWER_VERSION,
            outcome,
        }
    }
}

/// Hub side: one result as a frame.
///
/// # Errors
/// When serialization fails or the result exceeds the frame limit.
pub fn encode(result: &HubFolderAnswerResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the result. A version this build doesn't speak is
/// refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is
/// unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubFolderAnswerResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "folder answer",
    field: "hub_folder_answer_version",
    version: HUB_FOLDER_ANSWER_VERSION,
    unreadable: "Could not read the folder answer",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::HubCatalog;
    use crate::hello::HubRequest;
    use serde_json::{Value, json};

    fn vector() -> Value {
        serde_json::from_str(include_str!("../testdata/folder-question-v1.json")).unwrap()
    }

    /// The shared vector's served questions, request and results read as this
    /// crate reads them, and write back the same.
    #[test]
    fn the_wire_is_the_shared_vector() {
        let vector = vector();
        let catalog: HubCatalog = serde_json::from_value(vector["catalog"].clone()).unwrap();
        assert_eq!(catalog.folder_questions.len(), 3);
        assert!(catalog.folder_answer);
        assert_eq!(serde_json::to_value(&catalog).unwrap(), vector["catalog"]);

        let request: HubRequest = serde_json::from_value(vector["request"].clone()).unwrap();
        let HubRequest::FolderAnswerV1 { answer } = &request else {
            panic!("{request:?}");
        };
        let asked = &catalog.folder_questions[0];
        assert_eq!(answer.operation_id, asked.operation_id);
        assert_eq!(answer.folder, asked.folder);
        assert_eq!(serde_json::to_value(&request).unwrap(), vector["request"]);

        let there = vector["server_request"].clone();
        let HubRequest::FolderAnswerV1 { answer } = serde_json::from_value(there.clone()).unwrap()
        else {
            panic!("{there}");
        };
        let server = catalog.server_folder_questions[0].server.as_ref();
        assert_eq!(answer.server.as_ref(), server.map(|server| &server.id));
        let request = HubRequest::FolderAnswerV1 { answer };
        assert_eq!(serde_json::to_value(&request).unwrap(), there);

        for result in vector["results"].as_array().unwrap() {
            let read: HubFolderAnswerResult = serde_json::from_value(result.clone()).unwrap();
            assert_ne!(read.outcome, FolderAnswerOutcome::Unknown, "{result}");
            assert_eq!(&serde_json::to_value(&read).unwrap(), result);
        }
    }

    /// An older phone's catalog has neither field; one without questions
    /// writes neither.
    #[test]
    fn a_catalog_without_questions_says_nothing_of_them() {
        let mut catalog: HubCatalog = serde_json::from_value(vector()["catalog"].clone()).unwrap();
        catalog.folder_questions.clear();
        catalog.server_folder_questions.clear();
        catalog.folder_answer = false;
        let written = serde_json::to_value(&catalog).unwrap();
        assert!(written.get("folder_questions").is_none(), "{written}");
        assert!(
            written.get("server_folder_questions").is_none(),
            "{written}"
        );
        assert!(written.get("folder_answer").is_none(), "{written}");
        let older: HubCatalog = serde_json::from_value(json!({
            "hub_catalog_version": crate::catalog::HUB_CATALOG_VERSION,
            "sessions": [],
            "unreachable": [],
        }))
        .unwrap();
        assert!(older.folder_questions.is_empty() && !older.folder_answer);
    }

    /// An older hub, read through a stand-in with the older type's serde
    /// attributes, takes the answer for a question it doesn't know.
    #[test]
    fn an_older_hub_reads_the_answer_as_unknown() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OlderRequest {
            Catalog,
            #[serde(other)]
            Unsupported,
        }
        let older: OlderRequest = serde_json::from_value(vector()["request"].clone()).unwrap();
        assert_eq!(older, OlderRequest::Unsupported);
    }

    /// A result round trips as a frame; an outcome a newer app adds reads as
    /// unknown, and another version is refused.
    #[test]
    fn a_result_round_trips_and_another_version_is_refused() {
        let result = HubFolderAnswerResult::new(FolderAnswerOutcome::Refused);
        let framed = encode(&result).unwrap();
        assert_eq!(read(&mut framed.as_slice()).unwrap(), result);

        let later = json!({ "hub_folder_answer_version": 1, "outcome": "later_outcome" });
        let read_later: HubFolderAnswerResult = serde_json::from_value(later).unwrap();
        assert_eq!(read_later.outcome, FolderAnswerOutcome::Unknown);

        let other = json!({ "hub_folder_answer_version": 2, "outcome": "trusted" });
        let framed = frame::encode(&other, MAX_HELLO_BYTES).unwrap();
        assert!(matches!(
            read(&mut framed.as_slice()),
            Err(DocumentError::UnsupportedVersion { found: 2, .. })
        ));
    }
}
