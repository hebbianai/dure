//! Reads the documents a computer answers a phone with: the version first, then
//! the rest. Each names its version in a field of its own.
//!
//! The greeting has a reader of its own (`hello.rs`): both sides read one, and
//! one that is closed without a word means that the phone is refused.

use crate::frame::{self, FrameError};
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use std::io::Read;

/// One kind of document, as this build speaks it.
pub(crate) struct Document {
    /// What it is, in an error's words, after "the".
    pub name: &'static str,
    /// The field its version is in.
    pub field: &'static str,
    pub version: u16,
    /// What an error says of one that can't be read.
    pub unreadable: &'static str,
}

impl Document {
    /// Read one. Another version is refused by name, before the strict read, so
    /// a document of another version asks for an update rather than reading as
    /// broken.
    pub(crate) fn read<T: DeserializeOwned, R: Read>(
        &self,
        reader: &mut R,
        limit: usize,
    ) -> Result<T, DocumentError> {
        let payload = frame::read_bytes(reader, limit)?;
        let found = serde_json::Deserializer::from_slice(&payload)
            .deserialize_map(VersionIn(self.field))
            .map_err(|_| FrameError::Malformed(self.unreadable))?
            .ok_or(FrameError::Malformed("Missing version"))?;
        if found != self.version {
            return Err(DocumentError::UnsupportedVersion {
                document: self.name,
                found,
            });
        }
        Ok(serde_json::from_slice(&payload).map_err(|_| FrameError::Malformed(self.unreadable))?)
    }
}

/// Finds the version in this field. The other fields are passed over, not kept:
/// a document can be megabytes, and another version may hold anything.
struct VersionIn(&'static str);

impl<'de> Visitor<'de> for VersionIn {
    type Value = Option<u16>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a document with a version")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Self::Value, A::Error> {
        let mut version = None;
        while let Some(name) = fields.next_key::<String>()? {
            if name == self.0 {
                version = fields.next_value::<Value>()?.as_u64();
            } else {
                fields.next_value::<IgnoredAny>()?;
            }
        }
        Ok(version.and_then(|version| u16::try_from(version).ok()))
    }
}

/// Why a document was not read.
#[derive(Debug, PartialEq, Eq)]
pub enum DocumentError {
    Frame(FrameError),
    UnsupportedVersion { document: &'static str, found: u16 },
}

impl From<FrameError> for DocumentError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(error) => write!(formatter, "{error}"),
            Self::UnsupportedVersion { document, found } => write!(
                formatter,
                "Can't read version {found} of the {document}. Update Dure on the phone and the computer."
            ),
        }
    }
}

impl std::error::Error for DocumentError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    const NOTE: Document = Document {
        name: "note",
        field: "note_version",
        version: 2,
        unreadable: "Could not read the note",
    };

    #[derive(Debug, PartialEq, Deserialize)]
    struct Note {
        text: String,
    }

    fn read(document: &Value) -> Result<Note, DocumentError> {
        let framed = frame::encode(document, 1024).unwrap();
        NOTE.read(&mut framed.as_slice(), 1024)
    }

    /// A field this build doesn't know is passed over, however deep it goes.
    #[test]
    fn a_field_of_a_later_build_is_passed_over() {
        let deep = format!("{}{}", "[".repeat(500), "]".repeat(500));
        let document = format!(r#"{{"later":{deep},"note_version":2,"text":"hi"}}"#);
        let framed = frame::encode_bytes(document.as_bytes(), 2048).unwrap();
        assert_eq!(
            NOTE.read(&mut framed.as_slice(), 2048),
            Ok(Note { text: "hi".into() })
        );
    }

    /// The version is judged before the rest, so a document of another version
    /// is never called broken.
    #[test]
    fn a_document_is_read_in_its_own_version_only() {
        assert_eq!(
            read(&json!({ "note_version": 2, "text": "hi" })),
            Ok(Note { text: "hi".into() })
        );
        let other = read(&json!({ "note_version": 3, "words": [] })).unwrap_err();
        assert_eq!(
            other.to_string(),
            "Can't read version 3 of the note. Update Dure on the phone and the computer."
        );
        for (document, said) in [
            (json!({ "text": "hi" }), "Missing version"),
            (
                json!({ "note_version": "2", "text": "hi" }),
                "Missing version",
            ),
            (
                json!({ "note_version": 70_000, "text": "hi" }),
                "Missing version",
            ),
            (json!({ "note_version": 2 }), NOTE.unreadable),
            (json!([2]), NOTE.unreadable),
        ] {
            assert_eq!(
                read(&document),
                Err(FrameError::Malformed(said).into()),
                "{document}"
            );
        }
    }
}
