//! The people of an organization: founding one with its owner, taking
//! someone in and out, and the directory that lists them.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Caller, Change, Effect, Host, IdSource, Refusal, Reply};
use crate::conversation::check_called;
use crate::id::{DeviceId, Handle, PrincipalId, PrincipalKind, RoleName};
use crate::identity::PublicKey;
use crate::names::{action, role};
use crate::policy::{Actor, Context, MAX_PAGE};
use crate::principal::{
    Device, DeviceKind, Keystore, OrganizationFacts, OrganizationKind, Person, PrincipalFacts,
    Standing, Tombstone,
};

/// The most devices one person has. They have the one they came on:
/// nothing adds another yet.
pub const MAX_DEVICES: usize = 1;

/// What someone's app says of them when it brings them in. The host gives
/// them and their device their ids.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Newcomer {
    pub handle: Handle,
    pub display_name: String,
    /// Their key in this organization.
    pub key: PublicKey,
    pub device: NewDevice,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDevice {
    pub key: PublicKey,
    pub kind: DeviceKind,
    pub keystore: Keystore,
}

/// What a team organization is made from. It names no id: the store it is
/// founded in was made for a new one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Founding {
    pub name: String,
    pub owner: Newcomer,
}

/// A team organization that was decided on, and what to write for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Founded {
    pub owner: PrincipalId,
    pub device: DeviceId,
    pub changes: Vec<Change>,
}

/// Decides a new team organization, in a store that holds none yet: its
/// name and its owner, on the one device they founded it on. A store that
/// holds an organization is left as it is, whoever asks.
pub fn found(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    context: &Context,
    founding: &Founding,
) -> Result<Founded, Refusal> {
    // There is nobody here yet to ask the policy about. What managing an
    // organization needs of a person, making one does too.
    context.attested.suffices(false)?;
    if host.facts.organization(host.organization).is_some() {
        return Err(Refusal::AlreadyFounded);
    }
    check_called(&founding.name).map_err(|why| Refusal::InvalidName(why.into()))?;

    let owner = ids.principal();
    let caller = Caller {
        principal: owner.clone(),
        device: None,
        home: None,
        acting: None,
        context: context.clone(),
    };
    let mut draft = Draft::new(host, ids, &caller);
    draft.changes.push(Change::Found {
        name: founding.name.clone(),
        facts: OrganizationFacts {
            kind: OrganizationKind::Team,
            person: None,
        },
    });
    let device = draft.take_in(&owner, &founding.owner, Standing::Active, None)?;
    // An owner is a member too: what an open channel gives members, and
    // what a conversation asks of one, holds for them.
    for name in [role::ORGANIZATION_OWNER, role::ORGANIZATION_MEMBER] {
        draft.grant_to(&owner, name, &host.organization_ref())?;
    }
    Ok(Founded {
        owner,
        device,
        changes: draft.finish(),
    })
}

impl Draft<'_> {
    /// Puts a newcomer in the directory under `id`, with the one device
    /// they came on. They hold no role yet.
    pub(super) fn take_in(
        &mut self,
        id: &PrincipalId,
        newcomer: &Newcomer,
        standing: Standing,
        expires_at_ms: Option<i64>,
    ) -> Result<DeviceId, Refusal> {
        newcomer.check()?;
        self.changes.push(Change::AddPerson {
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::PERSON),
                standing,
                owner: None,
                expires_at_ms,
            },
            person: Person {
                id: id.clone(),
                handle: newcomer.handle.clone(),
                display_name: newcomer.display_name.clone(),
                key: newcomer.key,
            },
        });
        let device = self.ids.device();
        self.changes.push(Change::AddDevice(Device {
            id: device.clone(),
            principal: id.clone(),
            key: newcomer.device.key,
            kind: newcomer.device.kind,
            keystore: newcomer.device.keystore,
            standing: Standing::Active,
            added_at_ms: self.context.now_ms,
        }));
        Ok(device)
    }

    pub(super) fn remove_member(
        &mut self,
        actor: &Actor,
        person: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_REVOKE, &self.host.organization_ref())?;
        self.host
            .facts
            .person(person)
            .ok_or(Refusal::UnknownPrincipal)?;
        self.take_out(person, &actor.principal)
    }

    pub(super) fn leave_organization(&mut self, actor: &Actor) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::ORGANIZATION_LEAVE,
            &self.host.organization_ref(),
        )?;
        self.take_out(&actor.principal, &actor.principal)
    }

    /// Ends `person`'s standing for good, at the word of `by`. Standing is
    /// asked before any row, so every place they had is closed at once,
    /// however many there are.
    fn take_out(&mut self, person: &PrincipalId, by: &PrincipalId) -> Result<Reply, Refusal> {
        if self.host.facts.tombstone(person).is_some() {
            return Ok(Reply::Done);
        }
        let organization = self.host.organization_ref();
        if self.holds(person, role::ORGANIZATION_OWNER, &organization)
            && !self.another_owner_than(person)
        {
            return Err(Refusal::LastOwner);
        }
        self.changes.push(Change::Remove(Tombstone {
            person: person.clone(),
            by: by.clone(),
            at_ms: self.context.now_ms,
        }));
        // The rows that say what they were here go too, so whoever holds one
        // is someone who is here.
        for row in self.host.facts.own_rows(person, &organization) {
            self.changes.push(Change::RevokeRelation(row));
        }
        let devices = self.host.facts.devices_of(person, MAX_DEVICES);
        self.effects.push(Effect::CloseConnections {
            devices: devices.into_iter().map(|device| device.id).collect(),
        });
        Ok(Reply::Done)
    }

    /// Whether someone other than `person` owns the organization now.
    fn another_owner_than(&self, person: &PrincipalId) -> bool {
        let owners = self.host.facts.holders(
            &self.host.organization_ref(),
            Some(&role::of(role::ORGANIZATION_OWNER)),
            None,
            MAX_PAGE,
        );
        owners
            .iter()
            .any(|owner| owner != person && self.may(owner, action::MEMBER_REVOKE))
    }
}

impl Newcomer {
    fn check(&self) -> Result<(), Refusal> {
        check_called(&self.display_name).map_err(|why| Refusal::InvalidName(why.into()))?;
        let refused = match self.device.kind {
            DeviceKind::Desktop | DeviceKind::Phone => None,
            DeviceKind::Backend => Some("holds_no_person_key"),
            DeviceKind::Unknown => Some("unknown_kind"),
        };
        // A device that signs with the person's key could not be taken away
        // without taking the person's key too.
        let refused = refused.or((self.device.key == self.key).then_some("same_key"));
        refused.map_or(Ok(()), |why| Err(Refusal::InvalidDevice(why.into())))
    }
}

/// Someone in the directory, and what they are in the organization now.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    #[serde(flatten)]
    pub person: Person,
    pub standing: Standing,
    /// The roles they hold in the organization. None once removed.
    pub roles: Vec<RoleName>,
}

/// A page of the directory, in id order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeoplePage {
    pub people: Vec<Member>,
    /// The `after` of the next page, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<PrincipalId>,
}

impl Host<'_> {
    /// A page of the directory, for whoever may read the organization:
    /// everyone who is in it, and everyone who was, since what they wrote
    /// is still there. Someone not yet confirmed is not in it.
    pub(super) fn people_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Result<PeoplePage, Refusal> {
        self.allow(
            actor,
            action::of(action::ORGANIZATION_READ),
            &self.organization_ref(),
            context,
        )?;
        let limit = limit.clamp(1, MAX_PAGE);
        let mut found = self.facts.people(after, limit + 1);
        let more = found.len() > limit;
        found.truncate(limit);
        let next = found.last().filter(|_| more).map(|last| last.id.clone());
        let people = found
            .into_iter()
            .filter_map(|person| self.member(person))
            .collect();
        Ok(PeoplePage { people, next })
    }

    fn member(&self, person: Person) -> Option<Member> {
        let standing = self.facts.principal(&person.id)?.standing;
        let mut roles: Vec<RoleName> = match standing {
            Standing::Active => self
                .facts
                .own_rows(&person.id, &self.organization_ref())
                .into_iter()
                .map(|row| row.role)
                .collect(),
            Standing::Removed => Vec::new(),
            Standing::Pending | Standing::Unknown => return None,
        };
        roles.sort();
        Some(Member {
            person,
            standing,
            roles,
        })
    }
}
