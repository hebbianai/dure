//! The team organizations this backend hosts (#1286; lane E1 of the
//! desktop teammate milestone, #1433).
//!
//! The rules are `dure-team`'s and the storage is `dure-team-sqlite`'s. This
//! module gives them what only a running host has: where organizations are
//! kept (`home.rs`), the time, new ids and the check of a signature
//! (`ports.rs`), what seals a watcher's cursor (`cursor.rs`), and the one way a request reaches an organization
//! (`host.rs`). Its person's personal workspace (#2651) is kept and served
//! beside them, and never with them (`personal.rs`).
//!
//! # Under the phone hub's host lock
//!
//! Members reach an organization through the phone hub's identity, which
//! only the backend holding the hub's host lock serves with. That backend is
//! also the only one that opens organizations: the phone hub opens every
//! one when it starts hosting, and closes them before it lets the lock go.
//! Each store also locks its own file, so another process that tries is
//! refused, not trusted. A shutdown cut short can let the lock go while a
//! store still holds its file; the next host then opens that organization
//! when it is next asked for.

mod attested;
mod cursor;
mod gate;
mod home;
mod host;
mod personal;
mod ports;
mod test_keys;
#[cfg(test)]
mod tests;
mod trouble;
mod watch;

pub(crate) use attested::SignedCommand;
pub(crate) use gate::Gate;
pub(crate) use home::TeamHome;
pub(crate) use host::{Listed, State, TeamHost, TeamHostError};
pub(crate) use personal::{
    AnsweredBy, Beginning, Carried, Decided, Due, EndedTurn, Mention, Offered, Opened,
    PersonalError, PersonalWorkspace, Planned, Reading, Said, SecretState, TurnSaid, UNCONFIRMED,
    UploadError, Versions, Who,
};
pub(crate) use ports::{holds, system_clock};
pub(crate) use trouble::record_work_failed;
