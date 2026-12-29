//! One Work message, from its durable delivery to the same conversation's
//! recorded input. A resumed queue can be invisible until the next input.
use super::*;
mod pace;
use dure_app::{AgentRuntimeSelectionV1, ProviderIdV1};
use dure_provider_profile::transcript::AntigravityWorkInputs;
pub(super) use pace::Inputs;
use pace::Pace;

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
async fn resume_inputs(
    state: &ServiceState,
    request: &WorkflowPromptDeliveryRequestV1,
) -> Option<Arc<AntigravityWorkInputs>> {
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
    inputs(state, &selection, conversation).await
}

#[derive(Clone, Copy)]
pub(super) enum Order {
    Normal,
    Immediate,
    Batch,
    BeforeReplay,
    Resumed { moved_at: i64, expired: bool },
}

/// A reference is positive evidence at once. Absence only counts after a
/// completed input from the new process. A new message takes precedence,
/// otherwise Dure asks the idle program to continue under the same guard.
pub(super) async fn recorded_on_resume(
    state: &ServiceState,
    request: &WorkflowPromptDeliveryRequestV1,
    message: &person::WorkMessage,
    reference: &str,
    order: Order,
    pace: &mut Pace,
) -> Result<bool, &'static str> {
    let Order::Resumed { moved_at, expired } = order else {
        return Ok(false);
    };
    let session = &request.session;
    let receipt = wake_reference(reference);
    let mut log = resume_inputs(state, request).await;
    let evidence = |inputs: &AntigravityWorkInputs| inputs.recorded(receipt, message.sent_at_ms);
    if log.as_deref().and_then(evidence) == Some(false)
        && !log
            .as_ref()
            .is_some_and(|inputs| inputs.has_input_since(moved_at))
        && !expired
    {
        if !pace.submitted() {
            let Some(conversation) = request.intent.provider_conversation_id() else {
                return Err(WORK_REBOUND_WAKE_REASON);
            };
            let mut next = request.clone();
            next.intent = WorkflowPromptDeliveryIntentV1::ExistingConversation {
                provider_conversation_id: conversation.to_owned(),
            };
            next.handoff = InboxWake::RESUME.into();
            next.delivery_idempotency_key = format!("work-next:{reference}");
            if let Err(failure) = state.workflow_prompt_deliverer.deliver(next).await
                && !failure.may_have_written
            {
                return Err(WORK_REBOUND_WAKE_REASON);
            }
            pace.wrote();
        }
        // The old timestamps appeared 300 ms after the new input in QA.
        // Give the provider time to append the entire group, even if a
        // partial line temporarily makes the tail unreadable.
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            log = resume_inputs(state, request).await;
            if log
                .as_ref()
                .is_some_and(|inputs| inputs.has_input_since(moved_at))
            {
                break;
            }
        }
    }
    match log.as_deref().and_then(evidence) {
        Some(true) => Ok(true),
        Some(false) if log.is_some_and(|inputs| inputs.has_input_since(moved_at)) => Ok(false),
        None if answered_on_resume(state, message).await => Ok(true),
        _ => Err(ambiguous(state, session, expired).await),
    }
}

/// If the replacement has fresh Work waiting, let the oldest such message
/// release its restored queue. Never promote another sender or skip a hold.
pub(super) async fn first_waiting(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Option<DeliveryReceipt> {
    let queued = state
        .store
        .queued_orchestration_wakes(
            RETRYABLE_WAKE_REASONS,
            i64::MAX,
            now_ms().ok()? - WAKE_RETRY_WINDOW_MS,
            WAKE_RETRY_LIMIT,
        )
        .await
        .ok()?;
    let first = queued
        .iter()
        .filter(|entry| &entry.session == session)
        .filter(|entry| {
            !entry
                .delivery
                .wake
                .as_ref()
                .and_then(|wake| wake.reason_code.as_ref())
                .is_some_and(|code| {
                    matches!(code.as_str(), WORK_REBOUND_WAKE_REASON | CHECK_AT_REST)
                })
        })
        .min_by_key(|entry| entry.delivery.event_cursor)?;
    let messages = state
        .store
        .orchestration_wake_messages(first.delivery.receipt_id.as_str())
        .await
        .ok()?;
    messages
        .iter()
        .any(|item| dure_app_sqlite::owner_work_message(&item.interaction))
        .then(|| first.delivery.clone())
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
