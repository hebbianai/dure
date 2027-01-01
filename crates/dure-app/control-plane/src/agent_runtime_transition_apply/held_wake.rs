//! Remember a blocked wake so retries of the same step log once.
//! Hmux still owns the writer claim. Recheck it even for a read: the other
//! session may have ended during recovery's backoff.
use super::*;
use crate::backend_log::{self, event};
use hmux_client::recovery_journal::managed_create_ledger::conversation_writer_holder;
use hmux_client::{ManagedCreateReconcileRequest, ProviderConversationIdentitySeed};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct HeldWakes(Mutex<BTreeMap<OperationIdV1, Blocked>>);

#[derive(Default)]
struct Blocked {
    revision: i64,
    holder: Option<ManagedCreateReconcileRequest>,
    logged: BTreeSet<(&'static str, Option<String>)>,
}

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

// Never write an arbitrary provider diagnostic, login or command to the log.
fn cause(code: &str) -> &'static str {
    use crate::managed_structured_runtime::{
        CREATE_REJECTED, DISCOVERY_UNAVAILABLE, RECOVERY_REQUIRED, WAITING_FOR_RECEIPT,
    };
    [
        HELD,
        CREATE_REJECTED,
        DISCOVERY_UNAVAILABLE,
        WAITING_FOR_RECEIPT,
        RECOVERY_REQUIRED,
        "managed_provider_recovery_pending",
        "managed_provider_attach_pending",
        "managed_provider_unavailable",
        "managed_provider_source_busy",
        "managed_provider_stop_failed",
        "managed_provider_launch_failed",
        "agent_runtime_structured_profile_unavailable",
        "agent_runtime_transition_conflict",
        "agent_runtime_transition_request_invalid",
        "agent_runtime_transition_store_failed",
    ]
    .into_iter()
    .find(|known| *known == code)
    .unwrap_or("target_start_failed")
}

pub(super) async fn watch<T>(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
    start: impl Future<Output = Result<Option<T>, TargetStartFailure>>,
) -> Result<Option<T>, TargetStartFailure> {
    if !matches!(
        step.deferred_target,
        Some(dure_app::AgentRuntimeDeferredTargetV1::Requested { .. })
    ) || step.intent.target_interaction_profile != AgentInteractionProfileV1::StructuredProtocol
    {
        return start.await;
    }
    // A worker that never returns also excludes the Agent from future scans.
    // Report it without cancelling a launch or releasing the Agent's lock.
    tokio::pin!(start);
    let result = tokio::select! {
        result = &mut start => result,
        () = tokio::time::sleep(std::time::Duration::from_secs(60)) => {
            note(state,step,"target_start_still_waiting",None);
            start.await
        }
    };
    match &result {
        Ok(Some(_)) => clear(state, step),
        Ok(None) => note(state, step, "target_effects_deferred", None),
        Err(TargetStartFailure::RepairRequired { failure, .. }) => {
            let reason = if failure.kind.is_login_failure() {
                "target_login_failed"
            } else {
                cause(&failure.provider_code)
            };
            note(state, step, reason, None);
        }
        Err(TargetStartFailure::Retryable(code)) => {
            let holder = if code == HELD {
                writer(state, step).await
            } else {
                None
            };
            note(state, step, cause(code), holder);
        }
    }
    result
}

fn note(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
    reason: &'static str,
    holder: Option<ManagedCreateReconcileRequest>,
) {
    let operation = &step.intent.operation_id;
    let agent = &step.intent.source.agent_id;
    let Ok(mut recorded) = state.held_wakes.0.lock() else {
        return;
    };
    let seen = recorded.entry(operation.clone()).or_default();
    if seen.revision != step.journal_revision {
        *seen = Blocked {
            revision: step.journal_revision,
            ..Default::default()
        };
    }
    // A pending launch can later name a writer. Keep each distinct
    // diagnosis once even when two failures alternate on the same step.
    let session = holder.as_ref().map(|claim| claim.session_id());
    if seen.logged.insert((reason, session.map(str::to_owned))) {
        backend_log::record(event::chat_wake_blocked(
            event::AgentId::of(agent),
            event::ChangeId::of(operation),
            session.and_then(event::SessionId::of),
            event::Reason::of(reason),
        ));
    }
    if seen.holder == holder {
        return;
    }
    seen.holder = holder;
    state.agent_runtime_changes.announce(agent);
}

pub(super) fn clear(state: &ServiceState, step: &AgentRuntimeTransitionRecordV1) {
    if let Ok(mut recorded) = state.held_wakes.0.lock()
        && recorded.remove(&step.intent.operation_id).is_some()
    {
        state
            .agent_runtime_changes
            .announce(&step.intent.source.agent_id);
    }
}

pub(super) async fn session(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
) -> Option<String> {
    let seen = {
        let recorded = state.held_wakes.0.lock().ok()?;
        let blocked = recorded.get(&step.intent.operation_id)?;
        if blocked.revision != step.journal_revision {
            return None;
        }
        blocked.holder.clone()?
    };
    if writer(state, step).await? != seen {
        return None;
    }
    Some(seen.session_id().to_owned())
}

pub(super) fn session_for_operation(
    state: &ServiceState,
    operation: &OperationIdV1,
) -> Option<String> {
    let recorded = state.held_wakes.0.lock().ok()?;
    Some(
        recorded
            .get(operation)?
            .holder
            .as_ref()?
            .session_id()
            .to_owned(),
    )
}

pub(super) fn refusal(session: &str) -> crate::BackendDispatchError {
    crate::BackendDispatchError::terminal(HELD)
        .with_message(&format!("Session {session} holds this conversation. When its work is done, stop that session and keep the conversation so this Agent can wake."))
        .with_details(serde_json::json!({ "conversationHolderSessionId": session }))
}
