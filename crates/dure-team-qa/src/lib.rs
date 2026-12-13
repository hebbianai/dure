//! The team space's integration scenarios, and the scripts that run them
//! through a real relay (#1435, lane Q1 of #1286).
//!
//! Each scenario holds one side of a team connection to the desktop-member
//! contract (D0, #1286): what a host answers a hostile member, how it shares
//! its connection places in a flood, how a watch outlives the relay's idle cut,
//! what a host older than the app looks like. It stands on the other side
//! itself, with scripts that send and read the contract's frames and record how
//! every call ended.
//!
//! - [`device`]: a scripted device. It dials the relay, pins the host, sends a
//!   hello with any credential and request over any TLS version, writes frames
//!   and reads them back, and tells the host's silence (a TLS `close_notify`
//!   before any frame) from a lost connection. It does what an honest client
//!   never does, so it is not `dure-hub-client`, whose address and pin it
//!   takes. A member's honest calls move to that client's team calls once
//!   they exist (K1).
//! - [`host`]: a scripted host. It registers a relay id under a certificate of
//!   its own and hands each connection, inside TLS, to the script.
//! - [`HostUnderTest`]: what a scenario needs from the host it checks. The
//!   [`fake`] host implements it from the contract's text, so the scenarios
//!   run before the real host (E1) exists; the backend that hosts a team
//!   organization implements it next.
//! - [`scenarios`]: each scenario, returning a [`Report`] of named checks.
//!
//! Nothing here reads a team document beyond the names the contract puts on
//! its frames and refusals: the documents belong to `dure-team`.

pub mod clocks;
pub mod credential;
pub mod device;
pub mod fake;
pub mod frames;
pub mod host;
pub mod line;
pub mod report;
pub mod scenarios;
mod socket;
mod under_test;

pub use clocks::Clocks;
pub use credential::{Credential, SessionFacts};
pub use report::{Check, Report};
pub use under_test::{HostUnderTest, Member};
