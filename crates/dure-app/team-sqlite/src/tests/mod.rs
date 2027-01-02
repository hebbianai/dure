// What people's apps sign, and the keys they sign with: the core's own, so
// that both crates' tests mean the same by a signature.
#[path = "../../../team/tests/support/app.rs"]
mod app;
#[path = "../../../team/tests/support/keys.rs"]
mod keys;

mod agents;
mod asks;
mod decisions;
mod differential;
mod file;
mod files;
mod flood;
mod home;
mod kept;
mod members;
mod old_stores;
mod plans;
mod quotes;
mod search;
mod steps;
mod store;
mod support;
mod versions;
