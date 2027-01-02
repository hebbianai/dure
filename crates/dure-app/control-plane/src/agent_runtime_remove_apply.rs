use dure_app::{
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseIntentV1, AgentRuntimeCloseRecordV1,
    AgentRuntimeCloseStore as _, AgentRuntimeRemovalPlanV1, AgentRuntimeRemovalRequesterV1,
    AgentRuntimeTransitionStore as _, AgentSpawnParentClientV1, SessionCheckoutIdentityV1,
    SessionCheckoutOwnerV1, WorkflowSessionGenerationV1,
};
use dure_session_runtime::CheckoutSessionRuntime;
use serde_json::{Value, json};

use crate::agent_runtime_stop_boundary::source_retained;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, ServiceState, agent_runtime_close_apply, now_ms};
use agent_runtime_close_apply::{
    AgentRuntimeStopBodyV1, CloseDriveOutcome, resolve_stop_requester, store_error,
    validate_stop_caller,
};

/// The Agent is there, but a removal already owns it.
pub(super) const NOT_REMOVABLE: &str = "agent_runtime_not_removable";
pub(super) const UNKNOWN_AGENT: &str = "agent_runtime_stop_not_found";

pub(super) async fn apply(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeStopBodyV1,
) -> Result<Value, BackendDispatchError> {
    apply_by(state, attempt_id, body, None, None).await
}

pub(super) async fn apply_by(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeStopBodyV1,
    caller: Option<CallerAgentClaimV1>,
    caller_client: Option<AgentSpawnParentClientV1>,
) -> Result<Value, BackendDispatchError> {
    apply_with(state, attempt_id, body, None, caller, caller_client).await
}

/// [`apply`], where `requested_by` names the paired phone that asked. The
/// record keeps its name. A phone's list can be old, so what it names is
/// checked again here, unless this press asked before: a retry gets the answer
/// of the removal it already started.
pub(super) async fn apply_from(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeStopBodyV1,
    requested_by: Option<&AgentRuntimeRemovalRequesterV1>,
) -> Result<Value, BackendDispatchError> {
    apply_with(state, attempt_id, body, requested_by, None, None).await
}

async fn apply_with(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeStopBodyV1,
    requested_by: Option<&AgentRuntimeRemovalRequesterV1>,
    caller: Option<CallerAgentClaimV1>,
    caller_client: Option<AgentSpawnParentClientV1>,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != 1
        || validate_stop_caller(caller.as_ref(), caller_client.as_ref()).is_err()
    {
        return Err(BackendDispatchError::terminal(
            "agent_runtime_remove_request_invalid",
        ));
    }
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    if let Some(requested_by) = requested_by {
        admit_phone(state, &body.agent_id, requested_by).await?;
    }
    let stopped_by = resolve_stop_requester(state, caller.as_ref(), caller_client.as_ref()).await;
    let (intent, wake) = agent_runtime_close_apply::prepare_close(
        state,
        attempt_id,
        &body,
        dure_app::AgentRuntimeCloseOwnerV1::AgentRemoval,
    )
    .await?;
    let plan = match state
        .store
        .agent_runtime_removal(&intent.operation_id)
        .await
        .map_err(store_error)?
    {
        Some(removal) => removal.plan,
        None => prepare(state, &intent).await?,
    };
    let close = state
        .store
        .admit_agent_runtime_removal_from_by(
            &intent,
            &plan,
            requested_by,
            stopped_by.as_ref(),
            wake.as_deref(),
        )
        .await
        .map_err(store_error)?;
    state.held_wakes.forget(&body.agent_id);
    state.agent_runtime_recovery_wake.notify_one();
    // An Agent stopped before reads as removed once its removal is admitted,
    // and no close step announces it: those who read it learn it here.
    if matches!(close.state, dure_app::AgentRuntimeCloseStateV1::Stopped) {
        crate::agent_runtime_changes::announce(state, &body.agent_id).await;
    }
    match agent_runtime_close_apply::drive_locked(state, &close).await? {
        CloseDriveOutcome::Stopped => Ok(json!({ "schemaVersion": 1, "stopped": true })),
        CloseDriveOutcome::SourceRetained(reason) => Err(source_retained(reason)),
    }
}

async fn admit_phone(
    state: &ServiceState,
    agent_id: &dure_app::AgentIdV1,
    requested_by: &AgentRuntimeRemovalRequesterV1,
) -> Result<(), BackendDispatchError> {
    let store = &state.store;
    let asked = store.agent_removal_asked(agent_id, requested_by).await;
    if asked.map_err(store_error)? {
        return Ok(());
    }
    let removable = store.removable_agents(&[agent_id.as_str()]).await;
    if !removable.map_err(store_error)?.is_empty() {
        return Ok(());
    }
    let selection = store.agent_runtime_selection(agent_id).await;
    Err(BackendDispatchError::terminal(
        if selection.map_err(store_error)?.is_some() {
            NOT_REMOVABLE
        } else {
            UNKNOWN_AGENT
        },
    ))
}

async fn prepare(
    state: &ServiceState,
    intent: &AgentRuntimeCloseIntentV1,
) -> Result<AgentRuntimeRemovalPlanV1, BackendDispatchError> {
    let checkout =
        crate::agent_runtime_checkout::resolve(state, &intent.source, &intent.source_authority)
            .await?;
    let mut managed_roots = Vec::new();
    if let Some(checkout) = &checkout {
        let origin: SessionCheckoutIdentityV1 = match &checkout.binding.identity.owner {
            SessionCheckoutOwnerV1::Managed { .. } => checkout.binding.identity.clone(),
            SessionCheckoutOwnerV1::Agent { .. } => serde_json::from_value(
                checkout
                    .close_payload
                    .clone()
                    .ok_or_else(|| runtime_error("missing resource origin"))?,
            )
            .map_err(runtime_error)?,
            _ => return Err(runtime_error("Agent resource has no managed origin")),
        };
        managed_roots.push(origin);
    }
    if let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &intent.source_authority {
        let session = WorkflowSessionGenerationV1::from_checkpoint_authority(
            authority,
            &intent.source.provider_id,
        );
        if let Some((origin, _)) = CheckoutSessionRuntime::at_root(
            state.store.as_ref().clone(),
            state.hmux_identity.runtime_executable_path.clone(),
            state.hmux_identity.discovery_root.clone(),
        )
        .map_err(runtime_error)?
        .managed_checkout_origin(session)
        .await
        .map_err(runtime_error)?
        {
            if !managed_roots.contains(&origin) {
                managed_roots.push(origin);
            }
        }
    }
    Ok(AgentRuntimeRemovalPlanV1 {
        checkout: checkout.map(|record| record.binding),
        managed_roots,
    })
}

pub(super) async fn finish_locked(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
) -> Result<(), BackendDispatchError> {
    let Some(removal) = state
        .store
        .agent_runtime_removal(&close.intent.operation_id)
        .await
        .map_err(store_error)?
    else {
        // A dispatch stop owns its close without a separate removal
        // record. A resumable runtime stop must leave the links alone.
        let operation = &close.intent.operation_id;
        if state
            .store
            .agent_runtime_close_owner(operation)
            .await
            .map_err(store_error)?
            == dure_app::AgentRuntimeCloseOwnerV1::AgentRemoval
        {
            let _serial = state.agent_manager_lock.write().await;
            state
                .store
                .finish_dispatch_stop_links(operation, close.updated_at_ms)
                .await
                .map_err(store_error)?;
        }
        return Ok(());
    };
    state.rehost_watches.forget(&close.intent.source.agent_id);
    if removal.completed_at_ms.is_some() {
        return Ok(());
    }
    // It reads as removed from here: what it asks the person goes now,
    // before its folders do. The removal goes on whatever this comes to;
    // what is left open is withdrawn as hosting begins, and a give to a
    // card left open is refused.
    let _ = crate::phone_hub::personal_ops::withdraw_removed(state, &close.intent.source.agent_id)
        .await;
    CheckoutSessionRuntime::at_root(
        state.store.as_ref().clone(),
        state.hmux_identity.runtime_executable_path.clone(),
        state.hmux_identity.discovery_root.clone(),
    )
    .map_err(runtime_error)?
    .finish_agent_removal(close, &removal.plan)
    .await
    .map_err(runtime_error)?;
    state
        .credential_profiles
        .take_back_made_trust(&close.intent.source.agent_id)
        .await
        .map_err(runtime_error)?;
    let _serial = state.agent_manager_lock.write().await;
    state
        .store
        .finish_agent_runtime_removal(&close.intent.operation_id, now_ms().map_err(runtime_error)?)
        .await
        .map_err(store_error)
}

fn runtime_error(error: impl std::fmt::Display) -> BackendDispatchError {
    BackendDispatchError::from(format!("agent_runtime_remove_failed: {error}"))
        .with_disposition(crate::BackendFailureDispositionV1::RetrySame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackendFailureDispositionV1;
    use dure_app::DomainStoreErrorV1;

    #[test]
    fn removal_store_failures_preserve_close_retry_dispositions() {
        for error in [
            DomainStoreErrorV1::InvalidRecord {
                field: "removal",
                reason: "invalid frozen input".into(),
            },
            DomainStoreErrorV1::IdentityConflict {
                entity: "agent runtime removal",
                id: "agent".into(),
                reason: "resource owner changed".into(),
            },
            DomainStoreErrorV1::IdempotencyConflict {
                reason: "removal input changed".into(),
            },
            DomainStoreErrorV1::RevisionConflict {
                agent_id: "agent".into(),
                expected_revision: 1,
                actual_revision: Some(2),
            },
            DomainStoreErrorV1::Busy {
                operation: "remove",
            },
        ] {
            let expected = match &error {
                DomainStoreErrorV1::InvalidRecord { .. } => BackendFailureDispositionV1::Terminal,
                DomainStoreErrorV1::Busy { .. } => BackendFailureDispositionV1::RetrySame,
                _ => BackendFailureDispositionV1::StaleGeneration,
            };
            assert_eq!(store_error(error).disposition, expected);
        }
    }
}
