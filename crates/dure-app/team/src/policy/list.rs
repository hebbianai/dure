//! What the rules allow, as lists. Search, the sidebar, a watch stream and
//! alert fan-out take one of these sets as a parameter, so no query has to
//! encode a rule.
//!
//! Both lists take candidates from relation rows and pass every candidate
//! through [`authorize`], so a listed item is always one a check would allow.
//! `tests/list_agrees_with_check.rs` proves the other direction.

use std::collections::BTreeSet;

use crate::id::{Action, PrincipalId, ResourceId, RoleName};
use crate::policy::authorize::{AccessRequest, Actor, Context, Decision, authorize, earliest};
use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::Subject;
use crate::policy::vocabulary::{ActionSpec, Policy};
use crate::resource::{ResourceRef, Scope};

/// The most items one page holds.
pub const MAX_PAGE: usize = 200;
/// The most candidates one page of objects passes over to find its items.
/// A candidate is passed over when the actor holds a row there that does not
/// give them the action now: one that ran out, or an agent's seat where its
/// owner, or who it works for, has no place.
pub const MAX_LIST_PASSED: usize = 1_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageRequest<T> {
    /// The `next` of the page before, or `None` for the first page.
    pub after: Option<T>,
    pub limit: usize,
}

impl<T> PageRequest<T> {
    pub fn first(limit: usize) -> Self {
        Self { after: None, limit }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page<T, C> {
    pub items: Vec<T>,
    /// Where the next page starts, when more may follow. A page can hold
    /// fewer items than its limit and still have a next.
    ///
    /// For objects it is this page's last item: something its reader may
    /// list. It is never a candidate that was passed over, which would
    /// tell its reader of something they may not list.
    pub next: Option<C>,
    /// The earliest expiry among the answers this page rests on. A cached
    /// page is dropped at this time as well as on a policy change.
    pub valid_until_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListError {
    UnknownAction,
    /// A reserved action follows ownership, and an inheriting action follows
    /// ancestors: neither can be listed from the rows on a resource.
    NotListable,
}

/// The resources `actor` may do `action` on, in `scope`, in id order. The
/// kind is the one the action is asked on.
///
/// The next page starts after this page's last item. When so many
/// candidates were passed over that none was found, the list ends: where it
/// stopped is not something its reader may be told.
pub fn authorized_objects(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    actor: &Actor,
    action: &Action,
    scope: &Scope,
    context: &Context,
    page: PageRequest<ResourceId>,
) -> Result<Page<ResourceRef, ResourceId>, ListError> {
    let found = pass_over(policy, facts, actor, action, scope, context, page)?;
    let last = found.items.last().map(|last| last.id.clone());
    Ok(Page {
        next: found.stopped.and(last),
        items: found.items,
        valid_until_ms: found.valid_until_ms,
    })
}

/// The roles by which a set's row gives `action` on its own: those that carry
/// it and count without another. Any other set row leaves its object to whoever
/// holds a row of their own there.
pub fn set_roles(policy: &Policy, action: &Action) -> Vec<RoleName> {
    let roles = policy.roles();
    let alone = roles.filter(|(_, role)| role.actions.contains(action) && role.requires.is_none());
    alone.map(|(name, _)| name.clone()).collect()
}

/// What one pass over the candidates of a list found.
pub(crate) struct Passed {
    pub(crate) items: Vec<ResourceRef>,
    pub(crate) valid_until_ms: Option<i64>,
    /// How many candidates were looked at.
    pub(crate) looked: usize,
    /// The last candidate looked at, when more may follow. It may be one the
    /// actor may not list, so it is for the host to go on from, and is told
    /// to nobody.
    pub(crate) stopped: Option<ResourceId>,
}

/// Looks for at most `page.limit` resources that `actor` may do `action` on,
/// and passes over at most [`MAX_LIST_PASSED`] candidates to find them.
pub(crate) fn pass_over(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    actor: &Actor,
    action: &Action,
    scope: &Scope,
    context: &Context,
    page: PageRequest<ResourceId>,
) -> Result<Passed, ListError> {
    let spec = listable(policy, action)?;
    let limit = page.limit.clamp(1, MAX_PAGE);
    let set_roles = set_roles(policy, action);

    let mut found = Passed {
        items: Vec::new(),
        valid_until_ms: None,
        looked: 0,
        stopped: page.after,
    };
    while found.looked < MAX_LIST_PASSED {
        let wanted = MAX_PAGE.min(MAX_LIST_PASSED - found.looked);
        let candidates = facts.candidate_objects(
            &actor.principal,
            scope,
            &spec.on,
            &set_roles,
            found.stopped.as_ref(),
            wanted,
        );
        let ends = candidates.len() < wanted;
        for id in candidates.into_iter().take(wanted) {
            found.looked += 1;
            found.stopped = Some(id.clone());
            let request = AccessRequest {
                actor: actor.clone(),
                action: action.clone(),
                resource: ResourceRef::new(scope.clone(), spec.on.clone(), id),
                context: context.clone(),
            };
            if let Decision::Allow(allowance) = authorize(policy, facts, &request) {
                found.valid_until_ms = earliest(found.valid_until_ms, allowance.valid_until_ms);
                found.items.push(request.resource);
                if found.items.len() == limit {
                    return Ok(found);
                }
            }
        }
        if ends {
            found.stopped = None;
            break;
        }
    }
    Ok(found)
}

/// The principals that may do `action` on `resource`, in id order. Each is
/// asked as itself: without a device and working for nobody.
pub fn authorized_subjects(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    action: &Action,
    resource: &ResourceRef,
    context: &Context,
    page: PageRequest<PrincipalId>,
) -> Result<Page<PrincipalId, PrincipalId>, ListError> {
    listable(policy, action)?;
    let limit = page.limit.clamp(1, MAX_PAGE);
    let after = page.after.as_ref();

    // Every source is asked for its first `limit` after the cursor, so the
    // first `limit` of their union are the union's first `limit`.
    let mut merged = BTreeSet::new();
    let mut more = false;
    let mut take = |holders: Vec<PrincipalId>| {
        more |= holders.len() >= limit;
        merged.extend(holders.into_iter().take(limit));
    };
    take(facts.holders(resource, None, after, limit));
    for row in facts.set_rows(resource).into_iter().take(MAX_SET_ROWS) {
        if let Subject::Set(set) = row.subject {
            take(facts.holders(&set.object, Some(&set.role), after, limit));
        }
    }
    more |= merged.len() > limit;
    let candidates: Vec<PrincipalId> = merged.into_iter().take(limit).collect();
    let next = candidates.last().filter(|_| more).cloned();

    let mut items = Vec::new();
    let mut valid_until_ms = None;
    for principal in candidates {
        let request = AccessRequest {
            actor: Actor::of(principal),
            action: action.clone(),
            resource: resource.clone(),
            context: context.clone(),
        };
        if let Decision::Allow(allowance) = authorize(policy, facts, &request) {
            valid_until_ms = earliest(valid_until_ms, allowance.valid_until_ms);
            items.push(request.actor.principal);
        }
    }
    Ok(Page {
        items,
        next,
        valid_until_ms,
    })
}

fn listable<'a>(policy: &'a Policy, action: &Action) -> Result<&'a ActionSpec, ListError> {
    let spec = policy.action(action).ok_or(ListError::UnknownAction)?;
    if spec.reserved || spec.inherits {
        return Err(ListError::NotListable);
    }
    Ok(spec)
}
