//! The frames of a team session (contract 9.2), by the names they carry.
//!
//! A frame is a JSON object that says what it is in `frame`. What a frame's
//! document means is `dure-team`'s; here only the names are read, and the
//! code of a refusal.

use serde_json::{Value, json};

/// A frame as it was read: the bytes exactly as written, and its JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub bytes: Vec<u8>,
    pub value: Value,
}

impl Frame {
    /// A frame from bytes off the wire. Bytes that are not a JSON object are
    /// kept, with a `null` value, so that a script can report what came.
    #[must_use]
    pub fn read(bytes: Vec<u8>) -> Self {
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Self { bytes, value }
    }

    /// A frame to write.
    #[must_use]
    pub fn of(value: Value) -> Self {
        let bytes = serde_json::to_vec(&value).expect("a JSON value serializes");
        Self { bytes, value }
    }

    /// What the frame says it is: `open`, `refused`, `watched`...
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.value.get("frame").and_then(Value::as_str)
    }

    /// The refusal's code, when this is a `refused` frame.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        if self.name() != Some("refused") {
            return None;
        }
        self.value
            .pointer("/document/refused")
            .and_then(Value::as_str)
    }

    /// What the refusal gives as its reason (`why`), when there is one.
    #[must_use]
    pub fn refusal_why(&self) -> Option<&Value> {
        self.refusal()?;
        self.value.pointer("/document/why")
    }
}

/// The host's first frame for a device it took (contract 9.2).
#[must_use]
pub fn open(uses: u64) -> Frame {
    Frame::of(json!({ "frame": "open", "uses": uses }))
}

/// A refusal with the core's serde form: `refused` names the code, `why` says
/// more where the code has more to say.
#[must_use]
pub fn refused(code: &str, why: Option<Value>) -> Frame {
    let document = match why {
        Some(why) => json!({ "refused": code, "why": why }),
        None => json!({ "refused": code }),
    };
    Frame::of(json!({ "frame": "refused", "document": document }))
}

/// A query for what the host speaks (contract 10): needs no feature.
#[must_use]
pub fn hello_query() -> Frame {
    query(&[], json!({ "query": "hello" }))
}

/// A query that relies on `requires`.
#[must_use]
pub fn query(requires: &[&str], document: Value) -> Frame {
    Frame::of(json!({ "frame": "query", "requires": requires, "document": document }))
}

/// The first frame of a watch: from `cursor`, or from nowhere the first time.
#[must_use]
pub fn watch(cursor: Option<&str>) -> Frame {
    let mut frame = json!({ "frame": "watch", "requires": ["watch.v1"] });
    if let Some(cursor) = cursor {
        frame["cursor"] = json!(cursor);
    }
    Frame::of(frame)
}

#[must_use]
pub fn ping() -> Frame {
    Frame::of(json!({ "frame": "ping" }))
}

#[must_use]
pub fn quiet(cursor: &str) -> Frame {
    Frame::of(json!({ "frame": "quiet", "cursor": cursor }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_frame_has_a_refusal_code() {
        let revoked = refused("revoked", Some(json!({ "proof": { "seq": 3 } })));
        assert_eq!(revoked.refusal(), Some("revoked"));
        assert_eq!(
            revoked.refusal_why(),
            Some(&json!({ "proof": { "seq": 3 } }))
        );
        assert_eq!(refused("frozen", None).refusal_why(), None);

        let answer = Frame::of(json!({ "frame": "answer", "document": { "refused": "frozen" } }));
        assert_eq!(answer.refusal(), None);
        assert_eq!(Frame::read(b"refused".to_vec()).refusal(), None);
    }

    #[test]
    fn a_frame_read_is_kept_byte_for_byte() {
        let bytes = b"{ \"frame\" : \"open\",\n \"uses\": 1 }".to_vec();
        let frame = Frame::read(bytes.clone());
        assert_eq!(frame.bytes, bytes);
        assert_eq!(frame.name(), Some("open"));
    }
}
