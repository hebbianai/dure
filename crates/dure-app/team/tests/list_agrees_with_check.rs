//! A list and a check never disagree: what `authorized_objects` and
//! `authorized_subjects` return is exactly what `authorize` allows.

mod support;

use std::collections::BTreeSet;

use dure_team::id::{Action, PrincipalId, ResourceId};
use dure_team::policy::{
    AccessRequest, Actor, Context, ListError, MAX_PAGE, PageRequest, Policy, PolicySnapshot,
    authorize, authorized_objects, authorized_subjects,
};
use dure_team::resource::{ResourceRef, Scope};

const PAGE_SIZES: [usize; 3] = [1, 2, MAX_PAGE];

fn listable(policy: &Policy) -> Vec<Action> {
    policy
        .actions()
        .filter(|(_, spec)| !spec.reserved && !spec.inherits)
        .map(|(action, _)| action.clone())
        .collect()
}

fn contexts(now_ms: i64) -> [Context; 2] {
    [
        Context {
            now_ms,
            attested: true,
        },
        Context {
            now_ms,
            attested: false,
        },
    ]
}

fn allows(
    policy: &Policy,
    facts: &PolicySnapshot,
    principal: &PrincipalId,
    action: &Action,
    resource: &ResourceRef,
    context: &Context,
) -> bool {
    authorize(
        policy,
        facts,
        &AccessRequest {
            actor: Actor {
                principal: principal.clone(),
                device: None,
                on_behalf_of: None,
            },
            action: action.clone(),
            resource: resource.clone(),
            context: context.clone(),
        },
    )
    .is_allowed()
}

fn all_objects(
    policy: &Policy,
    facts: &PolicySnapshot,
    principal: &PrincipalId,
    action: &Action,
    scope: &Scope,
    context: &Context,
    limit: usize,
) -> BTreeSet<ResourceRef> {
    let actor = Actor {
        principal: principal.clone(),
        device: None,
        on_behalf_of: None,
    };
    let mut found = BTreeSet::new();
    let mut after: Option<ResourceId> = None;
    loop {
        let page = authorized_objects(
            policy,
            facts,
            &actor,
            action,
            scope,
            context,
            PageRequest {
                after: after.clone(),
                limit,
            },
        )
        .expect("a listable action");
        assert!(page.items.len() <= limit, "a page holds at most its limit");
        for item in page.items {
            assert!(found.insert(item), "an object is listed once");
        }
        match page.next {
            Some(next) => {
                assert!(
                    after.as_ref().is_none_or(|after| &next > after),
                    "pages move forward"
                );
                after = Some(next);
            }
            None => return found,
        }
    }
}

fn all_subjects(
    policy: &Policy,
    facts: &PolicySnapshot,
    action: &Action,
    resource: &ResourceRef,
    context: &Context,
    limit: usize,
) -> BTreeSet<PrincipalId> {
    let mut found = BTreeSet::new();
    let mut after: Option<PrincipalId> = None;
    loop {
        let page = authorized_subjects(
            policy,
            facts,
            action,
            resource,
            context,
            PageRequest {
                after: after.clone(),
                limit,
            },
        )
        .expect("a listable action");
        assert!(page.items.len() <= limit, "a page holds at most its limit");
        for item in page.items {
            assert!(found.insert(item), "a subject is listed once");
        }
        match page.next {
            Some(next) => {
                assert!(
                    after.as_ref().is_none_or(|after| &next > after),
                    "pages move forward"
                );
                after = Some(next);
            }
            None => return found,
        }
    }
}

#[test]
fn the_objects_listed_for_a_principal_are_exactly_those_a_check_allows() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();
    let mut listed_any = false;

    for context in contexts(fixture.now_ms) {
        for principal in fixture.principals() {
            for action in listable(&policy) {
                let kind = &policy.action(&action).expect("known").on;
                for scope in fixture.scopes() {
                    let expected: BTreeSet<ResourceRef> = fixture
                        .resources()
                        .into_iter()
                        .filter(|resource| resource.scope == scope && &resource.kind == kind)
                        .filter(|resource| {
                            allows(&policy, &facts, &principal, &action, resource, &context)
                        })
                        .collect();
                    for limit in PAGE_SIZES {
                        let listed = all_objects(
                            &policy, &facts, &principal, &action, &scope, &context, limit,
                        );
                        assert_eq!(
                            listed, expected,
                            "{principal} {action} in {scope:?}, pages of {limit}"
                        );
                    }
                    listed_any |= !expected.is_empty();
                }
            }
        }
    }
    assert!(listed_any, "the fixture allows something to list");
}

#[test]
fn the_subjects_listed_for_a_resource_are_exactly_those_a_check_allows() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();
    let mut listed_any = false;

    for context in contexts(fixture.now_ms) {
        for resource in fixture.resources() {
            for action in listable(&policy) {
                if policy.action(&action).expect("known").on != resource.kind {
                    continue;
                }
                let expected: BTreeSet<PrincipalId> = fixture
                    .principals()
                    .into_iter()
                    .filter(|principal| {
                        allows(&policy, &facts, principal, &action, &resource, &context)
                    })
                    .collect();
                for limit in PAGE_SIZES {
                    let listed = all_subjects(&policy, &facts, &action, &resource, &context, limit);
                    assert_eq!(
                        listed, expected,
                        "{action} on {resource:?}, pages of {limit}"
                    );
                }
                listed_any |= !expected.is_empty();
            }
        }
    }
    assert!(listed_any, "the fixture allows someone to list");
}

#[test]
fn a_page_says_until_when_it_holds() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();
    let read = Action::new("conversation.read").expect("valid");
    let context = Context {
        now_ms: fixture.now_ms,
        attested: true,
    };
    let harbor = support::scope("org-harbor");

    // Theo reads four conversations. One of them rests on a row that expires
    // at 5000, and an expiry changes no stored row.
    let theo = PrincipalId::new("prn-theo").expect("valid");
    let page = authorized_objects(
        &policy,
        &facts,
        &Actor {
            principal: theo,
            device: None,
            on_behalf_of: None,
        },
        &read,
        &harbor,
        &context,
        PageRequest::first(MAX_PAGE),
    )
    .expect("listable");
    assert_eq!(page.items.len(), 4);
    assert_eq!(page.valid_until_ms, Some(5000));

    // Who may read the open channel: Zoe is in it only while her membership
    // of the organization lasts, until 7000.
    let general = support::resource("org-harbor/conversation/general");
    let page = authorized_subjects(
        &policy,
        &facts,
        &read,
        &general,
        &context,
        PageRequest::first(MAX_PAGE),
    )
    .expect("listable");
    assert!(
        page.items
            .contains(&PrincipalId::new("prn-zoe").expect("valid"))
    );
    assert_eq!(page.valid_until_ms, Some(7000));

    // Mina's own rows never expire.
    let mina = PrincipalId::new("prn-mina").expect("valid");
    let page = authorized_objects(
        &policy,
        &facts,
        &Actor {
            principal: mina,
            device: None,
            on_behalf_of: None,
        },
        &read,
        &harbor,
        &context,
        PageRequest::first(MAX_PAGE),
    )
    .expect("listable");
    assert_eq!(page.valid_until_ms, None);
}

#[test]
fn a_reserved_or_unknown_action_cannot_be_listed() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();
    let context = Context {
        now_ms: fixture.now_ms,
        attested: true,
    };
    let general = support::resource("org-harbor/conversation/general");
    let list = |action: &str| {
        authorized_subjects(
            &policy,
            &facts,
            &Action::new(action).expect("valid"),
            &general,
            &context,
            PageRequest::first(MAX_PAGE),
        )
        .map(|page| page.items)
    };

    assert_eq!(list("agent.manage"), Err(ListError::NotListable));
    assert_eq!(list("nonsense.do"), Err(ListError::UnknownAction));
}
