//! The chain from the owner's key to a message.
//!
//! ```text
//! owner key → member certificate → device certificate → message or edit
//! ```
//!
//! A host asks this before it stores a message, and a member's app before it
//! shows one under a member's name.

use super::{
    Departure, DepartureKind, DeviceCertificate, IdentityKeys, Member, MemberCertificate,
    MessageSignature, PublicKey, Written,
};
use crate::id::{DeviceId, OrgId, PrincipalId};
use crate::names::role;

/// What every check in one organization starts from. The owner's key is the
/// one that was pinned when the organization was created or joined.
#[derive(Clone, Copy)]
pub struct Trust<'a> {
    pub organization: &'a OrgId,
    pub owner_key: &'a PublicKey,
    pub keys: &'a dyn IdentityKeys,
}

/// What is known of a message's author.
#[derive(Clone, Copy, Debug)]
pub struct Author<'a> {
    pub member: &'a MemberCertificate,
    pub devices: &'a [DeviceCertificate],
    /// The proof that they are gone, when they are.
    pub departure: Option<&'a Departure>,
}

/// The first link of the chain that does not hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unverified {
    /// The owner did not sign the member certificate.
    Member,
    /// The certificate gives the owner's role to another key, or the
    /// owner's key another role.
    OwnerRole,
    /// It is a member's certificate, and not the owner's.
    NotTheOwner,
    /// The message names another person as its author.
    OtherAuthor,
    /// The person did not sign the departure themselves, nor did the owner,
    /// or it is about someone else.
    Departure,
    /// No device certificate of this person names the device.
    UnknownDevice,
    /// The person did not sign the device's certificate.
    Device,
    /// The message's version contradicts itself.
    Version,
    /// The device did not sign this message as it reads.
    Message,
    /// It was signed after its author was gone.
    AfterDeparture,
    /// The certificate is older than one already seen.
    OlderCertificate,
    /// The certificate says something else than one already seen that it
    /// cannot replace: another key for the same person, or the same serial
    /// with other words.
    Conflict,
}

impl Trust<'_> {
    /// Checks a message as it reads now, from the owner's key down.
    pub fn message(
        &self,
        author: &Author<'_>,
        written: &Written<'_>,
        signature: &MessageSignature,
    ) -> Result<(), Unverified> {
        self.member(author.member)?;
        let member = &author.member.statement;
        if written.name.principal != member.principal {
            return Err(Unverified::OtherAuthor);
        }

        // The device that posted it is the author's too, so nobody edits a
        // message into being theirs.
        let posted_with = self.device(member, author.devices, &written.name.device)?;
        let key = if signature.version.by == written.name.device {
            posted_with
        } else {
            self.device(member, author.devices, &signature.version.by)?
        };
        let input = written
            .signing_input(self.organization, &signature.version)
            .ok_or(Unverified::Version)?;
        if !self.keys.verify(key, &input, &signature.value) {
            return Err(Unverified::Message);
        }

        if let Some(departure) = author.departure {
            self.departure(&member.principal, &member.person_key, departure)?;
            // Every time they signed counts. An edit dated back does not take
            // the message it is on back with it.
            let sent_at_ms = Some(written.sent_at_ms);
            if sent_at_ms.max(signature.version.edited_at_ms) > Some(departure.statement.at_ms) {
                return Err(Unverified::AfterDeparture);
            }
        }
        Ok(())
    }

    /// Checks that the owner made this person a member. The owner has a
    /// certificate too, and nobody else has the owner's role.
    pub fn member(&self, certificate: &MemberCertificate) -> Result<(), Unverified> {
        if !certificate.holds(self.organization, self.owner_key, self.keys) {
            return Err(Unverified::Member);
        }
        let member = &certificate.statement;
        let is_owner = &member.person_key == self.owner_key;
        let as_owner = member.role.as_str() == role::ORGANIZATION_OWNER;
        if is_owner != as_owner {
            return Err(Unverified::OwnerRole);
        }
        Ok(())
    }

    /// Checks a certificate that a host says is the owner's. Any member's
    /// holds under the owner's key, so whether one holds does not say whose
    /// it is.
    pub fn owner(&self, certificate: &MemberCertificate) -> Result<(), Unverified> {
        self.member(certificate)?;
        if &certificate.statement.person_key != self.owner_key {
            return Err(Unverified::NotTheOwner);
        }
        Ok(())
    }

    /// Checks a certificate that comes after `known`, one of the same person
    /// that held before. The same one again is fine.
    pub fn renewed(&self, known: &Member, next: &MemberCertificate) -> Result<(), Unverified> {
        self.member(next)?;
        let next = &next.statement;
        if next.principal != known.principal || next.person_key != known.person_key {
            return Err(Unverified::Conflict);
        }
        if next.serial < known.serial {
            return Err(Unverified::OlderCertificate);
        }
        if next.serial == known.serial && next != known {
            return Err(Unverified::Conflict);
        }
        Ok(())
    }

    /// Checks the proof that the person with this id and key is gone. An app
    /// asks it about itself before it drops its keys: nothing else makes it.
    pub fn departure(
        &self,
        principal: &PrincipalId,
        person_key: &PublicKey,
        departure: &Departure,
    ) -> Result<(), Unverified> {
        let departed = &departure.statement;
        let signer = match departed.kind {
            DepartureKind::Removal => self.owner_key,
            DepartureKind::Leave => person_key,
        };
        let about_them = &departed.principal == principal && &departed.person_key == person_key;
        if !about_them || !departure.holds(self.organization, signer, self.keys) {
            return Err(Unverified::Departure);
        }
        Ok(())
    }

    /// The key of `device`, when `member` certified it as theirs. A host may
    /// give two people's devices one id, so a certificate is found by both.
    fn device<'d>(
        &self,
        member: &Member,
        devices: &'d [DeviceCertificate],
        device: &DeviceId,
    ) -> Result<&'d PublicKey, Unverified> {
        let certificate = devices
            .iter()
            .find(|certificate| {
                let certified = &certificate.statement;
                certified.principal == member.principal && &certified.device == device
            })
            .ok_or(Unverified::UnknownDevice)?;
        if !certificate.holds(self.organization, &member.person_key, self.keys) {
            return Err(Unverified::Device);
        }
        Ok(&certificate.statement.device_key)
    }
}
