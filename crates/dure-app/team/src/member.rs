//! The people of a team organization and how they came to it, as its host
//! records them.
//!
//! Ids are the host's and keys are the people's. What a host says of someone
//! is believed by others only as far as a certificate says it too, so the
//! certificates are kept beside what they certify.

use crate::id::{
    DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, PrincipalId, PrincipalKind,
};
use crate::identity::{
    Commitment, DeviceCertificate, InviteStatement, JoinRequest, MemberCertificate, MemberDevice,
    PublicKey, Random,
};
use crate::principal::{
    DeviceFacts, OrganizationFacts, OrganizationKind, PrincipalFacts, Standing,
};
use crate::resource::Scope;

/// The most devices one person has. They have the one they came on: nothing
/// adds another yet.
pub const MAX_DEVICES: usize = 1;

/// What an organization was founded as.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Charter {
    pub name: String,
    pub kind: OrganizationKind,
    /// Whose organization it is. In a team organization their key is what
    /// every certificate goes back to.
    pub owner: PrincipalId,
}

impl Charter {
    /// The organization as the policy needs to know it.
    pub fn facts(&self) -> OrganizationFacts {
        OrganizationFacts {
            kind: self.kind,
            person: (self.kind == OrganizationKind::Personal).then(|| self.owner.clone()),
        }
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
    /// The owner's word that they are a member. `None` while they wait for
    /// it. Whoever has one stays on record for good, since what they wrote
    /// does.
    pub certificate: Option<MemberCertificate>,
    /// How they joined. `None` for who founded the organization.
    pub join: Option<Join>,
}

/// What the owner needs to know of a join to tell whether it is the one they
/// invited.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Join {
    pub invite: InviteId,
    pub request: JoinRequest,
    pub joiner_random: Random,
    pub host_random: Random,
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
    /// The one join that was begun with it. Nobody begins another.
    pub attempt: Option<Attempt>,
}

/// A join as far as its first two frames: what the joiner fixed, and what
/// the host answered.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attempt {
    pub commitment: Commitment,
    pub random: Random,
    /// The ids the joiner and their device will have.
    pub principal: PrincipalId,
    pub device: DeviceId,
}

impl Invite {
    /// When it ends. One whose time is too far off to count never began.
    pub fn expires_at_ms(&self) -> i64 {
        i64::try_from(self.statement.statement.expires_at_ms).unwrap_or(0)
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
