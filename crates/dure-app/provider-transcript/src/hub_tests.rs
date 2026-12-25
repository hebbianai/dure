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
    let entry = conversation_entry(
        ProviderTranscriptEntry::new(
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
        ),
        EntryReads::default(),
    );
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

    let reply = conversation_entry(
        ProviderTranscriptEntry::new(ConversationTurnRole::Agent, "All green.".into(), Vec::new()),
        EntryReads::default(),
    );
    assert_eq!(reply.role, ConversationRole::Agent);
    assert!(reply.images.is_empty());

    let summary = ProviderTranscriptEntry::conversation_summary(
        "Summary".into(),
        Some("2026-12-13T21:20:49.123Z".into()),
        Some(CompactionTrigger::Auto),
    );
    // An automatic compaction: a row of its own, and nothing an older phone
    // draws.
    let automatic = conversation_entry(summary, EntryReads::default());
    assert_eq!(
        (
            automatic.role,
            automatic.text.as_str(),
            automatic.images.len()
        ),
        (ConversationRole::User, "", 0)
    );
    assert_eq!(
        automatic.summary,
        Some(ConversationSummary {
            text: "Summary".into(),
            truncated: false,
            automatic: true,
            at_ms: Some(1_797_196_849_123),
        })
    );
    // A typed one: the command once, as the text an older phone shows.
    let mut summary = ProviderTranscriptEntry::conversation_summary(
        "Summary".into(),
        None,
        Some(CompactionTrigger::Manual),
    );
    assert!(take_command(&mut summary, "/compact"));
    let typed = conversation_entry(summary, EntryReads::default());
    assert_eq!(
        (typed.role, typed.text.as_str()),
        (ConversationRole::User, "/compact")
    );
    assert!(
        typed
            .summary
            .is_some_and(|summary| summary.text == "Summary")
    );
}

/// An inbox that names one message for every wake, and records what it was
/// asked.
struct OneMessageInbox(std::sync::Mutex<Vec<(String, u64)>>);

impl InboxWakes for OneMessageInbox {
    fn told(&self, reference: &str, messages: u64) -> Vec<InboxMessage> {
        self.0
            .lock()
            .expect("asked")
            .push((reference.to_owned(), messages));
        vec![InboxMessage {
            interaction_id: "message.1".into(),
            agent_id: Some("agent-lead".into()),
            agent_name: Some("lead".into()),
            title: "#1573 is merged".into(),
            text: "Details.".into(),
            ..InboxMessage::default()
        }]
    }
}

/// Dure's inbox wake keeps its prompt as the text an older phone shows, and
/// its origin says what it is: with the messages behind it where the side
/// keeps an inbox, and with none where it keeps none. A person's message is
/// never asked about.
#[test]
fn an_inbox_wake_is_dures_entry_with_the_messages_its_side_names() {
    let prompt = crate::inbox_wake::InboxWake::for_message("02cd4ff143f1");
    let wake =
        || ProviderTranscriptEntry::new(ConversationTurnRole::User, prompt.clone(), Vec::new());

    let unnamed = conversation_entry(wake(), EntryReads::default());
    assert_eq!(
        (unnamed.role, unnamed.text.as_str()),
        (ConversationRole::User, prompt.as_str())
    );
    assert_eq!(
        unnamed.origin,
        Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 1,
            told: Vec::new(),
        }))
    );

    let inbox = OneMessageInbox(std::sync::Mutex::default());
    let reads = EntryReads {
        inbox: Some(&inbox),
        ..EntryReads::default()
    };
    let named = conversation_entry(wake(), reads);
    let Some(ConversationOrigin::InboxWake(told)) = named.origin else {
        panic!("a wake");
    };
    assert_eq!((told.messages, told.told.len()), (1, 1));
    assert_eq!(told.told[0].agent_name.as_deref(), Some("lead"));
    assert_eq!(named.text, prompt);

    let person = conversation_entry(
        ProviderTranscriptEntry::new(
            ConversationTurnRole::User,
            format!("Why did this arrive?\n{prompt}"),
            Vec::new(),
        ),
        reads,
    );
    assert_eq!(person.origin, None);
    assert_eq!(
        *inbox.0.lock().expect("asked"),
        [("02cd4ff143f1".to_owned(), 1)]
    );
}

/// A summary's time reads from any RFC 3339 offset, and is left out when it
/// doesn't read.
#[test]
fn a_summary_time_reads_from_the_providers_rfc_3339() {
    let at = |recorded_at: &str| {
        conversation_entry(
            ProviderTranscriptEntry::conversation_summary(
                String::new(),
                Some(recorded_at.into()),
                None,
            ),
            EntryReads::default(),
        )
        .summary
        .and_then(|summary| summary.at_ms)
    };
    assert_eq!(at("2026-12-14T06:20:49+09:00"), Some(1_797_196_849_000));
    assert_eq!(at("2026-12-13T21:20:49Z"), Some(1_797_196_849_000));
    assert_eq!(at("yesterday"), None);
    assert_eq!(at("1969-12-31T23:59:59Z"), None);
}

/// A message's words with one reference line per attached file, in the order
/// given, as a conversation from before #3634 holds them.
fn attached(words: &str, paths: &[&str]) -> ProviderTranscriptEntry {
    let lines = crate::prompt_attachments::earlier_reference_lines(paths);
    message(format!("{words}\n\n{lines}"))
}

/// A person's message as a transcript reads it: its pictures named by line.
fn message(text: String) -> ProviderTranscriptEntry {
    let mut entry =
        ProviderTranscriptEntry::new(ConversationTurnRole::User, text.clone(), Vec::new());
    entry.attached_files = crate::images::attached_files(&text, 4_096);
    entry
}

#[test]
fn names_the_pictures_attached_as_files_only_inside_the_folder_it_is_given() {
    let root = Path::new("/home/a/.dure/chat-attachments");
    let entry = attached(
        "Look",
        &[
            "/home/a/.dure/chat-attachments/phone-1/0-image.jpg",
            "/home/a/.dure/chat-attachments/phone-1/notes.txt",
            "/home/a/elsewhere/shot.png",
            "/home/a/.dure/chat-attachments/../secret.png",
            "/home/a/.dure/chat-attachments/native-2/Screen Shot.PNG",
        ],
    );
    let named = conversation_entry(
        entry.clone(),
        EntryReads {
            attachments_under: Some(root),
            ..EntryReads::default()
        },
    );
    // Each by its line's place: a file that is no picture keeps its place.
    assert_eq!(
        named.attachments,
        [
            ConversationAttachment {
                record: 4_096,
                index: 0
            },
            ConversationAttachment {
                record: 4_096,
                index: 4
            },
        ]
    );
    // A side that does not answer for them names none.
    assert!(
        conversation_entry(entry, EntryReads::default())
            .attachments
            .is_empty()
    );
}

#[test]
fn names_a_picture_attached_after_another_file_by_the_line_it_is_written_on() {
    let root = Path::new("/home/a/.dure/chat-attachments");
    // As the writer puts them: the picture's line first.
    let written = crate::prompt_attachments::prompt_with_attachments(
        "Look",
        &[
            "/home/a/.dure/chat-attachments/phone-1/0-notes.txt",
            "/home/a/.dure/chat-attachments/phone-1/1-image.jpg",
        ],
    );
    let named = conversation_entry(
        message(written),
        EntryReads {
            attachments_under: Some(root),
            ..EntryReads::default()
        },
    );
    assert_eq!(
        named.attachments,
        [ConversationAttachment {
            record: 4_096,
            index: 0
        }]
    );
}

/// A phone pairs the pictures it sent with a message's first lines, so each
/// type it sends has to be written among the pictures.
#[test]
fn every_picture_type_a_phone_sends_is_written_as_a_picture() {
    for kind in dure_hub_protocol::prompt_image::PromptImageType::ALL {
        let saved = format!("/a/chat-attachments/phone-1/0-image.{}", kind.extension());
        assert!(
            crate::prompt_attachments::is_shown_picture(&saved),
            "{kind:?}"
        );
    }
}

#[test]
fn finds_an_attached_picture_below_the_folder_by_its_line() {
    let root = Path::new("/home/a/.dure/chat-attachments");
    let words = crate::prompt_attachments::prompt_with_attachments(
        "Look",
        &[
            "/home/a/.dure/chat-attachments/phone-1/0-image.jpg",
            "/home/a/elsewhere/shot.png",
            "/home/a/.dure/chat-attachments/phone-1/notes.txt",
        ],
    );
    assert_eq!(
        attached_picture(&words, 0, root),
        Some(PathBuf::from("phone-1/0-image.jpg"))
    );
    // Outside the folder, not a picture, past the lines: nothing to open.
    for index in [1, 2, 3] {
        assert_eq!(attached_picture(&words, index, root), None, "{index}");
    }
    assert_eq!(attached_picture("Look", 0, root), None);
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

    let moved = record_images::<Vec<Option<TranscriptImage>>>(
        Some(("claude", "conversation-1")),
        "conversation-0",
        |_, _| panic!("another conversation's transcript must not be read"),
    )
    .expect_err("refused");
    assert_eq!(moved.code, Some(ConversationRefusal::IdentityChanged));

    let unknown = record_images::<Vec<Option<TranscriptImage>>>(None, "conversation-1", |_, _| {
        panic!("no conversation is known to read")
    })
    .expect_err("refused");
    assert_eq!(unknown.code, Some(ConversationRefusal::ConversationUnknown));

    let unreadable = record_images::<Vec<Option<TranscriptImage>>>(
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

/// A call reaches the phone by its place, id, name and state; its input
/// stays on the computer.
#[test]
fn a_tool_call_reaches_the_phone_without_its_input() {
    let call = ProviderToolCall {
        after_entries: 3,
        call_id: "toolu_1".into(),
        name: "Bash".into(),
        state: ProviderToolState::Failed,
        input: json!({"command": "cat ~/.ssh/id_ed25519"}),
    };
    let tool = conversation_tool(call);
    assert_eq!(tool.after_entries, 3);
    assert_eq!(tool.id, "toolu_1");
    assert_eq!(tool.name, "Bash");
    assert_eq!(tool.state, AgentChatToolState::Failed);
    assert!(!serde_json::to_string(&tool).unwrap().contains("ssh"));

    let ended = conversation_tool_result(ProviderToolResult {
        call_id: "toolu_0".into(),
        state: ProviderToolState::Canceled,
    });
    assert_eq!(ended.id, "toolu_0");
    assert_eq!(ended.state, AgentChatToolState::Canceled);
}
