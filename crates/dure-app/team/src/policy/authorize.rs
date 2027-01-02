//! The one check. Every transport, command and tool asks here, and nothing
//! else decides.

use serde::{Deserialize, Serialize};

use crate::id::{
    Action, DeviceId, KeystoreClass, PrincipalId, PrincipalKind, RelationId, RoleName,
};
use crate::names::action;
use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::{RelationRow, SetRef, Subject};
use crate::policy::vocabulary::{ActionSpec, MAX_ANCESTRY, Policy};
use crate::principal::{OrganizationKind, PrincipalFacts, Standing};
use crate::resource::{ResourceRef, Scope};

/// The most managers an agent may have above it.
pub const MAX_MANAGERS: usize = 8;

/// The most people one request may be bounded by.
pub const MAX_REQUESTERS: usize = 8;

/// Who is asking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Actor {
    pub principal: PrincipalId,
    /// The device the request came from, when its transport proves one.
    pub device: Option<DeviceId>,
    /// The people an agent's current turn is bounded by, besides its owner:
    /// the person who asked, and the owner of every other agent the request
    /// passed through. The host takes them from the delivery that started
    /// the turn; neither the agent nor its backend names them. Empty when
    /// the agent works under its owner alone.
    pub on_behalf_of: Vec<PrincipalId>,
    /// The agents that manage an agent, nearest first, as its home reads
    /// them. Each must be allowed too, so reach never widens down the tree.
    pub managers: Vec<PrincipalId>,
}

impl Actor {
    /// A principal asking as itself: without a device, working for nobody,
    /// managed by nobody.
    pub fn of(principal: PrincipalId) -> Self {
        Self {
            principal,
            device: None,
            on_behalf_of: Vec::new(),
            managers: Vec::new(),
        }
    }
}

/// What the transport knows about the request besides who sent it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Context {
    pub now_ms: i64,
    pub attested: Attested,
}

/// What the actor's device proved of this one request, beyond being the
/// device it says it is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Attested {
    /// Nothing: a local command-line caller, a backend's own link, and
    /// whatever else comes from no device that was proved.
    No,
    /// The device signed the request with its key.
    Signed,
    /// It signed the request after its operating system checked that the
    /// person is there.
    Present,
}

impl Attested {
    /// Whether this is enough for what needs attestation, and with
    /// `presence`, for what needs the person there. Otherwise what is
    /// missing.
    pub(crate) fn suffices(self, presence: bool) -> Result<(), DenyReason> {
        match self {
            Self::No => Err(DenyReason::NeedsAttestation),
            Self::Signed if presence => Err(DenyReason::NeedsPresence),
            Self::Signed | Self::Present => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccessRequest {
    pub actor: Actor,
    pub action: Action,
    pub resource: ResourceRef,
    pub context: Context,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    Allow(Allowance),
    Deny(DenyReason),
}

impl Decision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow(_))
    }
}

/// Why a request is allowed, and until when that answer stays true if no
/// relation or standing changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Allowance {
    pub by: Grant,
    /// The earliest expiry among the grants and standings the answer rests
    /// on. An expiry changes no stored row, so a cached answer must be
    /// dropped at this time as well as on a policy change.
    pub valid_until_ms: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Grant {
    Relation(RelationId),
    /// The actor is the person who owns the resource, and the action is
    /// reserved to its owner.
    Ownership,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    UnknownAction,
    UnknownResourceKind,
    /// The action is not asked on this kind of resource.
    WrongResource,
    UnknownPrincipal,
    /// The organization has no record, or is of a kind this build does not
    /// know.
    UnknownOrganization,
    /// The actor and the resource are in different scopes.
    Scope,
    /// A principal kind this build does not know holds no role.
    PrincipalKind,
    /// The principal is pending, removed or expired.
    Standing,
    /// The device is revoked, expired or another principal's.
    Device,
    /// A personal organization admits only its person and their agents, and
    /// has no team-only action.
    PersonalOrganization,
    /// Only the resource's owner may do this, and no row can grant it.
    Reserved,
    NoGrant,
    /// Only whoever made the resource may do this: a message's author.
    NotAuthor,
    /// The author made the resource while working for someone else than
    /// now: what an agent wrote for its owner is not changed for a teammate.
    MadeForAnother,
    /// The agent holds a grant its owner does not.
    OwnerCeiling,
    /// The agent holds a grant one of its managers does not.
    ManagerCeiling,
    /// Someone the agent's turn is bounded by may not do this.
    Requester,
    /// A person must make or confirm this on a device that holds the
    /// organization's key.
    NeedsAttestation,
    /// The person must be there for this, as their device's operating
    /// system checks: it decides who is in the organization, or what it is
    /// set to.
    NeedsPresence,
    /// A reason a newer peer sent that this build does not know.
    #[serde(other)]
    Unknown,
}

/// Decides one request. Pure: the same policy, facts and request always give
/// the same answer.
pub fn authorize(policy: &Policy, facts: &dyn PolicyFacts, request: &AccessRequest) -> Decision {
    let asked = Asked {
        actor: &request.actor,
        action: &request.action,
        resource: &request.resource,
        now_ms: request.context.now_ms,
        word: Word::Given(request.context.attested),
    };
    match evaluate(policy, facts, &asked) {
        Ok(allowance) => Decision::Allow(allowance),
        Err(reason) => Decision::Deny(reason),
    }
}

/// Whether `actor` could do `action`, were it theirs to confirm and they
/// did. A host asks this about someone, and never about a request that came
/// in: nothing outside this crate can ask it.
pub(crate) fn could(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    actor: &Actor,
    action: &Action,
    resource: &ResourceRef,
    now_ms: i64,
) -> bool {
    let asked = Asked {
        actor,
        action,
        resource,
        now_ms,
        word: Word::Assumed,
    };
    evaluate(policy, facts, &asked).is_ok()
}

/// What is decided: a request, or a question about someone.
struct Asked<'a> {
    actor: &'a Actor,
    action: &'a Action,
    resource: &'a ResourceRef,
    now_ms: i64,
    word: Word,
}

/// What stands for the actor's own word.
enum Word {
    /// What their request says its device proved.
    Given(Attested),
    /// That they would confirm it, on a device that can.
    Assumed,
}

impl Word {
    /// What it is worth on a device with such a keystore, or on none.
    fn on(&self, policy: &Policy, keystore: Option<&KeystoreClass>) -> Attested {
        match (self, keystore) {
            (Self::Given(said), _) => policy.proved(keystore, *said),
            (Self::Assumed, Some(_)) => policy.proved(keystore, Attested::Present),
            (Self::Assumed, None) => Attested::Present,
        }
    }
}

fn evaluate(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    asked: &Asked<'_>,
) -> Result<Allowance, DenyReason> {
    let Asked {
        actor,
        action,
        resource,
        now_ms,
        word,
    } = asked;
    let spec = policy.action(action).ok_or(DenyReason::UnknownAction)?;
    let kind = policy
        .kind(&resource.kind)
        .ok_or(DenyReason::UnknownResourceKind)?;
    if resource.kind != spec.on || kind.scope != resource.scope.kind() {
        return Err(DenyReason::WrongResource);
    }
    let check = Check {
        policy,
        facts,
        action,
        spec,
        resource,
        now_ms: *now_ms,
    };

    // 1 and 2: scope and standing.
    let admitted = check.admit(&actor.principal, actor.device.as_ref())?;
    if spec.team_only && admitted.organization == Some(OrganizationKind::Personal) {
        return Err(DenyReason::PersonalOrganization);
    }
    if admitted.organization == Some(OrganizationKind::AgentQuestions)
        && matches!(action.as_str(), action::DM_OPEN | action::AGENT_REGISTER)
    {
        return Err(DenyReason::NoGrant);
    }
    let mut valid_until_ms = admitted.valid_until_ms;

    let by = if spec.reserved {
        // 3: reserved to the person who owns the resource. No row is read.
        if !check.owns(&actor.principal, &admitted.principal.kind) {
            return Err(DenyReason::Reserved);
        }
        Grant::Ownership
    } else {
        // 4: a grant.
        let holder = Holder {
            id: &actor.principal,
            kind: &admitted.principal.kind,
            device: actor.device.as_ref(),
        };
        let found = check.grant(&holder).ok_or(DenyReason::NoGrant)?;
        valid_until_ms = earliest(valid_until_ms, found.valid_until_ms);
        if spec.author_only {
            if facts.owner(resource).as_ref() != Some(&actor.principal) {
                return Err(DenyReason::NotAuthor);
            }
            if facts.made_for(resource) != actor.on_behalf_of {
                return Err(DenyReason::MadeForAnother);
            }
        }
        // 5: an agent never exceeds the person who owns it, nor any agent
        // that manages it.
        if admitted.principal.kind.is(PrincipalKind::AGENT) {
            let owner = admitted
                .principal
                .owner
                .as_ref()
                .ok_or(DenyReason::OwnerCeiling)?;
            let owner_until = check.person_holds(owner).ok_or(DenyReason::OwnerCeiling)?;
            valid_until_ms = earliest(valid_until_ms, owner_until);
        }
        let managers_until = check
            .managers_hold(&actor.managers, admitted.principal.owner.as_ref())
            .ok_or(DenyReason::ManagerCeiling)?;
        valid_until_ms = earliest(valid_until_ms, managers_until);
        Grant::Relation(found.id)
    };

    // 6: everyone the agent's turn is bounded by.
    if spec.requester_must_hold {
        if actor.on_behalf_of.len() > MAX_REQUESTERS {
            return Err(DenyReason::Requester);
        }
        for requester in &actor.on_behalf_of {
            let requester_until = check.person_holds(requester).ok_or(DenyReason::Requester)?;
            valid_until_ms = earliest(valid_until_ms, requester_until);
        }
    }

    // What a person says in a team organization must be theirs, and not
    // that of something else on their machine.
    if (spec.needs_attestation || spec.needs_presence)
        && matches!(
            admitted.organization,
            Some(OrganizationKind::Team | OrganizationKind::AgentQuestions)
        )
        && admitted.principal.kind.is(PrincipalKind::PERSON)
    {
        word.on(policy, admitted.keystore.as_ref())
            .suffices(spec.needs_presence)?;
    }

    Ok(Allowance { by, valid_until_ms })
}

/// One action on one resource at one time, asked about different principals:
/// the actor, then its owner, its managers and the person it works for.
struct Check<'a> {
    policy: &'a Policy,
    facts: &'a dyn PolicyFacts,
    action: &'a Action,
    spec: &'a ActionSpec,
    resource: &'a ResourceRef,
    now_ms: i64,
}

struct Admitted {
    principal: PrincipalFacts,
    /// What guards the keys of the device the request came from.
    keystore: Option<KeystoreClass>,
    organization: Option<OrganizationKind>,
    valid_until_ms: Option<i64>,
}

struct Found {
    id: RelationId,
    valid_until_ms: Option<i64>,
}

/// The principal a row is read for: a role counts only for the kinds of
/// principal that may hold it.
struct Holder<'a> {
    id: &'a PrincipalId,
    kind: &'a PrincipalKind,
    device: Option<&'a DeviceId>,
}

impl Check<'_> {
    /// Whether `principal` may act in the resource's scope at all.
    fn admit(&self, id: &PrincipalId, device: Option<&DeviceId>) -> Result<Admitted, DenyReason> {
        let principal = self
            .facts
            .principal(id)
            .ok_or(DenyReason::UnknownPrincipal)?;
        if principal.scope != self.resource.scope {
            return Err(DenyReason::Scope);
        }
        if !principal.kind.is_known() {
            return Err(DenyReason::PrincipalKind);
        }
        if principal.standing != Standing::Active || self.expired(principal.expires_at_ms) {
            return Err(DenyReason::Standing);
        }
        let mut valid_until_ms = principal.expires_at_ms;
        let mut keystore = None;
        if let Some(device) = device {
            let device = self.facts.device(device).ok_or(DenyReason::Device)?;
            if &device.principal != id || !device.in_use(self.now_ms) {
                return Err(DenyReason::Device);
            }
            valid_until_ms = earliest(valid_until_ms, device.expires_at_ms);
            keystore = Some(device.keystore);
        }
        let organization = match &self.resource.scope {
            Scope::Home(_) => None,
            Scope::Organization(org) => {
                let organization = self
                    .facts
                    .organization(org)
                    .ok_or(DenyReason::UnknownOrganization)?;
                if organization.kind == OrganizationKind::Unknown {
                    return Err(DenyReason::UnknownOrganization);
                }
                if !organization.admits(id, &principal) {
                    return Err(DenyReason::PersonalOrganization);
                }
                Some(organization.kind)
            }
        };
        Ok(Admitted {
            principal,
            keystore,
            organization,
            valid_until_ms,
        })
    }

    /// Whether `id` is the person who owns the resource. Only a person owns:
    /// an agent recorded as an owner owns nothing.
    fn owns(&self, id: &PrincipalId, kind: &PrincipalKind) -> bool {
        kind.is(PrincipalKind::PERSON) && self.facts.owner(self.resource).as_ref() == Some(id)
    }

    /// Whether a person, asked without a device, may do the same thing: an
    /// agent's owner, or the person an agent works for. Returns until when.
    /// Anything but a person holds nothing here, so an agent can neither own
    /// an agent nor be the one another agent works for. Authorship is the
    /// actor's alone and is not asked of them.
    fn person_holds(&self, id: &PrincipalId) -> Option<Option<i64>> {
        let admitted = self.admit(id, None).ok()?;
        let kind = &admitted.principal.kind;
        if !kind.is(PrincipalKind::PERSON) {
            return None;
        }
        let granted_until = if self.spec.reserved {
            self.owns(id, kind).then_some(None)?
        } else {
            self.grant(&Holder {
                id,
                kind,
                device: None,
            })?
            .valid_until_ms
        };
        Some(earliest(admitted.valid_until_ms, granted_until))
    }

    /// Whether every manager holds a grant of its own. A manager is an agent
    /// of the same owner as the actor: anything else in the list fails the
    /// check, as does a list longer than a tree may be deep.
    fn managers_hold(
        &self,
        managers: &[PrincipalId],
        owner: Option<&PrincipalId>,
    ) -> Option<Option<i64>> {
        if managers.len() > MAX_MANAGERS {
            return None;
        }
        let mut valid_until_ms = None;
        for manager in managers {
            let admitted = self.admit(manager, None).ok()?;
            let kind = &admitted.principal.kind;
            if !kind.is(PrincipalKind::AGENT)
                || owner.is_none()
                || admitted.principal.owner.as_ref() != owner
            {
                return None;
            }
            let found = self.grant(&Holder {
                id: manager,
                kind,
                device: None,
            })?;
            valid_until_ms = earliest(valid_until_ms, admitted.valid_until_ms);
            valid_until_ms = earliest(valid_until_ms, found.valid_until_ms);
        }
        Some(valid_until_ms)
    }

    /// The best row that grants the action to `holder`: on the resource, or
    /// on an ancestor when the action inherits, up to the first boundary.
    fn grant(&self, holder: &Holder<'_>) -> Option<Found> {
        let mut best: Option<Found> = None;
        let mut object = self.resource.clone();
        for depth in 0..=MAX_ANCESTRY {
            if depth > 0 && !self.spec.inherits {
                break;
            }
            let own = self.facts.own_rows(holder.id, &object);
            let sets = self.facts.set_rows(&object).into_iter().take(MAX_SET_ROWS);
            for row in own.into_iter().chain(sets) {
                if let Some(valid_until_ms) = self.row_until(&row, &object, holder) {
                    best = Some(longer(
                        best,
                        Found {
                            id: row.id,
                            valid_until_ms,
                        },
                    ));
                }
            }
            // Nothing above a boundary reaches into it, and a parent of the
            // wrong kind is no parent.
            let Some(kind) = self.policy.kind(&object.kind).filter(|kind| !kind.boundary) else {
                break;
            };
            match self.facts.parent(&object) {
                Some(parent)
                    if parent.scope == object.scope
                        && kind.parent.as_ref() == Some(&parent.kind) =>
                {
                    object = parent;
                }
                _ => break,
            }
        }
        best
    }

    /// Until when `row`, read on `object`, grants the action to `holder`. A
    /// row that could not have been written is not read: its role must fit
    /// the object, admit the holder's kind, and stand beside the role it
    /// requires.
    fn row_until(
        &self,
        row: &RelationRow,
        object: &ResourceRef,
        holder: &Holder<'_>,
    ) -> Option<Option<i64>> {
        if &row.object != object
            || !self.policy.role_fits(&row.role, &object.kind)
            || !self.policy.role_grants(&row.role, holder.kind, self.action)
            || !row.condition.holds(self.now_ms, holder.device)
        {
            return None;
        }
        let mut valid_until_ms = match &row.subject {
            Subject::Principal { id } if id == holder.id => row.condition.expires_at_ms,
            Subject::Principal { .. } => return None,
            Subject::Set(set) => {
                earliest(row.condition.expires_at_ms, self.member_until(holder, set)?)
            }
        };
        if let Some(required) = self
            .policy
            .role(&row.role)
            .and_then(|role| role.requires.as_ref())
        {
            let required_until = self.holds_role_until(holder, object, required)?;
            valid_until_ms = earliest(valid_until_ms, required_until);
        }
        Some(valid_until_ms)
    }

    /// Until when `holder` is a member of `set`, by a row of its own that
    /// could have been written.
    fn member_until(&self, holder: &Holder<'_>, set: &SetRef) -> Option<Option<i64>> {
        if set.object.scope != self.resource.scope
            || !self.policy.role_fits(&set.role, &set.object.kind)
            || !self.policy.role_admits(&set.role, holder.kind)
        {
            return None;
        }
        self.holds_role_until(holder, &set.object, &set.role)
    }

    /// Until when `holder` holds `role` on `object` by a row of its own.
    fn holds_role_until(
        &self,
        holder: &Holder<'_>,
        object: &ResourceRef,
        role: &RoleName,
    ) -> Option<Option<i64>> {
        let mut best: Option<Option<i64>> = None;
        for row in self.facts.own_rows(holder.id, object) {
            let own = matches!(&row.subject, Subject::Principal { id } if id == holder.id);
            if !own
                || &row.object != object
                || &row.role != role
                || !row.condition.holds(self.now_ms, holder.device)
            {
                continue;
            }
            let until = row.condition.expires_at_ms;
            best = Some(match best {
                Some(known) if outlasts(known, until) => known,
                _ => until,
            });
        }
        best
    }

    fn expired(&self, expires_at_ms: Option<i64>) -> bool {
        expires_at_ms.is_some_and(|expires| expires <= self.now_ms)
    }
}

/// The earlier of two expiries, where `None` never expires.
pub(crate) fn earliest(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (expiry, None) | (None, expiry) => expiry,
    }
}

/// Whether an answer valid until `left` lasts at least as long as one valid
/// until `right`.
fn outlasts(left: Option<i64>, right: Option<i64>) -> bool {
    match (left, right) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(left), Some(right)) => left >= right,
    }
}

/// Of two grants, the one that lasts longer; the lower row id when they tie,
/// so the answer does not depend on the order rows were read in.
fn longer(known: Option<Found>, found: Found) -> Found {
    match known {
        None => found,
        Some(known) => {
            let same = known.valid_until_ms == found.valid_until_ms;
            if (same && known.id <= found.id)
                || (!same && outlasts(known.valid_until_ms, found.valid_until_ms))
            {
                known
            } else {
                found
            }
        }
    }
}
