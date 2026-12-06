//! The policy contract: who may do what, from `testdata/policy-matrix-v1.json`.

mod support;

use dure_team::id::{Action, OrgId, PrincipalId, RelationId, ResourceId, ResourceKind, RoleName};
use dure_team::policy::{
    AccessRequest, ActionSpec, Actor, Allowance, Condition, Context, Decision, DenyReason, Grant,
    Policy, PolicySnapshot, RelationRow, Subject, authorize,
};
use dure_team::principal::{OrganizationFacts, OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope, ScopeKind};

fn request(
    principal: &PrincipalId,
    action: &Action,
    on: &ResourceRef,
    now_ms: i64,
) -> AccessRequest {
    AccessRequest {
        actor: Actor {
            principal: principal.clone(),
            device: None,
            on_behalf_of: None,
        },
        action: action.clone(),
        resource: on.clone(),
        context: Context {
            now_ms,
            attested: true,
        },
    }
}

#[test]
fn every_principal_action_and_resource_is_allowed_exactly_as_the_matrix_says() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();
    let mut checked = 0;

    for principal in fixture.principals() {
        for on in fixture.resources() {
            let allowed = fixture.allowed(&principal, &on);
            for (action, _) in policy.actions() {
                let decision = authorize(
                    &policy,
                    &facts,
                    &request(&principal, action, &on, fixture.now_ms),
                );
                assert_eq!(
                    decision.is_allowed(),
                    allowed.contains(action),
                    "{principal} {action} on {on:?}: {decision:?}"
                );
                checked += 1;
            }
        }
    }
    // Every principal, on every resource, for every action: nothing is left
    // to a default the matrix does not state.
    assert_eq!(
        checked,
        fixture.principals().len() * fixture.resources().len() * policy.actions().count()
    );
}

#[test]
fn the_matrix_names_only_principals_resources_and_actions_that_exist() {
    let fixture = support::fixture();
    let policy = support::policy();
    let principals = fixture.principals();
    let resources = fixture.resources();

    for entry in &fixture.matrix {
        let on = support::resource(&entry.on);
        assert!(
            principals.contains(&entry.principal),
            "unknown principal {}",
            entry.principal
        );
        assert!(resources.contains(&on), "unknown resource {}", entry.on);
        let allowed = fixture.allowed(&entry.principal, &on);
        assert!(
            !allowed.is_empty(),
            "{} on {} allows nothing",
            entry.principal,
            entry.on
        );
        for action in allowed {
            assert!(policy.action(&action).is_some(), "unknown action {action}");
        }
    }
}

#[test]
fn each_special_case_is_decided_as_written() {
    let fixture = support::fixture();
    let policy = support::policy();
    let facts = fixture.snapshot();

    for case in &fixture.cases {
        let decision = authorize(
            &policy,
            &facts,
            &AccessRequest {
                actor: Actor {
                    principal: case.principal.clone(),
                    device: case.device.clone(),
                    on_behalf_of: case.on_behalf_of.clone(),
                },
                action: case.action.clone(),
                resource: support::resource(&case.on),
                context: Context {
                    now_ms: case.now_ms.unwrap_or(fixture.now_ms),
                    attested: case.attested.unwrap_or(true),
                },
            },
        );
        let expected = if case.expect == "allow" {
            let by = match case.by.as_deref().expect("an allowed case names its grant") {
                "ownership" => Grant::Ownership,
                row => Grant::Relation(RelationId::new(row).expect("a relation id")),
            };
            Decision::Allow(Allowance {
                by,
                valid_until_ms: case.valid_until_ms,
            })
        } else {
            let reason: DenyReason =
                serde_json::from_value(serde_json::Value::String(case.expect.clone()))
                    .expect("a deny reason");
            assert_ne!(
                reason,
                DenyReason::Unknown,
                "{}: unknown reason {}",
                case.name,
                case.expect
            );
            Decision::Deny(reason)
        };
        assert_eq!(decision, expected, "{}", case.name);
    }
}

/// A small world of its own: a space with a file in it, registered the way
/// an adapter registers a later resource kind.
struct Space {
    policy: Policy,
    facts: PolicySnapshot,
    reader: PrincipalId,
    space: ResourceRef,
    file: ResourceRef,
}

fn space() -> Space {
    let spec = |inherits| ActionSpec {
        on: ResourceKind::new("file").expect("valid"),
        reserved: false,
        inherits,
        requester_must_hold: false,
        needs_attestation: false,
        team_only: false,
    };
    let policy = Policy::v1()
        .with_kind("space", ScopeKind::Organization, Some("organization"))
        .and_then(|policy| policy.with_kind("file", ScopeKind::Organization, Some("space")))
        .and_then(|policy| policy.with_action("file.browse", spec(true)))
        .and_then(|policy| policy.with_action("file.annotate", spec(false)))
        .and_then(|policy| policy.with_role("space.reader", &["file.browse"]))
        .and_then(|policy| policy.with_role("space.annotator", &["file.annotate"]))
        .expect("an adapter's rows register");

    let org = OrgId::new("org-harbor").expect("valid");
    let scope = Scope::Organization(org.clone());
    let reader = PrincipalId::new("prn-theo").expect("valid");
    let resource = |kind: &str, id: &str| {
        ResourceRef::new(
            scope.clone(),
            ResourceKind::new(kind).expect("valid"),
            ResourceId::new(id).expect("valid"),
        )
    };
    let space = resource("space", "docs");
    let file = resource("file", "readme");
    let row = |id: &str, role: &str| RelationRow {
        id: RelationId::new(id).expect("valid"),
        subject: Subject::Principal { id: reader.clone() },
        role: RoleName::new(role).expect("valid"),
        object: space.clone(),
        condition: Condition::default(),
    };

    let mut facts = PolicySnapshot::new();
    facts
        .organization(
            org,
            OrganizationFacts {
                kind: OrganizationKind::Team,
                person: None,
            },
        )
        .principal(
            reader.clone(),
            PrincipalFacts {
                scope,
                kind: dure_team::id::PrincipalKind::new("person").expect("valid"),
                standing: Standing::Active,
                owner: None,
                expires_at_ms: None,
            },
        )
        .parent(file.clone(), space.clone())
        .row(row("r-space-reader", "space.reader"))
        .row(row("r-space-annotator", "space.annotator"));
    Space {
        policy,
        facts,
        reader,
        space,
        file,
    }
}

#[test]
fn a_row_on_an_ancestor_grants_only_an_action_that_inherits() {
    let Space {
        policy,
        facts,
        reader,
        space,
        file,
    } = space();
    let ask = |action: &str, on: &ResourceRef| {
        authorize(
            &policy,
            &facts,
            &request(&reader, &Action::new(action).expect("valid"), on, 1000),
        )
    };

    assert_eq!(
        ask("file.browse", &file),
        Decision::Allow(Allowance {
            by: Grant::Relation(RelationId::new("r-space-reader").expect("valid")),
            valid_until_ms: None,
        })
    );
    assert_eq!(
        ask("file.annotate", &file),
        Decision::Deny(DenyReason::NoGrant)
    );
    // The action is asked on a file, never on the space that grants it.
    assert_eq!(
        ask("file.browse", &space),
        Decision::Deny(DenyReason::WrongResource)
    );
}

#[test]
fn an_organization_the_store_does_not_know_is_refused() {
    let Space {
        policy,
        mut facts,
        reader,
        file,
        ..
    } = space();
    // The principal claims a scope whose organization has no record.
    let nowhere = Scope::Organization(OrgId::new("org-nowhere").expect("valid"));
    let mut stray = facts_of(&facts, &reader);
    stray.scope = nowhere.clone();
    facts.principal(reader.clone(), stray);
    let on = ResourceRef::new(nowhere, file.kind.clone(), file.id.clone());

    let decision = authorize(
        &policy,
        &facts,
        &request(
            &reader,
            &Action::new("file.browse").expect("valid"),
            &on,
            1000,
        ),
    );
    assert_eq!(decision, Decision::Deny(DenyReason::UnknownOrganization));
}

fn facts_of(facts: &PolicySnapshot, principal: &PrincipalId) -> PrincipalFacts {
    use dure_team::policy::PolicyFacts;
    facts.principal(principal).expect("a known principal")
}

#[test]
fn a_deny_reason_from_a_newer_peer_decodes_as_unknown() {
    let reason: DenyReason = serde_json::from_str("\"quota_exceeded\"").expect("decodes");
    assert_eq!(reason, DenyReason::Unknown);
    assert_eq!(
        serde_json::to_string(&DenyReason::NeedsAttestation).expect("encodes"),
        "\"needs_attestation\""
    );
}
