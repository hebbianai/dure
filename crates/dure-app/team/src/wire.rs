//! What a document must say, whatever its sender left out.

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Reads a field that a document must state, though what it states may be
/// "none": `null`, or an empty list.
///
/// A decoder reads a missing optional field as none. Where none means the
/// most, a document that leaves the field out would be read as asking for
/// the most:
///
/// - the owner alone, for an agent working for nobody else, a message
///   written for nobody else, or a request that passed through nobody's
///   agents;
/// - everywhere, for what is set for an organization;
/// - nothing, for what is taken away.
///
/// Marked with this, such a field is one a document cannot be read
/// without.
pub(crate) fn stated<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer)
}

/// How many bytes `value` is written in. What cannot be written is larger than
/// any bound.
pub(crate) fn written_bytes<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX / 2, |written| written.len())
}

/// Decodes a document that says what it is under `tag` and carries the
/// rest beside it, with `read`. When what it carries cannot be read, the
/// tag is read on its own: so a document whose tag this build does not
/// know is that type's unknown, and one this build knows as carrying
/// nothing is still what it says, whatever a newer host put beside it.
///
/// A catch-all alone does not do this: it reads an unknown tag, and then
/// fails on what came with it.
pub(crate) fn or_bare<'de, D, T>(
    deserializer: D,
    tag: &str,
    read: impl Fn(&Value) -> Result<T, serde_json::Error>,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
{
    let document = Value::deserialize(deserializer)?;
    let error = match read(&document) {
        Ok(whole) => return Ok(whole),
        Err(error) => error,
    };
    let bare: Value = document
        .get(tag)
        .map(|name| [(tag.to_string(), name.clone())].into_iter().collect())
        .unwrap_or_default();
    // What was wrong with the whole document is what is reported.
    read(&bare).map_err(|_| D::Error::custom(error))
}
