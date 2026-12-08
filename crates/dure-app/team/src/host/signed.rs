//! What people sign of their messages, and the host's check of it.

use serde::{Deserialize, Serialize};

use super::Refusal;
use super::decide::Draft;
use crate::conversation::{Conversation, Message, SignedAs};
use crate::id::{DeviceId, PrincipalId};
use crate::identity::{
    DeviceCertificate, LogHead, MessageName, MessageSignature, Place, Signature, Unverified,
    Version,
};
use crate::principal::OrganizationKind;

/// What a post brings besides what it says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedPost {
    /// The author's clock, for showing. Nothing is refused for it.
    pub sent_at_ms: u64,
    /// The newest entry of the membership log that the author's app holds.
    pub log: LogHead,
    /// By the key of the device that sends it.
    pub signature: Signature,
}

/// What an edit brings besides what the message now says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedEdit {
    /// One more than the version it changes.
    pub revision: u64,
    pub edited_at_ms: u64,
    pub log: LogHead,
    pub signature: Signature,
}

/// What a deletion brings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedDelete {
    /// One more than the version it ends.
    pub revision: u64,
    pub deleted_at_ms: u64,
    pub log: LogHead,
    pub signature: Signature,
}

/// What a person's device brings with something they write: its name in a
/// refusal, and the signature as it is kept.
pub(super) trait Brought {
    const CALLED: &'static str;

    fn by(&self, device: DeviceId) -> SignedAs;
}

impl Brought for SignedPost {
    const CALLED: &'static str = "message";

    fn by(&self, device: DeviceId) -> SignedAs {
        kept(self.log, Version::posted(device), self.signature)
    }
}

impl Brought for SignedEdit {
    const CALLED: &'static str = "edit";

    fn by(&self, device: DeviceId) -> SignedAs {
        let version = Version {
            by: device,
            revision: self.revision,
            edited_at_ms: Some(self.edited_at_ms),
            deleted_at_ms: None,
        };
        kept(self.log, version, self.signature)
    }
}

impl Brought for SignedDelete {
    const CALLED: &'static str = "delete";

    fn by(&self, device: DeviceId) -> SignedAs {
        let version = Version {
            by: device,
            revision: self.revision,
            edited_at_ms: None,
            deleted_at_ms: Some(self.deleted_at_ms),
        };
        kept(self.log, version, self.signature)
    }
}

fn kept(log: LogHead, version: Version, value: Signature) -> SignedAs {
    SignedAs {
        log,
        signature: MessageSignature { version, value },
    }
}

fn unsigned<S: Brought>() -> Refusal {
    Refusal::InvalidSignature(S::CALLED.into())
}

/// Whether `message` has this signature already: the same command was sent
/// again. Otherwise it has to be on the version after the one it has.
pub(super) fn has_already(message: &Message, signed: &SignedAs) -> Result<bool, Refusal> {
    let has = message.signed.as_ref();
    if has == Some(signed) {
        return Ok(true);
    }
    let revision = has.map_or(0, |has| has.signature.version.revision);
    if revision.checked_add(1) == Some(signed.signature.version.revision) {
        Ok(false)
    } else {
        Err(Refusal::EditOutOfOrder { revision })
    }
}

impl Draft<'_> {
    /// The signature that comes with something `author` writes, as it would
    /// be kept. In a team organization a person signs everything they write,
    /// on the device that sends it. Nobody signs in a personal one, and no
    /// agent does: what comes along there is not kept, because nobody could
    /// check it.
    pub(super) fn brought<S: Brought>(
        &self,
        author: &PrincipalId,
        signed: Option<&S>,
    ) -> Result<Option<SignedAs>, Refusal> {
        let organization = self.host.facts.organization(self.host.organization);
        let personal = organization.is_some_and(|it| it.kind == OrganizationKind::Personal);
        if personal || !self.is_person(author) {
            return Ok(None);
        }
        let device = self.caller.device.clone().ok_or_else(unsigned::<S>)?;
        Ok(Some(signed.ok_or_else(unsigned::<S>)?.by(device)))
    }

    /// Checks that `message`, as it would stand in `found`, is what its
    /// author signed, by the check every app makes. Files are not covered by
    /// it, and an app shows a message with files as nobody's word.
    ///
    /// The host answers for its own log: the entry the author's app named is
    /// in it, and the author was in at that entry. That they are in now was
    /// asked before.
    pub(super) fn check_signed<S: Brought>(
        &self,
        found: &Conversation,
        message: &Message,
    ) -> Result<(), Refusal> {
        let host = self.host;
        let name = MessageName::of(message).ok_or_else(unsigned::<S>)?;
        // An agent's message has no name that could be signed, and a reply to
        // one names no message.
        let root = message
            .thread_root
            .map(|seq| host.facts.message(&found.id, seq).ok_or_else(unsigned::<S>))
            .transpose()?
            .and_then(|root| MessageName::of(&root));
        let place = Place::of(found).ok_or_else(unsigned::<S>)?;
        let (written, signature) = message
            .covered(&name, place, root.as_ref())
            .ok_or_else(unsigned::<S>)?;
        let mut devices = vec![&name.device];
        if signature.version.by != name.device {
            devices.push(&signature.version.by);
        }
        let devices: Vec<DeviceCertificate> = devices
            .into_iter()
            .filter_map(|device| host.facts.device_record(device)?.certificate)
            .collect();
        let root_key = host.root_key()?;
        let trust = host.trust(&root_key);
        match trust.message(&devices, &written, signature) {
            Ok(_) => Ok(()),
            Err(Unverified::AheadOfLog) => Err(Refusal::LogOutOfOrder {
                seq: host.facts.head().seq,
            }),
            Err(Unverified::OtherHistory) => {
                let seq = written.head.seq;
                let ours = host.facts.hash_at(seq).map(|hash| LogHead { seq, hash });
                Err(ours.map_or_else(unsigned::<S>, Refusal::LogConflict))
            }
            Err(
                Unverified::UnknownAuthor
                | Unverified::UnknownDevice
                | Unverified::Device
                | Unverified::NoForm
                | Unverified::Signature
                | Unverified::NotInThen,
            ) => Err(unsigned::<S>()),
        }
    }
}
