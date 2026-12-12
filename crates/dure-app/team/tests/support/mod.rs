//! Loads `testdata/policy-matrix-v1.json` into the crate's own types. The
//! file writes references in a short form (`org-harbor/conversation/design`,
//! `home:home-mac/session/s1`) that only these tests read.

#![allow(dead_code)]

pub mod app;
pub mod keys;
pub mod member;
pub mod world;

use std::collections::BTreeMap;

use dure_team::id::{
    Action, DeviceId, HomeId, KeystoreClass, OrgId, PrincipalId, PrincipalKind, RelationId,
    ResourceId, ResourceKind, RoleName,
};
use dure_team::policy::{
    ActionSpec, Actor, Attested, Condition, Policy, PolicySnapshot, RelationRow, SetRef, Subject,
};
use dure_team::principal::{
    DeviceFacts, OrganizationFacts, OrganizationKind, PrincipalFacts, Standing,
};
use dure_team::resource::{ResourceRef, Scope, ScopeKind};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    pub now_ms: i64,
    pub kinds: BTreeMap<String, KindEntry>,
    pub actions: BTreeMap<String, ActionEntry>,
    pub roles: BTreeMap<String, RoleEntry>,
    pub bound_keystores: Vec<String>,
    organizations: Vec<OrganizationEntry>,
    principals: Vec<PrincipalEntry>,
    devices: Vec<DeviceEntry>,
    resources: Vec<ResourceEntry>,
    rows: Vec<RowEntry>,
    bundles: BTreeMap<String, Vec<String>>,
    pub matrix: Vec<MatrixEntry>,
    pub cases: Vec<Case>,
}

/// One kind of the built-in vocabulary, as the contract states it. An
/// attribute the file does not name is false, and one this loader does not
/// know is an error, so a misspelt attribute cannot pass as a default.
#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KindEntry {
    pub scope: ScopeKind,
    pub parent: Option<String>,
    #[serde(default)]
    pub boundary: bool,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionEntry {
    pub on: String,
    #[serde(default)]
    pub reserved: bool,
    #[serde(default)]
    pub inherits: bool,
    #[serde(default)]
    pub author_only: bool,
    #[serde(default)]
    pub requester_must_hold: bool,
    #[serde(default)]
    pub needs_attestation: bool,
    #[serde(default)]
    pub needs_presence: bool,
    #[serde(default)]
    pub team_only: bool,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RoleEntry {
    pub on: String,
    pub actions: std::collections::BTreeSet<String>,
    pub holders: std::collections::BTreeSet<String>,
    pub requires: Option<String>,
}

#[derive(Deserialize)]
struct OrganizationEntry {
    id: OrgId,
    kind: OrganizationKind,
    person: Option<PrincipalId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrincipalEntry {
    id: PrincipalId,
    #[serde(rename = "in")]
    scope: String,
    kind: PrincipalKind,
    standing: Option<Standing>,
    owner: Option<PrincipalId>,
    expires_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceEntry {
    id: DeviceId,
    principal: PrincipalId,
    keystore: KeystoreClass,
    standing: Option<Standing>,
    expires_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceEntry {
    #[serde(rename = "ref")]
    resource: String,
    parent: Option<String>,
    owner: Option<PrincipalId>,
    #[serde(default)]
    made_for: Vec<PrincipalId>,
}

#[derive(Deserialize)]
struct RowEntry {
    id: RelationId,
    subject: String,
    role: RoleName,
    on: String,
    #[serde(default)]
    condition: Condition,
}

#[derive(Deserialize)]
pub struct MatrixEntry {
    pub principal: PrincipalId,
    pub on: String,
    allow: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Case {
    pub name: String,
    pub principal: PrincipalId,
    pub device: Option<DeviceId>,
    #[serde(default)]
    pub on_behalf_of: Vec<PrincipalId>,
    #[serde(default)]
    pub managers: Vec<PrincipalId>,
    pub action: Action,
    pub on: String,
    pub attested: Option<Attested>,
    pub now_ms: Option<i64>,
    /// `allow`, or the reason a denial names.
    pub expect: String,
    /// The row that grants, or `ownership`.
    pub by: Option<String>,
    pub valid_until_ms: Option<i64>,
}

pub fn fixture() -> Fixture {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/testdata/policy-matrix-v1.json"
    );
    let body = std::fs::read_to_string(path).expect("read the policy matrix");
    serde_json::from_str(&body).expect("the policy matrix decodes")
}

/// The built-in vocabulary plus the rows a home adapter registers for what a
/// paired device can do today. The team core defines none of these: the
/// tests add them the way the phone hub will.
pub fn policy() -> Policy {
    let reserved = |on: &str| ActionSpec {
        reserved: true,
        ..ActionSpec::on(on).expect("valid")
    };
    Policy::v1()
        .with_kind("host", ScopeKind::Home, None)
        .and_then(|policy| policy.with_kind("session", ScopeKind::Home, Some("host")))
        .and_then(|policy| policy.with_action("host.catalog.read", reserved("host")))
        .and_then(|policy| policy.with_action("terminal.input", reserved("session")))
        .and_then(|policy| policy.with_action("approval.answer", reserved("session")))
        .expect("the home rows register")
}

pub fn scope(text: &str) -> Scope {
    match text.strip_prefix("home:") {
        Some(home) => Scope::Home(HomeId::new(home).expect("a home id")),
        None => Scope::Organization(OrgId::new(text).expect("an organization id")),
    }
}

/// `scope/kind/id`.
pub fn resource(text: &str) -> ResourceRef {
    let mut parts = text.rsplitn(3, '/');
    let id = parts.next().expect("a resource id");
    let kind = parts.next().expect("a resource kind");
    let scope_text = parts.next().expect("a scope");
    ResourceRef::new(
        scope(scope_text),
        ResourceKind::new(kind).expect("a resource kind"),
        ResourceId::new(id).expect("a resource id"),
    )
}

/// A principal id, or `scope/kind/id#role` for a set.
fn subject(text: &str) -> Subject {
    match text.split_once('#') {
        Some((object, role)) => Subject::Set(SetRef {
            object: resource(object),
            role: RoleName::new(role).expect("a role"),
        }),
        None => Subject::Principal {
            id: PrincipalId::new(text).expect("a principal id"),
        },
    }
}

impl Fixture {
    pub fn snapshot(&self) -> PolicySnapshot {
        let mut snapshot = PolicySnapshot::new();
        for entry in &self.organizations {
            snapshot.add_organization(
                entry.id.clone(),
                OrganizationFacts {
                    kind: entry.kind,
                    person: entry.person.clone(),
                },
            );
        }
        for entry in &self.principals {
            snapshot.add_principal(
                entry.id.clone(),
                PrincipalFacts {
                    scope: scope(&entry.scope),
                    kind: entry.kind.clone(),
                    standing: entry.standing.unwrap_or(Standing::Active),
                    owner: entry.owner.clone(),
                    expires_at_ms: entry.expires_at_ms,
                },
            );
        }
        for entry in &self.devices {
            snapshot.add_device(
                entry.id.clone(),
                DeviceFacts {
                    principal: entry.principal.clone(),
                    standing: entry.standing.unwrap_or(Standing::Active),
                    expires_at_ms: entry.expires_at_ms,
                    keystore: entry.keystore.clone(),
                },
            );
        }
        for entry in &self.resources {
            let child = resource(&entry.resource);
            if let Some(parent) = &entry.parent {
                snapshot.set_parent(child.clone(), resource(parent));
            }
            if let Some(owner) = &entry.owner {
                snapshot.set_owner(child.clone(), owner.clone());
            }
            if !entry.made_for.is_empty() {
                snapshot.set_made_for(child, entry.made_for.clone());
            }
        }
        for entry in &self.rows {
            snapshot.add_row(RelationRow {
                id: entry.id.clone(),
                subject: subject(&entry.subject),
                role: entry.role.clone(),
                object: resource(&entry.on),
                condition: entry.condition.clone(),
            });
        }
        snapshot
    }

    /// Someone asking on their own device, as the file's comment says which
    /// one that is. Who has no such device asks from none.
    pub fn on_own_device(&self, principal: &PrincipalId) -> Actor {
        let bound =
            |class: &KeystoreClass| self.bound_keystores.iter().any(|it| it == class.as_str());
        let own = self.devices.iter().find(|entry| {
            &entry.principal == principal
                && entry.standing.is_none()
                && entry.expires_at_ms.is_none()
                && bound(&entry.keystore)
        });
        Actor {
            device: own.map(|entry| entry.id.clone()),
            ..Actor::of(principal.clone())
        }
    }

    pub fn principals(&self) -> Vec<PrincipalId> {
        self.principals
            .iter()
            .map(|entry| entry.id.clone())
            .collect()
    }

    pub fn resources(&self) -> Vec<ResourceRef> {
        self.resources
            .iter()
            .map(|entry| resource(&entry.resource))
            .collect()
    }

    pub fn scopes(&self) -> Vec<Scope> {
        let mut scopes: Vec<Scope> = self
            .principals
            .iter()
            .map(|entry| scope(&entry.scope))
            .collect();
        scopes.sort();
        scopes.dedup();
        scopes
    }

    /// What the matrix allows `principal` on `resource`, with each `@BUNDLE`
    /// written out. Everything the matrix does not list is denied.
    pub fn allowed(&self, principal: &PrincipalId, on: &ResourceRef) -> Vec<Action> {
        let mut allowed = Vec::new();
        for entry in &self.matrix {
            if &entry.principal != principal || &resource(&entry.on) != on {
                continue;
            }
            for name in &entry.allow {
                let names = match name.strip_prefix('@') {
                    Some(bundle) => self.bundles.get(bundle).expect("a defined bundle").clone(),
                    None => vec![name.clone()],
                };
                allowed.extend(
                    names
                        .into_iter()
                        .map(|name| Action::new(name).expect("an action")),
                );
            }
        }
        allowed
    }
}
