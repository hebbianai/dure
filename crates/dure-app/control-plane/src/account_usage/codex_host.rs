//! The backend's host for Codex's account usage reader
//! (`dure_provider_profile::usage_check::codex_reader`): `codex` as the
//! backend's own launches find it ([`BackendLaunch`]), and the version its
//! App Server connections name.

use dure_provider_profile::usage_check::codex_reader::{self, CodexUsageHost};

use super::launch::BackendLaunch;

/// Codex's usage reader as the backend runs it.
pub(crate) type CodexUsage = codex_reader::CodexUsage<BackendCodex>;

/// What the backend gives Codex's usage reader.
pub(crate) struct BackendCodex;

impl CodexUsageHost for BackendCodex {
    /// As the backend's own App Server connections name it
    /// (`codex_structured_connection`).
    const CLIENT_VERSION: &'static str = env!("CARGO_PKG_VERSION");
    type Launch = BackendLaunch;
}
