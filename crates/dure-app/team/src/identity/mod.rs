//! Who signed what: the credentials and signatures of a team organization.
//!
//! This module owns the exact bytes every key signs and the rules for
//! believing a signature. It holds no key and does no cryptography: that is
//! the adapter's, behind [`IdentityKeys`]. A host and a member's app ask the
//! same functions here, so they cannot come to believe different things.

mod attestation;
mod certificate;
mod credential;
pub(crate) mod hex;
mod input;
mod join;
mod key;
mod log;
mod restore;
mod signature;
mod statement;
mod uses;
mod verify;

use std::fmt;

pub use attestation::{Attestation, SentCommand};
pub use certificate::{DeviceCertificate, Invitation, InviteStatement, MemberDevice};
pub use credential::{Credential, HostFingerprint, MEMBER_DEVICE, Opener, Session};
pub(crate) use hex::hex_bytes;
pub use input::SigningInput;
pub use join::{
    Commitment, CommittedJoin, Introduction, JoinAnswer, JoinCode, JoinRequest, Joiner, JoinerKeys,
    Random,
};
pub use key::PublicKey;
pub use log::{
    BesideRead, Change, Departed, Entry, EntryHash, Gone, LogEntry, LogHead, LoggedPerson,
    MAX_BESIDE, MAX_PASSED_OVER, Member, Membership, MembershipLog, PersonRef, Seen,
};
pub use restore::{
    Again, Cannot, Logs, Lost, Parted, Reader, Returned, SetAside, WayBack, Went, WentBack,
};
pub use signature::{Content, MessageName, MessageSignature, Place, RootName, Version, Written};
pub use statement::{NotSigned, Signed, Statement};
pub use uses::{KeyUses, SentHello, Use};
pub use verify::{Broken, InvalidEntry, NoAuthority, Trust, Unverified};

/// Why a text is not the key, signature or credential it was offered as.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Malformed {
    /// It does not begin as this credential does.
    Scheme,
    /// The wrong number of characters.
    Length,
    /// Something other than lowercase hexadecimal.
    NotHex,
    /// Not an id, or not one of this kind.
    Id,
    /// A key under which anyone can sign: one of small order, or one that is
    /// not written in the one canonical way.
    WeakKey,
}

hex_bytes!(
    /// An Ed25519 signature.
    Signature,
    64
);

impl fmt::Display for Malformed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Scheme => "not this kind of credential",
            Self::Length => "the wrong length",
            Self::NotHex => "not lowercase hexadecimal",
            Self::Id => "not an id of this kind",
            Self::WeakKey => "a key under which anyone can sign",
        })
    }
}

impl std::error::Error for Malformed {}

/// The keys, where they live: the one thing this crate asks of cryptography.
///
/// A [`PublicKey`] is never one that needs no secret, so an adapter does not
/// check for those itself.
///
/// An input is built only by this module, so an adapter is never handed
/// bytes of somebody else's choosing to sign.
pub trait IdentityKeys {
    /// Whether `signature` is what the holder of `key` signed over exactly
    /// `input`.
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool;

    /// Signs `input` with the private half of `key`. A host holds no
    /// member's private key, so it answers [`KeyUnavailable`].
    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable>;
}

/// The private half of the key is not here, or its keystore would not use it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyUnavailable;

impl fmt::Display for KeyUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the signing key is not available")
    }
}

impl std::error::Error for KeyUnavailable {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_one_spelling() {
        let key = PublicKey::from_bytes([0xab; 32]).expect("a key like any other");
        let text = key.to_string();
        assert_eq!(text, "ab".repeat(32));
        assert_eq!(PublicKey::parse(&text), Ok(key));
        for (wrong, reason) in [
            ("AB".repeat(32), Malformed::NotHex),
            ("ab".repeat(31), Malformed::Length),
            ("ab".repeat(33), Malformed::Length),
            (format!(" {}a", "ab".repeat(31)), Malformed::NotHex),
            ("é".repeat(32), Malformed::NotHex),
            (String::new(), Malformed::Length),
        ] {
            assert_eq!(PublicKey::parse(&wrong), Err(reason), "{wrong:?}");
        }
        let decoded: Result<PublicKey, _> = serde_json::from_str("\"AB\"");
        assert!(decoded.is_err());
    }
}
