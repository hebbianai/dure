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
    queued_input: bool,
) -> Result<(String, Option<person::WorkMessage>), BackendDispatchError> {
    person::include(
        state,
        InboxWake::for_message(wake_reference(receipt)),
        receipt,
        None,
        queued_input,
    )
    .await
}

pub(crate) async fn inputs(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<Arc<AntigravityWorkInputs>> {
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

/// An agent can post an update before seeing a later message. Its reply
/// position breaks ties only for ambiguous, possibly written input.
pub(crate) async fn answered(
    opened: &crate::team::Opened,
    conversation: &dure_team::id::ResourceId,
    seq: u64,
) -> bool {
    opened
        .reply_status(conversation.clone())
        .await
        .ok()
        .flatten()
        .is_some_and(|reply| reply.answered >= seq)
}

pub(super) async fn answered_on_resume(
    state: &ServiceState,
    message: &person::WorkMessage,
) -> bool {
    let Ok((opened, _)) = crate::phone_hub::personal_ops::opened(state, None).await else {
        return false;
    };
    answered(&opened, &message.conversation, message.seq).await
}

/// Resolve the account through the one binding for this exact replacement.
/// Missing, ambiguous or stale authority never proves an input was lost.
pub(super) async fn recorded_on_resume(
    state: &ServiceState,
    request: &WorkflowPromptDeliveryRequestV1,
    reference: &str,
    sent_at_ms: i64,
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
        .recorded(wake_reference(reference), sent_at_ms)
}

pub(crate) use dure_app_sqlite::WORK_CHECK_AT_REST as CHECK_AT_REST;
pub(super) const CHECK_WINDOW_MS: i64 = 120_000;

/// Start the two-minute clock only at a confirmed rest. Its durable wake
/// timestamp survives a control-plane restart.
pub(super) async fn ambiguous(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    after_window: bool,
) -> &'static str {
    if after_window {
        return agent_orchestration::contract::UNCONFIRMED_WAKE_REASON;
    }
    if observe_session(state, session)
        .await
        .and_then(|host| host.agent_runtime_state)
        .is_some_and(|runtime| runtime.ready_for_wake(&session.terminal_epoch))
    {
        CHECK_AT_REST
    } else {
        WORK_REBOUND_WAKE_REASON
    }
}
