//! Who acts, as the policy needs to know them.

use serde::{Deserialize, Serialize};

use crate::id::{PrincipalId, PrincipalKind};
use crate::resource::Scope;

impl PrincipalKind {
    pub const PERSON: &'static str = "person";
    pub const AGENT: &'static str = "agent";
    pub const BRIDGE: &'static str = "bridge";
    pub const SERVICE: &'static str = "service";
    pub const INVITE: &'static str = "invite";

    /// Whether this build knows the kind. A kind it does not know is the
    /// least trusted: it holds no role.
    pub fn is_known(&self) -> bool {
        matches!(
            self.as_str(),
            Self::PERSON | Self::AGENT | Self::BRIDGE | Self::SERVICE | Self::INVITE
        )
    }

    pub fn is(&self, kind: &str) -> bool {
        self.as_str() == kind
    }
}

/// Whether a principal or device may act at all.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    Active,
    /// Joined, and waiting for an owner to confirm.
    Pending,
    Removed,
    /// A standing this build does not know. It is never active.
    #[serde(other)]
    Unknown,
}

/// A principal, as its scope's host records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrincipalFacts {
    pub scope: Scope,
    pub kind: PrincipalKind,
    pub standing: Standing,
    /// The person an agent belongs to. Every agent has exactly one.
    pub owner: Option<PrincipalId>,
    /// When the standing ends by itself, as an invite's does.
    pub expires_at_ms: Option<i64>,
}

/// A device, as its principal's host records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceFacts {
    pub principal: PrincipalId,
    pub standing: Standing,
    /// When the device's key reaches its maximum age.
    pub expires_at_ms: Option<i64>,
    pub keystore: Keystore,
}

/// What guards a device's keys, as the device said when it came.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Keystore {
    /// The operating system lets only the app itself use them.
    Bound,
    /// Any process of the same user can use them, or copy them. What such a
    /// device signs is not yet its person's word: they must be there.
    Unbound,
    /// A class this build does not know. It counts as unbound.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationKind {
    /// One person and the agents that person owns. Nobody else, ever.
    Personal,
    Team,
    /// A kind this build does not know. It admits nobody.
    #[serde(other)]
    Unknown,
}

/// An organization, as the policy needs to know it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrganizationFacts {
    pub kind: OrganizationKind,
    /// A personal organization's one person.
    pub person: Option<PrincipalId>,
}

impl OrganizationFacts {
    /// Whether `principal` can be part of this organization at all. A
    /// personal organization admits its person and the agents that person
    /// owns, and nobody else: no invitee, no bridge, no other person's agent.
    pub fn admits(&self, id: &PrincipalId, principal: &PrincipalFacts) -> bool {
        match self.kind {
            OrganizationKind::Team => true,
            OrganizationKind::Unknown => false,
            OrganizationKind::Personal => self.person.as_ref().is_some_and(|person| {
                (principal.kind.is(PrincipalKind::PERSON) && id == person)
                    || (principal.kind.is(PrincipalKind::AGENT)
                        && principal.owner.as_ref() == Some(person))
            }),
        }
    }
}
