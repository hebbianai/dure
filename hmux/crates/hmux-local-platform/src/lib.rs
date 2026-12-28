//! Local OS capabilities shared by the session Host and its clients.
//!
//! Kernel credentials, carrier IO, private files, and what a program keeps of
//! its own panic live here. Session lifecycle, discovery publication, and
//! recovery transactions remain with their callers; this crate has no Host,
//! Client, or runtime dependency.

#![forbid(unsafe_op_in_unsafe_fn)]

pub mod local_peer_identity;
#[cfg(windows)]
pub mod other_accounts;
pub mod panic_evidence;
pub mod parent_process;
pub mod peer_attestation;
pub mod private_storage;
pub mod processor_load;
#[cfg(windows)]
pub mod standard_handles;
pub mod transport;
pub mod user_scope;
#[cfg(windows)]
mod windows_security;
