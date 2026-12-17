//! The tool calls an agent made between the messages of a transcript answer.
//!
//! # What crosses
//!
//! A call's name and state, the place it was made among the messages, and
//! the provider's id for it: the privacy ruling of #359, which a chat-owned
//! agent's tool row already follows ([`crate::agent_chat::AgentChatItem::Tool`]).
//! A call's input and output stay on the computer: they hold commands, file
//! paths and file contents.
//!
//! # Where a call goes
//!
//! A call belongs to the message before it. An answer that leaves a message
//! out (by `limit`, or because the frame is full) leaves its calls out with
//! it, so a phone never draws a call next to a message it was not made
//! after. The calls before an answer's first message belong to none: they
//! stay only while the answer holds every message its read did, which an
//! appended answer always does.

use super::{serialized_len, truncate_on_char_boundary};
use crate::agent_chat::{AgentChatToolState, MAX_AGENT_CHAT_LABEL_BYTES};
use serde::{Deserialize, Serialize};

/// One tool call, by name and state only.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationTool {
    /// How many of the answer's `entries` come before it. In an appended
    /// answer, 0 is just after the entries the answers before it held.
    pub after_entries: u32,
    /// The provider's id for the call. A later answer that says how it ended
    /// names it ([`ConversationToolResult`]), and so does a later read that
    /// holds the call again.
    pub id: String,
    /// The provider's tool name (`Bash`, `Read`) or, for Codex, its item
    /// kind (`commandExecution`).
    pub name: String,
    pub state: AgentChatToolState,
}

/// How a call an earlier answer holds ended, from a result the provider
/// wrote after that answer's read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationToolResult {
    pub id: String,
    pub state: AgentChatToolState,
}

/// The calls that go with the entries an answer keeps, from its read's
/// `count` entries: those from `first` on. Each is placed among the kept
/// entries and its name bounded; one placed past the read's entries is left
/// out, and so are the calls before the first entry unless `leading` and
/// `first` is 0.
pub(super) fn calls_for_entries(
    tools: Vec<ConversationTool>,
    count: usize,
    first: usize,
    leading: bool,
) -> Vec<ConversationTool> {
    tools
        .into_iter()
        .filter_map(|mut tool| {
            let after = usize::try_from(tool.after_entries).ok()?;
            let kept = if after == 0 {
                leading && first == 0
            } else {
                after > first && after <= count
            };
            if !kept {
                return None;
            }
            tool.after_entries = u32::try_from(after - first).ok()?;
            truncate_on_char_boundary(&mut tool.name, MAX_AGENT_CHAT_LABEL_BYTES);
            Some(tool)
        })
        .collect()
}

/// The bytes each place among `count` entries adds to an answer in calls,
/// the comma before each counted: index 0 for the calls before the first
/// entry, `i + 1` for those after entry `i`. Expects calls already placed
/// ([`calls_for_entries`]).
pub(super) fn call_bytes_by_place(tools: &[ConversationTool], count: usize) -> Vec<usize> {
    let mut bytes = vec![0; count + 1];
    for tool in tools {
        if let Some(place) = usize::try_from(tool.after_entries)
            .ok()
            .and_then(|after| bytes.get_mut(after))
        {
            *place += serialized_len(tool) + 1;
        }
    }
    bytes
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
