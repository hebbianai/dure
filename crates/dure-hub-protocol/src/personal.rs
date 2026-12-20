//! What this computer's agents say to the person, and the person's answers,
//! on the phone (#2824).
//!
//! The messages belong to the backend that runs the agents (#2651). The phone
//! reads the same list and the same conversations as the desktop does, writes
//! an answer and marks what it read. Nothing else: the documents here are
//! closed, so what they don't name can't be asked for from a phone.
//!
//! # What crosses
//!
//! The hello names the kind and the box ([`crate::hello::HubRequest`]'s
//! `PersonalQueryV1`, `PersonalCommandV1` and `PersonalWatchV1`). After the
//! acknowledgement the phone sends one [`PersonalQuery`] or
//! [`PersonalCommand`], in a frame of its own since an answer can be longer
//! than a greeting, and gets one [`HubPersonalAnswer`]. A watch sends nothing
//! and gets one [`HubPersonalWatchEvent`] per signal.
//!
//! # Who reads the result
//!
//! The result of a question is the backend's own document, as the desktop's
//! client reads it too. The hub carries it and reads nothing in it, so a field
//! the backend adds reaches the phone without a change here.
//!
//! # When a phone may ask
//!
//! Only where the catalog says so ([`HubPersonal`]). An older computer says
//! nothing, and reads each kind as `Unsupported`.

use crate::frame::{self, FrameError};
use crate::team::{MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES};
use crate::watch::{MAX_WATCH_EVENT_BYTES, WatchSignal};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

/// The version this build speaks.
pub const HUB_PERSONAL_VERSION: u16 = 1;

/// The largest question or command. The longest message the workspace takes,
/// 16 KiB, fits with every character JSON escapes.
pub const MAX_PERSONAL_ASK_BYTES: usize = MAX_TEAM_REQUEST_BYTES;

/// The largest answer: a page of the workspace.
pub const MAX_PERSONAL_ANSWER_BYTES: usize = MAX_TEAM_PAGE_BYTES;

/// What the catalog says where this computer serves its agents' messages to
/// its phones.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubPersonal {
    /// The version its answers have ([`HUB_PERSONAL_VERSION`]).
    pub version: u16,
}

impl HubPersonal {
    /// What this build serves.
    pub const SERVED: Self = Self {
        version: HUB_PERSONAL_VERSION,
    };
}

/// One question. A question this build doesn't know, or one with a field it
/// doesn't know, is refused whole: what a newer phone meant by it would be
/// lost otherwise.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "read",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PersonalQuery {
    /// The agents that spoke with the person, the newest message first.
    Direct {
        /// The `next` of the page before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<DirectAfter>,
        limit: u32,
    },
    /// The messages of one conversation.
    Timeline {
        conversation: String,
        range: PersonalRange,
        limit: u32,
    },
}

/// Where a page of the list ended.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectAfter {
    pub at_ms: i64,
    pub conversation: String,
}

/// Which messages of a conversation, by their numbers.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalRange {
    Latest,
    Before(u64),
    After(u64),
}

/// One thing the person does, refused whole like a question. Sending any of
/// them again after a lost answer changes nothing twice.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "do",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PersonalCommand {
    /// Open the conversation with an agent of this box, to write to it first,
    /// or name the one there is.
    Open { agent_id: String },
    /// Answer in a conversation.
    Post {
        conversation: String,
        body: String,
        /// This answer's name, chosen by the phone. A retry carries the same
        /// one and posts once.
        client_id: String,
        /// The newest message the person saw as they answered: it counts as
        /// read if the answer is kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read_through: Option<u64>,
    },
    /// Everything up to `seq` was read.
    MarkRead { conversation: String, seq: u64 },
}

/// Why a hub gives no result. The phone words each one itself; a reason a
/// newer hub adds reads as [`PersonalFailure::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalFailure {
    /// The question or command is none this computer takes from a phone.
    InvalidRequest,
    /// This computer runs no such agent, or no longer.
    AgentUnknown,
    /// The agent is on a server, which this computer doesn't ask for a phone.
    RemoteUnsupported,
    /// The messages can't be reached now, as for some seconds at an update. It
    /// isn't known whether a command was done. Sending it again is safe.
    Unavailable,
    #[serde(other)]
    Unknown,
}

/// What became of a question or a command.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalOutcome {
    /// The backend's own document. A refusal by the workspace is one too.
    Result(Value),
    Failed(PersonalFailure),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubPersonalAnswer {
    pub hub_personal_version: u16,
    #[serde(flatten)]
    pub outcome: PersonalOutcome,
}

impl HubPersonalAnswer {
    #[must_use]
    pub fn result(result: Value) -> Self {
        Self::of(PersonalOutcome::Result(result))
    }

    #[must_use]
    pub fn failed(why: PersonalFailure) -> Self {
        Self::of(PersonalOutcome::Failed(why))
    }

    fn of(outcome: PersonalOutcome) -> Self {
        Self {
            hub_personal_version: HUB_PERSONAL_VERSION,
            outcome,
        }
    }
}

/// One frame of a watch: that something was said, never what.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubPersonalWatchEvent {
    pub hub_personal_version: u16,
    pub signal: WatchSignal,
    /// Why, with [`WatchSignal::Refused`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<PersonalFailure>,
}

impl HubPersonalWatchEvent {
    #[must_use]
    pub fn signal(signal: WatchSignal) -> Self {
        Self {
            hub_personal_version: HUB_PERSONAL_VERSION,
            signal,
            failed: None,
        }
    }

    #[must_use]
    pub fn refused(why: PersonalFailure) -> Self {
        Self {
            failed: Some(why),
            ..Self::signal(WatchSignal::Refused)
        }
    }
}

/// Phone side: one question as a frame.
///
/// # Errors
/// When it exceeds [`MAX_PERSONAL_ASK_BYTES`].
pub fn encode_query(query: &PersonalQuery) -> Result<Vec<u8>, FrameError> {
    frame::encode(query, MAX_PERSONAL_ASK_BYTES)
}

/// Hub side: the question a phone sent.
///
/// # Errors
/// When the frame is broken, or the question is none this build knows.
pub fn read_query<R: Read>(reader: &mut R) -> Result<PersonalQuery, FrameError> {
    frame::read(reader, MAX_PERSONAL_ASK_BYTES)
}

/// Phone side: one command as a frame.
///
/// # Errors
/// When it exceeds [`MAX_PERSONAL_ASK_BYTES`].
pub fn encode_command(command: &PersonalCommand) -> Result<Vec<u8>, FrameError> {
    frame::encode(command, MAX_PERSONAL_ASK_BYTES)
}

/// Hub side: the command a phone sent.
///
/// # Errors
/// When the frame is broken, or the command is none this build knows.
pub fn read_command<R: Read>(reader: &mut R) -> Result<PersonalCommand, FrameError> {
    frame::read(reader, MAX_PERSONAL_ASK_BYTES)
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When it exceeds [`MAX_PERSONAL_ANSWER_BYTES`].
pub fn encode_answer(answer: &HubPersonalAnswer) -> Result<Vec<u8>, FrameError> {
    frame::encode(answer, MAX_PERSONAL_ANSWER_BYTES)
}

/// Phone side: the answer to a question or a command.
///
/// # Errors
/// When the frame is broken or the version isn't this build's.
pub fn read_answer<R: Read>(reader: &mut R) -> Result<HubPersonalAnswer, PersonalError> {
    of_this_version(&frame::read_bytes(reader, MAX_PERSONAL_ANSWER_BYTES)?)
}

/// Hub side: one frame of a watch.
///
/// # Errors
/// When it exceeds [`MAX_WATCH_EVENT_BYTES`].
pub fn encode_watch_event(event: &HubPersonalWatchEvent) -> Result<Vec<u8>, FrameError> {
    frame::encode(event, MAX_WATCH_EVENT_BYTES)
}

/// Phone side: the next frame of a watch.
///
/// # Errors
/// When the frame is broken or the version isn't this build's.
pub fn read_watch_event<R: Read>(reader: &mut R) -> Result<HubPersonalWatchEvent, PersonalError> {
    of_this_version(&frame::read_bytes(reader, MAX_WATCH_EVENT_BYTES)?)
}

/// `payload`, once it says it has this build's version: a document of another
/// one says "update one side" rather than "malformed".
fn of_this_version<T: serde::de::DeserializeOwned>(payload: &[u8]) -> Result<T, PersonalError> {
    #[derive(Deserialize)]
    struct VersionProbe {
        hub_personal_version: u16,
    }
    let probe: VersionProbe =
        serde_json::from_slice(payload).map_err(|_| FrameError::Malformed("Missing version"))?;
    if probe.hub_personal_version != HUB_PERSONAL_VERSION {
        return Err(PersonalError::UnsupportedVersion {
            found: probe.hub_personal_version,
        });
    }
    Ok(serde_json::from_slice(payload)
        .map_err(|_| FrameError::Malformed("Could not read what the agents said"))?)
}

#[derive(Debug, PartialEq, Eq)]
pub enum PersonalError {
    Frame(FrameError),
    UnsupportedVersion { found: u16 },
}

impl From<FrameError> for PersonalError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl std::fmt::Display for PersonalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(error) => write!(formatter, "{error}"),
            Self::UnsupportedVersion { found } => write!(
                formatter,
                "This computer sends agents' messages in version {found}. Update one side"
            ),
        }
    }
}

impl std::error::Error for PersonalError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::HubCatalog;
    use crate::frame::MAX_HELLO_BYTES;
    use crate::hello::{HubRequest, encode_hello_for, read_hello};
    use serde_json::json;

    fn vector() -> Value {
        serde_json::from_str(include_str!("../testdata/personal-v1.json")).unwrap()
    }

    fn each<'a>(vector: &'a Value, name: &str) -> &'a [Value] {
        let cases = vector[name].as_array().expect(name);
        assert!(!cases.is_empty(), "{name}");
        cases
    }

    /// `document` as a peer sends it, whatever it holds.
    fn framed(document: &Value) -> Vec<u8> {
        frame::encode(document, MAX_PERSONAL_ANSWER_BYTES).unwrap()
    }

    /// Both sides read the shared vector's documents and write them the same.
    #[test]
    fn the_wire_is_the_shared_vector() {
        let vector = vector();
        for request in each(&vector, "requests") {
            let read: HubRequest = serde_json::from_value(request.clone()).unwrap();
            assert_ne!(read, HubRequest::Unsupported, "{request}");
            assert_eq!(&serde_json::to_value(&read).unwrap(), request);
            let hello = encode_hello_for(&"t".repeat(512), read.clone()).expect("fits");
            assert_eq!(read_hello(&mut hello.as_slice()).unwrap().request, read);
        }
        for query in each(&vector, "queries") {
            let read = read_query(&mut framed(query).as_slice()).expect("a query");
            assert_eq!(&serde_json::to_value(&read).unwrap(), query);
            let written = encode_query(&read).unwrap();
            assert_eq!(read_query(&mut written.as_slice()).unwrap(), read);
        }
        for command in each(&vector, "commands") {
            let read = read_command(&mut framed(command).as_slice()).expect("a command");
            assert_eq!(&serde_json::to_value(&read).unwrap(), command);
        }
        for answer in each(&vector, "answers") {
            let read = read_answer(&mut framed(answer).as_slice()).expect("an answer");
            assert_ne!(
                read.outcome,
                PersonalOutcome::Failed(PersonalFailure::Unknown)
            );
            assert_eq!(&serde_json::to_value(&read).unwrap(), answer);
            let written = encode_answer(&read).unwrap();
            assert_eq!(read_answer(&mut written.as_slice()).unwrap(), read);
        }
        for event in each(&vector, "watch_events") {
            let read = read_watch_event(&mut framed(event).as_slice()).expect("an event");
            assert_eq!(&serde_json::to_value(read).unwrap(), event);
            let written = encode_watch_event(&read).unwrap();
            assert_eq!(read_watch_event(&mut written.as_slice()).unwrap(), read);
        }
    }

    /// What a phone may not ask or do is no document of this build: not one
    /// the workspace knows, not a known one with another field.
    #[test]
    fn what_a_phone_may_not_ask_is_refused_whole() {
        let vector = vector();
        for query in each(&vector, "refused_queries") {
            assert!(
                read_query(&mut framed(query).as_slice()).is_err(),
                "{query}"
            );
        }
        for command in each(&vector, "refused_commands") {
            assert!(
                read_command(&mut framed(command).as_slice()).is_err(),
                "{command}"
            );
        }
    }

    /// A reason or an answer of a newer hub is told apart from a broken one.
    #[test]
    fn what_a_newer_hub_says_reads_as_unknown_or_as_its_version() {
        let vector = vector();
        for answer in each(&vector, "unknown_answers") {
            let read = read_answer(&mut framed(answer).as_slice()).expect("an answer");
            assert_eq!(
                read.outcome,
                PersonalOutcome::Failed(PersonalFailure::Unknown),
                "{answer}"
            );
        }
        for answer in each(&vector, "answers_of_another_version") {
            let found = u16::try_from(answer["hub_personal_version"].as_u64().unwrap()).unwrap();
            let refused = PersonalError::UnsupportedVersion { found };
            assert_eq!(read_answer(&mut framed(answer).as_slice()), Err(refused));
        }
        let unread = read_answer(&mut framed(&json!({ "result": {} })).as_slice());
        assert!(matches!(unread, Err(PersonalError::Frame(_))), "{unread:?}");
    }

    /// The longest message the workspace takes fits, also when JSON has to
    /// escape every character of it. It takes no control character but these
    /// two, the only ones JSON would write longer.
    #[test]
    fn the_longest_message_fits_a_command() {
        for body in ["\n\t".repeat(8 * 1024), "\"\\".repeat(8 * 1024)] {
            let command = PersonalCommand::Post {
                conversation: "c".repeat(128),
                body,
                client_id: "p".repeat(128),
                read_through: Some(u64::MAX),
            };
            let framed = encode_command(&command).expect("fits");
            assert_eq!(read_command(&mut framed.as_slice()).unwrap(), command);
        }
    }

    /// The catalog says it where it is served and nothing where it isn't. An
    /// older phone reads the catalog without it.
    #[test]
    fn a_catalog_says_whether_it_is_served() {
        #[derive(Deserialize)]
        struct OlderCatalog {
            hub_catalog_version: u16,
        }
        let vector = vector();
        let mut catalog: HubCatalog = serde_json::from_value(vector["catalog"].clone()).unwrap();
        assert_eq!(catalog.personal, Some(HubPersonal::SERVED));
        assert_eq!(serde_json::to_value(&catalog).unwrap(), vector["catalog"]);
        let older: OlderCatalog = serde_json::from_value(vector["catalog"].clone()).unwrap();
        assert_eq!(
            older.hub_catalog_version,
            crate::catalog::HUB_CATALOG_VERSION
        );

        catalog.personal = None;
        let written = serde_json::to_value(&catalog).unwrap();
        assert!(written.get("personal").is_none(), "{written}");
        let read: HubCatalog = serde_json::from_value(written).unwrap();
        assert_eq!(read.personal, None);
    }

    /// A hub that predates the kinds knows that it doesn't know them.
    #[test]
    fn an_older_hub_reads_each_kind_as_unsupported() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OlderRequest {
            Catalog,
            #[serde(other)]
            Unsupported,
        }
        for request in each(&vector(), "requests") {
            let older: OlderRequest = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(older, OlderRequest::Unsupported, "{request}");
            assert!(serde_json::to_vec(request).unwrap().len() < MAX_HELLO_BYTES);
        }
    }
}
