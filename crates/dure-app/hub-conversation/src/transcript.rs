//! The phone's transcript answer, from what the Host observed.

use crate::observed::{ObservedAgent, ObservedConversation};
use dure_hub_protocol::conversation::{
    ConversationCursor, ConversationRefusal, HubConversationTranscriptResult, TranscriptParts,
    TranscriptPosition, effective_limit,
};
use dure_provider_transcript::hub::{self, EntryReads};
use dure_provider_transcript::{ActivityPage, NewerCursor, ProviderConversationActivity};

/// Answer a transcript request (`limit` newest messages, `after` the phone's
/// cursor) from what the Host observed, in a document of at most `max_bytes`:
/// the largest one the side's carrier frames.
///
/// `read` is the provider transcript reader, asked for one page of the
/// conversation: the newest, or what was appended after a position. While
/// the turns are the same it reads nothing for an idle agent, and only what
/// was appended for a working one whose cursor carries a position. A reader
/// that reads only whole names no position in its pages, so its answers carry
/// none and the phone never asks it for what was appended.
///
/// `reads` is what the side reads beside the transcript to name an entry's
/// parts: the pictures a person attached as files, and the messages behind
/// Dure's inbox wake ([`hub::conversation_entry`]). A side that reads
/// neither names neither.
pub fn transcript_answer(
    observed: &ObservedAgent,
    limit: Option<u32>,
    after: Option<&ConversationCursor>,
    max_bytes: usize,
    reads: EntryReads<'_>,
    mut read: impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String>,
) -> HubConversationTranscriptResult {
    let Some(conversation) = &observed.conversation else {
        return HubConversationTranscriptResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet",
        );
    };
    let cursor = observed.cursor(conversation);
    // Without the Host's runtime state the cursor cannot see a turn start or
    // complete, so it never vouches for the same turns. The runtime revision
    // moves on every progress event and does not decide it (`same_turns_as`).
    let same_turns =
        after.filter(|after| observed.runtime.is_some() && after.same_turns_as(&cursor));
    let working = observed.runtime.is_some_and(|runtime| runtime.working);
    if let Some(after) = same_turns {
        let Some(position) = after.transcript.as_ref().filter(|_| working) else {
            return HubConversationTranscriptResult::unchanged(
                conversation.provider_id.clone(),
                conversation.conversation_id.clone(),
                ConversationCursor {
                    transcript: after.transcript.clone(),
                    ..cursor
                },
            );
        };
        let appended = read(
            &conversation.provider_id,
            &conversation.conversation_id,
            ActivityPage::After(NewerCursor {
                offset: position.offset,
                file: position.file.clone(),
            }),
        );
        if let Some(answer) = appended
            .ok()
            .and_then(|page| appended_answer(conversation, &cursor, page, limit, max_bytes, reads))
        {
            return answer;
        }
    }
    match read(
        &conversation.provider_id,
        &conversation.conversation_id,
        if working {
            ActivityPage::Live
        } else {
            ActivityPage::Newest
        },
    ) {
        Ok(page) => HubConversationTranscriptResult::transcript_within(
            transcript_parts(conversation, &cursor, page, limit, reads),
            limit,
            max_bytes,
        ),
        Err(detail) => HubConversationTranscriptResult::refused(
            ConversationRefusal::TranscriptUnavailable,
            format!("Could not read the provider transcript: {detail}"),
        ),
    }
}

/// What a read after the cursor's position answers: `unchanged` when nothing
/// appended is an entry (a message, or a compaction's summary), a tool call
/// or how an earlier call ended; the appended entries and calls when they all
/// fit one answer; and `None` when only a whole read answers — the read could
/// not reach back to the position or names none to continue from, or holds
/// more than one answer.
fn appended_answer(
    conversation: &ObservedConversation,
    cursor: &ConversationCursor,
    page: ProviderConversationActivity,
    limit: Option<u32>,
    max_bytes: usize,
    reads: EntryReads<'_>,
) -> Option<HubConversationTranscriptResult> {
    if page.older_cursor.is_some() || page.newer_cursor.is_none() {
        return None;
    }
    let parts = transcript_parts(conversation, cursor, page, limit, reads);
    if parts.entries.is_empty() && parts.tools.is_empty() && parts.tool_results.is_empty() {
        return Some(HubConversationTranscriptResult::unchanged(
            parts.provider,
            parts.conversation_id,
            parts.cursor,
        ));
    }
    HubConversationTranscriptResult::appended_within(parts, limit, max_bytes)
}

/// One read of the transcript as the phone's messages
/// ([`hub::conversation_entry`]) and the tool calls between them by name and
/// state ([`hub::conversation_tool`]), with the cursor naming where the read
/// ended; a reader that reads the text only gives no calls. Only the newest
/// `limit` entries
/// can be kept, so only theirs ask the side's inbox about a wake: a page
/// holds up to thousands. They ask newest first, so an inbox that runs out
/// of time leaves the oldest wakes unnamed, not the ones the chat shows.
fn transcript_parts(
    conversation: &ObservedConversation,
    cursor: &ConversationCursor,
    page: ProviderConversationActivity,
    limit: Option<u32>,
    reads: EntryReads<'_>,
) -> TranscriptParts {
    let transcript = page.newer_cursor.map(|read| TranscriptPosition {
        offset: read.offset,
        file: read.file,
    });
    let entries = page.transcript.entries;
    let kept_from = entries.len().saturating_sub(effective_limit(limit));
    let older = EntryReads {
        inbox: None,
        ..reads
    };
    let mut entries: Vec<_> = entries
        .into_iter()
        .enumerate()
        .rev()
        .map(|(index, entry)| {
            hub::conversation_entry(entry, if index < kept_from { older } else { reads })
        })
        .collect();
    entries.reverse();
    TranscriptParts {
        provider: conversation.provider_id.clone(),
        conversation_id: conversation.conversation_id.clone(),
        entries,
        tools: page.tools.into_iter().map(hub::conversation_tool).collect(),
        tool_results: page
            .results
            .into_iter()
            .map(hub::conversation_tool_result)
            .collect(),
        final_response: page.transcript.final_response,
        history_complete: page.transcript.history_complete,
        cursor: ConversationCursor {
            transcript,
            ..cursor.clone()
        },
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
