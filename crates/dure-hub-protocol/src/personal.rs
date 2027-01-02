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
//! the backend adds reaches the phone without a change here. A file's bytes are
//! the one exception: the hub joins the backend's small pieces, and cuts what a
//! phone sends into them, because each question of a phone is a connection of
//! its own.
//!
//! # When a phone may ask
//!
//! Only where the catalog says so ([`HubPersonal`]). An older computer says
//! nothing, and reads each kind as `Unsupported`. A computer that takes what
//! the person chose or filled in for an agent's question says that too, and
//! the phone offers the choices only there.

use crate::frame::{self, FrameError};
use crate::team::{MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES};
use crate::versioned::{Document, DocumentError};
use crate::watch::{MAX_WATCH_EVENT_BYTES, WatchSignal};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

/// Optional `failedStart` on a recent direct conversation. The party
/// already names the agent, its provider and its project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FailedStart {
    #[serde(deserialize_with = "failure_time")]
    pub start_failed_at_ms: u64,
    pub stage: StartStage,
    #[serde(
        default,
        deserialize_with = "known_reason",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<StartReason>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartStage {
    FolderNotTrusted,
    Interrupted,
    Worktree,
    RuntimeLaunch,
    StructuredLaunch,
    /// A step a newer computer names. The start still failed.
    #[serde(other)]
    Other,
}

/// Only codes the desktop can word without evidence from the Run.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    AgentRuntimeWorkspaceUnavailable,
    AgentSpawnNativeBindingFailed,
    AgentSpawnRuntimeSelectionFailed,
    ManagedProviderCredentialUnavailable,
    ManagedProviderCredentialStale,
    CodexAppServerCredentialUnavailable,
    CodexAppServerCredentialStale,
    ClaudeConversationCredentialUnavailable,
    ClaudeConversationCredentialStale,
    WorkspaceGitTimeout,
    WorkspaceProjectRootInvalid,
    WorkspaceRepositoryUnavailable,
    WorkspaceBranchAlreadyCheckedOut,
    WorktreeGitFailed,
}

fn known_reason<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<StartReason>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

fn failure_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    crate::catalog::known_unix_ms(d)?
        .ok_or_else(|| serde::de::Error::custom("invalid failure time"))
}

/// The version this build speaks.
pub const HUB_PERSONAL_VERSION: u16 = 1;

/// The largest question or command, but for a part of a file. The longest
/// message the workspace takes, 16 KiB, fits with every character JSON escapes.
pub const MAX_PERSONAL_ASK_BYTES: usize = MAX_TEAM_REQUEST_BYTES;

/// The most bytes of a file one [`PersonalCommand::UploadPart`] brings. Less
/// than an answer brings: a phone sends more slowly than it receives, and the
/// backend waits a minute for the next part.
pub const MAX_UPLOAD_PART_BYTES: usize = 1024 * 1024;
/// The largest part as a command: in base64, beside what names it.
const MAX_PART_COMMAND_BYTES: usize = MAX_UPLOAD_PART_BYTES.div_ceil(3) * 4 + 1024;

/// The largest answer: a page of the workspace.
pub const MAX_PERSONAL_ANSWER_BYTES: usize = MAX_TEAM_PAGE_BYTES;

/// The most bytes of a file one answer brings, however many a phone asks for:
/// in base64, with the file's own description, they fit one answer.
pub const MAX_FILE_PART_BYTES: u32 = 2 * 1024 * 1024;
const _: () =
    assert!((MAX_FILE_PART_BYTES as usize).div_ceil(3) * 4 + 4 * 1024 <= MAX_PERSONAL_ANSWER_BYTES);

/// What the catalog says where this computer serves its agents' messages to
/// its phones.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubPersonal {
    /// The version its answers have ([`HUB_PERSONAL_VERSION`]).
    pub version: u16,
    /// It takes what the person chose or filled in for an agent's question
    /// (`answers` on [`PersonalCommand::Post`]). A computer from before says
    /// nothing, read as false, and the phone asks for its update before the
    /// person answers. Phones from before read the version alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answers: bool,
    /// The paired backend serves secret cards itself. No server route.
    #[serde(
        default,
        rename = "secretV1",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub secret_v1: bool,
    /// A phone may opt in to deadlines and early-end notices.
    #[serde(
        default,
        rename = "secretUntilV1",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub secret_until_v1: bool,
    /// A phone may ask which message is a newer version of which
    /// ([`PersonalQuery::Timeline`]'s `reads`, #4573). A computer from before
    /// refuses a question that names it.
    #[serde(
        default,
        rename = "messagesReplaceV1",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub messages_replace_v1: bool,
    /// The phone may search the person's direct conversations.
    #[serde(
        default,
        rename = "searchV1",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub search_v1: bool,
}

impl HubPersonal {
    /// What this build serves.
    pub const SERVED: Self = Self {
        version: HUB_PERSONAL_VERSION,
        answers: true,
        secret_v1: false,
        secret_until_v1: false,
        messages_replace_v1: true,
        search_v1: true,
    };

    /// Whether a phone of this build reads what it serves.
    pub const fn readable(&self) -> bool {
        self.version == HUB_PERSONAL_VERSION
    }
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
    /// The person's conversations of these kinds, the newest message first.
    Recent {
        kinds: Vec<PersonalKind>,
        limit: u32,
        /// The `next` of the page before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<RecentAfter>,
    },
    /// An empty list of kinds would search every kind on the backend.
    Search {
        text: String,
        kinds: [PersonalKind; 1],
        limit: u32,
    },
    /// The messages of one conversation.
    Timeline {
        conversation: String,
        range: PersonalRange,
        limit: u32,
        /// What the phone reads of a message beyond what every backend sends,
        /// by the names the backend lists. The hub reads nothing in it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reads: Vec<String>,
    },
    /// The bytes of a file that the message `seq` carries, from `offset` on.
    File {
        conversation: String,
        seq: u64,
        attachment: String,
        offset: u64,
        /// At most [`MAX_FILE_PART_BYTES`] come, whatever it says.
        limit: u32,
    },
}

/// The kinds of conversation a phone lists.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalKind {
    /// With one agent.
    Dm,
}

/// Where a page of the list ended.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecentAfter {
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
        /// The files it carries, by the ids their uploads gave.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<String>,
        /// The message it answers or refers to, and optionally what the person
        /// chose or filled in for that message's question. Without a value,
        /// the post replies in words to that message (#4837). The backend
        /// checks it against the message; the hub reads nothing in it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<PersonalAnswers>,
    },
    /// Everything up to `seq` was read.
    MarkRead { conversation: String, seq: u64 },
    /// Begin to send a file for an answer in this conversation. Begun again
    /// under the same `client_id`, it takes the place of the one before.
    UploadBegin {
        conversation: String,
        name: String,
        client_id: String,
        bytes: u64,
        sha256: String,
    },
    /// The bytes from `offset`, in base64, at most [`MAX_UPLOAD_PART_BYTES`].
    UploadPart {
        upload: String,
        offset: u64,
        data: String,
    },
    /// All of it is there: keep the file.
    UploadEnd { upload: String },
    /// Let go of one that will not end.
    UploadCancel { upload: String },
}

/// The message an answer answers (#2651), as the backend's own post takes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonalAnswers {
    pub seq: u64,
    /// What was chosen or filled in for its question, or none when the post
    /// replies in words to that message (#4837).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<PersonalAnswerValue>,
}

/// What the person chose or filled in. A phone never says a secret was given:
/// only the backend that holds one says so (#2843). Any other kind is refused.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PersonalAnswerValue {
    Select { option_ids: Vec<String> },
    Fields { values: Vec<PersonalFieldValue> },
}

/// One field as the person filled it in.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PersonalFieldValue {
    pub id: String,
    pub value: String,
}

impl PersonalCommand {
    /// The longest this command may be: only a part of a file is long.
    const fn limit(&self) -> usize {
        match self {
            Self::UploadPart { .. } => MAX_PART_COMMAND_BYTES,
            _ => MAX_PERSONAL_ASK_BYTES,
        }
    }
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
    /// The upload a part or an end names is none that is coming in: it waited
    /// too long, or the backend started again. The phone begins it again.
    UploadLost,
    /// The person has not allowed this phone to answer for them yet, which they
    /// do in the app on the computer.
    PhoneNotAllowed,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_kinds: Option<Vec<String>>,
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
            private_kinds: None,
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
/// When it is longer than such a command may be.
pub fn encode_command(command: &PersonalCommand) -> Result<Vec<u8>, FrameError> {
    frame::encode(command, command.limit())
}

/// Hub side: the command a phone sent.
///
/// # Errors
/// When the frame is broken, the command is none this build knows, or it is
/// longer than such a command may be, which only its kind says.
pub fn read_command<R: Read>(reader: &mut R) -> Result<PersonalCommand, FrameError> {
    let bytes = frame::read_bytes(reader, MAX_PART_COMMAND_BYTES)?;
    let command: PersonalCommand = serde_json::from_slice(&bytes)
        .map_err(|_| FrameError::Malformed("Could not read the document"))?;
    let (length, limit) = (bytes.len(), command.limit());
    if length > limit {
        return Err(FrameError::OutOfRange { length, limit });
    }
    Ok(command)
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
pub fn read_answer<R: Read>(reader: &mut R) -> Result<HubPersonalAnswer, DocumentError> {
    DOCUMENT.read(reader, MAX_PERSONAL_ANSWER_BYTES)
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
pub fn read_watch_event<R: Read>(reader: &mut R) -> Result<HubPersonalWatchEvent, DocumentError> {
    DOCUMENT.read(reader, MAX_WATCH_EVENT_BYTES)
}

const DOCUMENT: Document = Document {
    name: "agents' messages",
    field: "hub_personal_version",
    version: HUB_PERSONAL_VERSION,
    unreadable: "Could not read what the agents said",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::HubCatalog;
    use crate::frame::MAX_HELLO_BYTES;
    use crate::hello::{HubRequest, encode_hello_for, read_hello};
    use serde_json::json;

    #[test]
    fn a_declined_folder_has_its_own_stage_and_no_reason() {
        let wire = json!({"stage":"folder_not_trusted","startFailedAtMs":123});
        let start: FailedStart = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(start).unwrap(), wire);
    }

    #[test]
    fn failed_start_is_optional_on_one_recent_item_and_never_contains_evidence() {
        let good = json!({"startFailedAtMs":123,"stage":"runtime_launch","reason":"agent_runtime_workspace_unavailable"});
        let mut odd = good.clone();
        odd["reason"] = json!("made up /home/private --token secret");
        let known: FailedStart = serde_json::from_value(good.clone()).unwrap();
        let unknown: FailedStart = serde_json::from_value(odd.clone()).unwrap();
        odd.as_object_mut().unwrap().remove("reason");
        let item = json!({"conversation":"one","failedStart":known});
        let old = json!({"conversation":"two"});
        let answer = HubPersonalAnswer::result(
            json!({"answer":{"answer":"recent","with":{"items":[item,old,{"conversation":"three","failedStart":unknown}]}}}),
        );
        let bytes = encode_answer(&answer).unwrap();
        let PersonalOutcome::Result(read) = read_answer(&mut bytes.as_slice()).unwrap().outcome
        else {
            panic!("expected a recent answer")
        };
        let items = &read["answer"]["with"]["items"];
        assert_eq!(items[0]["failedStart"], good);
        assert_eq!(items[1], old);
        assert_eq!(items[2]["failedStart"], odd);
        #[derive(Deserialize)]
        struct OldItem {
            conversation: String,
        }
        let mut newer = good.clone();
        newer["stage"] = json!("a_step_of_tomorrow");
        let newer: FailedStart = serde_json::from_value(newer).unwrap();
        assert_eq!(newer.stage, StartStage::Other);
        assert_eq!(newer.start_failed_at_ms, 123);
        let older: OldItem = serde_json::from_value(items[0].clone()).unwrap();
        assert_eq!(older.conversation, "one");
        for bad in [
            json!(null),
            json!(false),
            json!(0),
            json!(9_000_000_000_000_000u64),
        ] {
            let mut item = good.clone();
            item["startFailedAtMs"] = bad;
            assert!(serde_json::from_value::<FailedStart>(item).is_err());
        }
    }

    /// The length is read before the kind is known, so each command is held to
    /// its own limit once it is.
    #[test]
    fn only_a_part_of_a_file_may_be_long() {
        let part = PersonalCommand::UploadPart {
            upload: "0f".repeat(16),
            offset: u64::MAX,
            data: "A".repeat(MAX_UPLOAD_PART_BYTES.div_ceil(3) * 4),
        };
        let framed = encode_command(&part).unwrap();
        assert_eq!(read_command(&mut framed.as_slice()).unwrap(), part);

        let long = PersonalCommand::UploadEnd {
            upload: "0".repeat(MAX_PERSONAL_ASK_BYTES),
        };
        assert!(encode_command(&long).is_err());
        let framed = frame::encode(&long, MAX_PART_COMMAND_BYTES).unwrap();
        let refused = read_command(&mut framed.as_slice());
        assert!(
            matches!(refused, Err(FrameError::OutOfRange { limit, .. }) if limit == MAX_PERSONAL_ASK_BYTES),
            "{refused:?}"
        );
    }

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
            let refused = DocumentError::UnsupportedVersion {
                document: DOCUMENT.name,
                found,
            };
            assert_eq!(read_answer(&mut framed(answer).as_slice()), Err(refused));
        }
        let unread = read_answer(&mut framed(&json!({ "result": {} })).as_slice());
        assert!(matches!(unread, Err(DocumentError::Frame(_))), "{unread:?}");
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
                attachments: vec!["a".repeat(128); 10],
                answers: None,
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
        assert!(catalog.personal.unwrap().search_v1);
        let mut earlier = vector["catalog"]["personal"].clone();
        earlier.as_object_mut().unwrap().remove("searchV1");
        let older: HubPersonal = serde_json::from_value(earlier.clone()).unwrap();
        assert!(older.readable() && !older.search_v1);
        assert_eq!(serde_json::to_value(older).unwrap(), earlier);
        // A computer from before answers says only its version.
        let before: HubCatalog =
            serde_json::from_value(vector["catalog_before_answers"].clone()).unwrap();
        let served = before.personal.expect("served");
        assert!(served.readable() && !served.answers, "{served:?}");
        assert_eq!(
            serde_json::to_value(&before).unwrap(),
            vector["catalog_before_answers"]
        );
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

    /// A hub that predates word-only replies refuses `{ "seq": 7 }` whole
    /// instead of dropping `answers` and posting a plain message (#4837).
    #[test]
    fn an_older_hub_refuses_a_targeted_reply_whole() {
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct OlderAnswers {
            #[allow(dead_code)]
            seq: u64,
            #[allow(dead_code)]
            value: PersonalAnswerValue,
        }
        #[derive(Debug, Deserialize)]
        #[serde(
            tag = "do",
            rename_all = "snake_case",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum OlderCommand {
            Post {
                #[allow(dead_code)]
                conversation: String,
                #[allow(dead_code)]
                body: String,
                #[allow(dead_code)]
                client_id: String,
                #[serde(default)]
                #[allow(dead_code)]
                answers: Option<OlderAnswers>,
            },
        }
        let reply = PersonalCommand::Post {
            conversation: "cnv-0b".into(),
            body: "Yes, that one.".into(),
            client_id: "c-ans-6".into(),
            read_through: None,
            attachments: Vec::new(),
            answers: Some(PersonalAnswers {
                seq: 7,
                value: None,
            }),
        };
        let wire = serde_json::to_vec(&reply).unwrap();
        assert!(serde_json::from_slice::<OlderCommand>(&wire).is_err());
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
