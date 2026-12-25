use super::*;
use crate::{ProviderTranscriptEntry, claude_turn, transcript_from_file, transcript_window};
use serde_json::json;
use std::io::Write;

/// Eight bytes, base64 with one byte of padding: a PNG signature alone,
/// whose header names no size.
const PNG: &str = "iVBORw0KGgo=";
/// A PNG signature and the header of a 960 × 540 image.
const PNG_960_540: &str = "iVBORw0KGgoAAAANSUhEUgAAA8AAAAIcCAYAAAA=";

fn shown(mime: &str, data: &str) -> Option<TranscriptImage> {
    Some(TranscriptImage {
        mime: mime.into(),
        data_b64: data.into(),
    })
}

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
        width: None,
        height: None,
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
    assert_eq!(
        transcript_record_images(file.path(), "claude", offsets[0]),
        Ok(vec![shown("image/png", PNG)])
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
fn a_messages_images_are_read_back_in_one_read_of_their_record() {
    let jpeg = "/9j/4AAQ";
    let (file, offsets) = transcript(&[
        json!({"type":"user","message":{"content":"first"}}),
        pasted(
            "[Image #4] [Image #5]",
            vec![image("image/png", PNG), image("image/jpeg", jpeg)],
            json!([4, 5]),
        ),
        json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"made a chart"},image("image/png", PNG)]}}),
    ]);
    let read = |record| transcript_record_images(file.path(), "claude", record);
    assert_eq!(
        read(offsets[1]),
        Ok(vec![shown("image/png", PNG), shown("image/jpeg", jpeg)])
    );
    assert_eq!(read(offsets[0]), Ok(Vec::new()));
    // Only a record start, and only the person's message.
    assert!(read(offsets[1] + 1).is_err());
    assert!(read(offsets[2]).is_err());
    assert!(read(u64::MAX).is_err());
    assert!(transcript_record_images(file.path(), "codex", offsets[1]).is_err());
}

#[test]
fn an_image_a_view_cannot_show_is_left_out_of_its_place() {
    let url = json!({"type":"image","source":{"type":"url","url":"https://example.com/a.png"}});
    let (file, offsets) = transcript(&[pasted(
        "[Image #1] [Image #2] [Image #3] [Image #4]",
        vec![
            image("image/png", PNG),
            image("image/tiff", PNG),
            url,
            image("image/png", PNG),
        ],
        json!([1, 2, 3, 4]),
    )]);
    let attachments = &entries(&file)[0].attachments;
    // Each still stands where it was, so a view shows that it could not.
    assert_eq!(attachments.len(), 4);
    let ProviderTranscriptAttachment::Image(held_elsewhere) = &attachments[2];
    assert_eq!(
        (held_elsewhere.media_type.as_str(), held_elsewhere.byte_size),
        ("", 0)
    );
    let within = |image, total| {
        transcript_record_images_within(file.path(), "claude", offsets[0], image, total)
    };
    let png = shown("image/png", PNG);
    assert_eq!(
        within(8, 64),
        Ok(vec![png.clone(), None, None, png.clone()])
    );
    // An oversized image, or one past the read's bound, is left out before
    // its bytes are copied.
    assert_eq!(within(7, 64), Ok(vec![None, None, None, None]));
    assert_eq!(within(8, 15), Ok(vec![png, None, None, None]));
}

#[test]
fn a_reference_names_the_pixel_size_its_header_does() {
    let (file, offsets) = transcript(&[pasted(
        "[Image #1]",
        vec![image("image/png", PNG_960_540)],
        json!([1]),
    )]);
    assert_eq!(
        serde_json::to_value(&entries(&file)[0].attachments).unwrap(),
        json!([{"kind":"image","record":offsets[0],"index":0,"mediaType":"image/png",
            "byteSize":29,"width":960,"height":540,"pasteId":1}])
    );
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

#[test]
fn a_picture_attached_after_another_file_is_named_by_the_line_it_is_written_on() {
    // As the writer puts them: the pictures' lines first.
    let words = crate::prompt_attachments::prompt_with_attachments(
        "Look at these",
        &[
            "/a/chat-attachments/phone-1/0.png",
            "/a/notes.txt",
            "/a/shot.JPG",
        ],
    );
    let named: Vec<(u32, String)> = attached_files(&words, 7)
        .into_iter()
        .map(|file| (file.index, file.path))
        .collect();
    assert_eq!(
        named,
        [
            (0, "/a/chat-attachments/phone-1/0.png".to_owned()),
            (1, "/a/shot.JPG".to_owned()),
        ]
    );
}

#[test]
fn the_files_a_message_attached_are_named_and_its_words_read_back_by_record() {
    // As a conversation from before #3634 holds them: a file between two
    // pictures.
    let lines = crate::prompt_attachments::earlier_reference_lines(&[
        "/a/chat-attachments/phone-1/0.png",
        "/a/notes.txt",
        "/a/shot.JPG",
    ]);
    let words = format!("Look at these\n\n{lines}");
    let (file, offsets) = transcript(&[
        json!({"type":"user","origin":{"kind":"human"},"message":{"role":"user","content":words}}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"Seen."}]}}),
    ]);
    let read = entries(&file);
    // Each picture by its line's place; the text file keeps its place.
    assert_eq!(
        read[0].attached_files,
        [
            TranscriptFileReference {
                record: offsets[0],
                index: 0,
                path: "/a/chat-attachments/phone-1/0.png".into(),
            },
            TranscriptFileReference {
                record: offsets[0],
                index: 2,
                path: "/a/shot.JPG".into(),
            },
        ]
    );
    assert!(read[1].attached_files.is_empty());
    assert_eq!(
        transcript_record_words(file.path(), "claude", offsets[0]),
        Ok(words)
    );
    // Only a record start, and only the person's message.
    assert!(transcript_record_words(file.path(), "claude", offsets[0] + 1).is_err());
    assert!(transcript_record_words(file.path(), "claude", offsets[1]).is_err());
}
