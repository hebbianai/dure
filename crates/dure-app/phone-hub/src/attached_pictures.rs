//! The pictures a person attached to a message as files, as a phone's chat
//! shows them (`ConversationAttachmentV1`, #1749).
//!
//! The phone names a reference line of a message of the person's, never a
//! path ([`dure_provider_profile::transcript::hub::attached_picture`]). The
//! file that line names is opened only inside this computer's chat
//! attachments, by descriptor and without following a link anywhere on the
//! way, and only when it is a plain file this account owns. Its type and its
//! pixel count are read from its header, before anything decodes it: the
//! reader the Hmux mobile gateway shares
//! ([`dure_hub_conversation::read_attached_picture`]).
//!
//! All of a message's pictures cost one read of its record ([`RecordWords`]),
//! and a picture found unavailable is not read again this run.

use super::record_images::{KEPT_FOR, RecordKey, RecordWords};
use dure_hub_protocol::conversation::HubConversationImageResult;
use dure_provider_profile::transcript::hub;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// How many unavailable pictures are remembered before the list starts over.
const MAX_REMEMBERED_UNAVAILABLE: usize = 1024;

/// What a run keeps to answer for attached pictures.
pub(crate) struct AttachedPictures {
    /// The words of the person's message whose pictures were read last.
    record_words: Arc<RecordWords>,
    /// The pictures found unavailable this run, by record and line.
    unavailable: Mutex<HashSet<(RecordKey, u32)>>,
}

impl AttachedPictures {
    pub(crate) fn new() -> Self {
        Self {
            record_words: RecordWords::new(KEPT_FOR),
            unavailable: Mutex::new(HashSet::new()),
        }
    }

    fn unavailable(&self) -> MutexGuard<'_, HashSet<(RecordKey, u32)>> {
        self.unavailable
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// The picture on the `index`th reference line of the message at
    /// `key`'s record, read inside `root`, the chat attachments. `read_words`
    /// reads the message's words, or refuses; it is not called while that
    /// record's words are kept, nor for a picture already found unavailable.
    pub(crate) fn answer(
        &self,
        root: &Path,
        key: RecordKey,
        index: u32,
        read_words: impl FnOnce() -> Result<String, HubConversationImageResult>,
    ) -> HubConversationImageResult {
        let place = (key, index);
        if self.unavailable().contains(&place) {
            return HubConversationImageResult::unavailable();
        }
        let words = match self.record_words.get(&place.0, read_words) {
            Ok(words) => words,
            Err(refused) => return refused,
        };
        let picture = hub::attached_picture(&words, index, root)
            .and_then(|relative| dure_hub_conversation::read_attached_picture(root, &relative));
        match picture {
            Some((media_type, data)) => HubConversationImageResult::image(media_type, data),
            None => {
                let mut unavailable = self.unavailable();
                if unavailable.len() >= MAX_REMEMBERED_UNAVAILABLE {
                    unavailable.clear();
                }
                unavailable.insert(place);
                HubConversationImageResult::unavailable()
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use dure_hub_protocol::conversation::{ConversationRefusal, ImageOutcome, MAX_ENTRY_IMAGES};
    use dure_hub_protocol::prompt_image::test_pictures;
    use dure_provider_profile::transcript::prompt_attachments::prompt_with_attachments;
    use std::cell::Cell;
    use std::fs;

    fn key(record: u64) -> RecordKey {
        RecordKey {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            conversation_id: "conversation-1".into(),
            record,
        }
    }

    /// A message attaching `names` below `root/phone-1`.
    fn words(root: &Path, names: &[&str]) -> String {
        let paths: Vec<String> = names
            .iter()
            .map(|name| root.join("phone-1").join(name).display().to_string())
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        prompt_with_attachments("Look", &paths)
    }

    #[test]
    fn reads_a_messages_record_once_for_all_of_its_pictures() {
        let (_base, root) = folder();
        fs::write(root.join("phone-1/0.png"), test_pictures::png(4, 4)).unwrap();
        fs::write(root.join("phone-1/1.gif"), test_pictures::gif(4, 4)).unwrap();
        let pictures = AttachedPictures::new();
        let reads = Cell::new(0);
        let message = words(&root, &["0.png", "1.gif"]);
        for (index, media_type) in [(0, "image/png"), (1, "image/gif")] {
            let answer = pictures.answer(&root, key(512), index, || {
                reads.set(reads.get() + 1);
                Ok(message.clone())
            });
            assert_eq!(answer.outcome, ImageOutcome::Image, "{index}");
            assert_eq!(answer.media_type.as_deref(), Some(media_type));
        }
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_picture_found_unavailable_is_not_read_again_this_run() {
        let (_base, root) = folder();
        let pictures = AttachedPictures::new();
        let message = words(&root, &["later.png"]);
        let ask = || pictures.answer(&root, key(512), 0, || Ok(message.clone()));
        assert_eq!(ask().outcome, ImageOutcome::Unavailable);
        // There now, but this run already answered for it.
        fs::write(root.join("phone-1/later.png"), test_pictures::png(4, 4)).unwrap();
        assert_eq!(ask().outcome, ImageOutcome::Unavailable);
    }

    #[test]
    fn reads_only_the_pictures_an_entry_names() {
        let (_base, root) = folder();
        let names: Vec<String> = (0..=MAX_ENTRY_IMAGES).map(|n| format!("{n}.png")).collect();
        for name in &names {
            fs::write(root.join("phone-1").join(name), test_pictures::png(4, 4)).unwrap();
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let message = words(&root, &names);
        let pictures = AttachedPictures::new();
        let last = u32::try_from(MAX_ENTRY_IMAGES).unwrap();
        let answer = |index| {
            pictures
                .answer(&root, key(512), index, || Ok(message.clone()))
                .outcome
        };
        assert_eq!(answer(last - 1), ImageOutcome::Image);
        assert_eq!(answer(last), ImageOutcome::Unavailable);
    }

    #[test]
    fn a_refusal_is_answered_and_not_kept() {
        let (_base, root) = folder();
        fs::write(root.join("phone-1/0.png"), test_pictures::png(4, 4)).unwrap();
        let pictures = AttachedPictures::new();
        let moved = pictures.answer(&root, key(512), 0, || {
            Err(HubConversationImageResult::refused(
                ConversationRefusal::IdentityChanged,
                "another conversation",
            ))
        });
        assert_eq!(moved.code, Some(ConversationRefusal::IdentityChanged));
        let message = words(&root, &["0.png"]);
        let read = pictures.answer(&root, key(512), 0, || Ok(message.clone()));
        assert_eq!(read.outcome, ImageOutcome::Image);
    }

    fn folder() -> (tempfile::TempDir, std::path::PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("chat-attachments");
        fs::create_dir_all(root.join("phone-1")).unwrap();
        (base, root)
    }
}
