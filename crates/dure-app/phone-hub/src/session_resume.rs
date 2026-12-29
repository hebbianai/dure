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
        && (unexpected_exit(row.failure.as_ref(), &row.terminal_epoch)
            || (!has_current_epoch_failure(row.failure.as_ref(), &row.terminal_epoch)
                && row
                    .presentation
                    .as_ref()
                    .is_some_and(|p| p.unfinished.is_some())))
}

/// Whether `failure` belongs to `epoch` (for example a sign-in failure or
/// unexpected exit on this exact terminal generation).
#[must_use]
pub fn has_current_epoch_failure(failure: Option<&SessionFailureSummary>, epoch: &str) -> bool {
    failure.is_some_and(|f| f.terminal_epoch == epoch)
}

/// A stop has no failure. A sign-in failure belongs to account recovery.
#[must_use]
pub fn unexpected_exit(failure: Option<&SessionFailureSummary>, epoch: &str) -> bool {
    failure.is_some_and(|f| f.code == "provider_exited" && f.terminal_epoch == epoch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::{SessionPresentation, SessionUnfinished};

    fn exited_managed() -> HubCatalogEntry {
        let mut row =
            crate::catalog::entry_from(&crate::test_hub::descriptor(), "this-laptop", "Box", None);
        row.last_conversation = true;
        row.lifecycle = "exited".into();
        row.session_class = "managed".into();
        row.terminal_epoch = "epoch-1".into();
        row
    }

    fn unfinished() -> SessionUnfinished {
        SessionUnfinished {
            episode: "rest:term:ep1:1".into(),
            trigger: "stopped".into(),
            worktree: None,
            cause: Some("no_completed_turn".into()),
            last_sentence: None,
            observed_at_ms: 1_700_000_000_000,
            dismissable: true,
        }
    }

    #[test]
    fn unfinished_candidate_excludes_sign_in_exit_on_current_epoch() {
        let mut stopped = exited_managed();
        stopped.presentation = Some(SessionPresentation {
            unfinished: Some(unfinished()),
            ..SessionPresentation::default()
        });
        assert!(candidate(&stopped));

        let mut sign_in_exit = stopped.clone();
        sign_in_exit.failure = Some(SessionFailureSummary {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "epoch-1".into(),
            occurred_unix_ms: "1700000000000".into(),
        });
        assert!(!candidate(&sign_in_exit));

        let mut stale_failure = stopped;
        stale_failure.failure = Some(SessionFailureSummary {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "older-epoch".into(),
            occurred_unix_ms: "1699999999000".into(),
        });
        assert!(candidate(&stale_failure));
    }
}
