//! The policy's vocabulary: actions, resource kinds and roles, as data.
//!
//! The evaluator reads an action's attributes and never names an action, so a
//! new action, kind or role is a row here or a row an adapter registers, not
//! a branch.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::id::{Action, InvalidToken, ResourceKind, RoleName};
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
    roles: BTreeMap<RoleName, BTreeSet<Action>>,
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

    pub fn actions(&self) -> impl Iterator<Item = (&Action, &ActionSpec)> {
        self.actions.iter()
    }

    pub fn role_actions(&self, role: &RoleName) -> Option<&BTreeSet<Action>> {
        self.roles.get(role)
    }

    /// The kind a role is given on: the one kind all its actions are asked
    /// on.
    pub fn role_kind(&self, role: &RoleName) -> Option<&ResourceKind> {
        let action = self.roles.get(role)?.iter().next()?;
        Some(&self.actions.get(action)?.on)
    }

    /// Whether holding `role` allows `action`. A reserved action is never
    /// granted by a role, whatever a stored role says.
    pub fn role_grants(&self, role: &RoleName, action: &Action) -> bool {
        self.roles
            .get(role)
            .is_some_and(|actions| actions.contains(action))
            && self.actions.get(action).is_some_and(|spec| !spec.reserved)
    }

    /// Whether `ancestor` is `kind` or a kind above it.
    pub fn is_same_or_ancestor(&self, ancestor: &ResourceKind, kind: &ResourceKind) -> bool {
        let mut current = Some(kind);
        for _ in 0..=MAX_ANCESTRY {
            match current {
                Some(found) if found == ancestor => return true,
                Some(found) => {
                    current = self.kinds.get(found).and_then(|spec| spec.parent.as_ref())
                }
                None => return false,
            }
        }
        false
    }

    /// Adds a resource kind. Its parent must already be defined, in the same
    /// sort of scope.
    pub fn with_kind(
        mut self,
        kind: &str,
        scope: ScopeKind,
        parent: Option<&str>,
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
        self.kinds.insert(kind, KindSpec { scope, parent });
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

    /// Adds a role. It may carry no reserved action, and all its actions
    /// must be asked on one kind, which is the kind the role is given on.
    pub fn with_role(mut self, role: &str, actions: &[&str]) -> Result<Self, PolicyError> {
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
        self.roles.insert(role, carried);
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
        assert!(policy.role_grants(&member, &read));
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
                .with_role("agent.helper", &["agent.manage"])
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
                .with_role("mixed", &["conversation.read", "dm.open"])
                .unwrap_err(),
            PolicyError::MixedRole {
                role: "mixed".into()
            }
        );
        assert_eq!(
            Policy::v1().with_role("nothing", &[]).unwrap_err(),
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
        let host = ResourceKind::new("host").expect("valid");
        let session = ResourceKind::new("session").expect("valid");
        assert!(policy.is_same_or_ancestor(&host, &session));
        assert!(!policy.is_same_or_ancestor(&session, &host));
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
