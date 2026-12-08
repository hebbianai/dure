//! The policy's vocabulary: actions, resource kinds and roles, as data.
//!
//! The evaluator reads an action's attributes and never names an action, so a
//! new action, kind or role is a row here or a row an adapter registers, not
//! a branch.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::id::{Action, InvalidToken, KeystoreClass, PrincipalKind, ResourceKind, RoleName};
use crate::policy::authorize::Attested;
use crate::resource::ScopeKind;

/// What the evaluator needs to know about one action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionSpec {
    /// The kind of resource the action is asked on.
    pub on: ResourceKind,
    /// Whether only the person who owns the resource may do it. No relation
    /// row can grant a reserved action.
    pub reserved: bool,
    /// Whether a row on an ancestor of the resource counts, up to the first
    /// boundary. What is asked on a conversation itself never inherits.
    pub inherits: bool,
    /// Whether the actor must also be the one who made the resource, as the
    /// author of a message is. A grant is still needed.
    pub author_only: bool,
    /// Whether the person an agent is working for must be allowed too.
    pub requester_must_hold: bool,
    /// Whether a person in a team organization must make or confirm the
    /// request on a device that holds that organization's key.
    pub needs_attestation: bool,
    /// Whether that person must also be there when they do, as the device's
    /// operating system checks.
    pub needs_presence: bool,
    /// Whether the action exists only in a team organization.
    pub team_only: bool,
}

impl ActionSpec {
    /// An action asked on `kind`, with every attribute off.
    pub fn on(kind: &str) -> Result<Self, InvalidToken> {
        Ok(Self {
            on: ResourceKind::new(kind)?,
            reserved: false,
            inherits: false,
            author_only: false,
            requester_must_hold: false,
            needs_attestation: false,
            needs_presence: false,
            team_only: false,
        })
    }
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

/// A named bundle of actions, given on one kind of resource to some kinds of
/// principal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoleSpec {
    /// The kind of resource a row gives the role on. Each action is asked on
    /// this kind, or on a kind below it that it inherits from.
    pub on: ResourceKind,
    pub actions: BTreeSet<Action>,
    /// A row gives this role only to a principal of one of these kinds. A
    /// row for any other kind is refused when written and ignored when read.
    pub holders: BTreeSet<PrincipalKind>,
    /// A role the holder must also hold on the same object, by a row of its
    /// own, for this one to count: a moderator is a member first.
    pub requires: Option<RoleName>,
}

/// One role, as the vocabulary is told about it.
#[derive(Clone, Copy, Debug)]
pub struct RoleDef<'a> {
    pub name: &'a str,
    pub on: &'a str,
    pub actions: &'a [&'a str],
    pub holders: &'a [&'a str],
    pub requires: Option<&'a str>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PolicyError {
    Invalid(InvalidToken),
    Duplicate(String),
    UnknownKind(String),
    UnknownAction(String),
    UnknownRole(String),
    /// A role may not carry a reserved action.
    ReservedInRole {
        role: String,
        action: String,
    },
    /// A role's action must be asked on the role's kind, or on a kind below
    /// it that the action inherits from without crossing a boundary.
    OutOfReach {
        role: String,
        action: String,
    },
    EmptyRole(String),
    /// A role names the kinds of principal that may hold it, each one known.
    RoleHolders {
        role: String,
    },
    /// The role a role requires is given on the same kind, to at least the
    /// same kinds of principal.
    RoleRequires {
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
            Self::UnknownRole(name) => write!(formatter, "unknown role {name}"),
            Self::ReservedInRole { role, action } => {
                write!(
                    formatter,
                    "role {role} may not carry reserved action {action}"
                )
            }
            Self::OutOfReach { role, action } => {
                write!(
                    formatter,
                    "role {role} cannot carry {action} from where it is given"
                )
            }
            Self::EmptyRole(role) => write!(formatter, "role {role} carries no action"),
            Self::RoleHolders { role } => {
                write!(
                    formatter,
                    "role {role} must name known principal kinds as its holders"
                )
            }
            Self::RoleRequires { role } => {
                write!(
                    formatter,
                    "role {role} requires a role its holders cannot hold there"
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
    bound_keystores: BTreeSet<KeystoreClass>,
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

    pub fn role(&self, role: &RoleName) -> Option<&RoleSpec> {
        self.roles.get(role)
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

    /// The keystore classes that let only the app itself use a key.
    pub fn bound_keystores(&self) -> impl Iterator<Item = &KeystoreClass> {
        self.bound_keystores.iter()
    }

    /// What a request proved, once what guards the device's keys is taken
    /// into account. Where another program could have used them, neither a
    /// signature nor what it says of the person is their word. Asked about a
    /// person and not about a request of theirs, there is no device to
    /// doubt.
    pub(crate) fn proved(&self, keystore: Option<&KeystoreClass>, said: Attested) -> Attested {
        match keystore {
            Some(class) if !self.bound_keystores.contains(class) => Attested::No,
            _ => said,
        }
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
    /// role's own kind, or on a kind above it that every action of the role
    /// still reaches.
    pub fn role_fits(&self, role: &RoleName, object: &ResourceKind) -> bool {
        self.roles.get(role).is_some_and(|spec| {
            &spec.on == object
                || spec.actions.iter().all(|action| {
                    self.actions
                        .get(action)
                        .is_some_and(|action| self.reaches(action, object))
                })
        })
    }

    /// Whether a row on an object of kind `object` can grant `action`: the
    /// action is asked on that kind, or it inherits and no boundary lies
    /// between the kind it is asked on and `object`. The boundary may be the
    /// object itself: a row on a conversation reaches its messages, and a
    /// row on the organization reaches neither.
    fn reaches(&self, action: &ActionSpec, object: &ResourceKind) -> bool {
        if &action.on == object {
            return true;
        }
        if !action.inherits {
            return false;
        }
        let mut current = &action.on;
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

    /// Takes what a device of this keystore class signs as its person's
    /// word.
    pub fn with_bound_keystore(mut self, class: &str) -> Result<Self, PolicyError> {
        self.bound_keystores.insert(KeystoreClass::new(class)?);
        Ok(self)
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

    /// Adds a role. It carries no reserved action, each action reaches the
    /// kind the role is given on, its holders are known kinds of principal,
    /// and a role it requires is one its holders can hold on the same kind.
    pub fn with_role(mut self, def: RoleDef<'_>) -> Result<Self, PolicyError> {
        let role = RoleName::new(def.name)?;
        let named = || def.name.to_string();
        if self.roles.contains_key(&role) {
            return Err(PolicyError::Duplicate(named()));
        }
        let on = ResourceKind::new(def.on)?;
        if !self.kinds.contains_key(&on) {
            return Err(PolicyError::UnknownKind(on.to_string()));
        }

        let mut actions = BTreeSet::new();
        for action in def.actions {
            let action = Action::new(*action)?;
            let Some(spec) = self.actions.get(&action) else {
                return Err(PolicyError::UnknownAction(action.to_string()));
            };
            if spec.reserved {
                return Err(PolicyError::ReservedInRole {
                    role: named(),
                    action: action.to_string(),
                });
            }
            if !self.reaches(spec, &on) {
                return Err(PolicyError::OutOfReach {
                    role: named(),
                    action: action.to_string(),
                });
            }
            actions.insert(action);
        }
        if actions.is_empty() {
            return Err(PolicyError::EmptyRole(named()));
        }

        let mut holders = BTreeSet::new();
        for holder in def.holders {
            let holder = PrincipalKind::new(*holder)?;
            if !holder.is_known() {
                return Err(PolicyError::RoleHolders { role: named() });
            }
            holders.insert(holder);
        }
        if holders.is_empty() {
            return Err(PolicyError::RoleHolders { role: named() });
        }

        let requires = def.requires.map(RoleName::new).transpose()?;
        if let Some(required) = &requires {
            let Some(spec) = self.roles.get(required) else {
                return Err(PolicyError::UnknownRole(required.to_string()));
            };
            if spec.on != on || !holders.is_subset(&spec.holders) {
                return Err(PolicyError::RoleRequires { role: named() });
            }
        }

        self.roles.insert(
            role,
            RoleSpec {
                on,
                actions,
                holders,
                requires,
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
        ActionSpec::on(on).expect("valid")
    }

    fn role<'a>(name: &'a str, on: &'a str, actions: &'a [&'a str]) -> RoleDef<'a> {
        RoleDef {
            name,
            on,
            actions,
            holders: &["person"],
            requires: None,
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
            policy.role(&member).map(|spec| spec.on.as_str()),
            Some("conversation")
        );
    }

    #[test]
    fn a_role_cannot_carry_a_reserved_action() {
        assert_eq!(
            Policy::v1()
                .with_role(role("agent.helper", "agent", &["agent.manage"]))
                .unwrap_err(),
            PolicyError::ReservedInRole {
                role: "agent.helper".into(),
                action: "agent.manage".into(),
            }
        );
    }

    #[test]
    fn a_role_carries_only_actions_that_reach_the_kind_it_is_given_on() {
        // An organization action cannot be carried from a conversation, nor a
        // conversation action from the organization above its boundary.
        for (on, action) in [
            ("conversation", "dm.open"),
            ("organization", "conversation.read"),
        ] {
            assert_eq!(
                Policy::v1()
                    .with_role(role("mixed", on, &[action]))
                    .unwrap_err(),
                PolicyError::OutOfReach {
                    role: "mixed".into(),
                    action: action.into()
                }
            );
        }
        assert_eq!(
            Policy::v1()
                .with_role(role("nothing", "conversation", &[]))
                .unwrap_err(),
            PolicyError::EmptyRole("nothing".into())
        );
        assert_eq!(
            Policy::v1()
                .with_role(role("lost", "hologram", &["conversation.read"]))
                .unwrap_err(),
            PolicyError::UnknownKind("hologram".into())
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
            let def = RoleDef {
                holders,
                ..role("conversation.guest", "conversation", &["conversation.read"])
            };
            assert_eq!(
                Policy::v1().with_role(def).unwrap_err(),
                PolicyError::RoleHolders {
                    role: "conversation.guest".into()
                }
            );
        }
    }

    #[test]
    fn a_required_role_is_one_the_same_holders_can_hold_on_the_same_kind() {
        let helper = |requires| RoleDef {
            requires: Some(requires),
            ..role(
                "conversation.helper",
                "conversation",
                &["conversation.read"],
            )
        };
        assert!(
            Policy::v1()
                .with_role(helper("conversation.member"))
                .is_ok()
        );
        // Given on another kind, or held by another kind of principal.
        for requires in ["organization.member", "agent.seat"] {
            assert_eq!(
                Policy::v1().with_role(helper(requires)).unwrap_err(),
                PolicyError::RoleRequires {
                    role: "conversation.helper".into()
                },
                "{requires}"
            );
        }
        assert_eq!(
            Policy::v1()
                .with_role(helper("conversation.janitor"))
                .unwrap_err(),
            PolicyError::UnknownRole("conversation.janitor".into())
        );
    }

    /// A space with files in it beside the built-in kinds, and one role per
    /// shape.
    fn with_files() -> Policy {
        let inherits = |on| ActionSpec {
            inherits: true,
            ..spec(on)
        };
        Policy::v1()
            .with_kind("space", ScopeKind::Organization, Some("organization"))
            .and_then(|policy| policy.with_kind("file", ScopeKind::Organization, Some("space")))
            .and_then(|policy| policy.with_action("message.pin", inherits("message")))
            .and_then(|policy| policy.with_action("message.flag", spec("message")))
            .and_then(|policy| policy.with_action("file.browse", inherits("file")))
            .and_then(|policy| {
                policy.with_role(role("message.pinner", "message", &["message.pin"]))
            })
            .and_then(|policy| {
                policy.with_role(role("message.flagger", "message", &["message.flag"]))
            })
            .and_then(|policy| policy.with_role(role("file.reader", "file", &["file.browse"])))
            .expect("the rows register")
    }

    #[test]
    fn a_role_fits_its_own_kind_and_kinds_above_it_up_to_a_boundary() {
        let policy = with_files();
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
