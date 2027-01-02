//! One chat-owned agent's conversation, read and driven from the phone (#562).
//!
//! # What this is
//!
//! A chat-owned (structured) agent has no terminal: the desktop's backend owns
//! its provider process and keeps its conversation as a timeline
//! (`agent_conversation.*`). The phone can ask for context counts, read the
//! timeline, send a message, interrupt the running turn or answer a pending
//! request. Only reading the timeline counts as viewing Chat. The
//! desktop hub asks its backend exactly what the desktop's own chat asks, so
//! neither the timeline nor the turn rules gain a second owner.
//!
//! # Why the phone names an agent, not a session
//!
//! A chat-owned agent is not an Hmux session, so the catalog lists it apart
//! from the sessions ([`HubChatSession`]) and the phone names it by the
//! `agent_id` that entry gave. The desktop only serves agents it listed.
//!
//! # What does not cross
//!
//! The privacy ruling of #359: tool inputs and outputs stay on the desktop.
//! A tool row carries its name and state only ([`AgentChatItem::Tool`]).
//! Reasoning, plans and provider evidence stay too, except what a failed
//! turn's provider reported about it: its error class, HTTP status and
//! required runtime version ([`AgentChatItem::TurnFailureCause`]), so the
//! phone can say why the turn failed, and which hooks the provider doesn't run
//! because nobody has approved them ([`AgentChatItem::SkippedHooks`]), by
//! event and kind of source and never by path or command. Context usage
//! crosses as two counts only ([`AgentChatContextUsage`]).
//!
//! What the person is asked crosses while it waits, because it cannot be
//! answered unseen: a question with its choices, and a permission request with
//! what it asks to run ([`AgentChatPendingKind::Permission`]), bounded, as a
//! terminal agent's does, and the files it changes ([`AgentChatFile`]), or a
//! connector to reconnect ([`AgentChatPendingKind::Reconnect`]).
//! None goes into a push payload or a log, and nothing of it stays once it
//! is answered.
//!
//! # Being told of a change
//!
//! While the phone shows the chat it holds one `AgentChatWatchV1` stream open
//! ([`HubAgentChatWatchEvent`]). The desktop subscribes to the conversation
//! the way its own chat does and writes [`crate::watch::WatchSignal::Changed`] when
//! it changes, at most once per coalescing window; the phone then reads the
//! newest page again, exactly as a poll would. The stream carries no
//! conversation text, so it adds nothing to what crosses. The phone keeps its
//! interval as the fallback, and only watches an agent whose catalog entry
//! says the desktop answers ([`HubChatSession::watch`]).
//!
//! # Why a separate version
//!
//! Like `conversation`, so a phone that meets a desktop speaking another
//! version of this document loses the chat only, not the session list. A
//! desktop that predates these requests reads them as
//! [`crate::hello::HubRequest::Unsupported`] and closes after the greeting; it
//! also never lists a [`HubChatSession`], so the phone asks only a desktop that
//! answers.

use crate::allow::AllowShown;
use crate::catalog::SessionPresentation;
use crate::conversation::{serialized_len, truncate_on_char_boundary};
use crate::frame::{self, FrameError};
use crate::versioned::{Document, DocumentError};
use crate::watch::{MAX_WATCH_EVENT_BYTES, WatchSignal};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;

/// The version this build speaks.
pub const HUB_AGENT_CHAT_VERSION: u16 = 1;

/// One timeline answer's limit, the transcript's.
pub const MAX_AGENT_CHAT_TIMELINE_BYTES: usize = crate::conversation::MAX_TRANSCRIPT_BYTES;

/// One action answer's limit. It never carries conversation text.
pub const MAX_AGENT_CHAT_ACTION_RESULT_BYTES: usize = 16 * 1024;

/// The most items one timeline answer carries, and the number an absent
/// `limit` asks for. The backend pages at most this many rows at a time.
pub const MAX_AGENT_CHAT_ITEMS: usize = 128;

/// The longest text one message carries. Longer text is cut on a character
/// boundary and the item says so.
pub const MAX_AGENT_CHAT_TEXT_BYTES: usize = crate::conversation::MAX_ENTRY_TEXT_BYTES;

/// The longest name, label or question one field carries.
pub const MAX_AGENT_CHAT_LABEL_BYTES: usize = 2 * 1024;

/// The most skipped hooks one row names; its count has them all.
pub const MAX_AGENT_CHAT_SKIPPED_HOOKS: usize = 20;

/// The number of full commit IDs the phone names in an address warning.
pub const MAX_AGENT_CHAT_ADDRESS_COMMITS: usize = 3;

/// The most queued messages one answer previews.
pub const MAX_AGENT_CHAT_QUEUED: usize = 32;

/// The longest identifier the phone may send: an action id becomes part of the
/// backend's turn and message ids, which are bounded at 160 bytes.
pub const MAX_AGENT_CHAT_ACTION_ID_BYTES: usize = 64;

/// The files a permission request lists at most.
pub const MAX_AGENT_CHAT_FILES: usize = 20;

/// UTF-8 bytes across a request. Even doubled by JSON escaping, 20 such
/// requests with 20 three-path files each leave over 512 KiB of the 4 MiB
/// timeline for other fields (see the frame test below).
pub const MAX_AGENT_CHAT_DIFF_BYTES: usize = 24 * 1024;

/// Room kept free for the fields around the items when they are fitted.
const FRAME_SLACK_BYTES: usize = 1024;

/// A chat-owned agent this desktop lists next to its sessions.
///
/// Rides in `HubCatalog::chat_sessions`, which an older phone ignores, so an
/// older phone never draws a row it cannot open.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubChatSession {
    /// The desktop's agent id. Every request about this agent names it.
    pub agent_id: String,
    /// The provider (`claude`, `codex`, `opencode`, `pi`).
    pub provider_id: String,
    /// The title the desktop's sidebar draws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<SessionPresentation>,
    /// The box that lists and serves the agent: this desktop's own.
    pub box_id: String,
    pub box_label: String,
    /// The remote box whose machine the agent runs on, when that is not this
    /// desktop (#2247). Where `HubCatalog::boxes` names that box's account,
    /// the phone takes the agent as that account's, as it takes the box's
    /// sessions. Absent for an agent on this desktop, and from older
    /// desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<String>,
    /// This desktop answers `AgentChatWatchV1` for this agent: the chat may be
    /// told when the conversation changes instead of only asking on an
    /// interval. Absent from older desktops, so a phone never opens a watch
    /// that would close without a word; an older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub watch: bool,
    /// This hub raises the agent's read mark (`MarkAgentReadV1`, #2056), as
    /// `HubCatalogEntry::mark_read` says for a session row. Absent from
    /// older hubs; an older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mark_read: bool,
}

/// The phone's answer to a pending request.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentChatAnswer {
    /// Allow or deny the tool, the two buttons of the desktop's card. Allow
    /// says what the phone showed; a computer takes it only with that, for a
    /// request it sent whole (`crate::allow`).
    Permission {
        allow: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<AllowShown>,
    },
    /// The answer to each question, by the question's id: the chosen labels
    /// joined with ", ", or the person's own words.
    Question { answers: BTreeMap<String, String> },
    /// The person reconnected the connector, as they say, or declined to. Only
    /// for an [`AgentChatPendingKind::Reconnect`], so a desktop that predates
    /// it is never sent one.
    Reconnect { reconnected: bool },
}

/// Dure's notice a message is, in the terms the phone words itself: what
/// became of a Chat lead's child Runs, who a message from an agent on
/// another backend is from, or a move to another account or provider.
/// Moves and every later kind carry a `summary`, one English sentence a
/// phone that doesn't know the kind can draw ([`Self::Other`]). Phones
/// predating account moves show the message alone and expect no summary
/// on the first two kinds.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentChatItemNotice {
    ChildResults {
        parts: Vec<AgentChatNoticePart>,
    },
    RemoteMessage {
        sender: AgentChatNoticeSender,
    },
    /// The conversation moved to another account, which continues the turn
    /// a stop ended (#2790): why, a `dure_app::AgentTurnFailureReasonV1`
    /// token. It names no account.
    AccountMove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<String>,
        summary: String,
    },
    /// A distinct kind so older phones show the summary naming the provider
    /// instead of ignoring the provider and saying "another account".
    ProviderMove {
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<String>,
        summary: String,
    },
    /// A kind the desktop or the phone doesn't know, by its summary alone.
    Other {
        summary: String,
    },
    /// A kind a later desktop sends without a summary.
    #[serde(other)]
    Unknown,
}

/// A notice the phone can't read as its kind, as a later desktop could send
/// one, reads as [`AgentChatItemNotice::Other`] with its summary, else as
/// [`AgentChatItemNotice::Unknown`]: the message it rides on still shows,
/// and the rest of the timeline with it.
fn lenient_notice<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AgentChatItemNotice>, D::Error> {
    let notice = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(notice.map(|notice| {
        let summary = notice
            .get("summary")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        match (serde_json::from_value(notice), summary) {
            (Ok(AgentChatItemNotice::Unknown) | Err(_), Some(summary)) => {
                AgentChatItemNotice::Other { summary }
            }
            (Ok(notice), _) => notice,
            (Err(_), None) => AgentChatItemNotice::Unknown,
        }
    }))
}

/// One child Run's part: the name it was started under, and what became of
/// it, a `dure_app::ChildOutcomeV1` token.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatNoticePart {
    pub name: String,
    pub outcome: String,
}

/// Who a remote message is from: the backend's own label, and the agent on
/// another backend its link read, when it read one. A relayed sender is a
/// claim, by label alone.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatNoticeSender {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<AgentChatNoticeRemote>,
}

/// An agent on another backend: this computer's profile of it, and the
/// agent's ID and Run name there.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatNoticeRemote {
    pub profile_id: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Who said it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatRole {
    User,
    Agent,
}

/// Where one tool call is.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatToolState {
    Running,
    Completed,
    Failed,
    Canceled,
    #[serde(other)]
    Unknown,
}

/// A turn or the agent's session ended other than by completing.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatStatus {
    TurnFailed,
    TurnCanceled,
    SessionFailed,
    SessionExited,
    #[serde(other)]
    Unknown,
}

/// One row of the conversation, oldest first in an answer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentChatItem {
    Message {
        /// The timeline position. Pass the oldest one shown as `before` to
        /// read the page before it.
        sequence: u64,
        role: AgentChatRole,
        text: String,
        /// The text was longer than [`MAX_AGENT_CHAT_TEXT_BYTES`] and was cut.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
        /// A person's message the agent has and has not taken up yet: work of
        /// its own, such as a background task's report or a long tool call,
        /// runs ahead of it. Only the newest page says so; a page read with
        /// `before` and rows a phone kept from an earlier answer do not.
        /// Absent from older desktops, and an older phone ignores it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        held: bool,
        /// The id a person's message was sent under. A
        /// [`Self::ConversationSummary`] of the same id whose command is this
        /// message stands in for it, so the phone draws the row instead, as
        /// the desktop does (`summarizedPrompt` in
        /// `cli/lib/contracts/conversation-summary.mjs`). Absent from older
        /// desktops, and an older phone ignores it and shows the message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_message_id: Option<String>,
        /// Dure's notice this message is (#2012, #1799): the phone draws
        /// the desktop's notice row for it, never the person's message.
        /// Absent from older desktops, and an older phone ignores it and
        /// shows the message as it did.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "lenient_notice"
        )]
        notice: Option<AgentChatItemNotice>,
    },
    /// A tool call, by name and state only.
    Tool {
        sequence: u64,
        name: String,
        state: AgentChatToolState,
    },
    Status {
        sequence: u64,
        state: AgentChatStatus,
        /// Why the turn failed: a `dure_app::AgentTurnFailureReasonV1` token,
        /// such as `rate_limit`, which the phone words with the desktop's own
        /// sentence for it (`src/lib/agents/chat/turnFailureReason.ts`).
        /// Absent for any other state and from older desktops; an older phone
        /// ignores it and says only that the turn failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The id of the prompt whose turn ended here. A failed turn's
        /// [`Self::TurnFailureCause`] and its provider's words
        /// ([`Self::Error`]) carry the same id. Absent from older desktops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_message_id: Option<String>,
    },
    Error {
        sequence: u64,
        message: String,
        /// What the error is, such as `provider_assistant_error`: the
        /// provider's own words about a failed turn
        /// (`dure_app::AGENT_PROVIDER_ERROR_CODE_V1`), which a phone that
        /// knows the turn's reason shows beneath its sentence. Absent from
        /// older desktops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// The id of the prompt it happened in. Absent from older desktops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_message_id: Option<String>,
    },
    /// What the provider itself reported about a failed turn
    /// (`dure_app::AgentTurnFailureCauseV1`): its class for the failure and
    /// the HTTP status of the request that failed, each absent when it gave
    /// none, and the runtime version it required when it refused the model
    /// for the one Dure pinned. Nothing of the conversation is in it. It
    /// comes before the turn's [`Self::Status`] of the same
    /// `client_message_id`, which a phone words by it. An older phone reads
    /// it as [`Self::Unknown`] and leaves it out.
    TurnFailureCause {
        sequence: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        required_runtime_version: Option<String>,
    },
    /// Where the agent's provider summarized the conversation to go on with
    /// less of it (`dure_app::AgentConversationSummaryV1`): one folded row,
    /// which nobody said. An older phone reads it as [`Self::Unknown`] and
    /// leaves it out.
    ConversationSummary {
        sequence: u64,
        /// The summary as Markdown; empty when the provider kept it to itself.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        /// The text was longer than [`MAX_AGENT_CHAT_TEXT_BYTES`] and was cut.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
        /// The provider summarized by itself, as the conversation outgrew
        /// what its model reads.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        automatic: bool,
        /// The command the person typed for it, such as `/compact`. The row
        /// stands in for that message: the user message of the same
        /// `client_message_id` whose text is this command.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        /// The id of the prompt it happened in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_message_id: Option<String>,
        /// When the provider recorded it, in Unix milliseconds; absent when
        /// it recorded no time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at_ms: Option<u64>,
    },
    /// The hooks the agent's provider doesn't run from here on, because nobody
    /// has approved them (`dure_app::AgentSkippedHooksV1`). The newest row says
    /// what is true now, and one with a `count` of 0 that there are none any
    /// more, so the phone draws only the newest, and nothing for that one. An
    /// older phone reads it as [`Self::Unknown`] and leaves it out.
    SkippedHooks {
        sequence: u64,
        count: u64,
        /// The first of them; `count` has them all.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hooks: Vec<AgentChatSkippedHook>,
    },
    /// Where a cloud agent's turn left its changes
    /// (`dure_app::AgentCloudResultV1`, `AgentCloudChangesWaitingV1`). While
    /// they wait in the cloud, the person may ask the agent to push them. Sent
    /// only to a phone that says it draws them
    /// ([`crate::hello::HubHello::shows_cloud_changes`]).
    CloudChanges {
        sequence: u64,
        place: AgentChatChangesPlace,
        branch: String,
        /// Who would see that branch, while the changes wait.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen_by: Option<AgentChatBranchSeenBy>,
        /// A finding about this result, never the address itself.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "AgentChatAddressWarning::read"
        )]
        address_warning: Option<AgentChatAddressWarning>,
    },
    /// The person deleted the message `client_message_id`
    /// (`dure_app::AgentDeletedMessageV1`). The row draws nothing of its own:
    /// the phone says in that message's place that it was deleted, also
    /// where it read the message's words before. The message itself crosses
    /// to every phone as the person's, with an empty `text`, and this row
    /// right after it with the same `sequence`. Sent only to a phone that
    /// says it draws it
    /// ([`crate::hello::HubHello::shows_deleted_messages`]).
    MessageDeleted {
        sequence: u64,
        client_message_id: String,
        /// The row stands where Dure had said that nobody knows whether the
        /// agent has the message: a turn that failed for that still says so.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unconfirmed: bool,
    },
    /// A kind of row a later build sends.
    #[serde(other)]
    Unknown,
}

/// Where the changes of a cloud agent's turn are.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatChangesPlace {
    /// Only in the cloud: the agent did not push them.
    Waiting,
    /// In the project's branch.
    Here,
    /// The four below as `dure_app::AgentCloudResultStateV1` has them.
    NotFetched,
    Different,
    CheckedOut,
    OwnCommits,
    /// A place a later build knows.
    #[serde(other)]
    Unknown,
}

/// Who sees a branch pushed to the project's repository.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatBranchSeenBy {
    Private,
    Internal,
    Public,
    /// Dure could not tell, or a word a later build knows.
    #[serde(other)]
    Unknown,
}

/// The count includes commits beyond the three named on the phone. Keep the
/// fields private so only checked IDs can enter the timeline's byte budget.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AgentChatAddressWarning {
    repository: AgentChatBranchSeenBy,
    count: u64,
    commits: Vec<String>,
}

impl AgentChatAddressWarning {
    /// Check the whole finding before keeping just the IDs the phone shows.
    #[must_use]
    pub fn new(
        repository: AgentChatBranchSeenBy,
        count: u64,
        mut commits: Vec<String>,
    ) -> Option<Self> {
        if repository == AgentChatBranchSeenBy::Private
            || count > (1 << 53) - 1 // Largest safe integer in the WebView.
            || commits.is_empty()
            || commits.len() as u64 > count
            || commits.iter().any(|id| {
                !matches!(id.len(), 40 | 64) || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return None;
        }
        commits.truncate(MAX_AGENT_CHAT_ADDRESS_COMMITS);
        Some(Self {
            repository,
            count,
            commits,
        })
    }

    /// Read the optional field in isolation. A malformed finding must neither
    /// hide the branch nor put the rejected value in a protocol error.
    fn read<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Self>, D::Error> {
        #[derive(Deserialize)]
        struct Finding {
            repository: AgentChatBranchSeenBy,
            count: u64,
            commits: Vec<String>,
        }
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(serde_json::from_value::<Finding>(value)
            .ok()
            .and_then(|finding| Self::new(finding.repository, finding.count, finding.commits)))
    }
}

/// One hook the provider skips, in the fixed words of
/// `dure_app::AgentSkippedHookV1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatSkippedHook {
    /// The event it runs on, such as `Stop`.
    pub event: String,
    /// `project`, `user`, `plugin` or `other`.
    pub source: String,
    /// `new` or `changed`.
    pub reason: String,
}

impl AgentChatItem {
    /// The timeline position, absent for a row this build cannot read.
    #[must_use]
    pub fn sequence(&self) -> Option<u64> {
        match self {
            Self::Message { sequence, .. }
            | Self::Tool { sequence, .. }
            | Self::Status { sequence, .. }
            | Self::Error { sequence, .. }
            | Self::TurnFailureCause { sequence, .. }
            | Self::ConversationSummary { sequence, .. }
            | Self::SkippedHooks { sequence, .. }
            | Self::CloudChanges { sequence, .. }
            | Self::MessageDeleted { sequence, .. } => Some(*sequence),
            Self::Unknown => None,
        }
    }
}

/// The turn that is running. Name it to interrupt it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatTurn {
    pub turn_id: String,
    /// The agent has not taken up the turn's own message yet
    /// ([`AgentChatItem::Message`]'s `held`), even when that message is above
    /// the page: nothing is responding to it yet. Absent from older desktops,
    /// and an older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// The agent's provider has no Stop and refuses each, so the phone offers
    /// none (#4082). Absent where it has one and from older desktops, and an
    /// older phone ignores it: both show Stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cannot_stop: bool,
}

/// The conversation's latest turn failed, and nothing has started since. A
/// phone offers what to do next on this failure only, as the desktop does on
/// its latest one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatLatestFailure {
    /// The failed turn's [`AgentChatItem::Status`].
    pub sequence: u64,
    /// The person's message that opened the failed turn, whole, which the
    /// phone may send again (`dure_app::AgentTimelineFailureV1::user_input`).
    /// Absent when the turn had none, when the page does not show that the
    /// turn, as the phone shows it, holds nothing else, such as work the
    /// agent had begun (`dure_app::failed_turn_only_message`), while anything
    /// waits in the queue, or when it is too long to cross whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_input: Option<String>,
}

/// One choice of a question.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One question the agent asks the person.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatQuestion {
    /// The key of this question's answer in [`AgentChatAnswer::Question`].
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default)]
    pub options: Vec<AgentChatOption>,
    #[serde(default)]
    pub multi_select: bool,
    /// The person may answer in their own words.
    #[serde(default)]
    pub allow_other: bool,
    /// The answer is a secret: do not echo it.
    #[serde(default)]
    pub is_secret: bool,
}

/// What a request does to one file.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatFileChange {
    Add,
    Update,
    Delete,
    #[serde(other)]
    Unknown,
}

/// A file a request changes (#2569). The computer says where it is, with links
/// followed, and has made every character of its paths visible.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatFile {
    pub path: String,
    pub change: AgentChatFileChange,
    /// The file's complete change. Only for a phone that shows Chat diffs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// Where the file is moved to, with links followed when they lead outside
    /// the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
    /// Where the path leads, when a link in it leads somewhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// It is, or ends up, outside the workspace, or the computer cannot tell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside_workspace: bool,
}

impl fmt::Debug for AgentChatFile {
    /// A path is the person's own: diagnostics leave it out.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentChatFile")
            .field("change", &self.change)
            .field("outside_workspace", &self.outside_workspace)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentChatPendingKind {
    /// The agent asks to run a tool.
    Permission {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        /// What it asks to run, bounded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        /// The names and the summary say everything the person would allow, as
        /// the provider gave it. It cannot be seen in the text itself, so a
        /// phone offers Allow only with it. A computer that predates it never
        /// says it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole: bool,
        /// How long Allow holds, such as `turn`. Without it, for this once. A
        /// phone offers no Allow for a scope it does not know.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_scope: Option<String>,
        /// The files it changes, those outside the workspace first, up to
        /// [`MAX_AGENT_CHAT_FILES`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<AgentChatFile>,
        /// How many more files it changes. All of them are in the workspace
        /// when the request is `whole` or `whole_with_files`.
        #[serde(default, skip_serializing_if = "is_zero")]
        more_files: u32,
        /// `whole`, once the card shows all diffs (#2596), or on an older
        /// card, the files outside the workspace, each of them in
        /// `files`. A phone offers Allow with it only when its card shows
        /// them, and says so ([`AllowShown::files`]). Never with `whole`, so a
        /// phone that predates it offers no Allow, and only for an Allow that
        /// holds for this once.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole_with_files: bool,
    },
    Question {
        questions: Vec<AgentChatQuestion>,
    },
    /// The provider asks the person to reconnect a connector on a page of its
    /// own. A phone that predates it reads [`Self::Unknown`].
    Reconnect {
        connector: String,
        /// Why it is needed, in the provider's words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// The page, whole, from outside Dure. A phone shows its host and
        /// opens it only on `https` and when the person asks to.
        url: String,
    },
    /// A kind of request a later build sends. Answer it on the desktop.
    #[serde(other)]
    Unknown,
}

impl fmt::Debug for AgentChatPendingKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // A command can carry secrets; diagnostics name only its size.
            Self::Permission {
                tool_name,
                display_name,
                summary,
                whole,
                allow_scope,
                files,
                more_files,
                whole_with_files,
            } => formatter
                .debug_struct("Permission")
                .field("tool_name", tool_name)
                .field("display_name", display_name)
                .field("summary_len", &summary.as_ref().map(String::len))
                .field("whole", whole)
                .field("allow_scope", allow_scope)
                .field("files", files)
                .field("more_files", more_files)
                .field("whole_with_files", whole_with_files)
                .finish(),
            Self::Question { questions } => formatter
                .debug_struct("Question")
                .field("questions", questions)
                .finish(),
            Self::Reconnect {
                connector,
                message,
                url,
            } => formatter
                .debug_struct("Reconnect")
                .field("connector", connector)
                .field("message_len", &message.as_ref().map(String::len))
                .field("url_len", &url.len())
                .finish(),
            Self::Unknown => formatter.write_str("Unknown"),
        }
    }
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// A request waiting for the person.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatPending {
    /// Name it to answer this request.
    pub request_id: String,
    #[serde(flatten)]
    pub kind: AgentChatPendingKind,
}

/// A message waiting for the running turn to end.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatQueued {
    pub preview: String,
    /// Dure's notice this queued input is (such as a message from a remote
    /// agent, #2340). Absent for the person's own queued input and from older
    /// desktops; an older phone ignores it and shows `preview`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<AgentChatItemNotice>,
}

/// The provider's last reading of this conversation's context window.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatContextUsage {
    pub used_tokens: u64,
    pub capacity_tokens: u64,
}

// A malformed advisory field must not make the timeline unreadable.
fn lenient_context<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AgentChatContextUsage>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(deserializer)?).ok())
}

/// A successful Details reply carries only the provider and its counts.
/// A refusal never includes backend text.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum AgentChatContext {
    Reading {
        provider_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "lenient_context"
        )]
        context_usage: Option<AgentChatContextUsage>,
    },
    Refused {
        code: AgentChatRefusal,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentChatContextResult {
    pub hub_agent_chat_version: u16,
    #[serde(flatten)]
    pub context: AgentChatContext,
}

/// What the timeline shows now.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentChatTimeline {
    /// The scope of pending request ids. Older hubs omit this, so their
    /// timelines cannot authorize answers from a Chat alert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_session_id: Option<String>,
    pub provider_id: String,
    /// Only on a fresh tail. Absent from older computers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_context"
    )]
    pub context_usage: Option<AgentChatContextUsage>,
    /// Oldest first.
    #[serde(default)]
    pub items: Vec<AgentChatItem>,
    /// Older rows exist: pass this as `before` to read them. Absent when the
    /// items start at the beginning of what the desktop holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older: Option<u64>,
    /// The desktop holds the conversation from its beginning.
    #[serde(default)]
    pub history_complete: bool,
    /// The newest timeline position. It moves whenever a row is added, so a
    /// client can tell that nothing changed.
    pub latest: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<AgentChatTurn>,
    /// Absent while the failure's row is not on this page, and from older
    /// desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_failure: Option<AgentChatLatestFailure>,
    /// What the agent is writing in the running turn, before it is a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_text: Option<String>,
    #[serde(default)]
    pub pending: Vec<AgentChatPending>,
    #[serde(default)]
    pub queued: Vec<AgentChatQueued>,
}

/// Why the desktop did not answer with a timeline, or did not act.
///
/// The screen branches on this; `detail` is for a person. A code a later
/// build adds reads as [`Self::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatRefusal {
    /// The agent still exists, but the alerted conversation was replaced.
    ConversationChanged,
    /// This desktop lists no such agent, or it has no chat.
    AgentNotFound,
    /// The agent is on a box this desktop does not serve chat for.
    RemoteUnsupported,
    /// The request itself is unusable (an empty or too long message, a
    /// malformed id).
    InvalidRequest,
    /// The turn the request named is not the one running; nothing was done.
    TurnChanged,
    /// No turn is running; nothing was interrupted.
    NotRunning,
    /// The pending request is no longer pending; nothing was answered.
    RequestNotFound,
    /// The agent's runtime is not running, so it cannot take input now.
    RuntimeUnavailable,
    /// The backend or the provider refused the action.
    Rejected,
    /// The desktop could not reach its backend.
    Unavailable,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatTimelineOutcome {
    Timeline,
    Refused,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentChatTimelineResult {
    pub hub_agent_chat_version: u16,
    pub outcome: AgentChatTimelineOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<AgentChatTimeline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentChatRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HubAgentChatTimelineResult {
    /// The newest items of `timeline` that fit one frame. Items left out make
    /// `older` point at the oldest item kept. The items of one row, which
    /// share a `sequence`, are kept or left out together.
    #[must_use]
    pub fn timeline(timeline: AgentChatTimeline) -> Self {
        Self::timeline_within(timeline, MAX_AGENT_CHAT_TIMELINE_BYTES)
    }

    /// [`Self::timeline`] for a frame of at most `max_bytes`.
    #[must_use]
    pub fn timeline_within(mut timeline: AgentChatTimeline, max_bytes: usize) -> Self {
        let mut items = std::mem::take(&mut timeline.items);
        for item in &mut items {
            bound_item(item);
        }
        if let Some(text) = timeline.live_text.as_mut() {
            truncate_on_char_boundary(text, MAX_AGENT_CHAT_TEXT_BYTES);
        }
        // A message is sent again only whole.
        if let Some(failure) = timeline.latest_failure.as_mut() {
            failure.user_input = failure
                .user_input
                .take()
                .filter(|text| text.len() <= MAX_AGENT_CHAT_TEXT_BYTES && !text.trim().is_empty());
        }
        timeline.queued.truncate(MAX_AGENT_CHAT_QUEUED);
        for queued in &mut timeline.queued {
            truncate_on_char_boundary(&mut queued.preview, MAX_AGENT_CHAT_LABEL_BYTES);
        }
        let mut result = Self {
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            outcome: AgentChatTimelineOutcome::Timeline,
            timeline: Some(timeline),
            code: None,
            detail: None,
        };
        let budget = max_bytes.saturating_sub(serialized_len(&result) + FRAME_SLACK_BYTES);
        let mut used = 0usize;
        let mut first_kept = items.len();
        for (index, item) in items.iter().enumerate().rev() {
            let size = serialized_len(item).saturating_add(1);
            if used.saturating_add(size) > budget {
                break;
            }
            used += size;
            first_kept = index;
        }
        // A row can cross as several items with one `sequence`: a deleted
        // message and the row that says so. The next page asks only for rows
        // before `older`, so half of such a row would never arrive.
        while first_kept > 0
            && items
                .get(first_kept)
                .and_then(AgentChatItem::sequence)
                .is_some_and(|kept| items[first_kept - 1].sequence() == Some(kept))
        {
            first_kept += 1;
        }
        if first_kept > 0 {
            items.drain(..first_kept);
            if let Some(timeline) = result.timeline.as_mut() {
                timeline.history_complete = false;
                timeline.older = items
                    .first()
                    .and_then(AgentChatItem::sequence)
                    .or(timeline.older);
            }
        }
        if let Some(timeline) = result.timeline.as_mut() {
            timeline.items = items;
        }
        result
    }

    #[must_use]
    pub fn refused(code: AgentChatRefusal, detail: impl Into<String>) -> Self {
        Self {
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            outcome: AgentChatTimelineOutcome::Refused,
            timeline: None,
            code: Some(code),
            detail: Some(detail.into()),
        }
    }
}

/// What happened to an action.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatActionState {
    /// The backend confirmed it.
    Done,
    /// Nothing was done. `code` says why.
    Refused,
    /// It may have happened: read the timeline before trying again.
    Unknown,
    #[serde(other)]
    Unrecognized,
}

/// Where a sent message went, the way the desktop's composer sends it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatDelivery {
    /// No turn was running: the message started one.
    Started,
    /// A turn was running: the message steers it at its next boundary.
    Steered,
    /// The running turn did not take the message: its provider cannot be
    /// steered or refused the steer, or a turn started or ended as the
    /// message was sent. It waits in the conversation's queue and starts the
    /// next turn.
    Queued,
    /// The agent's provider had ended: the message waits while the
    /// computer's backend relaunches it on the same conversation, then
    /// starts a turn. A phone that predates it reads `Unknown`.
    Relaunching,
    #[serde(other)]
    Unknown,
}

/// Why a refusal happened, in words a phone has its own translation of. A
/// phone that predates it, or does not know it, shows `detail`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChatRefusalReason {
    /// The computer does not take this Allow: the phone did not show the whole
    /// request (`crate::allow`).
    AnswerOnComputer,
    /// The person has not allowed this phone to answer for them yet, which they
    /// do in the app on the computer.
    PhoneNotAllowed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentChatActionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_kinds: Option<Vec<String>>,
    pub hub_agent_chat_version: u16,
    pub state: AgentChatActionState,
    /// Set for a done send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AgentChatDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentChatRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentChatRefusalReason>,
}

impl HubAgentChatActionResult {
    #[must_use]
    pub fn done(delivery: Option<AgentChatDelivery>) -> Self {
        Self {
            private_kinds: None,
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            state: AgentChatActionState::Done,
            delivery,
            code: None,
            detail: None,
            reason: None,
        }
    }

    #[must_use]
    pub fn refused(code: AgentChatRefusal, detail: impl Into<String>) -> Self {
        Self {
            private_kinds: None,
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            state: AgentChatActionState::Refused,
            delivery: None,
            code: Some(code),
            detail: Some(bounded_detail(detail.into())),
            reason: None,
        }
    }

    /// The refusal with words a phone translates itself.
    #[must_use]
    pub fn because(mut self, reason: AgentChatRefusalReason) -> Self {
        self.reason = Some(reason);
        self
    }

    #[must_use]
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            private_kinds: None,
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            state: AgentChatActionState::Unknown,
            delivery: None,
            code: None,
            detail: Some(bounded_detail(detail.into())),
            reason: None,
        }
    }
}

/// One frame on an `AgentChatWatchV1` stream. The stream ends when the
/// desktop's subscription ends or the phone closes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentChatWatchEvent {
    pub hub_agent_chat_version: u16,
    pub signal: WatchSignal,
    #[serde(
        default,
        skip_serializing_if = "crate::agent_context::LoadUpdate::unchanged"
    )]
    pub agent_load: crate::agent_context::LoadUpdate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentChatRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HubAgentChatWatchEvent {
    #[must_use]
    pub fn signal(signal: WatchSignal) -> Self {
        Self {
            agent_load: Default::default(),
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            signal,
            code: None,
            detail: None,
        }
    }

    #[must_use]
    pub fn refused(code: AgentChatRefusal, detail: impl Into<String>) -> Self {
        Self {
            agent_load: Default::default(),
            hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
            signal: WatchSignal::Refused,
            code: Some(code),
            detail: Some(bounded_detail(detail.into())),
        }
    }
}

/// Whether an action id can name backend ids: 1 to
/// [`MAX_AGENT_CHAT_ACTION_ID_BYTES`] of `A-Z a-z 0-9 . _ : -`, starting with a
/// letter or digit.
#[must_use]
pub fn valid_action_id(action_id: &str) -> bool {
    !action_id.is_empty()
        && action_id.len() <= MAX_AGENT_CHAT_ACTION_ID_BYTES
        && action_id.starts_with(|character: char| character.is_ascii_alphanumeric())
        && action_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._:-".contains(character))
}

fn bound_item(item: &mut AgentChatItem) {
    match item {
        AgentChatItem::Message {
            text, truncated, ..
        } => {
            *truncated |= truncate_on_char_boundary(text, MAX_AGENT_CHAT_TEXT_BYTES);
        }
        AgentChatItem::Tool { name, .. } => {
            truncate_on_char_boundary(name, MAX_AGENT_CHAT_LABEL_BYTES);
        }
        AgentChatItem::Error { message, code, .. } => {
            truncate_on_char_boundary(message, MAX_AGENT_CHAT_LABEL_BYTES);
            if let Some(code) = code {
                truncate_on_char_boundary(code, MAX_AGENT_CHAT_LABEL_BYTES);
            }
        }
        AgentChatItem::ConversationSummary {
            text,
            truncated,
            command,
            ..
        } => {
            *truncated |= truncate_on_char_boundary(text, MAX_AGENT_CHAT_TEXT_BYTES);
            // Cut as the message it stands for is, so the two still match.
            if let Some(command) = command {
                truncate_on_char_boundary(command, MAX_AGENT_CHAT_TEXT_BYTES);
            }
        }
        AgentChatItem::SkippedHooks { hooks, .. } => {
            hooks.truncate(MAX_AGENT_CHAT_SKIPPED_HOOKS);
            for hook in hooks {
                for text in [&mut hook.event, &mut hook.source, &mut hook.reason] {
                    truncate_on_char_boundary(text, MAX_AGENT_CHAT_LABEL_BYTES);
                }
            }
        }
        AgentChatItem::CloudChanges {
            branch,
            place,
            address_warning,
            ..
        } => {
            truncate_on_char_boundary(branch, MAX_AGENT_CHAT_LABEL_BYTES);
            if *place == AgentChatChangesPlace::Waiting {
                *address_warning = None;
            }
        }
        AgentChatItem::Status { .. }
        | AgentChatItem::TurnFailureCause { .. }
        | AgentChatItem::MessageDeleted { .. }
        | AgentChatItem::Unknown => {}
    }
}

fn bounded_detail(mut detail: String) -> String {
    truncate_on_char_boundary(&mut detail, MAX_AGENT_CHAT_LABEL_BYTES);
    detail
}

const MAX_CONTEXT_BYTES: usize = 4096;

/// Encode the small reply to Details.
///
/// # Errors
/// When the answer cannot fit in one frame.
pub fn encode_context(result: &HubAgentChatContextResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_CONTEXT_BYTES)
}

/// Read the answer to Details without accepting a different Chat version.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_context<R: Read>(reader: &mut R) -> Result<HubAgentChatContextResult, DocumentError> {
    DOCUMENT.read(reader, MAX_CONTEXT_BYTES)
}

/// Hub side: one timeline answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_timeline(result: &HubAgentChatTimelineResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_AGENT_CHAT_TIMELINE_BYTES)
}

/// Hub side: one action answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_action(result: &HubAgentChatActionResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_AGENT_CHAT_ACTION_RESULT_BYTES)
}

/// Hub side: one watch event as a frame.
///
/// # Errors
/// When serialization fails or the event exceeds the frame limit.
pub fn encode_watch_event(event: &HubAgentChatWatchEvent) -> Result<Vec<u8>, FrameError> {
    frame::encode(event, MAX_WATCH_EVENT_BYTES)
}

/// Phone side: read a timeline answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_timeline<R: Read>(reader: &mut R) -> Result<HubAgentChatTimelineResult, DocumentError> {
    DOCUMENT.read(reader, MAX_AGENT_CHAT_TIMELINE_BYTES)
}

/// Phone side: read an action answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_action<R: Read>(reader: &mut R) -> Result<HubAgentChatActionResult, DocumentError> {
    DOCUMENT.read(reader, MAX_AGENT_CHAT_ACTION_RESULT_BYTES)
}

/// Phone side: read the next watch event. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_watch_event<R: Read>(reader: &mut R) -> Result<HubAgentChatWatchEvent, DocumentError> {
    DOCUMENT.read(reader, MAX_WATCH_EVENT_BYTES)
}

const DOCUMENT: Document = Document {
    name: "chat answer",
    field: "hub_agent_chat_version",
    version: HUB_AGENT_CHAT_VERSION,
    unreadable: "Could not read the chat answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    fn message(sequence: u64, text: &str) -> AgentChatItem {
        AgentChatItem::Message {
            sequence,
            role: AgentChatRole::Agent,
            text: text.to_string(),
            truncated: false,
            held: false,
            client_message_id: None,
            notice: None,
        }
    }

    #[test]
    fn details_round_trips_only_the_provider_and_optional_counts_or_a_refusal() {
        for payload in [
            serde_json::json!({"hub_agent_chat_version":1,"provider_id":"codex"}),
            serde_json::json!({"hub_agent_chat_version":1,"provider_id":"claude",
                "context_usage":{"used_tokens":12,"capacity_tokens":20}}),
            serde_json::json!({"hub_agent_chat_version":1,"code":"agent_not_found"}),
        ] {
            let result = serde_json::from_value(payload.clone()).unwrap();
            let frame = encode_context(&result).unwrap();
            assert_eq!(
                serde_json::json!(read_context(&mut frame.as_slice()).unwrap()),
                payload
            );
        }
    }

    #[test]
    fn context_usage_is_optional_and_bad_counts_do_not_cost_the_chat() {
        let mut page = serde_json::json!({"provider_id":"codex","latest":7});
        let read = |input: &serde_json::Value| {
            let decoded: AgentChatTimeline = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(decoded.latest, 7);
            serde_json::json!(decoded)["context_usage"].clone()
        };
        assert_eq!(read(&page), serde_json::Value::Null);
        page["context_usage"] = serde_json::json!({"used_tokens":"bad","capacity_tokens":20});
        assert_eq!(read(&page), serde_json::Value::Null);
        page["context_usage"] = serde_json::json!({"used_tokens":12,"capacity_tokens":20});
        assert_eq!(read(&page), page["context_usage"]);
    }

    fn timeline(items: Vec<AgentChatItem>) -> AgentChatTimeline {
        AgentChatTimeline {
            interaction_session_id: None,
            provider_id: "claude".to_string(),
            context_usage: None,
            items,
            older: None,
            history_complete: true,
            latest: 9,
            turn: Some(AgentChatTurn {
                turn_id: "turn-1".to_string(),
                held: false,
                cannot_stop: false,
            }),
            latest_failure: None,
            live_text: None,
            pending: vec![
                AgentChatPending {
                    request_id: "request-1".to_string(),
                    kind: AgentChatPendingKind::Permission {
                        tool_name: Some("Bash".to_string()),
                        display_name: Some("Run command".to_string()),
                        summary: Some("npm test".to_string()),
                        whole: true,
                        allow_scope: None,
                        files: Vec::new(),
                        more_files: 0,
                        whole_with_files: false,
                    },
                },
                AgentChatPending {
                    request_id: "request-2".to_string(),
                    kind: AgentChatPendingKind::Question {
                        questions: vec![AgentChatQuestion {
                            id: "db".to_string(),
                            question: "Which database?".to_string(),
                            header: None,
                            options: vec![AgentChatOption {
                                label: "SQLite".to_string(),
                                description: None,
                            }],
                            multi_select: false,
                            allow_other: true,
                            is_secret: false,
                        }],
                    },
                },
            ],
            queued: vec![AgentChatQueued {
                preview: "after that, run lint".to_string(),
                notice: None,
            }],
        }
    }

    #[test]
    fn a_queued_notice_is_optional_and_round_trips() {
        let mut with_notice = timeline(Vec::new());
        with_notice.queued.push(AgentChatQueued {
            preview: "The build is green.".to_string(),
            notice: Some(AgentChatItemNotice::RemoteMessage {
                sender: AgentChatNoticeSender {
                    label: "claude-3 on build-box".to_string(),
                    remote: Some(AgentChatNoticeRemote {
                        profile_id: "build-box".to_string(),
                        agent_id: "agent-3".to_string(),
                        name: Some("claude-3".to_string()),
                    }),
                },
            }),
        });
        let result = HubAgentChatTimelineResult::timeline(with_notice);
        let framed = encode_timeline(&result).expect("encodes");
        let read = read_timeline(&mut framed.as_slice()).expect("reads");
        assert_eq!(read, result);
        let wire = serde_json::to_value(&read.timeline.as_ref().expect("timeline").queued)
            .expect("to value");
        assert!(wire[0].get("notice").is_none());
        assert_eq!(wire[1]["notice"]["kind"], "remote_message");

        let older: AgentChatQueued =
            serde_json::from_str(r#"{"preview":"after that"}"#).expect("reads older");
        assert_eq!(older.notice, None);
    }

    #[test]
    fn a_timeline_round_trips() {
        let result = HubAgentChatTimelineResult::timeline(timeline(vec![
            message(1, "hello"),
            AgentChatItem::Tool {
                sequence: 2,
                name: "Bash".to_string(),
                state: AgentChatToolState::Completed,
            },
            AgentChatItem::Status {
                sequence: 3,
                state: AgentChatStatus::TurnCanceled,
                reason: None,
                client_message_id: None,
            },
        ]));
        let framed = encode_timeline(&result).expect("encodes");
        assert_eq!(
            read_timeline(&mut framed.as_slice()).expect("reads"),
            result
        );
    }

    /// The wire names the phone reads.
    #[test]
    fn the_pending_request_kinds_use_their_wire_names() {
        let value = serde_json::to_value(timeline(Vec::new()).pending).expect("to value");
        assert_eq!(
            value,
            serde_json::json!([
                {"request_id": "request-1", "kind": "permission", "tool_name": "Bash", "display_name": "Run command",
                 "summary": "npm test", "whole": true},
                {"request_id": "request-2", "kind": "question", "questions": [{
                    "id": "db", "question": "Which database?",
                    "options": [{"label": "SQLite"}],
                    "multi_select": false, "allow_other": true, "is_secret": false,
                }]},
            ])
        );
    }

    /// A computer that predates the request's text never says that it is whole,
    /// and a diagnostic line never quotes the text.
    #[test]
    fn a_request_is_whole_only_when_its_computer_says_so() {
        let named: AgentChatPending = serde_json::from_value(
            serde_json::json!({"request_id": "r", "kind": "permission", "tool_name": "Bash"}),
        )
        .expect("reads");
        assert_eq!(
            named.kind,
            AgentChatPendingKind::Permission {
                tool_name: Some("Bash".to_string()),
                display_name: None,
                summary: None,
                whole: false,
                allow_scope: None,
                files: Vec::new(),
                more_files: 0,
                whole_with_files: false,
            }
        );
        assert_eq!(
            serde_json::to_value(&named).expect("to value"),
            serde_json::json!({"request_id": "r", "kind": "permission", "tool_name": "Bash"})
        );
        let logged = format!("{:?}", timeline(Vec::new()).pending);
        assert!(!logged.contains("npm test"), "{logged}");
        assert!(logged.contains("summary_len: Some(8)"), "{logged}");
    }

    #[test]
    fn chat_diffs_cross_only_in_the_card_and_leave_room_for_the_timeline() {
        let path = "\\".repeat(1024);
        let mut files = vec![
            serde_json::json!({
                "path": path, "change":"update", "target":path, "moved_to":path, "outside_workspace":true
            });
            MAX_AGENT_CHAT_FILES
        ];
        files[0]["diff"] = serde_json::json!(format!(
            "+private{}",
            "\\".repeat(MAX_AGENT_CHAT_DIFF_BYTES - 8)
        ));
        let wire = serde_json::json!({
            "request_id":"r", "kind":"permission", "files":files, "summary":"\\".repeat(2048)
        });
        let pending: AgentChatPending = serde_json::from_value(wire.clone()).unwrap();
        assert!(!format!("{pending:?}").contains("private"));
        assert_eq!(
            serde_json::to_value(&pending).unwrap()["files"][0]["diff"]
                .as_str()
                .unwrap()
                .len(),
            MAX_AGENT_CHAT_DIFF_BYTES
        );
        let mut page = timeline(Vec::new());
        page.pending = vec![pending; 20];
        let frame = encode_timeline(&HubAgentChatTimelineResult::timeline(page)).unwrap();
        assert!(frame.len() < MAX_AGENT_CHAT_TIMELINE_BYTES - 512 * 1024);
    }

    /// The wire names of the files a request changes. A diagnostic line names
    /// what happens to them, never where they are.
    #[test]
    fn a_request_names_the_files_it_changes_but_a_diagnostic_does_not() {
        let wire = serde_json::json!({
            "request_id": "r", "kind": "permission", "summary": "[]",
            "files": [
                {"path": "/private/a", "change": "update", "moved_to": "/private/b", "outside_workspace": true},
                {"path": "link/c", "change": "delete", "target": "/private/c", "outside_workspace": true},
                {"path": "d", "change": "add"},
            ],
            "more_files": 2, "whole_with_files": true,
        });
        let pending: AgentChatPending = serde_json::from_value(wire.clone()).expect("reads");
        assert_eq!(serde_json::to_value(&pending).expect("to value"), wire);
        let logged = format!("{pending:?}");
        assert!(
            !logged.contains("private") && !logged.contains("link"),
            "{logged}"
        );
        assert!(logged.contains("change: Update"), "{logged}");
        let later: AgentChatFile =
            serde_json::from_value(serde_json::json!({"path": "a", "change": "link", "more": 1}))
                .expect("reads");
        assert_eq!(later.change, AgentChatFileChange::Unknown);
    }

    /// The row says what is true from here on, also that no hook is skipped any
    /// more, and an answer carries no more of it than it may.
    #[test]
    fn skipped_hooks_cross_in_fixed_words_and_bounded() {
        let hook = |event: &str| AgentChatSkippedHook {
            event: event.into(),
            source: "project".into(),
            reason: "new".into(),
        };
        let row = AgentChatItem::SkippedHooks {
            sequence: 4,
            count: 1,
            hooks: vec![hook("Stop")],
        };
        let wire = serde_json::json!({"kind": "skipped_hooks", "sequence": 4, "count": 1,
            "hooks": [{"event": "Stop", "source": "project", "reason": "new"}]});
        assert_eq!(serde_json::to_value(&row).expect("encodes"), wire);
        assert_eq!(
            serde_json::from_value::<AgentChatItem>(wire).expect("reads"),
            row
        );
        assert_eq!(row.sequence(), Some(4));
        let none: AgentChatItem = serde_json::from_value(
            serde_json::json!({"kind": "skipped_hooks", "sequence": 9, "count": 0}),
        )
        .expect("reads");
        assert!(matches!(none, AgentChatItem::SkippedHooks { count: 0, .. }));

        let mut many = AgentChatItem::SkippedHooks {
            sequence: 4,
            count: 70,
            hooks: vec![hook(&"A".repeat(MAX_AGENT_CHAT_LABEL_BYTES + 1)); 70],
        };
        bound_item(&mut many);
        let AgentChatItem::SkippedHooks { count, hooks, .. } = many else {
            unreachable!()
        };
        assert_eq!((count, hooks.len()), (70, MAX_AGENT_CHAT_SKIPPED_HOOKS));
        assert_eq!(hooks[0].event.len(), MAX_AGENT_CHAT_LABEL_BYTES);
    }

    /// A word that a later build sends reads as `Unknown`, never as an error.
    #[test]
    fn a_cloud_agents_changes_cross_with_their_branch() {
        let waiting = AgentChatItem::CloudChanges {
            sequence: 7,
            place: AgentChatChangesPlace::Waiting,
            branch: "codex/dure-1".into(),
            seen_by: Some(AgentChatBranchSeenBy::Public),
            address_warning: None,
        };
        let wire = serde_json::json!({"kind": "cloud_changes", "sequence": 7,
            "place": "waiting", "branch": "codex/dure-1", "seen_by": "public"});
        assert_eq!(serde_json::to_value(&waiting).expect("encodes"), wire);
        assert_eq!(
            serde_json::from_value::<AgentChatItem>(wire).expect("reads"),
            waiting
        );
        assert_eq!(waiting.sequence(), Some(7));
        let later = serde_json::json!({"kind": "cloud_changes", "sequence": 8,
            "place": "archived", "branch": "main", "seen_by": "partners"});
        assert_eq!(
            serde_json::from_value::<AgentChatItem>(later).expect("reads"),
            AgentChatItem::CloudChanges {
                sequence: 8,
                place: AgentChatChangesPlace::Unknown,
                branch: "main".into(),
                seen_by: Some(AgentChatBranchSeenBy::Unknown),
                address_warning: None,
            }
        );
    }

    #[test]
    fn cloud_address_warnings_work_with_old_and_new_phones() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OldItem {
            CloudChanges {
                sequence: u64,
                place: AgentChatChangesPlace,
                branch: String,
                seen_by: Option<AgentChatBranchSeenBy>,
            },
        }

        let old = br#"{"kind":"cloud_changes","sequence":8,"place":"here","branch":"codex/test"}"#;
        let new = br#"{"kind":"cloud_changes","sequence":8,"place":"here","branch":"codex/test","address_warning":{"repository":"public","count":5,"commits":["0123456789abcdef0123456789abcdef01234567"]}}"#;
        let plain: AgentChatItem = serde_json::from_slice(old).unwrap();
        assert_eq!(serde_json::to_vec(&plain).unwrap(), old);
        let warned: AgentChatItem = serde_json::from_slice(new).unwrap();
        let bytes = serde_json::to_vec(&warned).unwrap();
        assert_eq!(bytes, new);
        assert_eq!(
            serde_json::from_slice::<OldItem>(&bytes).unwrap(),
            serde_json::from_slice::<OldItem>(old).unwrap()
        );

        // The same budget fits just the branch before the warning is added.
        let limit = serialized_len(&HubAgentChatTimelineResult::timeline(timeline(vec![plain])))
            + FRAME_SLACK_BYTES
            + 1;
        let page = HubAgentChatTimelineResult::timeline_within(timeline(vec![warned]), limit);
        assert!(page.timeline.unwrap().items.is_empty());
    }

    #[test]
    fn cloud_address_warnings_keep_unknown_audiences_and_drop_bad_lists_only() {
        let id = "a".repeat(40);
        let branch = serde_json::json!({"kind":"cloud_changes","sequence":8,"place":"here","branch":"codex/test"});
        let read = |warning| {
            let mut wire = branch.clone();
            wire["address_warning"] = warning;
            let item: AgentChatItem = serde_json::from_value(wire).unwrap();
            serde_json::to_value(item).unwrap()
        };
        let later = read(serde_json::json!({"repository":"partners","count":1,"commits":[id]}));
        assert_eq!(later["address_warning"]["repository"], "unknown");
        for warning in [
            serde_json::json!({"repository":"private","count":1,"commits":[id]}),
            serde_json::json!({"repository":"public","count":"bad","commits":[id]}),
            serde_json::json!({"repository":"public","count":1,"commits":[]}),
            serde_json::json!({"repository":"public","count":1,"commits":[id,id]}),
            serde_json::json!({"repository":"public","count":1,"commits":["redacted@example.invalid"]}),
            serde_json::json!({"repository":"public","count":2,"commits":[id,17]}),
        ] {
            assert_eq!(read(warning), branch);
        }
    }

    #[test]
    fn a_deleted_message_crosses_by_its_id() {
        let deleted = |unconfirmed| AgentChatItem::MessageDeleted {
            sequence: 9,
            client_message_id: "message-1".into(),
            unconfirmed,
        };
        let wire = serde_json::json!({"kind": "message_deleted", "sequence": 9,
            "client_message_id": "message-1"});
        assert_eq!(serde_json::to_value(deleted(false)).expect("encodes"), wire);
        assert_eq!(
            serde_json::from_value::<AgentChatItem>(wire).expect("reads"),
            deleted(false)
        );
        assert_eq!(deleted(false).sequence(), Some(9));
        let under = serde_json::json!({"kind": "message_deleted", "sequence": 9,
            "client_message_id": "message-1", "unconfirmed": true});
        assert_eq!(serde_json::to_value(deleted(true)).expect("encodes"), under);
        assert_eq!(
            serde_json::from_value::<AgentChatItem>(under).expect("reads"),
            deleted(true)
        );
    }

    /// A phone that predates it reads the kind as `Unknown`, as below.
    #[test]
    fn a_connector_to_reconnect_crosses_with_its_page() {
        let pending = AgentChatPending {
            request_id: "request-1".into(),
            kind: AgentChatPendingKind::Reconnect {
                connector: "GitHub".into(),
                message: Some("Reconnect GitHub on ChatGPT.".into()),
                url: "https://chatgpt.com/apps/github/connector_1".into(),
            },
        };
        let wire = serde_json::json!({
            "request_id": "request-1", "kind": "reconnect", "connector": "GitHub",
            "message": "Reconnect GitHub on ChatGPT.",
            "url": "https://chatgpt.com/apps/github/connector_1",
        });
        assert_eq!(serde_json::to_value(&pending).expect("encodes"), wire);
        assert_eq!(
            serde_json::from_value::<AgentChatPending>(wire).expect("reads"),
            pending
        );
        let logged = format!("{pending:?}");
        assert!(logged.contains("message_len") && !logged.contains("on ChatGPT"));
        assert!(!logged.contains("chatgpt.com"));
        let answer = AgentChatAnswer::Reconnect { reconnected: true };
        let wire = serde_json::json!({ "kind": "reconnect", "reconnected": true });
        assert_eq!(serde_json::to_value(&answer).expect("encodes"), wire);
        assert_eq!(
            serde_json::from_value::<AgentChatAnswer>(wire).expect("reads"),
            answer
        );
    }

    /// A row or request kind a later build adds does not break the answer.
    #[test]
    fn kinds_a_later_build_adds_read_as_unknown() {
        let item: AgentChatItem =
            serde_json::from_value(serde_json::json!({"kind": "diagram", "sequence": 4}))
                .expect("reads");
        assert_eq!(item, AgentChatItem::Unknown);
        let pending: AgentChatPending = serde_json::from_value(
            serde_json::json!({"request_id": "r", "kind": "elicitation", "form": {}}),
        )
        .expect("reads");
        assert_eq!(pending.kind, AgentChatPendingKind::Unknown);
        let refusal: AgentChatRefusal =
            serde_json::from_value(serde_json::json!("quota_exceeded")).expect("reads");
        assert_eq!(refusal, AgentChatRefusal::Unknown);
    }

    /// A long conversation keeps its newest rows and says where the older
    /// ones start, so the phone can page back to them.
    #[test]
    fn a_timeline_that_does_not_fit_keeps_the_newest_items_and_points_at_the_rest() {
        let long = "x".repeat(10_000);
        let items: Vec<AgentChatItem> = (1..=20).map(|sequence| message(sequence, &long)).collect();
        let result = HubAgentChatTimelineResult::timeline_within(timeline(items), 50_000);
        let shown = result.timeline.expect("a timeline");
        assert!(!shown.items.is_empty() && shown.items.len() < 20);
        assert_eq!(
            shown.items.last().and_then(AgentChatItem::sequence),
            Some(20)
        );
        assert_eq!(
            shown.older,
            shown.items.first().and_then(AgentChatItem::sequence)
        );
        assert!(!shown.history_complete);
        let encoded = serde_json::to_vec(&HubAgentChatTimelineResult::timeline(shown)).unwrap();
        assert!(encoded.len() <= 50_000);
    }

    /// A deleted message crosses as two items with one `sequence`: the
    /// message without its words, and the row that says so. A page is never
    /// cut between them: the next page asks for rows before `older`, so the
    /// message would never arrive.
    #[test]
    fn a_timeline_that_does_not_fit_keeps_the_items_of_one_row_together() {
        let long = "x".repeat(10_000);
        let items = vec![
            message(1, &long),
            message(2, ""),
            AgentChatItem::MessageDeleted {
                sequence: 2,
                client_message_id: "steered".to_string(),
                unconfirmed: false,
            },
            message(3, &long),
        ];
        let kept = |max_bytes: usize| {
            let shown =
                HubAgentChatTimelineResult::timeline_within(timeline(items.clone()), max_bytes)
                    .timeline
                    .expect("a timeline");
            let sequences: Vec<u64> = shown
                .items
                .iter()
                .filter_map(AgentChatItem::sequence)
                .collect();
            (sequences, shown.older)
        };
        // The smallest frame that holds the newest message.
        let (mut low, mut high) = (0_usize, 50_000_usize);
        while low < high {
            let middle = (low + high) / 2;
            if kept(middle).0.is_empty() {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        // Each byte more brings the row before it whole, or not at all.
        let mut seen: Vec<Vec<u64>> = Vec::new();
        for max_bytes in low..low + 600 {
            let (sequences, older) = kept(max_bytes);
            if sequences == [3] {
                assert_eq!(older, Some(3));
            }
            if seen.last() != Some(&sequences) {
                seen.push(sequences);
            }
        }
        assert_eq!(seen, [vec![3], vec![2, 2, 3]]);
    }

    /// A summary carries only what it knows; one whose provider said
    /// nothing is the bare row.
    #[test]
    fn a_conversation_summary_uses_its_wire_names() {
        let summary = AgentChatItem::ConversationSummary {
            sequence: 5,
            text: "Summary".to_string(),
            truncated: false,
            automatic: false,
            command: Some("/compact keep the tests".to_string()),
            client_message_id: Some("prompt-5".to_string()),
            at_ms: Some(1_765_000_000_000),
        };
        assert_eq!(
            serde_json::to_value(&summary).expect("to value"),
            serde_json::json!({"kind": "conversation_summary", "sequence": 5, "text": "Summary",
                "command": "/compact keep the tests", "client_message_id": "prompt-5",
                "at_ms": 1_765_000_000_000_u64})
        );
        let bare: AgentChatItem = serde_json::from_value(
            serde_json::json!({"kind": "conversation_summary", "sequence": 6, "automatic": true}),
        )
        .expect("reads");
        assert_eq!(
            bare,
            AgentChatItem::ConversationSummary {
                sequence: 6,
                text: String::new(),
                truncated: false,
                automatic: true,
                command: None,
                client_message_id: None,
                at_ms: None,
            }
        );
        assert_eq!(bare.sequence(), Some(6));
        // An older phone reads a person's message with its id as it was.
        let message: AgentChatItem = serde_json::from_value(serde_json::json!({
            "kind": "message", "sequence": 4, "role": "user", "text": "/compact",
            "client_message_id": "prompt-5",
        }))
        .expect("reads");
        assert_eq!(message.sequence(), Some(4));
    }

    #[test]
    fn a_long_summary_is_cut_and_marked() {
        let summary = AgentChatItem::ConversationSummary {
            sequence: 1,
            text: "가".repeat(MAX_AGENT_CHAT_TEXT_BYTES),
            truncated: false,
            automatic: true,
            command: Some(format!(
                "/compact {}",
                "x".repeat(MAX_AGENT_CHAT_TEXT_BYTES)
            )),
            client_message_id: None,
            at_ms: None,
        };
        let result = HubAgentChatTimelineResult::timeline(timeline(vec![summary]));
        match &result.timeline.expect("a timeline").items[0] {
            AgentChatItem::ConversationSummary {
                text,
                truncated,
                command,
                ..
            } => {
                assert!(*truncated);
                assert!(text.len() <= MAX_AGENT_CHAT_TEXT_BYTES);
                assert!(command.as_ref().is_some_and(|command| {
                    command.len() == MAX_AGENT_CHAT_TEXT_BYTES && command.starts_with("/compact ")
                }));
            }
            other => panic!("not a summary: {other:?}"),
        }
    }

    /// A command with long instructions crosses whole, like the message it
    /// stands for, so the phone still finds that message.
    #[test]
    fn a_summary_keeps_a_command_as_long_as_its_message() {
        let command = format!("/compact {}", "keep the tests. ".repeat(200));
        let summary = AgentChatItem::ConversationSummary {
            sequence: 1,
            text: "Summary".to_string(),
            truncated: false,
            automatic: false,
            command: Some(command.clone()),
            client_message_id: Some("prompt-1".to_string()),
            at_ms: None,
        };
        let result = HubAgentChatTimelineResult::timeline(timeline(vec![summary]));
        assert!(matches!(
            &result.timeline.expect("a timeline").items[0],
            AgentChatItem::ConversationSummary { command: Some(kept), .. } if *kept == command
        ));
    }

    /// A message without a notice crosses as before; one with a notice
    /// carries it beside the message, and a notice of a kind a later
    /// desktop sends reads as unknown, for the phone to show the message as
    /// it would without one.
    #[test]
    fn a_notice_rides_beside_its_message_and_a_later_kind_reads_as_unknown() {
        let plain = serde_json::to_value(message(1, "hi")).expect("to value");
        assert!(plain.get("notice").is_none());
        let noticed = AgentChatItem::Message {
            sequence: 2,
            role: AgentChatRole::User,
            text: "1 run needs a look".to_string(),
            truncated: false,
            held: false,
            client_message_id: None,
            notice: Some(AgentChatItemNotice::ChildResults {
                parts: vec![AgentChatNoticePart {
                    name: "work-5".to_string(),
                    outcome: "error".to_string(),
                }],
            }),
        };
        let wire = serde_json::to_value(&noticed).expect("to value");
        assert_eq!(
            wire["notice"],
            serde_json::json!({ "kind": "child_results", "parts": [{ "name": "work-5", "outcome": "error" }] })
        );
        // A later kind, and a known kind in a shape this phone can't read:
        // the message still reads, and the timeline with it.
        for later in [
            serde_json::json!({ "kind": "poll_results", "votes": 3 }),
            serde_json::json!({ "kind": "remote_message" }),
            serde_json::json!({ "kind": "child_results", "parts": [{ "name": 5 }] }),
            serde_json::json!("child_results"),
        ] {
            let mut item = wire.clone();
            item["notice"] = later;
            let read: AgentChatItem = serde_json::from_value(item).expect("reads");
            let AgentChatItem::Message { notice, text, .. } = read else {
                panic!("a message")
            };
            assert_eq!(notice, Some(AgentChatItemNotice::Unknown));
            assert_eq!(text, "1 run needs a look");
        }
        // A kind this phone doesn't know, or one it can't read, with a
        // summary: that summary.
        for later in [
            serde_json::json!({ "kind": "poll_results", "votes": 3, "summary": "A poll closed." }),
            serde_json::json!({ "kind": "account_move", "stopped_by": 7, "summary": "A poll closed." }),
        ] {
            let mut item = wire.clone();
            item["notice"] = later;
            let read: AgentChatItem = serde_json::from_value(item).expect("reads");
            let AgentChatItem::Message { notice, .. } = read else {
                panic!("a message")
            };
            assert_eq!(
                notice,
                Some(AgentChatItemNotice::Other {
                    summary: "A poll closed.".to_string()
                })
            );
        }
        let moved = AgentChatItemNotice::AccountMove {
            stopped_by: Some("usage_limit".to_string()),
            summary: "Moved to another account after a usage limit. The agent continues."
                .to_string(),
        };
        assert_eq!(
            serde_json::to_value(&moved).expect("to value"),
            serde_json::json!({
                "kind": "account_move",
                "stopped_by": "usage_limit",
                "summary": "Moved to another account after a usage limit. The agent continues."
            })
        );
        let mut item = wire;
        item["notice"] = serde_json::Value::Null;
        let read: AgentChatItem = serde_json::from_value(item).expect("reads");
        let AgentChatItem::Message { notice, .. } = read else {
            panic!("a message")
        };
        assert_eq!(notice, None);
    }

    #[test]
    fn a_provider_move_round_trips_with_or_without_a_stop() {
        for (stopped_by, summary) in [
            (
                Some("usage_limit"),
                "Moved to Codex after a usage limit. The agent continues.",
            ),
            (None, "Moved to Codex. The agent continues."),
        ] {
            let mut wire = serde_json::to_value(message(1, "Continue.")).unwrap();
            wire["notice"] = serde_json::json!({
                "kind": "provider_move", "provider": "codex", "summary": summary
            });
            if let Some(reason) = stopped_by {
                wire["notice"]["stopped_by"] = reason.into();
            }
            let read: AgentChatItem = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(read).unwrap(), wire);
        }
    }

    #[test]
    fn an_older_reader_or_a_malformed_provider_move_keeps_the_summary() {
        let summary = "Moved to Codex. The agent continues.";
        let mut unknown = serde_json::to_value(AgentChatItemNotice::ProviderMove {
            provider: "codex".to_owned(),
            stopped_by: None,
            summary: summary.to_owned(),
        })
        .unwrap();
        // Give this reader the same unfamiliar kind an older phone sees.
        unknown["kind"] = "later_move".into();
        for notice in [
            unknown,
            serde_json::json!({"kind": "provider_move", "summary": summary}),
            serde_json::json!({"kind": "provider_move", "provider": 7, "summary": summary}),
            serde_json::json!({"kind": "provider_move", "provider": "codex", "stopped_by": 7, "summary": summary}),
        ] {
            let mut wire = serde_json::to_value(message(1, "Continue.")).unwrap();
            wire["notice"] = notice;
            let read: AgentChatItem = serde_json::from_value(wire).unwrap();
            let AgentChatItem::Message { notice, text, .. } = read else {
                panic!("a message")
            };
            assert_eq!(text, "Continue.");
            assert_eq!(
                notice,
                Some(AgentChatItemNotice::Other {
                    summary: summary.to_owned()
                })
            );
        }
    }

    #[test]
    fn a_long_message_is_cut_and_marked() {
        let text = "가".repeat(MAX_AGENT_CHAT_TEXT_BYTES);
        let result = HubAgentChatTimelineResult::timeline(timeline(vec![message(1, &text)]));
        match &result.timeline.expect("a timeline").items[0] {
            AgentChatItem::Message {
                text, truncated, ..
            } => {
                assert!(*truncated);
                assert!(text.len() <= MAX_AGENT_CHAT_TEXT_BYTES);
            }
            other => panic!("not a message: {other:?}"),
        }
    }

    #[test]
    fn actions_round_trip() {
        for result in [
            HubAgentChatActionResult::done(Some(AgentChatDelivery::Steered)),
            HubAgentChatActionResult::done(Some(AgentChatDelivery::Relaunching)),
            HubAgentChatActionResult::refused(AgentChatRefusal::TurnChanged, "moved"),
            HubAgentChatActionResult::refused(AgentChatRefusal::Rejected, "Answer it there.")
                .because(AgentChatRefusalReason::AnswerOnComputer),
            HubAgentChatActionResult::unknown("lost"),
        ] {
            let framed = encode_action(&result).expect("encodes");
            assert_eq!(read_action(&mut framed.as_slice()).expect("reads"), result);
        }
    }

    /// A phone reads the reason it knows, and the words beside it otherwise.
    #[test]
    fn a_refusal_names_its_reason_beside_its_words() {
        let refused =
            HubAgentChatActionResult::refused(AgentChatRefusal::Rejected, "Answer it there.")
                .because(AgentChatRefusalReason::AnswerOnComputer);
        let value = serde_json::to_value(&refused).unwrap();
        assert_eq!(value["reason"], "answer_on_computer");
        assert_eq!(value["detail"], "Answer it there.");
        let later: HubAgentChatActionResult = serde_json::from_value(serde_json::json!({
            "hub_agent_chat_version": HUB_AGENT_CHAT_VERSION, "state": "refused",
            "code": "rejected", "detail": "Words", "reason": "later",
        }))
        .unwrap();
        assert_eq!(later.reason, Some(AgentChatRefusalReason::Unknown));
        assert_eq!(later.detail.as_deref(), Some("Words"));
        let plain = serde_json::to_value(HubAgentChatActionResult::done(None)).unwrap();
        assert!(plain.get("reason").is_none(), "{plain}");
    }

    /// A delivery a phone does not know yet reads as `Unknown`, never as a
    /// broken answer.
    #[test]
    fn a_newer_delivery_reads_as_unknown() {
        let relaunching = serde_json::to_value(AgentChatDelivery::Relaunching).unwrap();
        assert_eq!(relaunching, "relaunching");
        assert_eq!(
            serde_json::from_value::<AgentChatDelivery>(serde_json::json!("later")).unwrap(),
            AgentChatDelivery::Unknown
        );
    }

    #[test]
    fn another_version_is_refused_by_name() {
        let mut result = HubAgentChatActionResult::done(None);
        result.hub_agent_chat_version = HUB_AGENT_CHAT_VERSION + 1;
        let framed = encode_action(&result).expect("encodes");
        assert!(matches!(
            read_action(&mut framed.as_slice()),
            Err(DocumentError::UnsupportedVersion { .. })
        ));
    }

    #[test]
    fn watch_events_follow_each_other_on_one_stream() {
        let events = [
            HubAgentChatWatchEvent::signal(WatchSignal::Watching),
            HubAgentChatWatchEvent::signal(WatchSignal::Changed),
            HubAgentChatWatchEvent::signal(WatchSignal::Quiet),
            HubAgentChatWatchEvent::refused(AgentChatRefusal::Unavailable, "no backend"),
        ];
        let mut stream = Vec::new();
        for event in &events {
            stream.extend(encode_watch_event(event).expect("encodes"));
        }
        let mut reader = stream.as_slice();
        for event in &events {
            assert_eq!(&read_watch_event(&mut reader).expect("reads"), event);
        }
        assert!(reader.is_empty());
        assert_eq!(
            serde_json::to_value(&events[1]).expect("to value"),
            serde_json::json!({ "hub_agent_chat_version": HUB_AGENT_CHAT_VERSION, "signal": "changed" })
        );
    }

    /// An older phone reads a catalog that offers a watch; an older desktop's
    /// catalog offers none.
    #[test]
    fn the_watch_capability_is_optional_both_ways() {
        let session = HubChatSession {
            agent_id: "agent-1".to_string(),
            provider_id: "claude".to_string(),
            display_title: None,
            presentation: None,
            box_id: "this-laptop".to_string(),
            box_label: "Laptop".to_string(),
            watch: false,
            mark_read: false,
            runs_on: None,
        };
        let older = serde_json::to_value(&session).expect("to value");
        assert!(older.get("watch").is_none());
        let read: HubChatSession = serde_json::from_value(older).expect("reads");
        assert!(!read.watch);
        let offered = serde_json::to_value(HubChatSession {
            watch: true,
            ..session
        })
        .expect("to value");
        assert_eq!(offered["watch"], serde_json::json!(true));
    }

    /// The box an agent on another backend runs on is said only for such an
    /// agent, and an older desktop says it of none (#2247).
    #[test]
    fn the_box_an_agent_runs_on_is_optional_both_ways() {
        let older = serde_json::json!({
            "agent_id": "agent-1",
            "provider_id": "claude",
            "box_id": "this-laptop",
            "box_label": "Laptop",
        });
        let read: HubChatSession = serde_json::from_value(older.clone()).expect("reads");
        assert_eq!(read.runs_on, None);
        assert_eq!(serde_json::to_value(&read).expect("to value"), older);
        let on_a_host = HubChatSession {
            runs_on: Some("host-build".to_string()),
            ..read
        };
        let wire = serde_json::to_value(&on_a_host).expect("to value");
        assert_eq!(wire["runs_on"], "host-build");
        assert_eq!(
            serde_json::from_value::<HubChatSession>(wire).expect("reads"),
            on_a_host
        );
    }

    /// A held message and turn cross only when held, so an older desktop's
    /// answer reads as nothing held, and an older phone, which ignores a
    /// field it does not know, reads a newer desktop's answer as before.
    #[test]
    fn held_is_optional_both_ways() {
        let older = serde_json::json!({
            "kind": "message", "sequence": 4, "role": "user", "text": "Fix the build",
        });
        let read: AgentChatItem = serde_json::from_value(older.clone()).expect("reads");
        assert_eq!(serde_json::to_value(&read).expect("to value"), older);
        let AgentChatItem::Message { held, .. } = read else {
            panic!("not a message: {read:?}");
        };
        assert!(!held);
        let turn: AgentChatTurn =
            serde_json::from_value(serde_json::json!({"turn_id": "turn-1"})).expect("reads");
        assert!(!turn.held);

        let newer = serde_json::to_value(AgentChatTimeline {
            items: vec![AgentChatItem::Message {
                sequence: 4,
                role: AgentChatRole::User,
                text: "Fix the build".to_string(),
                truncated: false,
                held: true,
                client_message_id: None,
                notice: None,
            }],
            turn: Some(AgentChatTurn {
                turn_id: "turn-1".to_string(),
                held: true,
                cannot_stop: false,
            }),
            ..timeline(Vec::new())
        })
        .expect("to value");
        assert_eq!(newer["items"][0]["held"], serde_json::json!(true));
        assert_eq!(newer["turn"]["held"], serde_json::json!(true));
        let later: AgentChatItem = serde_json::from_value(serde_json::json!({
            "kind": "message", "sequence": 4, "role": "user", "text": "Fix the build",
            "a_later_field": true,
        }))
        .expect("an unknown field is ignored");
        assert_eq!(later.sequence(), Some(4));
    }

    /// A turn that can't be stopped crosses only as such, so an older
    /// desktop's turn reads as one that can (#4082).
    #[test]
    fn a_turn_that_cannot_be_stopped_is_optional_both_ways() {
        let older = serde_json::json!({"turn_id": "turn-1"});
        let read: AgentChatTurn = serde_json::from_value(older.clone()).expect("reads");
        assert!(!read.cannot_stop);
        assert_eq!(serde_json::to_value(&read).expect("to value"), older);
        let newer = AgentChatTurn {
            cannot_stop: true,
            ..read
        };
        let wire = serde_json::to_value(&newer).expect("to value");
        assert_eq!(
            wire,
            serde_json::json!({"turn_id": "turn-1", "cannot_stop": true})
        );
        assert_eq!(
            serde_json::from_value::<AgentChatTurn>(wire).expect("reads"),
            newer
        );
    }

    /// A failed turn reaches the phone with its reason, its provider's cause
    /// and words under the turn's prompt id, and which failure is the latest.
    /// An older desktop's rows read as before, and an older phone, which
    /// ignores the new fields and reads the cause as `Unknown`, shows the
    /// status and the words as it does today.
    #[test]
    fn a_failed_turn_carries_its_reason_and_cause_both_ways() {
        let newer = serde_json::to_value(AgentChatTimeline {
            items: vec![
                AgentChatItem::TurnFailureCause {
                    sequence: 5,
                    client_message_id: Some("prompt-1".to_string()),
                    error: Some("server_error".to_string()),
                    status: Some(529),
                    required_runtime_version: None,
                },
                AgentChatItem::Error {
                    sequence: 6,
                    message: "Overloaded".to_string(),
                    code: Some("provider_assistant_error".to_string()),
                    client_message_id: Some("prompt-1".to_string()),
                },
                AgentChatItem::Status {
                    sequence: 7,
                    state: AgentChatStatus::TurnFailed,
                    reason: Some("provider_error".to_string()),
                    client_message_id: Some("prompt-1".to_string()),
                },
            ],
            turn: None,
            latest_failure: Some(AgentChatLatestFailure {
                sequence: 7,
                user_input: Some("Fix the build".to_string()),
            }),
            ..timeline(Vec::new())
        })
        .expect("to value");
        assert_eq!(
            newer["items"],
            serde_json::json!([
                {"kind": "turn_failure_cause", "sequence": 5, "client_message_id": "prompt-1",
                 "error": "server_error", "status": 529},
                {"kind": "error", "sequence": 6, "message": "Overloaded",
                 "code": "provider_assistant_error", "client_message_id": "prompt-1"},
                {"kind": "status", "sequence": 7, "state": "turn_failed",
                 "reason": "provider_error", "client_message_id": "prompt-1"},
            ])
        );
        assert_eq!(
            newer["latest_failure"],
            serde_json::json!({"sequence": 7, "user_input": "Fix the build"})
        );

        let older = serde_json::json!([
            {"kind": "error", "sequence": 6, "message": "Overloaded"},
            {"kind": "status", "sequence": 7, "state": "turn_failed"},
        ]);
        let read: Vec<AgentChatItem> = serde_json::from_value(older.clone()).expect("reads");
        assert_eq!(serde_json::to_value(&read).expect("to value"), older);
        let timeline: AgentChatTimeline = serde_json::from_value(serde_json::json!({
            "provider_id": "claude", "latest": 7,
        }))
        .expect("reads");
        assert_eq!(timeline.latest_failure, None);
    }

    /// The phone sends a failed turn's message again only whole: one too
    /// long to cross whole, or blank, is not offered.
    #[test]
    fn a_failed_turns_message_crosses_only_whole() {
        let failed = |user_input: &str| {
            HubAgentChatTimelineResult::timeline(AgentChatTimeline {
                latest_failure: Some(AgentChatLatestFailure {
                    sequence: 7,
                    user_input: Some(user_input.to_string()),
                }),
                ..timeline(Vec::new())
            })
            .timeline
            .and_then(|timeline| timeline.latest_failure)
            .and_then(|failure| failure.user_input)
        };
        assert_eq!(failed("Fix the build").as_deref(), Some("Fix the build"));
        assert_eq!(failed(&"x".repeat(MAX_AGENT_CHAT_TEXT_BYTES + 1)), None);
        assert_eq!(failed("  "), None);
    }

    #[test]
    fn action_ids_must_be_able_to_name_backend_ids() {
        assert!(valid_action_id("send-1f3a.2:b_c"));
        assert!(!valid_action_id(""));
        assert!(!valid_action_id("-leading"));
        assert!(!valid_action_id("has space"));
        assert!(!valid_action_id("slash/inside"));
        assert!(!valid_action_id(
            &"a".repeat(MAX_AGENT_CHAT_ACTION_ID_BYTES + 1)
        ));
    }
}
