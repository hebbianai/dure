//! What is believed in one organization, from its root key down.
//!
//! ```text
//! root key → membership log (who is in, with which key)
//!          → device certificate → message, edit or deletion
//! ```
//!
//! A host asks this before it stores something, and a member's app before it
//! shows anything under a member's name.

use super::certificate::{DeviceCertificate, InviteStatement};
use super::log::{Change, Departed, Entry, LogEntry, LogHead, LoggedPerson, Membership};
use super::signature::{MessageSignature, Written};
use super::{IdentityKeys, PublicKey};
use crate::id::{DeviceId, OrgId, PrincipalId};

/// What every check in one organization starts from.
#[derive(Clone, Copy)]
pub struct Trust<'a> {
    pub organization: &'a OrgId,
    /// The person key of whoever created the organization, as it was pinned
    /// when it was created or joined.
    pub root_key: &'a PublicKey,
    /// The log that was checked so far.
    pub log: &'a dyn Membership,
    pub keys: &'a dyn IdentityKeys,
}

/// Why an entry may not be the next one of a log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidEntry {
    /// The log has exactly this entry. Nothing is wrong with it.
    Held,
    /// Its number is not the one after `newest`. Someone was faster, or
    /// entries between are missing.
    OutOfOrder { newest: u64 },
    /// It follows another entry than the log has at that number, which is
    /// `ours`: it belongs to another history.
    OtherHistory { ours: LogHead },
    /// The first entry is not the creator's certificate of themselves.
    NotTheRoot,
    /// Whoever it says signed it did not.
    Signature,
    /// Whoever signed it is no owner at this point.
    NotAnOwner,
    /// The person id or the person key was already given to someone.
    AlreadyIn,
    /// Nobody with this id and key is in at this point.
    NotIn,
    /// No owner would be left.
    LastOwner,
    /// An owner removes themselves. They leave instead.
    Themselves,
    /// A change this build does not know.
    UnknownChange,
}

/// The first thing that keeps a message from being its author's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unverified {
    /// Its author's app had seen a later membership change than this log
    /// has. The rest is not checked: read the log first.
    AheadOfLog,
    /// The log never had the author.
    UnknownAuthor,
    /// No device certificate of the author names the device.
    UnknownDevice,
    /// The author did not sign the device's certificate.
    Device,
    /// The message and its version contradict each other.
    NoForm,
    /// The device did not sign this message as it stands.
    Signature,
    /// The author did sign it, with another entry at a place this log has.
    /// The host shows its members different membership.
    OtherHistory,
    /// The author was not in at the membership the message names.
    NotInThen,
}

impl Trust<'_> {
    /// Checks that `entry` may be the next of the log, and says where the
    /// log then stands.
    pub fn next_entry(&self, entry: &LogEntry) -> Result<LogHead, InvalidEntry> {
        let Entry { seq, prev, change } = &entry.statement;
        let newest = self.log.head();
        let out_of_order = InvalidEntry::OutOfOrder { newest: newest.seq };
        let before = seq.checked_sub(1).ok_or(out_of_order)?;
        let ours = self.entry_at(before).ok_or(out_of_order)?;
        if prev != &ours.hash {
            return Err(InvalidEntry::OtherHistory { ours });
        }
        if before != newest.seq {
            let held = self.log.hash_at(*seq) == entry.hash(self.organization);
            return Err(if held {
                InvalidEntry::Held
            } else {
                out_of_order
            });
        }
        if newest == LogHead::START {
            self.founds(change)?;
            self.signed_by(entry, self.root_key)?;
        } else {
            self.signed_by(entry, &self.signer(change)?)?;
            self.follows(change)?;
        }
        let hash = entry.hash(self.organization);
        let hash = hash.ok_or(InvalidEntry::UnknownChange)?;
        Ok(LogHead { seq: *seq, hash })
    }

    /// The entry at a number of the log, or where it begins.
    fn entry_at(&self, seq: u64) -> Option<LogHead> {
        if seq == LogHead::START.seq {
            return Some(LogHead::START);
        }
        self.log.hash_at(seq).map(|hash| LogHead { seq, hash })
    }

    /// The first entry: the creator's certificate of themselves.
    fn founds(&self, change: &Change) -> Result<(), InvalidEntry> {
        match change {
            Change::Member { by, member }
                if by == &member.principal
                    && &member.person_key == self.root_key
                    && member.is_owner() =>
            {
                Ok(())
            }
            _ => Err(InvalidEntry::NotTheRoot),
        }
    }

    /// What any later entry may change.
    fn follows(&self, change: &Change) -> Result<(), InvalidEntry> {
        match change {
            Change::Member { member, .. } => {
                let known = self.log.person(&member.principal).is_some();
                if known || self.log.key_was_given(&member.person_key) {
                    return Err(InvalidEntry::AlreadyIn);
                }
            }
            Change::Removal { by, departed } => {
                if by == &departed.principal {
                    return Err(InvalidEntry::Themselves);
                }
                self.in_now(departed)?;
            }
            Change::Leave { departed } => {
                let person = self.in_now(departed)?;
                let last = !self.log.has_other_owner(&departed.principal);
                if person.member.is_owner() && last {
                    return Err(InvalidEntry::LastOwner);
                }
            }
            Change::Unknown => return Err(InvalidEntry::UnknownChange),
        }
        Ok(())
    }

    /// The person an entry says is gone, when they are in with that key.
    fn in_now(&self, departed: &Departed) -> Result<LoggedPerson, InvalidEntry> {
        self.log
            .person(&departed.principal)
            .filter(|person| person.is_in() && person.member.person_key == departed.person_key)
            .ok_or(InvalidEntry::NotIn)
    }

    /// The key that must have signed a later change, as the log has it now.
    fn signer(&self, change: &Change) -> Result<PublicKey, InvalidEntry> {
        match change {
            Change::Member { by, .. } | Change::Removal { by, .. } => {
                self.owner_key(by).ok_or(InvalidEntry::NotAnOwner)
            }
            Change::Leave { departed } => Ok(self.in_now(departed)?.member.person_key),
            Change::Unknown => Err(InvalidEntry::UnknownChange),
        }
    }

    fn signed_by(&self, entry: &LogEntry, key: &PublicKey) -> Result<(), InvalidEntry> {
        if entry.holds(self.organization, key, self.keys) {
            Ok(())
        } else {
            Err(InvalidEntry::Signature)
        }
    }

    /// The person key of `principal`, while they are in as an owner.
    fn owner_key(&self, principal: &PrincipalId) -> Option<PublicKey> {
        let person = self.log.person(principal)?;
        (person.is_in() && person.member.is_owner()).then_some(person.member.person_key)
    }

    /// Whether an owner made this invite.
    pub fn invite(&self, invite: &InviteStatement) -> bool {
        self.owner_key(&invite.statement.by)
            .is_some_and(|key| invite.holds(self.organization, &key, self.keys))
    }

    /// Whether `person`, who this log has, is gone by the log itself or by
    /// `proof`: an entry beyond it that an owner it has, or the person
    /// themselves, signed. An app asks it about itself before it drops its
    /// keys, and nothing else makes it do that.
    pub fn is_gone(&self, person: &PrincipalId, proof: &LogEntry) -> bool {
        let Some(logged) = self.log.person(person) else {
            return false;
        };
        if !logged.is_in() {
            return true;
        }
        let Entry { seq, change, .. } = &proof.statement;
        let departed = match change {
            Change::Removal { by, departed } if by != person => departed,
            Change::Leave { departed } => departed,
            _ => return false,
        };
        &departed.principal == person
            && *seq > self.log.head().seq
            && self.in_now(departed).is_ok()
            && self
                .signer(change)
                .and_then(|key| self.signed_by(proof, &key))
                .is_ok()
    }

    /// Checks a message as it now stands. `devices` are certificates of its
    /// author's devices, and may be among others.
    ///
    /// It is about what the author signed, so a message from before they
    /// went stays theirs. A host that is asked to take one checks besides
    /// that its author is in now.
    pub fn message(
        &self,
        devices: &[DeviceCertificate],
        written: &Written<'_>,
        signature: &MessageSignature,
    ) -> Result<(), Unverified> {
        if written.head.seq > self.log.head().seq {
            return Err(Unverified::AheadOfLog);
        }
        let author = self
            .log
            .person(&written.name.principal)
            .ok_or(Unverified::UnknownAuthor)?;

        // The device that posted it is the author's too, so nobody edits a
        // message into being theirs.
        let posted_with = self.device_key(&author, devices, &written.name.device)?;
        let key = if signature.version.by == written.name.device {
            posted_with
        } else {
            self.device_key(&author, devices, &signature.version.by)?
        };
        let input = written
            .signing_input(self.organization, &signature.version)
            .ok_or(Unverified::NoForm)?;
        if !self.keys.verify(key, &input, &signature.value) {
            return Err(Unverified::Signature);
        }

        if self.log.hash_at(written.head.seq) != Some(written.head.hash) {
            return Err(Unverified::OtherHistory);
        }
        if !author.was_in_at(written.head.seq) {
            return Err(Unverified::NotInThen);
        }
        Ok(())
    }

    /// The key of `device`, when `person` certified it as theirs. A host may
    /// give two people's devices one id, so a certificate is found by both.
    fn device_key<'d>(
        &self,
        person: &LoggedPerson,
        devices: &'d [DeviceCertificate],
        device: &DeviceId,
    ) -> Result<&'d PublicKey, Unverified> {
        let certificate = devices
            .iter()
            .find(|certificate| {
                let certified = &certificate.statement;
                certified.principal == person.member.principal && &certified.device == device
            })
            .ok_or(Unverified::UnknownDevice)?;
        if !certificate.holds(self.organization, &person.member.person_key, self.keys) {
            return Err(Unverified::Device);
        }
        Ok(&certificate.statement.device_key)
    }
}
