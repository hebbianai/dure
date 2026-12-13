use super::*;
use crate::{CompactionTrigger, TranscriptImageReference, conversation_summary::take_command};
use dure_hub_protocol::conversation::ImageOutcome;
use serde_json::json;
use std::io::Write;

const PNG: &str = "iVBORw0KGgo=";

fn png() -> TranscriptImage {
    TranscriptImage {
        mime: "image/png".into(),
        data_b64: PNG.into(),
    }
}

#[test]
fn an_entry_carries_its_words_as_written_and_its_images_by_reference() {
    let entry = conversation_entry(ProviderTranscriptEntry::new(
        ConversationTurnRole::User,
        "[Image #2] [Image #9] Run the tests".into(),
        vec![ProviderTranscriptAttachment::Image(
            TranscriptImageReference {
                record: 512,
                index: 0,
                media_type: "image/png".into(),
                byte_size: 40_960,
                width: Some(1_280),
                height: Some(720),
                paste_id: Some(2),
            },
        )],
    ))
    .expect("the person's message");
    assert_eq!(entry.role, ConversationRole::User);
    // The phone decides which tokens stand for an image it shows; an
    // unmatched one stays as text.
    assert_eq!(entry.text, "[Image #2] [Image #9] Run the tests");
    assert!(!entry.truncated);
    assert_eq!(
        entry.images,
        [ConversationImage {
            record: 512,
            index: 0,
            media_type: "image/png".into(),
            byte_size: 40_960,
            width: Some(1_280),
            height: Some(720),
            paste_id: Some(2),
        }]
    );

    let reply = conversation_entry(ProviderTranscriptEntry::new(
        ConversationTurnRole::Agent,
        "All green.".into(),
        Vec::new(),
    ))
    .expect("the agent's reply");
    assert_eq!(reply.role, ConversationRole::Agent);
    assert!(reply.images.is_empty());

    let mut summary = ProviderTranscriptEntry::conversation_summary(
        "Summary".into(),
        None,
        Some(CompactionTrigger::Manual),
    );
    assert_eq!(conversation_entry(summary.clone()), None);
    assert!(take_command(&mut summary, "/compact"));
    let typed = conversation_entry(summary).expect("the person's command");
    assert_eq!(
        (typed.role, typed.text.as_str()),
        (ConversationRole::User, "/compact")
    );
}

/// A message's images are read within what one image answer carries, so an
/// image larger than that is `None` in its place, never a frame too big to
/// send.
#[test]
fn a_records_images_are_read_within_the_phones_bound() {
    let over = "A".repeat(usize::try_from(MAX_CONVERSATION_IMAGE_BYTES).unwrap() / 3 * 4 + 4);
    let record = json!({"type":"user","imagePasteIds":[1, 2],"message":{"role":"user","content":[
        {"type":"text","text":"[Image #1] [Image #2] which one"},
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":over}},
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":PNG}},
    ]}});
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "{record}").unwrap();
    assert_eq!(
        read_record_images(file.path(), "claude", 0),
        Ok(vec![None, Some(png())])
    );
}

/// A record's images come only from the conversation the Host observes
/// now, the one the phone's answer named, and are read once it is.
#[test]
fn a_records_images_are_read_only_from_the_conversation_the_answer_named() {
    let read = record_images(
        Some(("claude", "conversation-1")),
        "conversation-1",
        |provider, conversation| {
            assert_eq!((provider, conversation), ("claude", "conversation-1"));
            Ok(vec![None, Some(png())])
        },
    )
    .expect("the record's images");
    assert_eq!(read, [None, Some(png())]);

    let moved = record_images(
        Some(("claude", "conversation-1")),
        "conversation-0",
        |_, _| panic!("another conversation's transcript must not be read"),
    )
    .expect_err("refused");
    assert_eq!(moved.code, Some(ConversationRefusal::IdentityChanged));

    let unknown = record_images(None, "conversation-1", |_, _| {
        panic!("no conversation is known to read")
    })
    .expect_err("refused");
    assert_eq!(unknown.code, Some(ConversationRefusal::ConversationUnknown));

    let unreadable = record_images(
        Some(("claude", "conversation-1")),
        "conversation-1",
        |_, _| Err("no provider transcript record starts there".into()),
    )
    .expect_err("refused");
    assert_eq!(unreadable.outcome, ImageOutcome::Refused);
    assert_eq!(
        unreadable.code,
        Some(ConversationRefusal::TranscriptUnavailable)
    );
    assert!(unreadable.data_b64.is_none());
}

#[test]
fn one_place_of_a_record_answers_its_bytes_or_unavailable() {
    let images = [None, Some(png())];
    assert_eq!(
        image_answer(&images, 1),
        HubConversationImageResult::image("image/png", PNG)
    );
    // A place without an image the phone can show, or past the record's.
    assert_eq!(
        image_answer(&images, 0),
        HubConversationImageResult::unavailable()
    );
    assert_eq!(
        image_answer(&images, 9),
        HubConversationImageResult::unavailable()
    );
    // One place, as a record's images are answered one document each.
    assert_eq!(
        place_answer(images[1].as_ref()),
        HubConversationImageResult::image("image/png", PNG)
    );
    assert_eq!(
        place_answer(None),
        HubConversationImageResult::unavailable()
    );
}
