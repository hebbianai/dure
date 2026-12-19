//! The people of a team organization and how they came to it, as its host
//! records them.
//!
//! Ids are the host's and keys are the people's. Who is in is said by the
//! membership log, which its owners sign and every app checks for itself.
//! These records are what a host needs beside it: who waits to be let in, on
//! which device each person is, and which invites there are.

use crate::id::{
    DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, PrincipalId, PrincipalKind, ResourceId,
    RoleName,
};
use crate::identity::{
    Commitment, DeviceCertificate, Gone, InviteStatement, JoinAnswer, JoinRequest, LoggedPerson,
    Member, MemberDevice, PublicKey, Random,
};
use crate::principal::{
    DeviceFacts, OrganizationFacts, OrganizationKind, PrincipalFacts, Standing,
};
use crate::resource::Scope;

/// After how many verified hellos an invite is spent, if nobody joined.
pub const MAX_INVITE_HELLOS: u32 = 10;

/// What an organization was founded as.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Charter {
    pub name: String,
    pub kind: OrganizationKind,
    /// Who created it. In a team organization the membership log begins
    /// with their word on themselves, under the key every app pins.
    pub root: PrincipalId,
}

impl Charter {
    /// The organization as the policy needs to know it.
    pub fn facts(&self) -> OrganizationFacts {
        OrganizationFacts {
            kind: self.kind,
            person: (self.kind == OrganizationKind::Personal).then(|| self.root.clone()),
        }
    }

    /// The one person a personal organization is founded for, as the policy
    /// knows them in `scope`: in it from its founding, for good. Its charter
    /// is all there is of them. Nobody signs there, so they have no key, no
    /// membership log lets them in and nothing ever takes them out (#2651).
    /// A team organization's people come by its log instead: `None`.
    pub fn person(&self, scope: &Scope) -> Option<(PrincipalId, PrincipalFacts)> {
        (self.kind == OrganizationKind::Personal).then(|| {
            let facts = PrincipalFacts {
                scope: scope.clone(),
                kind: PrincipalKind::known(PrincipalKind::PERSON),
                standing: Standing::Active,
                owner: None,
                expires_at_ms: None,
            };
            (self.root.clone(), facts)
        })
    }
}

/// Someone who is in the organization, was, or waits to be.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Person {
    pub id: PrincipalId,
    /// Their key here. They have another in every organization, so two hosts
    /// cannot tell that they are one person.
    pub key: PublicKey,
    pub handle: Handle,
    pub display_name: String,
    /// What they are in the organization, or were invited to be.
    pub role: RoleName,
    /// The entry of the membership log that let them in. `None` while they
    /// wait for it. Whoever has one stays on record for good, since what
    /// they wrote does.
    pub came: Option<u64>,
    pub gone: Option<Gone>,
    /// How they asked to join. `None` for who founded the organization, and
    /// for someone a host learned of only from the log.
    pub join: Option<Join>,
}

impl Person {
    /// What an owner certifies of them.
    pub fn member(&self) -> Member {
        Member {
            principal: self.id.clone(),
            person_key: self.key,
            role: self.role.clone(),
            handle: self.handle.clone(),
            display_name: self.display_name.clone(),
        }
    }

    /// The person as the membership log has them, once it does.
    pub fn logged(&self) -> Option<LoggedPerson> {
        Some(LoggedPerson {
            member: self.member(),
            came: Some(self.came?),
            gone: self.gone,
        })
    }
}

/// How someone asked to join: what the two apps told each other through the
/// host, which carries it and decides nothing in it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Join {
    pub invite: InviteId,
    pub commitment: Commitment,
    pub request: JoinRequest,
    /// The answer of the owner who made the invite. There is only ever one.
    pub answer: Option<JoinAnswer>,
    /// What the joiner committed to, shown once there was an answer.
    pub random: Option<Random>,
    /// The channels they were invited to and not brought into when they were
    /// confirmed, as the owner was told.
    pub left_out: Vec<ResourceId>,
}

/// A device of a person.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Device {
    pub id: DeviceId,
    pub principal: PrincipalId,
    /// What it proves itself with. The host keeps no secret of it.
    pub key: PublicKey,
    pub kind: DeviceKind,
    pub keystore: KeystoreClass,
    pub added_at_ms: i64,
    /// How often a connection was opened with its key. It only rises, so an
    /// app sees when its key was used somewhere else.
    pub uses: u64,
    /// Its person's word that it is theirs. `None` until an organization
    /// that was just founded is sealed.
    pub certificate: Option<DeviceCertificate>,
}

impl Device {
    /// What its person certifies of it.
    pub(crate) fn certified(&self) -> MemberDevice {
        MemberDevice {
            principal: self.principal.clone(),
            device: self.id.clone(),
            device_key: self.key,
            device_kind: self.kind.clone(),
            keystore_class: self.keystore.clone(),
        }
    }

    /// The device as the policy needs to know it. It stands for as long as
    /// its person does.
    pub fn facts(&self) -> DeviceFacts {
        DeviceFacts {
            principal: self.principal.clone(),
            standing: Standing::Active,
            expires_at_ms: None,
            keystore: self.keystore.clone(),
        }
    }
}

/// An invitation for one person. As a principal it may do one thing: join.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invite {
    pub id: InviteId,
    pub statement: InviteStatement,
    /// How often a connection was opened with its key.
    pub hellos: u32,
    pub cancelled: bool,
    /// The one join that was begun with it. Nobody begins another.
    pub attempt: Option<Attempt>,
}

/// A join as far as its first two frames: what the joiner fixed, and what
/// the host named.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attempt {
    pub commitment: Commitment,
    /// The ids the joiner and their device will have.
    pub principal: PrincipalId,
    pub device: DeviceId,
}

impl Invite {
    /// When it ends. One whose time is too far off to count never began.
    pub fn expires_at_ms(&self) -> i64 {
        i64::try_from(self.statement.statement.expires_at_ms).unwrap_or(0)
    }

    /// Whether someone may still come with it, as far as it says itself.
    pub fn is_open(&self, now_ms: i64) -> bool {
        self.attempt.is_none()
            && !self.cancelled
            && self.hellos < MAX_INVITE_HELLOS
            && self.expires_at_ms() > now_ms
    }

    /// The invite as the principal it is.
    pub fn facts(&self, scope: Scope) -> PrincipalFacts {
        PrincipalFacts {
            scope,
            kind: PrincipalKind::known(PrincipalKind::INVITE),
            standing: Standing::Active,
            owner: None,
            expires_at_ms: Some(self.expires_at_ms()),
        }
    }
}
