//! The backend's host for Antigravity's account usage reader
//! (`dure_provider_profile::usage_check::antigravity_reader`): `agy` as the
//! backend's own launches find it ([`BackendLaunch`]).

use dure_provider_profile::usage_check::antigravity_reader::{self, AntigravityUsageHost};

use super::launch::BackendLaunch;

/// Antigravity's usage reader as the backend runs it.
pub(crate) type AntigravityUsage = antigravity_reader::AntigravityUsage<BackendAntigravity>;

/// What the backend gives Antigravity's usage reader.
pub(crate) struct BackendAntigravity;

impl AntigravityUsageHost for BackendAntigravity {
    type Launch = BackendLaunch;

    /// Noted nowhere else: the account's reading says
    /// `antigravity_usage_unrecognized`, and the backend's log holds only
    /// the events its catalogue names.
    fn unrecognized_answer(_what: &'static str) {}
}
