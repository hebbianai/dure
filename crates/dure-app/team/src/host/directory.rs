//! The people of an organization: taking someone in and out, and the list of
//! its members.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Change, Effect, Host, MAX_DEVICES_ASKED, Refusal, Reply};
use crate::conversation::check_called;
use crate::handle::suggested;
use crate::id::{
    DeviceId, DeviceKind, Handle, KeystoreClass, PrincipalId, PrincipalKind, RoleName,
};
use crate::identity::{
    Departure, DepartureKind, DeviceCertificate, Member, MemberCertificate, PublicKey, Trust,
};
use crate::member::{Device, Join, Person};
use crate::names::action;
use crate::policy::{Actor, Context, DenyReason, MAX_PAGE, Subject};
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
            || host.facts.key_used(&self.person_key)
            || host.facts.key_used(&self.device_key)
        {
            return Err(Refusal::KeyInUse);
        }
        Ok(())
    }

    /// Whether what they are called and what they came on are acceptable.
    pub(super) fn check_said(&self) -> Result<(), Refusal> {
        check_called(&self.display_name).map_err(|why| Refusal::InvalidName(why.into()))?;
        // People come on their desktops. A phone and a person's own backend
        // come later, each with rules of its own.
        if self.device_kind.as_str() != DeviceKind::DESKTOP {
            return Err(Refusal::Unsupported);
        }
        Ok(())
    }

    pub(super) fn check(&self, host: &Host<'_>) -> Result<(), Refusal> {
        self.check_keys(host)?;
        self.check_said()
    }
}

/// Someone who comes in, under the ids they were given, and waits for a
/// certificate.
pub(super) struct Arrival<'a> {
    pub(super) principal: &'a PrincipalId,
    pub(super) device: &'a DeviceId,
    pub(super) newcomer: &'a Newcomer,
    pub(super) waits_until_ms: i64,
    pub(super) certificate: Option<DeviceCertificate>,
    pub(super) join: Option<Join>,
}

impl Draft<'_> {
    /// Takes someone in who was checked, and gives them a handle nobody else
    /// has. They hold no role, and reach nothing until they are certified.
    pub(super) fn take_in(&mut self, arrival: Arrival<'_>) -> Handle {
        let Arrival {
            principal,
            device,
            newcomer,
            waits_until_ms,
            certificate,
            join,
        } = arrival;
        let handle = self.free_handle(&newcomer.display_name);
        self.changes.push(Change::AddPerson {
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::PERSON),
                standing: Standing::Pending,
                owner: None,
                expires_at_ms: Some(waits_until_ms),
            },
            person: Box::new(Person {
                id: principal.clone(),
                key: newcomer.person_key,
                handle: handle.clone(),
                display_name: newcomer.display_name.clone(),
                certificate: None,
                join,
            }),
        });
        self.changes.push(Change::AddDevice(Device {
            id: device.clone(),
            principal: principal.clone(),
            key: newcomer.device_key,
            kind: newcomer.device_kind.clone(),
            keystore: newcomer.keystore_class.clone(),
            added_at_ms: self.context.now_ms,
            certificate,
        }));
        handle
    }

    /// The first handle for this name that nobody has. Someone who waited
    /// under one until their time ran out is forgotten for it.
    fn free_handle(&mut self, display_name: &str) -> Handle {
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

    /// Makes someone who waits a member, as `role` and by the owner's word
    /// on exactly who they are here.
    pub(super) fn certify(
        &mut self,
        person: &Person,
        role: RoleName,
        certificate: &MemberCertificate,
    ) -> Result<(), Refusal> {
        let certifies = certificate.statement == person.member(role.clone())
            && self
                .host
                .trust(&self.host.owner_key()?)
                .member(certificate)
                .is_ok();
        if !certifies {
            return Err(Refusal::InvalidSignature("member_certificate".into()));
        }
        self.changes.push(Change::Certify(certificate.clone()));
        let subject = Subject::Principal {
            id: person.id.clone(),
        };
        self.grant(subject, role, &self.host.organization_ref())
    }

    pub(super) fn remove_member(
        &mut self,
        actor: &Actor,
        statement: &Departure,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_REVOKE, &self.host.organization_ref())?;
        let person = self.person(&statement.statement.principal)?;
        // Someone who only waits is turned away, with nothing signed.
        if person.certificate.is_none() {
            return Err(Refusal::NotInOrganization);
        }
        // Every certificate goes back to the owner's key.
        let charter = self.host.facts.charter();
        if charter.is_some_and(|charter| charter.owner == person.id) {
            return Err(Refusal::OwnerStays);
        }
        self.take_out(&person, DepartureKind::Removal, "removal", statement)
    }

    pub(super) fn leave_organization(
        &mut self,
        actor: &Actor,
        statement: &Departure,
    ) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::ORGANIZATION_LEAVE,
            &self.host.organization_ref(),
        )?;
        let person = self.person(&actor.principal)?;
        self.take_out(&person, DepartureKind::Leave, "leave", statement)
    }

    /// Ends `person`'s standing for good, on a statement of this kind that
    /// whoever may sign it signed about them. It is kept as the proof. The
    /// policy asks standing before any row, so every place they had is
    /// closed at once, however many there are.
    fn take_out(
        &mut self,
        person: &Person,
        kind: DepartureKind,
        called: &'static str,
        statement: &Departure,
    ) -> Result<Reply, Refusal> {
        if self.host.facts.departure(&person.id).is_some() {
            return Ok(Reply::Done);
        }
        let proves = statement.statement.kind == kind
            && self
                .host
                .trust(&self.host.owner_key()?)
                .departure(&person.id, &person.key, statement)
                .is_ok();
        if !proves {
            return Err(Refusal::InvalidSignature(called.into()));
        }
        self.changes.push(Change::Depart(statement.clone()));
        // The rows that say what they were here go too, so whoever holds one
        // is someone who is here.
        let organization = self.host.organization_ref();
        for row in self.host.facts.own_rows(&person.id, &organization) {
            self.changes.push(Change::RevokeRelation(row));
        }
        self.disconnect(&person.id);
        Ok(Reply::Done)
    }

    /// Closes what `person` has open, once their standing has ended.
    pub(super) fn disconnect(&mut self, person: &PrincipalId) {
        self.effects.push(Effect::CloseConnections {
            devices: self.host.facts.devices_of(person, MAX_DEVICES_ASKED),
        });
    }

    pub(super) fn person(&self, id: &PrincipalId) -> Result<Person, Refusal> {
        self.host.facts.person(id).ok_or(Refusal::UnknownPrincipal)
    }
}

/// Whom to forget at `now_ms`: everyone whose time ran out before they were
/// certified, and those who were turned away meanwhile. They never were
/// members and left nothing behind. At most a page of them at once: whoever
/// runs a host asks this now and then, and again while it names anyone.
pub fn forgotten(host: &Host<'_>, now_ms: i64) -> Vec<Change> {
    let mut found = Vec::new();
    let mut after = None;
    // Those who still wait may fill any number of pages before one who does
    // not. Each has a day at most, so there are never many.
    loop {
        let page = host.facts.uncertified(after.as_ref(), MAX_PAGE);
        let Some(last) = page.last() else {
            break;
        };
        after = Some(last.id.clone());
        found.extend(
            page.into_iter()
                .map(|person| person.id)
                .filter(|person| host.ran_out(person, now_ms)),
        );
        if found.len() >= MAX_PAGE {
            break;
        }
    }
    found.truncate(MAX_PAGE);
    found.into_iter().map(Change::Forget).collect()
}

/// A member as others may check them: every word here is signed by the
/// owner or by the member themselves.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedMember {
    pub certificate: MemberCertificate,
    pub devices: Vec<DeviceCertificate>,
    /// The proof that they are gone, when they are. They stay on the list,
    /// since what they wrote is still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub departure: Option<Departure>,
}

/// A page of the members, in id order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MembersPage {
    pub members: Vec<ListedMember>,
    /// The `after` of the next page, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<PrincipalId>,
}

impl Host<'_> {
    /// Whose organization it is. `None` before it was founded.
    pub(super) fn owner(&self) -> Option<Person> {
        let charter = self.facts.charter()?;
        self.facts.person(&charter.owner)
    }

    /// The key every certificate here goes back to.
    pub(super) fn owner_key(&self) -> Result<PublicKey, Refusal> {
        let owner = self.owner().ok_or(DenyReason::UnknownOrganization)?;
        Ok(owner.key)
    }

    pub(super) fn trust<'a>(&'a self, owner_key: &'a PublicKey) -> Trust<'a> {
        Trust {
            organization: self.organization,
            owner_key,
            keys: self.keys,
        }
    }

    pub(super) fn devices_of(&self, person: &PrincipalId) -> Vec<Device> {
        self.facts
            .devices_of(person, MAX_DEVICES_ASKED)
            .iter()
            .filter_map(|id| self.facts.device_record(id))
            .collect()
    }

    /// Whether someone waited to be certified until their time ran out. A
    /// member's standing has no such time.
    pub(super) fn ran_out(&self, person: &PrincipalId, now_ms: i64) -> bool {
        self.facts
            .principal(person)
            .and_then(|facts| facts.expires_at_ms)
            .is_some_and(|until| until <= now_ms)
    }

    /// Whether someone waits to be certified at `now_ms`: neither turned away
    /// nor out of time.
    pub(super) fn waits(&self, person: &PrincipalId, now_ms: i64) -> bool {
        let pending = self
            .facts
            .principal(person)
            .is_some_and(|facts| facts.standing == Standing::Pending);
        pending && !self.ran_out(person, now_ms)
    }

    /// Refuses a caller who has no place here, whatever they ask: a member
    /// who is gone, with the proof; someone who was turned away, without one;
    /// and someone who still waits. Of someone whose time ran out before they
    /// were a member the host knows nothing.
    ///
    /// It is asked before anything is looked at. A list shows such a caller
    /// nothing, and where its next page begins would still tell them what
    /// there is.
    pub(super) fn has_place(&self, caller: &PrincipalId, now_ms: i64) -> Result<(), Refusal> {
        if let Some(proof) = self.facts.departure(caller) {
            return Err(Refusal::Revoked {
                proof: Box::new(proof),
            });
        }
        let uncertified = self
            .facts
            .person(caller)
            .is_some_and(|person| person.certificate.is_none());
        if !uncertified {
            return Ok(());
        }
        if self.ran_out(caller, now_ms) {
            return Err(DenyReason::UnknownPrincipal.into());
        }
        if self.waits(caller, now_ms) {
            return Err(DenyReason::Standing.into());
        }
        Err(Refusal::JoinRefused)
    }

    /// A page of the members, for whoever may read the organization.
    pub(super) fn members_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Result<MembersPage, Refusal> {
        self.allow(
            actor,
            action::of(action::ORGANIZATION_READ),
            &self.organization_ref(),
            context,
        )?;
        let limit = limit.clamp(1, MAX_PAGE);
        let mut found = self.facts.certified(after, limit + 1);
        let more = found.len() > limit;
        found.truncate(limit);
        let next = found.last().filter(|_| more).map(|last| last.id.clone());
        let members = found
            .into_iter()
            .filter_map(|person| {
                Some(ListedMember {
                    devices: self
                        .devices_of(&person.id)
                        .into_iter()
                        .filter_map(|device| device.certificate)
                        .collect(),
                    departure: self.facts.departure(&person.id),
                    certificate: person.certificate?,
                })
            })
            .collect();
        Ok(MembersPage { members, next })
    }
}

impl Person {
    /// What the owner certifies of them, as `role`.
    pub(super) fn member(&self, role: RoleName) -> Member {
        Member {
            principal: self.id.clone(),
            person_key: self.key,
            role,
            handle: self.handle.clone(),
            display_name: self.display_name.clone(),
            serial: 1,
        }
    }
}
