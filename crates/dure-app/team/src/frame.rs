//! The frames of a session with an organization's host (contract D0, 9.2).
//!
//! Every frame after the hello's acknowledgement is a JSON object that names
//! itself in `frame`. It has fields of its own, or carries one document of
//! this crate as `document`. The transport moves frames as bytes with a
//! bound, and both ends read and write them with these types, so a host and
//! a device can never disagree on what a frame says.
//!
//! The frames are generic over the document they carry. Each end reads a
//! document as the type the exchange expects there, or as a
//! [`serde_json::Value`] when it only passes the document on.
//!
//! The join's own frames (`commit`, `challenge`, `request`, `joined`) are
//! not here. They belong to the join and carry no document.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::identity::Attestation;

/// The most a cursor may hold, in bytes.
pub const MAX_CURSOR_BYTES: usize = 256;

/// A frame a device writes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum ToHost<D> {
    /// One question: a core `Query`.
    Query {
        /// The features the question relies on, by name.
        #[serde(default)]
        requires: Vec<String>,
        document: D,
    },
    /// One change: a core `Command`. The attestation that follows signs
    /// this frame's bytes as they were sent, `requires` included.
    Command {
        #[serde(default)]
        requires: Vec<String>,
        document: D,
    },
    /// The device's word that it sent the command before it (section 7).
    Attestation(Attestation),
    /// The start of a watch, from where an earlier frame left it. A first
    /// watch has no cursor.
    Watch {
        #[serde(default)]
        requires: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<Cursor>,
    },
    /// That the watcher is still there.
    Ping,
    /// A frame this build does not know. It is never written.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// A frame a host writes.
///
/// `D` is what an answer, a reply or a watched frame carries, and `R` what a
/// refusal does: a reader that expects either reads both with one type.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum FromHost<D, R> {
    /// The host's first frame.
    Open {
        /// How many hellos the host has counted for this device's key
        /// (3.2). A session an invite opened has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uses: Option<u64>,
    },
    /// The host refuses, with a core `Refusal`. The session ends.
    Refused { document: R },
    /// The answer to a question: a core `Answer`.
    Answer { document: D },
    /// The outcome of a change: a core `Reply`.
    Reply { document: D },
    /// What a watcher may see since its cursor.
    Watched { document: D },
    /// Nothing the watcher may see happened. It carries a newer cursor.
    Quiet { cursor: Cursor },
    /// A frame this build does not know. A watcher passes it over; anywhere
    /// else it ends the exchange. It is never written.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// Where a watch goes on from: text only the host can make or read. The
/// device keeps it and gives it back, and learns nothing from it.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cursor(String);

impl Cursor {
    /// # Errors
    /// When the text is empty or longer than [`MAX_CURSOR_BYTES`].
    pub fn new(text: impl Into<String>) -> Result<Self, NotACursor> {
        let text = text.into();
        if text.is_empty() || text.len() > MAX_CURSOR_BYTES {
            return Err(NotACursor);
        }
        Ok(Self(text))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Cursor {
    type Error = NotACursor;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::new(text)
    }
}

impl From<Cursor> for String {
    fn from(cursor: Cursor) -> Self {
        cursor.0
    }
}

/// The length only: a cursor is the host's, and has no place in a log.
impl fmt::Debug for Cursor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Cursor({} bytes)", self.0.len())
    }
}

/// The text is not a cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotACursor;

impl fmt::Display for NotACursor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a cursor holds 1 to {MAX_CURSOR_BYTES} bytes of text"
        )
    }
}

impl std::error::Error for NotACursor {}
