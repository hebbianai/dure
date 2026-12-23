//! The desktop's host for Codex's account usage reader
//! (`dure_provider_profile::usage_check::codex_reader`): `codex` as the
//! app's launches find it, and the app's version for App Server.

use dure_provider_profile::usage_check::codex_reader::{self, CodexUsageHost};

use crate::usage_launch::DesktopLaunch;

/// Codex's usage reader as the desktop runs it.
pub(crate) type CodexUsage = codex_reader::CodexUsage<DesktopCodex>;

/// What the desktop gives Codex's usage reader.
pub(crate) struct DesktopCodex;

impl CodexUsageHost for DesktopCodex {
    const CLIENT_VERSION: &'static str = env!("CARGO_PKG_VERSION");
    type Launch = DesktopLaunch;
}
