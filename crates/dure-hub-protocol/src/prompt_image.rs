//! The pictures a person attaches to a prompt on the phone (#1749).
//!
//! # How they cross
//!
//! `AgentPromptV2` is `AgentPromptV1` plus one [`PromptImageHeader`] per
//! picture: its type and its length. The pictures follow the greeting as raw
//! byte frames ([`crate::frame::encode_bytes`]), one per picture in the
//! headers' order ([`write_image`], [`read_image`]). A prompt with no picture
//! stays an `AgentPromptV1`.
//!
//! # Who checks what
//!
//! The phone downsizes and re-encodes a picture before it sends it, and keeps
//! to these limits, so it can say why before anything leaves. That is a
//! courtesy. The computer checks everything again:
//! - the headers' bounds: at most [`MAX_PROMPT_IMAGES`], each at most
//!   [`MAX_PROMPT_IMAGE_BYTES`] long, with a media type of at most
//!   [`MAX_MEDIA_TYPE_BYTES`] ASCII bytes ([`check_bounds`]). No phone sends
//!   more, so headers past them are refused before a picture is read;
//! - their types: each in [`PromptImageType`] ([`check_types`]);
//! - each frame: no longer than its header said, exactly that long, leading
//!   bytes that show its header's type ([`PromptImageType::sniff`]), and
//!   dimensions within [`MAX_PROMPT_IMAGE_PIXELS`]
//!   ([`PromptImageType::dimensions`]).
//!
//! A refusal after the bounds reads the remaining pictures off without
//! keeping them ([`skip_image`]), so a phone still sending hears it, unless
//! the frames can no longer be followed: one longer than its header said, or
//! an upload that stopped. A computer holds at most one picture at a time.
//!
//! # What does not cross
//!
//! A path or a name, either way. The computer chooses where a picture lands
//! and names its file by its place in the prompt and the type it detected
//! (`0-image.jpg`), and answers as it answers `AgentPromptV1`. The greeting
//! keeps no room for names: the longest prompt already fills most of it.

use crate::conversation::{AgentPromptTextError, normalize_agent_prompt};
use crate::frame::{self, FrameError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// The most pictures one prompt carries: the desktop's per-message limit.
pub const MAX_PROMPT_IMAGES: usize = 5;

/// The longest picture: the phone's file frame (`session_file`). Five of them
/// stay within the desktop's 50 MiB per message.
pub const MAX_PROMPT_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// The most pixels the canvas a picture is drawn into may have: a
/// 40-megapixel photo, more than any phone sends once downsized. It bounds
/// what decoding one frame costs, however small the file. The frames of an
/// animated picture are drawn into that one canvas: a GIF frame past its
/// declared screen widens the canvas, so it counts
/// ([`PromptImageType::dimensions`]); PNG and WebP frames must lie within it.
pub const MAX_PROMPT_IMAGE_PIXELS: u64 = 40_000_000;

/// The longest media type a header may name, in ASCII bytes.
pub const MAX_MEDIA_TYPE_BYTES: usize = 32;

const _: () = assert!(MAX_PROMPT_IMAGE_BYTES <= u32::MAX as u64);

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

    /// The width and height of the canvas a picture is drawn into, read from
    /// its headers without decoding it. For a GIF that is its screen widened
    /// to every frame, as decoders widen it. `None` when the header does not
    /// state them where this type keeps them.
    #[must_use]
    pub fn dimensions(self, bytes: &[u8]) -> Option<(u32, u32)> {
        match self {
            // The IHDR chunk comes first, its width and height big-endian.
            Self::Png => (bytes.get(12..16)? == b"IHDR")
                .then(|| Some((be32(bytes, 16)?, be32(bytes, 20)?)))
                .flatten(),
            Self::Gif => gif_dimensions(bytes),
            Self::Jpeg => jpeg_dimensions(bytes),
            Self::Webp => webp_dimensions(bytes),
        }
    }
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        bytes.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        bytes.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn le24(bytes: &[u8], at: usize) -> Option<u32> {
    let three = bytes.get(at..at + 3)?;
    Some(u32::from_le_bytes([three[0], three[1], three[2], 0]))
}

/// The logical screen (little-endian, after the signature), widened to the
/// extent of every frame's image descriptor, walking the blocks from the
/// start. A walk that runs out of bytes or meets an unknown block ends there,
/// as a decoder's does.
fn gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let (mut width, mut height) = (le16(bytes, 6)?, le16(bytes, 8)?);
    let mut at = 13 + color_table(*bytes.get(10)?);
    // Skip a run of sub-blocks: each its size, then that many bytes, until a
    // size of zero.
    let sub_blocks = |mut at: usize| -> Option<usize> {
        loop {
            let size = usize::from(*bytes.get(at)?);
            at += 1 + size;
            if size == 0 {
                return Some(at);
            }
        }
    };
    loop {
        match bytes.get(at) {
            // An extension: its label, then sub-blocks.
            Some(0x21) => match sub_blocks(at + 2) {
                Some(next) => at = next,
                None => break,
            },
            // An image: its place and size, its color table, the LZW code
            // size, then sub-blocks.
            Some(0x2c) => {
                let (Some(left), Some(top), Some(frame_width), Some(frame_height), Some(&packed)) = (
                    le16(bytes, at + 1),
                    le16(bytes, at + 3),
                    le16(bytes, at + 5),
                    le16(bytes, at + 7),
                    bytes.get(at + 9),
                ) else {
                    break;
                };
                width = width.max(left + frame_width);
                height = height.max(top + frame_height);
                match sub_blocks(at + 10 + color_table(packed) + 1) {
                    Some(next) => at = next,
                    None => break,
                }
            }
            _ => break,
        }
    }
    Some((width, height))
}

/// The bytes of the color table a GIF's packed field announces.
fn color_table(packed: u8) -> usize {
    if packed & 0x80 == 0 {
        0
    } else {
        3 << ((packed & 0x07) + 1)
    }
}

/// The first start-of-frame segment's size, walking the segments from the
/// start of the picture.
fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        while *bytes.get(at)? == 0xff {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        match marker {
            // Markers that stand alone.
            0x01 | 0xd0..=0xd8 => {}
            // The end, or the image data, before any frame header.
            0xd9 | 0xda => return None,
            // A start of frame (not a table or arithmetic-coding segment):
            // length, precision, height, width.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some((be16(bytes, at + 5)?, be16(bytes, at + 3)?));
            }
            _ => {
                let length = usize::try_from(be16(bytes, at)?).ok()?;
                if length < 2 {
                    return None;
                }
                at += length;
            }
        }
    }
}

/// The canvas of a WebP's first chunk: lossy (`VP8 `), lossless (`VP8L`) or
/// extended (`VP8X`).
fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes.get(12..16)? {
        b"VP8 " if bytes.get(23..26)? == [0x9d, 0x01, 0x2a] => {
            Some((le16(bytes, 26)? & 0x3fff, le16(bytes, 28)? & 0x3fff))
        }
        b"VP8L" if *bytes.get(20)? == 0x2f => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((le24(bytes, 24)? + 1, le24(bytes, 27)? + 1)),
        _ => None,
    }
}

/// One picture, as the greeting announces it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptImageHeader {
    /// A [`PromptImageType`]'s media type. A word rather than the enum, so a
    /// newer phone's type is refused with a reason, not a greeting that does
    /// not parse.
    pub media_type: String,
    /// Its length in bytes.
    pub bytes: u64,
}

/// Why pictures were refused, in words for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptImageError {
    /// No picture, or more than [`MAX_PROMPT_IMAGES`].
    Count { count: usize },
    /// A media type longer than [`MAX_MEDIA_TYPE_BYTES`] or not ASCII.
    MediaType,
    /// Empty, or longer than [`MAX_PROMPT_IMAGE_BYTES`].
    Size { bytes: u64 },
    /// A type outside [`PromptImageType`].
    Type { media_type: String },
    /// A frame longer than its header said: what follows cannot be read.
    Length,
    /// A frame that is not the picture its header announced.
    Mismatch,
    /// A picture whose header states no size this computer can read.
    Unreadable,
    /// A picture past [`MAX_PROMPT_IMAGE_PIXELS`].
    Pixels { width: u32, height: u32 },
    /// The phone's upload stopped or stalled before a picture was read: its
    /// link, not its picture.
    Stopped(&'static str),
}

impl PromptImageError {
    /// The phone's link failed, not what it sent: asking again may work.
    #[must_use]
    pub fn is_link(&self) -> bool {
        matches!(self, Self::Stopped(_))
    }

    /// The frame was read whole, so the pictures after it can still be read
    /// off.
    #[must_use]
    pub fn leaves_the_stream_in_step(&self) -> bool {
        matches!(
            self,
            Self::Mismatch | Self::Unreadable | Self::Pixels { .. }
        )
    }

    fn from_frame(error: FrameError) -> Self {
        match error {
            FrameError::OutOfRange { .. } | FrameError::Malformed(_) => Self::Length,
            FrameError::TimedOut => Self::Stopped("the phone stopped sending in time"),
            FrameError::Closed | FrameError::Truncated(_) => {
                Self::Stopped("the phone's upload ended before the pictures did")
            }
        }
    }
}

impl std::fmt::Display for PromptImageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Count { count } => write!(
                formatter,
                "A prompt carries 1 to {MAX_PROMPT_IMAGES} pictures, not {count}"
            ),
            Self::MediaType => formatter.write_str("A picture's type is not a media type"),
            Self::Size { bytes } => write!(
                formatter,
                "Pictures can be up to {} MB each; this one is {bytes} bytes",
                MAX_PROMPT_IMAGE_BYTES / (1024 * 1024)
            ),
            Self::Type { media_type } => write!(
                formatter,
                "Pictures can be PNG, JPEG, GIF or WebP, not {media_type:?}"
            ),
            Self::Length => formatter.write_str("A picture is longer than its prompt announced"),
            Self::Mismatch => {
                formatter.write_str("A picture is not the type or length its prompt announced")
            }
            Self::Unreadable => formatter.write_str("A picture does not say how large it is"),
            Self::Pixels { width, height } => write!(
                formatter,
                "Pictures can have up to {} megapixels; this one is {width}×{height}",
                MAX_PROMPT_IMAGE_PIXELS / 1_000_000
            ),
            Self::Stopped(detail) => write!(formatter, "The pictures could not be read: {detail}"),
        }
    }
}

impl std::error::Error for PromptImageError {}

/// Check the headers' count, lengths and media types' size: what bounds the
/// pictures that follow them.
///
/// # Errors
/// When there is no picture or more than [`MAX_PROMPT_IMAGES`], one is empty
/// or longer than [`MAX_PROMPT_IMAGE_BYTES`], or a media type is longer than
/// [`MAX_MEDIA_TYPE_BYTES`] or not ASCII.
pub fn check_bounds(headers: &[PromptImageHeader]) -> Result<(), PromptImageError> {
    if headers.is_empty() || headers.len() > MAX_PROMPT_IMAGES {
        return Err(PromptImageError::Count {
            count: headers.len(),
        });
    }
    for header in headers {
        if header.media_type.len() > MAX_MEDIA_TYPE_BYTES || !header.media_type.is_ascii() {
            return Err(PromptImageError::MediaType);
        }
        if header.bytes == 0 || header.bytes > MAX_PROMPT_IMAGE_BYTES {
            return Err(PromptImageError::Size {
                bytes: header.bytes,
            });
        }
    }
    Ok(())
}

/// Name each header's type.
///
/// # Errors
/// When a type is not one of [`PromptImageType`].
pub fn check_types(
    headers: &[PromptImageHeader],
) -> Result<Vec<PromptImageType>, PromptImageError> {
    headers
        .iter()
        .map(|header| {
            PromptImageType::from_media_type(&header.media_type).ok_or_else(|| {
                PromptImageError::Type {
                    media_type: header.media_type.clone(),
                }
            })
        })
        .collect()
}

/// Both checks a phone keeps to before it sends: [`check_bounds`], then
/// [`check_types`].
///
/// # Errors
/// As either.
pub fn check_headers(
    headers: &[PromptImageHeader],
) -> Result<Vec<PromptImageType>, PromptImageError> {
    check_bounds(headers)?;
    check_types(headers)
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

/// Phone side: send one picture after the greeting, as a raw byte frame.
///
/// # Errors
/// When the picture is empty or over the limit, or the stream refuses it.
pub fn write_image(writer: &mut impl Write, bytes: &[u8]) -> Result<(), String> {
    let limit = usize::try_from(MAX_PROMPT_IMAGE_BYTES).map_err(|error| error.to_string())?;
    let framed = frame::encode_bytes(bytes, limit).map_err(|error| error.to_string())?;
    writer
        .write_all(&framed)
        .and_then(|()| writer.flush())
        .map_err(|error| error.to_string())
}

/// Check that `bytes` are the picture `header` announced: exactly that long,
/// leading bytes of the announced type, and a size in pixels its header
/// states, within [`MAX_PROMPT_IMAGE_PIXELS`]. The computer checks each frame
/// with it ([`read_image`]); a phone checks each picture with it before
/// sending, so one the computer would refuse never leaves.
///
/// # Errors
/// [`PromptImageError::Mismatch`], [`PromptImageError::Unreadable`] or
/// [`PromptImageError::Pixels`].
pub fn check_image(
    bytes: &[u8],
    header: &PromptImageHeader,
    kind: PromptImageType,
) -> Result<(), PromptImageError> {
    if bytes.len() as u64 != header.bytes || PromptImageType::sniff(bytes) != Some(kind) {
        return Err(PromptImageError::Mismatch);
    }
    let (width, height) = kind
        .dimensions(bytes)
        .filter(|(width, height)| *width > 0 && *height > 0)
        .ok_or(PromptImageError::Unreadable)?;
    if u64::from(width) * u64::from(height) > MAX_PROMPT_IMAGE_PIXELS {
        return Err(PromptImageError::Pixels { width, height });
    }
    Ok(())
}

/// Computer side: read the picture `header` announced, no longer than
/// announced, and check that it is that picture ([`check_image`]).
///
/// # Errors
/// When the frame cannot be read or is not the picture announced.
pub fn read_image(
    reader: &mut impl Read,
    header: &PromptImageHeader,
    kind: PromptImageType,
) -> Result<Vec<u8>, PromptImageError> {
    let limit = usize::try_from(header.bytes).map_err(|_| PromptImageError::Length)?;
    let bytes = frame::read_bytes(reader, limit).map_err(PromptImageError::from_frame)?;
    check_image(&bytes, header, kind)?;
    Ok(bytes)
}

/// Computer side: read past the picture `header` announced without keeping
/// it, so a refusal is heard by a phone that is still sending. Nothing is
/// held: the frame streams through.
///
/// # Errors
/// When the frame is longer than announced, or the stream stops.
pub fn skip_image(
    reader: &mut impl Read,
    header: &PromptImageHeader,
) -> Result<(), PromptImageError> {
    const ENDED: &str = "the phone's upload ended before the pictures did";
    let mut prefix = [0_u8; 4];
    reader
        .read_exact(&mut prefix)
        .map_err(|_| PromptImageError::Stopped(ENDED))?;
    let length = u64::from(u32::from_be_bytes(prefix));
    if length == 0 || length > header.bytes {
        return Err(PromptImageError::Length);
    }
    let skipped = std::io::copy(&mut reader.take(length), &mut std::io::sink())
        .map_err(|_| PromptImageError::Stopped("the phone stopped sending in time"))?;
    if skipped == length {
        Ok(())
    } else {
        Err(PromptImageError::Stopped(ENDED))
    }
}

/// Pictures a test can send: each a valid header of its type and size.
#[cfg(any(test, feature = "test-pictures"))]
pub mod test_pictures {
    /// A PNG `width`×`height` header.
    #[must_use]
    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    /// A JPEG with an APP0 segment, then a baseline frame `width`×`height`.
    #[must_use]
    pub fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
        bytes.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        bytes.extend_from_slice(&[0xff, 0xc0, 0, 17, 8]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        bytes
    }

    /// A GIF's header with a `width`×`height` screen.
    #[must_use]
    pub fn gif(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0]);
        bytes
    }

    /// An extended WebP (`VP8X`) with a `width`×`height` canvas.
    #[must_use]
    pub fn webp(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        bytes.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        bytes.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::test_pictures::{gif, jpeg, png, webp};
    use super::*;

    fn header(media_type: &str, bytes: usize) -> PromptImageHeader {
        PromptImageHeader {
            media_type: media_type.to_owned(),
            bytes: bytes as u64,
        }
    }

    /// A GIF screen with a 4-color global table, and a comment extension.
    fn gif_with_color_table(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(&[0x81, 0, 0]);
        bytes.extend_from_slice(&[0; 12]);
        bytes.extend_from_slice(&[0x21, 0xfe, 3, b'h', b'i', b'!', 0]);
        bytes
    }

    /// One GIF frame at `left`,`top`, `width`×`height`, with a local color
    /// table and one data sub-block.
    fn gif_frame(left: u16, top: u16, width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0x21, 0xf9, 4, 0, 10, 0, 0, 0, 0x2c];
        for value in [left, top, width, height] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 2, 2, 0x4c, 0x01, 0]);
        bytes
    }

    fn sent(pictures: &[&[u8]]) -> Vec<u8> {
        let mut stream = Vec::new();
        for picture in pictures {
            write_image(&mut stream, picture).unwrap();
        }
        stream
    }

    #[test]
    fn sniffs_each_type_by_its_leading_bytes() {
        for (bytes, kind) in [
            (png(1, 1), PromptImageType::Png),
            (jpeg(1, 1), PromptImageType::Jpeg),
            (gif(1, 1), PromptImageType::Gif),
            (webp(1, 1), PromptImageType::Webp),
        ] {
            assert_eq!(PromptImageType::sniff(&bytes), Some(kind));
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
    fn reads_each_types_size_from_its_header() {
        assert_eq!(
            PromptImageType::Png.dimensions(&png(4032, 3024)),
            Some((4032, 3024))
        );
        assert_eq!(
            PromptImageType::Jpeg.dimensions(&jpeg(1920, 1080)),
            Some((1920, 1080))
        );
        assert_eq!(
            PromptImageType::Gif.dimensions(&gif(320, 240)),
            Some((320, 240))
        );
        // Frames within the screen leave it; one past it widens it, as a
        // decoder widens the canvas it draws into.
        let mut animated = gif_with_color_table(320, 240);
        for _ in 0..3 {
            animated.extend_from_slice(&gif_frame(10, 10, 300, 200));
        }
        animated.push(0x3b);
        assert_eq!(PromptImageType::Gif.dimensions(&animated), Some((320, 240)));
        let mut widened = gif(1, 1);
        widened.extend_from_slice(&gif_frame(0, 0, 60_000, 50_000));
        assert_eq!(
            PromptImageType::Gif.dimensions(&widened),
            Some((60_000, 50_000))
        );
        assert_eq!(
            PromptImageType::Webp.dimensions(&webp(2048, 1536)),
            Some((2048, 1536))
        );
        let mut lossy = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        lossy.extend_from_slice(&[0x00, 0x04, 0x00, 0x03]);
        assert_eq!(PromptImageType::Webp.dimensions(&lossy), Some((1024, 768)));
        let mut lossless = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        lossless.extend_from_slice(&(639_u32 | (479 << 14)).to_le_bytes());
        assert_eq!(
            PromptImageType::Webp.dimensions(&lossless),
            Some((640, 480))
        );
        // A header cut short; a JPEG whose image starts before any frame.
        assert_eq!(PromptImageType::Png.dimensions(&png(1, 1)[..18]), None);
        assert_eq!(
            PromptImageType::Jpeg.dimensions(&[0xff, 0xd8, 0xff, 0xda, 0, 2]),
            None
        );
    }

    #[test]
    fn checks_the_headers_bounds_and_types() {
        let five = vec![header("image/png", 10); MAX_PROMPT_IMAGES];
        assert_eq!(
            check_headers(&five).unwrap(),
            vec![PromptImageType::Png; MAX_PROMPT_IMAGES]
        );
        let six = vec![header("image/png", 10); MAX_PROMPT_IMAGES + 1];
        assert_eq!(
            check_bounds(&six),
            Err(PromptImageError::Count { count: 6 })
        );
        assert_eq!(check_bounds(&[]), Err(PromptImageError::Count { count: 0 }));
        let limit = MAX_PROMPT_IMAGE_BYTES as usize;
        assert!(check_bounds(&[header("image/jpeg", limit)]).is_ok());
        assert_eq!(
            check_bounds(&[header("image/jpeg", limit + 1)]),
            Err(PromptImageError::Size {
                bytes: limit as u64 + 1
            })
        );
        assert!(matches!(
            check_bounds(&[header("image/jpeg", 0)]),
            Err(PromptImageError::Size { .. })
        ));
        // A media type is short ASCII; an unknown one is a type refusal.
        assert_eq!(
            check_bounds(&[header(&"x".repeat(MAX_MEDIA_TYPE_BYTES + 1), 10)]),
            Err(PromptImageError::MediaType)
        );
        assert_eq!(
            check_bounds(&[header("image/pñg", 10)]),
            Err(PromptImageError::MediaType)
        );
        let unknown = [header("image/avif", 10)];
        assert!(check_bounds(&unknown).is_ok());
        assert!(matches!(
            check_types(&unknown),
            Err(PromptImageError::Type { .. })
        ));
    }

    #[test]
    fn a_picture_crosses_as_raw_bytes_as_the_header_announced_it() {
        let picture = png(800, 600);
        let stream = sent(&[&picture]);
        // A length prefix and the bytes themselves: no encoding around them.
        assert_eq!(stream.len(), 4 + picture.len());
        let read = read_image(
            &mut stream.as_slice(),
            &header("image/png", picture.len()),
            PromptImageType::Png,
        );
        assert_eq!(read.unwrap(), picture);
    }

    #[test]
    fn refuses_a_picture_that_is_not_the_one_announced() {
        let picture = png(10, 10);
        // Shorter than announced; another type; no picture at all.
        for (bytes, announced) in [
            (picture.clone(), picture.len() + 1),
            (jpeg(10, 10), jpeg(10, 10).len()),
            (b"#!/bin/sh\nrm -rf /\n".to_vec(), 19),
        ] {
            let stream = sent(&[&bytes]);
            assert_eq!(
                read_image(
                    &mut stream.as_slice(),
                    &header("image/png", announced),
                    PromptImageType::Png
                ),
                Err(PromptImageError::Mismatch)
            );
        }
        // Longer than announced is not read at all.
        let stream = sent(&[&picture]);
        assert_eq!(
            read_image(
                &mut stream.as_slice(),
                &header("image/png", picture.len() - 1),
                PromptImageType::Png
            ),
            Err(PromptImageError::Length)
        );
    }

    #[test]
    fn refuses_a_picture_past_the_pixel_cap_or_of_no_size() {
        for (picture, kind, media_type) in [
            (png(50_000, 50_000), PromptImageType::Png, "image/png"),
            (webp(10_000, 5_000), PromptImageType::Webp, "image/webp"),
            (
                [gif(1, 1), gif_frame(0, 0, 60_000, 50_000)].concat(),
                PromptImageType::Gif,
                "image/gif",
            ),
        ] {
            let stream = sent(&[&picture]);
            assert!(matches!(
                read_image(
                    &mut stream.as_slice(),
                    &header(media_type, picture.len()),
                    kind
                ),
                Err(PromptImageError::Pixels { .. })
            ));
        }
        let empty = png(0, 0);
        let stream = sent(&[&empty]);
        assert_eq!(
            read_image(
                &mut stream.as_slice(),
                &header("image/png", empty.len()),
                PromptImageType::Png
            ),
            Err(PromptImageError::Unreadable)
        );
    }

    /// A stopped upload is the link, not the picture.
    #[test]
    fn a_stream_that_stops_is_told_apart() {
        let picture = png(10, 10);
        let stream = sent(&[&picture]);
        let error = read_image(
            &mut &stream[..stream.len() - 3],
            &header("image/png", picture.len()),
            PromptImageType::Png,
        )
        .unwrap_err();
        assert!(error.is_link(), "{error:?}");
        assert!(!PromptImageError::Mismatch.is_link());
        assert!(PromptImageError::Mismatch.leaves_the_stream_in_step());
        assert!(!PromptImageError::Length.leaves_the_stream_in_step());
    }

    /// A refused picture is read past whole, and the next is read as sent.
    #[test]
    fn skips_a_picture_without_keeping_it() {
        let first = jpeg(10, 10);
        let second = png(10, 10);
        let stream = sent(&[&first, &second]);
        let mut reader = stream.as_slice();
        skip_image(&mut reader, &header("image/avif", first.len())).unwrap();
        assert_eq!(
            read_image(
                &mut reader,
                &header("image/png", second.len()),
                PromptImageType::Png
            )
            .unwrap(),
            second
        );
        assert!(reader.is_empty());
        // Longer than announced, or cut short, cannot be skipped.
        let stream = sent(&[&first]);
        assert_eq!(
            skip_image(
                &mut stream.as_slice(),
                &header("image/jpeg", first.len() - 1)
            ),
            Err(PromptImageError::Length)
        );
        assert!(
            skip_image(&mut &stream[..6], &header("image/jpeg", first.len()))
                .unwrap_err()
                .is_link()
        );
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
