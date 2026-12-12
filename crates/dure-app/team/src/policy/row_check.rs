//! What a relation row must satisfy before a store writes it.

use serde::{Deserialize, Serialize};

use crate::policy::facts::{MAX_SET_ROWS, PolicyFacts};
use crate::policy::relation::{RelationRow, Subject};
use crate::policy::vocabulary::Policy;
use crate::resource::Scope;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowError {
    UnknownRole,
    UnknownResourceKind,
    /// The role cannot be given on this kind of object: it belongs to
    /// another kind, or to a kind below a boundary this object is above.
    RoleNotForObject,
    UnknownPrincipal,
    UnknownOrganization,
    /// The subject, the set's object and the row's object must share a scope.
    Scope,
    /// A principal kind this build does not know can hold no role.
    PrincipalKind,
    /// A personal organization admits only its person and their agents.
    PersonalOrganization,
    /// The role is not one a principal of this kind may hold.
    HolderKind,
    /// The role counts only beside another role the subject does not hold
    /// on this object: a moderator is a member first.
    RequiresRole,
    /// The set's role is not one that can be held on the set's object.
    SetRoleNotForObject,
    TooManySetRows,
    /// A reason a newer peer sent that this build does not know.
    #[serde(other)]
    Unknown,
}

/// Whether `row` may be written. A store calls this inside the transaction
/// that writes the row.
pub fn check_row(
    policy: &Policy,
    facts: &dyn PolicyFacts,
    row: &RelationRow,
) -> Result<(), RowError> {
    let role = policy.role(&row.role).ok_or(RowError::UnknownRole)?;
    let object_kind = policy
        .kind(&row.object.kind)
        .ok_or(RowError::UnknownResourceKind)?;
    if object_kind.scope != row.object.scope.kind() {
        return Err(RowError::Scope);
    }
    if !policy.role_fits(&row.role, &row.object.kind) {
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
            if !policy.role_admits(&row.role, &principal.kind) {
                return Err(RowError::HolderKind);
            }
            if let Some(required) = &role.requires {
                let holds = facts.own_rows(id, &row.object).iter().any(|other| {
                    &other.role == required
                        && matches!(&other.subject, Subject::Principal { id: holder } if holder == id)
                });
                if !holds {
                    return Err(RowError::RequiresRole);
                }
            }
        }
        Subject::Set(set) => {
            // A role that requires another may be given to a set. Who holds
            // the other is not known here and changes later, so it is
            // asked of each of the set's members when the row is read.
            if set.object.scope != row.object.scope {
                return Err(RowError::Scope);
            }
            if !policy.role_fits(&set.role, &set.object.kind) {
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
