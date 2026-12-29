use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeTransitionStore, AgentTimelineStore, DomainStore,
    ProviderCredentialProfileStore,
};
use hmux_client::ManagedCreateReconcileRequest;

use super::journal::ClaudeRuntimeLaunchStateV1;
use super::{ClaudeStructuredRuntimeErrorV1, ClaudeStructuredRuntimeManager};
use crate::managed_launch_left::{LaunchLeft, left_by};

impl<S> ClaudeStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    /// Stops what a failed start of `binding` left, if anything. A stop claims
    /// the relay's cleanup, which an unfinished launch refuses, so that launch
    /// is settled first (#3532).
    pub(crate) async fn stop_unrecorded(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        let Some(context) = self
            .runtime_context_for_stop(&binding.interaction_session_id)
            .await?
        else {
            return Ok(());
        };
        let Some(prepared) =
            self.read_runtime(&context.binding, &context.workspace_id, &context.cwd)?
        else {
            return Ok(());
        };
        if prepared.journal.state() == ClaudeRuntimeLaunchStateV1::Prepared {
            let (session_id, idempotency_key) = prepared.journal.effective_managed_create_identity(
                &prepared.files.relay_session_id,
                &prepared.files.create_idempotency_key,
            );
            let relay = ManagedCreateReconcileRequest::new(
                idempotency_key,
                session_id,
                context.workspace_id.as_str(),
            )
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::StopFailed)?;
            let left = left_by(
                &self.configuration.hmux_runtime,
                &self.configuration.discovery_root,
                relay,
            )
            .await;
            if left == LaunchLeft::Unknown {
                return Err(ClaudeStructuredRuntimeErrorV1::StopFailed);
            }
        }
        self.stop(
            &binding.interaction_session_id,
            &binding.runtime.runtime_generation,
        )
        .await
        .map(drop)
    }
}
