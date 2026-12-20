//! One reader for the documents a computer answers a phone with. Each names its
//! version in a field of its own.

use crate::frame::{self, FrameError};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::io::Read;

/// One kind of document, as this build speaks it.
pub(crate) struct Document {
    /// What it is, in an error's words.
    pub name: &'static str,
    /// The field its version is in.
    pub field: &'static str,
    pub version: u16,
    /// What an error says of one that can't be read.
    pub unreadable: &'static str,
}

impl Document {
    /// Read one. Another version is refused by name, before the strict read, so
    /// a document of another version says "update one side" rather than
    /// "malformed".
    pub(crate) fn read<T: DeserializeOwned, R: Read>(
        &self,
        reader: &mut R,
        limit: usize,
    ) -> Result<T, DocumentError> {
        let payload = frame::read_bytes(reader, limit)?;
        let fields: Map<String, Value> =
            serde_json::from_slice(&payload).map_err(|_| FrameError::Malformed(self.unreadable))?;
        let found = fields
            .get(self.field)
            .and_then(Value::as_u64)
            .and_then(|version| u16::try_from(version).ok())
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
                "This computer speaks {document} version {found}. Update one side"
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
            "This computer speaks note version 3. Update one side"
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
