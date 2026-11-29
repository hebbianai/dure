use super::*;
use crate::{ProviderTranscriptEntry, claude_turn, transcript_from_file, transcript_window};
use serde_json::json;
use std::io::Write;

/// Eight bytes, base64 with one byte of padding.
const PNG: &str = "iVBORw0KGgo=";

fn image(media_type: &str, data: &str) -> Value {
    json!({"type":"image","source":{"type":"base64","media_type":media_type,"data":data}})
}

fn pasted(text: &str, images: Vec<Value>, paste_ids: Value) -> Value {
    let mut content = vec![json!({"type":"text","text":text})];
    content.extend(images);
    json!({"type":"user","origin":{"kind":"human"},"message":{"role":"user","content":content},
        "imagePasteIds":paste_ids})
}

/// The file the records make, one per line, with each record's offset.
fn transcript(records: &[Value]) -> (tempfile::NamedTempFile, Vec<u64>) {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut offsets = Vec::new();
    let mut offset = 0;
    for record in records {
        let line = format!("{record}\n");
        offsets.push(offset);
        offset += line.len() as u64;
        file.write_all(line.as_bytes()).unwrap();
    }
    (file, offsets)
}

fn entries(file: &tempfile::NamedTempFile) -> Vec<ProviderTranscriptEntry> {
    transcript_from_file(file.path(), "claude", "test", claude_turn)
        .unwrap()
        .entries
}

fn reference(record: u64, index: u32, paste_id: Option<u32>) -> ProviderTranscriptAttachment {
    ProviderTranscriptAttachment::Image(TranscriptImageReference {
        record,
        index,
        media_type: "image/png".into(),
        byte_size: 8,
        paste_id,
    })
}

#[test]
fn a_pasted_image_is_referenced_by_its_record_and_token() {
    let (file, offsets) = transcript(&[
        json!({"type":"user","message":{"content":"look at this next"}}),
        pasted(
            "[Image #1] what is this",
            vec![image("image/png", PNG)],
            json!([1]),
        ),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"a chart"}]}}),
    ]);
    let entries = entries(&file);
    assert_eq!(entries[0].attachments, []);
    // The text stays as the provider wrote it; a view decides what the
    // token stands for.
    assert_eq!(entries[1].text, "[Image #1] what is this");
    assert_eq!(entries[1].attachments, [reference(offsets[1], 0, Some(1))]);
    assert_eq!(entries[2].attachments, []);
    // References, never bytes: the agent's entry has none to name, and the
    // shape is the one a view reads.
    assert_eq!(
        serde_json::to_value(&entries[1..]).unwrap(),
        json!([
            {"role":"user","text":"[Image #1] what is this","attachments":[{"kind":"image",
                "record":offsets[1],"index":0,"mediaType":"image/png","byteSize":8,"pasteId":1}]},
            {"role":"agent","text":"a chart"},
        ])
    );
}

#[test]
fn several_images_keep_their_order_and_paste_ids() {
    let (file, offsets) = transcript(&[pasted(
        "[Image #20] [Image #21] which one",
        vec![image("image/png", PNG), image("image/png", PNG)],
        json!([20, 21]),
    )]);
    assert_eq!(
        entries(&file)[0].attachments,
        [
            reference(offsets[0], 0, Some(20)),
            reference(offsets[0], 1, Some(21))
        ]
    );
}

#[test]
fn ids_that_do_not_pair_with_the_images_name_no_token() {
    let (file, offsets) = transcript(&[
        // Two ids for one image: which is whose is unknown.
        pasted(
            "[Image #1] [Image #2]",
            vec![image("image/png", PNG)],
            json!([1, 2]),
        ),
        // A token with no image is only text.
        pasted("[Image #3] gone", Vec::new(), json!([3])),
    ]);
    let entries = entries(&file);
    assert_eq!(entries[0].attachments, [reference(offsets[0], 0, None)]);
    assert_eq!(entries[1].text, "[Image #3] gone");
    assert_eq!(entries[1].attachments, []);
}

#[test]
fn a_message_typed_while_a_turn_ran_keeps_its_images() {
    let steered = json!({"type":"attachment","attachment":{"type":"queued_command",
        "commandMode":"prompt","origin":{"kind":"human"},"imagePasteIds":[2],
        "prompt":[{"type":"text","text":"[Image #2] and this"},image("image/png", PNG)]}});
    let (file, offsets) = transcript(&[steered]);
    let entries = entries(&file);
    assert_eq!(entries[0].text, "[Image #2] and this");
    assert_eq!(entries[0].attachments, [reference(offsets[0], 0, Some(2))]);
    let read = transcript_image(file.path(), "claude", offsets[0], 0).unwrap();
    assert_eq!(
        (read.mime.as_str(), read.data_b64.as_str()),
        ("image/png", PNG)
    );
}

#[test]
fn records_that_are_not_the_persons_message_reference_nothing() {
    let (file, _) = transcript(&[
        json!({"type":"user","isMeta":true,"message":{"content":[
            {"type":"text","text":"a skill's instructions"},image("image/png", PNG)]}}),
        json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"made a chart"},image("image/png", PNG)]}}),
    ]);
    assert!(
        entries(&file)
            .iter()
            .all(|entry| entry.attachments.is_empty())
    );
}

#[test]
fn an_image_is_read_back_from_the_record_it_was_referenced_in() {
    let jpeg = "/9j/4AAQ";
    let (file, offsets) = transcript(&[
        json!({"type":"user","message":{"content":"first"}}),
        pasted(
            "[Image #4] [Image #5]",
            vec![image("image/png", PNG), image("image/jpeg", jpeg)],
            json!([4, 5]),
        ),
    ]);
    let read = |record, index| transcript_image(file.path(), "claude", record, index);
    let second = read(offsets[1], 1).unwrap();
    assert_eq!(
        (second.mime.as_str(), second.data_b64.as_str()),
        ("image/jpeg", jpeg)
    );
    assert_eq!(read(offsets[1], 0).unwrap().data_b64, PNG);
    // Only a record start, only the person's message, only its images.
    assert!(read(offsets[1] + 1, 0).is_err());
    assert!(read(offsets[0], 0).is_err());
    assert!(read(offsets[1], 2).is_err());
    assert!(read(u64::MAX, 0).is_err());
    assert!(transcript_image(file.path(), "codex", offsets[1], 0).is_err());
}

#[test]
fn an_image_a_view_cannot_show_is_refused() {
    let url = json!({"type":"image","source":{"type":"url","url":"https://example.com/a.png"}});
    let (file, offsets) = transcript(&[pasted(
        "[Image #1] [Image #2] [Image #3]",
        vec![image("image/png", PNG), image("image/tiff", PNG), url],
        json!([1, 2, 3]),
    )]);
    let attachments = &entries(&file)[0].attachments;
    // Each still stands where it was, so a view shows that it could not.
    assert_eq!(attachments.len(), 3);
    let ProviderTranscriptAttachment::Image(held_elsewhere) = &attachments[2];
    assert_eq!(
        (held_elsewhere.media_type.as_str(), held_elsewhere.byte_size),
        ("", 0)
    );
    assert!(transcript_image(file.path(), "claude", offsets[0], 1).is_err());
    assert!(transcript_image(file.path(), "claude", offsets[0], 2).is_err());
    // An oversized image is refused before its bytes are copied.
    assert!(image_within(file.path(), "claude", offsets[0], 0, 7).is_err());
    assert!(image_within(file.path(), "claude", offsets[0], 0, 8).is_ok());
}

#[test]
fn a_message_references_at_most_its_first_images() {
    let (file, _) = transcript(&[pasted(
        "many",
        vec![image("image/png", PNG); MAX_MESSAGE_IMAGES + 3],
        json!(null),
    )]);
    assert_eq!(entries(&file)[0].attachments.len(), MAX_MESSAGE_IMAGES);
}

#[test]
fn references_count_toward_a_reads_output_bound() {
    let (file, _) = transcript(&[
        json!({"type":"user","message":{"content":"older"}}),
        pasted("x", vec![image("image/png", PNG)], json!([1])),
    ]);
    let bound = 1 + ATTACHMENT_REFERENCE_BYTES;
    let read = |output| {
        transcript_window(
            file.path(),
            "claude",
            "test",
            claude_turn,
            1 << 20,
            output,
            10,
        )
        .unwrap()
        .entries
        .len()
    };
    assert_eq!(read(bound), 1);
    assert_eq!(read(bound - 1), 0);
}

#[test]
fn decoded_sizes_follow_the_padding() {
    assert_eq!(decoded_len(""), 0);
    assert_eq!(decoded_len("QQ=="), 1);
    assert_eq!(decoded_len("QUI="), 2);
    assert_eq!(decoded_len("QUJD"), 3);
    assert_eq!(decoded_len("QUJDRA"), 4);
}
