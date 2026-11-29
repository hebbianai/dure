//! The pixel size an image's header names, read from the first bytes of its
//! base64 text, so a view can reserve an image's place before its bytes
//! arrive. Only the header is decoded.

/// How far into an image its size is looked for: a JPEG names it after its
/// metadata segments, which a screenshot keeps short.
const HEADER_BYTES: usize = 128 * 1024;

/// The width and height the header of base64 `data`, an image of
/// `media_type`, names; `None` when it names none within [`HEADER_BYTES`].
pub(crate) fn image_size(media_type: &str, data: &str) -> Option<(u32, u32)> {
    let bytes = decoded_prefix(data, HEADER_BYTES);
    match media_type {
        "image/png" => png(&bytes),
        "image/gif" => gif(&bytes),
        "image/webp" => webp(&bytes),
        "image/jpeg" => jpeg(&bytes),
        _ => None,
    }
    .filter(|(width, height)| *width > 0 && *height > 0)
}

/// The first bytes base64 `data` decodes to, at most `max_bytes`; it stops
/// at padding or anything outside the alphabet.
fn decoded_prefix(data: &str, max_bytes: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(max_bytes.min(data.len() / 4 * 3));
    let (mut buffer, mut bits) = (0u32, 0u32);
    for character in data.bytes() {
        let value = match character {
            b'A'..=b'Z' => character - b'A',
            b'a'..=b'z' => character - b'a' + 26,
            b'0'..=b'9' => character - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => break,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
            if bytes.len() >= max_bytes {
                break;
            }
        }
    }
    bytes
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
    let field = bytes.get(at..at + 3)?;
    Some(u32::from(field[0]) | u32::from(field[1]) << 8 | u32::from(field[2]) << 16)
}

/// The signature, then the IHDR chunk's width and height.
fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    (bytes.get(..8)? == b"\x89PNG\r\n\x1a\n" && bytes.get(12..16)? == b"IHDR")
        .then(|| Some((be32(bytes, 16)?, be32(bytes, 20)?)))
        .flatten()
}

/// The logical screen's width and height.
fn gif(bytes: &[u8]) -> Option<(u32, u32)> {
    bytes
        .starts_with(b"GIF")
        .then(|| Some((le16(bytes, 6)?, le16(bytes, 8)?)))
        .flatten()
}

/// The first chunk of the RIFF container: lossy, lossless or extended.
fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    match bytes.get(12..16)? {
        b"VP8 " => Some((le16(bytes, 26)? & 0x3fff, le16(bytes, 28)? & 0x3fff)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((le24(bytes, 24)? + 1, le24(bytes, 27)? + 1)),
        _ => None,
    }
}

/// The first start-of-frame segment's height and width, past the segments
/// before it.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != [0xff, 0xd8] {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            // Fill before a marker.
            0xff => at += 1,
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => at += 2,
            // Every start of frame but the tables that share its range.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some((be16(bytes, at + 7)?, be16(bytes, at + 5)?));
            }
            _ => at += 2 + be16(bytes, at + 2)? as usize,
        }
    }
}

#[cfg(test)]
#[path = "image_size_tests.rs"]
mod tests;
