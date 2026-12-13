//! The summary a provider writes when it compacts a conversation, which the
//! next part of the conversation starts from instead of the messages before.
//!
//! Claude Code records it as a user record it marks `isCompactSummary`,
//! Codex as a `compacted` record and Pi as a `compaction` entry. The mark
//! alone says what it is, never its words. Nobody said it, so it is no turn
//! ([`crate::TurnParser`]): a reader shows it as an entry of its own
//! ([`crate::TranscriptEntryOrigin::ConversationSummary`]).

use crate::{ProviderTranscriptEntry, text_content};
use serde_json::Value;

/// The flag Claude Code marks its summary with.
pub(crate) const CLAUDE_SUMMARY_FLAG: &str = "isCompactSummary";

/// Claude Code frames its summary with notes for the model, each marked by a
/// tag. A summary can quote the same tags, so each is a note only in the one
/// place Claude Code writes it.
///
/// This one opens the text, with its sentence on the next line.
const CLAUDE_OPENING_NOTE: &str = "<artifact-content-authored-by-others/>";
/// One of these opens the second paragraph, right above the summary: the
/// tools used so far, inside a reminder or, in 2.1.306, on their own.
const CLAUDE_TOOLS_NOTES: &[(&str, &str)] = &[
    ("<system-reminder>", "</system-reminder>"),
    (
        "<tools-used-before-summary>",
        "</tools-used-before-summary>",
    ),
];
/// This one is a paragraph after the summary, with its sentence below it.
const CLAUDE_CLOSING_NOTE: &str = "<remote-control-device-report/>";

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
        ("pi", "compaction") => value
            .get("summary")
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

/// `text` without Claude Code's notes to the model.
fn without_claude_notes(text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines[0].trim() == CLAUDE_OPENING_NOTE {
        lines.drain(..lines.len().min(2));
    }
    let second = (paragraph_lines(&lines) + 1).min(lines.len());
    lines.drain(second..second + tools_note_lines(&lines[second..]));
    let closing = lines
        .iter()
        .rposition(|line| line.trim() == CLAUDE_CLOSING_NOTE)
        .filter(|at| *at > 0 && lines[at - 1].trim().is_empty())
        .filter(|at| paragraph_lines(&lines[*at..]) == 2);
    if let Some(at) = closing {
        lines.drain(at..at + 2);
    }
    lines.join("\n").trim().to_owned()
}

/// How many lines the paragraph that starts `lines` takes.
fn paragraph_lines(lines: &[&str]) -> usize {
    lines
        .iter()
        .position(|line| line.trim().is_empty())
        .unwrap_or(lines.len())
}

/// How many lines the tools note that opens `paragraph` takes: none when it
/// opens with anything else, or with a tag its paragraph never closes.
fn tools_note_lines(paragraph: &[&str]) -> usize {
    let lines = &paragraph[..paragraph_lines(paragraph)];
    CLAUDE_TOOLS_NOTES
        .iter()
        .find(|(open, _)| lines.first().is_some_and(|line| line.starts_with(open)))
        .and_then(|(_, close)| {
            lines
                .iter()
                .position(|line| line.trim_end().ends_with(close))
        })
        .map_or(0, |last| last + 1)
}

#[cfg(test)]
#[path = "conversation_summary_tests.rs"]
mod tests;
