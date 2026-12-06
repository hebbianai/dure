//! What a relation row must satisfy before a store writes it.

use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::{RelationRow, Subject};
use crate::policy::vocabulary::Policy;
use crate::resource::Scope;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowError {
    UnknownRole,
    UnknownResourceKind,
    /// The role is not one that can be given on this kind of object.
    RoleNotForObject,
    UnknownPrincipal,
    UnknownOrganization,
    /// The subject, the set's object and the row's object must share a scope.
    Scope,
    /// A principal kind this build does not know can hold no role.
    PrincipalKind,
    /// A personal organization admits only its person and their agents.
    PersonalOrganization,
    /// The set's role is not one that can be held on the set's object.
    SetRoleNotForObject,
    TooManySetRows,
}

/// Whether `row` may be written. A store calls this inside the transaction
/// that writes the row.
pub fn check_row(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    row: &RelationRow,
) -> Result<(), RowError> {
    let role_kind = policy.role_kind(&row.role).ok_or(RowError::UnknownRole)?;
    let object_kind = policy
        .kind(&row.object.kind)
        .ok_or(RowError::UnknownResourceKind)?;
    if object_kind.scope != row.object.scope.kind() {
        return Err(RowError::Scope);
    }
    // A role is given on its own kind, or on a kind above it when every one
    // of its actions inherits.
    let inherited = || {
        policy.is_same_or_ancestor(&row.object.kind, role_kind)
            && policy.role_actions(&row.role).is_some_and(|actions| {
                actions
                    .iter()
                    .all(|action| policy.action(action).is_some_and(|spec| spec.inherits))
            })
    };
    if role_kind != &row.object.kind && !inherited() {
        return Err(RowError::RoleNotForObject);
    }

    match &row.subject {
        Subject::Principal { id } => {
            let principal = facts.principal(id).ok_or(RowError::UnknownPrincipal)?;
            if principal.scope != row.object.scope {
                return Err(RowError::Scope);
            }
            if !principal.kind.is_known() {
                return Err(RowError::PrincipalKind);
            }
            if let Scope::Organization(org) = &row.object.scope {
                let organization = facts
                    .organization(org)
                    .ok_or(RowError::UnknownOrganization)?;
                if !organization.admits(id, &principal) {
                    return Err(RowError::PersonalOrganization);
                }
            }
        }
        Subject::Set(set) => {
            if set.object.scope != row.object.scope {
                return Err(RowError::Scope);
            }
            if policy.role_kind(&set.role) != Some(&set.object.kind) {
                return Err(RowError::SetRoleNotForObject);
            }
            let others = facts
                .set_rows(&row.object)
                .iter()
                .filter(|other| other.id != row.id)
                .count();
            if others >= MAX_SET_ROWS {
                return Err(RowError::TooManySetRows);
            }
        }
    }
    Ok(())
}
