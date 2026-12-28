//! The newest completed turn and the inputs it received, using the
//! provider's final markers. Hidden provider input still separates turns;
//! the visible transcript's last user entry is not a turn boundary.
use std::{
    collections::VecDeque,
    io::{self, Read as _},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde_json::Value;

mod replies;
pub use replies::{ReplyHistory, read_since};

use crate::{
    ConversationTurnRole, InboxWake, Limits, MAX_TRANSCRIPT_OUTPUT_BYTES,
    MAX_TRANSCRIPT_SOURCE_BYTES, TranscriptRecord, TranscriptRoots, TurnParser, conversation_path,
    follows_branch, provider_parsers, read_window, transcript_file::TranscriptFile,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputOrigin {
    InboxWake(InboxWake),
    /// The input carries Dure's send header; it is no proof of an author.
    AgentMessage,
    /// The input is the text Dure types for a Work message, and this is the
    /// number it names ([`TypedMessage`]). Anyone can copy the text: only
    /// Work's own record of the delivery proves that the agent was given it.
    WorkMessage(u64),
    /// Claude's note that the person stopped the agent. It ends no turn there,
    /// so what the turn took before it may be what its answer leaves out.
    Interrupted,
    Provider,
    /// No marker says who supplied this text.
    Unattributed,
}

/// Reads the number of the Work message an input is, when the input is word
/// for word what Dure types for one. The caller supplies it, because this
/// crate doesn't know the words (`dure_app::typed_work_message` does).
pub type TypedMessage = fn(&str) -> Option<u64>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalTurn {
    /// The provider's turn ID, or the native prompt record's own UUID.
    pub key: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub inputs: Vec<InputOrigin>,
    pub inputs_complete: bool,
    /// Exact first prompt, only when this read proves the conversation's first turn.
    pub initial_prompt: Option<String>,
    pub response: Option<String>,
}

/// The completed turn in the same bounded, branch-aware read used for the
/// transcript. The answer stays tied to that completed turn even when the
/// provider has already started another one.
pub fn read(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
) -> Result<Option<FinalTurn>, String> {
    read_for_reply(roots, provider, conversation, None, None)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeReplyError {
    Interleaved,
    Interrupted,
    Unconfirmed,
}

/// Only the appended records of one explicitly requested Claude turn.
/// The caller recorded the byte position while the terminal was idle.
/// Earlier input (even a turn with no final marker) cannot join this one.
pub fn claude_reply_after(
    path: &Path,
    mut offset: u64,
    prompt: &str,
) -> Result<FinalTurn, ClaudeReplyError> {
    use ClaudeReplyError::*;
    use std::io::{Seek, SeekFrom};
    const LIMIT: u64 = 512 * 1024;
    let mut file = std::fs::File::open(path).map_err(|_| Unconfirmed)?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| Unconfirmed)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Unconfirmed)?;
    if bytes.len() as u64 > LIMIT || !bytes.ends_with(b"\n") {
        return Err(Unconfirmed);
    }
    let mut collector = Collector::new(true, None);
    // Only call another input an interruption of this request once
    // the transcript proves the request itself was present.
    for record in bytes.split_inclusive(|b| *b == b'\n') {
        collector
            .read_records(record, &mut offset, "claude", crate::claude_turn, None)
            .map_err(|_| Unconfirmed)?;
        if collector.inputs.last() == Some(&InputOrigin::Interrupted) {
            return Err(Interrupted);
        }
        if collector
            .initial_prompt
            .as_deref()
            .is_some_and(|s| s != prompt)
        {
            return Err(Unconfirmed);
        }
        if collector.inputs.len() > 1
            || (!collector.first_turn && collector.last_finished.is_some())
        {
            return Err(Interleaved);
        }
    }
    collector
        .finish()
        .filter(|turn| {
            turn.inputs_complete
                && turn.inputs.len() == 1
                && turn.initial_prompt.as_deref() == Some(prompt)
        })
        .ok_or(Unconfirmed)
}

/// Prefer the first prompt's answer when the caller still needs it and
/// identified its record in the decoded prefix. Otherwise return the latest
/// completion with its own inputs, in the same bounded read.
///
/// Whoever waits for an answer asks every few seconds, so this process keeps
/// where it last read a transcript to and goes on from there.
pub fn read_for_reply(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
    initial_prompt_at: Option<u64>,
    typed: Option<TypedMessage>,
) -> Result<Option<FinalTurn>, String> {
    let (parse, _) = provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation)?;
    if follows_branch(provider) {
        // Only the whole file tells which records are the conversation's.
        return read_window(
            &path,
            provider,
            conversation,
            parse,
            None,
            Limits {
                initial_prompt_at,
                typed,
                ..Limits::DEFAULT
            },
            None,
            0,
        )
        .map(|window| window.final_turn);
    }
    FOLLOWED.read(&path, provider, parse, initial_prompt_at, typed)
}

static FOLLOWED: Followed = Followed(Mutex::new(VecDeque::new()));

/// Room for 200 discovered conversations plus busy and pending agents.
/// Bound their combined heap as well, including inputs and finished turns.
const MAX_FOLLOWED: usize = 512;
const MAX_FOLLOWED_BYTES: usize = 64 * 1024 * 1024;
/// A transcript with a longer last answer is read again rather than kept.
const MAX_FOLLOWED_RESPONSE_BYTES: usize = 1024 * 1024;
/// How much of what was read last must still be there to go on after it.
const SEAM_BYTES: usize = 256;

#[cfg(test)]
thread_local! {
    static BYTES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The transcripts read here, the one asked about last first.
struct Followed(Mutex<VecDeque<Follow>>);

impl Followed {
    fn read(
        &self,
        path: &Path,
        provider: &str,
        parse: TurnParser,
        initial_prompt_at: Option<u64>,
        typed: Option<TypedMessage>,
    ) -> Result<Option<FinalTurn>, String> {
        Ok(self
            .history(path, provider, parse, initial_prompt_at, typed, None)?
            .turns
            .pop())
    }

    fn history(
        &self,
        path: &Path,
        provider: &str,
        parse: TurnParser,
        initial_prompt_at: Option<u64>,
        typed: Option<TypedMessage>,
        before: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<ReplyHistory, String> {
        let lock = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let same = |it: &Follow| {
            it.path == path
                && it.initial_prompt_at == initial_prompt_at
                && it.collector.typed.is_some() == typed.is_some()
                && it.finished.is_some() == before.is_some()
        };
        // Out of the list while it is read: a second reader of the same
        // transcript starts one of its own rather than wait.
        let earlier = {
            let mut followed = lock();
            followed
                .iter()
                .position(same)
                .and_then(|index| followed.remove(index))
        };
        let (mut follow, history) = Follow::read(
            earlier,
            path,
            provider,
            parse,
            initial_prompt_at,
            typed,
            before,
        )?;
        follow.bytes = follow.heap_bytes();
        let mut followed = lock();
        followed.retain(|it| !same(it));
        if follow.bytes <= MAX_FOLLOWED_BYTES
            && (follow.finished.is_some()
                || follow.collector.holds_at_most(MAX_FOLLOWED_RESPONSE_BYTES))
        {
            followed.push_front(follow);
            followed.truncate(MAX_FOLLOWED);
            let mut budget = MAX_FOLLOWED_BYTES;
            followed.retain(|it| {
                if it.bytes > budget {
                    return false;
                }
                budget -= it.bytes;
                true
            });
        }
        Ok(history)
    }
}

/// How far one transcript was read, and what its records said up to there.
struct Follow {
    path: PathBuf,
    initial_prompt_at: Option<u64>,
    collector: Collector,
    finished: Option<replies::Finished>,
    bytes: usize,
    /// Immutable Codex archives cannot seek to a seam. Check the file
    /// identity, length and modification time before reusing their end.
    archive: Option<(String, u64, std::time::SystemTime)>,
    /// Just past the last record read that has its line break.
    through: u64,
    /// The bytes before `through`.
    seam: Vec<u8>,
}

impl Follow {
    fn heap_bytes(&self) -> usize {
        let collector = &self.collector;
        self.path.capacity()
            + self.seam.capacity()
            + self.archive.as_ref().map_or(0, |(id, ..)| id.capacity())
            + string_bytes(&collector.initial_prompt)
            + string_bytes(&collector.turn_key)
            + string_bytes(&collector.started_at)
            + input_bytes(&collector.inputs)
            + collector
                .completed
                .iter()
                .chain(&collector.last_finished)
                .map(FinalTurn::heap_bytes)
                .sum::<usize>()
            + self
                .finished
                .as_ref()
                .map_or(0, replies::Finished::heap_bytes)
    }

    /// The transcript's last finished turn, read on from `earlier` when the
    /// provider only added to the file since, or from the file's bounded end.
    fn read(
        earlier: Option<Self>,
        path: &Path,
        provider: &str,
        parse: TurnParser,
        initial_prompt_at: Option<u64>,
        typed: Option<TypedMessage>,
        before: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<(Self, ReplyHistory), String> {
        let read_error = |error| format!("read provider transcript: {error}");
        let mut file = TranscriptFile::open(path).map_err(read_error)?;
        if !file.metadata().is_file() {
            return Err("provider transcript is not a regular file".to_string());
        }
        let compressed = file.seekable_len().is_none();
        let archive = compressed
            .then(|| {
                Some((
                    crate::file_identity(path).ok()?,
                    file.metadata().len(),
                    file.metadata().modified().ok()?,
                ))
            })
            .flatten();
        let continued = match earlier.filter(|it| {
            it.finished
                .as_ref()
                .zip(before)
                .is_none_or(|(history, before)| history.covers(before))
        }) {
            Some(follow) if !compressed => follow.added(&mut file).map_err(read_error)?,
            Some(follow) if archive.is_some() && follow.archive == archive => {
                Some((follow, Vec::new()))
            }
            _ => None,
        };
        let (mut follow, bytes) = match continued {
            Some(continued) => continued,
            None => {
                let (start, bytes, finished) = if let Some(before) = before {
                    let window = replies::window(&mut file, provider, before)?;
                    (
                        window.offset,
                        window.records,
                        Some(replies::Finished::new(window.limited, window.preceding)),
                    )
                } else {
                    let (start, bytes) = file
                        .tail(None, 0, MAX_TRANSCRIPT_SOURCE_BYTES, u64::MAX)
                        .map_err(read_error)?
                        .ok_or("provider transcript has no end")?
                        .whole_records();
                    (start, bytes, None)
                };
                let follow = Self {
                    path: path.to_owned(),
                    initial_prompt_at,
                    collector: Collector::new(start == 0, initial_prompt_at).reading(typed),
                    finished,
                    bytes: 0,
                    archive,
                    through: start,
                    seam: Vec::new(),
                };
                (follow, bytes)
            }
        };
        let whole = if compressed {
            bytes.len()
        } else {
            bytes
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |index| index + 1)
        };
        let (records, unterminated) = bytes.split_at(whole);
        let mut offset = follow.through;
        follow.collector.read_records(
            records,
            &mut offset,
            provider,
            parse,
            follow.finished.as_mut(),
        )?;
        if let Some((finished, before)) = follow.finished.as_mut().zip(before) {
            finished.advance(before);
        }
        // The next read begins with a record still being written, so what it
        // says already is told here and not kept.
        let mut finished = follow.finished.clone();
        let last = if unterminated.is_empty() {
            follow.collector.last_finished.clone()
        } else {
            let mut collector = follow.collector.clone();
            collector.read_records(
                unterminated,
                &mut offset,
                provider,
                parse,
                finished.as_mut(),
            )?;
            collector.last_finished
        };
        follow.through += whole as u64;
        follow
            .seam
            .extend_from_slice(&records[whole.saturating_sub(SEAM_BYTES)..]);
        let extra = follow.seam.len().saturating_sub(SEAM_BYTES);
        follow.seam.drain(..extra);
        let history = finished.map_or_else(|| ReplyHistory::latest(last), ReplyHistory::from);
        Ok((follow, history))
    }

    /// This follow with the bytes added after it, or `None` when the file is
    /// another than the one read, or more was added than one read takes.
    fn added(self, file: &mut TranscriptFile) -> io::Result<Option<(Self, Vec<u8>)>> {
        if self.through > 0 && self.seam.is_empty() {
            // No whole record was read: nothing tells the file is the same.
            return Ok(None);
        }
        let from = self.through - self.seam.len() as u64;
        let limit = self.seam.len() as u64 + MAX_TRANSCRIPT_SOURCE_BYTES;
        let mut bytes = Vec::new();
        file.records_from(from)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        #[cfg(test)]
        BYTES_READ.set(BYTES_READ.get() + bytes.len());
        if bytes.len() as u64 > limit || !bytes.starts_with(&self.seam) {
            return Ok(None);
        }
        bytes.drain(..self.seam.len());
        Ok(Some((self, bytes)))
    }
}

fn string_bytes(text: &Option<String>) -> usize {
    text.as_ref().map_or(0, String::capacity)
}

fn input_bytes(inputs: &Vec<InputOrigin>) -> usize {
    inputs.capacity() * size_of::<InputOrigin>()
        + inputs
            .iter()
            .map(|input| match input {
                InputOrigin::InboxWake(wake) => wake.reference.capacity(),
                _ => 0,
            })
            .sum::<usize>()
}

impl FinalTurn {
    fn heap_bytes(&self) -> usize {
        self.key.capacity()
            + string_bytes(&self.started_at)
            + string_bytes(&self.finished_at)
            + string_bytes(&self.initial_prompt)
            + string_bytes(&self.response)
            + input_bytes(&self.inputs)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Collector {
    initial_prompt_at: Option<u64>,
    typed: Option<TypedMessage>,
    turn_key: Option<String>,
    inputs: Vec<InputOrigin>,
    started_at: Option<String>,
    completed: Option<FinalTurn>,
    last_finished: Option<FinalTurn>,
    inputs_complete: bool,
    after_completion: bool,
    first_turn: bool,
    initial_prompt: Option<String>,
    saw_input: bool,
    saw_prompt: bool,
}

impl Collector {
    pub(crate) fn has_initial_answer(&self) -> bool {
        !self.first_turn
            && self.last_finished.as_ref().is_some_and(|turn| {
                turn.initial_prompt.is_some()
                    && turn.inputs_complete
                    && turn.started_at.is_some()
                    && turn.response.is_some()
            })
    }

    pub(crate) fn new(from_start: bool, initial_prompt_at: Option<u64>) -> Self {
        Self {
            initial_prompt_at,
            inputs_complete: from_start,
            first_turn: from_start,
            ..Self::default()
        }
    }

    /// Knows the text Dure types for a Work message with `typed`.
    pub(crate) fn reading(self, typed: Option<TypedMessage>) -> Self {
        Self { typed, ..self }
    }

    /// Where `text` came from. Only the number a typed message names is
    /// kept of it.
    fn origin(&self, text: &str) -> InputOrigin {
        match (input_origin(text), self.typed) {
            (InputOrigin::Unattributed, Some(typed)) => {
                typed(text).map_or(InputOrigin::Unattributed, InputOrigin::WorkMessage)
            }
            (origin, _) => origin,
        }
    }

    pub(crate) fn unread_record(&mut self) {
        self.inputs_complete = false;
        self.after_completion = false;
        self.completed = None;
        self.turn_key = None;
        self.inputs.clear();
        self.started_at = None;
        self.first_turn = false;
        self.initial_prompt = None;
    }

    pub(crate) fn record(&mut self, provider: &str, value: &Value, offset: u64, parse: TurnParser) {
        // Claude records its own summary as a user message. It neither
        // starts a turn nor adds another person's input to one in progress.
        if provider == "claude"
            && value
                .get(crate::CLAUDE_SUMMARY_FLAG)
                .and_then(Value::as_bool)
                == Some(true)
        {
            return;
        }
        let parsed = parse(value);
        let payload = value.get("payload").unwrap_or(value);
        let started = payload.get("type").and_then(Value::as_str) == Some("task_started");
        // Preserve Codex's task ID and start time before the prompt, but
        // don't take a local command's UUID for the turn's identity.
        if !started && self.initial_prompt_at.is_some_and(|at| offset < at) {
            return;
        }
        let input = match parsed.as_ref() {
            Some((ConversationTurnRole::User, text)) => Some(self.origin(text)),
            _ if provider == "claude"
                && value.get("type").and_then(Value::as_str) == Some("user")
                && value
                    .pointer("/message/content")
                    .and_then(crate::text_content)
                    .is_some_and(|text| crate::claude_interrupt_marker(&text)) =>
            {
                Some(InputOrigin::Interrupted)
            }
            // Even input the visible transcript leaves out separates turns.
            _ if (value.get("type").and_then(Value::as_str) == Some("user")
                && value
                    .pointer("/message/content")
                    .and_then(crate::text_content)
                    .is_some())
                || value.pointer("/attachment/type").and_then(Value::as_str)
                    == Some("queued_command")
                || crate::codex_user_text(value).is_some()
                || (provider == "antigravity"
                    && crate::antigravity::antigravity_hidden_input(value)) =>
            {
                Some(InputOrigin::Provider)
            }
            _ => None,
        };
        // A Claude command or retry can add user records within one turn.
        if started || (input.is_some() && self.after_completion) {
            if self.turn_key.is_some() || self.after_completion || self.saw_input {
                self.first_turn = false;
                self.initial_prompt = None;
            }
            self.inputs.clear();
            self.started_at = timestamp(value);
            self.turn_key = None;
            self.completed = None;
            self.inputs_complete = true;
            self.after_completion = false;
        }
        if self.turn_key.is_none() {
            self.turn_key = payload
                .get("turn_id")
                .or_else(|| value.get("prompt_id"))
                .or_else(|| {
                    (input.is_some() && value.get("type").and_then(Value::as_str) == Some("user"))
                        .then(|| value.get("uuid"))
                        .flatten()
                })
                .or_else(|| {
                    (provider == "pi" && input.is_some())
                        .then(|| value.get("id"))
                        .flatten()
                })
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    (provider == "antigravity" && input.is_some())
                        .then(|| value.get("step_index").and_then(Value::as_u64))
                        .flatten()
                        .map(|index| format!("step-{index}"))
                });
        }
        if let Some(input) = input {
            // Hidden provider input separates turns but cannot consume
            // the first prompt. Even an oversized visible prompt does.
            if self.first_turn
                && !self.saw_prompt
                && let Some((ConversationTurnRole::User, text)) = parsed.as_ref()
            {
                self.saw_prompt = true;
                if self.initial_prompt_at.is_none_or(|at| at == offset) && text.len() <= 16 * 1024 {
                    self.initial_prompt = Some(text.clone());
                }
            }
            self.saw_input = true;
            if self.started_at.is_none() {
                self.started_at = timestamp(value);
            }
            // Bound metadata as well as the transcript itself. Missing
            // context stays unattributed rather than granting provenance.
            if self.inputs.len() < 255 {
                self.inputs.push(input);
            } else if self.inputs.len() == 255 {
                self.inputs.push(InputOrigin::Provider);
                self.inputs_complete = false;
            }
        }
        if ended(provider, value) {
            self.after_completion = true;
            // A provider can record both a final message and its turn's
            // completion. They describe one turn with the same inputs.
            let Some(key) = self.turn_key.clone() else {
                self.last_finished = None;
                return;
            };
            self.completed = Some(FinalTurn {
                key,
                started_at: self.started_at.clone(),
                finished_at: timestamp(value),
                inputs: self.inputs.clone(),
                inputs_complete: self.inputs_complete,
                initial_prompt: self.initial_prompt.clone(),
                response: provider_final_response(provider, value)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| {
                        self.completed
                            .as_ref()
                            .and_then(|turn| turn.response.clone())
                    }),
            });
            self.last_finished = self.completed.clone();
        }
    }

    pub(crate) fn finish(self) -> Option<FinalTurn> {
        self.last_finished
    }

    fn holds_at_most(&self, bytes: usize) -> bool {
        [&self.last_finished, &self.completed]
            .into_iter()
            .flatten()
            .filter_map(|turn| turn.response.as_ref())
            .all(|response| response.len() <= bytes)
    }

    /// Takes in `records`, whose first starts at `offset`.
    fn read_records(
        &mut self,
        records: &[u8],
        offset: &mut u64,
        provider: &str,
        parse: TurnParser,
        mut finished: Option<&mut replies::Finished>,
    ) -> Result<(), String> {
        for raw in records.split_inclusive(|byte| *byte == b'\n') {
            if finished.is_none() && self.initial_prompt_at.is_some() && self.has_initial_answer() {
                break;
            }
            let at = *offset;
            *offset += raw.len() as u64;
            match TranscriptRecord::decode(raw) {
                TranscriptRecord::Blank => {}
                TranscriptRecord::Unreadable => self.unread_record(),
                TranscriptRecord::Read { value, lossless } => {
                    if !lossless {
                        self.unread_record();
                        if finished.is_some() {
                            continue;
                        }
                    }
                    if finished.is_none()
                        && provider_final_response(provider, &value)
                            .is_some_and(|text| text.len() > MAX_TRANSCRIPT_OUTPUT_BYTES)
                    {
                        return Err("provider final response exceeds the output limit".to_string());
                    }
                    self.record(provider, &value, at, parse);
                    if let Some(history) = finished.as_mut()
                        && let Some(turn) = self.last_finished.take()
                    {
                        history.push(turn);
                    }
                }
            }
        }
        Ok(())
    }
}

#[must_use]
pub fn input_origin(text: &str) -> InputOrigin {
    if let Some(wake) = InboxWake::read(text) {
        InputOrigin::InboxWake(wake)
    } else if text.starts_with("[dure send · ") {
        InputOrigin::AgentMessage
    } else {
        InputOrigin::Unattributed
    }
}

fn timestamp(value: &Value) -> Option<String> {
    value
        .get("timestamp")
        .or_else(|| value.get("created_at"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Whether a Claude record is the answer that ended its turn.
#[must_use]
pub fn claude_turn_ended(value: &Value) -> bool {
    value
        .pointer("/message/stop_reason")
        .and_then(Value::as_str)
        == Some("end_turn")
}

fn ended(provider: &str, value: &Value) -> bool {
    match provider {
        "claude" => claude_turn_ended(value),
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            payload.get("type").and_then(Value::as_str) == Some("task_complete")
                || payload.get("phase").and_then(Value::as_str) == Some("final_answer")
        }
        "pi" => crate::pi::pi_final_reply(value),
        "antigravity" => crate::antigravity::antigravity_final_reply(value),
        _ => false,
    }
}

/// Preserve explicit final markers; a tool preamble is not a final response.
pub fn provider_final_response(provider: &str, value: &Value) -> Option<String> {
    match provider {
        "claude" if claude_turn_ended(value) => crate::claude_turn(value)
            .filter(|(role, _)| *role == ConversationTurnRole::Agent)
            .map(|(_, text)| text),
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            if payload.get("type").and_then(Value::as_str) == Some("task_complete") {
                return payload
                    .get("last_agent_message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            (payload.get("phase").and_then(Value::as_str) == Some("final_answer"))
                .then(|| crate::codex_turn(value))
                .flatten()
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        "pi" if crate::pi::pi_final_reply(value) => crate::pi_turn(value)
            .filter(|(role, _)| *role == ConversationTurnRole::Agent)
            .map(|(_, text)| text),
        "antigravity" if crate::antigravity::antigravity_final_reply(value) => {
            crate::antigravity_turn(value)
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn collect(records: Vec<Value>) -> Option<FinalTurn> {
        let mut collector = Collector::new(true, None);
        for (index, value) in records.iter().enumerate() {
            collector.record("claude", value, index as u64, crate::claude_turn);
        }
        collector.finish()
    }

    fn input(text: &str) -> Value {
        json!({"type":"user", "uuid":format!("prompt-{text}"), "timestamp":"2026-12-21T01:00:00Z", "message":{"content":text}})
    }

    fn done(id: &str, text: &str) -> Value {
        json!({"type":"assistant", "uuid":id, "timestamp":"2026-12-21T01:00:05Z", "message":{"content":text,"stop_reason":"end_turn"}})
    }

    #[test]
    fn a_handover_reads_only_the_exact_new_prompt_and_completion() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("record");
        let old = format!("{}\n", input("old"));
        let read = |records: Vec<Value>| {
            fs::write(
                &file,
                format!(
                    "{old}{}",
                    records
                        .iter()
                        .map(|row| format!("{row}\n"))
                        .collect::<String>()
                ),
            )
            .unwrap();
            claude_reply_after(&file, old.len() as u64, "handover")
        };
        assert_eq!(
            read(vec![input("handover"), done("answer", "Yes")])
                .unwrap()
                .response
                .as_deref(),
            Some("Yes")
        );
        assert_eq!(
            read(vec![
                input("handover"),
                json!({"type":"system","subtype":"compact_boundary","compactMetadata":{"trigger":"auto"}}),
                json!({"type":"user","isCompactSummary":true,"message":{"role":"user","content":"Earlier work"}}),
                done("answer","Continue here"),
            ]).unwrap().response.as_deref(),
            Some("Continue here")
        );
        assert_eq!(
            read(vec![input("other"), done("answer", "Wrong")]),
            Err(ClaudeReplyError::Unconfirmed)
        );
        assert_eq!(
            read(vec![
                input("handover"),
                input("later"),
                done("answer", "Wrong")
            ]),
            Err(ClaudeReplyError::Interleaved)
        );
        assert_eq!(
            read(vec![
                input("handover"),
                done("one", "Yes"),
                input("other"),
                done("two", "Wrong")
            ]),
            Err(ClaudeReplyError::Interleaved)
        );
        assert!(read(vec![input("handover")]).is_err());
    }

    fn claude_reply(between: &str, next: &str, answer: &str) -> FinalTurn {
        let root = tempfile::tempdir().unwrap();
        let roots = TranscriptRoots::in_state_directory(root.path());
        let project = roots.claude_projects.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let history = format!(
            "{}\n{between}\n{}\n{}\n",
            input("First"),
            input(next),
            done("two", answer)
        );
        std::fs::write(project.join("test.jsonl"), history).unwrap();
        let held = read_for_reply(&roots, "claude", "test", Some(0), None)
            .unwrap()
            .unwrap();
        assert_eq!(held, read(&roots, "claude", "test").unwrap().unwrap());
        held
    }

    #[test]
    fn a_retry_before_claudes_first_end_has_the_same_inputs_for_both_reads() {
        let error = json!({"type":"assistant", "isApiErrorMessage":true,
                "message":{"content":"API error", "stop_reason":null}})
        .to_string();
        // Neither a blank line nor an API error marks a turn boundary.
        for (between, next) in [("", "Second"), (error.as_str(), "continue")] {
            let turn = claude_reply(between, next, "First answer");
            assert_eq!(turn.key, "prompt-First");
            assert_eq!(turn.initial_prompt.as_deref(), Some("First"));
            assert_eq!(turn.response.as_deref(), Some("First answer"));
        }
    }

    #[test]
    fn a_missing_or_empty_first_answer_leaves_the_next_turn_its_own_inputs() {
        // An unreadable record breaks the chain of inputs.
        for end in ["{".to_string(), done("one", "").to_string()] {
            let turn = claude_reply(&end, "Second", "Second answer");
            assert_eq!(turn.key, "prompt-Second");
            assert_eq!(turn.initial_prompt, None);
            assert_eq!(turn.response.as_deref(), Some("Second answer"));
        }
    }

    #[test]
    fn codex_context_does_not_consume_the_first_visible_prompt() {
        let mut turns = Collector::new(true, None);
        for (i, value) in [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"one"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"# AGENTS.md instructions for /project"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"<environment_context>here</environment_context>"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"First"}]}}),
            json!({"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Done"}}),
        ].iter().enumerate() {
            turns.record("codex", value, i as u64, crate::codex_turn);
        }
        let first = turns.last_finished.as_ref().unwrap();
        assert_eq!(first.initial_prompt.as_deref(), Some("First"));
        assert_eq!(first.inputs.len(), 3);
        for value in [
            json!({"payload":{"type":"task_started","turn_id":"two"}}),
            json!({"payload":{"type":"user_message","message":"Second"}}),
            json!({"payload":{"type":"task_complete","last_agent_message":"Later"}}),
        ] {
            turns.record("codex", &value, 5, crate::codex_turn);
        }
        assert_eq!(turns.finish().unwrap().initial_prompt, None);
    }

    #[test]
    fn only_the_first_turn_carries_the_initial_prompt() {
        let first = collect(vec![input("A first note"), done("first", "The answer")]).unwrap();
        assert_eq!(first.initial_prompt.as_deref(), Some("A first note"));
        let repeated = collect(vec![
            input("A first note"),
            done("first", "The answer"),
            input("A first note"),
            done("later", "Another answer"),
        ])
        .unwrap();
        assert_eq!(repeated.initial_prompt, None);
    }

    #[test]
    fn a_partial_window_needs_a_turn_boundary_before_its_inputs_are_complete() {
        let mut collector = Collector::new(false, None);
        collector.record(
            "claude",
            &input("steered into an earlier turn"),
            90,
            crate::claude_turn,
        );
        collector.record(
            "claude",
            &done("partial", "Partial context"),
            100,
            crate::claude_turn,
        );
        assert!(!collector.last_finished.as_ref().unwrap().inputs_complete);
        collector.record("claude", &input("a new turn"), 110, crate::claude_turn);
        collector.record(
            "claude",
            &done("complete", "Complete context"),
            120,
            crate::claude_turn,
        );
        assert!(collector.finish().unwrap().inputs_complete);
    }

    #[test]
    fn a_background_turn_never_inherits_the_previous_persons_input() {
        let wake = InboxWake::for_message("abcdef012345");
        let mut background = input("A scheduled task woke up");
        background["isMeta"] = json!(true);
        let turn = collect(vec![
            input(&wake),
            done("person-answer", "The answer"),
            background,
            done("background", "Task done"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-A scheduled task woke up");
        assert_eq!(turn.inputs, [InputOrigin::Provider]);
    }

    #[test]
    fn a_steered_wake_belongs_to_the_turn_that_read_it() {
        let wake = InboxWake::for_message("abcdef012345");
        let steer = json!({"type":"attachment", "attachment": {
            "type":"queued_command", "commandMode":"prompt", "origin":{"kind":"human"}, "prompt":wake,
        }});
        let turn = collect(vec![
            input("Keep working"),
            steer,
            done("steered", "Here is the answer"),
        ])
        .unwrap();
        assert_eq!(turn.inputs.len(), 2);
        assert!(
            matches!(&turn.inputs[1], InputOrigin::InboxWake(wake) if wake.reference == "abcdef012345")
        );
    }

    #[test]
    fn a_turn_without_words_never_reuses_the_previous_answer() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
            done("two", ""),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-Next");
        assert_eq!(turn.response, None);
    }

    #[test]
    fn a_finished_turn_keeps_its_own_inputs_after_the_next_turn_starts() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-First");
        assert_eq!(turn.response.as_deref(), Some("Old answer"));
    }

    /// The last turn as one read of the whole file tells it.
    fn whole_read(path: &Path, at: Option<u64>) -> Option<FinalTurn> {
        read_window(
            path,
            "claude",
            "test",
            crate::claude_turn,
            None,
            Limits {
                initial_prompt_at: at,
                ..Limits::DEFAULT
            },
            None,
            0,
        )
        .unwrap()
        .final_turn
    }

    fn followed() -> Followed {
        Followed(Mutex::new(VecDeque::new()))
    }

    fn look(followed: &Followed, path: &Path, at: Option<u64>) -> Option<FinalTurn> {
        followed
            .read(path, "claude", crate::claude_turn, at, None)
            .unwrap()
    }

    #[test]
    fn a_transcript_read_as_it_grows_says_what_a_whole_read_does() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.jsonl");
        let text: String = [
            input("One").to_string(),
            "{\"type\":\"assistant\"}".into(),
            done("one", "First answer").to_string(),
            String::new(),
            input("Two").to_string(),
            input("Steered").to_string(),
            "not a record".into(),
            done("two", "Second answer").to_string(),
            input("Three").to_string(),
            done("three", "Third answer, é").to_string(),
            input("Four").to_string(),
        ]
        .map(|line| line + "\n")
        .concat();
        for step in [1, 7, 150, 400, text.len()] {
            let followed = followed();
            let mut end = 0;
            while end < text.len() {
                // Any cut, also inside a record or a character.
                end = (end + step).min(text.len());
                fs::write(&path, &text.as_bytes()[..end]).unwrap();
                for at in [None, Some(0)] {
                    let whole = whole_read(&path, at);
                    assert_eq!(look(&followed, &path, at), whole, "{step} {end} {at:?}");
                    // Nothing was written since.
                    assert_eq!(look(&followed, &path, at), whole, "{step} {end} {at:?}");
                }
            }
            let last = look(&followed, &path, None).unwrap();
            assert_eq!(last.response.as_deref(), Some("Third answer, é"));
        }
    }

    #[test]
    fn only_what_was_added_is_read_and_a_rewritten_file_from_its_end() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.jsonl");
        let followed = followed();
        let turns = |name: &str| {
            format!(
                "{}\n{}\n",
                input(name),
                done(name, &format!("Answer to {name}"))
            )
        };
        let answer = |turn: Option<FinalTurn>| turn.unwrap().response.unwrap();
        let first = turns(&"a".repeat(300));
        fs::write(&path, &first).unwrap();
        look(&followed, &path, None);
        // The start is gone, and what was read last is still there: a read
        // that began again would miss the prompt.
        let mut later = first.clone().into_bytes();
        later[..200].fill(b'x');
        fs::write(&path, &later).unwrap();
        let kept = look(&followed, &path, None).unwrap();
        assert_eq!(kept.inputs.len(), 1);
        assert_ne!(whole_read(&path, None), Some(kept));
        // Another conversation in its place, longer or shorter.
        for name in ["b".repeat(900), "c".into()] {
            fs::write(&path, turns(&name)).unwrap();
            assert_eq!(
                answer(look(&followed, &path, None)),
                format!("Answer to {name}")
            );
        }
        fs::remove_file(&path).unwrap();
        assert!(
            followed
                .read(&path, "claude", crate::claude_turn, None, None)
                .is_err()
        );
    }

    #[test]
    fn a_file_replaced_before_a_whole_record_was_read_is_read_from_its_end() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.jsonl");
        let followed = followed();
        // The end that is read holds no line break.
        let long = fs::File::create(&path).unwrap();
        long.set_len(MAX_TRANSCRIPT_SOURCE_BYTES + 10).unwrap();
        assert_eq!(look(&followed, &path, None), None);
        fs::write(
            &path,
            format!("{}\n{}\n", input("One"), done("one", "Answer")),
        )
        .unwrap();
        let turn = look(&followed, &path, None).unwrap();
        assert_eq!(turn.response.as_deref(), Some("Answer"));
    }

    #[test]
    fn only_so_many_transcripts_and_no_long_answer_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let long = root.path().join("long");
        let answer = "x".repeat(MAX_FOLLOWED_RESPONSE_BYTES + 1);
        fs::write(
            &long,
            format!("{}\n{}\n", input("One"), done("one", &answer)),
        )
        .unwrap();
        let followed = followed();
        assert!(look(&followed, &long, None).is_some());
        assert!(followed.0.lock().unwrap().is_empty());
        for index in 0..=MAX_FOLLOWED {
            let path = root.path().join(index.to_string());
            fs::write(&path, "").unwrap();
            assert_eq!(look(&followed, &path, None), None);
        }
        assert_eq!(followed.0.lock().unwrap().len(), MAX_FOLLOWED);
    }
}
