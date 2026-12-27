//! The hub identifies local exits. Only the backend can verify and resume their binding.
use crate::permission::PhonePermission;
use dure_hub_protocol::catalog::{HubCatalog, HubCatalogEntry, SessionFailureSummary};
use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};

pub trait SessionResumes: Send + Sync {
    fn offer(&self, rows: &mut [&mut HubCatalogEntry]);
    fn resume(
        &self,
        target: ResumeSession,
        device: &str,
        permission: &PhonePermission,
    ) -> ResumeOutcome;
}

pub(super) fn offer(
    catalog: &mut HubCatalog,
    backend: Option<&dyn SessionResumes>,
    local: impl Fn(&str) -> bool,
) {
    let mut rows = Vec::new();
    for row in &mut catalog.sessions {
        row.resume_session = false;
        if local(&row.box_id) && candidate(row) {
            rows.push(row);
        }
    }
    if !rows.is_empty()
        && let Some(backend) = backend
    {
        backend.offer(&mut rows);
    }
}

pub(crate) fn candidate(row: &HubCatalogEntry) -> bool {
    row.last_conversation
        && row.lifecycle == "exited"
        && row.session_class == "managed"
        && row
            .presentation
            .as_ref()
            .is_none_or(|p| p.resting_since_ms.is_none())
        && unexpected_exit(row.failure.as_ref(), &row.terminal_epoch)
}

/// A stop has no failure. A sign-in failure belongs to account recovery.
#[must_use]
pub fn unexpected_exit(failure: Option<&SessionFailureSummary>, epoch: &str) -> bool {
    failure.is_some_and(|f| f.code == "provider_exited" && f.terminal_epoch == epoch)
}
