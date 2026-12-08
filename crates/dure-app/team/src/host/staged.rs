//! The facts as they will be once the rows a transition has drafted so far
//! are written, so a later row of the same transition is checked beside
//! them: the rows a new channel gives to sets are counted together.

use crate::id::{DeviceId, OrgId, PrincipalId, ResourceId, ResourceKind, RoleName};
use crate::policy::{MAX_SET_ROWS, PolicyFacts, RelationRow, Subject};
use crate::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts};
use crate::resource::{ResourceRef, Scope};

pub(super) struct Staged<'a> {
    pub(super) facts: &'a dyn PolicyFacts,
    pub(super) rows: &'a [RelationRow],
}

impl PolicyFacts for Staged<'_> {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts> {
        self.facts.principal(id)
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts> {
        self.facts.device(id)
    }

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts> {
        self.facts.organization(id)
    }

    fn parent(&self, resource: &ResourceRef) -> Option<ResourceRef> {
        self.facts.parent(resource)
    }

    fn owner(&self, resource: &ResourceRef) -> Option<PrincipalId> {
        self.facts.owner(resource)
    }

    fn made_for(&self, resource: &ResourceRef) -> Vec<PrincipalId> {
        self.facts.made_for(resource)
    }

    fn own_rows(&self, principal: &PrincipalId, object: &ResourceRef) -> Vec<RelationRow> {
        let mut rows = self.facts.own_rows(principal, object);
        rows.extend(
            self.rows
                .iter()
                .filter(|row| {
                    &row.object == object
                        && matches!(&row.subject, Subject::Principal { id } if id == principal)
                })
                .cloned(),
        );
        rows
    }

    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow> {
        let mut rows = self.facts.set_rows(object);
        rows.extend(
            self.rows
                .iter()
                .filter(|row| &row.object == object && matches!(row.subject, Subject::Set(_)))
                .cloned(),
        );
        rows.truncate(MAX_SET_ROWS);
        rows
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
        self.facts
            .candidate_objects(principal, scope, kind, set_roles, after, limit)
    }

    fn holders(
        &self,
        object: &ResourceRef,
        role: Option<&RoleName>,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        self.facts.holders(object, role, after, limit)
    }
}
