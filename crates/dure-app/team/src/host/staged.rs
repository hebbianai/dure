//! The facts as they will be once what a transition has drafted so far is
//! written, so a later row of the same transition is checked beside it: an
//! invite, and a member a restored host gets back, are given their roles by
//! the transition that puts them on record, and the rows a new channel gives
//! to sets are counted together.

use super::Change;
use crate::id::{DeviceId, OrgId, PrincipalId, ResourceId, ResourceKind, RoleName};
use crate::policy::{MAX_SET_ROWS, PolicyFacts, RelationRow, Subject};
use crate::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts};
use crate::resource::{ResourceRef, Scope};

pub(super) struct Staged<'a> {
    pub(super) facts: &'a dyn PolicyFacts,
    pub(super) changes: &'a [Change],
    /// The organization's own, where a drafted founding makes it.
    pub(super) scope: Scope,
}

impl Staged<'_> {
    /// The rows drafted on `object` whose subject is one `wanted` takes.
    fn drafted(&self, object: &ResourceRef, wanted: impl Fn(&Subject) -> bool) -> Vec<RelationRow> {
        self.changes
            .iter()
            .filter_map(|change| match change {
                Change::AddRelation(row) if &row.object == object && wanted(&row.subject) => {
                    Some(row.clone())
                }
                _ => None,
            })
            .collect()
    }
}

impl PolicyFacts for Staged<'_> {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts> {
        let drafted = self.changes.iter().find_map(|change| match change {
            Change::AddPerson { facts, person } if &person.id == id => Some(facts.clone()),
            Change::AddInvite { facts, invite } if &PrincipalId::of_invite(&invite.id) == id => {
                Some(facts.clone())
            }
            Change::Found(charter) => charter
                .person(&self.scope)
                .filter(|(person, _)| person == id)
                .map(|(_, facts)| facts),
            _ => None,
        });
        drafted.or_else(|| self.facts.principal(id))
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts> {
        self.facts.device(id)
    }

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts> {
        let drafted = self.changes.iter().find_map(|change| match change {
            Change::Found(charter) if matches!(&self.scope, Scope::Organization(it) if it == id) => {
                Some(charter.facts())
            }
            _ => None,
        });
        drafted.or_else(|| self.facts.organization(id))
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
        rows.extend(self.drafted(
            object,
            |subject| matches!(subject, Subject::Principal { id } if id == principal),
        ));
        rows
    }

    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow> {
        let mut rows = self.facts.set_rows(object);
        rows.extend(self.drafted(object, |subject| matches!(subject, Subject::Set(_))));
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
