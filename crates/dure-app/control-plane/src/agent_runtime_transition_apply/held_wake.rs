//! Remember which wake Hmux refused so retries of the same step log once.
//! Hmux still owns the writer claim. Recheck it even for a read: the other
//! session may have ended during recovery's backoff.
use super::*;
use crate::backend_log::{self, event};
use hmux_client::recovery_journal::managed_create_ledger::conversation_writer_holder;
use hmux_client::{ManagedCreateReconcileRequest, ProviderConversationIdentitySeed};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct HeldWakes(Mutex<BTreeMap<OperationIdV1, (i64, ManagedCreateReconcileRequest)>>);

async fn writer(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
) -> Option<ManagedCreateReconcileRequest> {
    let root = state.hmux_identity.discovery_root.clone();
    let conversation = ProviderConversationIdentitySeed::new(
        step.intent.target_provider_id().as_str(),
        step.intent.provider_conversation_ref.as_option()?,
    )
    .ok()?;
    tokio::task::spawn_blocking(move || conversation_writer_holder(&root, &conversation, &[]))
        .await
        .ok()?
        .ok()?
}

pub(super) async fn note(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
    result: &Result<AgentRuntimeTransitionRecordV1, TargetStartFailure>,
) {
    if step.deferred_target.is_none()
        || step.intent.target_interaction_profile != AgentInteractionProfileV1::StructuredProtocol
    {
        return;
    }
    let operation = &step.intent.operation_id;
    let agent = &step.intent.source.agent_id;
    let held = matches!(result, Err(TargetStartFailure::Retryable(code)) if code == HELD);
    let holder = if held {
        writer(state, step).await
    } else {
        None
    };
    let Ok(mut recorded) = state.held_wakes.0.lock() else {
        return;
    };
    if let Some(holder) = holder {
        let observation = (step.journal_revision, holder);
        if recorded.get(operation) == Some(&observation) {
            return;
        }
        if recorded
            .get(operation)
            .is_none_or(|(revision, _)| *revision != step.journal_revision)
        {
            backend_log::record(event::chat_wake_held(
                event::AgentId::of(agent),
                event::ChangeId::of(operation),
                event::SessionId::of(observation.1.session_id()),
                event::Reason::of(HELD),
            ));
        }
        recorded.insert(operation.clone(), observation);
    } else if recorded.remove(operation).is_none() {
        return;
    }
    state.agent_runtime_changes.announce(agent);
}

pub(super) async fn session(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
) -> Option<String> {
    let (revision, seen) = state
        .held_wakes
        .0
        .lock()
        .ok()?
        .get(&step.intent.operation_id)?
        .clone();
    if revision != step.journal_revision || writer(state, step).await? != seen {
        return None;
    }
    Some(seen.session_id().to_owned())
}

pub(super) fn session_for_operation(
    state: &ServiceState,
    operation: &OperationIdV1,
) -> Option<String> {
    let recorded = state.held_wakes.0.lock().ok()?;
    Some(recorded.get(operation)?.1.session_id().to_owned())
}

pub(super) fn refusal(session: &str) -> crate::BackendDispatchError {
    crate::BackendDispatchError::terminal(HELD)
        .with_message(&format!("Session {session} holds this conversation. When its work is done, stop that session and keep the conversation so this Agent can wake."))
        .with_details(serde_json::json!({ "conversationHolderSessionId": session }))
}
