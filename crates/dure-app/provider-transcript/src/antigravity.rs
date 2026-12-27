//! Antigravity CLI's own conversation logs: one JSON step per line in
//! `<brain>/<conversation-id>/.system_generated/logs/transcript_full.jsonl`.
//!
//! `USER_INPUT` steps wrap the person's text in `<USER_REQUEST>...</USER_REQUEST>`
//! ahead of metadata blocks such as `<ADDITIONAL_METADATA>`. A `PLANNER_RESPONSE`
//! step with no `tool_calls` and a finished status carries the turn's final reply;
//! steps with `tool_calls` carry tool invocations.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};

use crate::{ConversationTurnRole, safe_id};

const USER_REQUEST_OPEN: &str = "<USER_REQUEST>";
const USER_REQUEST_CLOSE: &str = "</USER_REQUEST>";

/// Extracts the prompt text from an Antigravity `USER_INPUT` content block,
/// unwrapping `<USER_REQUEST>...</USER_REQUEST>` and dropping trailing metadata
/// tags while preserving plain unframed content as-is.
pub(crate) fn unwrap_user_request(text: &str) -> &str {
    let trimmed = text.trim_start();
    let Some(after_open) = trimmed.strip_prefix(USER_REQUEST_OPEN) else {
        return text;
    };
    let Some(end) = after_open.rfind(USER_REQUEST_CLOSE) else {
        return text;
    };
    let body = &after_open[..end];
    let body = body
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
        .unwrap_or(body);
    body.strip_suffix("\r\n")
        .or_else(|| body.strip_suffix('\n'))
        .unwrap_or(body)
}

/// Whether `value` is a `USER_INPUT` step written by Antigravity with a
/// non-explicit source (such as a synthetic system input).
pub(crate) fn antigravity_hidden_input(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("USER_INPUT")
        && value
            .get("source")
            .and_then(Value::as_str)
            .is_some_and(|source| source != "USER_EXPLICIT")
}

/// An Antigravity transcript step as a conversation turn: an explicit user
/// request or a model text response. Tool-only planner steps, tool results
/// (`GENERIC`), `SYSTEM_MESSAGE` and `CHECKPOINT` steps are not turns.
#[must_use]
pub fn antigravity_turn(value: &Value) -> Option<(ConversationTurnRole, String)> {
    match value.get("type").and_then(Value::as_str)? {
        "USER_INPUT" => {
            if antigravity_hidden_input(value) {
                return None;
            }
            let raw = value.get("content").and_then(Value::as_str)?;
            let unwrapped = unwrap_user_request(raw);
            (!unwrapped.trim().is_empty())
                .then(|| (ConversationTurnRole::User, unwrapped.to_owned()))
        }
        "PLANNER_RESPONSE" => {
            let text = value.get("content").and_then(Value::as_str)?;
            (!text.trim().is_empty()).then(|| (ConversationTurnRole::Agent, text.to_owned()))
        }
        _ => None,
    }
}

/// Whether `value` is a `PLANNER_RESPONSE` step that finishes a model turn:
/// no pending `tool_calls` and a finished status (`DONE` or absent).
pub(crate) fn antigravity_final_reply(value: &Value) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
        return false;
    }
    let status_done = matches!(
        value.get("status").and_then(Value::as_str),
        Some("DONE") | None
    );
    let has_tool_calls = value
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    status_done && !has_tool_calls
}

/// The full transcript file of Antigravity conversation `conversation_id` under
/// `<brain>/<conversation_id>/.system_generated/logs/transcript_full.jsonl`.
#[must_use]
pub fn find_antigravity_conversation(brain: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !safe_id(conversation_id) {
        return None;
    }
    let mut components = Path::new(conversation_id).components();
    if !matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return None;
    }
    let path = brain
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    path.is_file().then_some(path)
}

/// Explicit, completed inputs in one conversation. A tail can prove a
/// match. Only a complete, readable record can prove a message was lost.
#[derive(Default)]
pub struct AntigravityWorkInputs {
    recorded: std::collections::BTreeSet<String>,
    complete: bool,
}

impl AntigravityWorkInputs {
    #[must_use]
    pub fn read(brain: &Path, conversation_id: &str) -> Option<Self> {
        use crate::MAX_TRANSCRIPT_PAGE_SOURCE_BYTES as LIMIT;
        let path = find_antigravity_conversation(brain, conversation_id)?;
        let mut file = crate::transcript_file::TranscriptFile::open(&path).ok()?;
        let (start, bytes) = file.tail(None, 0, LIMIT, LIMIT + 1).ok()??.whole_records();
        let mut inputs = Self {
            complete: start == 0 && !bytes.is_empty(),
            ..Self::default()
        };
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let Ok(step) = serde_json::from_slice::<Value>(line) else {
                inputs.complete = false;
                continue;
            };
            if !line.ends_with(b"\n") || !step["type"].is_string() {
                inputs.complete = false;
                continue;
            }
            if step["type"] != "USER_INPUT" || antigravity_hidden_input(&step) {
                continue;
            }
            if step["source"] != "USER_EXPLICIT" || step["status"] != "DONE" {
                inputs.complete = false;
                continue;
            }
            let Some(raw) = step["content"].as_str() else {
                inputs.complete = false;
                continue;
            };
            let text = unwrap_user_request(raw);
            if crate::InboxWake::read(text).is_some_and(|wake| wake.messages == 1) {
                inputs.recorded.insert(text.to_owned());
            }
        }
        Some(inputs)
    }

    /// Compare the entire verified handoff, including the person's words.
    /// An echoed reference or the generic inbox instruction proves nothing.
    #[must_use]
    pub fn recorded(&self, handoff: &str) -> Option<bool> {
        if self.recorded.contains(handoff) {
            return Some(true);
        }
        // A changed preview or attachment path is ambiguous on resume.
        let wake = crate::InboxWake::read(handoff)?;
        if !self.complete
            || self.recorded.iter().any(|other| {
                crate::InboxWake::read(other).is_some_and(|found| found.reference == wake.reference)
            })
        {
            return None;
        }
        Some(false)
    }
}

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
