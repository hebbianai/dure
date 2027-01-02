//! The team space's rules, with no I/O.
//!
//! A team space is where a person, their teammates and their agents talk.
//! This crate decides who may do what there. Everything that stores, carries
//! or shows a team space is an adapter that asks this crate and never decides
//! on its own.
//!
//! The [`policy`] module is the one authority: [`policy::authorize`] answers
//! a single request, and [`policy::authorized_objects`] and
//! [`policy::authorized_subjects`] list what the same rules allow, so a list
//! can never disagree with a check.

#![forbid(unsafe_code)]

pub mod admission;
pub mod ask;
pub mod audit;
pub mod choices;
pub mod conversation;
pub mod decision;
pub mod fence;
pub mod file;
pub mod foreign;
pub mod frame;
mod handle;
pub mod home;
pub mod host;
pub mod id;
pub mod identity;
pub mod invite_link;
pub mod member;
#[cfg(any(test, feature = "memory"))]
pub mod memory;
pub mod names;
pub mod notify;
pub mod policy;
pub mod principal;
pub mod quote;
pub mod redact;
pub mod resource;
pub mod retention;
mod wire;
