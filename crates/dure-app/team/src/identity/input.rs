//! The bytes a key signs or a hash covers.

use std::collections::BTreeSet;
use std::fmt;

use sha2::{Digest, Sha256};

/// What a signature or a hash is for. Each has its own label, which is the
/// first thing it covers, so one made for one purpose is never one for
/// another. A change to what a purpose covers is a new label.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Purpose {
    DeviceHello,
    InviteHello,
    Member,
    Device,
    Invite,
    Join,
    Removal,
    Leave,
    Attestation,
    Message,
    Edit,
    JoinCommitment,
    JoinCode,
}

impl Purpose {
    const fn label(self) -> &'static str {
        match self {
            Self::DeviceHello => "dure-team-dk1:1",
            Self::InviteHello => "dure-team-inv1:1",
            Self::Member => "dure-team-member:1",
            Self::Device => "dure-team-device:1",
            Self::Invite => "dure-team-invite:1",
            Self::Join => "dure-team-join:1",
            Self::Removal => "dure-team-removal:1",
            Self::Leave => "dure-team-leave:1",
            Self::Attestation => "dure-team-attest:1",
            Self::Message => "dure-team-message:1",
            Self::Edit => "dure-team-edit:1",
            Self::JoinCommitment => "dure-team-join-commit:1",
            Self::JoinCode => "dure-team-join-code:1",
        }
    }
}

/// What one signature or hash covers: the label of its purpose, then each
/// field in a fixed order.
///
/// Every part is written as its length, a big-endian `u32`, and its bytes.
/// So no two lists of fields give the same bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct SigningInput(Vec<u8>);

/// Its bytes are never printed: a hello's hold what one live session
/// exported.
impl fmt::Debug for SigningInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SigningInput(<{} bytes>)", self.0.len())
    }
}

impl SigningInput {
    pub(super) fn new(purpose: Purpose) -> Self {
        Self(Vec::new()).text(purpose.label())
    }

    pub(super) fn bytes(mut self, value: &[u8]) -> Self {
        push_part(&mut self.0, value);
        self
    }

    pub(super) fn text(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    pub(super) fn number(self, value: u64) -> Self {
        self.bytes(&value.to_be_bytes())
    }

    pub(super) fn flag(self, value: bool) -> Self {
        self.bytes(&[u8::from(value)])
    }

    /// Texts that name one thing together, or nothing. An absent tuple is an
    /// empty part, which no present one is.
    pub(super) fn tuple<const N: usize>(self, value: Option<[&str; N]>) -> Self {
        self.texts(value.into_iter().flatten())
    }

    /// A set of texts: sorted by their own bytes, each once, however they
    /// came. They are sorted before their lengths are written, which gives
    /// another order than sorting what was written.
    pub(super) fn set<'a>(self, values: impl Iterator<Item = &'a str>) -> Self {
        self.texts(values.collect::<BTreeSet<_>>())
    }

    /// Several texts as one part.
    fn texts<'a>(self, values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut part = Vec::new();
        for value in values {
            push_part(&mut part, value.as_bytes());
        }
        self.bytes(&part)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The SHA-256 of the whole input, for the purposes that are hashes.
    pub(super) fn digest(&self) -> [u8; 32] {
        sha256(&self.0)
    }
}

pub(super) fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn push_part(to: &mut Vec<u8>, value: &[u8]) {
    // Not `as u32`: a length cut short would let two inputs read alike.
    let length = u32::try_from(value.len()).expect("a signed field fits a u32");
    to.extend_from_slice(&length.to_be_bytes());
    to.extend_from_slice(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> SigningInput {
        SigningInput(Vec::new())
    }

    #[test]
    fn a_part_is_its_length_and_its_bytes() {
        assert_eq!(
            input().text("ab").bytes(&[]).as_bytes(),
            b"\0\0\0\x02ab\0\0\0\0"
        );
        assert_eq!(
            input().number(258).flag(true).flag(false).as_bytes(),
            b"\0\0\0\x08\0\0\0\0\0\0\x01\x02\0\0\0\x01\x01\0\0\0\x01\0"
        );
    }

    #[test]
    fn moving_a_byte_between_two_fields_changes_the_input() {
        assert_ne!(input().text("ab").text("c"), input().text("a").text("bc"));
    }

    #[test]
    fn a_set_reads_the_same_however_it_came() {
        let sorted = input().set(["a", "b"].into_iter());
        assert_eq!(input().set(["b", "a", "b"].into_iter()), sorted);
        assert_eq!(sorted.as_bytes(), b"\0\0\0\x0a\0\0\0\x01a\0\0\0\x01b");
        assert_ne!(input().set(["ab"].into_iter()), sorted);
        assert_eq!(input().set([].into_iter()).as_bytes(), b"\0\0\0\0");
    }

    #[test]
    fn an_absent_tuple_is_like_no_present_one() {
        let absent = input().tuple::<2>(None);
        assert_eq!(absent.as_bytes(), b"\0\0\0\0");
        assert_ne!(input().tuple(Some(["", ""])), absent);
    }
}
