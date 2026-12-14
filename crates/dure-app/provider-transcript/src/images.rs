//! Images a person attached to a message. A read references each one by
//! where the provider's transcript holds it, never by its bytes, so a
//! conversation that shows many screenshots costs its readers a few bytes a
//! picture; a view reads one message's images when it shows them
//! ([`transcript_record_images`]), in one read of their record.

use crate::image_size::image_size;
use crate::transcript_file::TranscriptFile;
use crate::{ConversationTurnRole, MAX_TRANSCRIPT_SOURCE_BYTES, turn_parser};
use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, Read};
use std::path::Path;

/// The most images one message references; a message with more shows its
/// first ones.
pub const MAX_MESSAGE_IMAGES: usize = 20;
/// The largest image [`transcript_record_images`] returns, decoded.
pub const MAX_TRANSCRIPT_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// The most bytes, decoded, one read of a message's images returns.
pub const MAX_RECORD_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// What one reference costs a read's output bound, whatever its fields hold.
pub(crate) const ATTACHMENT_REFERENCE_BYTES: usize = 128;
/// The image types a view can show, as the provider names them.
const SHOWN_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Something a person attached to a message, by where the transcript holds
/// it.
#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderTranscriptAttachment {
    Image(TranscriptImageReference),
}

/// One image of a person's message: the `index`th image of the record that
/// starts at byte `record` of the transcript.
#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptImageReference {
    pub record: u64,
    pub index: u32,
    /// The media type the provider recorded; empty when it named none.
    pub media_type: String,
    /// Its size decoded; 0 for an image the record does not hold inline.
    pub byte_size: u64,
    /// The pixel size its header names, so a view can hold its place
    /// before the bytes arrive; absent when the header names none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The number of the `[Image #N]` token that stands for it in the
    /// message's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paste_id: Option<u32>,
}

/// One picture a person attached as a file: the `index`th reference line of
/// the message the record at `record` holds, and the path that line names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptFileReference {
    pub record: u64,
    pub index: u32,
    pub path: String,
}

/// The extensions of the pictures a view can show.
const SHOWN_PICTURE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// The pictures among the files the reference lines of a person's message
/// name ([`crate::prompt_attachments`]), each by its line's place among
/// them. A line whose path is no picture by its extension is passed over,
/// and keeps its place.
pub(crate) fn attached_files(text: &str, record: u64) -> Vec<TranscriptFileReference> {
    let (_, paths) = crate::prompt_attachments::split_prompt_attachments(text);
    paths
        .into_iter()
        .enumerate()
        .filter(|(_, path)| {
            Path::new(path)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    SHOWN_PICTURE_EXTENSIONS
                        .iter()
                        .any(|shown| shown.eq_ignore_ascii_case(extension))
                })
        })
        .take(MAX_MESSAGE_IMAGES)
        .filter_map(|(index, path)| {
            Some(TranscriptFileReference {
                record,
                index: u32::try_from(index).ok()?,
                path: path.to_string(),
            })
        })
        .collect()
}

/// The words of the person's message the record that starts at byte
/// `record` of `path` holds: what a reference to a file it attached is read
/// against.
pub fn transcript_record_words(path: &Path, provider: &str, record: u64) -> Result<String, String> {
    let Some(parse) = turn_parser(provider) else {
        return Err("provider transcript messages are unsupported".to_string());
    };
    let value = person_record(path, record, parse)?;
    match parse(&value) {
        Some((ConversationTurnRole::User, text)) => Ok(text),
        _ => Err("no message of the person's starts there".to_string()),
    }
}

/// One image's bytes, as the provider stored them.
#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptImage {
    pub mime: String,
    pub data_b64: String,
}

/// One image block of a record, borrowed from it.
struct ImageBlock<'a> {
    media_type: &'a str,
    /// Base64 bytes; `None` for an image held elsewhere (a URL).
    data: Option<&'a str>,
    paste_id: Option<u32>,
}

type ImageParser = for<'a> fn(&'a Value) -> Vec<ImageBlock<'a>>;

/// The images reader of a provider whose transcript records them.
fn image_parser(provider: &str) -> Option<ImageParser> {
    match provider {
        "claude" => Some(claude_images),
        _ => None,
    }
}

/// The images a Claude user message holds: the `image` blocks beside its
/// text, in the person's own record or in the message they typed while a
/// turn ran (a `queued_command` attachment; see `claude_turn`). Claude Code
/// names each paste in `imagePasteIds`, in the order of the blocks, and its
/// text holds `[Image #N]` for it; ids that do not pair one to one with the
/// blocks name none.
fn claude_images(value: &Value) -> Vec<ImageBlock<'_>> {
    let (content, paste_ids) = match value.get("type").and_then(Value::as_str) {
        Some("user") => (
            value.pointer("/message/content"),
            value.get("imagePasteIds"),
        ),
        Some("attachment") => (
            value.pointer("/attachment/prompt"),
            value.pointer("/attachment/imagePasteIds"),
        ),
        _ => return Vec::new(),
    };
    let blocks = content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
        .collect::<Vec<_>>();
    let paste_ids = paste_ids
        .and_then(Value::as_array)
        .filter(|ids| ids.len() == blocks.len())
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_u64().and_then(|id| u32::try_from(id).ok()))
                .collect::<Vec<_>>()
        });
    blocks
        .into_iter()
        .enumerate()
        .map(|(position, block)| {
            let source = block.get("source");
            let field = |name| source.and_then(|source| source.get(name)?.as_str());
            ImageBlock {
                media_type: field("media_type").unwrap_or(""),
                data: (field("type") == Some("base64"))
                    .then(|| field("data"))
                    .flatten(),
                paste_id: paste_ids.as_ref().and_then(|ids| ids[position]),
            }
        })
        .collect()
}

/// What a person attached to the message the record at `record` holds, for
/// the entry a read makes of it.
pub(crate) fn attachments(
    provider: &str,
    value: &Value,
    record: u64,
) -> Vec<ProviderTranscriptAttachment> {
    image_parser(provider)
        .map(|images| images(value))
        .unwrap_or_default()
        .into_iter()
        .take(MAX_MESSAGE_IMAGES)
        .enumerate()
        .map(|(index, image)| {
            let size = image
                .data
                .and_then(|data| image_size(image.media_type, data));
            ProviderTranscriptAttachment::Image(TranscriptImageReference {
                record,
                index: index as u32,
                media_type: image.media_type.to_string(),
                byte_size: image.data.map_or(0, decoded_len),
                width: size.map(|(width, _)| width),
                height: size.map(|(_, height)| height),
                paste_id: image.paste_id,
            })
        })
        .collect()
}

/// The size of base64 `data` decoded.
fn decoded_len(data: &str) -> u64 {
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
    (data.len() as u64 * 3 / 4).saturating_sub(padding.min(2) as u64)
}

/// The bytes of the images a read of `path` referenced in one person's
/// message: the record that starts at byte `record`, read and parsed once
/// for all of them. Refused unless a record starts there and holds a message
/// of the person's. Each referenced image is there in order, or `None` when
/// it is not inline, not of a type a view shows, larger than
/// [`MAX_TRANSCRIPT_IMAGE_BYTES`], or past [`MAX_RECORD_IMAGE_BYTES`] of the
/// ones before it.
pub fn transcript_record_images(
    path: &Path,
    provider: &str,
    record: u64,
) -> Result<Vec<Option<TranscriptImage>>, String> {
    transcript_record_images_within(
        path,
        provider,
        record,
        MAX_TRANSCRIPT_IMAGE_BYTES,
        MAX_RECORD_IMAGE_BYTES,
    )
}

/// [`transcript_record_images`] for a reader with smaller bounds: an image
/// larger than `max_image`, or past `max_total` of the ones before it, is
/// `None`. A phone, whose frames are smaller than a desktop's, reads with its
/// own.
pub fn transcript_record_images_within(
    path: &Path,
    provider: &str,
    record: u64,
    max_image: u64,
    max_total: u64,
) -> Result<Vec<Option<TranscriptImage>>, String> {
    let (Some(images), Some(parse)) = (image_parser(provider), turn_parser(provider)) else {
        return Err("provider transcript images are unsupported".to_string());
    };
    let value = person_record(path, record, parse)?;
    let mut total = 0u64;
    Ok(images(&value)
        .into_iter()
        .take(MAX_MESSAGE_IMAGES)
        .map(|image| {
            let data = image
                .data
                .filter(|_| SHOWN_MEDIA_TYPES.contains(&image.media_type))?;
            let size = decoded_len(data);
            if size > max_image || total + size > max_total {
                return None;
            }
            total += size;
            Some(TranscriptImage {
                mime: image.media_type.to_string(),
                data_b64: data.to_string(),
            })
        })
        .collect())
}

/// The record that starts at byte `record` of `path`, when it is a message
/// of the person's.
fn person_record(path: &Path, record: u64, parse: crate::TurnParser) -> Result<Value, String> {
    let read_error = |error| format!("read provider transcript image: {error}");
    let mut file = TranscriptFile::open(path).map_err(read_error)?;
    if !file.metadata().is_file() {
        return Err("provider transcript is not a regular file".to_string());
    }
    let mut records = file
        .records_from(record.saturating_sub(1))
        .map_err(read_error)?
        .take(MAX_TRANSCRIPT_SOURCE_BYTES + 1);
    // A record starts the transcript or follows a line break.
    if record > 0 {
        let mut before = [0u8];
        records.read_exact(&mut before).map_err(read_error)?;
        if before != *b"\n" {
            return Err("no provider transcript record starts there".to_string());
        }
    }
    let mut line = Vec::new();
    records.read_until(b'\n', &mut line).map_err(read_error)?;
    let value = serde_json::from_slice::<Value>(&line)
        .map_err(|_| "no provider transcript record starts there".to_string())?;
    if !parse(&value).is_some_and(|(role, _)| role == ConversationTurnRole::User) {
        return Err("the record is not the person's message".to_string());
    }
    Ok(value)
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
