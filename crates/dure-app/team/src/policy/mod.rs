//! Who may do what to which resource.
//!
//! Policy is data: [`Policy`] holds the vocabulary of actions, kinds and
//! roles, and [`RelationRow`]s say who holds which role on what. One function
//! reads them, [`authorize`], in this order:
//!
//! 1. **Scope.** The actor and the resource are in the same organization or
//!    the same home. A personal organization admits only its person and that
//!    person's agents.
//! 2. **Standing.** The principal and its device are active and unexpired.
//! 3. **Reserved actions** go to the person who owns the resource. No row
//!    grants one.
//! 4. **A grant.** A row on the resource gives the actor, or a set it belongs
//!    to, a role that carries the action. A role counts only for the kinds
//!    of principal that may hold it, and beside the role it requires. A row
//!    on an ancestor counts only for an action marked as inheriting, and
//!    never from above a boundary: nothing on an organization reaches into
//!    a conversation. An action marked author-only also needs the actor to
//!    be the one who made the resource, bounded by the same people as then.
//! 5. **Ceilings.** The person who owns an agent must be allowed too, and so
//!    must every agent that manages it.
//! 6. **Requesters.** For the actions marked so, everyone an agent's turn
//!    is bounded by must be allowed too: the person who asked, and the
//!    owner of every agent the request passed through.
//!
//! A row that could not have been written is not read. Anything else is
//! denied. Rates and volumes are not decided here.

mod authorize;
mod facts;
mod list;
mod relation;
mod row_check;
mod snapshot;
mod v1;
mod vocabulary;

pub(crate) use authorize::could;
pub use authorize::{
    AccessRequest, Actor, Allowance, Attested, Context, Decision, DenyReason, Grant, MAX_MANAGERS,
    MAX_REQUESTERS, authorize,
};
pub use facts::{MAX_SET_ROWS, PolicyFacts};
pub(crate) use list::pass_over;
pub use list::{
    ListError, MAX_LIST_PASSED, MAX_PAGE, Page, PageRequest, authorized_objects,
    authorized_subjects, set_roles,
};
pub use relation::{Condition, RelationRow, SetRef, Subject};
pub use row_check::{RowError, check_row};
pub use snapshot::PolicySnapshot;
pub use vocabulary::{ActionSpec, KindSpec, MAX_ANCESTRY, Policy, PolicyError, RoleDef, RoleSpec};
