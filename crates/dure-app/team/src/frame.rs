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
use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::identity::Attestation;

/// The most a cursor may hold, in bytes.
pub const MAX_CURSOR_BYTES: usize = 256;

/// A frame a device writes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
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
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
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

/// How each frame is read: as the derive reads it, and only from a JSON
/// object. On its own the derive also takes an array whose first element
/// names the frame, which no peer writes.
#[derive(Deserialize)]
#[serde(
    remote = "ToHost",
    tag = "frame",
    rename_all = "snake_case",
    bound(deserialize = "D: Deserialize<'de>")
)]
enum ToHostFields<D> {
    Query {
        #[serde(default)]
        requires: Vec<String>,
        #[serde(deserialize_with = "object")]
        document: D,
    },
    Command {
        #[serde(default)]
        requires: Vec<String>,
        #[serde(deserialize_with = "object")]
        document: D,
    },
    Attestation(Attestation),
    Watch {
        #[serde(default)]
        requires: Vec<String>,
        #[serde(default)]
        cursor: Option<Cursor>,
    },
    Ping,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(
    remote = "FromHost",
    tag = "frame",
    rename_all = "snake_case",
    bound(deserialize = "D: Deserialize<'de>, R: Deserialize<'de>")
)]
enum FromHostFields<D, R> {
    Open {
        #[serde(default)]
        uses: Option<u64>,
    },
    Refused {
        #[serde(deserialize_with = "object")]
        document: R,
    },
    Answer {
        #[serde(deserialize_with = "object")]
        document: D,
    },
    Reply {
        #[serde(deserialize_with = "object")]
        document: D,
    },
    Watched {
        #[serde(deserialize_with = "object")]
        document: D,
    },
    Quiet {
        cursor: Cursor,
    },
    #[serde(other)]
    Unknown,
}

impl<'de, D: Deserialize<'de>> Deserialize<'de> for ToHost<D> {
    fn deserialize<De: Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        deserializer.deserialize_map(Object(PhantomData))
    }
}

impl<'de, D: Deserialize<'de>, R: Deserialize<'de>> Deserialize<'de> for FromHost<D, R> {
    fn deserialize<De: Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        deserializer.deserialize_map(Object(PhantomData))
    }
}

/// Reads a frame from a map, and from nothing else.
struct Object<T>(PhantomData<T>);

trait FromObject<'de>: Sized {
    fn from_object<M: MapAccess<'de>>(map: M) -> Result<Self, M::Error>;
}

impl<'de, D: Deserialize<'de>> FromObject<'de> for ToHost<D> {
    fn from_object<M: MapAccess<'de>>(map: M) -> Result<Self, M::Error> {
        ToHostFields::deserialize(MapAccessDeserializer::new(map))
    }
}

impl<'de, D: Deserialize<'de>, R: Deserialize<'de>> FromObject<'de> for FromHost<D, R> {
    fn from_object<M: MapAccess<'de>>(map: M) -> Result<Self, M::Error> {
        FromHostFields::deserialize(MapAccessDeserializer::new(map))
    }
}

impl<'de, T: FromObject<'de>> Visitor<'de> for Object<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a frame, which is a JSON object")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
        T::from_object(map)
    }
}

/// Reads a frame's document from a map, and from nothing else: every
/// document of the contract is a JSON object.
fn object<'de, De: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: De,
) -> Result<T, De::Error> {
    deserializer.deserialize_map(Document(PhantomData))
}

struct Document<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for Document<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a document, which is a JSON object")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

/// Every frame has its twin. A variant added to `ToHost` or `FromHost` and
/// not to the twin that reads it would read as `Unknown`; here it does not
/// compile.
#[cfg(test)]
#[allow(dead_code)]
fn twins<D, R>(device: ToHost<D>, host: FromHost<D, R>) -> (ToHostFields<D>, FromHostFields<D, R>) {
    let device = match device {
        ToHost::Query { requires, document } => ToHostFields::Query { requires, document },
        ToHost::Command { requires, document } => ToHostFields::Command { requires, document },
        ToHost::Attestation(attestation) => ToHostFields::Attestation(attestation),
        ToHost::Watch { requires, cursor } => ToHostFields::Watch { requires, cursor },
        ToHost::Ping => ToHostFields::Ping,
        ToHost::Unknown => ToHostFields::Unknown,
    };
    let host = match host {
        FromHost::Open { uses } => FromHostFields::Open { uses },
        FromHost::Refused { document } => FromHostFields::Refused { document },
        FromHost::Answer { document } => FromHostFields::Answer { document },
        FromHost::Reply { document } => FromHostFields::Reply { document },
        FromHost::Watched { document } => FromHostFields::Watched { document },
        FromHost::Quiet { cursor } => FromHostFields::Quiet { cursor },
        FromHost::Unknown => FromHostFields::Unknown,
    };
    (device, host)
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
