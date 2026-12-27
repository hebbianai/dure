//! The desktop's host for Antigravity's account usage reader
//! (`dure_provider_profile::usage_check::antigravity_reader`): `agy` as the
//! app's launches find it, and the app's error output for an answer the
//! reader does not know.

use dure_provider_profile::usage_check::antigravity_reader::{self, AntigravityUsageHost};

use crate::usage_launch::DesktopLaunch;

/// Antigravity's usage reader as the desktop runs it.
pub(crate) type AntigravityUsage = antigravity_reader::AntigravityUsage<DesktopAntigravity>;

/// What the desktop gives Antigravity's usage reader.
pub(crate) struct DesktopAntigravity;

impl AntigravityUsageHost for DesktopAntigravity {
    type Launch = DesktopLaunch;

    fn unrecognized_answer(what: &'static str) {
        eprintln!("antigravity usage: agy's answer had an unrecognized shape: {what}");
    }
}
