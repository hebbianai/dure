//! The seal on a record of trusted state (contract D0, 2.2): an HMAC key
//! and the record's generation, kept together in one keystore item.
//!
//! Each generation is a new item, added and never updated, and the item of
//! the generation before is deleted once the next one is written. So a
//! record put back from an older copy finds no item to check against, and a
//! changed record does not match its tag. On `os_bound` no other program can
//! read the key, or make an item this app reads without a prompt: macOS
//! refuses an item made by another program, even one open to any
//! application. On the other classes another program can read the key, which
//! is the stated limit of the class.

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

use super::keystore::{Item, Keystore, KeystoreError};

/// Names what the tag covers, and the version of that.
/// The label of version 3's seals, which cover the record's version too, so
/// that no build reads a record as one of an older version.
const LABEL: &[u8] = b"dure-team-record-seal:3";
/// Version 2's, which do not.
const LABEL_2: &[u8] = b"dure-team-record-seal:2";

/// What a tag covers: one generation of one record, in one state, as its
/// bytes are kept.
#[derive(Clone, Copy, Debug)]
pub(super) struct Covered<'a> {
    /// The version the record is written in.
    pub(super) version: u32,
    pub(super) record: &'a str,
    pub(super) generation: u64,
    /// Whether the record is kept or being forgotten: a forget is decided
    /// under the seal like any other write.
    pub(super) state: &'a str,
    pub(super) body: &'a [u8],
}

/// One generation's key, as its item holds it.
pub(super) struct Seal {
    key: Zeroizing<[u8; 32]>,
}

/// Why a seal is not one this app made for that generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Unsealed {
    /// No item, or one that is not a seal of that generation.
    Broken,
    Keystore(KeystoreError),
}

impl Seal {
    /// A new key for `generation` of `record`, kept in `keystore`. An item
    /// left by a write that was cut short is deleted first: the record never
    /// reached that generation, so nothing checks against it.
    pub(super) fn add(
        keystore: &Keystore,
        record: &str,
        generation: u64,
    ) -> Result<Self, KeystoreError> {
        let mut key = Zeroizing::new([0_u8; 32]);
        SystemRandom::new()
            .fill(key.as_mut())
            .map_err(|_| KeystoreError::Unavailable)?;
        let mut content = Zeroizing::new([0_u8; 40]);
        content[..32].copy_from_slice(key.as_ref());
        content[32..].copy_from_slice(&generation.to_be_bytes());
        let item = Item::Seal { record, generation };
        match keystore.add(item, content.as_ref()) {
            Err(KeystoreError::Exists) => {
                keystore.remove(item)?;
                keystore.add(item, content.as_ref())?;
            }
            result => result?,
        }
        Ok(Self { key })
    }

    /// The key of `generation` of `record`.
    pub(super) fn read(
        keystore: &Keystore,
        record: &str,
        generation: u64,
    ) -> Result<Self, Unsealed> {
        let content = match keystore.read(Item::Seal { record, generation }) {
            Ok(content) => content,
            Err(KeystoreError::Missing) => return Err(Unsealed::Broken),
            Err(error) => return Err(Unsealed::Keystore(error)),
        };
        let (key, counted) = content.split_at_checked(32).ok_or(Unsealed::Broken)?;
        if counted != generation.to_be_bytes() {
            return Err(Unsealed::Broken);
        }
        let mut kept = Zeroizing::new([0_u8; 32]);
        kept.copy_from_slice(key);
        Ok(Self { key: kept })
    }

    /// Deletes the item of `generation`, which must be there: a write that
    /// happens by deleting it must not take "not there" for done.
    pub(super) fn delete(
        keystore: &Keystore,
        record: &str,
        generation: u64,
    ) -> Result<(), KeystoreError> {
        keystore.delete(Item::Seal { record, generation })
    }

    /// Deletes the item of `generation`. One that is already gone is
    /// deleted.
    pub(super) fn remove(
        keystore: &Keystore,
        record: &str,
        generation: u64,
    ) -> Result<(), KeystoreError> {
        keystore.remove(Item::Seal { record, generation })
    }

    /// The tag over what `covered` names, in lowercase hex.
    pub(super) fn tag(&self, covered: Covered<'_>) -> String {
        let tag = hmac::sign(&self.hmac_key(), &input(covered));
        tag.as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Whether `tag` is this key's over what `covered` names, compared in
    /// constant time.
    pub(super) fn holds(&self, covered: Covered<'_>, tag: &str) -> bool {
        let Some(tag) = unhex(tag) else {
            return false;
        };
        hmac::verify(&self.hmac_key(), &input(covered), &tag).is_ok()
    }

    /// The tag over `parts`, each after its length, as `label` names them:
    /// for what is not a record, apart from every record's seal, whose first
    /// field is the record label.
    pub(super) fn tag_parts(&self, label: &[u8], parts: &[&[u8]]) -> String {
        let tag = hmac::sign(&self.hmac_key(), &framed(label, parts));
        tag.as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Whether `tag` is this key's over `parts` as `label` names them,
    /// compared in constant time.
    pub(super) fn holds_parts(&self, label: &[u8], parts: &[&[u8]], tag: &str) -> bool {
        let Some(tag) = unhex(tag) else {
            return false;
        };
        hmac::verify(&self.hmac_key(), &framed(label, parts), &tag).is_ok()
    }

    /// A key of its own for `label`, from this one: the key's tag over the
    /// label. What it seals is named apart from everything this key tags.
    pub(super) fn derive(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        let tag = hmac::sign(&self.hmac_key(), &framed(label, &[]));
        let mut key = Zeroizing::new([0_u8; 32]);
        key.copy_from_slice(tag.as_ref());
        key
    }

    fn hmac_key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, self.key.as_ref())
    }
}

/// Lowercase hex of exactly a tag's length, or nothing.
fn unhex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let value = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let mut tag = [0_u8; 32];
    for (byte, pair) in tag.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = value(pair[0])? << 4 | value(pair[1])?;
    }
    Some(tag)
}

/// `label` and `parts`, each field after its length.
fn framed(label: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let mut input = Vec::new();
    for field in std::iter::once(label).chain(parts.iter().copied()) {
        let length = u32::try_from(field.len()).expect("a part is far below 4 GiB");
        input.extend_from_slice(&length.to_be_bytes());
        input.extend_from_slice(field);
    }
    input
}

/// The contract's framing (D0, 1.3): each field after its length.
fn input(covered: Covered<'_>) -> Vec<u8> {
    let mut input = Vec::with_capacity(covered.body.len() + 128);
    let version = covered.version.to_be_bytes();
    let head: &[&[u8]] = if covered.version == 2 {
        &[LABEL_2]
    } else {
        &[LABEL, &version]
    };
    let rest: [&[u8]; 4] = [
        covered.record.as_bytes(),
        &covered.generation.to_be_bytes(),
        covered.state.as_bytes(),
        covered.body,
    ];
    for field in head.iter().chain(rest.iter()) {
        let length = u32::try_from(field.len()).expect("a record is far below 4 GiB");
        input.extend_from_slice(&length.to_be_bytes());
        input.extend_from_slice(field);
    }
    input
}

#[cfg(test)]
mod tests {
    use super::super::keystore::test_file_store;
    use super::*;

    fn covered<'a>(record: &'a str, generation: u64, body: &'a [u8]) -> Covered<'a> {
        Covered {
            version: 3,
            record,
            generation,
            state: "kept",
            body,
        }
    }

    #[test]
    fn a_tag_holds_for_its_record_generation_and_body_only() {
        let (_temporary, keystore) = test_file_store();
        let seal = Seal::add(&keystore, "r1", 3).unwrap();
        let tag = seal.tag(covered("r1", 3, b"body"));
        let read = Seal::read(&keystore, "r1", 3).ok().unwrap();
        assert!(read.holds(covered("r1", 3, b"body"), &tag));
        assert!(!read.holds(covered("r2", 3, b"body"), &tag));
        assert!(!read.holds(covered("r1", 4, b"body"), &tag));
        assert!(!read.holds(covered("r1", 3, b"bodx"), &tag));
        let forgotten = Covered {
            state: "forgotten",
            ..covered("r1", 3, b"body")
        };
        assert!(!read.holds(forgotten, &tag));
        assert!(!read.holds(covered("r1", 3, b"body"), &tag[..62]));
        assert!(!read.holds(covered("r1", 3, b"body"), &tag.to_uppercase()));
        // Another generation's key is another key.
        let next = Seal::add(&keystore, "r1", 4).unwrap();
        assert!(!next.holds(covered("r1", 3, b"body"), &tag));
    }

    #[test]
    fn a_missing_or_foreign_item_is_no_seal() {
        let (_temporary, keystore) = test_file_store();
        assert_eq!(Seal::read(&keystore, "r1", 1).err(), Some(Unsealed::Broken));
        // An item of another generation, or of the wrong length.
        let moved = Item::Seal {
            record: "r1",
            generation: 2,
        };
        let mut content = [7_u8; 40];
        content[32..].copy_from_slice(&1_u64.to_be_bytes());
        keystore.add(moved, &content).unwrap();
        assert_eq!(Seal::read(&keystore, "r1", 2).err(), Some(Unsealed::Broken));
        let short = Item::Seal {
            record: "r1",
            generation: 5,
        };
        keystore.add(short, &[7; 12]).unwrap();
        assert_eq!(Seal::read(&keystore, "r1", 5).err(), Some(Unsealed::Broken));
    }

    #[test]
    fn a_generation_left_by_a_cut_write_is_made_again() {
        let (_temporary, keystore) = test_file_store();
        let left = Seal::add(&keystore, "r1", 2).unwrap();
        let tag = left.tag(covered("r1", 2, b"body"));
        let again = Seal::add(&keystore, "r1", 2).unwrap();
        let read = Seal::read(&keystore, "r1", 2).ok().unwrap();
        assert!(!read.holds(covered("r1", 2, b"body"), &tag));
        assert!(read.holds(
            covered("r1", 2, b"body"),
            &again.tag(covered("r1", 2, b"body"))
        ));
    }

    #[test]
    fn the_framing_is_the_contract_s() {
        let framed = input(Covered {
            version: 3,
            record: "ab",
            generation: 1,
            state: "kept",
            body: b"xyz",
        });
        let mut expected = Vec::new();
        expected.extend_from_slice(&(LABEL.len() as u32).to_be_bytes());
        expected.extend_from_slice(LABEL);
        expected.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 3]);
        expected.extend_from_slice(&[0, 0, 0, 2, b'a', b'b']);
        expected.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 1]);
        expected.extend_from_slice(&[0, 0, 0, 4, b'k', b'e', b'p', b't']);
        expected.extend_from_slice(&[0, 0, 0, 3, b'x', b'y', b'z']);
        assert_eq!(framed, expected);
    }

    #[test]
    fn a_seal_of_version_3_covers_the_version_and_one_of_2_reads_as_before() {
        let (_temporary, keystore) = test_file_store();
        let seal = Seal::add(&keystore, "ab", 1).unwrap();
        let of = |version| Covered {
            version,
            record: "ab",
            generation: 1,
            state: "kept",
            body: b"xyz",
        };
        let tag = seal.tag(of(3));
        assert!(seal.holds(of(3), &tag));
        // The same record said to be of version 2 is not what was sealed.
        assert!(!seal.holds(of(2), &tag));
        // Version 2's framing has no version in it.
        let framed = input(of(2));
        assert_eq!(&framed[4..4 + LABEL_2.len()], LABEL_2);
        assert_eq!(
            framed.len(),
            input(of(3)).len() - 8 - (LABEL.len() - LABEL_2.len())
        );
    }
}
