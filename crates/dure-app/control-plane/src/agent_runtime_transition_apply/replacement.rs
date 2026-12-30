use super::admission::{TargetActivation, preflight_transition_target};
use super::*;

/// A failed attach of a new managed Chat leaves the exact, stopped
/// binding in the journal. Resume can replace it without another stop.
/// Only the original operation gets an automatic successor, even across
/// backend restarts. A different login, folder or conversation needs the
/// person's decision.
pub(super) fn can_retry_parked_chat(current: &AgentRuntimeTransitionRecordV1) -> bool {
    let intent = &current.intent;
    current.state == AgentRuntimeTransitionStateV1::RepairRequired
        && current.predecessor_operation_id.is_none()
        && current.last_repair_operation_id.is_none()
        && intent.source.interaction_profile == AgentInteractionProfileV1::StructuredProtocol
        && intent.target_interaction_profile == intent.source.interaction_profile
        && intent.keeps_source_login()
        && intent.workspace_move.is_none()
        && intent.provider_conversation_ref.as_option().is_some()
        && matches!(
            current.replacement_authority,
            Some(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
            ))
        )
        && current.target_failure.as_ref().is_some_and(|failure| {
            failure.kind == AgentRuntimeTargetFailureKindV1::LaunchFailed
                && failure.provider_code == crate::managed_structured_runtime::RECOVERY_REQUIRED
        })
}

pub(crate) async fn retry_parked_chat(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
) -> Result<bool, crate::BackendDispatchError> {
    if !can_retry_parked_chat(current) {
        return Ok(false);
    }
    // This is the same admitted target. Keep its bound login as a wake
    // does, including a forgotten account with its original generation.
    admission::require_local(state, &current.intent.source.agent_id).await?;
    let mut intent = current.intent.clone();
    preflight_transition_target(
        state,
        &intent.source,
        intent.target_provider_id(),
        &intent.target_execution_profile,
        AccountLookup::Bound,
        &intent.effective_launch_selection(),
        TransitionKind::StructuredTarget,
        true,
        &intent.provider_conversation_ref,
    )
    .await?;
    (intent.operation_id, intent.idempotency_key) = chat_retry_identity(&intent.operation_id)?;
    intent.requested_at_ms = clock_at_least(current.updated_at_ms)?;
    supersede(state, current, intent, None, None, None).await?;
    Ok(true)
}

fn chat_retry_identity(original: &OperationIdV1) -> Result<(OperationIdV1, String), String> {
    runtime_operation_identity(
        b"dure-agent-chat-attach-retry/v1\0",
        &[original.as_str().as_bytes()],
    )
}

pub(super) fn is_chat_retry(transition: &AgentRuntimeTransitionRecordV1) -> bool {
    transition
        .predecessor_operation_id
        .as_ref()
        .is_some_and(|original| {
            chat_retry_identity(original)
                .is_ok_and(|(retry, _)| retry == transition.intent.operation_id)
        })
}

/// A user selects a target, not a recovery algorithm. The existing journal
/// transfers the stopped source and any replacement fence to one successor.
pub(super) async fn admit_replacement(
    state: &ServiceState,
    (body, activation): (&AgentRuntimeTransitionApplyBodyV1, TargetActivation),
    current: &AgentRuntimeTransitionRecordV1,
    operation_id: OperationIdV1,
    idempotency_key: String,
    at_rest: &super::at_rest::AtRest,
) -> Result<AdmissionOutcome, super::super::BackendDispatchError> {
    if body
        .expected_source_revision
        .is_some_and(|revision| revision != current.intent.source.revision)
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    admission::require_local(state, &current.intent.source.agent_id).await?;
    project_move::cleanup_rejected_target(state, current).await?;
    // A successor that moves to another provider is asked as any move is.
    let target_provider = body
        .provider_move_from(&current.intent.source.provider_id)
        .cloned();
    let target_launch_selection = match &target_provider {
        Some(target_provider) => {
            let source = &current.intent.source;
            let launch =
                provider_move::admit(state, body, activation, source, target_provider, None)
                    .await?;
            if source.interaction_profile == AgentInteractionProfileV1::NativeCli {
                provider_move::admit_conversation(
                    state,
                    source,
                    target_provider,
                    current.intent.provider_conversation_ref.as_option(),
                )
                .await?;
            }
            Some(launch)
        }
        None => body.target_launch_selection.clone(),
    };
    let move_id = operation_id.clone();
    let successor_intent = corrected_successor_intent(
        state,
        current,
        operation_id,
        idempotency_key,
        body.target_interaction_profile,
        body.target_execution_profile.clone(),
        target_launch_selection,
        target_provider,
    )
    .await?;
    if successor_intent.moves_provider()
        || successor_intent.target_execution_profile != current.intent.source.execution_profile
    {
        crate::project_accounts::check_agent_account_switch(
            state,
            &current.intent.source.agent_id,
            successor_intent.target_provider_id(),
            &successor_intent.target_execution_profile,
            successor_intent.moves_provider()
                || successor_intent.target_execution_profile.reference_id()
                    != current.intent.source.execution_profile.reference_id(),
        )
        .await?;
    }
    if let Some(error) = state
        .first_setup_on_resume(&successor_intent, false)
        .await
        .map_err(store_error)?
    {
        return Err(error);
    }
    account_conversations::admit_stopped(
        state,
        &successor_intent,
        at_rest.shares_conversations(body),
    )
    .await?;
    if let Some(provider) = body.provider_move_from(&current.intent.source.provider_id) {
        let source = &current.intent.source;
        Box::pin(crate::folder_questions::moves::admit(
            state,
            source,
            provider,
            &move_id,
            body,
            crate::folder_questions::moves::Asks::ThePerson(at_rest.wait()),
        ))
        .await?;
    }
    let start_folder = Box::pin(async {
        match runtime_workspace(state, &successor_intent.source).await {
            Ok((_, root)) => {
                crate::conversation_folder::for_successor(state, current, &successor_intent, &root)
                    .await
            }
            Err(_) => None,
        }
    })
    .await;
    supersede(
        state,
        current,
        successor_intent,
        None,
        at_rest.mark(),
        start_folder.as_deref(),
    )
    .await
}

pub(super) async fn supersede(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
    successor_intent: AgentRuntimeTransitionIntentV1,
    prepared: Option<Box<PreparedProviderCredentialLaunchV1>>,
    ends_at_rest: Option<&dure_app::AgentRuntimeAtRestEndV1>,
    start_folder: Option<&str>,
) -> Result<AdmissionOutcome, crate::BackendDispatchError> {
    // A failed fresh launch leaves a replacement fence with no source
    // conversation. A repair must not try to resume the old conversation
    // through that fence.
    let mut successor_intent = successor_intent;
    if current.intent.starts_from_handover() && !successor_intent.moves_provider() {
        successor_intent.idempotency_key = format!("handover-{}", successor_intent.idempotency_key);
    }
    let request = AgentRuntimeTransitionSupersedeRequestV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        operation_id: current.intent.operation_id.clone(),
        expected_journal_revision: current.journal_revision,
        superseded_at_ms: successor_intent.requested_at_ms,
        successor_intent,
    };
    // A person's change that replaces one under way ends the change their
    // Agent keeps for its rest, as any change of theirs does (#3902).
    let superseded = state
        .store
        .supersede_agent_runtime_transition_with_start_folder(&request, ends_at_rest, start_folder)
        .await;
    let authorization = superseded.map_err(|error| match current.state {
        AgentRuntimeTransitionStateV1::Admitted => {
            crate::BackendDispatchError::from(store_error(error))
        }
        _ => repair_store_error(error),
    })?;
    super::release_unused_handoffs(state, Some(&current.intent.source.agent_id)).await;
    Ok(match authorization {
        AgentRuntimeTransitionEffectAuthorizationV1::Authorized(successor) => {
            AdmissionOutcome::Transition(Box::new(successor), prepared)
        }
        AgentRuntimeTransitionEffectAuthorizationV1::Replayed(successor) => {
            AdmissionOutcome::Replayed(Box::new(successor))
        }
    })
}

/// `target_provider_id` names another provider the successor moves to,
/// admitted as `provider_move::admit` admits it; without one the successor
/// goes on with the source's own.
#[allow(clippy::too_many_arguments)]
async fn corrected_successor_intent(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
    operation_id: OperationIdV1,
    idempotency_key: String,
    target_interaction_profile: AgentInteractionProfileV1,
    target_execution_profile: Option<AgentExecutionProfileV1>,
    target_launch_selection: Option<AgentRuntimeLaunchSelectionV1>,
    target_provider_id: Option<ProviderIdV1>,
) -> Result<AgentRuntimeTransitionIntentV1, super::super::BackendDispatchError> {
    if current.state != AgentRuntimeTransitionStateV1::RepairRequired {
        return Err(super::super::BackendDispatchError::terminal(
            "agent_runtime_repair_conflict",
        ));
    }
    let source = &current.intent.source;
    let target_execution_profile = match target_execution_profile {
        Some(requested) => requested,
        None => state
            .credential_profiles
            .with_generation(&source.provider_id, &source.execution_profile)
            .await
            .map_err(|error| super::super::BackendDispatchError::from(error.code().to_string()))?,
    };
    target_execution_profile.validate().map_err(|_| {
        super::super::BackendDispatchError::terminal("agent_runtime_repair_request_invalid")
    })?;
    if matches!(
        &target_execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            credential_generation: None,
            ..
        }
    ) {
        return Err(super::super::BackendDispatchError::terminal(
            "agent_runtime_repair_request_invalid",
        ));
    }
    let effective_launch =
        target_launch_selection
            .clone()
            .unwrap_or(AgentRuntimeLaunchSelectionV1 {
                model: source.model.clone(),
                effort: source.effort.clone(),
                permission_mode: None,
            });
    let effective_permission = effective_launch
        .permission_mode
        .clone()
        .unwrap_or_else(|| source.permission_mode.clone());
    let launch_selection_changed = target_provider_id.is_some()
        || effective_launch.model != source.model
        || effective_launch.effort != source.effort
        || effective_permission != source.permission_mode;
    let kind = transition_kind(
        source,
        target_interaction_profile,
        &target_execution_profile,
        launch_selection_changed,
        true,
    )
    .map_err(|_| {
        super::super::BackendDispatchError::terminal("agent_runtime_repair_request_invalid")
    })?;
    let (target_provider, target_conversation) = match &target_provider_id {
        Some(provider) => (provider, AgentProviderConversationPlanV1::fresh()),
        None => (
            &source.provider_id,
            current.intent.provider_conversation_ref.clone(),
        ),
    };
    preflight_transition_target(
        state,
        source,
        target_provider,
        &target_execution_profile,
        AccountLookup::Registered,
        &effective_launch,
        kind,
        true,
        &target_conversation,
    )
    .await
    .map_err(|error| error.with_disposition(crate::BackendFailureDispositionV1::Terminal))?;
    let requested_at_ms = clock_at_least(current.updated_at_ms).map_err(|_| {
        super::super::BackendDispatchError::from("agent_runtime_repair_clock_unavailable")
    })?;
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        operation_id,
        idempotency_key,
        source: source.clone(),
        source_authority: current.intent.source_authority.clone(),
        source_stop_policy: current.intent.source_stop_policy,
        provider_conversation_ref: current.intent.provider_conversation_ref.clone(),
        target_interaction_profile,
        target_execution_profile,
        target_launch_selection,
        workspace_move: None,
        // The source is stopped and its target did not take over: a Terminal
        // successor is told, and the receipt says so for a Chat one, whose
        // launch takes no prompt.
        pending_scheduled_prompts: current.intent.pending_scheduled_prompts.clone(),
        continues_turn_stopped_by: None,
        requested_at_ms,
        target_provider_id,
    }
    // A successor that still moves the conversation to another account
    // continues the turn the source's account stopped; one back on that
    // account would stop the same way.
    .continuing_turn_stopped_by(current.intent.continues_turn_stopped_by);
    // One that stayed on its account continues a limit stop only as asked:
    // with the model it was asked with.
    let same_model = intent.effective_launch_selection().model
        == current.intent.effective_launch_selection().model;
    let intent = intent.going_on_with_another_model(
        current
            .intent
            .continues_turn_stopped_by
            .filter(|_| same_model && !current.intent.moves_account()),
    );
    let intent = super::session_settings::with_recorded_chat_selection(state, intent).await;
    intent.validate_after_stopped_source().map_err(|_| {
        super::super::BackendDispatchError::terminal("agent_runtime_repair_request_invalid")
    })?;
    Ok(intent)
}
