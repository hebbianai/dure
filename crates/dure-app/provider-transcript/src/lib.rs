//! Provider-owned transcript reads shared by desktop views, backend
//! integrations and `hmux mobile-gateway`.
//!
//! One reader, so a conversation reads the same on the server a phone asks
//! directly as on the desktop that asks for it.
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    ffi::OsString,
    fs,
    io::{BufRead, Read},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
mod accounts;
mod antigravity;
mod backend_page;
mod claude_local_command;
mod claude_pasted_content;
mod claude_project;
pub mod compaction;
mod conversation_summary;
pub mod final_turn;
pub use final_turn::provider_final_response;
#[cfg(feature = "follow")]
pub mod follow;
#[cfg(feature = "hub")]
pub mod hub;
mod image_size;
mod images;
pub mod inbox_wake;
mod metadata_lines;
pub use metadata_lines::visit_metadata_lines;
pub mod person_home;
mod pi;
pub mod prompt_attachments;
mod tools;
mod transcript_file;
pub use accounts::{
    CONVERSATION_NOT_FOUND, MAX_ACCOUNT_PROFILES, MAX_ACCOUNT_ROOT_ENTRIES,
    account_profile_directories, account_profile_directories_in, newest_conversation_file,
    read_newest,
};
pub use antigravity::{
    ANTIGRAVITY_EFFORT_LEVELS, AntigravityWorkInputs, antigravity_turn,
    find_antigravity_conversation, split_antigravity_effort,
};
pub use backend_page::{BackendActivityPage, ConversationRecord, Prepended};
pub use claude_local_command::CLAUDE_OUTPUT_TAGS;
use claude_local_command::{ClaudeLocalCommand, claude_cut_command, claude_local_command};
use claude_pasted_content::{claude_cut_pasted_text, claude_pasted_text};
pub use claude_project::{claude_conversation_folder, claude_project_key};
pub use conversation_summary::CompactionTrigger;
use conversation_summary::{CLAUDE_SUMMARY_FLAG, CompactionReader, take_command};
pub use images::{
    MAX_MESSAGE_IMAGES, MAX_RECORD_IMAGE_BYTES, MAX_TRANSCRIPT_IMAGE_BYTES,
    ProviderTranscriptAttachment, TranscriptFileReference, TranscriptImage,
    TranscriptImageReference, transcript_record_images, transcript_record_images_within,
    transcript_record_words,
};
use inbox_wake::InboxWake;
pub use pi::{find_pi_conversation, pi_project_directory_name, pi_turn};
pub use tools::{
    ActivitySize, MAX_TOOL_CALLS, MAX_TOOL_INPUT_BYTES, MAX_TOOL_OUTPUT_BYTES, NewerCursor,
    ProviderConversationActivity, ProviderToolCall, ProviderToolResult, ProviderToolState,
    TOOL_SUMMARY_FIELDS, ToolEvent, ToolEventParser, antigravity_tool_events, bounded_input,
    claude_tool_events, codex_tool_events, pi_tool_events, tool_events_for,
};
pub use transcript_file::{
    MAX_WINDOWS_DECODED_BYTES, TranscriptWindows, bounded_windows, transcript_name,
    transcript_plain_name,
};
use transcript_file::{Tail, TranscriptFile, seek_tail};

const MAX_SESSION_BYTES: u64 = 1024 * 1024;
pub const MAX_TRANSCRIPT_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TRANSCRIPT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_TRANSCRIPT_ENTRIES: usize = 10_000;
/// The bounds of one older page (see [`activity_page_from_file`]).
pub const MAX_TRANSCRIPT_PAGE_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TRANSCRIPT_PAGE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_PAGE_ENTRIES: usize = 2_000;
/// The bounds of one older page that crosses a backend connection (see
/// [`read_roots_activity_page`]), whose whole response is bounded: messages
/// and tool calls together stay well inside one response even when much of
/// their text needs escaping in JSON.
const MAX_BACKEND_PAGE_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_BACKEND_PAGE_ENTRIES: usize = 1_000;
const MAX_BACKEND_PAGE_TOOL_BYTES: usize = 256 * 1024;
const MAX_BACKEND_PAGE_TOOL_CALLS: usize = 1_000;
pub const MAX_TRANSCRIPT_DISCOVERY_ENTRIES: usize = 131_072;
#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationTurnRole {
    User,
    Agent,
}

#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTranscriptEntry {
    pub role: ConversationTurnRole,
    pub text: String,
    /// What the person attached to their message, by reference: a view
    /// reads a message's images with [`transcript_record_images`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ProviderTranscriptAttachment>,
    /// What the entry is when neither the person nor the agent said it;
    /// absent for what they did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<TranscriptEntryOrigin>,
    /// The pictures the person attached as files, by the reference lines of
    /// their message's words ([`prompt_attachments`]); read by the sides that
    /// answer a phone ([`hub`]), never sent to a view.
    #[serde(skip)]
    pub attached_files: Vec<TranscriptFileReference>,
    /// Whether the provider wrote it to say that an error stopped the turn,
    /// such as its limit: a view shows it as the agent's text, but the agent
    /// did not say it.
    #[serde(skip)]
    pub reports_error: bool,
    /// Whether it is a command the person ran in the provider's program that
    /// asked the agent for nothing, such as `/usage` ([`claude_command_caveat`]).
    #[serde(skip)]
    pub asks_nothing: bool,
    /// Whether the agent ended its turn with it.
    #[serde(skip)]
    pub ends_turn: bool,
}

/// What an entry is that neither the person nor the agent said.
#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptEntryOrigin {
    /// Dure woke the agent to read its inbox (see [`inbox_wake`]).
    InboxWake { reference: String, messages: u64 },
    /// The provider compacted the conversation and wrote this summary of the
    /// messages before it (see [`conversation_summary`]).
    ConversationSummary {
        /// When, as the provider recorded it.
        #[serde(rename = "recordedAt", skip_serializing_if = "Option::is_none")]
        recorded_at: Option<String>,
        /// What had it do so, when the provider says.
        #[serde(skip_serializing_if = "Option::is_none")]
        trigger: Option<CompactionTrigger>,
        /// The command the person typed for it, which is no entry of its own.
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
}

impl ProviderTranscriptEntry {
    /// A message of `role`, with its origin read from what it says.
    #[must_use]
    pub fn new(
        role: ConversationTurnRole,
        text: String,
        attachments: Vec<ProviderTranscriptAttachment>,
    ) -> Self {
        let origin = (role == ConversationTurnRole::User)
            .then(|| InboxWake::for_transcript(&text))
            .flatten()
            .map(
                |InboxWake {
                     reference,
                     messages,
                 }| TranscriptEntryOrigin::InboxWake {
                    reference,
                    messages,
                },
            );
        Self {
            role,
            text,
            attachments,
            origin,
            attached_files: Vec::new(),
            reports_error: false,
            asks_nothing: false,
            ends_turn: false,
        }
    }

    /// The entry for a user message a reader kept as the provider recorded
    /// it, whole or cut short: it reads as it was sent, a paste included.
    #[must_use]
    pub fn recorded_prompt(recorded: String) -> Self {
        Self::new(
            ConversationTurnRole::User,
            claude_cut_pasted_text(recorded),
            Vec::new(),
        )
    }

    /// [`Self::recorded_prompt`] for a list of what an agent was asked: a
    /// command reads as the person typed it, and what Claude Code wrote
    /// itself ([`claude_written_text`]) is none.
    #[must_use]
    pub fn asked(recorded: String) -> Option<Self> {
        if claude_written_text(&recorded) {
            return None;
        }
        Some(match claude_cut_command(&recorded) {
            Some(ClaudeLocalCommand::Input(line)) => Self::recorded_prompt(line),
            _ => Self::recorded_prompt(recorded),
        })
    }

    /// The entry for a summary the provider wrote. The agent's model wrote
    /// it, so a client that does not know its origin shows the agent's text
    /// and never a message from the person.
    pub fn conversation_summary(
        text: String,
        recorded_at: Option<String>,
        trigger: Option<CompactionTrigger>,
    ) -> Self {
        Self {
            role: ConversationTurnRole::Agent,
            text,
            attachments: Vec::new(),
            attached_files: Vec::new(),
            origin: Some(TranscriptEntryOrigin::ConversationSummary {
                recorded_at,
                trigger,
                command: None,
            }),
            reports_error: false,
            asks_nothing: false,
            ends_turn: false,
        }
    }

    /// What the entry costs a read's output bound.
    pub(crate) fn output_bytes(&self) -> usize {
        let command = match &self.origin {
            Some(TranscriptEntryOrigin::ConversationSummary {
                command: Some(command),
                ..
            }) => command.len(),
            _ => 0,
        };
        self.text.len() + command + self.attachments.len() * images::ATTACHMENT_REFERENCE_BYTES
    }
}

#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConversationTranscript {
    pub schema_version: u16,
    pub provider: String,
    pub conversation_id: String,
    pub history_complete: bool,
    pub final_response: Option<String>,
    pub entries: Vec<ProviderTranscriptEntry>,
}

pub fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._:+-".contains(character))
}

pub fn mtime(path: &Path) -> u64 {
    modified_at(path).as_secs()
}

/// Listings use seconds, but copies of one conversation can change within a
/// second, so the newest of them is chosen by this.
pub fn modified_at(path: &Path) -> Duration {
    fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default()
}

/// The first `max_bytes` of a transcript's records, plain or compressed.
/// `None` when it cannot be read or holds nothing.
pub fn bounded_prefix(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = TranscriptFile::open(path).ok()?;
    if !file.metadata().is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.records_from(0)
        .ok()?
        .take(max_bytes)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn text_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Array(parts) => {
            let joined = parts
                .iter()
                .filter_map(|part| {
                    part.get("text")
                        .and_then(Value::as_str)
                        .or_else(|| part.as_str())
                })
                .collect::<String>();
            (!joined.trim().is_empty()).then_some(joined)
        }
        Value::Object(object) => object
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string),
        _ => None,
    }
}

/// The content part types whose text a Codex message carries.
pub const CODEX_TEXT_PART_TYPES: &[&str] = &["input_text", "output_text", "text"];

pub fn codex_content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Array(parts) => {
            let text = parts
                .iter()
                .filter(|part| {
                    part.get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| CODEX_TEXT_PART_TYPES.contains(&kind))
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>();
            (!text.trim().is_empty()).then_some(text)
        }
        _ => None,
    }
}

/// The text of a Codex user-role record, the person's message or context
/// Codex wrote itself ([`provider_context_injection`] tells them apart).
pub fn codex_user_text(value: &Value) -> Option<String> {
    let payload = value.get("payload").unwrap_or(value);
    match payload.get("type").and_then(Value::as_str) {
        Some("user_message") => payload
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("message") if payload.get("role").and_then(Value::as_str) == Some("user") => {
            payload.get("content").and_then(codex_content_text)
        }
        _ => None,
    }
}

/// How the user-role records a provider writes itself start: its
/// instructions, environment and reminders, never the person's message.
const CONTEXT_INJECTION_PREFIXES: &[&str] = &[
    "# AGENTS.md instructions for ",
    "<system-reminder>",
    "<environment_context>",
    "<INSTRUCTIONS>",
    "<permissions instructions>",
    "<collaboration_mode>",
    "<apps_instructions>",
    "<plugins_instructions>",
    "<skills_instructions>",
];

/// The note Claude Code writes above a local command's output.
const CLAUDE_COMMAND_CAVEAT: &str = "Caveat:";

/// How a [`claude_command_caveat`] starts, in older versions and since.
pub const CLAUDE_COMMAND_CAVEATS: &[&str] = &[CLAUDE_COMMAND_CAVEAT, "<local-command-caveat>"];

/// How a user-role record that `provider` wrote itself starts. The readers
/// that run where a transcript lives (the desktop's remote scripts) are
/// given this same list, so they tell the person's messages apart alike.
pub fn context_injection_prefixes(provider: &str) -> impl Iterator<Item = &'static str> {
    let caveat = (provider == "claude").then_some(CLAUDE_COMMAND_CAVEAT);
    CONTEXT_INJECTION_PREFIXES.iter().copied().chain(caveat)
}

fn starts_with_any<'a>(text: &str, mut prefixes: impl Iterator<Item = &'a str>) -> bool {
    let text = text.trim_start();
    prefixes.any(|prefix| text.starts_with(prefix))
}

pub fn provider_context_injection(text: &str) -> bool {
    starts_with_any(text, CONTEXT_INJECTION_PREFIXES.iter().copied())
}

pub fn claude_context_injection(text: &str) -> bool {
    starts_with_any(text, context_injection_prefixes("claude"))
}

/// The flags Claude Code sets on a user record it wrote itself: what its own
/// view leaves out (`isMeta`, such as a scheduled prompt, a skill's
/// instructions or hook feedback), and its summary of a compacted
/// conversation.
pub const CLAUDE_WRITTEN_FLAGS: &[&str] = &["isMeta", CLAUDE_SUMMARY_FLAG];

/// The origins Claude Code names on a user record it wrote itself: a
/// background task's notification.
pub const CLAUDE_WRITTEN_ORIGINS: &[&str] = &["task-notification"];

/// Whether Claude Code marks `value` as a user record it wrote itself, which
/// is not the person's message. The readers that run where a transcript lives
/// are given the same two lists. Chat's seeded history
/// (`agent-sdk-history.mjs`) follows the same rule, but for the summary,
/// which it still seeds as a message.
#[must_use]
pub fn claude_written_record(value: &Value) -> bool {
    CLAUDE_WRITTEN_FLAGS
        .iter()
        .any(|flag| value.get(flag) == Some(&Value::Bool(true)))
        || value
            .pointer("/origin/kind")
            .and_then(Value::as_str)
            .is_some_and(|origin| CLAUDE_WRITTEN_ORIGINS.contains(&origin))
}

/// Whether Claude Code wrote `text`, the whole text of a user record, though
/// the record does not mark it: what a command printed, or the marker where
/// the person interrupted a turn.
#[must_use]
pub fn claude_written_text(text: &str) -> bool {
    claude_interrupt_marker(text) || claude_local_command(text) == Some(ClaudeLocalCommand::Output)
}

/// Whether `value` is the note Claude Code records right before a command
/// the person ran in it that asks the agent for nothing, such as `/compact`
/// or `/model`. A command that starts a turn has none before it: `/review`,
/// the person's own, `/goal` and `/plan` with a task, or shell input.
#[must_use]
pub fn claude_command_caveat(value: &Value) -> bool {
    value.get("isMeta") == Some(&Value::Bool(true))
        && value
            .pointer("/message/content")
            .and_then(text_content)
            .is_some_and(|text| starts_with_any(&text, CLAUDE_COMMAND_CAVEATS.iter().copied()))
}

/// Whether `text` is a command the person ran in Claude Code, perhaps cut
/// short: what a [`claude_command_caveat`] speaks of.
#[must_use]
pub fn claude_ran_command(text: &str) -> bool {
    matches!(claude_cut_command(text), Some(ClaudeLocalCommand::Input(_)))
}

/// `[Request interrupted by user]`, or its `… for tool use]` form.
fn claude_interrupt_marker(text: &str) -> bool {
    text.trim()
        .strip_prefix("[Request interrupted by user")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|rest| !rest.contains([']', '\n']))
}

/// A message the person typed while a turn ran. Claude Code queues it and
/// steers it into that turn at the turn's next step, recording it as a
/// `queued_command` attachment rather than a user record. A queued task
/// notification or a subagent's message is not the person's.
fn claude_steered_message(value: &Value) -> Option<String> {
    let attachment = value.get("attachment")?;
    if attachment.get("type").and_then(Value::as_str) != Some("queued_command")
        || attachment.get("commandMode").and_then(Value::as_str) != Some("prompt")
        || attachment.pointer("/origin/kind").and_then(Value::as_str) != Some("human")
    {
        return None;
    }
    attachment
        .get("prompt")
        .and_then(text_content)
        .filter(|text| !claude_context_injection(text))
        .map(claude_pasted_text)
}

pub fn claude_turn(value: &Value) -> Option<(ConversationTurnRole, String)> {
    let role = match value.get("type").and_then(Value::as_str) {
        Some("user") => ConversationTurnRole::User,
        Some("assistant") => ConversationTurnRole::Agent,
        Some("attachment") => {
            return claude_steered_message(value).map(|text| (ConversationTurnRole::User, text));
        }
        _ => return None,
    };
    let text = value.pointer("/message/content").and_then(text_content)?;
    if role == ConversationTurnRole::Agent {
        return Some((role, text));
    }
    if claude_written_record(value)
        || claude_context_injection(&text)
        || claude_interrupt_marker(&text)
    {
        return None;
    }
    match claude_local_command(&text) {
        // A command the person ran in Claude Code reads as they typed it.
        Some(ClaudeLocalCommand::Input(line)) => Some((role, line)),
        // What it printed, Claude Code wrote, like the records above.
        Some(ClaudeLocalCommand::Output) => None,
        // What the person sent, as they sent it, a paste included.
        None => Some((role, claude_pasted_text(text))),
    }
}

pub fn codex_turn(value: &Value) -> Option<(ConversationTurnRole, String)> {
    if let Some(text) = codex_user_text(value) {
        return (!provider_context_injection(&text)).then_some((ConversationTurnRole::User, text));
    }
    let payload = value.get("payload").unwrap_or(value);
    if payload.get("type").and_then(Value::as_str) != Some("message")
        || payload.get("role").and_then(Value::as_str) != Some("assistant")
    {
        return None;
    }
    let text = payload.get("content").and_then(codex_content_text)?;
    Some((ConversationTurnRole::Agent, text))
}

pub fn find_claude_conversation(root: &Path, conversation_id: &str) -> Option<(PathBuf, PathBuf)> {
    let projects = fs::read_dir(root).ok()?;
    projects
        .flatten()
        .take(MAX_TRANSCRIPT_DISCOVERY_ENTRIES)
        .filter(|project| project.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|project| {
            let path = project.path().join(format!("{conversation_id}.jsonl"));
            path.is_file()
                .then(|| (modified_at(&path), project.path(), path))
        })
        .max_by_key(|(modified, _, _)| *modified)
        .map(|(_, project, path)| (project, path))
}

pub fn codex_file_has_identity(path: &Path, conversation_id: &str) -> bool {
    let Ok(mut file) = TranscriptFile::open(path) else {
        return false;
    };
    if !file.metadata().is_file() {
        return false;
    }
    let Ok(records) = file.records_from(0) else {
        return false;
    };
    // A reply poll still verifies the rollout, but usually the first
    // record proves its identity. Stop there instead of reading a MiB.
    records
        .take(MAX_SESSION_BYTES)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&String::from_utf8_lossy(&line)).ok())
        .any(|value| {
            value.get("type").and_then(Value::as_str) == Some("session_meta")
                && value.pointer("/payload/id").and_then(Value::as_str) == Some(conversation_id)
        })
}

/// The newest written rollout of Codex conversation `conversation_id` under
/// `directory`, plain or compressed, whose header names the conversation.
pub fn find_codex_conversation(
    directory: &Path,
    conversation_id: &str,
    depth: usize,
    inspected: &mut usize,
) -> Option<(u64, PathBuf)> {
    newest_codex_rollout(directory, conversation_id, depth, inspected)
        .map(|(modified, path)| (modified.as_secs(), path))
}

fn newest_codex_rollout(
    directory: &Path,
    conversation_id: &str,
    depth: usize,
    inspected: &mut usize,
) -> Option<(Duration, PathBuf)> {
    if depth > 4 || *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
        return None;
    }
    let entries = fs::read_dir(directory).ok()?;
    let suffix = format!("{conversation_id}.jsonl");
    let mut best: Option<(Duration, PathBuf)> = None;
    for entry in entries
        .flatten()
        .take(MAX_TRANSCRIPT_DISCOVERY_ENTRIES.saturating_sub(*inspected))
    {
        if *inspected >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
            break;
        }
        *inspected += 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let candidate = if kind.is_dir() {
            newest_codex_rollout(&entry.path(), conversation_id, depth + 1, inspected)
        } else if kind.is_file()
            && transcript_name(&entry.path()).is_some_and(|name| name.ends_with(&suffix))
            && codex_file_has_identity(&entry.path(), conversation_id)
        {
            Some((modified_at(&entry.path()), entry.path()))
        } else {
            None
        };
        if candidate.as_ref().is_some_and(|(modified, _)| {
            best.as_ref().is_none_or(|(current, _)| modified > current)
        }) {
            best = candidate;
        }
    }
    best
}

pub fn transcript_from_file(
    path: &Path,
    provider: &str,
    conversation_id: &str,
    parse: fn(&Value) -> Option<(ConversationTurnRole, String)>,
) -> Result<ProviderConversationTranscript, String> {
    transcript_window(
        path,
        provider,
        conversation_id,
        parse,
        MAX_TRANSCRIPT_SOURCE_BYTES,
        MAX_TRANSCRIPT_OUTPUT_BYTES,
        MAX_TRANSCRIPT_ENTRIES,
    )
}

/// The transcript with the tool calls between its messages (see [`tools`]).
pub fn activity_from_file(
    path: &Path,
    provider: &str,
    conversation_id: &str,
) -> Result<ProviderConversationActivity, String> {
    activity_page_from_file(path, provider, conversation_id, ActivityPage::Newest)
}

/// Which records of a transcript one read of [`activity_page_from_file`]
/// answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivityPage {
    /// The newest records, including a final record without a line break.
    Newest,
    /// The newest records while the provider is writing. Like `After`, leave
    /// an unfinished line for the next read, even if its JSON already parses.
    Live,
    /// The records that end just before an earlier page's `older_cursor`.
    /// Pages are whole records and never overlap, so an older page joins the
    /// newer one exactly where it stopped. An older page's calls still say
    /// how they ended when their results fall just past its end.
    Before(u64),
    /// What the provider appended since a read whose `newer_cursor` this is:
    /// the records from there to the end, with how that read's calls ended
    /// (`results`), within the newest read's bounds. A read that cannot reach
    /// back to the cursor names an `older_cursor`, and the records between
    /// are only in a whole read. Another file at the transcript's name (one
    /// renamed over it), or one with no record starting at the cursor (cut or
    /// rewritten), fails the read; so does a tree (Pi's), which is only read
    /// whole.
    After(NewerCursor),
}

/// One page of [`activity_from_file`].
pub fn activity_page_from_file(
    path: &Path,
    provider: &str,
    conversation_id: &str,
    page: ActivityPage,
) -> Result<ProviderConversationActivity, String> {
    match page {
        ActivityPage::Newest | ActivityPage::Live => {
            let limits = Limits {
                live: page == ActivityPage::Live,
                ..Limits::NEWEST
            };
            activity_window(path, provider, conversation_id, limits, None, 0)
        }
        ActivityPage::Before(before) => activity_window(
            path,
            provider,
            conversation_id,
            Limits::PAGE,
            Some(before),
            0,
        ),
        ActivityPage::After(_) if follows_branch(provider) => {
            Err("provider transcript is only read whole".to_string())
        }
        ActivityPage::After(cursor) => {
            if file_identity(path).map_err(|error| format!("read provider transcript: {error}"))?
                != cursor.file
            {
                return Err("provider transcript was replaced since the newer read".to_string());
            }
            activity_window(
                path,
                provider,
                conversation_id,
                Limits {
                    live: true,
                    ..Limits::DEFAULT
                },
                None,
                cursor.offset,
            )
        }
    }
}

/// An opaque identity of the file at `path`: the same for one file however
/// it is appended to or renamed, another for a different file at the same
/// name (one renamed over it). Its device and inode, or its volume and file
/// index on Windows; comparable within one process.
pub fn file_identity(path: &Path) -> std::io::Result<String> {
    Ok(handle_identity(&same_file::Handle::from_path(path)?))
}

fn handle_identity(handle: &same_file::Handle) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    handle.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn activity_window(
    path: &Path,
    provider: &str,
    conversation_id: &str,
    limits: Limits,
    before: Option<u64>,
    after: u64,
) -> Result<ProviderConversationActivity, String> {
    let (parse, tool_events) = provider_parsers(provider)?;
    let window = read_window(
        path,
        provider,
        conversation_id,
        parse,
        Some(tool_events),
        limits,
        before,
        after,
    )?;
    let newer_cursor = window
        .newer_cursor
        .map(|offset| {
            file_identity(path)
                .map(|file| NewerCursor { offset, file })
                .map_err(|error| format!("read provider transcript: {error}"))
        })
        .transpose()?;
    Ok(ProviderConversationActivity {
        transcript: window.transcript,
        tools: window.tools,
        older_cursor: window.older_cursor,
        size: newer_cursor.is_some().then_some(window.size),
        newer_cursor,
        results: window.results,
    })
}

/// Reads the turn a record holds: what the person or the agent said. What a
/// provider wrote itself is none.
pub type TurnParser = fn(&Value) -> Option<(ConversationTurnRole, String)>;

fn provider_parsers(provider: &str) -> Result<(TurnParser, ToolEventParser), String> {
    let parser = turn_parser(provider)
        .ok_or_else(|| "provider transcript export is unsupported".to_string())?;
    let tool_events = tool_events_for(provider)
        .ok_or_else(|| "provider transcript export is unsupported".to_string())?;
    Ok((parser, tool_events))
}

/// The turn parser of a provider whose transcript this crate reads.
#[must_use]
pub fn turn_parser(provider: &str) -> Option<TurnParser> {
    match provider {
        "claude" => Some(claude_turn),
        "codex" => Some(codex_turn),
        "pi" => Some(pi_turn),
        "antigravity" => Some(antigravity_turn),
        _ => None,
    }
}

/// Whether a newer read can continue a provider's transcript from an earlier
/// read's `newer_cursor` (see [`ActivityPage::After`]): every transcript this
/// crate reads but a tree, which is only read whole.
#[must_use]
pub fn reads_appended(provider: &str) -> bool {
    turn_parser(provider).is_some() && !follows_branch(provider)
}

/// Whether a provider's transcript is a tree whose reader shows one branch of
/// it, the conversation's, rather than every record: Pi's (see [`pi`]).
fn follows_branch(provider: &str) -> bool {
    provider == "pi"
}

#[derive(Clone, Copy)]
struct Limits {
    live: bool,
    initial_prompt_at: Option<u64>,
    /// How a Work message Dure typed is known among the inputs.
    typed: Option<final_turn::TypedMessage>,
    source: u64,
    output: usize,
    entries: usize,
    tool_bytes: usize,
    tool_calls: usize,
}

impl Limits {
    const DEFAULT: Self = Self {
        live: false,
        initial_prompt_at: None,
        typed: None,
        source: MAX_TRANSCRIPT_SOURCE_BYTES,
        output: MAX_TRANSCRIPT_OUTPUT_BYTES,
        entries: MAX_TRANSCRIPT_ENTRIES,
        tool_bytes: MAX_TOOL_OUTPUT_BYTES,
        tool_calls: MAX_TOOL_CALLS,
    };
    /// The newest page of a view that follows the transcript: a fifth below
    /// the bounds a view projects one read within (10,000 messages), so what
    /// the agent appends during a turn joins it for a while before the view
    /// needs a whole read again.
    const NEWEST: Self = Self {
        output: 12 * 1024 * 1024,
        entries: 8_000,
        tool_bytes: 6 * 1024 * 1024,
        tool_calls: 8_000,
        ..Self::DEFAULT
    };
    /// One older page a reader asks for on demand: small enough to answer
    /// quickly, large enough that a long conversation takes few pages.
    const PAGE: Self = Self {
        source: MAX_TRANSCRIPT_PAGE_SOURCE_BYTES,
        output: MAX_TRANSCRIPT_PAGE_OUTPUT_BYTES,
        entries: MAX_TRANSCRIPT_PAGE_ENTRIES,
        ..Self::DEFAULT
    };
    /// One older page answered across a backend connection: a [`Self::PAGE`]
    /// whose messages and calls fit one backend response.
    const BACKEND_PAGE: Self = Self {
        output: MAX_BACKEND_PAGE_OUTPUT_BYTES,
        entries: MAX_BACKEND_PAGE_ENTRIES,
        tool_bytes: MAX_BACKEND_PAGE_TOOL_BYTES,
        tool_calls: MAX_BACKEND_PAGE_TOOL_CALLS,
        ..Self::PAGE
    };
}

fn transcript_window(
    path: &Path,
    provider: &str,
    conversation_id: &str,
    parse: fn(&Value) -> Option<(ConversationTurnRole, String)>,
    source_limit: u64,
    output_limit: usize,
    entry_limit: usize,
) -> Result<ProviderConversationTranscript, String> {
    read_window(
        path,
        provider,
        conversation_id,
        parse,
        None,
        Limits {
            source: source_limit,
            output: output_limit,
            entries: entry_limit,
            ..Limits::DEFAULT
        },
        None,
        0,
    )
    .map(|window| window.transcript)
}

/// One transcript record that says something a reader shows: its own message
/// and the tool events it records, at its byte offset in the file.
struct WindowRecord {
    offset: u64,
    entry: Option<ProviderTranscriptEntry>,
    tool_events: Vec<ToolEvent>,
    tool_bytes: usize,
    tool_calls: usize,
}

/// One line of a transcript.
enum TranscriptRecord {
    Blank,
    Unreadable,
    /// `lossless` unless a byte of it is no UTF-8.
    Read {
        value: Value,
        lossless: bool,
    },
}

impl TranscriptRecord {
    fn decode(raw: &[u8]) -> Self {
        let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if raw.iter().all(u8::is_ascii_whitespace) {
            return Self::Blank;
        }
        let line = String::from_utf8_lossy(raw);
        let lossless = matches!(line, std::borrow::Cow::Borrowed(_));
        serde_json::from_str(&line).map_or(Self::Unreadable, |value| Self::Read { value, lossless })
    }
}

struct TranscriptWindow {
    final_turn: Option<final_turn::FinalTurn>,
    transcript: ProviderConversationTranscript,
    tools: Vec<ProviderToolCall>,
    older_cursor: Option<u64>,
    newer_cursor: Option<u64>,
    size: ActivitySize,
    results: Vec<ProviderToolResult>,
}

/// The records of `path` that end by `before` (by default, its end) and start
/// no earlier than `after`, the newest first within the bounds. `after` is a
/// record's start, where the records a reader already shows end; 0 is the
/// transcript's start.
#[allow(clippy::too_many_arguments)]
fn read_window(
    path: &Path,
    provider: &str,
    conversation_id: &str,
    parse: TurnParser,
    tool_events: Option<ToolEventParser>,
    Limits {
        live,
        initial_prompt_at,
        typed,
        source: source_limit,
        output: output_limit,
        entries: entry_limit,
        tool_bytes: tool_byte_limit,
        tool_calls: tool_call_limit,
    }: Limits,
    before: Option<u64>,
    after: u64,
) -> Result<TranscriptWindow, String> {
    let read_error = |error| format!("read provider transcript: {error}");
    let changed = || "provider transcript changed since the newer page was read".to_string();
    let mut file = TranscriptFile::open(path).map_err(read_error)?;
    let metadata = file.metadata().clone();
    if !metadata.is_file() {
        return Err("provider transcript is not a regular file".to_string());
    }
    // Snapshot a bounded range, even while the provider continues appending.
    // It holds the byte before its start, so a record exactly on the boundary
    // is retained.
    let tail = file
        .tail(before, after, source_limit, u64::MAX)
        .map_err(read_error)?
        .ok_or_else(changed)?;
    let (start, end, bytes) = (tail.start, tail.end, tail.bytes);
    if after > end {
        return Err("provider transcript range is invalid".to_string());
    }
    // A floor inside the range is where a record starts: right after a line
    // break. Anywhere else the transcript is not the one it was measured in.
    if start == after && after > 0 && bytes.first() != Some(&b'\n') {
        return Err(changed());
    }
    let (mut offset, bytes) = if start > 0 {
        // Never decode a partial JSON record or split UTF-8 code point.
        let boundary = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1);
        (start - 1 + boundary as u64, &bytes[boundary..])
    } else {
        (0, &bytes[..])
    };
    let records_start = offset;
    // A whole read may show a final record without a line break. Only
    // another whole read can follow it without repeating that record.
    let mut whole_through = records_start;
    let mut unterminated_tail = false;
    // In a tree, only the conversation's branch: a branch left behind is no
    // part of what the conversation says.
    let branch = follows_branch(provider)
        .then(|| pi::branch(&mut file, bytes, records_start, before))
        .transpose()?;
    let mut lossless = !branch.as_ref().is_some_and(|branch| branch.broken);
    let mut final_response = None;
    let mut final_turn =
        final_turn::Collector::new(records_start == 0 && lossless, initial_prompt_at)
            .reading(typed);
    let mut records = VecDeque::<WindowRecord>::new();
    let mut compactions = CompactionReader::default();
    let mut asks_nothing = false;
    let (mut output_bytes, mut entry_count) = (0usize, 0usize);
    let (mut tool_bytes, mut tool_calls) = (0usize, 0usize);
    // Records left out at the front stay for an older page, which starts
    // where the kept ones do.
    let mut trimmed = false;
    let mut cut = records_start;
    for raw in bytes.split_inclusive(|byte| *byte == b'\n') {
        if initial_prompt_at.is_some() && final_turn.has_initial_answer() {
            break;
        }
        let record_offset = offset;
        offset += raw.len() as u64;
        let terminated = raw.last() == Some(&b'\n');
        if terminated {
            whole_through = offset;
        } else if live && branch.is_none() && file.seekable_len().is_some() {
            // Only the line break commits a live record. Stop before decoding
            // so its text, tool events and final response all stay together.
            break;
        }
        if branch
            .as_ref()
            .is_some_and(|branch| !branch.records.contains(&record_offset))
        {
            continue;
        }
        let value = match TranscriptRecord::decode(raw) {
            TranscriptRecord::Blank => continue,
            TranscriptRecord::Unreadable => {
                lossless = false;
                final_turn.unread_record();
                continue;
            }
            TranscriptRecord::Read {
                value,
                lossless: whole,
            } => {
                if !whole {
                    lossless = false;
                    final_turn.unread_record();
                }
                value
            }
        };
        unterminated_tail = !terminated;
        final_turn.record(provider, &value, record_offset, parse);
        asks_nothing |= provider == "claude" && claude_command_caveat(&value);
        let mut ends_turn = false;
        if let Some(text) =
            provider_final_response(provider, &value).filter(|text| !text.trim().is_empty())
        {
            if text.len() > MAX_TRANSCRIPT_OUTPUT_BYTES {
                return Err("provider final response exceeds the output limit".to_string());
            }
            final_response = Some(text);
            ends_turn = true;
        }
        let mut entry = None;
        let mut taken = false;
        if let Some((role, text)) = parse(&value) {
            // The note speaks of the next record alone, also where that one
            // joins the summary before it.
            let noted = role == ConversationTurnRole::User && std::mem::take(&mut asks_nothing);
            if role == ConversationTurnRole::User {
                let before = records.back_mut().and_then(|record| record.entry.as_mut());
                taken = before.is_some_and(|entry| take_command(entry, &text));
                if taken {
                    output_bytes += text.len();
                } else {
                    final_response = None;
                }
            }
            if !taken && !text.trim().is_empty() {
                let (attachments, attached_files) = if role == ConversationTurnRole::User {
                    (
                        images::attachments(provider, &value, record_offset),
                        images::attached_files(&text, record_offset),
                    )
                } else {
                    (Vec::new(), Vec::new())
                };
                let mut made = ProviderTranscriptEntry::new(role, text, attachments);
                made.attached_files = attached_files;
                made.reports_error = provider == "claude" && claude_main_thread_error(&value);
                made.asks_nothing = noted && made.text.starts_with('/');
                made.ends_turn = ends_turn && role == ConversationTurnRole::Agent;
                entry = Some(made);
            }
        } else {
            entry = compactions.entry(provider, &value);
        }
        let events = tool_events.map_or_else(Vec::new, |tool_events| tool_events(&value));
        if entry.is_some() || !events.is_empty() {
            let record = WindowRecord {
                offset: record_offset,
                tool_bytes: events.iter().map(tools::event_bytes).sum(),
                tool_calls: events
                    .iter()
                    .filter(|event| matches!(event, ToolEvent::Call { .. }))
                    .count(),
                entry,
                tool_events: events,
            };
            if let Some(entry) = &record.entry {
                output_bytes += entry.output_bytes();
                entry_count += 1;
            }
            tool_bytes += record.tool_bytes;
            tool_calls += record.tool_calls;
            records.push_back(record);
        } else if !taken {
            continue;
        }
        while output_bytes > output_limit
            || entry_count > entry_limit
            || tool_bytes > tool_byte_limit
            || tool_calls > tool_call_limit
        {
            let Some(oldest) = records.pop_front() else {
                break;
            };
            if let Some(entry) = &oldest.entry {
                output_bytes -= entry.output_bytes();
                entry_count -= 1;
            }
            tool_bytes -= oldest.tool_bytes;
            tool_calls -= oldest.tool_calls;
            trimmed = true;
            cut = match records.front() {
                Some(next) => next.offset,
                None => {
                    // One record larger than a whole page: no page can show
                    // it, so the next older page starts before it.
                    lossless = false;
                    oldest.offset
                }
            };
        }
    }
    // Older records the bounds left out of the range, or, in a tree, the
    // branch's older entries. The page before a branch continues it from the
    // parent of the branch's oldest entry here, so that is where it ends.
    let more = match &branch {
        Some(branch) => {
            if branch.continues && start == 0 {
                // The parent the branch names is nowhere in the file.
                lossless = false;
            }
            branch.continues && start > after
        }
        None => start > after,
    };
    if !trimmed {
        cut = match &branch {
            Some(branch) => match branch.oldest {
                Some(oldest) => oldest,
                None if more => {
                    return Err("provider transcript branch continues before one page".to_string());
                }
                None => records_start,
            },
            None => records
                .front()
                .map_or(records_start, |record| record.offset),
        };
    }
    // Skipping an oversized record at the floor leaves nothing to page into.
    // A read of what was appended says so instead: only a whole read helps.
    let appended = before.is_none() && after > 0;
    let older_cursor = (more || (trimmed && (cut > after || appended))).then(|| {
        // A record longer than the read window leaves no whole record in it;
        // the older page then starts inside that record.
        if cut >= end {
            lossless = false;
            start
        } else {
            cut
        }
    });
    let unchanged = before.is_some()
        || fs::metadata(path).ok().is_some_and(|after| {
            after.len() == metadata.len() && after.modified().ok() == metadata.modified().ok()
        });
    let mut entries = Vec::with_capacity(entry_count);
    let mut window = tools::ToolWindow::default();
    for record in records {
        if let Some(entry) = record.entry {
            entries.push(entry);
        }
        // A record's own text comes before the calls it makes.
        if !window.apply(record.tool_events, entries.len()) {
            lossless = false;
        }
    }
    // A read from a floor to the end continues the read that ended there,
    // which holds the calls these results end.
    let results = if appended {
        window.take_earlier()
    } else {
        Vec::new()
    };
    let mut tools = window.finish(0);
    if let (Some(end), Some(tool_events)) = (before, tool_events) {
        settle_last_turn(
            &mut file,
            end,
            source_limit,
            tool_events,
            &entries,
            &mut tools,
        )
        .map_err(read_error)?;
    }
    Ok(TranscriptWindow {
        final_turn: final_turn.finish(),
        transcript: ProviderConversationTranscript {
            schema_version: 1,
            provider: provider.to_string(),
            conversation_id: conversation_id.to_string(),
            history_complete: older_cursor.is_none() && lossless && unchanged,
            final_response,
            entries,
        },
        tools,
        older_cursor,
        newer_cursor: (before.is_none() && !follows_branch(provider) && !unterminated_tail)
            .then_some(whole_through),
        size: ActivitySize {
            text_bytes: output_bytes,
            tool_bytes,
        },
        results,
    })
}

/// How the calls an older page's last turn left open ended. A page that ends
/// between a call and its result leaves the result to the newer page, which
/// holds no call to give it to, so the older page reads past its `end` until
/// each has ended or `source_limit` bytes, as a read settles a call whose
/// result follows a message sent while it ran. It takes nothing else from
/// those records; they stay the newer page's. A call left open in an earlier
/// turn was cut off, so nothing is read for it.
fn settle_last_turn(
    file: &mut TranscriptFile,
    end: u64,
    source_limit: u64,
    tool_events: ToolEventParser,
    entries: &[ProviderTranscriptEntry],
    tools: &mut [ProviderToolCall],
) -> std::io::Result<()> {
    let last_turn = entries
        .iter()
        .rposition(|entry| entry.role == ConversationTurnRole::User)
        .map_or(0, |index| index + 1);
    let mut open = tools
        .iter()
        .enumerate()
        .filter(|(_, call)| {
            call.after_entries >= last_turn && call.state == ProviderToolState::Running
        })
        .map(|(index, call)| (call.call_id.clone(), index))
        .collect::<std::collections::HashMap<_, _>>();
    if open.is_empty() {
        return Ok(());
    }
    let mut records = file.records_from(end)?.take(source_limit);
    let mut raw = Vec::new();
    while !open.is_empty() {
        raw.clear();
        if records.read_until(b'\n', &mut raw)? == 0 {
            break;
        }
        // A record cut by the bound, or one still being written, is not JSON.
        let Ok(value) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        for event in tool_events(&value) {
            let (ToolEvent::Call { call_id, state, .. } | ToolEvent::Result { call_id, state }) =
                event;
            if let Some(index) = open.remove(&call_id) {
                tools[index].state = state;
            }
        }
    }
    Ok(())
}

/// Gemini CLI's `.gemini` configuration and session folder for `home`,
/// honoring `GEMINI_CLI_HOME` (which names the parent home root, so Gemini
/// keeps its state under `$GEMINI_CLI_HOME/.gemini`).
#[must_use]
pub fn gemini_config_dir(home: &Path, var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    var("GEMINI_CLI_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.to_path_buf())
        .join(".gemini")
}

/// Where each provider keeps its conversations' transcripts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptRoots {
    pub claude_projects: PathBuf,
    pub codex_sessions: PathBuf,
    pub pi_sessions: PathBuf,
    pub antigravity_brain: PathBuf,
}

impl TranscriptRoots {
    /// The roots the providers themselves use for one user, given how its
    /// environment names them (`var`): `CLAUDE_CONFIG_DIR` or `~/.claude`,
    /// `CODEX_HOME` or `~/.codex`, `PI_CODING_AGENT_SESSION_DIR` (or the
    /// `sessions` of `PI_CODING_AGENT_DIR` or `~/.pi/agent`), and
    /// `DURE_ANTIGRAVITY_CONFIG_DIR/.gemini/antigravity-cli/brain` or
    /// `~/.gemini/antigravity-cli/brain`. An empty value names nothing, as for
    /// the providers.
    #[must_use]
    pub fn resolve(home: &Path, var: impl Fn(&str) -> Option<OsString>) -> Self {
        let named = |name: &str| {
            var(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let state = |name: &str, default: &str| named(name).unwrap_or_else(|| home.join(default));
        let antigravity_gemini = named("DURE_ANTIGRAVITY_CONFIG_DIR")
            .map(|root| root.join(".gemini"))
            .unwrap_or_else(|| home.join(".gemini"));
        Self {
            claude_projects: state("CLAUDE_CONFIG_DIR", ".claude").join("projects"),
            codex_sessions: state("CODEX_HOME", ".codex").join("sessions"),
            pi_sessions: named("PI_CODING_AGENT_SESSION_DIR").unwrap_or_else(|| {
                named("PI_CODING_AGENT_DIR")
                    .unwrap_or_else(|| home.join(".pi").join("agent"))
                    .join("sessions")
            }),
            antigravity_brain: antigravity_gemini.join("antigravity-cli").join("brain"),
        }
    }

    /// The roots under one provider state directory, the one a backend names
    /// a provider's state with: a credential profile's directory (Claude's
    /// `CLAUDE_CONFIG_DIR`, Codex's `CODEX_HOME`, Antigravity's `.gemini`
    /// state folder) or the provider's default, `~/.claude`, `~/.codex`,
    /// `~/.pi` or `~/.gemini`. Only the provider's own root is ever looked in.
    #[must_use]
    pub fn in_state_directory(home: &Path) -> Self {
        Self {
            claude_projects: home.join("projects"),
            codex_sessions: home.join("sessions"),
            pi_sessions: home.join("agent").join("sessions"),
            antigravity_brain: home.join("antigravity-cli").join("brain"),
        }
    }
}

pub fn read_roots(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
) -> Result<ProviderConversationTranscript, String> {
    let (parse, _) = provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation_id)?;
    transcript_from_file(&path, provider, conversation_id, parse)
}

/// [`read_roots`] with the tool calls between the messages.
pub fn read_roots_activity(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
) -> Result<ProviderConversationActivity, String> {
    provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation_id)?;
    activity_from_file(&path, provider, conversation_id)
}

/// The older page of [`read_roots_activity`] that ends `before` a cursor an
/// earlier page named, for a client across a backend connection: it joins
/// the pages before and after it as [`activity_page_from_file`] does, and
/// carries fewer messages and calls, so that it fits one backend response.
///
/// It never reads a record that starts before `after`: where the history a
/// view already shows below a gap ends (0 at the transcript's start). A page
/// that reaches `after` names no older cursor, so paging stops there and
/// joins the older rows exactly.
pub fn read_roots_activity_page(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    before: u64,
    after: u64,
) -> Result<ProviderConversationActivity, String> {
    provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation_id)?;
    activity_window(
        &path,
        provider,
        conversation_id,
        Limits::BACKEND_PAGE,
        Some(before),
        after,
    )
}

fn conversation_path(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
) -> Result<PathBuf, String> {
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let path = match provider {
        "claude" => {
            find_claude_conversation(&roots.claude_projects, conversation_id).map(|(_, path)| path)
        }
        "codex" => codex_rollout(&roots.codex_sessions, conversation_id),
        "pi" => find_pi_conversation(&roots.pi_sessions, conversation_id),
        "antigravity" => find_antigravity_conversation(&roots.antigravity_brain, conversation_id),
        _ => return Err("provider transcript export is unsupported".to_string()),
    };
    path.ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())
}

/// The rollout of a Codex conversation: the newest written of its active and
/// archived copies.
fn codex_rollout(codex_sessions: &Path, conversation_id: &str) -> Option<PathBuf> {
    let mut inspected = 0;
    let active = newest_codex_rollout(codex_sessions, conversation_id, 0, &mut inspected);
    let archived = codex_sessions
        .parent()
        .map(|root| root.join("archived_sessions"))
        .and_then(|directory| newest_codex_rollout(&directory, conversation_id, 0, &mut inspected));
    [active, archived]
        .into_iter()
        .flatten()
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

/// The cursor an older page of [`read_roots_activity_page`] reads before to
/// end just before turn `turn_id` of a Codex conversation: the offset of the
/// `task_started` event that opens the turn, its first record in the rollout.
/// A history that shows a conversation from that turn on places its start
/// there, so that the pages before it join it exactly. `None` when the rollout
/// records no such turn, as one written before Codex named its turns.
///
/// A history that starts partway through holds the newest turns, which are at
/// the rollout's end, so the rollout is read back from there.
pub fn codex_turn_start_cursor(
    codex_sessions: &Path,
    conversation_id: &str,
    turn_id: &str,
) -> Result<Option<u64>, String> {
    if !safe_id(conversation_id) || !safe_id(turn_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let path = codex_rollout(codex_sessions, conversation_id)
        .ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())?;
    let read_error = |error| format!("read provider transcript: {error}");
    TranscriptFile::open(&path)
        .and_then(|mut file| {
            file.last_record(None, turn_id.as_bytes(), |_, value| {
                codex_opened_turn(value) == Some(turn_id)
            })
        })
        .map(|record| record.map(|(offset, _)| offset))
        .map_err(read_error)
}

/// Where the records of turn `turn_id` of a Codex conversation end, looking
/// back from `before`: the offset of the `task_started` event of the first
/// turn the rollout opens after it, or `before` when none opens between them.
/// Records the provider writes for the turn after it completes, such as a
/// command that finishes later, stay with it. A timeline that holds the
/// conversation through that turn and resumes it at `before` leaves out the
/// records between them, which [`read_roots_activity_page`] pages with this
/// as its floor. `None` when no turn the rollout opens before `before` is
/// `turn_id`.
pub fn codex_turn_end_cursor(
    codex_sessions: &Path,
    conversation_id: &str,
    turn_id: &str,
    before: u64,
) -> Result<Option<u64>, String> {
    if !safe_id(conversation_id) || !safe_id(turn_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let path = codex_rollout(codex_sessions, conversation_id)
        .ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())?;
    let read_error = |error| format!("read provider transcript: {error}");
    let mut file = TranscriptFile::open(&path).map_err(read_error)?;
    if before > file.len().map_err(read_error)? {
        return Err("provider transcript changed since the newer page was read".to_string());
    }
    // Reading back from `before`, the earliest turn found so far starts where
    // the turn before it ends.
    let mut next_turn_start = before;
    let turn = file
        .last_record(
            Some(before),
            b"task_started",
            |offset, value| match codex_opened_turn(value) {
                Some(opened) if opened == turn_id => true,
                Some(_) => {
                    next_turn_start = offset;
                    false
                }
                None => false,
            },
        )
        .map_err(read_error)?;
    Ok(turn.map(|_| next_turn_start))
}

/// The turn a Codex rollout record opens: the `turn_id` of its `task_started`
/// event, the first record the rollout writes for a turn.
fn codex_opened_turn(value: &Value) -> Option<&str> {
    if value.get("type").and_then(Value::as_str) != Some("event_msg")
        || value.pointer("/payload/type").and_then(Value::as_str) != Some("task_started")
    {
        return None;
    }
    value.pointer("/payload/turn_id").and_then(Value::as_str)
}

/// Where the records of message `provider_message_id` of a Claude
/// conversation end, looking back from `before`: the offset just past the last
/// record that carries it, as its `uuid` (a person's message) or as its
/// `message.id` (a reply, which the provider writes one record per content
/// block). A timeline that holds the conversation through that message and
/// resumes it at `before` leaves out the records between them, which
/// [`read_roots_activity_page`] pages with this as its floor. `None` when no
/// record before `before` carries the message.
pub fn claude_message_end_cursor(
    claude_projects: &Path,
    conversation_id: &str,
    provider_message_id: &str,
    before: u64,
) -> Result<Option<u64>, String> {
    let message_id = !provider_message_id.is_empty()
        && provider_message_id.len() <= 256
        && provider_message_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._:+-_".contains(character));
    if !safe_id(conversation_id) || !message_id {
        return Err("provider conversation id is invalid".to_string());
    }
    let path = find_claude_conversation(claude_projects, conversation_id)
        .map(|(_, path)| path)
        .ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())?;
    let read_error = |error| format!("read provider transcript: {error}");
    let mut file = TranscriptFile::open(&path).map_err(read_error)?;
    if before > file.len().map_err(read_error)? {
        return Err("provider transcript changed since the newer page was read".to_string());
    }
    let carries_message = |value: &Value| {
        value.get("uuid").and_then(Value::as_str) == Some(provider_message_id)
            || value.pointer("/message/id").and_then(Value::as_str) == Some(provider_message_id)
    };
    file.last_record(Some(before), provider_message_id.as_bytes(), |_, value| {
        carries_message(value)
    })
    .map(|record| record.map(|(offset, length)| offset + length))
    .map_err(read_error)
}

/// The complete assistant text blocks recorded for `provider_message_id` in a
/// Claude conversation's JSONL transcript, in chronological order. Used to
/// backfill an answer whose live stream lost fragments across a Host replay
/// gap during backend handover (#2565).
pub fn claude_assistant_message_texts(
    claude_projects: &Path,
    conversation_id: &str,
    provider_message_id: &str,
) -> Result<Vec<String>, String> {
    let message_id = !provider_message_id.is_empty()
        && provider_message_id.len() <= 256
        && provider_message_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._:+-_".contains(character));
    if !safe_id(conversation_id) || !message_id {
        return Err("provider conversation id is invalid".to_string());
    }
    let path = find_claude_conversation(claude_projects, conversation_id)
        .map(|(_, path)| path)
        .ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())?;
    let content = bounded_suffix(&path, MAX_SESSION_SETTINGS_SOURCE_BYTES)
        .ok_or_else(|| "read provider transcript".to_string())?;
    let mut texts = Vec::new();
    for line in content.lines() {
        if !line.contains(provider_message_id) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("assistant")
            || value
                .get("isSidechain")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || value.pointer("/message/id").and_then(Value::as_str) != Some(provider_message_id)
        {
            continue;
        }
        match value.pointer("/message/content") {
            Some(Value::String(text)) if !text.is_empty() => texts.push(text.clone()),
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(text) = block.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        texts.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(texts)
}

/// The model and reasoning effort a conversation's latest main-thread turn
/// ran with, exactly as its provider recorded them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderSessionSettings {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// The latest turn sits at the end of a transcript, so a bounded suffix
/// suffices without reading a long conversation's whole history.
const MAX_SESSION_SETTINGS_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
/// What is read first, so a listing of many conversations stays quick.
const NEAR_SESSION_SETTINGS_BYTES: u64 = 256 * 1024;

/// Read the settings the conversation's latest turn ran with. A provider keeps
/// an in-session model or effort change only in the running account's own
/// configuration, or only in the session, so a relaunch cannot recover it
/// from configuration. Claude, Codex and agy record it on every turn instead.
///
/// Only requests since `written_since_ms` count when Dure relaunched the
/// conversation with a selection of its own (#2662). An older request can
/// finish after that selection (#5206).
pub fn read_session_settings_roots(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    written_since_ms: Option<u64>,
) -> Result<ProviderSessionSettings, String> {
    turn_settings_reader(provider).ok_or(SETTINGS_UNSUPPORTED)?;
    let path = conversation_path(roots, provider, conversation_id)?;
    read_session_settings(&path, provider, written_since_ms)
}

/// [`read_session_settings_roots`] of the conversation in `path`.
pub fn read_session_settings(
    path: &Path,
    provider: &str,
    written_since_ms: Option<u64>,
) -> Result<ProviderSessionSettings, String> {
    let turn = turn_settings_reader(provider).ok_or(SETTINGS_UNSUPPORTED)?;
    Ok(read_session_record(path, provider, written_since_ms, turn)?.unwrap_or_default())
}

/// Reads `requestedModel` and `effort` for the newest real main-thread
/// assistant record matching one of `message_ids` (oldest to newest) in
/// Claude's JSONL transcript; never reads across turns (#2718).
pub fn read_claude_message_turn_settings(
    home: &Path,
    session_id: &str,
    message_ids: &[String],
) -> Option<ProviderSessionSettings> {
    if !safe_id(session_id) || message_ids.is_empty() {
        return None;
    }
    let (_, path) = find_claude_conversation(&home.join("projects"), session_id)?;
    for bytes in [
        NEAR_SESSION_SETTINGS_BYTES,
        MAX_SESSION_SETTINGS_SOURCE_BYTES,
    ] {
        let content = bounded_suffix(&path, bytes)?;
        for target in message_ids.iter().rev() {
            for line in content.lines().rev() {
                if !line.contains(target.as_str()) {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if value.pointer("/message/id").and_then(Value::as_str) != Some(target.as_str()) {
                    continue;
                }
                if let Some(settings) =
                    claude_turn_settings(&value).filter(|s| s.model.is_some() || s.effort.is_some())
                {
                    return Some(settings);
                }
            }
        }
    }
    None
}

/// What a conversation's latest main-thread turn ran on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderTurnRun {
    /// The model that answered, as the provider reports it. Claude's can differ
    /// from the one [`ProviderSessionSettings`] says was asked for: it leaves
    /// out a context-window suffix, and names the model a fallback ran on.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// When it was recorded, as the provider wrote it (RFC 3339).
    pub recorded_at: Option<String>,
    /// When the model was asked, likewise. A change of model made later than
    /// this did not reach it. `None` where the newest records don't say, or
    /// nobody asked.
    pub asked_at: Option<String>,
}

/// Whether `provider` records the model and effort of each turn.
pub fn records_turn_settings(provider: &str) -> bool {
    turn_settings_reader(provider).is_some()
}

/// What the latest main-thread turn of the conversation in `path` ran on, in
/// any mode, or `None` when its newest records hold no turn. When the model
/// was asked can lie much further back, so it is looked for only where
/// `when_asked` says of what the turn ran on that it matters.
pub fn read_latest_turn_run(
    path: &Path,
    provider: &str,
    when_asked: impl Fn(&ProviderTurnRun) -> bool,
) -> Result<Option<ProviderTurnRun>, String> {
    match provider {
        "claude" => read_newest_records(path, |newest_first| {
            claude_latest_run(newest_first, &when_asked)
        }),
        "codex" => codex_latest_run(path, when_asked)
            .map_err(|error| format!("read provider transcript: {error}")),
        "antigravity" => read_newest_records(path, antigravity::antigravity_latest_run),
        _ => Err(SETTINGS_UNSUPPORTED.to_string()),
    }
}

fn claude_latest_run(
    mut newest_first: NewestRecords<'_>,
    when_asked: impl Fn(&ProviderTurnRun) -> bool,
) -> Option<Found<ProviderTurnRun>> {
    let (run, reply) = newest_first.find_map(|value| {
        let settings = claude_turn_settings(&value)?;
        let run = ProviderTurnRun {
            model: recorded_setting(value.pointer("/message/model")).or(settings.model),
            effort: settings.effort,
            recorded_at: recorded_at(&value),
            asked_at: None,
        };
        Some((run, recorded_setting(value.pointer("/message/id"))))
    })?;
    if !when_asked(&run) {
        return Some(Found::Settled(run));
    }
    let asked = claude_asked_at(newest_first, reply);
    Some(asked.map(|asked_at| ProviderTurnRun { asked_at, ..run }))
}

fn claude_asked_at(older: NewestRecords<'_>, reply: Option<String>) -> Found<Option<String>> {
    let mut asked_at = None;
    // Claude asks its model with each prompt and each tool's result. It
    // records a reply in parts, and the result of a tool that one part called
    // can stand before the next part: only what is older than the whole reply
    // asked for it.
    let mut reply_is_whole = reply.is_none();
    for value in older {
        if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        match value.get("type").and_then(Value::as_str) {
            Some("assistant") if !reply_is_whole => {
                if recorded_setting(value.pointer("/message/id")) == reply {
                    asked_at = None;
                } else {
                    reply_is_whole = true;
                }
            }
            Some("user") if asked_at.is_none() => asked_at = recorded_at(&value),
            _ => {}
        }
        if reply_is_whole && asked_at.is_some() {
            return Found::Settled(asked_at);
        }
    }
    Found::SoFar(asked_at)
}

/// Codex records what a turn runs on as it starts, and again when it compacts
/// the conversation during the turn, which keeps the model it started with. A
/// long turn leaves megabytes after that, so only the records looked for are
/// decoded.
fn codex_latest_run(
    path: &Path,
    when_asked: impl Fn(&ProviderTurnRun) -> bool,
) -> std::io::Result<Option<ProviderTurnRun>> {
    let mut file = TranscriptFile::open(path)?;
    let mut latest = None;
    let context = file.last_record(None, b"turn_context", |_, value| {
        latest = codex_turn_context(value).map(|payload| {
            let settings = codex_recorded_settings(payload);
            let run = ProviderTurnRun {
                model: settings.model,
                effort: settings.effort,
                recorded_at: recorded_at(value),
                asked_at: None,
            };
            (run, recorded_setting(payload.get("turn_id")))
        });
        latest.is_some()
    })?;
    let (Some((offset, _)), Some((mut run, turn))) = (context, latest) else {
        return Ok(None);
    };
    if when_asked(&run) {
        match turn {
            // Codex before it named its turns.
            None => run.asked_at.clone_from(&run.recorded_at),
            Some(turn) => {
                file.last_record(Some(offset), b"task_started", |_, value| {
                    let opened = codex_opened_turn(value);
                    if opened == Some(turn.as_str()) {
                        run.asked_at = recorded_at(value);
                    }
                    opened.is_some()
                })?;
            }
        }
    }
    Ok(Some(run))
}

/// Antigravity names a step's time `created_at`, the others `timestamp`.
fn recorded_at(value: &Value) -> Option<String> {
    recorded_setting(value.get("timestamp").or_else(|| value.get("created_at")))
}

/// What a conversation's records say of the model it runs now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionModel {
    /// The model its latest main-thread turn ran with.
    Recorded(String),
    /// A record since its latest turn names the model as the provider shows
    /// it. Claude's limit message names the one whose own window that turn ran
    /// out of: `Fable`. Only a window the account reports for that name makes
    /// it a model; any other name, such as `Extra usage`, leaves the model
    /// unknown, not the turn's. agy names one the person picked with their
    /// next prompt: `Gemini 4 Neon (High)`.
    Shown(String),
    /// No turn records one: it runs the model it was started with.
    Unrecorded,
    /// The person ran `/model` in Claude Code after its latest turn. The
    /// change is recorded only with the next turn, so the model is unknown.
    ChangedSince,
}

/// The model the conversation runs now: [`read_session_settings_roots`]'s,
/// unless a record since its latest turn says more: Claude's limit message
/// names the model whose window ran out, and a `/model` makes it unknown
/// (#2662); agy's prompt names the one picked before it, also where the turn
/// then failed without a reply (#1925). Records written before `written_since_ms` say nothing, as there.
pub fn read_session_model_roots(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    written_since_ms: Option<u64>,
) -> Result<SessionModel, String> {
    let turn = turn_settings_reader(provider).ok_or(SETTINGS_UNSUPPORTED)?;
    let claude = provider == "claude";
    let agy = provider == "antigravity";
    let says = |value: &Value| {
        if claude && claude_model_command(value) {
            return Some(SessionModel::ChangedSince);
        }
        if let Some(model) = claude.then(|| claude_limit_model(value)).flatten() {
            return Some(SessionModel::Shown(model));
        }
        if let Some(model) = agy
            .then(|| antigravity::antigravity_picked_model(value))
            .flatten()
        {
            return Some(SessionModel::Shown(model.to_owned()));
        }
        // Its own quota group limits a model without a level too.
        if agy {
            let (model, _) = antigravity::antigravity_step_model(value)?;
            return Some(SessionModel::Recorded(model.to_owned()));
        }
        turn(value).map(|settings| {
            settings
                .model
                .map_or(SessionModel::Unrecorded, SessionModel::Recorded)
        })
    };
    let path = conversation_path(roots, provider, conversation_id)?;
    let latest = read_session_record(&path, provider, written_since_ms, says)?;
    Ok(latest.unwrap_or(SessionModel::Unrecorded))
}

/// Claude's message that a usage limit stopped the conversation's turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LimitMessage {
    /// The record's ID, which names this one stop.
    pub uuid: String,
    /// The model whose own window ran out, as Claude names it (`Fable`);
    /// `None` for a window over every model, such as the weekly one.
    pub model: Option<String>,
}

/// Whether the provider writes a message of its own where an API error, a
/// usage limit among them, stopped a turn, as Claude does, which
/// [`read_limit_message_roots`] and [`read_api_error_roots`] read.
pub fn writes_api_errors(provider: &str) -> bool {
    provider == "claude"
}

/// Claude's message that an API error ended the conversation's turn: its own
/// class for the error and the HTTP status of the request that failed, each
/// `None` where Claude names none, as for a connection that was lost.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiError {
    pub error: Option<String>,
    pub status: Option<u16>,
    pub written_at_ms: Option<u64>,
}

/// Claude's limit message, where it is the conversation's latest word since
/// its latest main-thread turn: that turn ran out of a usage window, and
/// nothing ran since (#2662). Anything the main thread was told since, the
/// person's next prompt or a `/model`, leaves none, as a turn does: Claude
/// answers a prompt it cannot run with the same message again. Records
/// written before `written_since_ms` say nothing, as in
/// [`read_session_settings_roots`]. Other providers write no such message.
pub fn read_limit_message_roots(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    written_since_ms: Option<u64>,
) -> Result<Option<LimitMessage>, String> {
    read_latest_error(
        roots,
        provider,
        conversation_id,
        written_since_ms,
        |value| {
            claude_limit_name(value).map(|name| {
                let model = name.starts_with(char::is_uppercase).then_some(name);
                let uuid = recorded_setting(value.get("uuid"));
                uuid.map(|uuid| LimitMessage { uuid, model })
            })
        },
    )
}

/// Claude's message that an API error ended the conversation's latest
/// main-thread turn, where nothing ran and nobody wrote since, as
/// [`read_limit_message_roots`] reads its limit's (#4529).
pub fn read_api_error_roots(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    written_since_ms: Option<u64>,
) -> Result<Option<ApiError>, String> {
    read_latest_error(
        roots,
        provider,
        conversation_id,
        written_since_ms,
        |value| {
            claude_main_thread_error(value).then(|| {
                Some(ApiError {
                    error: recorded_setting(value.get("error")),
                    status: value
                        .get("apiErrorStatus")
                        .and_then(Value::as_u64)
                        .and_then(|status| u16::try_from(status).ok()),
                    written_at_ms: value
                        .get("timestamp")
                        .and_then(Value::as_str)
                        .and_then(unix_ms),
                })
            })
        },
    )
}

/// What `error` reads of the message that is the conversation's latest word
/// since its latest main-thread turn. `error` answers `None` for a record
/// that is no such message.
fn read_latest_error<T>(
    roots: &TranscriptRoots,
    provider: &str,
    conversation_id: &str,
    written_since_ms: Option<u64>,
    error: impl Fn(&Value) -> Option<Option<T>>,
) -> Result<Option<T>, String> {
    if !writes_api_errors(provider) {
        return Ok(None);
    }
    let turn = turn_settings_reader(provider).ok_or(SETTINGS_UNSUPPORTED)?;
    let says = |value: Value| {
        if claude_main_thread_input(&value) {
            return Some(None);
        }
        error(&value).or_else(|| turn(&value).map(|_| None))
    };
    let path = conversation_path(roots, provider, conversation_id)?;
    let latest = read_newest_records(&path, |newest_first| {
        written_since(newest_first, written_since_ms)
            .find_map(|value| says(value).map(Found::Settled))
    })?;
    Ok(latest.flatten())
}

const SETTINGS_UNSUPPORTED: &str = "provider session settings are unsupported";

/// Reads the settings of a turn from the record that holds them.
type TurnSettingsReader = fn(&Value) -> Option<ProviderSessionSettings>;

fn turn_settings_reader(provider: &str) -> Option<TurnSettingsReader> {
    match provider {
        "claude" => Some(|value| {
            let mut settings = claude_turn_settings(value)?;
            // Keep the requested spelling (including [1m]). Older CLIs only
            // name the model on the reply to this very request.
            if settings.model.is_none() {
                settings.model = recorded_setting(value.pointer("/message/model"));
            }
            Some(settings)
        }),
        "codex" => Some(codex_turn_settings),
        "antigravity" => Some(antigravity::antigravity_turn_settings),
        _ => None,
    }
}

/// A conversation's records, from the latest back.
type NewestRecords<'a> = Box<dyn Iterator<Item = Value> + 'a>;

/// What a reader found in a conversation's newest records.
enum Found<T> {
    /// No older record changes it.
    Settled(T),
    /// Older records than were given could say more.
    SoFar(T),
}

impl<T> Found<T> {
    fn map<U>(self, f: impl FnOnce(T) -> U) -> Found<U> {
        match self {
            Self::Settled(value) => Found::Settled(f(value)),
            Self::SoFar(value) => Found::SoFar(f(value)),
        }
    }
}

/// What `read` finds in the newest records of the conversation in `path`.
fn read_newest_records<T>(
    path: &Path,
    read: impl Fn(NewestRecords<'_>) -> Option<Found<T>>,
) -> Result<Option<T>, String> {
    let mut so_far = None;
    // What is looked for is nearly always among the newest few.
    for max_bytes in [
        NEAR_SESSION_SETTINGS_BYTES,
        MAX_SESSION_SETTINGS_SOURCE_BYTES,
    ] {
        let content = bounded_suffix(path, max_bytes)
            .ok_or_else(|| "read provider transcript".to_string())?;
        let newest_first = content
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str(line).ok());
        so_far = match read(Box::new(newest_first)) {
            Some(Found::Settled(found)) => return Ok(Some(found)),
            Some(Found::SoFar(found)) => Some(found),
            None => None,
        };
    }
    Ok(so_far)
}

/// A late answer still belongs to the request that started it. Look for
/// that request in the same snapshot, even across the cutoff. Where the
/// provider recorded no request time, keep the record's own time (#4224).
fn read_session_record<T>(
    path: &Path,
    provider: &str,
    since: Option<u64>,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Option<T>, String> {
    let latest = read_newest_records(path, |mut records| {
        let (record, result) = written_since(records.by_ref(), since)
            .find_map(|value| read(&value).map(|result| (value, result)))?;
        let Some(since) = since else {
            return Some(Found::Settled(Some(result)));
        };
        let asked = match provider {
            "claude" if claude_turn_settings(&record).is_some() => {
                claude_asked_at(records, recorded_setting(record.pointer("/message/id")))
            }
            "codex" => {
                let id = record.pointer("/payload/turn_id");
                let Some(turn) = id.and_then(Value::as_str) else {
                    return Some(Found::Settled(Some(result)));
                };
                // Compaction repeats a turn's context, including its model.
                records
                    .find_map(|value| {
                        let opened = codex_opened_turn(&value)?;
                        let at = (opened == turn).then(|| recorded_at(&value)).flatten();
                        Some(Found::Settled(at))
                    })
                    .unwrap_or(Found::SoFar(None))
            }
            "antigravity" if antigravity::antigravity_step_model(&record).is_some() => {
                match records.find(|value| {
                    value.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE")
                }) {
                    Some(previous) => Found::Settled(recorded_at(&previous)),
                    None => Found::SoFar(None),
                }
            }
            _ => return Some(Found::Settled(Some(result))),
        };
        Some(asked.map(|at| {
            let asked_at = at.as_deref().and_then(unix_ms);
            asked_at.is_none_or(|ms| ms >= since).then_some(result)
        }))
    })?;
    Ok(latest.flatten())
}

/// `newest_first` up to the first record written before `written_since_ms`,
/// when given, which ends them.
fn written_since(
    newest_first: impl Iterator<Item = Value>,
    written_since_ms: Option<u64>,
) -> impl Iterator<Item = Value> {
    newest_first
        .take_while(move |value| written_since_ms.is_none_or(|since| !written_before(value, since)))
}

/// Whether `value` names a time before `since_ms`. The providers name one
/// on every turn; records are written in order, so one that names none
/// counts by where it is.
fn written_before(value: &Value, since_ms: u64) -> bool {
    recorded_at(value)
        .as_deref()
        .and_then(unix_ms)
        .is_some_and(|at| at < since_ms)
}

/// `recorded_at`, an RFC 3339 time as the provider wrote it, in Unix
/// milliseconds; `None` when it doesn't read or is before 1970.
pub(crate) fn unix_ms(recorded_at: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(recorded_at)
        .ok()
        .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
}

/// Whether `value` records a `/model` the person ran in Claude Code.
fn claude_model_command(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("user")
        && value
            .pointer("/message/content")
            .and_then(text_content)
            .and_then(|text| claude_local_command(&text))
            .is_some_and(|command| {
                matches!(command, ClaudeLocalCommand::Input(line)
                    if line == "/model" || line.starts_with("/model "))
            })
}

/// The model whose own window Claude's limit message `value` says the
/// session's turn ran out of: `Fable` in "You've hit your Fable limit ·
/// resets 4pm". Claude names a model as it shows it, capitalized, and a
/// limit over every model in lower case: "weekly", "session", "fast",
/// "5-hour". `None` for those, any other record and a subagent's.
fn claude_limit_model(value: &Value) -> Option<String> {
    claude_limit_name(value).filter(|name| name.starts_with(char::is_uppercase))
}

/// What the person, a command or a tool told Claude's main thread, which a
/// turn runs on; not a note Claude itself adds (`isMeta`).
fn claude_main_thread_input(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("user")
        && value.get("isSidechain").and_then(Value::as_bool) != Some(true)
        && value.get("isMeta").and_then(Value::as_bool) != Some(true)
}

/// Claude's own message that an API error stopped a main-thread turn.
fn claude_main_thread_error(value: &Value) -> bool {
    value.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true)
        && value.get("isSidechain").and_then(Value::as_bool) != Some(true)
}

/// The name Claude's limit message gives the window a main-thread turn ran
/// out of: a model's own (`Fable`), or one over every model (`weekly`).
fn claude_limit_name(value: &Value) -> Option<String> {
    if !claude_main_thread_error(value)
        || value.get("error").and_then(Value::as_str) != Some("rate_limit")
    {
        return None;
    }
    let text = value.pointer("/message/content").and_then(text_content)?;
    let (name, _) = text
        .trim_start()
        .strip_prefix("You've hit your ")?
        .split_once(" limit")?;
    Some(name.to_owned())
}

/// The whole records in the last `max_bytes` of a transcript, plain or
/// compressed. A compressed one is decoded from its start to read them.
pub fn bounded_suffix(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = TranscriptFile::open(path).ok()?;
    if !file.metadata().is_file() {
        return None;
    }
    let (_, bytes) = file
        .tail(None, 0, max_bytes, u64::MAX)
        .ok()??
        .whole_records();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The whole records in the last `max_bytes` of a `len`-byte line-delimited
/// file, and the offset of the first of them. A provider may still be
/// appending, so the last record can be incomplete.
pub fn bounded_suffix_records(
    file: &mut fs::File,
    len: u64,
    max_bytes: u64,
) -> std::io::Result<(u64, Vec<u8>)> {
    // The tail holds the byte before its start, so a record exactly on the
    // boundary is retained; one the boundary cuts is left out.
    Ok(seek_tail(file, len, None, 0, max_bytes, u64::MAX)?
        .map_or((len, Vec::new()), Tail::whole_records))
}

fn recorded_setting(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|setting| !setting.trim().is_empty())
        .map(str::to_owned)
}

fn claude_turn_settings(value: &Value) -> Option<ProviderSessionSettings> {
    // Subagent sidechains, synthetic replies and API errors did not run the
    // session's own selection.
    if value.get("type").and_then(Value::as_str) != Some("assistant")
        || value.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || value.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true)
        || value.pointer("/message/model").and_then(Value::as_str) == Some("<synthetic>")
    {
        return None;
    }
    // `requestedModel` keeps the selected spelling, including a context-window
    // suffix that the API-reported `message.model` omits.
    Some(ProviderSessionSettings {
        model: recorded_setting(value.get("requestedModel")),
        effort: recorded_setting(value.get("effort")),
    })
}

/// What Codex records as a turn starts.
fn codex_turn_context(value: &Value) -> Option<&Value> {
    (value.get("type").and_then(Value::as_str) == Some("turn_context"))
        .then(|| value.get("payload"))
        .flatten()
}

fn codex_turn_settings(value: &Value) -> Option<ProviderSessionSettings> {
    let payload = codex_turn_context(value)?;
    // Plan mode runs at its own configured effort, not the session's.
    if payload
        .pointer("/collaboration_mode/mode")
        .and_then(Value::as_str)
        == Some("plan")
    {
        return None;
    }
    Some(codex_recorded_settings(payload))
}

fn codex_recorded_settings(payload: &Value) -> ProviderSessionSettings {
    ProviderSessionSettings {
        model: recorded_setting(payload.get("model")),
        effort: recorded_setting(
            payload
                .get("effort")
                .or_else(|| payload.get("reasoning_effort")),
        ),
    }
}

/// Resolve exact history in the selected account's namespace without copying
/// credentials or project files. Claude's supported --resume UUID search crosses
/// project directories (2.1.223+); ambiguous duplicates cannot authorize a move.
pub fn preflight_project_move_history(
    provider_id: &str,
    profile_directory: Option<PathBuf>,
    conversation: &str,
) -> Result<(), &'static str> {
    if !safe_id(conversation) {
        return Err("agent_project_move_history_unavailable");
    }
    let directory = match provider_id {
        "codex" => ".codex",
        "claude" => ".claude",
        _ => return Err("agent_project_move_provider_history_unsupported"),
    };
    let home = profile_directory
        .or_else(|| person_home::folder().map(|home| home.join(directory)))
        .ok_or("agent_project_move_history_unavailable")?;
    if provider_id == "claude" {
        return preflight_claude_project_move_history(&home.join("projects"), conversation);
    }
    if find_codex_conversation(&home.join("sessions"), conversation, 0, &mut 0).is_none() {
        return Err("agent_project_move_history_unavailable");
    }
    Ok(())
}

fn preflight_claude_project_move_history(
    projects: &Path,
    conversation: &str,
) -> Result<(), &'static str> {
    let mut found = None;
    let entries = fs::read_dir(projects).map_err(|_| "agent_project_move_history_unavailable")?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
            return Err("agent_project_move_history_unavailable");
        }
        let entry = entry.map_err(|_| "agent_project_move_history_unavailable")?;
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path().join(format!("{conversation}.jsonl"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("agent_project_move_history_unavailable"),
        };
        if !metadata.is_file() {
            return Err("agent_project_move_history_unavailable");
        }
        if found.replace(path).is_some() {
            return Err("agent_project_move_history_ambiguous");
        }
    }
    let path = found.ok_or("agent_project_move_history_unavailable")?;
    if !bounded_prefix(&path, MAX_SESSION_BYTES).is_some_and(|prefix| {
        prefix
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|value| {
                value.get("sessionId").and_then(Value::as_str) == Some(conversation)
                    && matches!(
                        value.get("type").and_then(Value::as_str),
                        Some("user" | "assistant")
                    )
            })
    }) {
        return Err("agent_project_move_history_unavailable");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
