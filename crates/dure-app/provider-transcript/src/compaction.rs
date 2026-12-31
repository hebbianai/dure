//! Main conversation inputs, completed compactions and tool calls.
use crate::TranscriptFile;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::Path,
};

pub const ADVICE_OPENING: &str = "Dure: you may have too much to do. In the last 3 hours ";

/// The terminal inbox types a title and the message. A quotation elsewhere
/// in a prompt, a tool result or a sidechain isn't a delivery.
fn advice(text: &str) -> bool {
    let body = if let Some(titled) = text.strip_prefix("Dure · ") {
        let Some((title, body)) = titled.split_once("\n\n") else {
            return false;
        };
        if title.contains('\n') {
            return false;
        }
        body
    } else {
        text
    };
    body.starts_with(ADVICE_OPENING)
}

pub const WINDOW: i64 = 3 * 60 * 60 * 1000;
const LIMIT: i64 = WINDOW / 4;
const BLOCK: usize = 64 * 1024;
const MAX_BYTES: usize = crate::MAX_TRANSCRIPT_PAGE_SOURCE_BYTES as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    pub start: i64,
    pub end: i64,
}

fn timestamp(value: &Value) -> Option<i64> {
    Some(
        chrono::DateTime::parse_from_rfc3339(value.get("timestamp")?.as_str()?)
            .ok()?
            .timestamp_millis(),
    )
}

/// Decode a completed boundary. A Codex marker has no observed wait duration.
pub fn stop(provider: &str, value: &Value) -> Option<Stop> {
    if provider == "codex" && value.get("type")? == "compacted" {
        // Adjacent timestamps include work. Only the boundary is known.
        let end = timestamp(value)?;
        return Some(Stop { start: end, end });
    }
    if provider != "claude"
        || value.get("type")? != "system"
        || value.get("subtype")? != "compact_boundary"
        || value.get("isSidechain") == Some(&Value::Bool(true))
    {
        return None;
    }
    let meta = &value["compactMetadata"];
    // Assumption: without precomputed, Claude blocked for durationMs.
    // Precomputed summaries were written while the agent kept working.
    let ms = if meta.get("precomputed") == Some(&Value::Bool(true)) {
        0
    } else {
        meta["durationMs"].as_i64().unwrap_or_default().max(0)
    };
    let end = timestamp(value)?;
    Some(Stop {
        start: end.checked_sub(ms)?,
        end,
    })
}

#[derive(Debug, Default)]
pub struct Reading {
    pub count: usize,
    pub held_ms: i64,
    pub today_ms: i64,
    pub today_count: usize,
    /// First instant at which only 45 minutes remain, absent another stop.
    pub long_until: Option<i64>,
    /// The sixth most recent boundary leaves the window.
    pub often_until: Option<i64>,
    pub until: Option<i64>,
}

/// Count the union of stopped intervals, newest first. The oldest instant
/// in the most recent 45 minutes of stops determines when the line goes.
pub fn measure(stops: &[Stop], now: i64, midnight: i64) -> Reading {
    let mut reading = Reading::default();
    let mut stops: Vec<_> = stops.iter().filter(|s| s.end <= now).collect();
    stops.sort_unstable_by_key(|s| std::cmp::Reverse(s.end));
    let mut before = now;
    let mut expires = None;
    for stop in stops {
        if stop.end > now - WINDOW {
            reading.count += 1;
            if reading.count == 6 {
                reading.often_until = Some(stop.end + WINDOW);
            }
        }
        let end = stop.end.min(before);
        before = before.min(stop.start);
        if stop.end >= midnight {
            reading.today_count += 1;
            reading.today_ms += (end - midnight.max(stop.start)).max(0);
        }
        let ms = (end - (now - WINDOW).max(stop.start)).max(0);
        if reading.held_ms <= LIMIT && reading.held_ms + ms > LIMIT {
            expires = Some(end - (LIMIT - reading.held_ms) + WINDOW);
        }
        reading.held_ms += ms;
    }
    if reading.held_ms > LIMIT {
        reading.long_until = expires;
    }
    reading.until = reading.long_until.max(reading.often_until);
    reading
}

/// The offset includes any partial last line. No prompt or tool output is
/// kept after the line ends. Bound unfinished records even for large tool payloads.
#[derive(Default)]
pub struct Reader {
    identity: Option<String>,
    offset: u64,
    start: u64,
    covered_since: i64,
    first_at: Option<i64>,
    // A headless follow only needs three hours. About may subsequently
    // need earlier blocks, including the record split at the oldest edge.
    prefix: Vec<u8>,
    earlier: Vec<Stop>,
    partial: Vec<u8>,
    skipping: bool,
    pub stops: Vec<Stop>,
    /// Most recent advisory typed into this conversation.
    pub advice_at: Option<i64>,
    tools: Vec<(i64, usize)>,
    sender: Option<fn(&str) -> Option<String>>,
    inputs: BTreeMap<u64, (i64, Option<String>)>,
    codex_echo: Option<(u64, bool)>,
    // A resume can repeat just the second record of a pair.
    echoes: BTreeMap<u64, i64>,
    subagent: bool,
    asks_nothing: bool,
}

#[derive(Default)]
pub struct Read {
    pub bytes: usize,
    pub changed: bool,
}

impl Reader {
    /// Extract display names while the prompt is available, then drop it.
    pub fn with_sender(sender: fn(&str) -> Option<String>) -> Self {
        Self {
            sender: Some(sender),
            ..Self::default()
        }
    }

    pub fn inputs(&self) -> impl Iterator<Item = (i64, Option<&str>)> {
        self.inputs
            .values()
            .map(|(at, name)| (*at, name.as_deref()))
    }

    /// The first complete timestamp in a byte-limited tail. Earlier time
    /// is unknown. A read that reached the beginning has no such gap.
    pub fn limited_since(&self) -> Option<i64> {
        self.first_at
            .filter(|_| self.start != 0 && self.offset - self.start >= MAX_BYTES as u64)
    }

    pub fn commands(&self, now: i64) -> usize {
        self.tools
            .iter()
            .filter(|(at, _)| *at > now - WINDOW && *at <= now)
            .map(|(_, n)| *n)
            .sum()
    }

    pub fn read(&mut self, path: &Path, since: i64) -> io::Result<Read> {
        let mut file = TranscriptFile::open(path)?;
        let identity = file.identity()?;
        let len = file.seekable_len().ok_or(io::ErrorKind::Unsupported)?;
        let mut read = Read::default();
        if self.identity.as_ref() != Some(&identity) || len < self.offset {
            let mut fresh = Self {
                sender: self.sender,
                covered_since: since,
                start: len,
                offset: len,
                identity: Some(identity),
                ..Self::default()
            };
            read.bytes = fresh.prepend(&mut file, since, true)?;
            read.changed =
                !fresh.stops.is_empty() || !self.stops.is_empty() || fresh.inputs != self.inputs;
            *self = fresh;
        } else {
            if since < self.covered_since {
                read.bytes = self.prepend(&mut file, since, false)?;
                self.covered_since = since;
            }
            if self.earlier.iter().any(|stop| stop.end >= since) {
                self.stops.append(&mut self.earlier);
            }
            // A second clock asking for an earlier midnight changes its
            // own answer only. Only an append is news to other readers.
            let previous = (self.stops.len(), self.inputs.len());
            while self.offset < len {
                let mut block = vec![0; (len - self.offset).min(BLOCK as u64) as usize];
                file.read_block(self.offset, &mut block)?;
                self.append(&block);
                self.offset += block.len() as u64;
                read.bytes += block.len();
            }
            read.changed = previous != (self.stops.len(), self.inputs.len());
        }
        self.tools.retain(|(at, _)| *at >= since);
        // A receipt in this same block can extend the cold replay past
        // the original window. Keep its earlier facts without rereading it.
        let floor = since - 26 * 3_600_000;
        self.inputs.retain(|_, (at, _)| *at >= floor);
        self.echoes.retain(|_, at| *at >= floor);
        self.earlier.retain(|s| s.end >= floor);
        self.stops.retain(|s| {
            if s.end >= since {
                true
            } else {
                self.earlier.push(*s);
                false
            }
        });
        Ok(read)
    }

    fn prepend(
        &mut self,
        file: &mut TranscriptFile,
        since: i64,
        initial: bool,
    ) -> io::Result<usize> {
        let mut start = self.start;
        let floor = self.offset.saturating_sub(MAX_BYTES as u64);
        let mut blocks = Vec::new();
        while start > floor {
            let size = (start - floor).min(BLOCK as u64) as usize;
            start -= size as u64;
            let mut block = vec![0; size];
            file.read_block(start, &mut block)?;
            let old = block
                .split(|b| *b == b'\n')
                .skip(1)
                .find_map(|line| timestamp(&serde_json::from_slice(line).ok()?))
                .is_some_and(|time| time < since);
            blocks.push(block);
            if old {
                break;
            }
        }
        let bytes = (self.start - start) as usize;
        if bytes == 0 {
            return Ok(0);
        }
        let mut older = Self {
            sender: self.sender,
            skipping: start != 0,
            ..Self::default()
        };
        for block in blocks.iter().rev().chain(std::iter::once(&self.prefix)) {
            older.append(block);
        }
        self.prefix.clear();
        if start != 0 && start > floor {
            let first = blocks.last().expect("nonempty read");
            let cut = first
                .iter()
                .position(|b| *b == b'\n')
                .map_or(first.len(), |i| i + 1);
            self.prefix.extend_from_slice(&first[..cut]);
        }
        if initial {
            self.partial = older.partial;
            self.skipping = older.skipping;
            self.codex_echo = older.codex_echo;
            self.asks_nothing = older.asks_nothing;
        }
        self.subagent |= older.subagent;
        self.start = start;
        self.first_at = older.first_at.or(self.first_at);
        self.advice_at = self.advice_at.max(older.advice_at);
        self.stops.extend(older.stops);
        self.inputs.append(&mut older.inputs);
        self.echoes.append(&mut older.echoes);
        self.tools.extend(older.tools);
        Ok(bytes)
    }

    fn append(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.skipping |= self.partial.len() + part.len() > 16 * BLOCK;
            if !self.skipping {
                self.partial.extend_from_slice(part);
            }
            if part.ends_with(b"\n") {
                if !self.skipping
                    && let Ok(line) = std::str::from_utf8(&self.partial)
                    && (self.first_at.is_none()
                        || line.contains("compact")
                        || line.contains("tool_use")
                        || line.contains("user")
                        || line.contains("queued_command")
                        || line.contains("task_started")
                        || line.contains("task_complete")
                        || line.contains("session_meta"))
                    && let Ok(record) = serde_json::from_str::<Value>(line)
                {
                    self.first_at = self.first_at.or_else(|| timestamp(&record));
                    self.record(&record);
                }
                self.partial.clear();
                self.skipping = false;
            }
        }
    }

    fn record(&mut self, record: &Value) {
        if record["type"] == "session_meta" {
            let meta = &record["payload"];
            self.subagent = meta["thread_source"] == "subagent"
                || meta["parent_thread_id"].is_string()
                || meta.pointer("/source/subagent").is_some();
            return;
        }
        if self.subagent || record["isSidechain"] == true || record["agentId"].is_string() {
            return;
        }
        let kind = record["type"].as_str().unwrap_or_default();
        match kind {
            "system" | "compacted" => {
                let provider = if kind == "system" { "claude" } else { "codex" };
                if let Some(stop) = stop(provider, record) {
                    self.stops.push(stop);
                }
            }
            "assistant" => {
                if let Some(at) = timestamp(record)
                    && let Some(parts) = record["message"]["content"].as_array()
                {
                    let calls = parts
                        .iter()
                        .filter(|p| p["type"] == "tool_use" || p["type"] == "server_tool_use")
                        .count();
                    if calls > 0 {
                        self.tools.push((at, calls));
                    }
                }
            }
            "user" | "attachment" => {
                self.asks_nothing |= crate::claude_command_caveat(record);
                if let Some((crate::ConversationTurnRole::User, text)) = crate::claude_turn(record)
                {
                    if std::mem::take(&mut self.asks_nothing) && text.starts_with('/') {
                        return;
                    }
                    self.input(record, &text, None);
                }
            }
            "event_msg" | "response_item" => {
                if matches!(
                    record["payload"]["type"].as_str(),
                    Some("task_started" | "task_complete")
                ) {
                    self.codex_echo = None;
                }
                if let Some(text) = crate::codex_user_text(record)
                    && !crate::provider_context_injection(&text)
                {
                    self.input(record, &text, Some(kind == "event_msg"));
                }
            }
            _ => {}
        }
    }

    fn input(&mut self, record: &Value, text: &str, event: Option<bool>) {
        let Some(at) = timestamp(record) else { return };
        if advice(text) {
            self.advice_at = self.advice_at.max(Some(at));
            return;
        }
        let mut hash = DefaultHasher::new();
        text.hash(&mut hash);
        let content = hash.finish();
        // Prefer the provider's message ID. Older records only identify
        // a prompt by its original timestamp and contents.
        let mut key = DefaultHasher::new();
        if let Some(id) = record["uuid"]
            .as_str()
            .or_else(|| record["payload"]["id"].as_str())
            .or_else(|| record["payload"]["message_id"].as_str())
        {
            id.hash(&mut key);
        } else {
            (record["timestamp"].as_str(), content).hash(&mut key);
        }
        let key = key.finish();
        // Codex can write both a user message event and a response item
        // for one submission, in either order and at different instants.
        if let Some(event) = event {
            if self.echoes.contains_key(&key) {
                return;
            }
            if self.codex_echo == Some((content, !event)) {
                self.codex_echo = None;
                self.echoes.insert(key, at);
                return;
            }
            self.codex_echo = Some((content, event));
        }
        self.inputs
            .entry(key)
            .or_insert_with(|| (at, self.sender.and_then(|sender| sender(text))));
    }
}

#[cfg(test)]
#[path = "compaction_tests.rs"]
mod tests;
