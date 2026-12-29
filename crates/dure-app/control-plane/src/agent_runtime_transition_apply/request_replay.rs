use super::*;
use dure_app::{AgentRuntimeRequestOutcomeV1, AgentRuntimeRequestReceiptV1};

/// A person's change, as a client asks for it.
#[cfg(test)]
pub(crate) async fn apply(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    apply_with_override(state, attempt_id, body, None).await
}

/// A person's change with an optional verified manual-move override proof.
pub(crate) async fn apply_with_override(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    manual_override: Option<crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    apply_asked_locked_with_override(state, attempt_id, body, manual_override.as_ref()).await
}

/// A person's change, for a caller that holds the Agent's lock.
pub(crate) async fn apply_asked_locked(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    apply_asked_locked_with_override(state, attempt_id, body, None).await
}

async fn apply_asked_locked_with_override(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    manual_override: Option<&crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    let agent_id = body.agent_id.clone();
    let at_rest = at_rest::AtRest::ended_by_a_person(state, &body).await?;
    let mut used_override = false;
    let applied = apply_marked_with_override(
        state,
        attempt_id,
        body,
        admission::TargetActivation::Immediate,
        &at_rest,
        manual_override,
        Some(&mut used_override),
    )
    .await?;
    // Another account takes a move's question with it.
    Box::pin(crate::folder_questions::moves::look_again(state, &agent_id)).await;
    let receipt = applied.receipt()?;
    if used_override {
        use dure_app::AgentRecoveryStore as _;
        let _ = state
            .store
            .put_agent_recovery_pin(&agent_id, true, now_ms().unwrap_or(0))
            .await;
    }
    Ok(receipt)
}

/// What an apply came to.
pub(super) enum Applied {
    Receipt(Box<AgentRuntimeTransitionApplyReceiptV1>),
    /// A request that asked to wait found its source busy (#3902).
    Kept(Box<at_rest::KeptSource>),
    /// A waiting change applying itself found its target refused (#3902).
    TargetRefused(crate::BackendDispatchError),
}

impl Applied {
    /// The answer of a request that neither asked to wait nor applies a
    /// waiting change: its receipt, or the refusal it was given.
    fn receipt(self) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
        match self {
            Self::Receipt(receipt) => Ok(*receipt),
            Self::Kept(kept) => Err(kept.refusal),
            Self::TargetRefused(error) => Err(error),
        }
    }
}

pub(crate) fn apply_locked<'a>(
    state: &'a ServiceState,
    attempt_id: &'a str,
    body: AgentRuntimeTransitionApplyBodyV1,
) -> impl std::future::Future<
    Output = Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError>,
> + 'a {
    apply_with_activation(
        state,
        attempt_id,
        body,
        admission::TargetActivation::Immediate,
    )
}

/// Recovery selects the next login, deferring its launch and old-turn
/// continuation when the source had already ended without queued work.
pub(crate) fn apply_recovery_locked<'a>(
    state: &'a ServiceState,
    attempt_id: &'a str,
    body: AgentRuntimeTransitionApplyBodyV1,
    on_next_start: bool,
) -> impl std::future::Future<
    Output = Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError>,
> + 'a {
    apply_with_activation(
        state,
        attempt_id,
        body,
        if on_next_start {
            admission::TargetActivation::OnNextStart
        } else {
            admission::TargetActivation::Recovery
        },
    )
}

/// The backend's own change: the change its Agent keeps for its rest is
/// carried over it.
async fn apply_with_activation(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    activation: admission::TargetActivation,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    apply_marked(
        state,
        attempt_id,
        body,
        activation,
        &at_rest::AtRest::none(),
    )
    .await?
    .receipt()
}

/// Applies `body` as `at_rest` says it stands to the change its Agent
/// keeps for its rest.
pub(super) async fn apply_marked(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    activation: admission::TargetActivation,
    at_rest: &at_rest::AtRest,
) -> Result<Applied, crate::BackendDispatchError> {
    apply_marked_with_override(state, attempt_id, body, activation, at_rest, None, None).await
}

async fn apply_marked_with_override(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    activation: admission::TargetActivation,
    at_rest: &at_rest::AtRest,
    manual_override: Option<&crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
    used_override: Option<&mut bool>,
) -> Result<Applied, crate::BackendDispatchError> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body
            .expected_source_revision
            .is_some_and(|revision| revision < 1)
        || (body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Discard
            && (body.expected_source_revision.is_none() || body.only_if_ended))
        // Observed-idle intent also needs its complete original native source,
        // carried by the hibernate entry point rather than this profile edit.
        || matches!(body.source_stop_policy, AgentRuntimeSourceStopPolicyV1::PreserveObserved { .. })
    {
        return Err("agent_runtime_transition_request_invalid".into());
    }

    let cause = match activation {
        admission::TargetActivation::Recovery | admission::TargetActivation::OnNextStart => {
            dure_app::AgentStartCauseV1::AccountRecovery
        }
        _ => dure_app::AgentStartCauseV1::Request,
    };
    let (operation_id, idempotency_key) = runtime_transition_identity(attempt_id)?;
    let fingerprint = at_rest.fingerprint(&body)?;
    if let Some(receipt) = state
        .store
        .agent_runtime_request_receipt(&idempotency_key)
        .await
        .map_err(store_error)?
    {
        return respond(state, &fingerprint, receipt)
            .await
            .map(Applied::from);
    }
    // A replacement of a failed handover keeps the fresh conversation
    // marker in its journal key. Its operation ID still comes from the
    // exact public attempt, including on a replay after a restart.
    let existing = if body.expected_operation_id.is_some() {
        state.store.agent_runtime_transition(&operation_id).await
    } else {
        state
            .store
            .agent_runtime_transition_by_idempotency_key(&idempotency_key)
            .await
    }
    .map_err(store_error)?;
    let admission = if let Some(existing) = existing {
        if body.expected_journal_revision.is_some() {
            return Err("agent_runtime_transition_idempotency_conflict".into());
        }
        validate_replay(state, &existing, &body, &operation_id).await?;
        if existing.predecessor_operation_id.is_some() {
            return observe_replayed_repair(state, &existing)
                .await
                .map(Applied::from);
        }
        AdmissionOutcome::Transition(Box::new(existing), None)
    } else {
        admission::load_or_admit_with_activation(
            state,
            &body,
            (operation_id, idempotency_key.clone()),
            &fingerprint,
            activation,
            None,
            (at_rest, manual_override, used_override),
        )
        .await?
    };
    let (transition, prepared) = match admission {
        AdmissionOutcome::AlreadySelected { source, retain } => {
            let (selection, authority) = *source;
            let receipt = state
                .store
                .record_agent_runtime_unchanged_request(
                    &idempotency_key,
                    &fingerprint,
                    &selection,
                    &authority,
                    retain.as_deref(),
                )
                .await
                .map_err(store_error)?;
            if retain.is_some() {
                release_unused_handoffs(state, Some(&selection.agent_id)).await;
                crate::agent_runtime_changes::announce(state, &selection.agent_id).await;
            }
            return respond(state, &fingerprint, receipt)
                .await
                .map(Applied::from);
        }
        AdmissionOutcome::Transition(transition, prepared) => (*transition, prepared),
        AdmissionOutcome::Replayed(transition) => {
            return observe_replayed_repair(state, &transition)
                .await
                .map(Applied::from);
        }
        AdmissionOutcome::Kept(kept) => return Ok(Applied::Kept(kept)),
        AdmissionOutcome::TargetRefused(error) => return Ok(Applied::TargetRefused(*error)),
    };

    state.agent_runtime_recovery_wake.notify_one();
    // On the heap, as admission is, to keep the callers' stack small.
    drive_outcome(
        Box::pin(drive_prepared(
            state,
            transition,
            prepared.map(|prepared| *prepared),
            Some(cause),
        ))
        .await?,
    )
    .map(Applied::from)
}

impl From<AgentRuntimeTransitionApplyReceiptV1> for Applied {
    fn from(receipt: AgentRuntimeTransitionApplyReceiptV1) -> Self {
        Self::Receipt(Box::new(receipt))
    }
}

pub(super) fn fingerprint(body: &AgentRuntimeTransitionApplyBodyV1) -> Result<String, String> {
    let encoded = serde_json::to_vec(body)
        .map_err(|_| "agent_runtime_transition_request_invalid".to_string())?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

pub(super) async fn respond(
    state: &ServiceState,
    fingerprint: &str,
    receipt: AgentRuntimeRequestReceiptV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    if receipt.fingerprint != fingerprint {
        return Err("agent_runtime_transition_idempotency_conflict".into());
    }
    match receipt.outcome {
        AgentRuntimeRequestOutcomeV1::Transition { operation_id } => {
            let transition = state
                .store
                .agent_runtime_transition(&operation_id)
                .await
                .map_err(store_error)?
                .ok_or_else(|| "agent_runtime_transition_commit_stale".to_string())?;
            observe_replayed_repair(state, &transition).await
        }
        AgentRuntimeRequestOutcomeV1::Unchanged {
            selection,
            authority,
        } => {
            // Clients project this receipt as the selected runtime. Keep the
            // immutable result, but never reinstall a retired selection.
            let current =
                crate::agent_runtime_projection::read_locked(state, &selection.agent_id).await?;
            if !matches!(current, crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                selection: selected, ..
            } if selected == selection)
            {
                return Err("agent_runtime_transition_commit_stale".into());
            }
            let mut receipt = stable_runtime_receipt(state, &selection, &authority).await?;
            // This request ended no provider; the switch that made the
            // selection did, and its own answer says so.
            receipt.scheduled_before_restart = None;
            receipt.continues_turn_stopped_by = None;
            Ok(receipt)
        }
        // The answer of a request that asked to wait is kept under its
        // change's ID, which no request's own key is.
        AgentRuntimeRequestOutcomeV1::AtRest { .. } => {
            Err("agent_runtime_transition_idempotency_conflict".into())
        }
    }
}
