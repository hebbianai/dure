//! The people of an organization beside its membership log: putting someone
//! on record who comes, under which handle, and who may ask anything at all.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Caller, Change, Effect, Host, MAX_DEVICES_ASKED, Refusal};
use crate::conversation::check_called;
use crate::handle::suggested;
use crate::id::{DeviceKind, Handle, KeystoreClass, PrincipalId, PrincipalKind};
use crate::identity::{DeviceCertificate, Member, MemberDevice, PublicKey, Trust};
use crate::member::{Device, Join, Person};
use crate::policy::{DenyReason, MAX_PAGE};
use crate::principal::{PrincipalFacts, Standing};

/// What someone's app says of them when it brings them in. The host gives
/// them and their device their ids, and them a handle.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Newcomer {
    pub display_name: String,
    /// Their key in this organization.
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub device_kind: DeviceKind,
    pub keystore_class: KeystoreClass,
}

impl Newcomer {
    /// Whether both keys are new here, and not the same one. A device that
    /// signed with its person's key could not be taken away without it.
    pub(super) fn check_keys(&self, host: &Host<'_>) -> Result<(), Refusal> {
        if self.person_key == self.device_key
            || host.key_used(&self.person_key)
            || host.key_used(&self.device_key)
        {
            return Err(Refusal::KeyInUse);
        }
        Ok(())
    }

    /// Whether what they are called and what they came on are acceptable.
    pub(super) fn check_said(&self) -> Result<(), Refusal> {
        check_called(&self.display_name).map_err(|why| Refusal::InvalidName(why.into()))?;
        check_kind(&self.device_kind)
    }
}

/// Whether someone may come on a device of this kind. People come on their
/// desktops. A phone and a person's own backend come later, each with rules
/// of its own.
pub(super) fn check_kind(kind: &DeviceKind) -> Result<(), Refusal> {
    if kind.as_str() != DeviceKind::DESKTOP {
        return Err(Refusal::Unsupported);
    }
    Ok(())
}

impl Draft<'_> {
    /// Puts someone on record who was checked. They hold no role, and reach
    /// nothing until the log has them.
    pub(super) fn put_on_record(
        &mut self,
        member: &Member,
        waits_until_ms: i64,
        join: Option<Join>,
    ) {
        self.changes.push(Change::AddPerson {
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::PERSON),
                standing: Standing::Pending,
                owner: None,
                expires_at_ms: Some(waits_until_ms),
            },
            person: Box::new(Person {
                id: member.principal.clone(),
                key: member.person_key,
                handle: member.handle.clone(),
                display_name: member.display_name.clone(),
                role: member.role.clone(),
                came: None,
                gone: None,
                join,
            }),
        });
    }

    /// Puts the device of someone on record who is, with their word on it. One
    /// that was on record with the same key goes on counting its uses: the
    /// count only rises.
    pub(super) fn add_device(
        &mut self,
        device: MemberDevice,
        certificate: Option<DeviceCertificate>,
    ) {
        let known = self.host.facts.device_record(&device.device);
        let same = known.filter(|known| known.key == device.device_key);
        self.changes.push(Change::AddDevice(Device {
            uses: same.map_or(0, |known| known.uses),
            id: device.device,
            principal: device.principal,
            key: device.device_key,
            kind: device.device_kind,
            keystore: device.keystore_class,
            added_at_ms: self.context.now_ms,
            certificate,
        }));
    }

    /// The first handle for this name that is nobody's. Someone who waited
    /// under one until their time ran out is forgotten for it.
    pub(super) fn free_handle(&mut self, display_name: &str) -> Handle {
        let mut turn = 1;
        loop {
            let handle = suggested(display_name, turn);
            match self.host.facts.person_called(&handle) {
                None => return handle,
                Some(holder) if self.host.ran_out(&holder, self.context.now_ms) => {
                    self.changes.push(Change::Forget(holder));
                    return handle;
                }
                Some(_) => turn += 1,
            }
        }
    }

    /// Ends the waiting of someone the log does not have.
    pub(super) fn turn_away(&mut self, person: &PrincipalId) {
        self.changes.push(Change::TurnAway(person.clone()));
        self.disconnect(person);
    }

    /// Closes what `person` has open, once their standing has ended.
    pub(super) fn disconnect(&mut self, person: &PrincipalId) {
        self.effects.push(Effect::CloseConnections {
            devices: self
                .host
                .facts
                .devices_of(person, self.context.now_ms, MAX_DEVICES_ASKED),
        });
    }
}

/// Whom to forget at `now_ms`: everyone whose time ran out before the log
/// had them, and those who were turned away meanwhile. They never were
/// members and left nothing behind. At most a page of them at once: whoever
/// runs a host asks this now and then, and again while it names anyone.
pub fn forgotten(host: &Host<'_>, now_ms: i64) -> Vec<Change> {
    host.uncertified(None)
        .map(|person| person.id)
        .filter(|person| host.ran_out(person, now_ms))
        .take(MAX_PAGE)
        .map(Change::Forget)
        .collect()
}

/// How far a caller has come, before the policy is asked what they may do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Place {
    /// They wait to be let in, and may ask almost nothing.
    Waits,
    /// Whatever they may do, the policy says: for a member, for an agent
    /// their backend speaks for, and for someone nobody knows.
    Asked,
}

impl Host<'_> {
    /// The key the membership log begins with, as every app pinned it.
    pub(super) fn root_key(&self) -> Result<PublicKey, Refusal> {
        let charter = self.facts.charter();
        let root = charter.and_then(|charter| self.facts.person_record(&charter.root));
        Ok(root.ok_or(DenyReason::UnknownOrganization)?.key)
    }

    pub(super) fn trust<'a>(&'a self, root_key: &'a PublicKey) -> Trust<'a> {
        Trust {
            organization: self.organization,
            root_key,
            log: self.facts,
            keys: self.keys,
        }
    }

    pub(super) fn devices_of(&self, person: &PrincipalId, now_ms: i64) -> Vec<Device> {
        self.facts
            .devices_of(person, now_ms, MAX_DEVICES_ASKED)
            .iter()
            .filter_map(|id| self.facts.device_record(id))
            .collect()
    }

    /// The device the caller is on, which must be one of their own.
    pub(super) fn own_device(&self, caller: &Caller) -> Result<Device, Refusal> {
        self.devices_of(&caller.principal, caller.context.now_ms)
            .into_iter()
            .find(|device| Some(&device.id) == caller.device.as_ref())
            .ok_or(DenyReason::Device.into())
    }

    /// Whether someone waited to be let in until their time ran out. A
    /// member's standing has no such time.
    pub(super) fn ran_out(&self, person: &PrincipalId, now_ms: i64) -> bool {
        self.facts
            .principal(person)
            .and_then(|facts| facts.expires_at_ms)
            .is_some_and(|until| until <= now_ms)
    }

    /// Whether someone was turned away before the log had them.
    pub(super) fn was_turned_away(&self, person: &PrincipalId) -> bool {
        self.facts
            .principal(person)
            .is_some_and(|facts| facts.standing == Standing::Removed)
    }

    /// Everyone the log does not have, in id order after `after`, read a page
    /// at a time. Each is on record for a day at most, so there are never
    /// many.
    pub(super) fn uncertified(&self, after: Option<&PrincipalId>) -> impl Iterator<Item = Person> {
        let first = self.facts.uncertified(after, MAX_PAGE);
        std::iter::successors(Some(first), |page| {
            Some(self.facts.uncertified(Some(&page.last()?.id), MAX_PAGE))
        })
        .flatten()
    }

    /// Whether `key` is in use here: by a person, a device or an invite.
    pub(super) fn key_used(&self, key: &PublicKey) -> bool {
        self.facts.key_holder(key).is_some() || self.facts.invite_by_key(key).is_some()
    }

    /// Where the caller stands, or that they have no place here: a member
    /// who is gone is told with the proof, and someone who was turned away
    /// without one. Of someone whose time ran out before the log had them the
    /// host knows nothing.
    ///
    /// It is asked before anything is looked at, so that not even an empty
    /// list is answered to someone who waits: it would say that they have a
    /// place.
    pub(super) fn place(&self, caller: &Caller) -> Result<Place, Refusal> {
        let Some(person) = self.facts.person_record(&caller.principal) else {
            return Ok(Place::Asked);
        };
        if let Some(proof) = self.departure_of(&person) {
            return Err(Refusal::Revoked {
                proof: Box::new(proof),
                entries: Vec::new(),
            });
        }
        if person.came.is_some() {
            return Ok(Place::Asked);
        }
        if self.ran_out(&person.id, caller.context.now_ms) {
            return Err(DenyReason::UnknownPrincipal.into());
        }
        if self.was_turned_away(&person.id) {
            return Err(Refusal::JoinRefused);
        }
        Ok(Place::Waits)
    }
}
