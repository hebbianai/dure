//! The reader's answers in the phone's conversation shape
//! (`dure_hub_protocol::conversation`).
//!
//! A phone asks two sides for an agent's conversation: the desktop hub, for
//! the computer's own sessions, and `hmux mobile-gateway`, for a server it
//! reaches over SSH. Both read the provider transcript with this crate, so
//! both answer from here, alike: an entry and the images its message names,
//! a message's images read within the phone's bound, and the answer for one
//! of them. Which conversation is read is the Host's to say; each side
//! observes its own Host and passes what it observed.

use crate::{
    ConversationTurnRole, MAX_RECORD_IMAGE_BYTES, ProviderTranscriptAttachment,
    ProviderTranscriptEntry, TranscriptEntryOrigin, TranscriptImage,
    transcript_record_images_within,
};
use dure_hub_protocol::conversation::{
    ConversationEntry, ConversationImage, ConversationRefusal, ConversationRole,
    HubConversationImageResult, MAX_CONVERSATION_IMAGE_BYTES,
};
use std::path::Path;

/// One message as the phone reads it: the words as the provider wrote them,
/// `[Image #N]` tokens included, and the images the person attached, by
/// reference. The phone's shape has no place for the provider's summary of a
/// compacted conversation, which nobody said: it keeps the command the person
/// typed for it, and is `None` without one.
#[must_use]
pub fn conversation_entry(entry: ProviderTranscriptEntry) -> Option<ConversationEntry> {
    let entry = match entry.origin {
        Some(TranscriptEntryOrigin::ConversationSummary { command, .. }) => {
            ProviderTranscriptEntry::new(ConversationTurnRole::User, command?, Vec::new())
        }
        _ => entry,
    };
    Some(ConversationEntry {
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
    })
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

/// The images of the record an image request names. `observed` is the
/// provider and conversation the Host reports the agent on now, if any. A
/// record's place means nothing in another transcript, so `read` (provider,
/// conversation id) is called only when that is the conversation the phone's
/// answer was from, `expected_conversation_id`.
pub fn record_images(
    observed: Option<(&str, &str)>,
    expected_conversation_id: &str,
    read: impl FnOnce(&str, &str) -> Result<Vec<Option<TranscriptImage>>, String>,
) -> Result<Vec<Option<TranscriptImage>>, HubConversationImageResult> {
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
