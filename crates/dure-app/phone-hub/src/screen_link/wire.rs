//! What the hub's host and the desktop's screen say to each other.
//!
//! Every message is one [`dure_hub_protocol::frame`] envelope. The screen
//! dials and speaks first on every stream. One **control** stream carries what
//! the screen publishes and what the hub tells it; its being open is the
//! screen's presence. Each thing a phone asks that the screen must answer gets
//! a **request** stream of its own, so a large file or a terminal that stays
//! open holds up nothing else.
//!
//! Adding is compatible: either side ignores a control message it does not
//! know, and the hub asks only for a kind the screen's hello says it serves. A
//! change an older peer would misread takes another [`VERSION`] and another
//! feature in `phone_hub.status`.

use crate::alerts::AlertRules;
use crate::box_access::BoxAccess;
use crate::folder_questions::AnsweringPhone;
use crate::host::ListedBox;
use crate::layout::SidebarLayout;
use crate::terminal_width::Snapshot;
use dure_hub_protocol::attach::Failure;
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::folder_question::{FolderAnswer, HubFolderQuestion};
use dure_hub_protocol::frame::{self, FrameError, MAX_CATALOG_BYTES, MAX_HELLO_BYTES};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::offer::HostMachine;
use dure_hub_protocol::session_file::MAX_FILE_FRAME_BYTES;
use dure_hub_protocol::ssh_key_ask::{HubSshKeyAsk, SshKeyAnswer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

pub const VERSION: u16 = 1;

/// One control message, either way. A layout is the largest.
pub const MAX_CONTROL_BYTES: usize = MAX_CATALOG_BYTES;
/// The first frame on a request stream. What a phone asks arrived in a hello
/// of at most `MAX_HELLO_BYTES`.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// What a hub that predates saving pastes itself (#1779, 0.2.139 and before)
/// asks the screen for an older phone's file. This screen only refuses it
/// (`screen::refuse_older_session_file`), with what to do.
pub const OLDER_SESSION_FILE: &str = "session-file";
/// The most such a hub sends for it: the file's frame and the question
/// around it.
pub const MAX_OLDER_SESSION_FILE_BYTES: usize = MAX_FILE_FRAME_BYTES + MAX_REQUEST_BYTES;
/// The answer to a [`ChatRequest`]: a page of a conversation.
pub const MAX_CHAT_ANSWER_BYTES: usize = MAX_CATALOG_BYTES;

/// The kinds that are not a round trip. A round trip is served under its
/// [`RoundTrip::PREFIX`](crate::roundtrip::RoundTrip::PREFIX).
pub const REMOTE_ATTACH: &str = "remote-attach";
/// A picture pasted into a terminal on a remote box (#1779): the screen
/// reaches the box and the box saves it.
pub const REMOTE_PASTE: &str = "remote-paste";
pub const CHAT_REQUEST: &str = "chat-request";
pub const CHAT_WATCH: &str = "chat-watch";
/// What agents on a server say to the person, read or answered there (#2824).
pub const SERVER_MESSAGES: &str = "server-messages";
pub const SERVER_MESSAGES_WATCH: &str = "server-messages-watch";
/// No stream of its own: a [`SERVER_MESSAGES`] question may say what the phone
/// reads of a message (`reads`). An app that doesn't list it refuses one that
/// does.
pub const SERVER_MESSAGES_READS: &str = "server-messages-reads";
/// No stream of its own: the app checks `conversations.ask.v1` before sending
/// a post with `answers` to a server (#4837). An app that doesn't list it
/// could otherwise forward `answers` to an older server that silently drops it.
pub const SERVER_MESSAGES_ANSWERS: &str = "server-messages-answers";
/// A phone's answer to a server key that waits on the person.
pub const SSH_KEY_ANSWER: &str = "ssh-key-answer";
/// A phone's answer to whether a provider may trust a folder.
pub const FOLDER_ANSWER: &str = "folder-answer";

/// The first frame on every stream, from the screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamHello {
    pub screen_link_version: u16,
    #[serde(flatten)]
    pub stream: Stream,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stream", rename_all = "snake_case")]
pub enum Stream {
    Control {
        /// The app channel, which must be the one the hub's home belongs to.
        channel: String,
        /// The backend generation the app read this socket's address from.
        generation: String,
        /// The kinds this screen answers.
        serves: Vec<String>,
    },
    Request {
        /// The attachment the stream belongs to ([`Greeting::Welcome`]).
        attach_id: String,
        /// The stream the hub asked for ([`ToScreen::Open`]).
        stream_id: String,
    },
}

/// The hub's answer to a control hello. A request stream has none: the hub
/// writes its request, or closes a stream it did not ask for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Greeting {
    Welcome {
        screen_link_version: u16,
        attach_id: String,
    },
    /// The stream closes after it.
    Refused { code: Refusal },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The hello names another backend generation: read the status again.
    GenerationMismatch,
    /// The hub's home belongs to another app channel.
    NotOwner,
    /// The hub is shutting down.
    NotHosting,
    /// The hub does not speak this version.
    VersionUnsupported,
    /// A refusal a later hub gives.
    #[serde(other)]
    Unknown,
}

/// A control message from the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromScreen {
    /// The sidebar as the main window published it. Replaces the hub's whole.
    /// A screen whose window has published nothing yet sends none.
    Layout {
        layout: SidebarLayout,
        /// How the hub reaches the layout's remote boxes itself once this
        /// screen is gone. Whole, as the layout is: a box that is not here is
        /// one the hub may not reach. A screen before it sends none, and a
        /// hub before it reads the layout alone.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::box_access::readable"
        )]
        box_access: Vec<BoxAccess>,
    },
    /// Where a phone may start an agent. Replaces the hub's whole.
    LaunchOffer { offer: HubLaunchOffer },
    /// The person's alert rules, for the alerts the hub raises itself.
    /// Replaces the hub's whole. Sent only to a hub whose status lists
    /// `alerts.v1`; a hub before it reads it as [`FromScreen::Unknown`].
    AlertRules { rules: AlertRules },
    /// Every server key that waits on the person, as the app built them from
    /// its own files. Replaces the hub's whole. A hub before it reads it as
    /// [`FromScreen::Unknown`].
    SshKeyAsks { asks: Vec<HubSshKeyAsk> },
    /// Every start that waits for the person to trust its folder. As for
    /// [`FromScreen::SshKeyAsks`].
    FolderQuestions {
        questions: Vec<HubFolderQuestion>,
        /// Those that wait on a server. A hub before them reads the others
        /// alone, and shows no phone a server's folder as the computer's.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        on_servers: Vec<HubFolderQuestion>,
    },
    /// The answer to [`ToScreen::RemoteRowsAsk`] ([`FromScreen::listed`]).
    RemoteRows {
        id: String,
        #[serde(flatten)]
        rows: RemoteRows,
        /// The account the screen read the rows as (#2247). A screen before
        /// it names none, and a hub before it reads the rows alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<HostMachine>,
    },
    /// A message a later screen sends. Ignored.
    #[serde(other)]
    Unknown,
}

/// One remote box's sessions, or why they could not be read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRows {
    Rows(Vec<HubCatalogEntry>),
    Detail(String),
}

impl FromScreen {
    /// The screen's answer `id` for one remote box: what it listed, or why
    /// it could not.
    #[must_use]
    pub fn listed(id: String, listed: Result<ListedBox, String>) -> Self {
        let (rows, account) = match listed {
            Ok(ListedBox { rows, account }) => (RemoteRows::Rows(rows), account),
            Err(detail) => (RemoteRows::Detail(detail), None),
        };
        Self::RemoteRows { id, rows, account }
    }
}

impl RemoteRows {
    /// The box as the screen listed it, read as `account`, or why not.
    pub(super) fn read_as(self, account: Option<HostMachine>) -> Result<ListedBox, String> {
        match self {
            Self::Rows(rows) => Ok(ListedBox { rows, account }),
            Self::Detail(detail) => Err(detail),
        }
    }
}

/// A control message from the hub.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToScreen {
    /// The phones' terminal widths: on attach, and on each change.
    TerminalWidths { snapshot: Snapshot },
    /// List one remote box for a phone's catalog.
    RemoteRowsAsk {
        id: String,
        /// The box's id in the screen's layout, which reaches it.
        host_id: String,
        within_ms: u64,
    },
    /// Dial a request stream for `serves` and name it `stream_id`.
    Open { stream_id: String, serves: String },
    /// The hub lets go of this screen. The stream closes after it.
    Detached { reason: Detached },
    /// A message a later hub sends. Ignored.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detached {
    /// A newer screen of the same channel attached.
    Replaced,
    /// The hub is closing.
    Closing,
    #[serde(other)]
    Unknown,
}

/// The first frame on a round trip's request stream. After it the screen
/// writes one frame: the kind's answer, in the codec the phone reads it with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoundTripRequest<Q> {
    /// How long the screen has. The hub answers the phone itself after it.
    pub answer_within_ms: u64,
    /// The question, as the main window gets it.
    pub request: Q,
}

/// The first frame on a [`REMOTE_ATTACH`] stream. The screen answers with one
/// [`RemoteAttachAnswer`]. After `opened`, both sides copy the remote
/// gateway's Hmux frames until either closes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAttachRequest {
    pub host_id: String,
    pub writable: bool,
    pub within_ms: u64,
}

/// A [`REMOTE_PASTE`] question: the box by its id in the screen's layout,
/// the session as the phone named it, and the picture's header. The screen
/// names the session's exact fence from the box's rows it keeps. The picture
/// follows as one raw frame (`prompt_image::write_image`). The answer is one
/// `SessionFileResult`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePasteRequest {
    pub host_id: String,
    pub target: crate::session_file::PasteTarget,
    pub image: dure_hub_protocol::prompt_image::PromptImageHeader,
    pub within_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RemoteAttachAnswer {
    Opened,
    Refused {
        /// Required by older hubs. New screens discard the diagnostic and
        /// leave this empty so no SSH address or key path crosses the link.
        detail: String,
        /// Older screens send none. Ignore a later code without losing the refusal.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_failure"
        )]
        code: Option<Failure>,
    },
}

fn known_failure<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Failure>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if !value.is_string() {
        return Ok(None);
    }
    Ok(Failure::deserialize(value)
        .ok()
        .filter(|code| *code != Failure::Unknown))
}

/// The first frame on a [`CHAT_REQUEST`] stream: one request to a backend the
/// screen reaches. The screen answers with one [`ChatAnswer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub profile_id: String,
    pub operation: String,
    pub body: Value,
    pub within_ms: u64,
    /// The person's mark on a phone's message (#2239), which the screen hands
    /// its transport with the request. An older screen ignores it, and the
    /// message reaches the backend unmarked; an older hub sends none. A mark
    /// this build doesn't know reads as none, so the frame still carries
    /// the message.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_input_origin"
    )]
    pub input_origin: Option<dure_app::AgentInputOriginV1>,
    /// Ask for the selection only if the remote backend advertises it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selection: bool,
}

fn known_input_origin<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<dure_app::AgentInputOriginV1>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// The first frame on a [`CHAT_WATCH`] stream. The screen answers with one
/// [`ChatAnswer`], whose result is null once it is subscribed, and then with
/// one [`ChatChanged`] per change until it closes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatWatchRequest {
    pub profile_id: String,
    pub body: Value,
    pub within_ms: u64,
}

/// The first frame on a [`SERVER_MESSAGES`] stream: one request about the
/// messages the server `host_id` keeps. The screen knows which backend that is,
/// and what may go there. It answers with one [`ChatAnswer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerMessagesRequest {
    pub host_id: String,
    pub operation: String,
    pub body: Value,
    pub within_ms: u64,
}

/// The first frame on a [`SERVER_MESSAGES_WATCH`] stream, answered as a
/// [`ChatWatchRequest`] is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerMessagesWatchRequest {
    pub host_id: String,
    pub within_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatAnswer {
    Result { result: Value },
    Failed { code: String, message: String },
}

/// The conversation changed: the phone reads it again. No text rides a watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "changed")]
pub struct ChatChanged {}

/// The first frame on an [`SSH_KEY_ANSWER`] stream. The screen answers with
/// one `ssh_key_ask::HubSshKeyAnswerResult`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshKeyAnswerRequest {
    pub answer: SshKeyAnswer,
    pub within_ms: u64,
}

/// The first frame on a [`FOLDER_ANSWER`] stream. The screen answers with one
/// `folder_question::HubFolderAnswerResult`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderAnswerRequest {
    pub answer: FolderAnswer,
    /// The paired phone it came from, as the hub knows it.
    pub phone: AnsweringPhone,
    pub within_ms: u64,
}

/// Why a hello was not read.
#[derive(Debug, PartialEq, Eq)]
pub enum HelloError {
    Frame(FrameError),
    UnsupportedVersion(u16),
}

pub fn encode_hello(stream: Stream) -> Result<Vec<u8>, FrameError> {
    let hello = StreamHello {
        screen_link_version: VERSION,
        stream,
    };
    frame::encode(&hello, MAX_HELLO_BYTES)
}

/// Read a hello. The version is read by itself first, so a version that
/// changed the rest is still told apart from a broken frame.
pub fn read_hello(reader: &mut impl Read) -> Result<Stream, HelloError> {
    #[derive(Deserialize)]
    struct Versioned {
        screen_link_version: u16,
    }
    let bytes = frame::read_bytes(reader, MAX_HELLO_BYTES).map_err(HelloError::Frame)?;
    let malformed = |_| HelloError::Frame(FrameError::Malformed("not a screen hello"));
    let versioned: Versioned = serde_json::from_slice(&bytes).map_err(malformed)?;
    if versioned.screen_link_version != VERSION {
        return Err(HelloError::UnsupportedVersion(
            versioned.screen_link_version,
        ));
    }
    let hello: StreamHello = serde_json::from_slice(&bytes).map_err(malformed)?;
    Ok(hello.stream)
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
