use hebbian_process_sampler::ProcessSnapshot;
use hmux_host::local_protocol::SessionRetirementReceiptReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IdleRetirementDecision {
    Eligible,
    Preserve(SessionRetirementReceiptReason),
}

#[derive(Clone, Copy)]
pub(crate) struct IdleRetirementInput<'a> {
    /// A configured lifetime policy or an explicit manual sweep authorizes
    /// evaluation. Ordinary detach/EOF never reaches this function.
    pub(crate) authorized: bool,
    pub(crate) other_attachments: usize,
    pub(crate) provider_exited: bool,
    pub(crate) provider_pid: u32,
    pub(crate) provider_identity_matches: bool,
    pub(crate) expected_program: &'a str,
    pub(crate) snapshot: Option<&'a ProcessSnapshot>,
}

/// Decide only from one complete Host-local observation.
///
/// OS sampling errors are represented as `None` and preserve the session. The
/// caller still performs a reversible process-session freeze before committing
/// termination, because no userspace snapshot can close the final fork race.
pub(crate) fn evaluate_idle_retirement(input: IdleRetirementInput<'_>) -> IdleRetirementDecision {
    if !input.authorized {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::PolicyNotConfigured,
        );
    }
    if input.other_attachments != 0 {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::OtherClientsAttached,
        );
    }
    if input.provider_exited {
        return IdleRetirementDecision::Preserve(SessionRetirementReceiptReason::SessionExited);
    }
    if !input.provider_identity_matches {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::ProviderIdentityChanged,
        );
    }
    let Some(snapshot) = input.snapshot else {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::ProcessObservationUnavailable,
        );
    };
    let Some(provider) = snapshot
        .processes
        .iter()
        .find(|process| process.pid == input.provider_pid)
    else {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::ProviderIdentityChanged,
        );
    };
    let observed_program = provider
        .command
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_start_matches('-');
    let expected_program = input
        .expected_program
        .rsplit('/')
        .next()
        .unwrap_or(input.expected_program)
        .trim_start_matches('-');
    if provider.session_id != input.provider_pid || observed_program != expected_program {
        return IdleRetirementDecision::Preserve(
            SessionRetirementReceiptReason::ProviderIdentityChanged,
        );
    }
    if snapshot.processes.iter().any(|process| {
        process.pid != input.provider_pid && process.session_id == input.provider_pid
    }) {
        return IdleRetirementDecision::Preserve(SessionRetirementReceiptReason::ProviderBusy);
    }
    IdleRetirementDecision::Eligible
}

/// Evaluates idle retirement against a coalesced snapshot, reconfirming once
/// with a fresh snapshot when the exact provider generation still matches but
/// the cached snapshot reports `ProviderIdentityChanged`.
///
/// A cached census can retain a transient startup/re-exec or stuck fallback
/// command line such as `(sh)` or `[sh]` even though the expected provider
/// process is running normally.
pub(crate) fn evaluate_idle_retirement_with_fresh_recheck(
    input: IdleRetirementInput<'_>,
    fresh_snapshot: impl FnOnce() -> Option<ProcessSnapshot>,
) -> IdleRetirementDecision {
    let decision = evaluate_idle_retirement(input);
    if input.provider_identity_matches
        && decision
            == IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProviderIdentityChanged,
            )
    {
        if let Some(fresh) = fresh_snapshot() {
            return evaluate_idle_retirement(IdleRetirementInput {
                snapshot: Some(&fresh),
                ..input
            });
        }
    }
    decision
}

#[cfg(test)]
mod tests {
    use super::*;
    use hebbian_process_sampler::ProcessRecord;
    use std::cell::Cell;

    fn snapshot(processes: Vec<ProcessRecord>) -> ProcessSnapshot {
        ProcessSnapshot {
            revision: 1,
            processes,
        }
    }

    fn process(pid: u32, parent_pid: u32, session_id: u32, command: &str) -> ProcessRecord {
        ProcessRecord {
            pid,
            parent_pid,
            session_id,
            command: command.into(),
        }
    }

    fn input(snapshot: Option<&ProcessSnapshot>) -> IdleRetirementInput<'_> {
        IdleRetirementInput {
            authorized: true,
            other_attachments: 0,
            provider_exited: false,
            provider_pid: 42,
            provider_identity_matches: true,
            expected_program: "/bin/zsh",
            snapshot,
        }
    }

    #[test]
    fn only_the_original_shell_is_eligible() {
        let census = snapshot(vec![process(42, 1, 42, "-zsh")]);
        assert_eq!(
            evaluate_idle_retirement(input(Some(&census))),
            IdleRetirementDecision::Eligible
        );
    }

    #[test]
    fn background_and_stopped_jobs_are_blocking_session_members() {
        let census = snapshot(vec![process(42, 1, 42, "zsh"), process(84, 42, 42, "pnpm")]);
        assert_eq!(
            evaluate_idle_retirement(input(Some(&census))),
            IdleRetirementDecision::Preserve(SessionRetirementReceiptReason::ProviderBusy)
        );
    }

    #[test]
    fn another_attachment_wins_before_process_observation() {
        let mut candidate = input(None);
        candidate.other_attachments = 1;
        assert_eq!(
            evaluate_idle_retirement(candidate),
            IdleRetirementDecision::Preserve(SessionRetirementReceiptReason::OtherClientsAttached)
        );
    }

    #[test]
    fn unavailable_or_changed_process_evidence_preserves() {
        assert_eq!(
            evaluate_idle_retirement(input(None)),
            IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProcessObservationUnavailable
            )
        );
        let census = snapshot(vec![process(42, 1, 42, "sleep")]);
        assert_eq!(
            evaluate_idle_retirement(input(Some(&census))),
            IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProviderIdentityChanged
            )
        );
    }

    #[test]
    fn stale_fallback_command_rechecks_with_a_fresh_snapshot() {
        for stale_command in ["(zsh)", "[zsh]"] {
            let stale = snapshot(vec![process(42, 1, 42, stale_command)]);
            let fresh = snapshot(vec![process(42, 1, 42, "/bin/zsh")]);
            let calls = Cell::new(0);
            let decision =
                evaluate_idle_retirement_with_fresh_recheck(input(Some(&stale)), || {
                    calls.set(calls.get() + 1);
                    Some(fresh.clone())
                });
            assert_eq!(decision, IdleRetirementDecision::Eligible);
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn fresh_recheck_still_preserves_when_program_changed_or_fresh_read_unavailable() {
        let stale = snapshot(vec![process(42, 1, 42, "sleep")]);
        let fresh = snapshot(vec![process(42, 1, 42, "sleep")]);
        assert_eq!(
            evaluate_idle_retirement_with_fresh_recheck(input(Some(&stale)), || Some(fresh)),
            IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProviderIdentityChanged
            )
        );
        assert_eq!(
            evaluate_idle_retirement_with_fresh_recheck(input(Some(&stale)), || None),
            IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProviderIdentityChanged
            )
        );

        let calls = Cell::new(0);
        let mut mismatched_start = input(Some(&stale));
        mismatched_start.provider_identity_matches = false;
        assert_eq!(
            evaluate_idle_retirement_with_fresh_recheck(mismatched_start, || {
                calls.set(calls.get() + 1);
                Some(snapshot(vec![process(42, 1, 42, "/bin/zsh")]))
            }),
            IdleRetirementDecision::Preserve(
                SessionRetirementReceiptReason::ProviderIdentityChanged
            )
        );
        assert_eq!(calls.get(), 0);
    }
}
