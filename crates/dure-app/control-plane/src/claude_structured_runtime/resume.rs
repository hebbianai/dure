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
    /// Refuses with it.
    Park,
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
            Err(failure) if is_failed_start(failure.error) => failure,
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
        if self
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

/// Whether a start ended in a failure its journal records. A login that can't
/// be used starts nothing, and an uncertain attach may still run.
fn is_failed_start(error: ClaudeStructuredRuntimeErrorV1) -> bool {
    matches!(
        error,
        ClaudeStructuredRuntimeErrorV1::HostAttachFailed
            | ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom
            | ClaudeStructuredRuntimeErrorV1::RuntimeChanged
            | ClaudeStructuredRuntimeErrorV1::RelayReadinessFailed
            | ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired
    )
}
