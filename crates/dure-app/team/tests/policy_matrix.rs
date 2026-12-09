//! The policy contract: who may do what, from `testdata/policy-matrix-v1.json`.

mod support;

use std::collections::BTreeMap;

use dure_team::id::{
    Action, DeviceId, KeystoreClass, OrgId, PrincipalId, PrincipalKind, RelationId, ResourceId,
    ResourceKind, RoleName,
};
use dure_team::policy::{
    AccessRequest, ActionSpec, Actor, Allowance, Attested, Condition, Context, Decision,
    DenyReason, Grant, Policy, PolicyFacts, PolicySnapshot, RelationRow, RoleDef, RowError,
    Subject, authorize, check_row,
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
        actor: Actor::of(principal.clone()),
        action: action.clone(),
        resource: on.clone(),
        context: Context {
            now_ms,
            attested: Attested::Present,
        },
    }
}

fn person_role<'a>(name: &'a str, on: &'a str, actions: &'a [&'a str]) -> RoleDef<'a> {
    RoleDef {
        name,
        on,
        actions,
        holders: &[PrincipalKind::PERSON],
        requires: None,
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
                let asked = AccessRequest {
                    actor: fixture.on_own_device(&principal),
                    ..request(&principal, action, &on, fixture.now_ms)
                };
                let decision = authorize(&policy, &facts, &asked);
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

/// The built-in vocabulary is part of the contract. Removing an attribute
/// from an action, an action from a role or a kind from a role's holders
/// fails here even where no matrix cell happens to depend on it.
#[test]
fn the_built_in_vocabulary_is_exactly_what_the_contract_states() {
    let fixture = support::fixture();
    let policy = Policy::v1();

    let kinds: BTreeMap<String, support::KindEntry> = policy
        .kinds()
        .map(|(kind, spec)| {
            let entry = support::KindEntry {
                scope: spec.scope,
                parent: spec.parent.as_ref().map(ToString::to_string),
                boundary: spec.boundary,
            };
            (kind.to_string(), entry)
        })
        .collect();
    assert_eq!(kinds, fixture.kinds);

    let actions: BTreeMap<String, support::ActionEntry> = policy
        .actions()
        .map(|(action, spec)| {
            let entry = support::ActionEntry {
                on: spec.on.to_string(),
                reserved: spec.reserved,
                inherits: spec.inherits,
                author_only: spec.author_only,
                requester_must_hold: spec.requester_must_hold,
                needs_attestation: spec.needs_attestation,
                needs_presence: spec.needs_presence,
                team_only: spec.team_only,
            };
            (action.to_string(), entry)
        })
        .collect();
    assert_eq!(actions, fixture.actions);

    let roles: BTreeMap<String, support::RoleEntry> = policy
        .roles()
        .map(|(role, spec)| {
            let entry = support::RoleEntry {
                on: spec.on.to_string(),
                actions: spec.actions.iter().map(ToString::to_string).collect(),
                holders: spec.holders.iter().map(ToString::to_string).collect(),
                requires: spec.requires.as_ref().map(ToString::to_string),
            };
            (role.to_string(), entry)
        })
        .collect();
    assert_eq!(roles, fixture.roles);

    let bound: Vec<String> = policy.bound_keystores().map(ToString::to_string).collect();
    assert_eq!(bound, fixture.bound_keystores);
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
        let own = fixture.on_own_device(&case.principal).device;
        let own = own.filter(|_| case.attested.is_none());
        let decision = authorize(
            &policy,
            &facts,
            &AccessRequest {
                actor: Actor {
                    principal: case.principal.clone(),
                    device: case.device.clone().or(own),
                    on_behalf_of: case.on_behalf_of.clone(),
                    managers: case.managers.clone(),
                },
                action: case.action.clone(),
                resource: support::resource(&case.on),
                context: Context {
                    now_ms: case.now_ms.unwrap_or(fixture.now_ms),
                    attested: case.attested.unwrap_or(Attested::Present),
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

/// Which keystore classes bind a key is data: a host in a disposable test
/// root adds the one its test apps have.
#[test]
fn a_host_may_take_another_keystore_class_as_bound() {
    let fixture = support::fixture();
    let facts = fixture.snapshot();
    let create = AccessRequest {
        actor: Actor {
            device: Some(DeviceId::new("mdev-theo-file").expect("valid")),
            ..Actor::of(PrincipalId::new("prn-theo").expect("valid"))
        },
        action: Action::new("conversation.create").expect("valid"),
        resource: support::resource("org-harbor/organization/org-harbor"),
        context: Context {
            now_ms: fixture.now_ms,
            attested: Attested::Signed,
        },
    };
    assert_eq!(
        authorize(&Policy::v1(), &facts, &create),
        Decision::Deny(DenyReason::NeedsAttestation)
    );
    let testing = Policy::v1()
        .with_bound_keystore(KeystoreClass::FILE)
        .expect("a class");
    assert!(authorize(&testing, &facts, &create).is_allowed());
}

/// What needs the person there needs their device's word too, whether or not
/// a row says both.
#[test]
fn an_action_that_needs_presence_alone_still_needs_it() {
    let policy = Policy::v1()
        .with_action(
            "organization.dissolve",
            ActionSpec {
                needs_presence: true,
                ..ActionSpec::on("organization").expect("valid")
            },
        )
        .and_then(|policy| {
            policy.with_role(person_role(
                "organization.dissolver",
                "organization",
                &["organization.dissolve"],
            ))
        })
        .expect("an adapter's rows register");
    let on = support::resource("org-harbor/organization/org-harbor");
    let mina = PrincipalId::new("prn-mina").expect("valid");
    let mut facts = support::fixture().snapshot();
    facts.add_row(RelationRow {
        id: RelationId::new("r-dissolver").expect("valid"),
        subject: Subject::Principal { id: mina.clone() },
        role: RoleName::new("organization.dissolver").expect("valid"),
        object: on.clone(),
        condition: Condition::default(),
    });
    let dissolve = Action::new("organization.dissolve").expect("valid");
    let own = support::fixture().on_own_device(&mina);
    let asked = |attested| {
        let mut request = request(&mina, &dissolve, &on, 1_000);
        request.actor = own.clone();
        request.context.attested = attested;
        authorize(&policy, &facts, &request)
    };
    assert_eq!(
        asked(Attested::No),
        Decision::Deny(DenyReason::NeedsAttestation)
    );
    assert_eq!(
        asked(Attested::Signed),
        Decision::Deny(DenyReason::NeedsPresence)
    );
    assert!(asked(Attested::Present).is_allowed());
}

/// A small world of its own: a space with a file in it, registered the way
/// an adapter registers a later resource kind.
struct Space {
    policy: Policy,
    facts: PolicySnapshot,
    reader: PrincipalId,
    organization: ResourceRef,
    space: ResourceRef,
    file: ResourceRef,
}

fn space() -> Space {
    let file_action = |inherits| ActionSpec {
        inherits,
        ..ActionSpec::on("file").expect("valid")
    };
    let policy = Policy::v1()
        .with_kind("space", ScopeKind::Organization, Some("organization"))
        .and_then(|policy| policy.with_kind("file", ScopeKind::Organization, Some("space")))
        .and_then(|policy| policy.with_action("file.browse", file_action(true)))
        .and_then(|policy| policy.with_action("file.annotate", file_action(false)))
        .and_then(|policy| policy.with_role(person_role("file.reader", "file", &["file.browse"])))
        .and_then(|policy| {
            policy.with_role(person_role("file.annotator", "file", &["file.annotate"]))
        })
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
    let organization = resource("organization", "org-harbor");
    let space = resource("space", "docs");
    let file = resource("file", "readme");

    let mut facts = PolicySnapshot::new();
    facts
        .add_organization(
            org,
            OrganizationFacts {
                kind: OrganizationKind::Team,
                person: None,
            },
        )
        .add_principal(
            reader.clone(),
            PrincipalFacts {
                scope,
                kind: PrincipalKind::new("person").expect("valid"),
                standing: Standing::Active,
                owner: None,
                expires_at_ms: None,
            },
        )
        .set_parent(space.clone(), organization.clone())
        .set_parent(file.clone(), space.clone());
    Space {
        policy,
        facts,
        reader,
        organization,
        space,
        file,
    }
}

fn row(id: &str, principal: &PrincipalId, role: &str, on: &ResourceRef) -> RelationRow {
    RelationRow {
        id: RelationId::new(id).expect("valid"),
        subject: Subject::Principal {
            id: principal.clone(),
        },
        role: RoleName::new(role).expect("valid"),
        object: on.clone(),
        condition: Condition::default(),
    }
}

fn allowed_by(row: &str) -> Decision {
    Decision::Allow(Allowance {
        by: Grant::Relation(RelationId::new(row).expect("valid")),
        valid_until_ms: None,
    })
}

#[test]
fn a_row_on_an_ancestor_grants_only_an_action_that_inherits() {
    let Space {
        policy,
        mut facts,
        reader,
        space,
        file,
        ..
    } = space();
    facts.add_row(row("r-space-reader", &reader, "file.reader", &space));
    // A role whose action does not inherit fits only its own kind, so this
    // row could not have been written and is not read.
    let annotator = row("r-space-annotator", &reader, "file.annotator", &space);
    assert_eq!(
        check_row(&policy, &facts, &annotator),
        Err(RowError::RoleNotForObject)
    );
    facts.add_row(annotator);
    let ask = |action: &str, on: &ResourceRef| {
        authorize(
            &policy,
            &facts,
            &request(&reader, &Action::new(action).expect("valid"), on, 1000),
        )
    };

    assert_eq!(ask("file.browse", &file), allowed_by("r-space-reader"));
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
fn a_parent_of_the_wrong_kind_is_no_parent() {
    let Space {
        policy,
        mut facts,
        reader,
        organization,
        file,
        ..
    } = space();
    let browse = Action::new("file.browse").expect("valid");
    facts.add_row(row("r-org-reader", &reader, "file.reader", &organization));

    // Through its space, the file is reached from the organization.
    assert_eq!(
        authorize(&policy, &facts, &request(&reader, &browse, &file, 1000)),
        allowed_by("r-org-reader")
    );
    // A store that names the organization as the file's parent, skipping the
    // space a file belongs to, routes no grant.
    facts.set_parent(file.clone(), organization);
    assert_eq!(
        authorize(&policy, &facts, &request(&reader, &browse, &file, 1000)),
        Decision::Deny(DenyReason::NoGrant)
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
    let browse = Action::new("file.browse").expect("valid");

    // An organization of a kind this build does not know admits nobody.
    let harbor = OrgId::new("org-harbor").expect("valid");
    let kind: OrganizationKind = serde_json::from_str("\"federation\"").expect("decodes");
    assert_eq!(kind, OrganizationKind::Unknown);
    facts.add_organization(harbor, OrganizationFacts { kind, person: None });
    assert_eq!(
        authorize(&policy, &facts, &request(&reader, &browse, &file, 1000)),
        Decision::Deny(DenyReason::UnknownOrganization)
    );

    // Nor does one with no record at all.
    let nowhere = Scope::Organization(OrgId::new("org-nowhere").expect("valid"));
    let mut stray = facts.principal(&reader).expect("a known principal");
    stray.scope = nowhere.clone();
    facts.add_principal(reader.clone(), stray);
    let on = ResourceRef::new(nowhere, file.kind.clone(), file.id.clone());
    assert_eq!(
        authorize(&policy, &facts, &request(&reader, &browse, &on, 1000)),
        Decision::Deny(DenyReason::UnknownOrganization)
    );
}

/// With one more action on a message that inherits, registered the way a
/// later slice registers its own.
#[test]
fn nothing_on_an_organization_reaches_into_a_conversation() {
    let fixture = support::fixture();
    let mut facts = fixture.snapshot();
    let pin = ActionSpec {
        inherits: true,
        ..ActionSpec::on("message").expect("valid")
    };
    let policy = support::policy()
        .with_action("message.pin", pin)
        .and_then(|policy| {
            policy.with_role(person_role("message.pinner", "message", &["message.pin"]))
        })
        .expect("the rows register");

    let harbor = support::resource("org-harbor/organization/org-harbor");
    let dm = support::resource("org-harbor/conversation/dm-theo-zoe");
    let message = support::resource("org-harbor/message/m-dm-zoe");
    let mina = PrincipalId::new("prn-mina").expect("valid");
    let theo = PrincipalId::new("prn-theo").expect("valid");
    // The organization's owner is given the role on the organization, and
    // one participant is given it on the DM itself.
    let above = row("r-org-mina-pinner", &mina, "message.pinner", &harbor);
    let inside = row("r-dm-theo-pinner", &theo, "message.pinner", &dm);
    facts.add_row(above.clone()).add_row(inside.clone());

    let pin = Action::new("message.pin").expect("valid");
    let ask = |principal: &PrincipalId| {
        authorize(
            &policy,
            &facts,
            &request(principal, &pin, &message, fixture.now_ms),
        )
    };
    assert_eq!(ask(&mina), Decision::Deny(DenyReason::NoGrant));
    assert_eq!(ask(&theo), allowed_by("r-dm-theo-pinner"));
    // The row above the boundary is refused when written, too.
    assert_eq!(
        check_row(&policy, &facts, &above),
        Err(RowError::RoleNotForObject)
    );
    assert_eq!(check_row(&policy, &facts, &inside), Ok(()));
}

#[test]
fn only_an_agent_is_named_as_a_manager() {
    let fixture = support::fixture();
    let policy = support::policy();
    let mut facts = fixture.snapshot();
    let design = support::resource("org-harbor/conversation/design");
    let reviewer = PrincipalId::new("prn-reviewer").expect("valid");
    let post = Action::new("message.post").expect("valid");
    // A record no command writes: a person that carries an owner, and is a
    // member of the channel. Being of the same owner and allowed there does
    // not make it a manager.
    let odd = PrincipalId::new("prn-mina-alt").expect("valid");
    let mut person = facts
        .principal(&PrincipalId::new("prn-mina").expect("valid"))
        .expect("known");
    person.owner = Some(PrincipalId::new("prn-mina").expect("valid"));
    facts.add_principal(odd.clone(), person);
    facts.add_row(row("r-des-alt", &odd, "conversation.member", &design));

    let ask = |managers: Vec<PrincipalId>| {
        let mut request = request(&reviewer, &post, &design, fixture.now_ms);
        request.actor.managers = managers;
        authorize(&policy, &facts, &request)
    };
    assert_eq!(ask(vec![odd]), Decision::Deny(DenyReason::ManagerCeiling));
    assert_eq!(
        ask(vec![PrincipalId::new("prn-lead").expect("valid")]),
        allowed_by("r-des-reviewer")
    );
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
