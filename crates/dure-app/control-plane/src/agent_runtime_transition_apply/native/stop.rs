use dure_app::AgentCheckpointBindingAuthorityV1;
use hmux_client::{
    LocalSessionCatalog, ManagedStopConversationFence, ManagedStopOutcome,
    ManagedStopProviderNotGone, ManagedStopQuiescenceFence, ManagedStopRequest,
};

use super::{ExactStopFailure, ServiceState, stop_managed_request};

/// Replacement pins its conversation; explicit close pins only the generation.
pub(super) async fn stop_exact(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    conversation: Option<ManagedStopConversationFence>,
    workspace: &std::path::Path,
    stop_id: String,
    quiescence: Option<ManagedStopQuiescenceFence>,
) -> Result<ManagedStopOutcome, ExactStopFailure> {
    let request = exact_request(authority, conversation, stop_id, quiescence)?;
    stop_managed_request(state, workspace, request).await
}

/// Stops a source whose Host does not answer, which therefore shows neither
/// its idle state nor its conversation. That is safe only once its provider
/// and the provider's whole session are provably gone: the stop broker then
/// retires the generation, ending a Host that never noticed its provider
/// exit. Anything less leaves the source as it is, unreachable.
pub(super) async fn stop_unreachable(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    conversation: ManagedStopConversationFence,
    workspace: &std::path::Path,
    stop_id: String,
) -> Result<(), ExactStopFailure> {
    let request = exact_request(authority, Some(conversation), stop_id, None)?;
    let catalog = LocalSessionCatalog::new(&state.hmux_identity.discovery_root);
    let probe = request.clone();
    tokio::task::spawn_blocking(move || catalog.require_managed_stop_provider_gone(&probe))
        .await
        .unwrap_or_else(|error| {
            Err(ManagedStopProviderNotGone::Unproven(format!(
                "the process census did not finish: {error}"
            )))
        })
        .map_err(|reason| ExactStopFailure::Unreachable(reason.to_string()))?;
    stop_managed_request(state, workspace, request)
        .await
        .map(|_| ())
}

fn exact_request(
    authority: &AgentCheckpointBindingAuthorityV1,
    conversation: Option<ManagedStopConversationFence>,
    stop_id: String,
    quiescence: Option<ManagedStopQuiescenceFence>,
) -> Result<ManagedStopRequest, ExactStopFailure> {
    let channel_epoch = authority
        .channel_epoch
        .parse::<u64>()
        .map_err(|_| ExactStopFailure::RequestInvalid)?;
    let mut request = ManagedStopRequest::new(
        stop_id,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &authority.runner_principal,
            &authority.runner_instance,
            channel_epoch,
            &authority.host_instance_id,
            &authority.terminal_epoch,
        )
    })
    .map_err(|_| ExactStopFailure::RequestInvalid)?;
    if let Some(conversation) = conversation {
        request = request
            .with_expected_conversation(conversation)
            .map_err(|_| ExactStopFailure::RequestInvalid)?;
    }
    if let Some(quiescence) = quiescence {
        request = request
            .with_expected_quiescence(quiescence)
            .map_err(|_| ExactStopFailure::RequestInvalid)?;
    }
    Ok(request)
}
