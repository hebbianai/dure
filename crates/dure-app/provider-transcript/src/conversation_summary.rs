//! The summary a provider writes when it compacts a conversation, which the
//! next part of the conversation starts from instead of the messages before.
//!
//! Claude Code records it as a user record it marks `isCompactSummary`,
//! Codex as a `compacted` record. The mark alone says what it is, never its
//! words. Nobody said it, so it is no turn ([`crate::TurnParser`]): a reader
//! shows it as an entry of its own
//! ([`crate::TranscriptEntryOrigin::ConversationSummary`]).

use crate::{ProviderTranscriptEntry, text_content};
use serde_json::Value;

/// The flag Claude Code marks its summary with.
pub(crate) const CLAUDE_SUMMARY_FLAG: &str = "isCompactSummary";

/// The notes Claude Code puts around its summary for the model, each in a tag
/// on lines of its own. Any other tag is the summary's own text.
const CLAUDE_NOTE_TAGS: &[&str] = &[
    "system-reminder",
    "tools-used-before-summary",
    "artifact-content-authored-by-others",
    "remote-control-device-report",
];

/// The entry for the summary `value` records, if it records one. Its text is
/// empty when the provider kept the summary to itself, as Codex does when its
/// service compacts the conversation.
pub(crate) fn conversation_summary(
    provider: &str,
    value: &Value,
) -> Option<ProviderTranscriptEntry> {
    let kind = value.get("type").and_then(Value::as_str)?;
    let text = match (provider, kind) {
        ("claude", "user") if value.get(CLAUDE_SUMMARY_FLAG) == Some(&Value::Bool(true)) => value
            .pointer("/message/content")
            .and_then(text_content)
            .map(|text| without_claude_notes(&text)),
        ("codex", "compacted") => value
            .pointer("/payload/message")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => return None,
    };
    let recorded_at = value
        .get("timestamp")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(ProviderTranscriptEntry::conversation_summary(
        text.unwrap_or_default(),
        recorded_at,
    ))
}

/// `text` without the lines of [`CLAUDE_NOTE_TAGS`].
fn without_claude_notes(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut kept = Vec::with_capacity(lines.len());
    let mut at = 0;
    while at < lines.len() {
        if let Some(note) = note_lines(&lines[at..]) {
            at += note;
        } else {
            kept.push(lines[at]);
            at += 1;
        }
    }
    kept.join("\n").trim().to_owned()
}

/// How many of `lines` the note that starts them takes: a tag that closes
/// itself, or everything through the line its closing tag ends. A tag that
/// never closes is no note.
fn note_lines(lines: &[&str]) -> Option<usize> {
    let first = lines.first()?.trim();
    CLAUDE_NOTE_TAGS.iter().find_map(|tag| {
        if first == format!("<{tag}/>") {
            return Some(1);
        }
        first.strip_prefix(&format!("<{tag}>"))?;
        let close = format!("</{tag}>");
        lines
            .iter()
            .position(|line| line.trim_end().ends_with(&close))
            .map(|last| last + 1)
    })
}

#[cfg(test)]
#[path = "conversation_summary_tests.rs"]
mod tests;
