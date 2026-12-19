//! The people of a team organization, its membership log and its invites
//! (#1402), as the host's store keeps them: their tables (`schema.sql`, the
//! file's second version), the lookups the rules ask of them and the writes
//! of what the rules decide.

mod apply;
mod facts;
mod row;
pub(crate) mod statement;

pub(crate) use apply::{add_principal, write};
pub(crate) use facts::*;
