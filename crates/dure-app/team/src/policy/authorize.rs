//! The one check. Every transport, command and tool asks here, and nothing
//! else decides.

use serde::{Deserialize, Serialize};

use crate::id::{Action, DeviceId, PrincipalId, PrincipalKind, RelationId};
use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::{SetRef, Subject};
use crate::policy::vocabulary::{ActionSpec, MAX_ANCESTRY, Policy};
use crate::principal::{OrganizationKind, PrincipalFacts, Standing};
use crate::resource::{ResourceRef, Scope};

/// Who is asking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Actor {
    pub principal: PrincipalId,
    /// The device the request came from, when its transport proves one.
    pub device: Option<DeviceId>,
    /// The person an agent's current turn is for. The backend sets it from
    /// the delivery that started the turn; an agent cannot.
    pub on_behalf_of: Option<PrincipalId>,
}

/// What the transport knows about the request besides who sent it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Context {
    pub now_ms: i64,
    /// Whether the request was made or confirmed on a device that holds the
    /// organization's key. A local command-line caller is not attested.
    pub attested: bool,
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
    /// The agent holds a grant its owner does not.
    OwnerCeiling,
    /// The person the agent is working for may not do this.
    Requester,
    /// A person must make or confirm this on a device that holds the
    /// organization's key.
    NeedsAttestation,
    /// A reason a newer peer sent that this build does not know.
    #[serde(other)]
    Unknown,
}

/// Decides one request. Pure: the same policy, facts and request always give
/// the same answer.
pub fn authorize(policy: &Policy, facts: &dyn PolicyFacts, request: &AccessRequest) -> Decision {
    match evaluate(policy, facts, request) {
        Ok(allowance) => Decision::Allow(allowance),
        Err(reason) => Decision::Deny(reason),
    }
}

fn evaluate(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    request: &AccessRequest,
) -> Result<Allowance, DenyReason> {
    let AccessRequest {
        actor,
        action,
        resource,
        context,
    } = request;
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
        now_ms: context.now_ms,
    };

    // 1 and 2: scope and standing.
    let admitted = check.admit(&actor.principal, actor.device.as_ref())?;
    if spec.team_only && admitted.organization == Some(OrganizationKind::Personal) {
        return Err(DenyReason::PersonalOrganization);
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
        // 5: an agent never exceeds the person who owns it.
        if admitted.principal.kind.is(PrincipalKind::AGENT) {
            let owner = admitted
                .principal
                .owner
                .as_ref()
                .ok_or(DenyReason::OwnerCeiling)?;
            let owner_until = check.person_holds(owner).ok_or(DenyReason::OwnerCeiling)?;
            valid_until_ms = earliest(valid_until_ms, owner_until);
        }
        Grant::Relation(found.id)
    };

    // 6: the person the agent is working for.
    if let Some(requester) = actor
        .on_behalf_of
        .as_ref()
        .filter(|_| spec.requester_must_hold)
    {
        let requester_until = check.person_holds(requester).ok_or(DenyReason::Requester)?;
        valid_until_ms = earliest(valid_until_ms, requester_until);
    }

    if spec.needs_attestation
        && admitted.organization == Some(OrganizationKind::Team)
        && admitted.principal.kind.is(PrincipalKind::PERSON)
        && !context.attested
    {
        return Err(DenyReason::NeedsAttestation);
    }

    Ok(Allowance { by, valid_until_ms })
}

/// One action on one resource at one time, asked about different principals:
/// the actor, then its owner, then the person it works for.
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
        if let Some(device) = device {
            let device = self.facts.device(device).ok_or(DenyReason::Device)?;
            if &device.principal != id
                || device.standing != Standing::Active
                || self.expired(device.expires_at_ms)
            {
                return Err(DenyReason::Device);
            }
            valid_until_ms = earliest(valid_until_ms, device.expires_at_ms);
        }
        let organization = match &self.resource.scope {
            Scope::Home(_) => None,
            Scope::Organization(org) => {
                let organization = self
                    .facts
                    .organization(org)
                    .ok_or(DenyReason::UnknownOrganization)?;
                if !organization.admits(id, &principal) {
                    return Err(DenyReason::PersonalOrganization);
                }
                Some(organization.kind)
            }
        };
        Ok(Admitted {
            principal,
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
    /// an agent nor be the one another agent works for.
    fn person_holds(&self, id: &PrincipalId) -> Option<Option<i64>> {
        let admitted = self.admit(id, None).ok()?;
        let kind = &admitted.principal.kind;
        if !kind.is(PrincipalKind::PERSON) {
            return None;
        }
        let granted_until = if self.spec.reserved {
            self.owns(id, kind).then_some(None)?
        } else {
            let holder = Holder {
                id,
                kind,
                device: None,
            };
            self.grant(&holder)?.valid_until_ms
        };
        Some(earliest(admitted.valid_until_ms, granted_until))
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
                // A row that could not have been written is not read: its
                // role must fit the object and admit the holder's kind.
                if row.object != object
                    || !self.policy.role_fits(&row.role, &object.kind)
                    || !self.policy.role_grants(&row.role, holder.kind, self.action)
                    || !row.condition.holds(self.now_ms, holder.device)
                {
                    continue;
                }
                let valid_until_ms = match &row.subject {
                    Subject::Principal { id } if id == holder.id => row.condition.expires_at_ms,
                    Subject::Principal { .. } => continue,
                    Subject::Set(set) => match self.member_until(holder, set) {
                        Some(member_until) => earliest(row.condition.expires_at_ms, member_until),
                        None => continue,
                    },
                };
                best = Some(longer(
                    best,
                    Found {
                        id: row.id,
                        valid_until_ms,
                    },
                ));
            }
            // Nothing above a boundary reaches into it.
            if self
                .policy
                .kind(&object.kind)
                .is_none_or(|kind| kind.boundary)
            {
                break;
            }
            match self.facts.parent(&object) {
                Some(parent) if parent.scope == object.scope => object = parent,
                _ => break,
            }
        }
        best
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
        let mut best: Option<Option<i64>> = None;
        for row in self.facts.own_rows(holder.id, &set.object) {
            let own = matches!(&row.subject, Subject::Principal { id } if id == holder.id);
            if !own
                || row.object != set.object
                || row.role != set.role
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
