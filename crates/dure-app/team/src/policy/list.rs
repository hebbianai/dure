//! What the rules allow, as lists. Search, the sidebar, a watch stream and
//! alert fan-out take one of these sets as a parameter, so no query has to
//! encode a rule.
//!
//! Both lists take candidates from relation rows and pass every candidate
//! through [`authorize`], so a listed item is always one a check would allow.
//! `tests/list_agrees_with_check.rs` proves the other direction.

use std::collections::BTreeSet;

use crate::id::{Action, PrincipalId, ResourceId};
use crate::policy::authorize::{AccessRequest, Actor, Context, Decision, authorize, earliest};
use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::Subject;
use crate::policy::vocabulary::{ActionSpec, Policy};
use crate::resource::{ResourceRef, Scope};

/// The most items one page holds.
pub const MAX_PAGE: usize = 200;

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
    /// Where the next page starts, when more candidates may follow. A page
    /// can hold fewer items than its limit, or none, and still have a next.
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
pub fn authorized_objects(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    actor: &Actor,
    action: &Action,
    scope: &Scope,
    context: &Context,
    page: PageRequest<ResourceId>,
) -> Result<Page<ResourceRef, ResourceId>, ListError> {
    let spec = listable(policy, action)?;
    let limit = page.limit.clamp(1, MAX_PAGE);
    let mut candidates = facts.candidate_objects(
        &actor.principal,
        scope,
        &spec.on,
        page.after.as_ref(),
        limit,
    );
    let more = candidates.len() >= limit;
    candidates.truncate(limit);
    let next = candidates.last().filter(|_| more).cloned();

    let mut items = Vec::new();
    let mut valid_until_ms = None;
    for id in candidates {
        let resource = ResourceRef::new(scope.clone(), spec.on.clone(), id);
        let request = AccessRequest {
            actor: actor.clone(),
            action: action.clone(),
            resource,
            context: context.clone(),
        };
        if let Decision::Allow(allowance) = authorize(policy, facts, &request) {
            valid_until_ms = earliest(valid_until_ms, allowance.valid_until_ms);
            items.push(request.resource);
        }
    }
    Ok(Page {
        items,
        next,
        valid_until_ms,
    })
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
            actor: Actor {
                principal,
                device: None,
                on_behalf_of: None,
            },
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
