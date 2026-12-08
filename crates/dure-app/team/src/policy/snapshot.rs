//! Policy facts held in memory: what a store loads for one evaluation, and
//! what the contract tests run against with no store at all.

use std::collections::{BTreeMap, BTreeSet};

use crate::id::{DeviceId, OrgId, PrincipalId, RelationId, ResourceId, ResourceKind, RoleName};
use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::{RelationRow, Subject};
use crate::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts, Standing};
use crate::resource::{ResourceRef, Scope};

#[derive(Clone, Debug, Default)]
pub struct PolicySnapshot {
    organizations: BTreeMap<OrgId, OrganizationFacts>,
    principals: BTreeMap<PrincipalId, PrincipalFacts>,
    devices: BTreeMap<DeviceId, DeviceFacts>,
    parents: BTreeMap<ResourceRef, ResourceRef>,
    owners: BTreeMap<ResourceRef, PrincipalId>,
    made_for: BTreeMap<ResourceRef, Vec<PrincipalId>>,
    rows: Vec<RelationRow>,
}

impl PolicySnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_organization(&mut self, id: OrgId, facts: OrganizationFacts) -> &mut Self {
        self.organizations.insert(id, facts);
        self
    }

    pub fn add_principal(&mut self, id: PrincipalId, facts: PrincipalFacts) -> &mut Self {
        self.principals.insert(id, facts);
        self
    }

    /// Takes a principal out, and no row of theirs: one who holds any is not
    /// taken out but loses their standing.
    pub fn remove_principal(&mut self, id: &PrincipalId) -> &mut Self {
        self.principals.remove(id);
        self
    }

    /// The devices of `principal` that are in use, in the order of their
    /// ids, at most `limit`.
    pub fn devices_of(&self, principal: &PrincipalId, limit: usize) -> Vec<DeviceId> {
        self.devices
            .iter()
            .filter(|(_, facts)| {
                &facts.principal == principal && facts.standing == Standing::Active
            })
            .take(limit)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn add_device(&mut self, id: DeviceId, facts: DeviceFacts) -> &mut Self {
        self.devices.insert(id, facts);
        self
    }

    pub fn remove_device(&mut self, id: &DeviceId) -> &mut Self {
        self.devices.remove(id);
        self
    }

    pub fn set_parent(&mut self, child: ResourceRef, parent: ResourceRef) -> &mut Self {
        self.parents.insert(child, parent);
        self
    }

    pub fn set_owner(&mut self, resource: ResourceRef, owner: PrincipalId) -> &mut Self {
        self.owners.insert(resource, owner);
        self
    }

    pub fn set_made_for(&mut self, resource: ResourceRef, people: Vec<PrincipalId>) -> &mut Self {
        self.made_for.insert(resource, people);
        self
    }

    pub fn add_row(&mut self, row: RelationRow) -> &mut Self {
        self.rows.push(row);
        self
    }

    pub fn remove_row(&mut self, id: &RelationId) -> &mut Self {
        self.rows.retain(|row| &row.id != id);
        self
    }

    pub fn rows(&self) -> &[RelationRow] {
        &self.rows
    }
}

fn is_own(row: &RelationRow, principal: &PrincipalId) -> bool {
    matches!(&row.subject, Subject::Principal { id } if id == principal)
}

fn page<T: Ord + Clone>(found: BTreeSet<T>, after: Option<&T>, limit: usize) -> Vec<T> {
    found
        .into_iter()
        .filter(|item| after.is_none_or(|after| item > after))
        .take(limit)
        .collect()
}

impl PolicyFacts for PolicySnapshot {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts> {
        self.principals.get(id).cloned()
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts> {
        self.devices.get(id).cloned()
    }

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts> {
        self.organizations.get(id).cloned()
    }

    fn parent(&self, resource: &ResourceRef) -> Option<ResourceRef> {
        self.parents.get(resource).cloned()
    }

    fn owner(&self, resource: &ResourceRef) -> Option<PrincipalId> {
        self.owners.get(resource).cloned()
    }

    fn made_for(&self, resource: &ResourceRef) -> Vec<PrincipalId> {
        self.made_for.get(resource).cloned().unwrap_or_default()
    }

    fn own_rows(&self, principal: &PrincipalId, object: &ResourceRef) -> Vec<RelationRow> {
        self.rows
            .iter()
            .filter(|row| &row.object == object && is_own(row, principal))
            .cloned()
            .collect()
    }

    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow> {
        self.rows
            .iter()
            .filter(|row| &row.object == object && matches!(row.subject, Subject::Set(_)))
            .take(MAX_SET_ROWS)
            .cloned()
            .collect()
    }

    fn candidate_objects(
        &self,
        principal: &PrincipalId,
        scope: &Scope,
        kind: &ResourceKind,
        set_roles: &[RoleName],
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Vec<ResourceId> {
        let in_set = |row: &RelationRow| match &row.subject {
            Subject::Principal { .. } => false,
            Subject::Set(set) => {
                set_roles.contains(&row.role)
                    && self.rows.iter().any(|mine| {
                        is_own(mine, principal)
                            && mine.object == set.object
                            && mine.role == set.role
                    })
            }
        };
        let found = self
            .rows
            .iter()
            .filter(|row| &row.object.scope == scope && &row.object.kind == kind)
            .filter(|row| is_own(row, principal) || in_set(row))
            .map(|row| row.object.id.clone())
            .collect();
        page(found, after, limit)
    }

    fn holders(
        &self,
        object: &ResourceRef,
        role: Option<&RoleName>,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        let found = self
            .rows
            .iter()
            .filter(|row| &row.object == object && role.is_none_or(|role| &row.role == role))
            .filter_map(|row| match &row.subject {
                Subject::Principal { id } => Some(id.clone()),
                Subject::Set(_) => None,
            })
            .collect();
        page(found, after, limit)
    }
}
