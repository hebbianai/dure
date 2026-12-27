//! One Work message, from its durable delivery to the same conversation's
//! recorded input. The provider's queue disappears with its process.
use super::*;
use dure_app::{AgentRuntimeSelectionV1, ProviderIdV1};
use dure_provider_profile::transcript::AntigravityWorkInputs;

pub(crate) fn queues(provider: &ProviderIdV1) -> bool {
    dure_provider_hooks::program_status::queued_message_key(provider.as_str()).is_some()
}

pub(super) async fn handoff(
    state: &ServiceState,
    receipt: &str,
) -> Result<(String, bool), BackendDispatchError> {
    person::include(
        state,
        InboxWake::for_message(wake_reference(receipt)),
        receipt,
        None,
    )
    .await
}

pub(crate) async fn inputs(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<AntigravityWorkInputs> {
    let roots = crate::agent_runtime_native_io::native_transcript_roots(state, selection)
        .await
        .ok()?;
    let conversation = conversation.to_owned();
    tokio::task::spawn_blocking(move || {
        AntigravityWorkInputs::read(&roots.antigravity_brain, &conversation)
    })
    .await
    .ok()?
}

/// Resolve the account through the one binding for this exact replacement.
/// Missing, ambiguous or stale authority never proves an input was lost.
pub(super) async fn recorded_on_resume(
    state: &ServiceState,
    request: &WorkflowPromptDeliveryRequestV1,
) -> Option<bool> {
    let session = &request.session;
    let owners = crate::agent_runtime_session_lookup::session_owners(
        state,
        &session.session_id,
        Some(&session.workspace_id),
        2,
    )
    .await?;
    let [owner] = owners.as_slice() else {
        return None;
    };
    let selection = state
        .store
        .agent_runtime_selection(&owner.binding.agent_id)
        .await
        .ok()??;
    let conversation = request.intent.provider_conversation_id()?;
    if WorkflowSessionGenerationV1::from_checkpoint_authority(owner, &selection.provider_id)
        != *session
        || owner.binding.provider_conversation_id.as_deref() != Some(conversation)
    {
        return None;
    }
    inputs(state, &selection, conversation)
        .await?
        .recorded(&request.handoff)
}

pub(crate) async fn recorded(
    state: &ServiceState,
    inputs: &AntigravityWorkInputs,
    receipt: &str,
) -> bool {
    let Ok((handoff, true)) = handoff(state, receipt).await else {
        return false;
    };
    inputs.recorded(&handoff) == Some(true)
}
