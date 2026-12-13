//! The pictures a person attaches to a prompt on the phone (#1749).
//!
//! # How they cross
//!
//! `AgentPromptV2` is `AgentPromptV1` plus one [`PromptImageHeader`] per
//! picture: its type and its length. The pictures follow the greeting as
//! data frames, one per picture in the headers' order ([`write_image`],
//! [`read_image`]), the way `StageSessionFileV1` sends its file. A prompt
//! with no picture stays an `AgentPromptV1`.
//!
//! # Who checks what
//!
//! The phone downsizes and re-encodes a picture before it sends it, and keeps
//! to these limits, so it can say why before anything leaves. That is a
//! courtesy. The computer checks everything again:
//! - the headers: at most [`MAX_PROMPT_IMAGES`], each of a type in
//!   [`PromptImageType`] and at most [`MAX_PROMPT_IMAGE_BYTES`] long
//!   ([`check_headers`]);
//! - each frame: exactly its header's length once decoded, and leading bytes
//!   that show its header's type ([`PromptImageType::sniff`]).
//!
//! It stops at the first picture that fails. A frame is never larger than one
//! picture's limit, so a computer holds at most one picture at a time.
//!
//! # What does not cross
//!
//! A path or a name, either way. The computer chooses where a picture lands
//! and names its file by its place in the prompt and the type it detected
//! (`image-1.jpg`), and answers as it answers `AgentPromptV1`. The greeting
//! keeps no room for names: the longest prompt already fills most of it.

use crate::conversation::{AgentPromptTextError, normalize_agent_prompt};
use crate::frame::{self, FrameError};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// The most pictures one prompt carries: the desktop's per-message limit.
pub const MAX_PROMPT_IMAGES: usize = 5;

/// The longest picture, decoded: the phone's file frame
/// (`session_file::MAX_FILE_BASE64_BYTES`). Five of them stay within the
/// desktop's 50 MiB per message.
pub const MAX_PROMPT_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// One picture's frame: its base64 and the JSON around it.
pub const MAX_PROMPT_IMAGE_FRAME_BYTES: usize =
    (MAX_PROMPT_IMAGE_BYTES as usize).div_ceil(3) * 4 + 1024;

/// The picture types a prompt carries: those every client draws and the
/// computer reads back (`isShownImageFile`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptImageType {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl PromptImageType {
    pub const ALL: [Self; 4] = [Self::Png, Self::Jpeg, Self::Gif, Self::Webp];

    /// The media type a header names it by.
    #[must_use]
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    /// The extension a saved picture of this type gets.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }

    #[must_use]
    pub fn from_media_type(media_type: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.media_type() == media_type)
    }

    /// The type a picture's leading bytes show, if it is one of these.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }
}

/// One picture, as the greeting announces it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptImageHeader {
    /// A [`PromptImageType`]'s media type. A word rather than the enum, so a
    /// newer phone's type is refused with a reason, not a greeting that does
    /// not parse.
    pub media_type: String,
    /// Its length, decoded.
    pub bytes: u64,
}

/// One picture's bytes, sent after the greeting.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PromptImageFrame {
    data_b64: String,
}

/// Why pictures were refused, in words for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptImageError {
    /// No picture, or more than [`MAX_PROMPT_IMAGES`].
    Count { count: usize },
    /// A type outside [`PromptImageType`].
    Type { media_type: String },
    /// Empty, or longer than [`MAX_PROMPT_IMAGE_BYTES`].
    Size { bytes: u64 },
    /// A frame that is not the picture its header announced.
    Mismatch,
    /// The frame could not be read.
    Frame(String),
}

impl std::fmt::Display for PromptImageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Count { count } => write!(
                formatter,
                "A prompt carries 1 to {MAX_PROMPT_IMAGES} pictures, not {count}"
            ),
            Self::Type { media_type } => write!(
                formatter,
                "Pictures can be PNG, JPEG, GIF or WebP, not {media_type:?}"
            ),
            Self::Size { bytes } => write!(
                formatter,
                "Pictures can be up to {} MB each; this one is {bytes} bytes",
                MAX_PROMPT_IMAGE_BYTES / (1024 * 1024)
            ),
            Self::Mismatch => {
                formatter.write_str("A picture is not the type or length its prompt announced")
            }
            Self::Frame(detail) => write!(formatter, "A picture could not be read: {detail}"),
        }
    }
}

impl std::error::Error for PromptImageError {}

/// Check the headers before any picture is read, and name each one's type.
///
/// # Errors
/// When the headers break a limit in this module's header.
pub fn check_headers(
    headers: &[PromptImageHeader],
) -> Result<Vec<PromptImageType>, PromptImageError> {
    if headers.is_empty() || headers.len() > MAX_PROMPT_IMAGES {
        return Err(PromptImageError::Count {
            count: headers.len(),
        });
    }
    headers
        .iter()
        .map(|header| {
            let kind = PromptImageType::from_media_type(&header.media_type).ok_or_else(|| {
                PromptImageError::Type {
                    media_type: header.media_type.clone(),
                }
            })?;
            if header.bytes == 0 || header.bytes > MAX_PROMPT_IMAGE_BYTES {
                return Err(PromptImageError::Size {
                    bytes: header.bytes,
                });
            }
            Ok(kind)
        })
        .collect()
}

/// The person's words beside pictures: what [`normalize_agent_prompt`]
/// accepts, or nothing. A prompt of pictures alone is sent as it is on the
/// desktop.
///
/// # Errors
/// As [`normalize_agent_prompt`], except for empty text.
pub fn normalize_text_beside_images(text: &str) -> Result<String, AgentPromptTextError> {
    match normalize_agent_prompt(text) {
        Err(AgentPromptTextError::Empty) => Ok(String::new()),
        other => other,
    }
}

/// Phone side: send one picture after the greeting.
///
/// # Errors
/// When the picture is over the limit or the stream refuses it.
pub fn write_image(writer: &mut impl Write, bytes: &[u8]) -> Result<(), String> {
    let frame = PromptImageFrame {
        data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    let encoded = frame::encode(&frame, MAX_PROMPT_IMAGE_FRAME_BYTES)
        .map_err(|error: FrameError| error.to_string())?;
    writer
        .write_all(&encoded)
        .and_then(|()| writer.flush())
        .map_err(|error| error.to_string())
}

/// Computer side: read the picture `header` announced, and check that it is
/// that picture: its length, and leading bytes of the announced type.
///
/// # Errors
/// When the frame cannot be read or is not the picture announced.
pub fn read_image(
    reader: &mut impl Read,
    header: &PromptImageHeader,
    kind: PromptImageType,
) -> Result<Vec<u8>, PromptImageError> {
    let frame: PromptImageFrame = frame::read(reader, MAX_PROMPT_IMAGE_FRAME_BYTES)
        .map_err(|error| PromptImageError::Frame(error.to_string()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(frame.data_b64)
        .map_err(|_| PromptImageError::Frame("not base64".to_owned()))?;
    if bytes.len() as u64 != header.bytes || PromptImageType::sniff(&bytes) != Some(kind) {
        return Err(PromptImageError::Mismatch);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0, 0x10, b'J', b'F', b'I', b'F'];
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0";
    const WEBP: &[u8] = b"RIFF\x1a\0\0\0WEBPVP8 ";

    fn header(media_type: &str, bytes: usize) -> PromptImageHeader {
        PromptImageHeader {
            media_type: media_type.to_owned(),
            bytes: bytes as u64,
        }
    }

    #[test]
    fn sniffs_each_type_by_its_leading_bytes() {
        for (bytes, kind) in [
            (PNG, PromptImageType::Png),
            (JPEG, PromptImageType::Jpeg),
            (GIF, PromptImageType::Gif),
            (WEBP, PromptImageType::Webp),
        ] {
            assert_eq!(PromptImageType::sniff(bytes), Some(kind));
            assert_eq!(
                PromptImageType::from_media_type(kind.media_type()),
                Some(kind)
            );
        }
        // HEIC, a RIFF that is not WebP, text and nothing are none of them.
        assert_eq!(PromptImageType::sniff(b"\0\0\0\x18ftypheic\0\0\0\0"), None);
        assert_eq!(PromptImageType::sniff(b"RIFF\x1a\0\0\0WAVEfmt "), None);
        assert_eq!(PromptImageType::sniff(b"GIF8"), None);
        assert_eq!(PromptImageType::sniff(b"#!/bin/sh\n"), None);
        assert_eq!(PromptImageType::sniff(b""), None);
        assert_eq!(PromptImageType::from_media_type("image/heic"), None);
    }

    #[test]
    fn checks_the_headers_against_the_limits() {
        let five = vec![header("image/png", 10); MAX_PROMPT_IMAGES];
        assert_eq!(
            check_headers(&five).unwrap(),
            vec![PromptImageType::Png; MAX_PROMPT_IMAGES]
        );
        let six = vec![header("image/png", 10); MAX_PROMPT_IMAGES + 1];
        assert_eq!(
            check_headers(&six),
            Err(PromptImageError::Count { count: 6 })
        );
        assert_eq!(
            check_headers(&[]),
            Err(PromptImageError::Count { count: 0 })
        );
        assert!(matches!(
            check_headers(&[header("image/heic", 10)]),
            Err(PromptImageError::Type { .. })
        ));
        let limit = MAX_PROMPT_IMAGE_BYTES as usize;
        assert!(check_headers(&[header("image/jpeg", limit)]).is_ok());
        assert_eq!(
            check_headers(&[header("image/jpeg", limit + 1)]),
            Err(PromptImageError::Size {
                bytes: limit as u64 + 1
            })
        );
        assert!(matches!(
            check_headers(&[header("image/jpeg", 0)]),
            Err(PromptImageError::Size { .. })
        ));
    }

    #[test]
    fn a_picture_crosses_as_the_header_announced_it() {
        let mut stream = Vec::new();
        write_image(&mut stream, PNG).unwrap();
        let read = read_image(
            &mut stream.as_slice(),
            &header("image/png", PNG.len()),
            PromptImageType::Png,
        );
        assert_eq!(read.unwrap(), PNG);
    }

    #[test]
    fn refuses_a_picture_that_is_not_the_one_announced() {
        let sent = |bytes: &[u8]| {
            let mut stream = Vec::new();
            write_image(&mut stream, bytes).unwrap();
            stream
        };
        // Another length.
        let stream = sent(PNG);
        assert_eq!(
            read_image(
                &mut stream.as_slice(),
                &header("image/png", PNG.len() + 1),
                PromptImageType::Png
            ),
            Err(PromptImageError::Mismatch)
        );
        // Another type than announced, and no picture at all.
        for bytes in [JPEG, b"#!/bin/sh\nrm -rf /\n".as_slice()] {
            let stream = sent(bytes);
            assert_eq!(
                read_image(
                    &mut stream.as_slice(),
                    &header("image/png", bytes.len()),
                    PromptImageType::Png
                ),
                Err(PromptImageError::Mismatch)
            );
        }
        // A frame over one picture's limit is not read at all.
        let mut oversized = Vec::new();
        let too_long = vec![0_u8; MAX_PROMPT_IMAGE_FRAME_BYTES];
        oversized.extend_from_slice(&(too_long.len() as u32).to_be_bytes());
        oversized.extend_from_slice(&too_long);
        assert!(matches!(
            read_image(
                &mut oversized.as_slice(),
                &header("image/png", 10),
                PromptImageType::Png
            ),
            Err(PromptImageError::Frame(_))
        ));
    }

    #[test]
    fn words_may_be_left_out_beside_pictures() {
        assert_eq!(normalize_text_beside_images("").unwrap(), "");
        assert_eq!(normalize_text_beside_images(" \n ").unwrap(), "");
        assert_eq!(normalize_text_beside_images("Look\r\n").unwrap(), "Look\n");
        assert_eq!(
            normalize_text_beside_images("\u{7}"),
            Err(AgentPromptTextError::ControlCharacter)
        );
    }
}
