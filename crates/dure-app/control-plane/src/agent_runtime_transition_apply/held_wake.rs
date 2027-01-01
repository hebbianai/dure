//! Remember a blocked wake so retries of the same step log once.
//! Hmux still owns the writer claim. Recheck it even for a read: the other
//! session may have ended during recovery's backoff.
use super::*;
use crate::backend_log::{self, event};
use crate::host_pass::ConversationAgent;
use dure_app::{AgentSpawnJournalStore, AgentTimelineStore};
use hmux_client::recovery_journal::managed_create_ledger::conversation_writer_holder;
use hmux_client::{ManagedCreateReconcileRequest, ProviderConversationIdentitySeed};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct HeldWakes(Mutex<BTreeMap<AgentIdV1, Blocked>>);

impl HeldWakes {
    pub(crate) fn forget(&self, agent: &AgentIdV1) -> bool {
        self.0
            .lock()
            .is_ok_and(|mut recorded| recorded.remove(agent).is_some())
    }
}

struct Blocked {
    operation: OperationIdV1,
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

/// Check pre-upgrade launches once per requested wake. Once an attempt has
/// been observed, any new resume ends the wake in its launch transaction.
pub(super) async fn already_continued(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
) -> Result<bool, String> {
    let agent = &step.intent.source.agent_id;
    if step.intent.target_interaction_profile != AgentInteractionProfileV1::StructuredProtocol
        || !matches!(
            step.deferred_target,
            Some(dure_app::AgentRuntimeDeferredTargetV1::Requested { .. })
        )
        || state
            .held_wakes
            .0
            .lock()
            .is_ok_and(|seen| seen.get(agent).is_some_and(|entry| entry.matches(step)))
    {
        return Ok(false);
    }
    if state
        .store
        .reconcile_chat_wake(step)
        .await
        .map_err(store_error)?
    {
        state.held_wakes.forget(agent);
        crate::agent_runtime_changes::announce(state, agent).await;
        return Ok(true);
    }
    Ok(false)
}

impl Blocked {
    fn matches(&self, step: &AgentRuntimeTransitionRecordV1) -> bool {
        self.operation == step.intent.operation_id && self.revision == step.journal_revision
    }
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
    let fresh = || Blocked {
        operation: operation.clone(),
        revision: step.journal_revision,
        holder: None,
        logged: BTreeSet::new(),
    };
    let seen = recorded.entry(agent.clone()).or_insert_with(fresh);
    if !seen.matches(step) {
        *seen = fresh();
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
    if state.held_wakes.forget(&step.intent.source.agent_id) {
        state
            .agent_runtime_changes
            .announce(&step.intent.source.agent_id);
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Holder {
    conversation_holder_session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    conversation_holder: Option<ConversationAgent>,
}

async fn owner(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
    claim: &ManagedCreateReconcileRequest,
) -> Option<AgentIdV1> {
    let session = claim.session_id();
    let workspace = claim.workspace_id();
    let owners =
        crate::agent_runtime_session_lookup::session_owners(state, session, Some(workspace), 2)
            .await?;
    match owners.as_slice() {
        [owner] => return Some(owner.binding.agent_id.clone()),
        [] => {}
        _ => return None,
    }
    // Chat relays have no terminal binding. Require the exact relay named
    // by the current interaction, even if several Agents share the thread.
    let provider = step.intent.target_provider_id();
    let conversation = step.intent.provider_conversation_ref.as_option()?;
    let mut found = None;
    for id in state
        .store
        .agents_recorded_on_conversation(provider, conversation)
        .await
        .ok()?
    {
        if id == step.intent.source.agent_id {
            continue;
        }
        if let Some(binding) = state.store.agent_interaction_for_agent(&id).await.ok()?
            && binding.provider_conversation_ref.as_deref() == Some(conversation)
            && state
                .structured_runtimes
                .recorded_relay(&binding)
                .as_deref()
                == Some(session)
            && state.store.agent(&id).await.ok()??.workspace_id.as_str() == workspace
        {
            if found.is_some() {
                return None;
            }
            found = Some(id);
        }
    }
    found
}

pub(super) async fn holder(
    state: &ServiceState,
    step: &AgentRuntimeTransitionRecordV1,
) -> Option<Holder> {
    let seen = {
        let recorded = state.held_wakes.0.lock().ok()?;
        let blocked = recorded.get(&step.intent.source.agent_id)?;
        if !blocked.matches(step) {
            return None;
        }
        blocked.holder.clone()?
    };
    if writer(state, step).await? != seen {
        return None;
    }
    let agent = match owner(state, step, &seen).await {
        Some(id) if id != step.intent.source.agent_id => ConversationAgent::named(state, id).await,
        _ => None,
    };
    Some(Holder {
        conversation_holder_session_id: seen.session_id().to_owned(),
        conversation_holder: agent,
    })
}

pub(super) fn refusal(holder: &Holder) -> crate::BackendDispatchError {
    crate::BackendDispatchError::terminal(HELD)
        .with_message(
            "Another session is using this conversation. This agent continues once it stops.",
        )
        .with_details(serde_json::json!(holder))
}

/// Only an explicit continuation has a spawn receipt as the successor
/// of the transition this close stopped. It survives both sessions.
pub(super) async fn continued_in(
    state: &ServiceState,
    close: &dure_app::AgentRuntimeCloseRecordV1,
) -> Option<ConversationAgent> {
    let stopped = close.intent.stopped_transition.as_ref()?;
    let step = state
        .store
        .agent_runtime_transition(&stopped.operation_id)
        .await
        .ok()??;
    if !step.conversation_continued() {
        return None;
    }
    let operation = step.superseded_by_operation_id?;
    let receipt = state.store.agent_spawn_receipt(&operation).await.ok()??;
    let next = receipt.plan.agent_id;
    if crate::agent_runtime_projection::read_unwaited(state, &next)
        .await
        .ok()?
        .0
        .is_removed()
    {
        return None;
    }
    ConversationAgent::named(state, next).await
}
