//! What a document must say, whatever its sender left out.

use serde::{Deserialize, Deserializer};

/// Reads a field that a document must state, though what it states may be
/// "none": `null`, or an empty list.
///
/// A decoder reads a missing optional field as none. Where none means "the
/// owner alone" (an agent working for nobody else, a message written for
/// nobody else, a request that passed through nobody's agents), a document
/// that leaves the field out would be read as claiming the most. Marked
/// with this, such a field is one a document cannot be read without.
pub(crate) fn stated<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer)
}
