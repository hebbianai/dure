//! Who acts, as the policy needs to know them.

use serde::{Deserialize, Serialize};

use crate::id::{DeviceKind, KeystoreClass, PrincipalId, PrincipalKind};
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

impl PrincipalFacts {
    /// The same person once the owner made them a member: here until they
    /// are gone, and no longer until a time.
    pub fn certified(self) -> Self {
        Self {
            standing: Standing::Active,
            expires_at_ms: None,
            ..self
        }
    }

    /// The same one once their standing has ended. When it would have ended
    /// by itself stays as it was.
    pub fn removed(self) -> Self {
        Self {
            standing: Standing::Removed,
            ..self
        }
    }
}

/// A device, as its principal's host records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceFacts {
    pub principal: PrincipalId,
    pub standing: Standing,
    /// When the device's key reaches its maximum age.
    pub expires_at_ms: Option<i64>,
    pub keystore: KeystoreClass,
}

impl KeystoreClass {
    /// The operating system lets only the app itself use the keys.
    pub const OS_BOUND: &'static str = "os_bound";
    /// Other programs of the same user can read the keys.
    pub const OS_UNBOUND: &'static str = "os_unbound";
    /// The keys are in a plain file, as in a disposable test root.
    pub const FILE: &'static str = "file";
}

impl DeviceKind {
    pub const DESKTOP: &'static str = "desktop";
}

impl DeviceFacts {
    /// Whether it may be used at `now_ms`: it was not revoked, and its key
    /// has not run out.
    pub fn in_use(&self, now_ms: i64) -> bool {
        self.standing == Standing::Active
            && self.expires_at_ms.is_none_or(|expires| expires > now_ms)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationKind {
    /// One person and the agents that person owns. Nobody else, ever.
    Personal,
    Team,
    /// A workspace founded from Work for one agent's guest questions.
    AgentQuestions,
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
            OrganizationKind::Team | OrganizationKind::AgentQuestions => true,
            OrganizationKind::Unknown => false,
            OrganizationKind::Personal => self.person.as_ref().is_some_and(|person| {
                (principal.kind.is(PrincipalKind::PERSON) && id == person)
                    || (principal.kind.is(PrincipalKind::AGENT)
                        && principal.owner.as_ref() == Some(person))
            }),
        }
    }
}
