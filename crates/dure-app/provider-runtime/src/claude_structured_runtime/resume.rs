//! What a Resume does with a launch whose failure the journal records.
//!
//! Automatic recovery parks on it, so a failing Claude isn't started on a
//! timer. A Resume is the explicit start the journal waits for: it starts the
//! same conversation again on a new runtime (#3870). The app also asks for one
//! by itself while an open Chat has no runtime, so failed starts are limited
//! as another provider's are ([`LaunchFailures`]).

use super::*;

/// What an attach does with a recorded launch failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecordedFailure {
    /// Refuses with it, or with the hold while starts are held: a Resume
    /// can't start it then.
    Park,
    /// Refuses with it as recorded, for an open, which then launches itself.
    Report,
    /// Starts the conversation on a new runtime, unless starts are held.
    Relaunch,
}

impl<S> ClaudeStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    /// `attach_existing` for an explicit start.
    pub(crate) async fn resume_existing_with_detail(
        &self,
        selection: &AgentRuntimeSelectionV1,
        binding: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredReplacementFailureV1> {
        let failure = match self
            .attach_existing_found(
                selection,
                binding,
                AccountLookup::Bound,
                RecordedFailure::Relaunch,
            )
            .await
        {
            Err(failure) => failure,
            resumed => return resumed,
        };
        // The start that failed may have written the conversation's new
        // binding; the session that ends is that one's.
        let failed = match self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await
        {
            Ok(Some(failed)) => failed,
            _ => return Err(failure),
        };
        if is_failed_start(failure.error, failed.runtime != binding.runtime)
            && self
                .launch_failures
                .record_failed_start(&self.conversation_service, &failed)
                .await
        {
            return Err(ClaudeStructuredReplacementFailureV1 {
                detail: failure.detail,
                ..ClaudeStructuredRuntimeErrorV1::StartsFailed.into()
            });
        }
        Err(failure)
    }
}

/// Whether `error` is a start that failed, which counts toward the hold.
/// `replaced` says that the Resume had begun a new runtime: a stop that
/// failed then is the cleanup of its failed start.
///
/// A login that can't be used, no room on the disk and a changed program have
/// a cause a person fixes. Holding those would refuse the Resume that follows
/// the fix.
fn is_failed_start(error: ClaudeStructuredRuntimeErrorV1, replaced: bool) -> bool {
    match error {
        ClaudeStructuredRuntimeErrorV1::HostAttachFailed
        | ClaudeStructuredRuntimeErrorV1::RelayReadinessFailed
        | ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired => true,
        ClaudeStructuredRuntimeErrorV1::StopFailed => replaced,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_whose_cause_a_person_fixes_does_not_count_toward_the_hold() {
        use ClaudeStructuredRuntimeErrorV1 as Claude;
        for error in [
            Claude::HostAttachFailed,
            Claude::RelayReadinessFailed,
            Claude::ManagedCreateRecoveryRequired,
        ] {
            assert!(is_failed_start(error, true), "{error:?}");
            assert!(is_failed_start(error, false), "{error:?}");
        }
        // An invalid request waits on a person's fix too, and the Resume
        // after it then starts it (#3475).
        for error in [
            Claude::RuntimeNoRoom,
            Claude::RuntimeChanged,
            Claude::RequestInvalid,
            Claude::WorkspaceUnavailable,
            Claude::CredentialUnavailable,
            Claude::CredentialStale,
            Claude::HostAttachUncertain,
            Claude::ConversationHeld,
            Claude::StartsFailed,
        ] {
            assert!(!is_failed_start(error, true), "{error:?}");
        }
        // The old runtime's stop started nothing; a new one's did.
        assert!(is_failed_start(Claude::StopFailed, true));
        assert!(!is_failed_start(Claude::StopFailed, false));
    }
}
