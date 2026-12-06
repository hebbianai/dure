//! The policy's vocabulary: actions, resource kinds and roles, as data.
//!
//! The evaluator reads an action's attributes and never names an action, so a
//! new action, kind or role is a row here or a row an adapter registers, not
//! a branch.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::id::{Action, InvalidToken, PrincipalKind, ResourceKind, RoleName};
use crate::resource::ScopeKind;

/// What the evaluator needs to know about one action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionSpec {
    /// The kind of resource the action is asked on.
    pub on: ResourceKind,
    /// Whether only the resource's owner may do it. No relation row can grant
    /// a reserved action.
    pub reserved: bool,
    /// Whether a row on an ancestor of the resource counts. Content actions
    /// never inherit: only rows on the conversation itself grant them.
    pub inherits: bool,
    /// Whether the person an agent is working for must be allowed too.
    pub requester_must_hold: bool,
    /// Whether a person in a team organization must make or confirm the
    /// request on a device that holds that organization's key.
    pub needs_attestation: bool,
    /// Whether the action exists only in a team organization.
    pub team_only: bool,
}

/// What the evaluator needs to know about one kind of resource.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KindSpec {
    pub scope: ScopeKind,
    pub parent: Option<ResourceKind>,
    /// Whether nothing above this kind reaches into it. A conversation is a
    /// boundary: what is inside one is granted by rows on that conversation
    /// or below, never by a row on its organization.
    pub boundary: bool,
}

/// A named bundle of actions, and the kinds of principal that may hold it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoleSpec {
    pub actions: BTreeSet<Action>,
    /// A row gives this role only to a principal of one of these kinds. A
    /// row for any other kind is refused when written and ignored when read.
    pub holders: BTreeSet<PrincipalKind>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PolicyError {
    Invalid(InvalidToken),
    Duplicate(String),
    UnknownKind(String),
    UnknownAction(String),
    /// A role may not carry a reserved action.
    ReservedInRole {
        role: String,
        action: String,
    },
    /// A role's actions must all be askable where the role is given.
    MixedRole {
        role: String,
    },
    EmptyRole(String),
    /// A role names the kinds of principal that may hold it, each one known.
    RoleHolders {
        role: String,
    },
}

impl fmt::Display for PolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => write!(formatter, "{error}"),
            Self::Duplicate(name) => write!(formatter, "{name} is already defined"),
            Self::UnknownKind(name) => write!(formatter, "unknown resource kind {name}"),
            Self::UnknownAction(name) => write!(formatter, "unknown action {name}"),
            Self::ReservedInRole { role, action } => {
                write!(
                    formatter,
                    "role {role} may not carry reserved action {action}"
                )
            }
            Self::MixedRole { role } => {
                write!(
                    formatter,
                    "role {role} mixes actions of different resource kinds"
                )
            }
            Self::EmptyRole(role) => write!(formatter, "role {role} carries no action"),
            Self::RoleHolders { role } => {
                write!(
                    formatter,
                    "role {role} must name known principal kinds as its holders"
                )
            }
        }
    }
}

impl std::error::Error for PolicyError {}

impl From<InvalidToken> for PolicyError {
    fn from(error: InvalidToken) -> Self {
        Self::Invalid(error)
    }
}

/// The vocabulary one evaluation runs against.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Policy {
    kinds: BTreeMap<ResourceKind, KindSpec>,
    actions: BTreeMap<Action, ActionSpec>,
    roles: BTreeMap<RoleName, RoleSpec>,
}

/// How deep a resource may sit below its root kind.
pub const MAX_ANCESTRY: usize = 8;

impl Policy {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn action(&self, action: &Action) -> Option<&ActionSpec> {
        self.actions.get(action)
    }

    pub fn kind(&self, kind: &ResourceKind) -> Option<&KindSpec> {
        self.kinds.get(kind)
    }

    pub fn kinds(&self) -> impl Iterator<Item = (&ResourceKind, &KindSpec)> {
        self.kinds.iter()
    }

    pub fn actions(&self) -> impl Iterator<Item = (&Action, &ActionSpec)> {
        self.actions.iter()
    }

    pub fn roles(&self) -> impl Iterator<Item = (&RoleName, &RoleSpec)> {
        self.roles.iter()
    }

    /// The kind a role is given on: the one kind all its actions are asked
    /// on.
    pub fn role_kind(&self, role: &RoleName) -> Option<&ResourceKind> {
        let action = self.roles.get(role)?.actions.iter().next()?;
        Some(&self.actions.get(action)?.on)
    }

    /// Whether `role` may be held by a principal of kind `holder`.
    pub fn role_admits(&self, role: &RoleName, holder: &PrincipalKind) -> bool {
        self.roles
            .get(role)
            .is_some_and(|spec| spec.holders.contains(holder))
    }

    /// Whether a row that gives `role` to a principal of kind `holder`
    /// allows `action`. A reserved action is never granted by a role,
    /// whatever a stored role says.
    pub fn role_grants(&self, role: &RoleName, holder: &PrincipalKind, action: &Action) -> bool {
        self.roles
            .get(role)
            .is_some_and(|spec| spec.actions.contains(action) && spec.holders.contains(holder))
            && self.actions.get(action).is_some_and(|spec| !spec.reserved)
    }

    /// Whether a row may give `role` on an object of kind `object`: on the
    /// role's own kind, or on a kind above it when every action of the role
    /// inherits and no boundary lies between the two.
    pub fn role_fits(&self, role: &RoleName, object: &ResourceKind) -> bool {
        let Some(spec) = self.roles.get(role) else {
            return false;
        };
        let Some(mut current) = self.role_kind(role) else {
            return false;
        };
        if current == object {
            return true;
        }
        let inherits = |action| self.actions.get(action).is_some_and(|spec| spec.inherits);
        if !spec.actions.iter().all(inherits) {
            return false;
        }
        for _ in 0..MAX_ANCESTRY {
            let Some(kind) = self.kinds.get(current) else {
                return false;
            };
            if kind.boundary {
                return false;
            }
            match &kind.parent {
                Some(parent) if parent == object => return true,
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }

    /// Adds a resource kind. Its parent must already be defined, in the same
    /// sort of scope.
    pub fn with_kind(
        self,
        kind: &str,
        scope: ScopeKind,
        parent: Option<&str>,
    ) -> Result<Self, PolicyError> {
        self.add_kind(kind, scope, parent, false)
    }

    /// Adds a resource kind that nothing above it reaches into
    /// ([`KindSpec::boundary`]).
    pub fn with_boundary_kind(
        self,
        kind: &str,
        scope: ScopeKind,
        parent: Option<&str>,
    ) -> Result<Self, PolicyError> {
        self.add_kind(kind, scope, parent, true)
    }

    fn add_kind(
        mut self,
        kind: &str,
        scope: ScopeKind,
        parent: Option<&str>,
        boundary: bool,
    ) -> Result<Self, PolicyError> {
        let kind = ResourceKind::new(kind)?;
        if self.kinds.contains_key(&kind) {
            return Err(PolicyError::Duplicate(kind.to_string()));
        }
        let parent = parent.map(ResourceKind::new).transpose()?;
        if let Some(parent) = &parent {
            match self.kinds.get(parent) {
                Some(spec) if spec.scope == scope => {}
                _ => return Err(PolicyError::UnknownKind(parent.to_string())),
            }
        }
        self.kinds.insert(
            kind,
            KindSpec {
                scope,
                parent,
                boundary,
            },
        );
        Ok(self)
    }

    /// Adds an action. The kind it is asked on must already be defined.
    pub fn with_action(mut self, action: &str, spec: ActionSpec) -> Result<Self, PolicyError> {
        let action = Action::new(action)?;
        if self.actions.contains_key(&action) {
            return Err(PolicyError::Duplicate(action.to_string()));
        }
        if !self.kinds.contains_key(&spec.on) {
            return Err(PolicyError::UnknownKind(spec.on.to_string()));
        }
        self.actions.insert(action, spec);
        Ok(self)
    }

    /// Adds a role. It may carry no reserved action, all its actions must be
    /// asked on one kind, which is the kind the role is given on, and it
    /// names the kinds of principal that may hold it.
    pub fn with_role(
        mut self,
        role: &str,
        actions: &[&str],
        holders: &[&str],
    ) -> Result<Self, PolicyError> {
        let role = RoleName::new(role)?;
        if self.roles.contains_key(&role) {
            return Err(PolicyError::Duplicate(role.to_string()));
        }
        let mut carried = BTreeSet::new();
        let mut on: Option<&ResourceKind> = None;
        for action in actions {
            let action = Action::new(*action)?;
            let Some(spec) = self.actions.get(&action) else {
                return Err(PolicyError::UnknownAction(action.to_string()));
            };
            if spec.reserved {
                return Err(PolicyError::ReservedInRole {
                    role: role.to_string(),
                    action: action.to_string(),
                });
            }
            if on.is_some_and(|kind| kind != &spec.on) {
                return Err(PolicyError::MixedRole {
                    role: role.to_string(),
                });
            }
            on = Some(&spec.on);
            carried.insert(action);
        }
        if carried.is_empty() {
            return Err(PolicyError::EmptyRole(role.to_string()));
        }
        let mut allowed = BTreeSet::new();
        for holder in holders {
            let holder = PrincipalKind::new(*holder)?;
            if !holder.is_known() {
                return Err(PolicyError::RoleHolders {
                    role: role.to_string(),
                });
            }
            allowed.insert(holder);
        }
        if allowed.is_empty() {
            return Err(PolicyError::RoleHolders {
                role: role.to_string(),
            });
        }
        self.roles.insert(
            role,
            RoleSpec {
                actions: carried,
                holders: allowed,
            },
        );
        Ok(self)
    }

    /// The team space's own vocabulary, version 1. Adapters add theirs on
    /// top: the phone hub registers the actions of its request kinds.
    pub fn v1() -> Self {
        super::v1::policy().expect("the built-in vocabulary is well formed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str) -> PrincipalKind {
        PrincipalKind::new(name).expect("valid")
    }

    fn spec(on: &str) -> ActionSpec {
        ActionSpec {
            on: ResourceKind::new(on).expect("valid"),
            reserved: false,
            inherits: false,
            requester_must_hold: false,
            needs_attestation: false,
            team_only: false,
        }
    }

    #[test]
    fn the_built_in_vocabulary_is_well_formed() {
        let policy = Policy::v1();
        let read = Action::new("conversation.read").expect("valid");
        assert!(
            policy
                .action(&read)
                .is_some_and(|spec| !spec.inherits && !spec.reserved)
        );
        let member = RoleName::new("conversation.member").expect("valid");
        assert!(policy.role_grants(&member, &kind("person"), &read));
        assert_eq!(
            policy.role_kind(&member).map(ResourceKind::as_str),
            Some("conversation")
        );
    }

    #[test]
    fn a_role_cannot_carry_a_reserved_action() {
        let policy = Policy::v1();
        assert_eq!(
            policy
                .with_role("agent.helper", &["agent.manage"], &["person"])
                .unwrap_err(),
            PolicyError::ReservedInRole {
                role: "agent.helper".into(),
                action: "agent.manage".into(),
            }
        );
    }

    #[test]
    fn a_role_is_given_on_one_kind() {
        assert_eq!(
            Policy::v1()
                .with_role("mixed", &["conversation.read", "dm.open"], &["person"])
                .unwrap_err(),
            PolicyError::MixedRole {
                role: "mixed".into()
            }
        );
        assert_eq!(
            Policy::v1()
                .with_role("nothing", &[], &["person"])
                .unwrap_err(),
            PolicyError::EmptyRole("nothing".into())
        );
    }

    #[test]
    fn an_adapter_adds_its_own_rows_without_touching_the_built_in_ones() {
        let policy = Policy::v1()
            .with_kind("host", ScopeKind::Home, None)
            .and_then(|policy| policy.with_kind("session", ScopeKind::Home, Some("host")))
            .and_then(|policy| {
                policy.with_action(
                    "terminal.input",
                    ActionSpec {
                        reserved: true,
                        ..spec("session")
                    },
                )
            })
            .expect("an adapter's rows register");
        let input = Action::new("terminal.input").expect("valid");
        assert!(policy.action(&input).is_some_and(|spec| spec.reserved));
        assert_eq!(Policy::v1().action(&input), None);
    }

    #[test]
    fn a_role_is_held_only_by_the_kinds_it_names() {
        let policy = Policy::v1();
        let owner = RoleName::new("organization.owner").expect("valid");
        let invite = Action::new("member.invite").expect("valid");
        assert!(policy.role_grants(&owner, &kind("person"), &invite));
        for other in ["agent", "bridge", "service", "invite"] {
            assert!(
                !policy.role_grants(&owner, &kind(other), &invite),
                "{other}"
            );
        }
        let seat = RoleName::new("agent.seat").expect("valid");
        assert!(policy.role_admits(&seat, &kind("agent")));
        assert!(!policy.role_admits(&seat, &kind("person")));

        for holders in [&[][..], &["hologram"][..]] {
            assert_eq!(
                Policy::v1()
                    .with_role("conversation.guest", &["conversation.read"], holders)
                    .unwrap_err(),
                PolicyError::RoleHolders {
                    role: "conversation.guest".into()
                }
            );
        }
    }

    /// Kinds below a conversation, and one role per shape, registered the
    /// way a later slice registers messages.
    fn with_messages() -> Policy {
        let inherits = |on| ActionSpec {
            inherits: true,
            ..spec(on)
        };
        Policy::v1()
            .with_kind("message", ScopeKind::Organization, Some("conversation"))
            .and_then(|policy| {
                policy.with_kind("space", ScopeKind::Organization, Some("organization"))
            })
            .and_then(|policy| policy.with_kind("file", ScopeKind::Organization, Some("space")))
            .and_then(|policy| policy.with_action("message.pin", inherits("message")))
            .and_then(|policy| policy.with_action("message.flag", spec("message")))
            .and_then(|policy| policy.with_action("file.browse", inherits("file")))
            .and_then(|policy| policy.with_role("message.pinner", &["message.pin"], &["person"]))
            .and_then(|policy| policy.with_role("message.flagger", &["message.flag"], &["person"]))
            .and_then(|policy| policy.with_role("file.reader", &["file.browse"], &["person"]))
            .expect("the rows register")
    }

    #[test]
    fn a_role_fits_its_own_kind_and_kinds_above_it_up_to_a_boundary() {
        let policy = with_messages();
        let fits = |role: &str, object: &str| {
            policy.role_fits(
                &RoleName::new(role).expect("valid"),
                &ResourceKind::new(object).expect("valid"),
            )
        };

        // On its own kind, always.
        assert!(fits("conversation.member", "conversation"));
        assert!(fits("message.flagger", "message"));
        // Above it, only when every action inherits.
        assert!(fits("message.pinner", "conversation"));
        assert!(!fits("message.flagger", "conversation"));
        // A conversation is a boundary: nothing on the organization reaches
        // a conversation or anything inside one.
        assert!(!fits("message.pinner", "organization"));
        assert!(!fits("conversation.member", "organization"));
        // Where no boundary lies between, an ancestor of any height fits.
        assert!(fits("file.reader", "space"));
        assert!(fits("file.reader", "organization"));
        // Never below, beside, or for a role nobody defined.
        assert!(!fits("conversation.member", "message"));
        assert!(!fits("file.reader", "conversation"));
        assert!(!fits("conversation.janitor", "conversation"));
    }

    #[test]
    fn a_kind_needs_a_defined_parent_in_the_same_sort_of_scope() {
        assert_eq!(
            Policy::v1()
                .with_kind("file", ScopeKind::Organization, Some("project"))
                .unwrap_err(),
            PolicyError::UnknownKind("project".into())
        );
        assert_eq!(
            Policy::v1()
                .with_kind("session", ScopeKind::Home, Some("organization"))
                .unwrap_err(),
            PolicyError::UnknownKind("organization".into())
        );
        assert_eq!(
            Policy::v1()
                .with_action("space.read", spec("space"))
                .unwrap_err(),
            PolicyError::UnknownKind("space".into())
        );
    }
}
