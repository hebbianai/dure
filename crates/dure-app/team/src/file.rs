//! Files in a conversation: what the host's adapter received, and what a
//! message carries of it.
//!
//! The bytes are the store's. This crate only ever sees what the adapter
//! that received them says about them, and decides who may add a file, who
//! may fetch one, and how much one member may keep.

use serde::{Deserialize, Serialize};

use crate::conversation::check_line;
use crate::id::{AttachmentId, ClientId, PrincipalId, ResourceId};

/// The largest file, in bytes.
pub const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The longest file name, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// The most files one message carries.
pub const MAX_ATTACHMENTS: usize = 10;
/// The most bytes of a file one part of an upload brings, or one read
/// gives: in base64, well under what one request over a link may be.
pub const MAX_PART_BYTES: usize = 128 * 1024;

/// The longest media type, in bytes.
const MAX_MEDIA_TYPE_BYTES: usize = 127;

/// A file as a message carries it: what it is called, and what the adapter
/// that received its bytes said about them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: AttachmentId,
    /// What its uploader called it: one line, with no path in it.
    pub name: String,
    pub media_type: String,
    pub bytes: u64,
    /// The SHA-256 of its bytes, in lowercase hex. It says what was
    /// received. Nothing is ever found, matched or attached by it.
    pub sha256: String,
}

/// What the adapter that received a file's bytes says about them: how many
/// there are, their hash, and what they are by their own content. Nobody
/// else says it, so this is no document: it cannot be decoded from one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Received {
    pub media_type: String,
    pub bytes: u64,
    pub sha256: String,
}

/// A file received for a conversation, and the message that carries it once
/// one does.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub file: Attachment,
    pub conversation: ResourceId,
    pub uploader: PrincipalId,
    /// The person its bytes count against: the uploader, or the owner of
    /// the agent that uploaded it.
    pub member: PrincipalId,
    pub client_id: ClientId,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<u64>,
}

/// Why a file is not one that is kept. The name is its uploader's word;
/// the rest is the adapter's, and is held to its shape all the same.
pub(crate) fn check_file(name: &str, received: &Received) -> Result<(), &'static str> {
    check_named(name, received.bytes)?;
    if !is_media_type(&received.media_type) {
        return Err("media_type");
    }
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if received.sha256.len() != 64 || !received.sha256.bytes().all(hex) {
        return Err("sha256");
    }
    Ok(())
}

/// Why a file named `name`, of `bytes` bytes, is not one that is kept, as
/// far as its name and size say: what an upload is checked for before its
/// bytes come. The rules check the rest when they come.
pub fn check_named(name: &str, bytes: u64) -> Result<(), &'static str> {
    check_line(name, MAX_FILE_NAME_BYTES)?;
    // No path in it: no folder, and no drive or stream either.
    if name.contains(['/', '\\', ':']) || matches!(name, "." | "..") {
        return Err("path");
    }
    // Nothing in it that is not shown: a name reads as what it is.
    if name.chars().any(is_format) {
        return Err("hidden_character");
    }
    if bytes == 0 {
        return Err("no_bytes");
    }
    if bytes > MAX_FILE_BYTES {
        return Err("too_large");
    }
    Ok(())
}

/// Whether `character` is one that formats text without being shown
/// (Unicode's general category Cf): the marks and overrides that reorder
/// what follows them, the joiners and spaces of no width, the tags. With
/// one in it `gpj.exe` can read as `exe.jpg`.
fn is_format(character: char) -> bool {
    matches!(
        u32::from(character),
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Whether `value` is a media type with no parameters: `type/subtype`, in
/// lowercase.
fn is_media_type(value: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'+' | b'-' | b'_')
            })
    };
    value.len() <= MAX_MEDIA_TYPE_BYTES
        && value
            .split_once('/')
            .is_some_and(|(kind, subtype)| part(kind) && part(subtype))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn received() -> Received {
        Received {
            media_type: "image/png".to_string(),
            bytes: 2_048,
            sha256: "ab".repeat(32),
        }
    }

    #[test]
    fn a_file_name_is_one_line_with_no_path_in_it() {
        let longest = "n".repeat(MAX_FILE_NAME_BYTES);
        for name in [
            "plan.png",
            "notes (final) v2.txt",
            "..hidden",
            longest.as_str(),
        ] {
            assert_eq!(check_file(name, &received()), Ok(()), "{name:?}");
        }
        let too_long = "n".repeat(MAX_FILE_NAME_BYTES + 1);
        for (name, why) in [
            ("", "empty"),
            ("   ", "empty"),
            (too_long.as_str(), "too_long"),
            ("a\u{7}b", "control_character"),
            ("two\nlines", "not_one_line"),
            (" padded", "not_one_line"),
            ("../etc/passwd", "path"),
            ("a/b", "path"),
            ("a\\b", "path"),
            (".", "path"),
            ("..", "path"),
            // A drive, and a stream of another file.
            ("C:plan.png", "path"),
            ("plan.png:hidden", "path"),
            // A name that reads as another: an override that turns what
            // follows around, a mark of direction, an isolate, and a space
            // of no width. A control is refused as in any line.
            ("plan\u{202E}gpj.exe", "hidden_character"),
            ("plan\u{200E}.png", "hidden_character"),
            ("plan\u{2066}.png", "hidden_character"),
            ("pl\u{200B}an.png", "hidden_character"),
            ("plan\u{0007}.png", "control_character"),
        ] {
            assert_eq!(check_file(name, &received()), Err(why), "{name:?}");
        }
    }

    #[test]
    fn what_was_received_is_held_to_its_shape() {
        let with = |change: fn(&mut Received)| {
            let mut received = received();
            change(&mut received);
            check_file("plan.png", &received)
        };
        assert_eq!(with(|file| file.bytes = 1), Ok(()));
        assert_eq!(with(|file| file.bytes = MAX_FILE_BYTES), Ok(()));
        assert_eq!(with(|file| file.bytes = 0), Err("no_bytes"));
        assert_eq!(
            with(|file| file.bytes = MAX_FILE_BYTES + 1),
            Err("too_large")
        );

        for media_type in ["text/plain", "application/vnd.api+json", "x-a/b_c.d"] {
            let mut file = received();
            file.media_type = media_type.to_string();
            assert_eq!(check_file("f", &file), Ok(()), "{media_type}");
        }
        let too_long = format!("a/{}", "b".repeat(MAX_MEDIA_TYPE_BYTES));
        for media_type in [
            "",
            "png",
            "/png",
            "image/",
            "image/png/extra",
            "Image/PNG",
            "text/html; charset=utf-8",
            "text/ html",
            too_long.as_str(),
        ] {
            let mut file = received();
            file.media_type = media_type.to_string();
            assert_eq!(check_file("f", &file), Err("media_type"), "{media_type:?}");
        }

        for sha256 in [
            "".to_string(),
            "ab".repeat(31),
            "ab".repeat(33),
            "AB".repeat(32),
            "zz".repeat(32),
        ] {
            let mut file = received();
            file.sha256 = sha256.clone();
            assert_eq!(check_file("f", &file), Err("sha256"), "{sha256:?}");
        }
    }
}
