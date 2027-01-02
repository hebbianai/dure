use dure_app::{
    AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentInteractionProfileV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1,
    AgentRuntimeCloseIntentV1, AgentRuntimeCloseOwnerV1, AgentRuntimeCloseRecordV1,
    AgentRuntimeCloseStateV1, AgentRuntimeCloseStore, AgentRuntimeTransitionRecordV1,
    AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore, AgentSpawnParentClientV1,
    AgentTimelineStore, DomainStore, DomainStoreErrorV1, OperationIdV1,
    validate_client_outbox_client_id,
};
use dure_app_sqlite::StopRequester;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    BackendDispatchError, BackendFailureDispositionV1, ServiceState, now_ms,
    structured_provider_runtime_error,
};
use crate::agent_runtime_stop_boundary::{SourceStopFailure, log_kept, source_retained};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::managed_rehost_recovery::settle_restart_before_stop;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AgentRuntimeStopBodyV1 {
    pub schema_version: u16,
    pub agent_id: dure_app::AgentIdV1,
}

/// Validates the optional stop caller fields (`caller` or `callerClient`, never
/// both). Shared by `agent_runtime.stop`, `agent_runtime.remove` and
/// `dispatch.stop.apply`.
pub(super) fn validate_stop_caller(
    caller: Option<&CallerAgentClaimV1>,
    caller_client: Option<&AgentSpawnParentClientV1>,
) -> Result<(), ()> {
    if caller.is_some() && caller_client.is_some() {
        return Err(());
    }
    if let Some(claim) = caller
        && !claim.is_valid()
    {
        return Err(());
    }
    if let Some(client) = caller_client
        && validate_client_outbox_client_id("callerClient.clientId", &client.client_id).is_err()
    {
        return Err(());
    }
    Ok(())
}

/// Resolves a validated stop caller claim to the local or remote requester
/// stored beside `resting_turn_json` (#4626).
pub(super) async fn resolve_stop_requester(
    state: &ServiceState,
    caller: Option<&CallerAgentClaimV1>,
    caller_client: Option<&AgentSpawnParentClientV1>,
) -> Option<StopRequester> {
    if let Some(claim) = caller {
        if let Some(agent_id) = claim.agent(state).await {
            return Some(StopRequester::Agent { agent_id });
        }
        return claim
            .session
            .as_ref()
            .map(|session| StopRequester::Session {
                session_id: session.session_id.clone(),
                workspace_id: session.workspace_id.clone(),
            });
    }
    caller_client.map(|client| StopRequester::Client {
        client_id: client.client_id.clone(),
        agent_id: client.agent_id.clone(),
    })
}

pub(super) enum CloseDriveOutcome {
    Stopped,
    /// The process stays; when the stop said why, its code.
    SourceRetained(Option<String>),
}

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
    if body.schema_version != AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1
        || validate_stop_caller(caller.as_ref(), caller_client.as_ref()).is_err()
    {
        return Err(terminal("agent_runtime_stop_request_invalid"));
    }
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    let stopped_by = resolve_stop_requester(state, caller.as_ref(), caller_client.as_ref()).await;
    let close = load_or_admit(state, attempt_id, &body, stopped_by.as_ref()).await?;
    state.agent_runtime_recovery_wake.notify_one();
    match drive_locked(state, &close).await? {
        CloseDriveOutcome::Stopped => Ok(stopped_receipt()),
        CloseDriveOutcome::SourceRetained(reason) => Err(source_retained(reason)),
    }
}

pub(super) async fn drive_locked(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
) -> Result<CloseDriveOutcome, BackendDispatchError> {
    match close.state {
        AgentRuntimeCloseStateV1::SourceRetained => {
            unblock_retained_structured_source(state, close)?;
            // A replay answers as the first answer did; a close kept before
            // store version 104 kept no reason.
            return Ok(CloseDriveOutcome::SourceRetained(
                close.retained_reason.clone(),
            ));
        }
        AgentRuntimeCloseStateV1::Stopped => {
            return finish_stopped(state, close).await;
        }
        AgentRuntimeCloseStateV1::Admitted => {}
    }

    if close.intent.stopped_transition.is_some() {
        stop_failed_target(state, close).await?;
        let stopped =
            advance_close(state, close, AgentRuntimeCloseAdvanceV1::Stopped, None).await?;
        return finish_stopped(state, &stopped).await;
    }

    if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &close.intent.source_authority
    {
        // Admission is the durable authority; this is only its hot-path
        // projection while the exact provider process is being stopped.
        state
            .agent_conversation_runtimes
            .block_commands_for_close(binding, &close.intent.operation_id)
            .map_err(|_| retry("agent_runtime_stop_runtime_unavailable"))?;
    }

    let resting_turn = match &close.intent.source_authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let runtime = state
                .structured_runtimes
                .resolve(&close.intent.source.provider_id)
                .ok_or_else(|| retry("agent_runtime_stop_runtime_unavailable"))?;
            let resting = crate::child_result_delivery::resting_chat(state, binding).await;
            match runtime.stop_current(binding).await {
                Ok(stopped) => match resting {
                    Some(turn) => turn.confirm(state, binding, &stopped).await,
                    None => None,
                },
                Err(error) if error.retains_source() => {
                    return retain_source(state, close, Some(error.code)).await;
                }
                Err(error) => return Err(structured_provider_runtime_error(error)),
            }
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            match super::agent_runtime_transition_apply::native::stop_current(
                state,
                &close.intent.source,
                authority,
                &close.intent.operation_id,
            )
            .await
            {
                Ok(turn) => turn,
                Err(SourceStopFailure::SourceRetained(reason)) => {
                    let intent = &close.intent;
                    log_kept(&intent.source.agent_id, &intent.operation_id, &reason);
                    return retain_source(state, close, Some(reason)).await;
                }
                Err(SourceStopFailure::SourceRetainedFor { reason, .. }) => {
                    return retain_source(state, close, Some(reason)).await;
                }
                Err(SourceStopFailure::Failed(error)) => {
                    return Err(BackendDispatchError::from(error)
                        .with_disposition(BackendFailureDispositionV1::RetrySame));
                }
            }
        }
    };
    let stopped = advance_close(
        state,
        close,
        AgentRuntimeCloseAdvanceV1::Stopped,
        resting_turn.as_ref(),
    )
    .await?;
    finish_stopped(state, &stopped).await
}

async fn finish_stopped(
    state: &ServiceState,
    stopped: &AgentRuntimeCloseRecordV1,
) -> Result<CloseDriveOutcome, BackendDispatchError> {
    super::agent_runtime_remove_apply::finish_locked(state, stopped).await?;
    let agent_id = &stopped.intent.source.agent_id;
    Box::pin(crate::folder_questions::moves::look_again(state, agent_id)).await;
    Ok(CloseDriveOutcome::Stopped)
}

async fn stop_failed_target(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
) -> Result<(), BackendDispatchError> {
    let Some(stopped) = close.intent.stopped_transition.as_ref() else {
        return Ok(());
    };
    let transition = state
        .store
        .agent_runtime_transition(&stopped.operation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| retry("agent_runtime_stop_runtime_unavailable"))?;
    if (transition.state != AgentRuntimeTransitionStateV1::RepairRequired
        && !transition.is_dormant())
        || transition.journal_revision != stopped.journal_revision
        || transition.intent.source.agent_id != close.intent.source.agent_id
    {
        return Err(conflict("agent_runtime_stop_conflict"));
    }
    // A wake publishes its binding before it starts the provider. Reconcile
    // that exact launch, including a lost reply, without ever starting it.
    if transition.is_requested_chat_wake()
        && transition.target_failure.as_ref().is_some_and(|failure| {
            failure.provider_code == AgentRuntimeTransitionRecordV1::REMOVED_TARGET
        })
    {
        let binding = state
            .store
            .agent_interaction_for_agent(&close.intent.source.agent_id)
            .await
            .map_err(store_error)?
            .ok_or_else(|| retry("agent_runtime_stop_runtime_unavailable"))?;
        if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } =
            &close.intent.source_authority
            && !binding.same_runtime_authority(source)
        {
            let runtime = state
                .structured_runtimes
                .resolve(&binding.provider_id)
                .ok_or_else(|| retry("agent_runtime_stop_runtime_unavailable"))?;
            return runtime
                .stop_unrecorded(&binding)
                .await
                .map_err(structured_provider_runtime_error);
        }
    }
    match transition
        .replacement_authority
        .as_ref()
        .map(|authority| &authority.0)
    {
        None => Ok(()),
        Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }) => {
            let runtime = state
                .structured_runtimes
                .resolve(&binding.provider_id)
                .ok_or_else(|| retry("agent_runtime_stop_runtime_unavailable"))?;
            runtime
                .stop_current(binding)
                .await
                .map(|_| ())
                .map_err(structured_provider_runtime_error)
        }
        Some(AgentRuntimeBindingAuthorityV1::NativeCli { authority }) => {
            super::agent_runtime_transition_apply::native::stop_replacement_target(
                state,
                authority,
                "close",
                &close.intent.operation_id,
            )
            .await
            .map_err(|error| {
                match error {
                super::agent_runtime_transition_apply::native::ReplacementStopFailure::Refused => {
                    conflict("agent_runtime_stop_conflict")
                }
                super::agent_runtime_transition_apply::native::ReplacementStopFailure::Retryable(
                    error,
                ) => BackendDispatchError::from(error)
                    .with_disposition(BackendFailureDispositionV1::RetrySame),
            }
            })
        }
    }
}

async fn retain_source(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
    reason: Option<String>,
) -> Result<CloseDriveOutcome, BackendDispatchError> {
    advance_close(
        state,
        close,
        AgentRuntimeCloseAdvanceV1::source_retained(reason.as_deref()),
        None,
    )
    .await?;
    Ok(CloseDriveOutcome::SourceRetained(reason))
}

async fn advance_close(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
    advance: AgentRuntimeCloseAdvanceV1,
    resting_turn: Option<&dure_app_sqlite::RestingTurn>,
) -> Result<AgentRuntimeCloseRecordV1, BackendDispatchError> {
    let stopped = matches!(advance, AgentRuntimeCloseAdvanceV1::Stopped);
    let source_retained = matches!(advance, AgentRuntimeCloseAdvanceV1::SourceRetained { .. });
    let advanced = state
        .store
        .advance_close_with_resting_turn(
            &AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: close.intent.operation_id.clone(),
                expected_journal_revision: close.journal_revision,
                advance,
                advanced_at_ms: clock_at_least(close.updated_at_ms)?,
            },
            resting_turn,
        )
        .await
        .map_err(store_error)?;
    if source_retained {
        unblock_retained_structured_source(state, close)?;
    }
    // Nothing of a stopped conversation waits on its login or a person
    // (#2662).
    if stopped
        && let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
            &close.intent.source_authority
    {
        state
            .agent_conversation_runtimes
            .forget_reattach_failure(&binding.interaction_session_id);
    }
    // A terminal Agent's Host stops with it. Of a first message that Host
    // held, the Work list says from now on that nobody knows more: open
    // lists and pages read again.
    if stopped {
        state.phone_hub.personal_progress.invalidate();
    }
    crate::agent_runtime_changes::announce(state, &close.intent.source.agent_id).await;
    Ok(advanced)
}

fn unblock_retained_structured_source(
    state: &ServiceState,
    close: &AgentRuntimeCloseRecordV1,
) -> Result<(), BackendDispatchError> {
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &close.intent.source_authority
    else {
        return Ok(());
    };
    state
        .agent_conversation_runtimes
        .unblock_commands_after_retained_close(
            &binding.interaction_session_id,
            &close.intent.operation_id,
        )
        .map_err(|_| retry("agent_runtime_stop_runtime_unavailable"))
}

async fn load_or_admit(
    state: &ServiceState,
    attempt_id: &str,
    body: &AgentRuntimeStopBodyV1,
    stopped_by: Option<&StopRequester>,
) -> Result<AgentRuntimeCloseRecordV1, BackendDispatchError> {
    let intent = prepare_close_intent(state, attempt_id, body).await?;
    state
        .store
        .admit_agent_runtime_close_by(&intent, stopped_by)
        .await
        .map_err(store_error)
}

pub(super) async fn prepare_close_intent(
    state: &ServiceState,
    attempt_id: &str,
    body: &AgentRuntimeStopBodyV1,
) -> Result<AgentRuntimeCloseIntentV1, BackendDispatchError> {
    Ok(prepare_close(
        state,
        attempt_id,
        body,
        AgentRuntimeCloseOwnerV1::RuntimeStop,
    )
    .await?
    .0)
}

pub(super) async fn prepare_close(
    state: &ServiceState,
    attempt_id: &str,
    body: &AgentRuntimeStopBodyV1,
    owner: AgentRuntimeCloseOwnerV1,
) -> Result<
    (
        AgentRuntimeCloseIntentV1,
        Option<Box<AgentRuntimeTransitionRecordV1>>,
    ),
    BackendDispatchError,
> {
    let (operation_id, idempotency_key) = close_identity(attempt_id)?;
    if let Some(existing) = state
        .store
        .agent_runtime_close(&operation_id)
        .await
        .map_err(store_error)?
    {
        validate_replay(&existing, body)?;
        if existing.intent.idempotency_key != idempotency_key {
            return Err(conflict("agent_runtime_stop_conflict"));
        }
        return Ok((existing.intent, None));
    }

    // May move the Agent to a restarted session, so all below is read after.
    settle_restart_before_stop(state, &body.agent_id).await?;
    if let Some(existing) = state
        .store
        .effective_agent_runtime_close(&body.agent_id)
        .await
        .map_err(store_error)?
    {
        validate_replay(&existing, body)?;
        // The admitted record, not the transport request that created it, is
        // the durable close authority. A later exact stop request may resume
        // that frozen intent after a lost response or retryable provider
        // failure; the per-Agent operation lock still serializes every drive.
        return Ok((existing.intent, None));
    }

    let active_transition = state
        .store
        .active_agent_runtime_transition(&body.agent_id)
        .await
        .map_err(store_error)?;
    let mut wake = None;
    let at = clock_at_least(
        active_transition
            .as_ref()
            .map_or(0, |step| step.updated_at_ms),
    )?;
    let (source, source_authority, stopped_transition) = if let Some(transition) = active_transition
    {
        let removing_wake = owner == AgentRuntimeCloseOwnerV1::AgentRemoval
            && transition.is_requested_chat_wake()
            && matches!(
                transition.state,
                AgentRuntimeTransitionStateV1::SourceStopped
                    | AgentRuntimeTransitionStateV1::TargetStarted
            );
        if !removing_wake
            && transition.state != AgentRuntimeTransitionStateV1::RepairRequired
            && !transition.is_dormant()
        {
            return Err(conflict("agent_runtime_stop_conflict"));
        }
        let (source, authority) = transition.runtime_for_removal(at).map_err(store_error)?;
        let stopped = transition.stopped_transition_for_close();
        if removing_wake {
            wake = Some(Box::new(transition));
        }
        (source, authority, stopped)
    } else {
        let source = state
            .store
            .agent_runtime_selection(&body.agent_id)
            .await
            .map_err(store_error)?
            .ok_or_else(|| terminal("agent_runtime_stop_not_found"))?;
        let source_authority = match source.interaction_profile {
            AgentInteractionProfileV1::StructuredProtocol => {
                let binding = state
                    .store
                    .agent_interaction_for_agent(&body.agent_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| terminal("agent_runtime_stop_not_found"))?;
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }
            }
            AgentInteractionProfileV1::NativeCli => {
                let authority = state
                    .store
                    .agent_checkpoint_binding_authority(&body.agent_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| terminal("agent_runtime_stop_not_found"))?;
                AgentRuntimeBindingAuthorityV1::NativeCli { authority }
            }
        };
        let source_authority = super::agent_runtime_transition_apply::close_source_authority(
            state,
            &source,
            source_authority,
        )
        .await;
        (source, source_authority, None)
    };
    source_authority
        .validate_for_selection(&source)
        .map_err(store_error)?;
    let authority_updated_at_ms = match &source_authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => binding.updated_at_ms,
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => authority.updated_at_ms,
    };
    let requested_at_ms = at.max(source.updated_at_ms).max(authority_updated_at_ms);
    Ok((
        AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id,
            idempotency_key,
            source,
            source_authority,
            stopped_transition,
            requested_at_ms,
        },
        wake,
    ))
}

fn validate_replay(
    close: &AgentRuntimeCloseRecordV1,
    body: &AgentRuntimeStopBodyV1,
) -> Result<(), BackendDispatchError> {
    close.validate().map_err(store_error)?;
    if close.intent.source.agent_id != body.agent_id {
        return Err(conflict("agent_runtime_stop_conflict"));
    }
    Ok(())
}

fn close_identity(attempt_id: &str) -> Result<(OperationIdV1, String), BackendDispatchError> {
    let mut digest = Sha256::new();
    digest.update(b"dure-agent-runtime-close-attempt/v1\0");
    digest_field(&mut digest, attempt_id.as_bytes());
    let digest = format!("{:x}", digest.finalize());
    let operation_id = OperationIdV1::new(format!("runtime-close-{digest}"))
        .map_err(|_| terminal("agent_runtime_stop_request_invalid"))?;
    Ok((operation_id, format!("runtime-close-{digest}")))
}

fn digest_field(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value);
}

fn clock_at_least(minimum: i64) -> Result<i64, BackendDispatchError> {
    now_ms()
        .map(|value| value.max(minimum))
        .map_err(|_| retry("agent_runtime_stop_clock_unavailable"))
}

fn stopped_receipt() -> Value {
    json!({ "schemaVersion": 1, "stopped": true })
}

pub(super) fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => terminal("agent_runtime_stop_request_invalid"),
        DomainStoreErrorV1::IdentityConflict { .. }
        | DomainStoreErrorV1::IdempotencyConflict { .. }
        | DomainStoreErrorV1::RevisionConflict { .. } => conflict("agent_runtime_stop_conflict"),
        _ => retry("agent_runtime_stop_store_failed"),
    }
}

fn terminal(code: &'static str) -> BackendDispatchError {
    BackendDispatchError::from(code).with_disposition(BackendFailureDispositionV1::Terminal)
}

fn conflict(code: &'static str) -> BackendDispatchError {
    BackendDispatchError::from(code).with_disposition(BackendFailureDispositionV1::StaleGeneration)
}

fn retry(code: &'static str) -> BackendDispatchError {
    BackendDispatchError::from(code).with_disposition(BackendFailureDispositionV1::RetrySame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_identity_is_stable_only_for_the_exact_transport_attempt() {
        let first = close_identity("request-1").unwrap();
        assert_eq!(first, close_identity("request-1").unwrap());
        assert_ne!(first, close_identity("request-2").unwrap());
    }
}
