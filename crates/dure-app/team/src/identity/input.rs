//! The bytes a key signs.

/// What one signature covers: a label that says what the signature is for,
/// then each field in a fixed order.
///
/// Every part is written as its length, a big-endian `u32`, and its bytes.
/// So no two lists of fields give the same bytes, and a signature made for
/// one purpose is never one for another.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SigningInput(Vec<u8>);

impl SigningInput {
    pub(super) fn new(purpose: &str) -> Self {
        Self(Vec::new()).bytes(purpose.as_bytes())
    }

    pub(super) fn bytes(mut self, value: &[u8]) -> Self {
        // Not `as u32`: a length cut short would let two inputs read alike.
        let length = u32::try_from(value.len()).expect("a signed field fits a u32");
        self.0.extend_from_slice(&length.to_be_bytes());
        self.0.extend_from_slice(value);
        self
    }

    pub(super) fn text(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_its_length_and_its_bytes() {
        let input = SigningInput::new("ab").text("c").bytes(&[]);
        assert_eq!(input.as_bytes(), b"\0\0\0\x02ab\0\0\0\x01c\0\0\0\0");
    }

    #[test]
    fn moving_a_byte_between_two_fields_changes_the_input() {
        let one = SigningInput::new("p").text("ab").text("c");
        let other = SigningInput::new("p").text("a").text("bc");
        assert_ne!(one, other);
    }
}
