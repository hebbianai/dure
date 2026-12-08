//! What the evaluator asks about the world. A store answers from indexed
//! rows; the evaluator alone decides what the answers mean.

use crate::id::{DeviceId, OrgId, PrincipalId, ResourceId, ResourceKind, RoleName};
use crate::policy::relation::RelationRow;
use crate::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts};
use crate::resource::{ResourceRef, Scope};

/// The most rows whose subject is a set that one object may carry. A store
/// refuses to write more, and the evaluator reads no more.
pub const MAX_SET_ROWS: usize = 16;

/// The narrow view one evaluation reads. Every method is a keyed lookup or a
/// bounded page: none returns a whole organization or conversation.
///
/// A store implements the lookups and encodes no rule. In particular the two
/// candidate pages return who or what *might* be allowed; the evaluator
/// passes each candidate through [`authorize`](crate::policy::authorize).
pub trait PolicyFacts {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts>;

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts>;

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts>;

    /// The resource directly above `resource`, if it has one.
    fn parent(&self, resource: &ResourceRef) -> Option<ResourceRef>;

    /// Who owns `resource`, for the actions reserved to an owner. What
    /// someone made is theirs: a message's owner is its author.
    fn owner(&self, resource: &ResourceRef) -> Option<PrincipalId>;

    /// The people whoever made `resource` was bounded by when making it
    /// ([`Actor::on_behalf_of`](crate::policy::Actor)): empty for a person's
    /// own work, and for an agent's under its owner alone.
    fn made_for(&self, resource: &ResourceRef) -> Vec<PrincipalId>;

    /// The rows on `object` whose subject is `principal` itself.
    fn own_rows(&self, principal: &PrincipalId, object: &ResourceRef) -> Vec<RelationRow>;

    /// The rows on `object` whose subject is a set, at most [`MAX_SET_ROWS`].
    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow>;

    /// Candidate objects: ids of the resources of `kind` in `scope` that
    /// carry a row of `principal`'s own, or a row of one of `set_roles`
    /// whose subject is a set `principal` belongs to by a row of their own
    /// (the set's role on the set's object). Ascending, after `after`, at
    /// most `limit`.
    ///
    /// A row for a set someone is not in, or of a role that counts only
    /// beside another, makes its object nobody's candidate: what carries
    /// only such rows is not passed over, and so not found, by anyone it
    /// gives nothing to.
    fn candidate_objects(
        &self,
        principal: &PrincipalId,
        scope: &Scope,
        kind: &ResourceKind,
        set_roles: &[RoleName],
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Vec<ResourceId>;

    /// Candidate subjects: the principals with a row of their own on
    /// `object`, holding `role` when one is named, ascending, after `after`,
    /// at most `limit`.
    fn holders(
        &self,
        object: &ResourceRef,
        role: Option<&RoleName>,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId>;
}
