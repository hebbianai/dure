//! One team-space organization, stored in one SQLite file on its host.
//!
//! [`dure_team`] holds every rule. This crate answers what the rules ask
//! about an organization and writes what they decide, and decides nothing
//! itself. The in-memory host of that crate is the contract: for the same
//! requests this store gives the same answers.
//!
//! It keeps what people in a team need to talk: who they are and what they
//! may do, conversations, messages and threads, what each has read, limits,
//! the log watchers follow, and the audit log; and the agents of a personal
//! workspace with the messages on their way to them, and the files that go
//! between them and their person (#2651). It keeps no
//! notification choices or retention yet. A request that would store one
//! of those fails whole ([`StoreError::NotKept`]).

#![forbid(unsafe_code)]

mod agent;
mod apply;
mod disk;
mod error;
mod facts;
mod file;
mod home;
mod id;
mod member;
mod row;
mod statement;
mod store;
#[cfg(test)]
mod tests;
mod upload;

pub use error::StoreError;
pub use file::sealed_name;
pub use home::{HomeRecords, StartMessage};
pub use store::{
    Ports, SecretEnd, SecretNotice, SecretOffer, SecretUse, SecretWait, Stored, TeamStore,
    UsedSecret,
};
pub use upload::{Incoming, Staged};
