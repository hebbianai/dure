//! The reader's answers in the phone's conversation shape
//! (`dure_hub_protocol::conversation`).
//!
//! A phone asks two sides for an agent's conversation: the desktop hub, for
//! the computer's own sessions, and `hmux mobile-gateway`, for a server it
//! reaches over SSH. Both read the provider transcript with this crate, so
//! both answer from here, alike: an entry and the images its message names,
//! a tool call by its name and state, a message's images read within the
//! phone's bound, and the answer for one of them. Which conversation is read
//! is the Host's to say; each side observes its own Host and passes what it
//! observed.

use crate::{
    CompactionTrigger, ConversationTurnRole, MAX_RECORD_IMAGE_BYTES, ProviderToolCall,
    ProviderToolResult, ProviderToolState, ProviderTranscriptAttachment, ProviderTranscriptEntry,
    TranscriptEntryOrigin, TranscriptFileReference, TranscriptImage,
    transcript_record_images_within,
};
use dure_hub_protocol::agent_chat::AgentChatToolState;
use dure_hub_protocol::conversation::{
    ConversationAttachment, ConversationEntry, ConversationImage, ConversationOrigin,
    ConversationRefusal, ConversationRole, ConversationSummary, ConversationTool,
    ConversationToolResult, HubConversationImageResult, InboxMessage, InboxWake,
    MAX_CONVERSATION_IMAGE_BYTES, MAX_ENTRY_IMAGES,
};
use std::path::{Component, Path, PathBuf};

/// What a side reads beside the transcript to name an entry's parts. One
/// that reads neither names neither.
#[derive(Clone, Copy, Default)]
pub struct EntryReads<'a> {
    /// The chat attachments folder of a side that answers for the pictures
    /// a person attached as files (`ConversationAttachmentV1`): an entry
    /// names those inside it.
    pub attachments_under: Option<&'a Path>,
    /// The inbox of a side that keeps its agents' messages: a wake's entry
    /// names the messages it told its agent about.
    pub inbox: Option<&'a dyn InboxWakes>,
}

/// The inbox messages an agent's wakes told it about, as the side that
/// keeps them names them.
pub trait InboxWakes: Send + Sync {
    /// The messages the wake whose prompt names `reference` told its agent
    /// about: the one it names first, then the others written with it,
    /// oldest first, at most `messages`, the count the prompt stands for.
    /// Empty when the side has none of them.
    fn told(&self, reference: &str, messages: u64) -> Vec<InboxMessage>;
}

/// One message as the phone reads it: the words as the provider wrote them,
/// `[Image #N]` tokens included, and the images the person attached, by
/// reference. The pictures they attached as files are named only by a side
/// that answers for them ([`EntryReads::attachments_under`]). The provider's
/// summary of a compacted conversation, which nobody said, is an entry whose
/// `summary` the phone draws as one row. Its text is the command the person
/// typed for it, or empty, which is what an older phone shows: the person's
/// command, and nothing for an automatic compaction. Dure's inbox wake keeps
/// its prompt as the text an older phone shows, and its `origin` names the
/// messages behind it where the side keeps them ([`EntryReads::inbox`]).
#[must_use]
pub fn conversation_entry(
    mut entry: ProviderTranscriptEntry,
    reads: EntryReads<'_>,
) -> ConversationEntry {
    let (entry, summary, origin) = match entry.origin.take() {
        Some(TranscriptEntryOrigin::ConversationSummary {
            recorded_at,
            trigger,
            command,
        }) => (
            ProviderTranscriptEntry::new(
                ConversationTurnRole::User,
                command.unwrap_or_default(),
                Vec::new(),
            ),
            Some(ConversationSummary {
                text: entry.text,
                truncated: false,
                automatic: trigger == Some(CompactionTrigger::Auto),
                at_ms: recorded_at.as_deref().and_then(unix_ms),
            }),
            None,
        ),
        Some(TranscriptEntryOrigin::InboxWake {
            reference,
            messages,
        }) => {
            let told = reads
                .inbox
                .map_or_else(Vec::new, |inbox| inbox.told(&reference, messages));
            (
                entry,
                None,
                Some(ConversationOrigin::InboxWake(InboxWake { messages, told })),
            )
        }
        None => (entry, None, None),
    };
    let attachments = reads.attachments_under.map_or_else(Vec::new, |root| {
        pictures_inside(&entry.attached_files, root)
    });
    ConversationEntry {
        attachments,
        role: match entry.role {
            ConversationTurnRole::User => ConversationRole::User,
            ConversationTurnRole::Agent => ConversationRole::Agent,
        },
        text: entry.text,
        truncated: false,
        images: entry
            .attachments
            .into_iter()
            .map(|attachment| match attachment {
                ProviderTranscriptAttachment::Image(image) => ConversationImage {
                    record: image.record,
                    index: image.index,
                    media_type: image.media_type,
                    byte_size: image.byte_size,
                    width: image.width,
                    height: image.height,
                    paste_id: image.paste_id,
                },
            })
            .collect(),
        summary,
        origin,
    }
}

/// One tool call as the phone reads it: where it was made among the
/// messages, the provider's id and name for it, and its state. Its input
/// stays here (the privacy ruling of #359).
#[must_use]
pub fn conversation_tool(call: ProviderToolCall) -> ConversationTool {
    ConversationTool {
        after_entries: u32::try_from(call.after_entries).unwrap_or(u32::MAX),
        id: call.call_id,
        name: call.name,
        state: tool_state(call.state),
    }
}

/// How a call an earlier read holds ended, as the phone reads it.
#[must_use]
pub fn conversation_tool_result(result: ProviderToolResult) -> ConversationToolResult {
    ConversationToolResult {
        id: result.call_id,
        state: tool_state(result.state),
    }
}

fn tool_state(state: ProviderToolState) -> AgentChatToolState {
    match state {
        ProviderToolState::Running => AgentChatToolState::Running,
        ProviderToolState::Completed => AgentChatToolState::Completed,
        ProviderToolState::Failed => AgentChatToolState::Failed,
        ProviderToolState::Canceled => AgentChatToolState::Canceled,
    }
}

/// `recorded_at`, an RFC 3339 time as the provider wrote it, in Unix
/// milliseconds; `None` when it doesn't read or is before 1970.
fn unix_ms(recorded_at: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(recorded_at)
        .ok()
        .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
}

/// The attached pictures whose path lies inside `root`.
fn pictures_inside(files: &[TranscriptFileReference], root: &Path) -> Vec<ConversationAttachment> {
    named_inside(files, root)
        .map(|(file, _)| ConversationAttachment {
            record: file.record,
            index: file.index,
        })
        .collect()
}

/// The pictures of `files` inside `root`, each with its path below it: the
/// ones an entry names, at most [`MAX_ENTRY_IMAGES`], and so the only ones a
/// request reads.
fn named_inside<'a>(
    files: &'a [TranscriptFileReference],
    root: &'a Path,
) -> impl Iterator<Item = (&'a TranscriptFileReference, PathBuf)> + 'a {
    files
        .iter()
        .filter_map(|file| Some((file, relative_inside(Path::new(&file.path), root)?)))
        .take(MAX_ENTRY_IMAGES)
}

/// `path` below `root`, when it lies inside it by plain parts only: no `..`
/// or `.` on the way, and at least one part.
fn relative_inside(path: &Path, root: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(root).ok()?;
    let plain = rest
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    (plain && rest.components().next().is_some()).then(|| rest.to_path_buf())
}

/// Where the `index`th picture a person's message attached as a file lies,
/// below `root`: what a request for it may open, by the reference lines of
/// the message's `words` ([`crate::prompt_attachments`]). `None` when the
/// line names no picture, a path outside `root`, or one past those an entry
/// names.
#[must_use]
pub fn attached_picture(words: &str, index: u32, root: &Path) -> Option<PathBuf> {
    attached_pictures(words, root)
        .into_iter()
        .find(|(line, _)| *line == index)
        .map(|(_, relative)| relative)
}

/// Every picture the person's message `words` attached as a file below
/// `root` that an entry names, in line order: each reference line's place
/// and its path below `root`. What a server's per-record request reads.
#[must_use]
pub fn attached_pictures(words: &str, root: &Path) -> Vec<(u32, PathBuf)> {
    let files = crate::images::attached_files(words, 0);
    named_inside(&files, root)
        .map(|(file, relative)| (file.index, relative))
        .collect()
}

/// The images of the person's message whose record starts at byte `record`
/// of `path`, each one no larger than an image answer carries.
pub fn read_record_images(
    path: &Path,
    provider: &str,
    record: u64,
) -> Result<Vec<Option<TranscriptImage>>, String> {
    transcript_record_images_within(
        path,
        provider,
        record,
        MAX_CONVERSATION_IMAGE_BYTES,
        MAX_RECORD_IMAGE_BYTES,
    )
}

/// What the record an image or attachment request names gives: its images,
/// or the words its pictures attached as files are read against. `observed`
/// is the provider and conversation the Host reports the agent on now, if
/// any. A record's place means nothing in another transcript, so `read`
/// (provider, conversation id) is called only when that is the conversation
/// the phone's answer was from, `expected_conversation_id`.
pub fn record_images<T>(
    observed: Option<(&str, &str)>,
    expected_conversation_id: &str,
    read: impl FnOnce(&str, &str) -> Result<T, String>,
) -> Result<T, HubConversationImageResult> {
    let Some((provider, conversation_id)) = observed else {
        return Err(HubConversationImageResult::refused(
            ConversationRefusal::ConversationUnknown,
            "The agent has not reported its conversation yet",
        ));
    };
    if conversation_id != expected_conversation_id {
        return Err(HubConversationImageResult::refused(
            ConversationRefusal::IdentityChanged,
            "The agent is on another conversation now",
        ));
    }
    read(provider, conversation_id).map_err(|detail| {
        HubConversationImageResult::refused(
            ConversationRefusal::TranscriptUnavailable,
            format!("Could not read the image: {detail}"),
        )
    })
}

/// The answer for the `index`th of a record's images.
#[must_use]
pub fn image_answer(images: &[Option<TranscriptImage>], index: u32) -> HubConversationImageResult {
    place_answer(
        usize::try_from(index)
            .ok()
            .and_then(|index| images.get(index))
            .and_then(Option::as_ref),
    )
}

/// The answer for one place of a record's images: its bytes, or
/// `unavailable` when it holds none the phone can show.
#[must_use]
pub fn place_answer(place: Option<&TranscriptImage>) -> HubConversationImageResult {
    match place {
        Some(image) => {
            HubConversationImageResult::image(image.mime.clone(), image.data_b64.clone())
        }
        None => HubConversationImageResult::unavailable(),
    }
}

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
