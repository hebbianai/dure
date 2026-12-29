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
/// The cursors of whoever watches an organization (contract D0, 9.3): text
/// that only this host can make or read. The rules are the core's, which says
/// what a cursor holds and how long it lasts.
mod cursor;
mod gate;
mod home;
/// The organizations this backend hosts, each open in its store, and the one
/// way a request reaches one.
mod host;
mod personal;
/// What a host gives the rules that only a running host has: the time, and
/// a check of the signatures members send. The store gives new ids itself.
mod ports;
/// Whether this host takes a device that keeps its keys in a plain file as
/// one the system binds its keys to (D0 section 7, ruling 12). Such keys
/// exist only in a disposable test root, made by a development build of the
/// app; this host takes them only where it was started for such a test too.
mod test_keys;
mod trouble;
/// What a member's watch of an organization needs beside the core's rules
/// (#1405 point 11, D0 9.2): a wake for when the organization stores
/// something, and the call that ends a removed device's connections. Its
/// cursors are sealed by the host ([`super::cursor`]).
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
