//! One agent session's provider conversation, read and answered from the phone.
//!
//! # What this is
//!
//! The observer chat of the chat-view design: the phone reads the newest
//! user and agent messages of a native Claude Code or Codex session, and types
//! one prompt into that agent while it waits for input, or during a turn where
//! the catalog entry carries `prompt_while_working`. It never owns the
//! provider process and never shares it — the terminal stays the other view of
//! the same agent.
//!
//! # Why the desktop answers
//!
//! The provider transcript and the prompt admission both already live there:
//! the transcript reader is the one the desktop's own response view uses, and
//! the prompt goes through the Hmux Host's agent-prompt input, which writes
//! only when the Host itself observes the agent idle — or, for a provider
//! whose prompt takes typed input during a turn, the program reporting it
//! works — without attention, on the expected conversation. This document
//! only carries the question and the answer, so neither rule gains a second
//! owner.
//!
//! # Why the cursor
//!
//! Re-reading a transcript means scanning a provider file that can be tens of
//! megabytes, and the phone polls while the chat is open. The answer carries a
//! [`ConversationCursor`] made of facts the Host already holds; a client that
//! echoes it as `after` gets `unchanged`, without the file being read, until a
//! turn starts or completes or the process or conversation changes
//! ([`ConversationCursor::same_turns_as`]). A turn starting re-reads once, so
//! the prompt that started it shows.
//!
//! The cursor also says where the answer's read of the transcript ended
//! ([`TranscriptPosition`]). While the Host reports the agent working, a
//! request whose `after` carries it is answered with only what the provider
//! appended since ([`TranscriptOutcome::Appended`]), or `unchanged` when that
//! holds no entry: the desktop reads from that position to the end, never
//! the whole file again. Text the agent writes in the middle of a turn shows
//! as it is written. An older phone never echoes the position, so it keeps
//! the per-turn answers.
//!
//! # Being told of a change
//!
//! While the chat is shown and the agent works, the phone holds one
//! `ConversationWatchV1` stream open ([`HubConversationWatchEvent`]). The
//! desktop follows the transcript's file the way its own conversation view
//! does and writes [`WatchSignal::Changed`] when the provider writes to it,
//! at most once per coalescing window; the phone then asks with its cursor
//! and receives what was appended. The stream carries no conversation text.
//! The phone keeps its interval as the fallback, and only watches a session
//! whose catalog entry says the desktop answers
//! (`HubCatalogEntry::conversation_watch`).
//!
//! A phone that reaches a server over SSH asks that server's gateway instead,
//! where each read is a new exec channel. So its stream carries the answers
//! themselves ([`ConversationFollowEvent`]): one exec channel for the turn,
//! each document what was appended since the one before, paced as every
//! watch is.
//!
//! # Why the prompt is short
//!
//! The prompt rides in the greeting, whose frame is `MAX_HELLO_BYTES`, so it is
//! bounded by [`MAX_AGENT_PROMPT_BYTES`]; [`normalize_agent_prompt`] is the
//! check both sides apply. A longer prompt needs a data frame after the greeting, the
//! way `StageSessionFileV1` sends a file — that is milestone 2.
//!
//! # What does not cross
//!
//! Message text, and the tool calls between the messages by name and state
//! only ([`ConversationTool`], #2015): tool inputs and outputs, file paths of
//! the transcript and anything about the provider account stay on the
//! computer or server that answers. The agent's running background work
//! crosses in its own answer as
//! the model-written descriptions only (`background_work.rs`); commands and
//! tool inputs and outputs never do.
//!
//! # Why images cross by reference
//!
//! A person's message names the images they attached ([`ConversationImage`]):
//! where its transcript record holds each one, its type and its sizes, never
//! its bytes. A conversation with many screenshots is read on every poll, so
//! it stays a few bytes a picture. The phone reads one image's bytes
//! (`ConversationImageV1`, [`HubConversationImageResult`]) only when it shows
//! that image, from the conversation the Host observes now, and only from a
//! message of the person's.
//!
//! # Why a separate version
//!
//! Like `session_account`, so a phone that meets a desktop speaking another
//! version of this document loses the chat only, not the session list.

use crate::agent_chat::AgentChatNoticeRemote;
use crate::frame::{self, FrameError};
use crate::versioned::{Document, DocumentError};
use crate::watch::{MAX_WATCH_EVENT_BYTES, WatchSignal};
use serde::{Deserialize, Serialize};
use std::io::Read;

mod tools;

pub use tools::{ConversationTool, ConversationToolResult};

/// The version this build speaks.
pub const HUB_CONVERSATION_VERSION: u16 = 1;

/// One transcript answer's limit. It is the catalog's limit: a conversation is
/// at least as long as a session list, and the phone already reads that much.
pub const MAX_TRANSCRIPT_BYTES: usize = 4 * 1024 * 1024;

/// One prompt answer's limit. It never carries text.
pub const MAX_PROMPT_RESULT_BYTES: usize = 16 * 1024;

/// The most entries one answer carries, and the number an absent `limit` asks
/// for.
pub const MAX_TRANSCRIPT_ENTRIES: usize = 200;

/// The longest text one entry (or the final response) carries. Longer text is
/// cut on a character boundary and the entry says so, so one pasted log
/// cannot push every other message out of the frame.
pub const MAX_ENTRY_TEXT_BYTES: usize = 64 * 1024;

/// The most images one entry names. A message with more shows its first
/// ones; the desktop's transcript reader references no more.
pub const MAX_ENTRY_IMAGES: usize = 20;

/// The largest image one image answer carries, decoded: the phone's own limit
/// for an image it pastes (`session_file`), so the phone never reads a larger
/// frame than it already sends.
pub const MAX_CONVERSATION_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// One image answer's limit: the image in base64 and the fields around it.
pub const MAX_IMAGE_RESULT_BYTES: usize =
    (MAX_CONVERSATION_IMAGE_BYTES as usize).div_ceil(3) * 4 + 4 * 1024;

/// Room kept free for the fields around the entries when they are fitted to
/// the frame.
const FRAME_SLACK_BYTES: usize = 1024;

/// The longest prompt one `AgentPromptV1` carries, in UTF-8 bytes, after
/// [`normalize_agent_prompt`].
///
/// The prompt rides in the greeting next to the device token and the ids. A
/// normalized prompt at most doubles when written as JSON (quotes,
/// backslashes, line feeds and tabs are its only escaped characters), so at
/// this length the greeting always fits `MAX_HELLO_BYTES` with ids of up to
/// 256 bytes. A longer prompt needs a data frame after the greeting
/// (milestone 2).
pub const MAX_AGENT_PROMPT_BYTES: usize = 3 * 1024;

/// Who said it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationRole {
    User,
    Agent,
}

/// One message of the conversation, oldest first in an answer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationEntry {
    pub role: ConversationRole,
    /// What was said. For a [`Self::summary`], the command the person typed
    /// for it, or empty: what an older phone shows in its place.
    pub text: String,
    /// The text was longer than [`MAX_ENTRY_TEXT_BYTES`] and was cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The images the person attached, in their message's order, by
    /// reference: at most [`MAX_ENTRY_IMAGES`]. Only a side that answers
    /// `ConversationImageV1` names them, so the phone never asks one that
    /// cannot answer. Absent from older desktops; an older phone ignores it
    /// and shows the text as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ConversationImage>,
    /// The pictures the person attached as files, in their message's order,
    /// by reference: at most [`MAX_ENTRY_IMAGES`]. Each is a reference line
    /// of the message's words that names a picture in this computer's chat
    /// attachments. Only a side that answers `ConversationAttachmentV1`
    /// names them; an older phone ignores them and shows the words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ConversationAttachment>,
    /// The provider compacted the conversation here: the phone draws one
    /// folded row for the entry, which nobody said, instead of its text.
    /// Absent from older desktops and gateways. An older phone ignores it
    /// and shows the text: the typed command as the person's message, and
    /// nothing for an empty one, as every phone leaves an empty entry out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub summary: Option<ConversationSummary>,
    /// Dure wrote this message, which the provider records as the person's:
    /// the phone draws its row instead of their bubble. Absent from the
    /// person's own messages, and from older desktops and gateways, whose
    /// entries keep today's bubble. An older phone ignores it and shows the
    /// text as written.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub origin: Option<ConversationOrigin>,
}

/// What wrote a message the provider records as the person's, when they did
/// not.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConversationOrigin {
    /// Dure woke the agent to read its inbox. The prompt is for the agent,
    /// so the phone shows who wrote and what about instead.
    InboxWake(InboxWake),
    /// A kind a later computer sends: the phone shows the entry's text.
    #[serde(other)]
    Unknown,
}

/// The most inbox messages one wake's entry names. A digest of more says
/// how many it stands for, and the phone counts the rest.
pub const MAX_WAKE_MESSAGES: usize = 50;

/// An inbox wake: how many messages its prompt stands for, and those the
/// computer names.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboxWake {
    /// How many messages the prompt says it stands for: one, or a digest's
    /// count.
    pub messages: u64,
    /// The messages the computer names: the one the prompt names, then the
    /// others written with it, oldest first, at most [`MAX_WAKE_MESSAGES`]
    /// whose texts fit one message's [`MAX_ENTRY_TEXT_BYTES`] together; the
    /// phone counts the rest. Empty from a side that keeps no inbox, or for a
    /// message it no longer has: the phone then says only that one arrived.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<InboxMessage>,
}

/// One message a wake told the agent about, or the answer to a question it
/// asked: who sent it, as the computer recorded it, its title and its text.
/// None of the sender's parts is an authenticated identity.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboxMessage {
    /// What the phone keys the message's row by.
    pub interaction_id: String,
    /// The Agent the computer recorded as its sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// That Agent's name on the computer, while it still has the Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// The label the sender chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// An agent on another backend, as the computer's link there read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<AgentChatNoticeRemote>,
    /// A link framed it around another machine's text, which the quote that
    /// ends it holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub framed: bool,
    /// The message's title, or the question's.
    pub title: String,
    /// The message, or the answer.
    pub text: String,
    /// The text was cut to fit the entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// One picture a person attached as a file: the `index`th reference line of
/// the message whose transcript record starts at byte `record`. A request
/// for its bytes echoes both; no path crosses.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationAttachment {
    pub record: u64,
    pub index: u32,
}

/// A compaction: the summary the agent goes on from, and what led to it.
/// Each field reads on its own, so one a phone cannot read is left at its
/// default rather than failing the answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationSummary {
    /// The summary as Markdown; empty when the provider kept it to itself.
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "lenient"
    )]
    pub text: String,
    /// The text was longer than [`MAX_ENTRY_TEXT_BYTES`] and was cut.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "lenient"
    )]
    pub truncated: bool,
    /// The provider compacted by itself, as the conversation outgrew what
    /// its model reads.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "lenient"
    )]
    pub automatic: bool,
    /// When the provider recorded it, in Unix milliseconds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub at_ms: Option<u64>,
}

/// A field that reads as its default when its value is of another shape.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// A list each of whose items reads on its own: one of another shape is left
/// out, and so is a list that is not one, rather than failing the answer.
fn lenient_items<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

/// One image a person attached to a message: the `index`th image of the
/// transcript record that starts at byte `record`. A request for its bytes
/// echoes both.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationImage {
    pub record: u64,
    pub index: u32,
    /// The media type the provider recorded; empty when it named none.
    #[serde(default)]
    pub media_type: String,
    /// Its size decoded; 0 for an image the record does not hold inline.
    #[serde(default)]
    pub byte_size: u64,
    /// The pixel size its header names, so the phone holds its place before
    /// the bytes arrive; absent when the header names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The number of the `[Image #N]` token that stands for it in the
    /// entry's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste_id: Option<u32>,
}

/// What the desktop observed when it answered. Echo it back as `after`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationCursor {
    /// The provider process. Moves when it is replaced.
    pub terminal_epoch: String,
    /// Moves when the provider starts another conversation in the same
    /// process.
    pub conversation_id: String,
    /// Moves when a turn completes.
    pub turn_completed_count: u64,
    /// The Host observes a turn running: the agent is working on a prompt
    /// (background work after a turn ended does not count). It turns true
    /// when a turn starts — the prompt that started it, from the phone or the
    /// terminal, is then in the transcript — and false when the turn ends.
    pub turn_open: bool,
    /// The Host's agent runtime revision. Reported, not compared: it moves on
    /// every runtime change, progress included, so deciding `unchanged` on it
    /// would re-read the transcript on every poll while the agent works. A
    /// client can use it to see that the agent's state moved (attention was
    /// raised, for example) without asking for the transcript again.
    pub runtime_revision: u64,
    /// Where the answer's read of the transcript ended. Not compared by
    /// [`Self::same_turns_as`]: while the agent works, the side that answers
    /// (the desktop hub or a server's gateway) reads what was appended from
    /// here instead. Absent from older desktops and gateways, and from an
    /// answer that read no transcript to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<TranscriptPosition>,
}

/// Where one read of a provider transcript ended: just past its last whole
/// record, in the file it read. The phone keeps it opaque and echoes it in
/// `after`; the side that answers reads what was appended from here.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranscriptPosition {
    /// A byte offset in the transcript's file.
    pub offset: u64,
    /// The answering side's name for that file, which a file renamed over the
    /// transcript does not share: what was appended to another file is never
    /// read from this offset, and the transcript is read whole instead.
    pub file: String,
}

impl ConversationCursor {
    /// Nothing the transcript depends on moved between `self` and `other`:
    /// the same process, the same conversation, no turn started or
    /// completed. This is the rule the desktop answers `unchanged` by; one
    /// turn therefore costs two transcript reads however long it runs.
    #[must_use]
    pub fn same_turns_as(&self, other: &Self) -> bool {
        self.terminal_epoch == other.terminal_epoch
            && self.conversation_id == other.conversation_id
            && self.turn_completed_count == other.turn_completed_count
            && self.turn_open == other.turn_open
    }
}

/// Why the desktop did not answer with a transcript, or did not write a prompt.
///
/// The screen branches on this; `detail` is for a person. A code a later
/// build adds reads as [`Self::Unknown`] instead of breaking the answer.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationRefusal {
    /// This desktop serves no such session.
    SessionNotFound,
    /// The session runs on a remote host this desktop reaches over SSH; its
    /// conversation is not served yet.
    RemoteUnsupported,
    /// The session is not a native Claude Code or Codex agent (a shell, for
    /// example), or its Host cannot take an agent prompt.
    UnsupportedRuntime,
    /// The agent has not reported which conversation it is on yet.
    ConversationUnknown,
    /// The provider's transcript could not be read.
    TranscriptUnavailable,
    /// The agent is working (and does not take a prompt now), starting or
    /// has exited; nothing was written.
    NotIdle,
    /// The agent is waiting for an approval or an answer in the terminal;
    /// nothing was written.
    AttentionPending,
    /// The provider process or its conversation is no longer the one the
    /// request expected; nothing was written.
    IdentityChanged,
    /// Someone has typed into the terminal without submitting; nothing was
    /// written, so their draft is not merged with the prompt.
    InputDraftPending,
    /// The request itself is unusable (an empty or too long prompt, for
    /// example).
    InvalidRequest,
    /// The approval an answer named was already answered, in the terminal or
    /// elsewhere, or another took its place; nothing was written.
    AttentionChanged,
    /// The desktop could not observe or attach to the session's Host in time,
    /// or its transport did not answer. The agent may well be alive — on a
    /// busy desktop this happens — so ask again; nothing was written.
    ProbeTimeout,
    /// The desktop could not reach the session or answer at all (the session
    /// exited, for example).
    Unavailable,
    /// This phone has attached as many prompt pictures as this computer takes
    /// for now; nothing was read or saved. Ask again later.
    RateLimited,
    /// The person has not allowed this phone to answer for them yet, which they
    /// do in the app on the computer; nothing was written.
    PhoneNotAllowed,
    #[serde(other)]
    Unknown,
}

/// What a transcript answer holds.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptOutcome {
    /// Here are the newest entries.
    Transcript,
    /// Nothing moved since the cursor the request carried. No entries.
    Unchanged,
    /// What the provider appended since the request's `after`: the entries
    /// that follow the ones that cursor's answer held, oldest first. Answered
    /// only to an `after` that carries a [`TranscriptPosition`], which older
    /// phones never send.
    Appended,
    /// No transcript. `code` says why.
    Refused,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubConversationTranscriptResult {
    pub hub_conversation_version: u16,
    pub outcome: TranscriptOutcome,
    /// The provider id the Host reported (`claude`, `codex`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// Oldest first. Empty unless the outcome is `transcript` or
    /// `appended`.
    #[serde(default)]
    pub entries: Vec<ConversationEntry>,
    /// The tool calls between the entries, oldest first, each placed by
    /// [`ConversationTool::after_entries`]. Absent from older desktops and
    /// gateways and from a reader that reads the text only; an older phone
    /// ignores them and shows the messages.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_items"
    )]
    pub tools: Vec<ConversationTool>,
    /// How calls the answers before an `appended` one hold ended.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_items"
    )]
    pub tool_results: Vec<ConversationToolResult>,
    /// The agent's last answer when its latest turn is complete; absent while
    /// a turn is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_response: Option<String>,
    /// `entries` start at the beginning of the conversation: nothing older
    /// was left out by `limit`, by the frame, or by the provider reader.
    #[serde(default)]
    pub history_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ConversationCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConversationRefusal>,
    /// A sentence for a person. The screen branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The parts of a transcript before they are fitted to one answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptParts {
    pub provider: String,
    pub conversation_id: String,
    /// Oldest first, as the provider reader returns them.
    pub entries: Vec<ConversationEntry>,
    /// The calls between `entries`, placed among them.
    pub tools: Vec<ConversationTool>,
    /// How calls the reads before this one hold ended.
    pub tool_results: Vec<ConversationToolResult>,
    pub final_response: Option<String>,
    pub history_complete: bool,
    pub cursor: ConversationCursor,
}

impl HubConversationTranscriptResult {
    /// The newest `limit` entries that fit in one frame, each with the calls
    /// made after it: a call belongs to the entry before it, and the calls
    /// before the first entry stay only while every entry does.
    ///
    /// Absent `limit` asks for [`MAX_TRANSCRIPT_ENTRIES`]; a larger one reads
    /// as that maximum, and zero returns the cursor and the final response
    /// only. Leaving older entries or calls out clears `history_complete`.
    #[must_use]
    pub fn transcript(parts: TranscriptParts, limit: Option<u32>) -> Self {
        Self::transcript_within(parts, limit, MAX_TRANSCRIPT_BYTES)
    }

    /// [`Self::transcript`] for a carrier whose frame holds at most
    /// `max_bytes`: the newest entries that fit it.
    #[must_use]
    pub fn transcript_within(parts: TranscriptParts, limit: Option<u32>, max_bytes: usize) -> Self {
        let TranscriptParts {
            provider,
            conversation_id,
            entries,
            tools,
            tool_results,
            final_response,
            mut history_complete,
            cursor,
        } = parts;
        let limit = effective_limit(limit);
        let read = entries.len();
        let skipped = read.saturating_sub(limit);
        history_complete &= skipped == 0;
        let mut entries: Vec<ConversationEntry> =
            entries.into_iter().skip(skipped).map(bounded).collect();
        let tools = tools::calls_for_entries(tools, read, skipped, limit > 0);
        let final_response = final_response.map(|mut text| {
            truncate_on_char_boundary(&mut text, MAX_ENTRY_TEXT_BYTES);
            text
        });
        let mut result = Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome: TranscriptOutcome::Transcript,
            provider: Some(provider),
            conversation_id: Some(conversation_id),
            entries: Vec::new(),
            tools: Vec::new(),
            tool_results,
            final_response,
            history_complete,
            cursor: Some(cursor),
            code: None,
            detail: None,
        };
        // Fill from the newest entry backwards, each with the calls after it,
        // until the frame is full; the calls before the first entry last.
        let budget = max_bytes.saturating_sub(serialized_len(&result) + FRAME_SLACK_BYTES);
        let call_bytes = tools::call_bytes_by_place(&tools, entries.len());
        let mut used = 0usize;
        let mut first_kept = entries.len();
        for (index, entry) in entries.iter().enumerate().rev() {
            // One more for the separating comma.
            let size = entry_json_len(entry)
                .saturating_add(1)
                .saturating_add(call_bytes[index + 1]);
            if used.saturating_add(size) > budget {
                break;
            }
            used += size;
            first_kept = index;
        }
        let leading = first_kept == 0 && used.saturating_add(call_bytes[0]) <= budget;
        if first_kept > 0 || (!leading && call_bytes[0] > 0) {
            result.history_complete = false;
        }
        let count = entries.len();
        entries.drain(..first_kept);
        result.entries = entries;
        result.tools = tools::calls_for_entries(tools, count, first_kept, leading);
        result
    }

    /// What was appended since the request's `after`, when every appended
    /// entry and call fits one answer of `limit` entries; `None` when some
    /// would be left out, and only a newest-entries answer
    /// ([`Self::transcript`]) tells the phone where its messages stop
    /// joining.
    #[must_use]
    pub fn appended(parts: TranscriptParts, limit: Option<u32>) -> Option<Self> {
        Self::appended_within(parts, limit, MAX_TRANSCRIPT_BYTES)
    }

    /// [`Self::appended`] for a carrier whose frame holds at most
    /// `max_bytes`: `None` when the appended entries and calls do not all fit
    /// it.
    #[must_use]
    pub fn appended_within(
        parts: TranscriptParts,
        limit: Option<u32>,
        max_bytes: usize,
    ) -> Option<Self> {
        let appended = (parts.entries.len(), parts.tools.len());
        let mut result = Self::transcript_within(
            TranscriptParts {
                final_response: None,
                history_complete: false,
                ..parts
            },
            limit,
            max_bytes,
        );
        ((result.entries.len(), result.tools.len()) == appended).then(|| {
            result.outcome = TranscriptOutcome::Appended;
            result
        })
    }

    /// Nothing moved since `cursor`.
    #[must_use]
    pub fn unchanged(
        provider: String,
        conversation_id: String,
        cursor: ConversationCursor,
    ) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome: TranscriptOutcome::Unchanged,
            provider: Some(provider),
            conversation_id: Some(conversation_id),
            entries: Vec::new(),
            tools: Vec::new(),
            tool_results: Vec::new(),
            final_response: None,
            history_complete: false,
            cursor: Some(cursor),
            code: None,
            detail: None,
        }
    }

    #[must_use]
    pub fn refused(code: ConversationRefusal, detail: impl Into<String>) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome: TranscriptOutcome::Refused,
            provider: None,
            conversation_id: None,
            entries: Vec::new(),
            tools: Vec::new(),
            tool_results: Vec::new(),
            final_response: None,
            history_complete: false,
            cursor: None,
            code: Some(code),
            detail: Some(detail.into()),
        }
    }
}

/// The longest refusal detail one watch frame carries.
const MAX_WATCH_DETAIL_BYTES: usize = 2 * 1024;

/// One frame on a `ConversationWatchV1` stream. The stream ends when the
/// transcript's follow ends or the phone closes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubConversationWatchEvent {
    pub hub_conversation_version: u16,
    pub signal: WatchSignal,
    #[serde(
        default,
        skip_serializing_if = "crate::agent_context::LoadUpdate::unchanged"
    )]
    pub agent_load: crate::agent_context::LoadUpdate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConversationRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HubConversationWatchEvent {
    #[must_use]
    pub fn signal(signal: WatchSignal) -> Self {
        Self {
            agent_load: Default::default(),
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            signal,
            code: None,
            detail: None,
        }
    }

    #[must_use]
    pub fn refused(code: ConversationRefusal, detail: impl Into<String>) -> Self {
        let mut detail = detail.into();
        truncate_on_char_boundary(&mut detail, MAX_WATCH_DETAIL_BYTES);
        Self {
            agent_load: Default::default(),
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            signal: WatchSignal::Refused,
            code: Some(code),
            detail: Some(detail),
        }
    }
}

/// One document of a followed transcript: what `hmux mobile-gateway` writes
/// on a `conversation_follow` stream, which a phone that reaches a server
/// over SSH holds while the chat is shown and the agent works. It is the
/// watch's signal, with the answer itself rather than a request to read: a
/// read over SSH costs a new exec channel, so the stream carries what a
/// transcript request would have answered. With every signal but `quiet`,
/// `answer` is the answer for the cursor of the stream's previous answer
/// (the first, `watching`, for the request's `after`): what was appended, the
/// newest messages, `unchanged`, or the refusal that ends the stream.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationFollowEvent {
    pub hub_conversation_version: u16,
    pub signal: WatchSignal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<HubConversationTranscriptResult>,
}

impl ConversationFollowEvent {
    /// The room the event's own fields take around its answer: an answer
    /// fitted to a frame this much smaller fits the frame as an event.
    pub const ENVELOPE_BYTES: usize = 256;

    /// Nothing changed for a while: the stream is alive.
    #[must_use]
    pub fn quiet() -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            signal: WatchSignal::Quiet,
            answer: None,
        }
    }

    /// `signal` with its answer. A refusal is always `refused`, whatever
    /// moved the stream to answer.
    #[must_use]
    pub fn answered(signal: WatchSignal, answer: HubConversationTranscriptResult) -> Self {
        let signal = if answer.outcome == TranscriptOutcome::Refused {
            WatchSignal::Refused
        } else {
            signal
        };
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            signal,
            answer: Some(answer),
        }
    }
}

/// What happened to a prompt.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPromptState {
    /// The Host admitted the prompt and wrote it, with its submit, to the
    /// agent's terminal. It shows as the next user turn of the transcript.
    WrittenToPty,
    /// With agent_load_v1 only. Accepted into the agent's handover queue.
    Waiting,
    /// Nothing was written. `code` says why.
    Refused,
    /// The answer was lost after writing may have started. Read the
    /// transcript before sending the same prompt again.
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentPromptResult {
    pub hub_conversation_version: u16,
    pub state: AgentPromptState,
    /// The Host's terminal record that carried the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    /// The provider process the prompt reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConversationRefusal>,
    /// A sentence for a person. The screen branches on `state` and `code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// With `rate_limited`: how long until this phone may send a prompt with
    /// pictures again. A wait and not a moment, so the two clocks need not
    /// agree. Absent otherwise and from older desktops; an older phone
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl HubAgentPromptResult {
    #[must_use]
    pub fn waiting() -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            state: AgentPromptState::Waiting,
            record_id: None,
            terminal_epoch: None,
            code: None,
            detail: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn written(terminal_epoch: impl Into<String>, record_id: impl Into<String>) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            state: AgentPromptState::WrittenToPty,
            record_id: Some(record_id.into()),
            terminal_epoch: Some(terminal_epoch.into()),
            code: None,
            detail: None,
            retry_after_ms: None,
        }
    }

    /// Refused as `rate_limited`, until `wait` from now.
    #[must_use]
    pub fn rate_limited(wait: std::time::Duration, detail: impl Into<String>) -> Self {
        Self {
            retry_after_ms: Some(u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)),
            ..Self::refused(ConversationRefusal::RateLimited, detail)
        }
    }

    #[must_use]
    pub fn refused(code: ConversationRefusal, detail: impl Into<String>) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            state: AgentPromptState::Refused,
            record_id: None,
            terminal_epoch: None,
            code: Some(code),
            detail: Some(detail.into()),
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            state: AgentPromptState::Unknown,
            record_id: None,
            terminal_epoch: None,
            code: None,
            detail: Some(detail.into()),
            retry_after_ms: None,
        }
    }
}

/// What an image answer holds.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageOutcome {
    /// Here are the image's bytes.
    Image,
    /// The message holds no image there that the phone can show: it is not
    /// held inline, is not a PNG, JPEG, GIF or WebP, or is larger than
    /// [`MAX_CONVERSATION_IMAGE_BYTES`]. Asking again gives the same answer.
    Unavailable,
    /// No image. `code` says why.
    Refused,
}

/// The answer to `ConversationImageV1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubConversationImageResult {
    pub hub_conversation_version: u16,
    pub outcome: ImageOutcome,
    /// The image's media type, as the provider recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// The image's bytes in base64, as the provider stored them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConversationRefusal>,
    /// A sentence for a person. The screen branches on `outcome` and `code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HubConversationImageResult {
    #[must_use]
    pub fn image(media_type: impl Into<String>, data_b64: impl Into<String>) -> Self {
        Self {
            media_type: Some(media_type.into()),
            data_b64: Some(data_b64.into()),
            ..Self::empty(ImageOutcome::Image)
        }
    }

    #[must_use]
    pub fn unavailable() -> Self {
        Self::empty(ImageOutcome::Unavailable)
    }

    #[must_use]
    pub fn refused(code: ConversationRefusal, detail: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            detail: Some(detail.into()),
            ..Self::empty(ImageOutcome::Refused)
        }
    }

    fn empty(outcome: ImageOutcome) -> Self {
        Self {
            hub_conversation_version: HUB_CONVERSATION_VERSION,
            outcome,
            media_type: None,
            data_b64: None,
            code: None,
            detail: None,
        }
    }
}

/// One document of a server's answer to a message's pictures attached as
/// files (the Hmux mobile gateway's per-record request, #1749): the reference
/// line a picture stands on, beside its answer. A refusal of the whole
/// request is one document with no line.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachedPictureAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(flatten)]
    pub answer: HubConversationImageResult,
}

/// How many entries a request's `limit` asks for.
#[must_use]
pub fn effective_limit(limit: Option<u32>) -> usize {
    limit.map_or(MAX_TRANSCRIPT_ENTRIES, |limit| {
        usize::try_from(limit).map_or(MAX_TRANSCRIPT_ENTRIES, |limit| {
            limit.min(MAX_TRANSCRIPT_ENTRIES)
        })
    })
}

fn bounded(mut entry: ConversationEntry) -> ConversationEntry {
    entry.truncated |= truncate_on_char_boundary(&mut entry.text, MAX_ENTRY_TEXT_BYTES);
    entry.images.truncate(MAX_ENTRY_IMAGES);
    entry.attachments.truncate(MAX_ENTRY_IMAGES);
    if let Some(summary) = entry.summary.as_mut() {
        summary.truncated |= truncate_on_char_boundary(&mut summary.text, MAX_ENTRY_TEXT_BYTES);
    }
    if let Some(ConversationOrigin::InboxWake(wake)) = entry.origin.as_mut() {
        fit_told(&mut wake.told);
    }
    entry
}

/// A wake's messages as one entry carries them: the first
/// [`MAX_WAKE_MESSAGES`], oldest first, while their texts fit one message's
/// [`MAX_ENTRY_TEXT_BYTES`] together. The first is cut to fit when it alone
/// does not; the ones after the last that fits are left out whole, as the
/// app's read leaves them out, and the phone counts them. A message the
/// entry names keeps its whole opening, which titles one `dure send` wrote.
fn fit_told(told: &mut Vec<InboxMessage>) {
    told.truncate(MAX_WAKE_MESSAGES);
    let mut left = MAX_ENTRY_TEXT_BYTES;
    let mut kept = 0;
    for message in told.iter_mut() {
        if kept > 0 && message.text.len() > left {
            break;
        }
        message.truncated |= truncate_on_char_boundary(&mut message.text, left);
        left -= message.text.len();
        kept += 1;
    }
    told.truncate(kept);
}

/// Cut `text` to at most `limit` bytes without splitting a character.
pub(crate) fn truncate_on_char_boundary(text: &mut String, limit: usize) -> bool {
    if text.len() <= limit {
        return false;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

pub(crate) fn serialized_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// The bytes `serde_json` writes for one entry, counted without writing its
/// text: the text is the part that can be long.
fn entry_json_len(entry: &ConversationEntry) -> usize {
    let role = match entry.role {
        ConversationRole::User => "user".len(),
        ConversationRole::Agent => "agent".len(),
    };
    // {"role":"<role>","text":<text>} and, when cut, ,"truncated":true
    let truncated = if entry.truncated {
        r#","truncated":true"#.len()
    } else {
        0
    };
    // and, when it names images, ,"images":[…], a few short fields each
    let images = if entry.images.is_empty() {
        0
    } else {
        r#","images":"#.len() + serialized_len(&entry.images)
    };
    let attachments = if entry.attachments.is_empty() {
        0
    } else {
        r#","attachments":"#.len() + serialized_len(&entry.attachments)
    };
    // and, for a compaction, ,"summary":{…}, whose text can be long too
    let summary = entry.summary.as_ref().map_or(0, |summary| {
        r#","summary":"#.len() + summary_json_len(summary)
    });
    // and, for Dure's message, ,"origin":{…}, bounded by `bounded`
    let origin = entry
        .origin
        .as_ref()
        .map_or(0, |origin| r#","origin":"#.len() + serialized_len(origin));
    r#"{"role":"","text":}"#.len()
        + role
        + json_string_len(&entry.text)
        + truncated
        + images
        + attachments
        + summary
        + origin
}

/// The bytes `serde_json` writes for `summary`, its text counted unwritten.
fn summary_json_len(summary: &ConversationSummary) -> usize {
    let mut fields = Vec::new();
    if !summary.text.is_empty() {
        fields.push(r#""text":"#.len() + json_string_len(&summary.text));
    }
    if summary.truncated {
        fields.push(r#""truncated":true"#.len());
    }
    if summary.automatic {
        fields.push(r#""automatic":true"#.len());
    }
    if let Some(at_ms) = summary.at_ms {
        fields.push(r#""at_ms":"#.len() + at_ms.to_string().len());
    }
    // {…}, with a comma between fields
    2 + fields.iter().sum::<usize>() + fields.len().saturating_sub(1)
}

/// The bytes `serde_json` writes for `text` as a JSON string, quotes included.
fn json_string_len(text: &str) -> usize {
    2 + text
        .chars()
        .map(|character| match character {
            '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2,
            control if u32::from(control) < 0x20 => 6,
            other => other.len_utf8(),
        })
        .sum::<usize>()
}

/// Why a prompt cannot be sent as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentPromptTextError {
    /// Nothing but whitespace.
    Empty,
    /// A control character other than a line break or a tab. Such bytes act
    /// on the agent's terminal rather than reading as text.
    ControlCharacter,
    /// Longer than [`MAX_AGENT_PROMPT_BYTES`].
    TooLong { length: usize, limit: usize },
}

impl std::fmt::Display for AgentPromptTextError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(formatter, "The prompt is empty"),
            Self::ControlCharacter => write!(
                formatter,
                "The prompt contains a control character other than a line break or a tab"
            ),
            Self::TooLong { length, limit } => write!(
                formatter,
                "The prompt is {length} bytes; a prompt sent to an agent can be at most \
                 {limit} bytes. Paste longer text in the terminal"
            ),
        }
    }
}

impl std::error::Error for AgentPromptTextError {}

/// The prompt as it is sent: what a client applies before sending an
/// `AgentPromptV1`, and what the hub applies again before the Host hears of
/// it, so both sides agree on the bytes and on the limit.
///
/// Line breaks become line feeds: `\r\n` and a lone `\r` (what a phone's text
/// field may produce) read as one `\n`. The Host writes the body as a paste
/// followed by its own Enter, and outside bracketed-paste mode a carriage
/// return in the body would submit the prompt in pieces.
///
/// # Errors
/// When the prompt is empty, carries a control character other than a line
/// break or a tab, or is longer than [`MAX_AGENT_PROMPT_BYTES`] once
/// normalized.
pub fn normalize_agent_prompt(text: &str) -> Result<String, AgentPromptTextError> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.trim().is_empty() {
        return Err(AgentPromptTextError::Empty);
    }
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err(AgentPromptTextError::ControlCharacter);
    }
    if text.len() > MAX_AGENT_PROMPT_BYTES {
        return Err(AgentPromptTextError::TooLong {
            length: text.len(),
            limit: MAX_AGENT_PROMPT_BYTES,
        });
    }
    Ok(text)
}

/// Hub side: one transcript answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_transcript(result: &HubConversationTranscriptResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_TRANSCRIPT_BYTES)
}

/// Hub side: one prompt answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_prompt(result: &HubAgentPromptResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_PROMPT_RESULT_BYTES)
}

/// Hub side: one watch event as a frame.
///
/// # Errors
/// When serialization fails or the event exceeds the frame limit.
pub fn encode_watch_event(event: &HubConversationWatchEvent) -> Result<Vec<u8>, FrameError> {
    frame::encode(event, MAX_WATCH_EVENT_BYTES)
}

/// Hub side: one image answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode_image(result: &HubConversationImageResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_IMAGE_RESULT_BYTES)
}

/// Phone side: read an image answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_image<R: Read>(reader: &mut R) -> Result<HubConversationImageResult, DocumentError> {
    read_versioned(reader, MAX_IMAGE_RESULT_BYTES)
}

/// Phone side: read a transcript answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_transcript<R: Read>(
    reader: &mut R,
) -> Result<HubConversationTranscriptResult, DocumentError> {
    read_versioned(reader, MAX_TRANSCRIPT_BYTES)
}

/// Phone side: read a prompt answer. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_prompt<R: Read>(reader: &mut R) -> Result<HubAgentPromptResult, DocumentError> {
    read_versioned(reader, MAX_PROMPT_RESULT_BYTES)
}

/// Phone side: read the next watch event. Another version is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read_watch_event<R: Read>(
    reader: &mut R,
) -> Result<HubConversationWatchEvent, DocumentError> {
    read_versioned(reader, MAX_WATCH_EVENT_BYTES)
}

pub(crate) fn read_versioned<T: serde::de::DeserializeOwned, R: Read>(
    reader: &mut R,
    limit: usize,
) -> Result<T, DocumentError> {
    DOCUMENT.read(reader, limit)
}

const DOCUMENT: Document = Document {
    name: "conversation answer",
    field: "hub_conversation_version",
    version: HUB_CONVERSATION_VERSION,
    unreadable: "Could not read the conversation answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor() -> ConversationCursor {
        ConversationCursor {
            terminal_epoch: "terminal-1".to_string(),
            conversation_id: "conversation-1".to_string(),
            turn_completed_count: 3,
            turn_open: false,
            runtime_revision: 17,
            transcript: None,
        }
    }

    fn entry(role: ConversationRole, text: impl Into<String>) -> ConversationEntry {
        ConversationEntry {
            role,
            text: text.into(),
            truncated: false,
            images: Vec::new(),
            attachments: Vec::new(),
            summary: None,
            origin: None,
        }
    }

    fn image(record: u64, index: u32) -> ConversationImage {
        ConversationImage {
            record,
            index,
            media_type: "image/png".to_string(),
            byte_size: 2_048,
            width: Some(640),
            height: Some(480),
            paste_id: Some(index + 1),
        }
    }

    fn parts(entries: Vec<ConversationEntry>) -> TranscriptParts {
        TranscriptParts {
            provider: "claude".to_string(),
            conversation_id: "conversation-1".to_string(),
            entries,
            tools: Vec::new(),
            tool_results: Vec::new(),
            final_response: Some("Done.".to_string()),
            history_complete: true,
            cursor: cursor(),
        }
    }

    /// A server's answer to a message's attached pictures keys each by its
    /// line; a refusal of the whole request names none.
    #[test]
    fn an_attached_picture_answer_carries_its_line() {
        let shown = AttachedPictureAnswer {
            index: Some(2),
            answer: HubConversationImageResult::image("image/png", "iVBORw0KGgo="),
        };
        let json = serde_json::to_value(&shown).unwrap();
        assert_eq!(json["index"], 2);
        assert_eq!(json["outcome"], "image");
        assert_eq!(
            serde_json::from_value::<AttachedPictureAnswer>(json).unwrap(),
            shown
        );
        let refused = AttachedPictureAnswer {
            index: None,
            answer: HubConversationImageResult::refused(
                ConversationRefusal::IdentityChanged,
                "moved",
            ),
        };
        let json = serde_json::to_value(&refused).unwrap();
        assert!(json.get("index").is_none());
        assert_eq!(
            serde_json::from_value::<AttachedPictureAnswer>(json).unwrap(),
            refused
        );
    }

    #[test]
    fn a_transcript_round_trips_between_the_two_halves() {
        let sent = HubConversationTranscriptResult::transcript(
            parts(vec![
                entry(ConversationRole::User, "Fix the build"),
                entry(ConversationRole::Agent, "Done."),
            ]),
            None,
        );
        let framed = encode_transcript(&sent).expect("encode");
        let read = read_transcript(&mut framed.as_slice()).expect("read");
        assert_eq!(read, sent);
        assert_eq!(read.outcome, TranscriptOutcome::Transcript);
        assert!(read.history_complete);
        assert_eq!(read.cursor, Some(cursor()));
    }

    /// The wire names are the contract the phone matches on.
    #[test]
    fn the_wire_shape_uses_snake_case_names() {
        let value = serde_json::to_value(HubConversationTranscriptResult::transcript(
            parts(vec![entry(ConversationRole::Agent, "Done.")]),
            None,
        ))
        .expect("to value");
        assert_eq!(value["outcome"], "transcript");
        assert_eq!(
            value["entries"][0],
            serde_json::json!({ "role": "agent", "text": "Done." })
        );
        assert_eq!(
            value["cursor"],
            serde_json::json!({
                "terminal_epoch": "terminal-1",
                "conversation_id": "conversation-1",
                "turn_completed_count": 3,
                "turn_open": false,
                "runtime_revision": 17,
            })
        );
    }

    #[test]
    fn unchanged_carries_the_cursor_and_no_entries() {
        let sent = HubConversationTranscriptResult::unchanged(
            "codex".to_string(),
            "conversation-1".to_string(),
            cursor(),
        );
        let framed = encode_transcript(&sent).expect("encode");
        let read = read_transcript(&mut framed.as_slice()).expect("read");
        assert_eq!(read.outcome, TranscriptOutcome::Unchanged);
        assert!(read.entries.is_empty());
        assert_eq!(read.cursor, Some(cursor()));
    }

    #[test]
    fn the_newest_entries_are_kept_and_the_window_says_it_is_partial() {
        let entries = (0..10)
            .map(|index| entry(ConversationRole::User, format!("message {index}")))
            .collect();
        let read = HubConversationTranscriptResult::transcript(parts(entries), Some(3));
        let texts: Vec<_> = read
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(texts, ["message 7", "message 8", "message 9"]);
        assert!(!read.history_complete);
    }

    #[test]
    fn a_limit_is_bounded_and_zero_returns_only_the_cursor() {
        assert_eq!(effective_limit(None), MAX_TRANSCRIPT_ENTRIES);
        assert_eq!(effective_limit(Some(u32::MAX)), MAX_TRANSCRIPT_ENTRIES);
        assert_eq!(effective_limit(Some(5)), 5);
        let read = HubConversationTranscriptResult::transcript(
            parts(vec![entry(ConversationRole::User, "hi")]),
            Some(0),
        );
        assert!(read.entries.is_empty());
        assert_eq!(read.final_response.as_deref(), Some("Done."));
        assert!(!read.history_complete);
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary() {
        let text = "가".repeat(MAX_ENTRY_TEXT_BYTES);
        let read = HubConversationTranscriptResult::transcript(
            parts(vec![entry(ConversationRole::Agent, text)]),
            None,
        );
        let kept = &read.entries[0];
        assert!(kept.truncated);
        assert!(kept.text.len() <= MAX_ENTRY_TEXT_BYTES);
        assert!(kept.text.chars().all(|character| character == '가'));
        // A cut entry alone does not hide older messages.
        assert!(read.history_complete);
    }

    /// The largest conversation still fits in one frame: the oldest entries
    /// give way rather than the answer failing to encode.
    #[test]
    fn the_largest_conversation_still_fits_in_one_frame() {
        // Quotes double in JSON, so this is the worst escaping a message has.
        let text = "\"".repeat(MAX_ENTRY_TEXT_BYTES);
        let entries = (0..MAX_TRANSCRIPT_ENTRIES)
            .map(|_| entry(ConversationRole::Agent, text.clone()))
            .collect();
        let mut long = parts(entries);
        long.final_response = Some(text.clone());
        let sent = HubConversationTranscriptResult::transcript(long, None);
        let framed = encode_transcript(&sent).expect("fits in one frame");
        let read = read_transcript(&mut framed.as_slice()).expect("read");
        assert!(!read.entries.is_empty());
        assert!(read.entries.len() < MAX_TRANSCRIPT_ENTRIES);
        assert!(!read.history_complete);
    }

    /// A carrier with a smaller frame than the hub's (the SSH gateway's
    /// 1 MiB) gets the newest entries that fit its own budget.
    #[test]
    fn a_smaller_frame_keeps_the_newest_entries_that_fit_it() {
        const SMALLER_FRAME: usize = 1024 * 1024;
        // About 2.6 MB in all: over the smaller frame, within the hub's.
        let text = "x".repeat(MAX_ENTRY_TEXT_BYTES - 8);
        let sent = HubConversationTranscriptResult::transcript_within(
            sent_parts(40, &text),
            None,
            SMALLER_FRAME,
        );
        let encoded = serde_json::to_vec(&sent).expect("encode");
        assert!(encoded.len() <= SMALLER_FRAME, "{} bytes", encoded.len());
        assert!(!sent.entries.is_empty());
        assert!(sent.entries.last().unwrap().text.starts_with("39:"));
        assert!(!sent.history_complete);

        // The hub's own frame keeps every one of them.
        let hub = HubConversationTranscriptResult::transcript(sent_parts(40, &text), None);
        assert_eq!(hub.entries.len(), 40);
    }

    fn sent_parts(count: usize, text: &str) -> TranscriptParts {
        parts(
            (0..count)
                .map(|index| entry(ConversationRole::Agent, format!("{index}:{text}")))
                .collect(),
        )
    }

    #[test]
    fn a_refusal_carries_a_code_the_screen_can_branch_on() {
        let framed = encode_transcript(&HubConversationTranscriptResult::refused(
            ConversationRefusal::RemoteUnsupported,
            "Remote sessions are not served yet",
        ))
        .expect("encode");
        let read = read_transcript(&mut framed.as_slice()).expect("read");
        assert_eq!(read.outcome, TranscriptOutcome::Refused);
        assert_eq!(read.code, Some(ConversationRefusal::RemoteUnsupported));
        assert!(read.cursor.is_none());
    }

    /// A code from a later build is still an answer, not a broken frame.
    #[test]
    fn a_refusal_code_this_build_does_not_know_reads_as_unknown() {
        let framed = frame::encode(
            &serde_json::json!({
                "hub_conversation_version": HUB_CONVERSATION_VERSION,
                "state": "refused",
                "code": "a_reason_from_a_later_build",
            }),
            MAX_PROMPT_RESULT_BYTES,
        )
        .expect("encode");
        let read = read_prompt(&mut framed.as_slice()).expect("read");
        assert_eq!(read.state, AgentPromptState::Refused);
        assert_eq!(read.code, Some(ConversationRefusal::Unknown));
    }

    #[test]
    fn the_refusal_codes_are_the_names_the_phone_matches_on() {
        let names: Vec<_> = [
            ConversationRefusal::NotIdle,
            ConversationRefusal::AttentionPending,
            ConversationRefusal::IdentityChanged,
            ConversationRefusal::UnsupportedRuntime,
            ConversationRefusal::RemoteUnsupported,
            ConversationRefusal::InputDraftPending,
        ]
        .into_iter()
        .map(|code| serde_json::to_value(code).expect("to value"))
        .collect();
        assert_eq!(
            names,
            [
                "not_idle",
                "attention_pending",
                "identity_changed",
                "unsupported_runtime",
                "remote_unsupported",
                "input_draft_pending",
            ]
        );
    }

    #[test]
    fn a_written_prompt_round_trips_with_its_record() {
        let sent = HubAgentPromptResult::written("terminal-1", "42");
        let framed = encode_prompt(&sent).expect("encode");
        let read = read_prompt(&mut framed.as_slice()).expect("read");
        assert_eq!(read, sent);
        assert_eq!(
            serde_json::to_value(&read).expect("to value"),
            serde_json::json!({
                "hub_conversation_version": HUB_CONVERSATION_VERSION,
                "state": "written_to_pty",
                "record_id": "42",
                "terminal_epoch": "terminal-1",
            })
        );
    }

    #[test]
    fn a_refused_prompt_carries_no_record() {
        let read = HubAgentPromptResult::refused(ConversationRefusal::NotIdle, "Agent is working");
        let value = serde_json::to_value(&read).expect("to value");
        assert_eq!(value["state"], "refused");
        assert_eq!(value["code"], "not_idle");
        assert!(value.get("record_id").is_none());
    }

    /// No summary, and summaries with each field present or not.
    fn summaries(text: &str) -> Vec<Option<ConversationSummary>> {
        let mut all = vec![None, Some(ConversationSummary::default())];
        for (text, truncated, automatic, at_ms) in [
            (text, false, false, None),
            (text, true, true, Some(1_765_000_000_000)),
            ("", false, true, Some(0)),
            ("", true, false, None),
        ] {
            all.push(Some(ConversationSummary {
                text: text.to_string(),
                truncated,
                automatic,
                at_ms,
            }));
        }
        all
    }

    /// No origin, a later computer's kind, and inbox wakes that name no
    /// message, one, or a remote one with every field.
    fn origins(text: &str) -> Vec<Option<ConversationOrigin>> {
        let named = InboxMessage {
            interaction_id: "message.1".to_string(),
            agent_id: Some("agent-lead".to_string()),
            agent_name: Some("lead".to_string()),
            title: "#1573 is merged".to_string(),
            text: text.to_string(),
            ..InboxMessage::default()
        };
        let remote = InboxMessage {
            interaction_id: "message.2".to_string(),
            label: Some("an agent on build-box".to_string()),
            remote: Some(AgentChatNoticeRemote {
                profile_id: "build-box".to_string(),
                agent_id: "agent-remote-1".to_string(),
                name: Some("claude-3".to_string()),
            }),
            framed: true,
            title: "Untrusted message".to_string(),
            text: text.to_string(),
            truncated: true,
            ..InboxMessage::default()
        };
        vec![
            None,
            Some(ConversationOrigin::Unknown),
            Some(ConversationOrigin::InboxWake(InboxWake {
                messages: 1,
                told: Vec::new(),
            })),
            Some(ConversationOrigin::InboxWake(InboxWake {
                messages: 5,
                told: vec![named, remote],
            })),
        ]
    }

    /// The frame is filled by counting, not by writing every entry twice; the
    /// count must be exactly what `serde_json` writes.
    #[test]
    fn entries_are_measured_exactly_as_serde_json_writes_them() {
        for text in [
            "",
            "plain",
            "quote \" and backslash \\",
            "lines\nand\ttabs\r\n",
            "bell \u{07} escape \u{1b} nul \u{0} backspace \u{08} form \u{0c}",
            "한국어 텍스트와 emoji 🚀",
            "del \u{7f} and next-line \u{85} and line-separator \u{2028}",
        ] {
            for role in [ConversationRole::User, ConversationRole::Agent] {
                for truncated in [false, true] {
                    for (images, attachments) in [
                        (Vec::new(), Vec::new()),
                        (vec![image(0, 0)], Vec::new()),
                        (vec![image(7, 0), image(7, 1)], Vec::new()),
                        (
                            Vec::new(),
                            vec![ConversationAttachment {
                                record: 9,
                                index: 0,
                            }],
                        ),
                        (
                            vec![image(7, 0)],
                            vec![
                                ConversationAttachment {
                                    record: 7,
                                    index: 0,
                                },
                                ConversationAttachment {
                                    record: u64::MAX,
                                    index: u32::MAX,
                                },
                            ],
                        ),
                    ] {
                        for (summary, origin) in summaries(text)
                            .into_iter()
                            .zip(origins(text).into_iter().cycle())
                        {
                            let entry = ConversationEntry {
                                role,
                                text: text.to_string(),
                                truncated,
                                images: images.clone(),
                                attachments: attachments.clone(),
                                summary,
                                origin,
                            };
                            assert_eq!(entry_json_len(&entry), serialized_len(&entry), "{entry:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_rate_limited_prompt_round_trips_and_unknown_codes_stay_readable() {
        let limited = HubAgentPromptResult::rate_limited(
            std::time::Duration::from_secs(10),
            "Try again in 10 seconds",
        );
        let wire = serde_json::to_value(&limited).expect("to value");
        assert_eq!(wire["code"], "rate_limited");
        assert_eq!(wire["retry_after_ms"], 10_000);
        let framed = encode_prompt(&limited).expect("encode");
        assert_eq!(read_prompt(&mut framed.as_slice()).expect("read"), limited);

        // An older phone reads a refusal code it does not know as `Unknown`.
        let future = serde_json::json!({
            "hub_conversation_version": HUB_CONVERSATION_VERSION,
            "state": "refused",
            "code": "a_later_code",
            "detail": "Try later",
        });
        let framed = frame::encode(&future, MAX_PROMPT_RESULT_BYTES).expect("encode");
        let read = read_prompt(&mut framed.as_slice()).expect("read");
        assert_eq!(read.code, Some(ConversationRefusal::Unknown));
    }

    /// `testdata/phone-hub-parity-v1.json`: the new facts of #2323, #2170 and
    /// #2340 as a computer sends them, and the same answers from a computer
    /// that predates them, which leaves all of them out.
    #[test]
    fn the_shared_parity_sample_reads_both_ways() {
        use crate::agent_chat::HubAgentChatTimelineResult;
        use crate::catalog::HubCatalog;

        let sample: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/phone-hub-parity-v1.json")).unwrap();
        let read = |side: &str| {
            let of = |name: &str| sample[side][name].clone();
            let prompt: HubAgentPromptResult = serde_json::from_value(of("prompt")).unwrap();
            let catalog: HubCatalog = serde_json::from_value(of("catalog")).unwrap();
            let timeline: HubAgentChatTimelineResult =
                serde_json::from_value(of("timeline")).unwrap();
            // What this build sends is the sample itself.
            assert_eq!(serde_json::to_value(&prompt).unwrap(), of("prompt"));
            assert_eq!(serde_json::to_value(&timeline).unwrap(), of("timeline"));
            let limit = catalog.sessions[0]
                .presentation
                .as_ref()
                .and_then(|presentation| presentation.limit_resets_at_ms);
            let notices: Vec<bool> = timeline
                .timeline
                .unwrap()
                .queued
                .iter()
                .map(|queued| queued.notice.is_some())
                .collect();
            (prompt.code, prompt.retry_after_ms, limit, notices)
        };
        assert_eq!(
            read("current"),
            (
                Some(ConversationRefusal::RateLimited),
                Some(10_000),
                Some(1_700_000_900_000),
                vec![false, true]
            )
        );
        assert_eq!(
            read("older"),
            (
                Some(ConversationRefusal::Unavailable),
                None,
                None,
                vec![false, false]
            )
        );
    }

    /// Only `rate_limited` says how long to wait: every other answer leaves
    /// the field out, as an older desktop does for all of them.
    #[test]
    fn only_a_rate_limited_prompt_carries_a_wait() {
        use ConversationRefusal::*;
        let mut answers = vec![
            HubAgentPromptResult::written("terminal-1", "7"),
            HubAgentPromptResult::unknown("The answer was lost"),
        ];
        for code in [
            SessionNotFound,
            RemoteUnsupported,
            UnsupportedRuntime,
            ConversationUnknown,
            TranscriptUnavailable,
            NotIdle,
            AttentionPending,
            IdentityChanged,
            InputDraftPending,
            InvalidRequest,
            AttentionChanged,
            ProbeTimeout,
            Unavailable,
            Unknown,
        ] {
            answers.push(HubAgentPromptResult::refused(code, "Not now"));
        }
        for answer in answers {
            let wire = serde_json::to_value(&answer).expect("to value");
            assert!(wire.get("retry_after_ms").is_none(), "{wire}");
            let older: HubAgentPromptResult = serde_json::from_value(wire).expect("reads older");
            assert_eq!(older.retry_after_ms, None);
        }
    }

    #[test]
    fn a_prompt_is_checked_with_the_limit_named() {
        assert_eq!(
            normalize_agent_prompt("Run the tests\n\tthen report"),
            Ok("Run the tests\n\tthen report".to_string())
        );
        let korean = "가".repeat(MAX_AGENT_PROMPT_BYTES / 3);
        assert_eq!(normalize_agent_prompt(&korean), Ok(korean));
        assert_eq!(
            normalize_agent_prompt(" \n\t\r\n"),
            Err(AgentPromptTextError::Empty)
        );
        for text in [
            "clear \u{1b}[2J",
            "interrupt \u{03}",
            "nul \u{0}",
            "csi \u{9b}",
        ] {
            assert_eq!(
                normalize_agent_prompt(text),
                Err(AgentPromptTextError::ControlCharacter),
                "{text:?}"
            );
        }
        let long = "x".repeat(MAX_AGENT_PROMPT_BYTES + 1);
        let error = normalize_agent_prompt(&long).expect_err("too long");
        assert_eq!(
            error,
            AgentPromptTextError::TooLong {
                length: MAX_AGENT_PROMPT_BYTES + 1,
                limit: MAX_AGENT_PROMPT_BYTES,
            }
        );
        assert!(
            error
                .to_string()
                .contains(&MAX_AGENT_PROMPT_BYTES.to_string()),
            "{error}"
        );
    }

    /// A phone's text field may end lines with `\r\n` or `\r`. Outside
    /// bracketed-paste mode a carriage return submits, so the prompt would
    /// arrive in pieces; both sides send line feeds instead.
    #[test]
    fn carriage_returns_become_line_feeds() {
        assert_eq!(
            normalize_agent_prompt("first\r\nsecond\rthird\n"),
            Ok("first\nsecond\nthird\n".to_string())
        );
        // The limit applies to what is sent: a CRLF prompt one byte over the
        // limit per line break still fits once normalized.
        let crlf = format!("{}\r\n", "x".repeat(MAX_AGENT_PROMPT_BYTES - 1));
        assert_eq!(
            normalize_agent_prompt(&crlf).map(|text| text.len()),
            Ok(MAX_AGENT_PROMPT_BYTES)
        );
    }

    /// Progress moves the runtime revision on every event; the transcript
    /// only changes when a turn completes or the identity moves.
    #[test]
    fn the_same_turns_ignore_the_runtime_revision() {
        let mut progressed = cursor();
        progressed.runtime_revision += 40;
        assert!(cursor().same_turns_as(&progressed));
        let mut completed = cursor();
        completed.turn_completed_count += 1;
        assert!(!cursor().same_turns_as(&completed));
        let mut other = cursor();
        other.conversation_id = "conversation-2".to_string();
        assert!(!cursor().same_turns_as(&other));
        let mut replaced = cursor();
        replaced.terminal_epoch = "terminal-2".to_string();
        assert!(!cursor().same_turns_as(&replaced));
    }

    fn position(offset: u64) -> TranscriptPosition {
        TranscriptPosition {
            offset,
            file: "file-1".to_string(),
        }
    }

    /// Where a read ended moves with every append; it decides what is read,
    /// not whether the turns moved.
    #[test]
    fn the_same_turns_ignore_the_transcript_position() {
        let mut read = cursor();
        read.transcript = Some(position(4096));
        assert!(cursor().same_turns_as(&read));
    }

    /// An older desktop's cursor has no position, and an older phone drops
    /// the one a later desktop sends, so neither ever asks for what was
    /// appended.
    #[test]
    fn the_transcript_position_is_optional_both_ways() {
        let older: ConversationCursor = serde_json::from_value(serde_json::json!({
            "terminal_epoch": "terminal-1",
            "conversation_id": "conversation-1",
            "turn_completed_count": 3,
            "turn_open": false,
            "runtime_revision": 17,
        }))
        .expect("reads");
        assert_eq!(older, cursor());
        let mut read = cursor();
        read.transcript = Some(position(4096));
        assert_eq!(
            serde_json::to_value(&read).expect("to value")["transcript"],
            serde_json::json!({ "offset": 4096, "file": "file-1" })
        );
    }

    #[test]
    fn appended_carries_every_appended_entry() {
        let mut parts = parts(vec![
            entry(ConversationRole::Agent, "Reading the build log"),
            entry(ConversationRole::Agent, "Found it"),
        ]);
        parts.cursor.transcript = Some(position(8192));
        let sent = HubConversationTranscriptResult::appended(parts, Some(100)).expect("fits");
        let framed = encode_transcript(&sent).expect("encode");
        let read = read_transcript(&mut framed.as_slice()).expect("read");
        assert_eq!(read.outcome, TranscriptOutcome::Appended);
        assert_eq!(
            serde_json::to_value(&read).expect("to value")["outcome"],
            "appended"
        );
        let texts: Vec<_> = read
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(texts, ["Reading the build log", "Found it"]);
        assert_eq!(read.final_response, None);
        assert_eq!(
            read.cursor.and_then(|cursor| cursor.transcript),
            Some(position(8192))
        );
    }

    /// More was appended than one answer holds: only a newest-entries answer
    /// says where the phone's messages stop joining.
    #[test]
    fn appended_that_does_not_fit_is_no_answer() {
        let entries = |count: usize| {
            (0..count)
                .map(|index| entry(ConversationRole::Agent, format!("step {index}")))
                .collect::<Vec<_>>()
        };
        assert!(HubConversationTranscriptResult::appended(parts(entries(3)), Some(2)).is_none());
        assert!(HubConversationTranscriptResult::appended(parts(entries(1)), Some(0)).is_none());
        let long = (0..MAX_TRANSCRIPT_BYTES / MAX_ENTRY_TEXT_BYTES + 1)
            .map(|_| entry(ConversationRole::Agent, "x".repeat(MAX_ENTRY_TEXT_BYTES)))
            .collect();
        assert!(HubConversationTranscriptResult::appended(parts(long), None).is_none());
    }

    /// A carrier with a smaller frame: what fits the hub's frame may not fit
    /// it, and is then no answer either.
    #[test]
    fn appended_fits_the_carriers_frame() {
        let steps = || {
            parts(
                (0..8)
                    .map(|_| entry(ConversationRole::Agent, "x".repeat(MAX_ENTRY_TEXT_BYTES)))
                    .collect(),
            )
        };
        let small = 4 * MAX_ENTRY_TEXT_BYTES;
        assert!(HubConversationTranscriptResult::appended(steps(), None).is_some());
        assert!(HubConversationTranscriptResult::appended_within(steps(), None, small).is_none());
        let two = parts(vec![
            entry(ConversationRole::Agent, "Reading the build log"),
            entry(ConversationRole::Agent, "Found it"),
        ]);
        let fitted =
            HubConversationTranscriptResult::appended_within(two, None, small).expect("fits");
        assert_eq!(fitted.entries.len(), 2);
    }

    #[test]
    fn watch_events_follow_each_other_on_one_stream() {
        let events = [
            HubConversationWatchEvent::signal(WatchSignal::Watching),
            HubConversationWatchEvent::signal(WatchSignal::Changed),
            HubConversationWatchEvent::signal(WatchSignal::Quiet),
            HubConversationWatchEvent::refused(
                ConversationRefusal::ConversationUnknown,
                "x".repeat(MAX_WATCH_EVENT_BYTES),
            ),
        ];
        let mut stream = Vec::new();
        for event in &events {
            stream.extend(encode_watch_event(event).expect("encodes"));
        }
        let mut reader = stream.as_slice();
        for event in &events {
            assert_eq!(&read_watch_event(&mut reader).expect("reads"), event);
        }
        assert_eq!(
            serde_json::to_value(&events[1]).expect("to value"),
            serde_json::json!({ "hub_conversation_version": HUB_CONVERSATION_VERSION, "signal": "changed" })
        );
    }

    /// A prompt starting a turn re-reads once, so the prompt shows before the
    /// turn ends; progress inside the turn does not.
    #[test]
    fn a_turn_starting_is_not_the_same_turns() {
        let mut started = cursor();
        started.turn_open = true;
        assert!(!cursor().same_turns_as(&started));
        let mut progressed = started.clone();
        progressed.runtime_revision += 12;
        assert!(started.same_turns_as(&progressed));
    }

    #[test]
    fn a_probe_timeout_has_its_own_wire_name() {
        assert_eq!(
            serde_json::to_value(ConversationRefusal::ProbeTimeout).expect("to value"),
            "probe_timeout"
        );
    }

    /// A broken answer and an answer without a version are different
    /// failures, and say so.
    #[test]
    fn a_broken_answer_is_not_reported_as_a_missing_version() {
        let unversioned = frame::encode(
            &serde_json::json!({ "state": "refused" }),
            MAX_PROMPT_RESULT_BYTES,
        )
        .expect("encode");
        assert!(matches!(
            read_prompt(&mut unversioned.as_slice()),
            Err(DocumentError::Frame(FrameError::Malformed(
                "Missing version"
            )))
        ));
        let mut broken = 5_u32.to_be_bytes().to_vec();
        broken.extend_from_slice(b"{\"hub");
        assert!(matches!(
            read_prompt(&mut broken.as_slice()),
            Err(DocumentError::Frame(FrameError::Malformed(
                "Could not read the conversation answer"
            )))
        ));
    }

    /// A message's images cross as references under the names the phone
    /// reads, and only where it has some: an entry without images is the
    /// shape older phones and desktops already speak.
    #[test]
    fn an_entry_names_its_images_and_reads_without_them() {
        let mut asked = entry(ConversationRole::User, "[Image #1] What is this?");
        asked.images = vec![image(4_096, 0)];
        let value = serde_json::to_value(&asked).expect("to value");
        assert_eq!(
            value["images"],
            serde_json::json!([{
                "record": 4_096,
                "index": 0,
                "media_type": "image/png",
                "byte_size": 2_048,
                "width": 640,
                "height": 480,
                "paste_id": 1,
            }])
        );
        let plain = serde_json::to_value(entry(ConversationRole::User, "hi")).expect("to value");
        assert!(plain.get("images").is_none());
        let older: ConversationEntry =
            serde_json::from_value(serde_json::json!({ "role": "user", "text": "hi" }))
                .expect("an older desktop's entry");
        assert!(older.images.is_empty());
        // A reference with only its place reads too: the sizes are hints.
        let bare: ConversationImage =
            serde_json::from_value(serde_json::json!({ "record": 9, "index": 2 }))
                .expect("a bare reference");
        assert_eq!((bare.record, bare.index, bare.byte_size), (9, 2, 0));
        assert_eq!(bare.media_type, "");
    }

    /// An entry names at most `MAX_ENTRY_IMAGES`, and its references count
    /// toward the frame like its text.
    #[test]
    fn an_entry_keeps_its_first_images_within_the_bound() {
        let mut asked = entry(ConversationRole::User, "many");
        asked.images = (0..30).map(|index| image(1, index)).collect();
        let sent = HubConversationTranscriptResult::transcript(parts(vec![asked]), None);
        let images = &sent.entries[0].images;
        assert_eq!(images.len(), MAX_ENTRY_IMAGES);
        assert_eq!(images.last().map(|image| image.index), Some(19));

        let budget = 64 * 1024;
        let heavy = (0..200)
            .map(|_| {
                let mut entry = entry(ConversationRole::User, "x");
                entry.images = (0..MAX_ENTRY_IMAGES as u32)
                    .map(|index| image(1, index))
                    .collect();
                entry
            })
            .collect();
        let fitted = HubConversationTranscriptResult::transcript_within(parts(heavy), None, budget);
        assert!(serde_json::to_vec(&fitted).expect("encode").len() <= budget);
        assert!(!fitted.entries.is_empty());
        assert!(!fitted.history_complete);
    }

    /// A compaction is an entry with a summary, whose text is what an older
    /// phone shows: the typed command, or nothing.
    #[test]
    fn a_summary_entry_uses_its_wire_names_and_an_older_phone_reads_its_text() {
        let mut typed = entry(ConversationRole::User, "/compact keep the tests");
        typed.summary = Some(ConversationSummary {
            text: "Summary:\n1. Fix the menu".to_string(),
            truncated: false,
            automatic: false,
            at_ms: Some(1_765_000_000_000),
        });
        assert_eq!(
            serde_json::to_value(&typed).expect("to value"),
            serde_json::json!({"role": "user", "text": "/compact keep the tests",
                "summary": {"text": "Summary:\n1. Fix the menu", "at_ms": 1_765_000_000_000_u64}})
        );
        let mut automatic = entry(ConversationRole::User, "");
        automatic.summary = Some(ConversationSummary {
            automatic: true,
            ..ConversationSummary::default()
        });
        assert_eq!(
            serde_json::to_value(&automatic).expect("to value"),
            serde_json::json!({"role": "user", "text": "", "summary": {"automatic": true}})
        );

        /// The entry as phones before the summary read it.
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OlderEntry {
            role: ConversationRole,
            text: String,
            #[serde(default)]
            truncated: bool,
        }
        let older: OlderEntry =
            serde_json::from_value(serde_json::to_value(&typed).expect("to value"))
                .expect("an older phone reads it");
        assert_eq!(older.text, "/compact keep the tests");
    }

    /// One summary field of another shape reads as its default; the entry,
    /// and the answer, still read.
    #[test]
    fn a_summary_field_of_another_shape_reads_as_its_default() {
        let read = |summary: serde_json::Value| -> ConversationEntry {
            serde_json::from_value(
                serde_json::json!({"role": "user", "text": "", "summary": summary}),
            )
            .expect("the entry reads")
        };
        assert_eq!(
            read(
                serde_json::json!({"text": 7, "automatic": "yes", "at_ms": -1, "truncated": null})
            )
            .summary,
            Some(ConversationSummary::default())
        );
        assert_eq!(
            read(serde_json::json!({"text": "Summary", "automatic": true, "later": [1]})).summary,
            Some(ConversationSummary {
                text: "Summary".to_string(),
                automatic: true,
                ..ConversationSummary::default()
            })
        );
        assert_eq!(read(serde_json::json!("summary")).summary, None);
        assert_eq!(read(serde_json::json!(null)).summary, None);
    }

    /// A long summary is cut and marked like a long message, and counts
    /// toward the frame.
    #[test]
    fn a_long_summary_is_cut_and_counts_toward_the_frame() {
        let mut long = entry(ConversationRole::User, "");
        long.summary = Some(ConversationSummary {
            text: "가".repeat(MAX_ENTRY_TEXT_BYTES),
            ..ConversationSummary::default()
        });
        let sent = HubConversationTranscriptResult::transcript(parts(vec![long.clone()]), None);
        let summary = sent.entries[0].summary.as_ref().expect("a summary");
        assert!(summary.truncated && summary.text.len() <= MAX_ENTRY_TEXT_BYTES);

        let budget = 256 * 1024;
        let fitted =
            HubConversationTranscriptResult::transcript_within(parts(vec![long; 20]), None, budget);
        assert!(serde_json::to_vec(&fitted).expect("encode").len() <= budget);
        assert!(!fitted.entries.is_empty() && fitted.entries.len() < 20);
    }

    const WAKE_PROMPT: &str = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";

    /// Dure's inbox wake is an entry with an origin, whose text is the
    /// prompt an older phone shows as before; an older computer's entry has
    /// no origin, and keeps its bubble.
    #[test]
    fn an_inbox_wake_uses_its_wire_names_and_an_older_phone_reads_its_text() {
        let mut wake = entry(ConversationRole::User, WAKE_PROMPT);
        wake.origin = Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 1,
            told: vec![InboxMessage {
                interaction_id: "message.1".to_string(),
                agent_id: Some("agent-lead".to_string()),
                agent_name: Some("lead".to_string()),
                title: "#1573 is merged".to_string(),
                text: "Details.".to_string(),
                ..InboxMessage::default()
            }],
        }));
        let value = serde_json::to_value(&wake).expect("to value");
        assert_eq!(
            value,
            serde_json::json!({"role": "user", "text": WAKE_PROMPT, "origin": {
                "kind": "inbox_wake", "messages": 1, "told": [{
                    "interaction_id": "message.1", "agent_id": "agent-lead",
                    "agent_name": "lead", "title": "#1573 is merged", "text": "Details."}]}})
        );
        let read: ConversationEntry = serde_json::from_value(value.clone()).expect("reads");
        assert_eq!(read, wake);
        let unnamed = ConversationOrigin::InboxWake(InboxWake {
            messages: 5,
            told: Vec::new(),
        });
        assert_eq!(
            serde_json::to_value(&unnamed).expect("to value"),
            serde_json::json!({"kind": "inbox_wake", "messages": 5})
        );

        /// The entry as phones before the origin read it.
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OlderEntry {
            role: ConversationRole,
            text: String,
            #[serde(default)]
            truncated: bool,
        }
        let older: OlderEntry = serde_json::from_value(value).expect("an older phone reads it");
        assert_eq!(older.text, WAKE_PROMPT);
        let from_older: ConversationEntry =
            serde_json::from_value(serde_json::json!({"role": "user", "text": WAKE_PROMPT}))
                .expect("an older computer's entry");
        assert_eq!(from_older.origin, None);
    }

    /// An origin of a kind a later computer sends reads as unknown, and one
    /// of another shape as none: the entry, and the answer, still read, and
    /// the phone shows the entry's text.
    #[test]
    fn an_origin_the_phone_cannot_read_leaves_the_entry_its_text() {
        let read = |origin: serde_json::Value| -> Option<ConversationOrigin> {
            serde_json::from_value::<ConversationEntry>(
                serde_json::json!({"role": "user", "text": WAKE_PROMPT, "origin": origin}),
            )
            .expect("the entry reads")
            .origin
        };
        assert_eq!(
            read(serde_json::json!({"kind": "queued_input", "from": "lead"})),
            Some(ConversationOrigin::Unknown)
        );
        assert_eq!(
            read(serde_json::json!({"kind": "inbox_wake", "messages": 2, "later": true})),
            Some(ConversationOrigin::InboxWake(InboxWake {
                messages: 2,
                told: Vec::new(),
            }))
        );
        assert_eq!(
            read(serde_json::json!({"kind": "inbox_wake", "messages": "one"})),
            None
        );
        assert_eq!(
            read(serde_json::json!({"kind": "inbox_wake", "messages": 2, "told": [{"title": 7}]})),
            None
        );
        assert_eq!(read(serde_json::json!("inbox_wake")), None);
        assert_eq!(read(serde_json::json!(null)), None);
    }

    /// A wake names at most `MAX_WAKE_MESSAGES` whose texts fit one
    /// message's bound together: a first message too long alone is cut, and
    /// the ones after the last that fits are left out whole, so every message
    /// named keeps its opening. They count toward the frame.
    #[test]
    fn a_wakes_messages_are_bounded_and_count_toward_the_frame() {
        let mut digest = entry(ConversationRole::User, WAKE_PROMPT);
        digest.origin = Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 80,
            told: (0..80)
                .map(|index| InboxMessage {
                    interaction_id: format!("message.{index}"),
                    title: format!("Message {index}"),
                    text: "가".repeat(4_096),
                    ..InboxMessage::default()
                })
                .collect(),
        }));
        let sent = HubConversationTranscriptResult::transcript(parts(vec![digest.clone()]), None);
        let Some(ConversationOrigin::InboxWake(wake)) = &sent.entries[0].origin else {
            panic!("a wake");
        };
        assert_eq!(wake.messages, 80);
        // Five texts of 12 KiB fit 64 KiB; the sixth would not.
        assert_eq!(wake.told.len(), 5);
        assert!(
            wake.told
                .iter()
                .all(|message| !message.truncated && message.text.len() == 3 * 4_096)
        );
        assert_eq!(wake.told[4].title, "Message 4");

        let short = |index: usize| InboxMessage {
            interaction_id: format!("message.{index}"),
            title: format!("Message {index}"),
            text: "Done.".to_string(),
            ..InboxMessage::default()
        };
        let mut long_first = entry(ConversationRole::User, WAKE_PROMPT);
        long_first.origin = Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 80,
            told: std::iter::once(InboxMessage {
                text: "가".repeat(MAX_ENTRY_TEXT_BYTES),
                ..short(0)
            })
            .chain((1..80).map(short))
            .collect(),
        }));
        let sent = HubConversationTranscriptResult::transcript(parts(vec![long_first]), None);
        let Some(ConversationOrigin::InboxWake(wake)) = &sent.entries[0].origin else {
            panic!("a wake");
        };
        assert_eq!(
            wake.told.len(),
            1,
            "nothing is left beside a cut first message"
        );
        assert!(wake.told[0].truncated && wake.told[0].text.len() <= MAX_ENTRY_TEXT_BYTES);

        let mut many_short = entry(ConversationRole::User, WAKE_PROMPT);
        many_short.origin = Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 80,
            told: (0..80).map(short).collect(),
        }));
        let sent = HubConversationTranscriptResult::transcript(parts(vec![many_short]), None);
        let Some(ConversationOrigin::InboxWake(wake)) = &sent.entries[0].origin else {
            panic!("a wake");
        };
        assert_eq!(wake.told.len(), MAX_WAKE_MESSAGES);

        let budget = 256 * 1024;
        let fitted = HubConversationTranscriptResult::transcript_within(
            parts(vec![digest; 20]),
            None,
            budget,
        );
        assert!(serde_json::to_vec(&fitted).expect("encode").len() <= budget);
        assert!(!fitted.entries.is_empty() && fitted.entries.len() < 20);
    }

    #[test]
    fn an_image_answer_round_trips_and_names_its_outcome() {
        let sent = HubConversationImageResult::image("image/png", "iVBORw0KGgo=");
        let framed = encode_image(&sent).expect("encode");
        assert_eq!(read_image(&mut framed.as_slice()).expect("read"), sent);
        assert_eq!(
            serde_json::to_value(&sent).expect("to value"),
            serde_json::json!({
                "hub_conversation_version": HUB_CONVERSATION_VERSION,
                "outcome": "image",
                "media_type": "image/png",
                "data_b64": "iVBORw0KGgo=",
            })
        );
        assert_eq!(
            serde_json::to_value(HubConversationImageResult::unavailable()).expect("to value"),
            serde_json::json!({
                "hub_conversation_version": HUB_CONVERSATION_VERSION,
                "outcome": "unavailable",
            })
        );
        let refused = HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation",
        );
        let value = serde_json::to_value(&refused).expect("to value");
        assert_eq!(value["outcome"], "refused");
        assert_eq!(value["code"], "identity_changed");
        assert!(value.get("data_b64").is_none());
    }

    /// The largest image the phone is sent fits the answer's frame, and a
    /// larger one does not cross.
    #[test]
    fn the_largest_image_fits_its_frame() {
        use base64::Engine as _;
        let bytes = vec![0xA5u8; MAX_CONVERSATION_IMAGE_BYTES as usize];
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let largest = HubConversationImageResult::image("image/jpeg", data);
        let framed = encode_image(&largest).expect("the largest image fits");
        assert_eq!(read_image(&mut framed.as_slice()).expect("read"), largest);

        let over = vec![0xA5u8; MAX_CONVERSATION_IMAGE_BYTES as usize + 4 * 1024];
        let data = base64::engine::general_purpose::STANDARD.encode(&over);
        assert!(encode_image(&HubConversationImageResult::image("image/jpeg", data)).is_err());
    }

    #[test]
    fn a_newer_document_is_refused_rather_than_guessed() {
        let framed = frame::encode(
            &serde_json::json!({ "hub_conversation_version": HUB_CONVERSATION_VERSION + 1 }),
            MAX_PROMPT_RESULT_BYTES,
        )
        .expect("encode");
        for error in [
            read_transcript(&mut framed.as_slice()).err(),
            read_prompt(&mut framed.as_slice()).err(),
            read_image(&mut framed.as_slice()).err(),
        ] {
            assert!(matches!(
                error,
                Some(DocumentError::UnsupportedVersion { .. })
            ));
        }
    }

    /// A followed transcript's document fits the frame its answer was fitted
    /// to less [`ConversationFollowEvent::ENVELOPE_BYTES`], with the longest
    /// signal around the largest answer.
    #[test]
    fn a_follow_event_fits_the_frame_its_answer_was_fitted_to() {
        const FRAME: usize = 1024 * 1024;
        let answer = HubConversationTranscriptResult::transcript_within(
            sent_parts(5_000, &"x".repeat(400)),
            None,
            FRAME - ConversationFollowEvent::ENVELOPE_BYTES,
        );
        assert!(!answer.entries.is_empty());
        let event = ConversationFollowEvent::answered(WatchSignal::Watching, answer);
        let bytes = serde_json::to_vec(&event).expect("serializes");
        assert!(bytes.len() <= FRAME, "{} bytes", bytes.len());
        let round: ConversationFollowEvent = serde_json::from_slice(&bytes).expect("reads");
        assert_eq!(round, event);
    }

    /// A quiet document carries no answer, and a refusal is always told as
    /// `refused`, so the phone knows the stream ends there.
    #[test]
    fn a_follow_event_says_quiet_without_an_answer_and_refused_with_one() {
        assert_eq!(
            serde_json::to_value(ConversationFollowEvent::quiet()).unwrap(),
            serde_json::json!({ "hub_conversation_version": 1, "signal": "quiet" })
        );
        let refused = ConversationFollowEvent::answered(
            WatchSignal::Changed,
            HubConversationTranscriptResult::refused(ConversationRefusal::IdentityChanged, "moved"),
        );
        assert_eq!(refused.signal, WatchSignal::Refused);
        let appended = ConversationFollowEvent::answered(
            WatchSignal::Changed,
            HubConversationTranscriptResult::appended_within(sent_parts(1, "more"), None, 4_096)
                .expect("fits"),
        );
        assert_eq!(appended.signal, WatchSignal::Changed);
    }
}
