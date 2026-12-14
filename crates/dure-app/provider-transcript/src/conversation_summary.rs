//! The summary a provider writes when it compacts a conversation, which the
//! next part of the conversation starts from instead of the messages before.
//!
//! Claude Code records it as a user record it marks `isCompactSummary`,
//! Codex as a `compacted` record and Pi as a `compaction` entry. The mark
//! alone says what it is, never its words. Nobody said it, so it is no turn
//! ([`crate::TurnParser`]): a reader shows it as an entry of its own
//! ([`crate::TranscriptEntryOrigin::ConversationSummary`]).

use crate::{ProviderTranscriptEntry, TranscriptEntryOrigin, text_content};
use serde::Serialize;
use serde_json::Value;

/// What had a provider compact a conversation.
#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTrigger {
    /// The person, with a command.
    Manual,
    /// The provider, as the conversation outgrew what its model reads.
    Auto,
}

/// The command the person has Claude Code compact a conversation with, and
/// may tell what to keep.
const CLAUDE_COMPACT_COMMAND: &str = "/compact";

/// The flag Claude Code marks its summary with.
pub(crate) const CLAUDE_SUMMARY_FLAG: &str = "isCompactSummary";

/// What a summary carries that the person asked for from Claude Code's rewind
/// menu. It names the trigger `manual` there too, but no command led to it.
const CLAUDE_REWIND_FIELD: &str = "summarizeMetadata";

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

/// Reads a compaction as the one entry it is, from the records of a
/// conversation in their order. Claude Code writes several: a boundary that
/// names the trigger, the summary, and then the command, if the person typed
/// one ([`take_command`]).
#[derive(Default)]
pub(crate) struct CompactionReader {
    trigger: Option<CompactionTrigger>,
}

impl CompactionReader {
    /// The entry for the summary `value` records, if it records one.
    pub(crate) fn entry(
        &mut self,
        provider: &str,
        value: &Value,
    ) -> Option<ProviderTranscriptEntry> {
        if let Some(trigger) = claude_boundary_trigger(provider, value) {
            self.trigger = Some(trigger);
        }
        let (text, recorded_at) = summary(provider, value)?;
        let trigger = self
            .trigger
            .take()
            .filter(|_| value.get(CLAUDE_REWIND_FIELD).is_none());
        Some(ProviderTranscriptEntry::conversation_summary(
            text,
            recorded_at,
            trigger,
        ))
    }
}

/// Takes `typed`, the message right after the entry `summary`, into it when it
/// is the command that had the provider write the summary.
pub(crate) fn take_command(summary: &mut ProviderTranscriptEntry, typed: &str) -> bool {
    match &mut summary.origin {
        Some(TranscriptEntryOrigin::ConversationSummary {
            trigger: Some(CompactionTrigger::Manual),
            command: command @ None,
            ..
        }) if typed.split_whitespace().next() == Some(CLAUDE_COMPACT_COMMAND) => {
            *command = Some(typed.to_owned());
            true
        }
        _ => false,
    }
}

fn claude_boundary_trigger(provider: &str, value: &Value) -> Option<CompactionTrigger> {
    let subtype = value.get("subtype").and_then(Value::as_str);
    if provider != "claude" || subtype != Some("compact_boundary") {
        return None;
    }
    match value.pointer("/compactMetadata/trigger")?.as_str()? {
        "manual" => Some(CompactionTrigger::Manual),
        "auto" => Some(CompactionTrigger::Auto),
        _ => None,
    }
}

/// The summary `value` records, if it records one, and when. Its text is
/// empty when the provider kept the summary to itself, as Codex does when its
/// service compacts the conversation.
fn summary(provider: &str, value: &Value) -> Option<(String, Option<String>)> {
    let kind = value.get("type").and_then(Value::as_str)?;
    let text = match (provider, kind) {
        ("claude", "user") if value.get(CLAUDE_SUMMARY_FLAG) == Some(&Value::Bool(true)) => value
            .pointer("/message/content")
            .and_then(text_content)
            .map(|text| without_claude_notes(&text)),
        ("codex", "compacted") => value
            .pointer("/payload/message")
            .and_then(Value::as_str)
            .map(without_codex_note),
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
    Some((text.unwrap_or_default(), recorded_at))
}

/// What Codex puts before the summary it compacted the conversation into,
/// for the model that goes on from it.
const CODEX_SUMMARY_NOTE: &str = "Another language model started to solve this problem and produced a summary of its thinking process. You also have access to the state of the tools that were used by that language model. Use this to build on the work that has already been done and avoid duplicating work. Here is the summary produced by the other language model, use the information in this summary to assist with your own analysis:";

/// `text` without the note Codex writes to its model before the summary.
fn without_codex_note(text: &str) -> String {
    text.strip_prefix(CODEX_SUMMARY_NOTE)
        .map_or(text, |summary| {
            summary.strip_prefix('\n').unwrap_or(summary)
        })
        .to_owned()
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
