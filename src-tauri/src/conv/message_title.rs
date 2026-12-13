//! What someone said in a conversation, for the lists that name it.
//!
//! The title of a conversation nobody named is the last message someone
//! wrote. The Sessions tab and the conversation picker, for this computer and
//! for an SSH host, all read it here, and the turns shown below a title are
//! read the same way. A host's script hands over the records as the provider
//! wrote them, so no rule about them is written twice.

use super::clip;
use dure_provider_profile::transcript::{
    claude_turn, text_content, ConversationTurnRole, ProviderTranscriptEntry,
};
use serde_json::Value;

/// The turns of `content` someone took, oldest first, each message as it was
/// sent. What the provider wrote into the person's records itself is none
/// (`parse`), and neither is Dure's inbox wake.
pub(super) fn spoken_turns(
    content: &str,
    parse: fn(&Value) -> Option<(ConversationTurnRole, String)>,
) -> impl DoubleEndedIterator<Item = (ConversationTurnRole, String)> + '_ {
    content
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(move |value| parse(&value))
        .filter_map(|(role, text)| match role {
            ConversationTurnRole::Agent => Some((role, text)),
            ConversationTurnRole::User => {
                let message = ProviderTranscriptEntry::recorded_prompt(text);
                message.origin.is_none().then_some((role, message.text))
            }
        })
}

/// A Claude turn a title can come from. A command the person ran (`/exit`)
/// says nothing of what a conversation is about, and neither does other text
/// Claude Code keeps in tags or its summary of a compacted conversation. A
/// pasted message stands in a tag too, and is one.
pub(super) fn claude_message(value: &Value) -> Option<(ConversationTurnRole, String)> {
    let recorded = value.pointer("/message/content").and_then(text_content);
    let tagged = recorded.is_some_and(|text| {
        let sent = ProviderTranscriptEntry::recorded_prompt(text).text;
        sent.trim_start().starts_with('<')
    });
    let summary = value.get("isCompactSummary").and_then(Value::as_bool) == Some(true);
    if tagged || summary {
        return None;
    }
    claude_turn(value)
}

/// The last message someone wrote in `content`, as its conversation's title.
/// Only `content` is searched: a long conversation whose newest window holds
/// no message is titled by the last one in its first window.
fn last_message_title(
    content: &str,
    parse: fn(&Value) -> Option<(ConversationTurnRole, String)>,
) -> Option<String> {
    spoken_turns(content, parse)
        .filter(|(role, _)| *role == ConversationTurnRole::User)
        .map(|(_, text)| clip(&text))
        .rfind(|title| !title.is_empty())
}

/// The title of a transcript read as a prefix and a suffix: its newest.
pub(super) fn last_message_title_from_windows(
    prefix: Option<&str>,
    suffix: Option<&str>,
    parse: fn(&Value) -> Option<(ConversationTurnRole, String)>,
) -> Option<String> {
    [suffix, prefix]
        .into_iter()
        .flatten()
        .find_map(|content| last_message_title(content, parse))
}
