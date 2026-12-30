use super::*;
use std::pin::Pin;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum TargetActivation {
    Immediate,
    /// Automatic recovery starts now but cannot displace a pending switch.
    Recovery,
    /// Hibernation: the target waits for a wake.
    Deferred,
    /// Account recovery prepares an ended conversation for its next start;
    /// neither this change nor a later wake resends its old failed turn.
    OnNextStart,
    /// A hibernation whose recorded stop also wakes it, as one request asked.
    /// With `scheduled_work_holds`, the prompts the provider scheduled to run
    /// later hold it as running work does: the Agent waits for its person.
    /// With `stop_background_work`, running background work left after an
    /// ended turn does not hold it, while an active turn, open attention, and
    /// unsent typed input still do.
    WakeAfterStop {
        scheduled_work_holds: bool,
        stop_background_work: bool,
    },
    /// A restart of an Agent whose session already ended, on the conversation
    /// the request names or on a new one (`EndedConversationV1`). It never
    /// takes a session that runs.
    WakeEnded,
    /// A change that waited for its Agent's rest applies itself (#3902).
    /// Nobody asked just then, so it takes only a stable runtime whose
    /// provider runs: never a stopped or sleeping Agent, never one whose
    /// terminal exited, and never a change under way.
    AtRest,
}

impl TargetActivation {
    /// The target starts after a wake, not as part of the change, so the
    /// source must leave a conversation to wake, unless a restart that
    /// wakes after its stop starts a native Agent never given a message.
    pub(super) fn defers_target(self) -> bool {
        !matches!(self, Self::Immediate | Self::Recovery | Self::AtRest)
    }

    fn wakes_after_stop(self) -> bool {
        matches!(self, Self::WakeAfterStop { .. } | Self::WakeEnded)
    }

    /// Only a restart someone asked for may end a provider that holds
    /// scheduled prompts: a switch, or a hibernation that wakes after its
    /// stop and was not asked to wait for them. Never an idle hibernation.
    fn may_end_scheduled_prompts(self) -> bool {
        match self {
            // Prompts scheduled for later hold no change that waits for rest
            // either, as long as its Agent stays in a terminal: one that
            // loops would never get it.
            Self::Immediate | Self::Recovery | Self::AtRest => true,
            Self::Deferred | Self::OnNextStart | Self::WakeEnded => false,
            Self::WakeAfterStop {
                scheduled_work_holds,
                ..
            } => !scheduled_work_holds,
        }
    }

    fn scheduled_work_holds(self) -> bool {
        matches!(
            self,
            Self::WakeAfterStop {
                scheduled_work_holds: true,
                ..
            }
        )
    }

    fn stops_background_work(self) -> bool {
        matches!(
            self,
            Self::WakeAfterStop {
                stop_background_work: true,
                ..
            }
        )
    }
}

async fn require_running_chat(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Result<(), String> {
    let runtime = state
        .structured_runtimes
        .resolve(&binding.provider_id)
        .ok_or("agent_runtime_transition_conflict")?;
    if !matches!(
        runtime.source_driver(binding).await,
        Ok(SourceDriver::Running)
    ) {
        return Err("agent_runtime_transition_conflict".into());
    }
    Ok(())
}

fn running_terminal(
    inspected: &Result<HmuxSessionInspection, HmuxSessionInspectionFailure>,
) -> bool {
    matches!(inspected, Ok(inspection) if !inspection.is_exited_exact())
}

/// A request to stay can never turn into a repair or a switch back, even if
/// the same operation has stopped the source since the person's preview.
async fn keep_current_login(
    state: &ServiceState,
    body: &AgentRuntimeTransitionApplyBodyV1,
    observed: crate::agent_runtime_projection::AgentRuntimeObservedV1,
    activation: TargetActivation,
    revision: i64,
) -> Result<AdmissionOutcome, String> {
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
        transition,
        source_close: None,
    } = observed
    else {
        return Err("agent_runtime_transition_conflict".into());
    };
    let intent = &transition.intent;
    if activation != TargetActivation::Immediate
        || !transition.is_pending_login_switch()
        || transition.journal_revision != revision
        || body.expected_operation_id.as_ref() != Some(&intent.operation_id)
        || body.expected_source_revision != Some(intent.source.revision)
        || body.target_execution_profile.as_ref() != Some(&intent.source.execution_profile)
        || body.only_if_ended
        || body.share_conversations
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    match_admitted_settings(&transition, body)?;
    match &intent.source_authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            let inspected = inspect_native_source(state, &intent.source, authority).await;
            if !running_terminal(&inspected) {
                return Err("agent_runtime_transition_conflict".into());
            }
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            require_running_chat(state, binding).await?;
        }
    }
    Ok(AdmissionOutcome::AlreadySelected {
        source: Box::new((intent.source.clone(), intent.source_authority.clone())),
        retain: Some(Box::new(AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: intent.operation_id.clone(),
            expected_journal_revision: revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            advanced_at_ms: clock_at_least(transition.updated_at_ms)?,
        })),
    })
}

/// Admission waits on the heap: held in place, it added to the stack of every
/// caller, and a debug build ran out of its 2 MiB.
pub(super) fn load_or_admit_with_activation<'a>(
    state: &'a ServiceState,
    body: &'a AgentRuntimeTransitionApplyBodyV1,
    operation: (OperationIdV1, String),
    fingerprint: &'a str,
    activation: TargetActivation,
    ended_conversation: Option<&'a deferred::EndedConversationV1>,
    context: (
        &'a at_rest::AtRest,
        Option<&'a crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
        Option<&'a mut bool>,
    ),
) -> Pin<Box<dyn Future<Output = Result<AdmissionOutcome, crate::BackendDispatchError>> + Send + 'a>>
{
    Box::pin(load_or_admit(
        state,
        body,
        operation,
        fingerprint,
        activation,
        ended_conversation,
        context,
    ))
}

async fn load_or_admit(
    state: &ServiceState,
    body: &AgentRuntimeTransitionApplyBodyV1,
    (operation_id, idempotency_key): (OperationIdV1, String),
    fingerprint: &str,
    activation: TargetActivation,
    ended_conversation: Option<&deferred::EndedConversationV1>,
    (at_rest, manual_override, used_override): (
        &at_rest::AtRest,
        Option<&crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
        Option<&mut bool>,
    ),
) -> Result<AdmissionOutcome, crate::BackendDispatchError> {
    let mut observed = crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?;
    if activation == TargetActivation::AtRest
        && !matches!(
            &observed,
            crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
        )
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    if let Some(revision) = body.expected_journal_revision {
        return Ok(keep_current_login(state, body, observed, activation, revision).await?);
    }
    if let Some(expected) = &body.expected_operation_id {
        if !matches!(&observed,
            crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning { transition, .. }
                if transition.intent.operation_id == *expected
                    && transition.state == AgentRuntimeTransitionStateV1::RepairRequired)
        {
            return Err("agent_runtime_transition_conflict".into());
        }
    }
    // A change under way still holds its source, or already runs its target.
    if body.only_if_ended
        && matches!(&observed,
            crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning { transition, .. }
                if transition.state != AgentRuntimeTransitionStateV1::RepairRequired)
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    let mut replacing = None;
    let mut expected_source_revision_checked = false;
    observed = match observed {
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close,
        } if transition.state == AgentRuntimeTransitionStateV1::Admitted
            && transition.deferred_target.is_none()
            && !activation.defers_target() =>
        {
            let converged = if source_close.is_none()
                && let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
                    &transition.intent.source_authority
            {
                if body
                    .expected_source_revision
                    .is_some_and(|revision| revision != transition.intent.source.revision)
                {
                    return Err("agent_runtime_transition_conflict".into());
                }
                crate::agent_runtime_native_rehost::request::publish_completed_successor_locked(
                    state,
                    &transition.intent.source,
                    authority,
                )
                .await?
            } else {
                false
            };
            if converged {
                expected_source_revision_checked =
                    body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve;
                crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?
            } else {
                match_admitted_settings(&transition, body)?;
                let intent = &transition.intent;
                if body
                    .target_execution_profile
                    .as_ref()
                    .is_none_or(|profile| profile == &intent.target_execution_profile)
                {
                    let authorization = state
                        .store
                        .resume_agent_runtime_transition(
                            &transition.intent.operation_id,
                            &idempotency_key,
                            fingerprint,
                        )
                        .await
                        .map_err(store_error)?;
                    return Ok(match authorization {
                        AgentRuntimeTransitionEffectAuthorizationV1::Authorized(record) => {
                            AdmissionOutcome::Transition(Box::new(record), None)
                        }
                        AgentRuntimeTransitionEffectAuthorizationV1::Replayed(record) => {
                            AdmissionOutcome::Replayed(Box::new(record))
                        }
                    });
                }
                if activation != TargetActivation::Immediate
                    || source_close.is_some()
                    || !intent.changes_only_login()
                    || body.expected_source_revision.is_none()
                    || body.target_execution_profile.as_ref()
                        == Some(&intent.source.execution_profile)
                {
                    return Err("agent_runtime_transition_conflict".into());
                }
                // Recheck the source and prepare the new login through ordinary
                // admission. Only the final write retires the pending switch.
                let source = crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                    selection: Box::new(intent.source.clone()),
                    authority: Box::new(intent.source_authority.clone()),
                };
                replacing = Some(transition);
                source
            }
        }
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close,
        } if transition.state == AgentRuntimeTransitionStateV1::RepairRequired
            && !activation.defers_target() =>
        {
            let writer_conflict_with_native_source = source_close.is_none()
                && transition.replacement_authority.is_none()
                && transition.target_failure.as_ref().is_some_and(|failure| {
                    failure.provider_code == "hmux_managed_conversation_writer_conflict"
                });
            let converged = if writer_conflict_with_native_source
                && let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
                    &transition.intent.source_authority
            {
                if body
                    .expected_source_revision
                    .is_some_and(|revision| revision != transition.intent.source.revision)
                {
                    return Err("agent_runtime_transition_conflict".into());
                }
                crate::agent_runtime_native_rehost::request::publish_completed_successor_locked(
                    state,
                    &transition.intent.source,
                    authority,
                )
                .await?
            } else {
                false
            };
            if converged {
                expected_source_revision_checked =
                    body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve;
                crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?
            } else {
                return replacement::admit_replacement(
                    state,
                    (body, activation),
                    &transition,
                    operation_id,
                    idempotency_key,
                    at_rest,
                )
                .await;
            }
        }
        observed => observed,
    };
    let cloud = state
        .store
        .agent_runs_in_cloud(&body.agent_id)
        .await
        .map_err(store_error)?;
    let mut converged_stable_successor = false;
    let mut restarts_fresh = false;
    // The busy answer of a request that asked to wait for its Agent's rest
    // (#3902), held until its target passed every check.
    let mut kept_busy = None;
    let mut manual_override_target = None;
    let (
        source,
        source_authority,
        source_already_stopped,
        source_boundary_ms,
        target_execution_profile,
        target_launch_selection,
        effective_launch,
        kind,
        provider_conversation_ref,
        pending_scheduled_prompts,
        in_place,
        stopped_turn,
        rests_after_failure,
        target_provider,
    ) = loop {
        let source_projection = match observed.into_explicit_successor_source() {
            Ok(source) => source,
            Err(crate::agent_runtime_projection::AgentRuntimeObservedV1::Unmanaged) => {
                return Err("agent_runtime_selection_unavailable".into());
            }
            // Agent removal, including a Dispatch stop, keeps its close as a
            // permanent fence. Retrying cannot restart it in place.
            Err(crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed {
                owner, ..
            }) if !owner.admits_successor() => {
                return Err(crate::BackendDispatchError::terminal(
                    "agent_runtime_source_removed",
                ));
            }
            Err(_) => return Err("agent_runtime_transition_conflict".into()),
        };
        let source_already_stopped = source_projection.boundary.is_stopped();
        if source_already_stopped && activation.defers_target() {
            return Err("agent_runtime_hibernate_source_stopped".into());
        }
        let source_boundary_ms = source_projection
            .boundary
            .updated_at_ms(source_projection.selection.updated_at_ms);
        let source = source_projection.selection;
        let source_authority = source_projection.authority;
        source.validate().map_err(store_error)?;
        source_authority
            .validate_for_selection(&source)
            .map_err(store_error)?;
        if !expected_source_revision_checked
            && body
                .expected_source_revision
                .is_some_and(|revision| revision != source.revision)
        {
            return Err("agent_runtime_transition_conflict".into());
        }
        let target_execution_profile = match &body.target_execution_profile {
            Some(requested) => requested.clone(),
            None => state
                .credential_profiles
                .with_generation(&source.provider_id, &source.execution_profile)
                .await
                .map_err(|error| error.code().to_string())?,
        };
        target_execution_profile.validate().map_err(store_error)?;
        if matches!(
            &target_execution_profile,
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: None,
                ..
            }
        ) {
            return Err("agent_runtime_transition_request_invalid".into());
        }
        // A move to another provider (#2857).
        let target_provider = body.provider_move_from(&source.provider_id).cloned();
        let provider = target_provider.as_ref().unwrap_or(&source.provider_id);
        if activation != TargetActivation::Deferred {
            crate::agent_spawn_preview::require_active_provider(provider.as_str())?;
        }
        if cloud && target_provider.is_some() {
            return Err(cloud_move_refusal());
        }
        let target_launch_selection = match &target_provider {
            Some(target_provider) => {
                let admitted = provider_move::admit(
                    state,
                    body,
                    activation,
                    &source,
                    target_provider,
                    manual_override,
                );
                match admitted.await {
                    Ok(launch) => Some(launch),
                    Err(refused) => return refused_target(activation, refused),
                }
            }
            None => body.target_launch_selection.clone(),
        };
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
        let launch_selection_changed = target_provider.is_some()
            || effective_launch.model != source.model
            || effective_launch.effort != source.effort
            || effective_permission != source.permission_mode;
        let same_selection = source.interaction_profile == body.target_interaction_profile
            && !launch_selection_changed;
        let unchanged = same_selection
            && (body.target_execution_profile.is_none()
                || source.execution_profile == target_execution_profile);
        // A login whose generation nobody claimed yet is named again by
        // every request for its Agent, to claim it. In a request that asks
        // to wait that is no choice of its person: alone, it is a request
        // for what the Agent runs on already, which restarts nothing and
        // removes the change it replaces. That is how the last part of a
        // waiting change is taken out (#3902).
        let claims_its_own_login = at_rest.asked_to_wait()
            && source
                .execution_profile
                .unclaimed_reference_id()
                .is_some_and(|own| target_execution_profile.reference_id() == Some(own));
        if !source_already_stopped
            && !activation.defers_target()
            && (unchanged || (same_selection && claims_its_own_login))
        {
            return Ok(AdmissionOutcome::AlreadySelected {
                source: Box::new((source, source_authority)),
                retain: None,
            });
        }
        // Only the explicit successor of a kept stop can take the cloud
        // conversation. Never admit a stop or a local launch on its behalf.
        if cloud
            && (!source_already_stopped
                || !unchanged
                || source.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
                || activation != TargetActivation::Immediate
                || body.source_stop_policy != AgentRuntimeSourceStopPolicyV1::Preserve
                || body.share_conversations)
        {
            return Err(cloud_move_refusal());
        }
        let kind = transition_kind(
            &source,
            body.target_interaction_profile,
            &target_execution_profile,
            launch_selection_changed,
            source_already_stopped || activation.defers_target(),
        )?;

        let profile = &target_execution_profile;
        let switching_account =
            target_provider.is_some() || target_execution_profile != source.execution_profile;
        if switching_account || (cloud && source_already_stopped) {
            if let Err(err) = crate::project_accounts::check_agent_account_switch(
                state,
                &source.agent_id,
                provider,
                profile,
                // An account known by its ID alone gets its generation here.
                target_provider.is_some()
                    || profile.reference_id() != source.execution_profile.reference_id(),
            )
            .await
            {
                let target = dure_provider_profile::ManualMovePermitTargetV1::Account {
                    provider_id: provider.clone(),
                    account_id: profile
                        .reference_id()
                        .unwrap_or(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1)
                        .to_owned(),
                };
                if err.code == dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
                    && crate::project_accounts::verify_manual_move_override(
                        state,
                        &source.agent_id,
                        &target,
                        manual_override,
                        false,
                    )
                    .await?
                {
                    manual_override_target = Some(target);
                } else {
                    return Err(err);
                }
            }
        }
        let mode = body.target_interaction_profile;
        let wake = source_already_stopped || activation.wakes_after_stop();
        if state
            .first_setup_blocks(&source, provider, profile, mode, wake)
            .await
        {
            return Err(state.first_setup_refusal(profile, true).await);
        }

        // Only into a terminal session, whose first prompt says what became
        // of them (`successor_prompt`). A Chat is told nothing, so a move
        // into Chat waits for them, and what its row holds besides goes
        // ahead in the terminal (`at_rest::look_locked`).
        let may_end_scheduled_prompts = body.source_stop_policy
            == AgentRuntimeSourceStopPolicyV1::Preserve
            && activation.may_end_scheduled_prompts()
            && body.target_interaction_profile == AgentInteractionProfileV1::NativeCli;
        let mut pending_scheduled_prompts = None;
        // Why the source's turn stopped, where it settled on a failure: as
        // a terminal source's Host or a Chat source's conversation says.
        let mut stopped_turn = None;
        // The same for a rest, also where nothing says why the turn failed:
        // the Host that knows ends with it (#3928).
        let mut rests_after_failure = None;
        let (source_authority, provider_conversation_ref, in_place) = match source_authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } if !source_already_stopped => {
                let inspected = inspect_native_source(state, &source, &authority).await;
                if (replacing.is_some() || activation == TargetActivation::AtRest)
                    && !running_terminal(&inspected)
                {
                    return Err("agent_runtime_transition_conflict".into());
                }
                let needs_publication = match &inspected {
                    Err(
                        crate::HmuxSessionInspectionFailure::DescriptorUnavailable
                        | crate::HmuxSessionInspectionFailure::DescriptorUnprobed,
                    ) => true,
                    Ok(inspection) => inspection.is_exited_exact(),
                    Err(_) => false,
                };
                if !activation.defers_target()
                    && !converged_stable_successor
                    && needs_publication
                    && crate::agent_runtime_native_rehost::request::publish_completed_successor_locked(
                        state, &source, &authority,
                    )
                    .await?
                {
                    converged_stable_successor = true;
                    expected_source_revision_checked =
                        body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve;
                    observed =
                        crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?;
                    continue;
                }
                let inspection = inspected.map_err(|failure| failure.code().to_string())?;
                if (body.only_if_ended || ended_conversation.is_some())
                    && !inspection.is_exited_exact()
                {
                    return Err(source_not_ended());
                }
                // An Agent busy before its first turn ends, such as in that
                // turn or at a question its program asks first, has a
                // conversation or nothing said once it settles. A restart that
                // wakes after its stop waits for that, as for any busy source,
                // instead of being refused for good for having none yet.
                if activation.wakes_after_stop()
                    && authority.binding.provider_conversation_id.is_none()
                    && inspection.before_first_turn()
                    && !inspection.is_exited_exact()
                    && !inspection.is_stop_boundary()
                {
                    return Err(source_busy_refusal(state, &source, &inspection, None).await);
                }
                let (authority, provider_conversation_ref) = match ended_conversation {
                    Some(ended) => {
                        admit_ended_conversation(state, &source, authority, &inspection, ended)
                            .await?
                    }
                    None => {
                        converge_native_provider_conversation(
                            state,
                            &source,
                            authority,
                            &inspection,
                        )
                        .await?
                    }
                };
                if let Some(target_provider) = &target_provider {
                    let admitted = provider_move::admit_terminal(
                        state,
                        &source,
                        target_provider,
                        // A move that waits for rest waits for unsent text too.
                        (!at_rest.never_ends_work()).then_some(&inspection),
                        provider_conversation_ref.as_option(),
                    );
                    if let Err(refused) = admitted.await {
                        return refused_target(activation, refused);
                    }
                }
                if provider_conversation_ref.as_option().is_none()
                    && body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Discard
                {
                    return Err("agent_runtime_provider_conversation_unavailable".into());
                }
                // At its account's limit a switch goes at once, whatever else
                // the session holds: never refused as busy, never waiting for a
                // turn, and its turn continues on the new account even beside
                // work it left or unsent input, which its stop ends. A wakeup
                // it had set may be lost; the new session is told
                // (`successor_prompt`). The founder's rule (#2662). Where
                // nothing typed the limit, the login's reading can say so.
                // A change asked to wait for rest ends no work: one that
                // stays on its account waits here too, whatever says the
                // limit (#3902). The stop decides this again from the
                // journal, by `moves_account`.
                let stays_on_account = target_provider.is_none()
                    && source.execution_profile.reference_id()
                        == target_execution_profile.reference_id();
                let goes_over_now =
                    !activation.defers_target() && !(at_rest.never_ends_work() && stays_on_account);
                let at_limit = super::native::limit_change_goes_over(
                    &body.source_stop_policy,
                    goes_over_now,
                    &inspection,
                );
                let mut goes_at_limit = at_limit.is_some();
                stopped_turn = inspection.settled_turn_failure().or(at_limit);
                rests_after_failure = inspection.last_turn_failure();
                // A restart that explicitly accepts stopping background work
                // still requires the foreground turn to be over with no open
                // attention or unsent typed input.
                if activation.stops_background_work()
                    && !inspection.is_exited_exact()
                    && !inspection.is_stop_boundary()
                    && !inspection.is_settled_with_background_work()
                {
                    let reason = inspection.busy_reason_stopping_background_work();
                    if reason == AgentBusyReason::InputPending {
                        return Err(source_busy(reason, None));
                    }
                    return Err(source_busy_refusal(
                        state,
                        &source,
                        &inspection,
                        provider_conversation_ref.as_option(),
                    )
                    .await);
                }
                // A turn that settled on a provider error (a usage limit, or one
                // its reporter did not name) is a stop boundary too: nothing runs
                // and the conversation resumes.
                let mut busy = None;
                if body.source_stop_policy.requires_idle()
                    && !goes_at_limit
                    && !inspection.is_exited_exact()
                    && !inspection.is_stop_boundary()
                {
                    let scheduled = if may_end_scheduled_prompts {
                        only_scheduled_prompts(
                            state,
                            &source,
                            &inspection,
                            provider_conversation_ref.as_option(),
                        )
                        .await
                    } else {
                        None
                    };
                    if let Some((_, prompts)) = scheduled {
                        pending_scheduled_prompts = Some(prompts);
                    } else if let Some(limit) = super::native::limit_read_goes_over(
                        state,
                        &body.source_stop_policy,
                        goes_over_now,
                        &source,
                        provider_conversation_ref.as_option(),
                    )
                    .await
                    {
                        goes_at_limit = true;
                        stopped_turn = Some(limit);
                    } else {
                        busy = Some(
                            source_busy_refusal(
                                state,
                                &source,
                                &inspection,
                                provider_conversation_ref.as_option(),
                            )
                            .await,
                        );
                    }
                } else if at_rest.never_ends_work()
                    && !goes_at_limit
                    && inspection.is_settled_on_error()
                {
                    // A change asked to wait for rest ends no work (#3902). A
                    // turn that settled on an error, its account's limit
                    // included, tells the Host nothing of what it left, so the
                    // session is a stop boundary whatever runs beside it. The
                    // records say whether a shell or a subagent still does.
                    busy = recorded_running_work(
                        state,
                        &source,
                        &inspection,
                        provider_conversation_ref.as_option(),
                    )
                    .await;
                }
                // A move into Chat that waits for rest ends no prompt its
                // Agent scheduled for later either, nor a wakeup it set
                // (#3902). Its Host holds the move while it shows that those
                // are all that is pending, which it does only after a turn
                // that ended normally: not after one that settled on an
                // error or stopped at its account's limit, nor in a session
                // that just resumed its conversation, as the one this very
                // change started for its terminal. There the records name
                // them, and where its login's reading named the limit the
                // Host's word still stands. The move then waits, and what
                // else the change chose goes ahead in the terminal, at a
                // limit at once and over unsent text, as without the move.
                // A person's change that asks for no wait goes into Chat as
                // before, and so does one that may not wait.
                // The same holds a move to another provider (#2857), which ends
                // those prompts and is told of them. At a limit none of them
                // runs: it goes, as its person's own press does. Text that
                // was not sent holds it there too.
                let moves_at_rest = target_provider.is_some() && at_rest.never_ends_work();
                if busy.is_none()
                    && moves_at_rest
                    && !inspection.is_exited_exact()
                    && inspection.holds_unsent_text()
                {
                    busy = Some(source_busy(AgentBusyReason::InputPending, None));
                }
                if busy.is_none()
                    && !inspection.is_exited_exact()
                    && !(moves_at_rest && goes_at_limit)
                    && at_rest::scheduled_prompts_hold_the_move(
                        at_rest.never_ends_work(),
                        &source,
                        body.target_interaction_profile,
                        target_provider.is_some(),
                        &effective_permission,
                    )
                {
                    let conversation = provider_conversation_ref.as_option();
                    busy = scheduled_work(state, &source, &inspection, conversation).await;
                }
                if let Some(refusal) = busy {
                    if replacing.is_some()
                        || !at_rest::waits_for(
                            at_rest,
                            &refusal,
                            &source,
                            body.target_interaction_profile,
                            target_provider.is_some(),
                            &effective_permission,
                        )
                    {
                        return Err(Box::pin(refuse_occupied_or(
                            state,
                            activation,
                            &source,
                            target_provider.as_ref(),
                            &target_execution_profile,
                            refusal,
                        ))
                        .await);
                    }
                    kept_busy = Some(refusal);
                }
                // The Host reports what a turn left only after one that ended
                // normally. Where it can't say, neither an idle hibernation
                // nor a restart that waits for scheduled prompts takes the
                // source while the records still name some. Such a restart
                // also takes none at a turn that settled on an error, which
                // it would clear before anyone saw it; a rest keeps the error
                // (#3928). Only an idle hibernation, which nobody asked for,
                // also waits for running work the records name.
                let observed_idle = matches!(
                    body.source_stop_policy,
                    AgentRuntimeSourceStopPolicyV1::PreserveObserved { .. }
                );
                if (observed_idle || activation.scheduled_work_holds())
                    && !goes_at_limit
                    && !inspection.is_exited_exact()
                {
                    if !observed_idle && inspection.is_settled_on_error() {
                        return Err(source_busy(AgentBusyReason::AttentionRequired, None));
                    }
                    refuse_recorded_work(
                        state,
                        &source,
                        provider_conversation_ref.as_option(),
                        inspection.created_unix_ms().filter(|_| observed_idle),
                    )
                    .await?;
                }
                if observed_idle {
                    let Ok(observed) = inspection.managed_stop_quiescence_fence() else {
                        return Err(source_busy_refusal(
                            state,
                            &source,
                            &inspection,
                            provider_conversation_ref.as_option(),
                        )
                        .await);
                    };
                    if !body.source_stop_policy.accepts_observation(
                        observed.runtime_revision(),
                        observed.observed_through_output_seq(),
                    ) {
                        return Err(source_busy(AgentBusyReason::ObservationChanged, None));
                    }
                }
                // The conversation check above admits no conversation only
                // where nothing was ever said: no turn, idle, nothing held.
                // A restart then starts the Agent fresh, which keeps nothing
                // of the session, so its Host must also say what else it
                // would lose (`fresh_start_refusal`). An ended session has
                // nothing left to lose, and its person chose to start over.
                if activation.wakes_after_stop() && provider_conversation_ref.as_option().is_none()
                {
                    if ended_conversation.is_none()
                        && let Some(reason) = inspection.fresh_start_refusal()
                    {
                        return Err(source_busy(reason, None));
                    }
                    restarts_fresh = true;
                }
                (
                    AgentRuntimeBindingAuthorityV1::NativeCli { authority },
                    provider_conversation_ref,
                    false,
                )
            }
            authority => {
                if body.only_if_ended && !source_already_stopped {
                    return Err(source_not_ended());
                }
                if let (Some(target_provider), AgentRuntimeBindingAuthorityV1::NativeCli { .. }) =
                    (&target_provider, &authority)
                {
                    let admitted = provider_move::admit_conversation(
                        state,
                        &source,
                        target_provider,
                        authority.provider_conversation_ref(),
                    );
                    if let Err(refused) = admitted.await {
                        return refused_target(activation, refused);
                    }
                }
                let mut in_place = false;
                if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &authority {
                    if !source_already_stopped {
                        // A Chat that takes a pick of its model and effort
                        // without a restart keeps running through it, busy
                        // or not.
                        in_place = !activation.defers_target()
                            && target_provider.is_none()
                            && body.source_stop_policy == AgentRuntimeSourceStopPolicyV1::Preserve
                            && source.changes_only_turn_settings_to(
                                body.target_interaction_profile,
                                &target_execution_profile,
                                &effective_launch,
                                &effective_permission,
                            )
                            && takes_turn_settings(state, &source, binding).await;
                        if !in_place
                            && (body.source_stop_policy.requires_idle()
                                || activation.stops_background_work())
                        {
                            // A stop may have begun before a backend restart.
                            // Check the provider itself before replacing its intent.
                            // A change that waited for rest takes only a Chat
                            // that runs: one that ended meanwhile stays ended
                            // (#3902).
                            let at_rest_now = activation == TargetActivation::AtRest;
                            if replacing.is_some() || at_rest_now {
                                require_running_chat(state, binding).await?;
                            }
                            match refuse_busy_structured_source(state, &source, binding).await {
                                // Nobody is there to hear that its stop found
                                // the Chat busy after all: a change that
                                // waited takes only a Chat whose provider
                                // says that it rests.
                                Ok(rests) if at_rest_now && !rests => {
                                    return Err("agent_runtime_transition_conflict".into());
                                }
                                Ok(_) => {}
                                Err(refusal) => {
                                    // A host that never says that its Chat
                                    // rests would keep the change until its
                                    // deadline: today's refusal instead.
                                    if replacing.is_none()
                                        && at_rest::waits_for(
                                            at_rest,
                                            &refusal,
                                            &source,
                                            body.target_interaction_profile,
                                            target_provider.is_some(),
                                            &effective_permission,
                                        )
                                        && shows_structured_rest(state, binding).await
                                    {
                                        kept_busy = Some(refusal);
                                    } else {
                                        return Err(Box::pin(refuse_occupied_or(
                                            state,
                                            activation,
                                            &source,
                                            target_provider.as_ref(),
                                            &target_execution_profile,
                                            refusal,
                                        ))
                                        .await);
                                    }
                                }
                            }
                        }
                    }
                    stopped_turn = chat_stopped_turn(state, binding).await;
                    rests_after_failure = stopped_turn.map(|reason| AgentRestAfterFailureV1 {
                        reason: Some(reason),
                    });
                }
                // As a terminal's: prompts scheduled for later hold a move to
                // another provider that waits for rest, but not at a limit.
                if kept_busy.is_none()
                    && !source_already_stopped
                    && target_provider.is_some()
                    && at_rest.never_ends_work()
                    && !stopped_turn.is_some_and(crate::limit_stop::is_limit)
                    && let Err(refusal) = refuse_recorded_work(
                        state,
                        &source,
                        authority.provider_conversation_ref(),
                        None,
                    )
                    .await
                {
                    if !at_rest.asked_to_wait() {
                        return Err(refusal);
                    }
                    kept_busy = Some(refusal);
                }
                // A Chat's host doesn't report scheduled prompts at all.
                if activation.scheduled_work_holds() && !source_already_stopped {
                    refuse_recorded_work(
                        state,
                        &source,
                        authority.provider_conversation_ref(),
                        None,
                    )
                    .await?;
                }
                let provider_conversation_ref = AgentProviderConversationPlanV1::from_option(
                    authority.provider_conversation_ref().map(str::to_owned),
                )
                .map_err(store_error)?;
                (authority, provider_conversation_ref, in_place)
            }
        };
        break (
            source,
            source_authority,
            source_already_stopped,
            source_boundary_ms,
            target_execution_profile,
            target_launch_selection,
            effective_launch,
            kind,
            provider_conversation_ref,
            pending_scheduled_prompts,
            in_place,
            stopped_turn,
            rests_after_failure,
            target_provider,
        );
    };
    // Hibernation can only wake the conversation it retained. A source that
    // never started one, such as a Run whose first turn never began, has
    // nothing to resume. Only a native restart that wakes after its stop may
    // start it fresh instead, as checked above; anything else names the
    // reason the idle observer already reports, refused as terminal:
    // retrying the same request cannot supply a conversation.
    if activation.defers_target()
        && provider_conversation_ref.as_option().is_none()
        && !restarts_fresh
    {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_provider_conversation_unavailable",
        ));
    }
    if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &source_authority
        && body.target_interaction_profile == AgentInteractionProfileV1::NativeCli
        && target_provider.is_none()
    {
        Box::pin(refuse_unread_handover(state, binding)).await?;
    }
    source_authority
        .validate_for_transition(&source, &provider_conversation_ref)
        .map_err(store_error)?;
    // Another provider starts a conversation of its own.
    let (target_provider_id, target_conversation) = match &target_provider {
        Some(provider) => (provider, AgentProviderConversationPlanV1::fresh()),
        None if idempotency_key.starts_with("handover-") => {
            let action = state
                .store
                .context_action(&source.agent_id)
                .await
                .map_err(store_error)?
                .filter(|a| {
                    a.key == idempotency_key
                        && a.revision == source.revision
                        && matches!(a.step, dure_app_sqlite::ContextStep::Ready(_))
                        && Some(a.conversation.as_str()) == provider_conversation_ref.as_option()
                });
            if action.is_none() {
                return Err("agent_runtime_transition_conflict".into());
            }
            (
                &source.provider_id,
                AgentProviderConversationPlanV1::fresh(),
            )
        }
        None => (&source.provider_id, provider_conversation_ref.clone()),
    };
    let target_checks = async {
        // Hibernation stops the source and records its conversation. A
        // closed provider has no launch plan to check until a wake is asked for.
        if activation == TargetActivation::Deferred
            && dure_provider_adapter::provider_shutdown_message(target_provider_id.as_str())
                .is_some()
        {
            return Ok(None);
        }
        if cloud {
            crate::managed_structured_runtime::cloud::preflight_resume(
                state,
                &source,
                provider_conversation_ref.as_option(),
            )
            .await?;
            return Ok(None);
        }
        preflight_transition_target(
            state,
            &source,
            target_provider_id,
            &target_execution_profile,
            AccountLookup::Registered,
            &effective_launch,
            kind,
            source_already_stopped,
            &target_conversation,
        )
        .await?;
        account_conversations::admit(
            state,
            &source,
            &target_execution_profile,
            &target_conversation,
            source_already_stopped,
            at_rest.shares_conversations(body),
        )
        .await?;
        // As a move's apply does (#2902): the launch also prepares the
        // account folder, and a refusal there after admission left the change
        // admitted, for recovery to finish by itself once the login worked
        // (#2662). The refusal names the check a start names (#2733). A
        // change in place starts nothing.
        Ok::<_, crate::BackendDispatchError>(if in_place {
            None
        } else {
            match state
                .credential_profiles
                .prepare_for_launch_with_detail(target_provider_id, &target_execution_profile)
                .await
            {
                Ok(prepared) => Some(Box::new(prepared)),
                Err(failure) => {
                    return Err(Box::pin(occupied_target_refusal(
                        state,
                        &source,
                        target_provider_id,
                        &target_execution_profile,
                        failure,
                    ))
                    .await);
                }
            }
        })
    };
    let prepared = match target_checks.await {
        Ok(prepared) => prepared,
        Err(refused) => return refused_target(activation, refused),
    };
    // Last, so that the person is asked only about a move that can follow, and
    // before one is kept: they are there now, not when their Agent rests.
    if let Some(provider) = &target_provider {
        let trusted = Box::pin(crate::folder_questions::moves::admit(
            state,
            &source,
            provider,
            &operation_id,
            body,
            if activation == TargetActivation::AtRest {
                crate::folder_questions::moves::Asks::Nobody
            } else {
                crate::folder_questions::moves::Asks::ThePerson(at_rest.wait())
            },
        ));
        if let Err(refused) = trusted.await {
            return refused_target(activation, refused);
        }
    }
    // The person must not read "when it rests" for a change that could never
    // apply, so the busy answer waited for the checks above (#3902).
    if let Some(refusal) = kept_busy {
        return Ok(AdmissionOutcome::Kept(Box::new(at_rest::KeptSource {
            choice: at_rest::kept_choice(
                &source,
                target_provider.as_ref(),
                body.target_interaction_profile,
                &target_execution_profile,
                &effective_launch,
            ),
            source,
            refusal,
        })));
    }
    crate::agent_runtime_checkout::ensure(state, &source, &source_authority).await?;
    let requested_at_ms = clock_at_least(
        replacing
            .as_ref()
            .map_or(source_boundary_ms, |old| old.updated_at_ms),
    )?;
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        operation_id,
        idempotency_key,
        source,
        source_authority,
        source_stop_policy: body.source_stop_policy,
        provider_conversation_ref,
        target_interaction_profile: body.target_interaction_profile,
        target_execution_profile,
        target_launch_selection,
        workspace_move: None,
        pending_scheduled_prompts,
        continues_turn_stopped_by: None,
        requested_at_ms,
        target_provider_id: target_provider,
    }
    .continuing_turn_stopped_by(if activation.defers_target() {
        None
    } else {
        stopped_turn
    })
    .going_on_with_another_model(at_rest.goes_on());
    // Boxed, as it reads the conversation: every apply holds this frame.
    let intent = super::session_settings::with_recorded_chat_selection(state, intent).await;
    if let Some(target) = &manual_override_target {
        if !crate::project_accounts::verify_manual_move_override(
            state,
            &intent.source.agent_id,
            target,
            manual_override,
            true,
        )
        .await?
        {
            return Err(crate::BackendDispatchError::terminal(
                dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
            ));
        }
        if let Some(used) = used_override {
            *used = true;
        }
    }
    if in_place {
        return commit_in_place(state, &intent, at_rest.mark()).await;
    }
    let start_folder = Box::pin(async {
        match runtime_workspace(state, &intent.source).await {
            Ok((_, root)) => crate::conversation_folder::for_restart(state, &intent, &root).await,
            Err(_) => None,
        }
    })
    .await;
    if let Some(current) = replacing {
        return replacement::supersede(
            state,
            &current,
            intent,
            prepared,
            at_rest.mark(),
            start_folder.as_deref(),
        )
        .await;
    }
    let (deferred, ends_at_rest, failure) = match activation {
        TargetActivation::Immediate | TargetActivation::Recovery | TargetActivation::AtRest => {
            (None, at_rest.mark(), None)
        }
        TargetActivation::Deferred => (
            Some(dure_app::AgentRuntimeDeferredTargetV1::Waiting),
            None,
            rests_after_failure,
        ),
        TargetActivation::OnNextStart => (
            Some(dure_app::AgentRuntimeDeferredTargetV1::Waiting),
            None,
            None,
        ),
        TargetActivation::WakeAfterStop { .. } | TargetActivation::WakeEnded => (
            Some(dure_app::AgentRuntimeDeferredTargetV1::WakeAfterStop),
            None,
            None,
        ),
    };
    let admitted = state
        .store
        .admit_agent_runtime_transition_with_start_folder(
            &intent,
            deferred,
            ends_at_rest,
            failure,
            start_folder.as_deref(),
        )
        .await
        .map_err(store_error)?;
    Ok(AdmissionOutcome::Transition(Box::new(admitted), prepared))
}

/// Convert a target login launch failure into its wire refusal, enriching
/// occupied-folder conflicts (`credential_overlay_wrong_type` /
/// `credential_overlay_wrong_target`) with the next usable account that has
/// room (`details.alternative`) via the single backend owner
/// `provider_recovery_api::suggested` (#3530).
async fn occupied_target_refusal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target_provider_id: &ProviderIdV1,
    target_execution_profile: &AgentExecutionProfileV1,
    failure: crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> crate::BackendDispatchError {
    let own_entries =
        crate::runtime_login_failures::is_own_entries_check(failure.detail.as_deref());
    let mut refused = crate::BackendDispatchError::from(failure);
    if !own_entries || target_provider_id != &source.provider_id {
        return refused;
    }
    let excluded_target = target_execution_profile.reference_id();
    let candidate = crate::provider_recovery_api::suggested(state, &source.agent_id)
        .await
        .filter(|profile| Some(profile.reference_id.as_str()) != excluded_target);
    if let Some(profile) = candidate {
        let mut details = refused
            .details
            .take()
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(map) = details.as_object_mut() {
            map.insert(
                "alternative".into(),
                serde_json::Value::String(profile.reference_id),
            );
        }
        refused = refused.with_details(details);
    }
    refused
}

/// What a refusal by a check of the target comes to. Its source rests and its
/// target can't be used: a change that waited ends with why instead of trying
/// again at every rest (#3902). A check that could not be made says nothing of
/// the target, and is the refusal it is for any other request.
fn refused_target(
    activation: TargetActivation,
    refused: crate::BackendDispatchError,
) -> Result<AdmissionOutcome, crate::BackendDispatchError> {
    if activation == TargetActivation::AtRest && at_rest::refuses_target(&refused) {
        return Ok(AdmissionOutcome::TargetRefused(Box::new(refused)));
    }
    Err(refused)
}

/// Before refusing a person's switch to another login as busy, check whether
/// the target account folder already holds conflicting own entries where Dure
/// links shared provider state (`credential_overlay_wrong_type` or
/// `credential_overlay_wrong_target`). Read-only; any other check failure
/// (missing, unreadable, stale, etc.) keeps the busy refusal so unknown status
/// never blocks early (#3530). Skipped for deferred/hibernation activations and
/// `TargetActivation::AtRest`, whose reader inspects the busy reason directly.
///
/// Callers box it: held in place, its folder check would add to the stack of
/// every admission, and the deepest one overflowed a 2 MiB thread.
async fn refuse_occupied_or(
    state: &ServiceState,
    activation: TargetActivation,
    source: &AgentRuntimeSelectionV1,
    target_provider: Option<&ProviderIdV1>,
    target_execution_profile: &AgentExecutionProfileV1,
    busy: crate::BackendDispatchError,
) -> crate::BackendDispatchError {
    if busy.code != SOURCE_BUSY_CODE
        || activation.defers_target()
        || activation == TargetActivation::AtRest
    {
        return busy;
    }
    let target_provider_id = target_provider.unwrap_or(&source.provider_id);
    let keeps_source_login = target_provider_id == &source.provider_id
        && (*target_execution_profile == source.execution_profile
            || source
                .execution_profile
                .unclaimed_reference_id()
                .is_some_and(|own| target_execution_profile.reference_id() == Some(own)));
    if keeps_source_login {
        return busy;
    }
    if !matches!(
        target_execution_profile,
        AgentExecutionProfileV1::CredentialReference { .. }
    ) {
        return busy;
    }
    if let Err(failure) = state
        .credential_profiles
        .check_launch_links(target_provider_id, target_execution_profile)
        .await
        && crate::runtime_login_failures::is_own_entries_check(failure.detail.as_deref())
    {
        return occupied_target_refusal(
            state,
            source,
            target_provider_id,
            target_execution_profile,
            failure,
        )
        .await;
    }
    busy
}

/// Whether `binding`'s live runtime takes a pick of its model and effort
/// with its next turn.
async fn takes_turn_settings(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    binding: &dure_app::AgentInteractionBindingV1,
) -> bool {
    let Some(runtime) = state.structured_runtimes.resolve(&source.provider_id) else {
        return false;
    };
    runtime.takes_turn_settings(binding).await.unwrap_or(false)
}

/// Commits a Chat's pick of its model and effort in place, then has its live
/// runtime run it (#2718). Nothing stops: the next turn runs the pick, and a
/// turn that runs now keeps what it started with or changes over at its
/// provider's next step, as the provider has it. A runtime that ended
/// meanwhile runs the committed selection when it starts.
async fn commit_in_place(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
    ends_at_rest: Option<&dure_app::AgentRuntimeAtRestEndV1>,
) -> Result<AdmissionOutcome, crate::BackendDispatchError> {
    let committed = match ends_at_rest {
        Some(end) => {
            dure_app::AgentRuntimeAtRestStore::commit_agent_runtime_transition_in_place_ending_at_rest(
                &*state.store,
                intent,
                end,
            )
            .await
        }
        None => {
            state
                .store
                .commit_agent_runtime_transition_in_place(intent)
                .await
        }
    }
    .map_err(store_error)?;
    let target = committed
        .intent
        .target_selection_at(committed.updated_at_ms)
        .map_err(store_error)?;
    if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &committed.intent.source_authority
        && let Some(runtime) = state.structured_runtimes.resolve(&target.provider_id)
    {
        let settings = crate::provider_turn_settings::ProviderTurnSettings::new(
            target.permission_mode.clone(),
            target.model.clone(),
            target.effort.clone(),
        );
        // A runtime that ended meanwhile starts with the committed selection.
        // A Claude session that runs on without the pick is told again when
        // its next turn starts.
        if !runtime
            .take_turn_settings(binding, &settings)
            .await
            .unwrap_or(false)
        {
            tracing::warn!(
                agent_id = %target.agent_id,
                "a committed pick of a Chat's model and effort did not reach its live runtime"
            );
        }
    }
    Box::pin(super::successor_prompt::tell_changed_in_place(
        state, &committed,
    ))
    .await;
    crate::agent_runtime_changes::announce(state, &target.agent_id).await;
    Ok(AdmissionOutcome::Transition(Box::new(committed), None))
}

/// The conversation an ended native source starts again on, recorded on its
/// binding. What the Host or the binding names is the source's conversation,
/// so a request that says otherwise is refused: starting over never drops a
/// conversation the backend knows. The binding takes what only the Host named,
/// so the client reads it back and can go on with it. One only the client knew
/// must not be another Agent's.
async fn admit_ended_conversation(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
    ended: &deferred::EndedConversationV1,
) -> Result<
    (
        dure_app::AgentCheckpointBindingAuthorityV1,
        AgentProviderConversationPlanV1,
    ),
    crate::BackendDispatchError,
> {
    if inspection.provider_id != source.provider_id.as_str() {
        return Err(SourceObservationFailure::NativeAuthorityStale.admission_error());
    }
    let known = native_source_conversation(&authority, inspection);
    if known.is_some() && known != ended.id {
        record_native_provider_conversation(state, authority, inspection)
            .await
            .map_err(store_error)?;
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_provider_conversation_stale",
        ));
    }
    let Some(conversation) = &ended.id else {
        return Ok((authority, AgentProviderConversationPlanV1::fresh()));
    };
    if known.is_none()
        && crate::agent_runtime_conversation_lookup::agents_on(
            state,
            &source.provider_id,
            conversation,
        )
        .await?
        .iter()
        .any(|holder| holder.agent_id != source.agent_id)
    {
        return Err(crate::BackendDispatchError::terminal(
            "agent_runtime_transition_conflict",
        ));
    }
    let plan = AgentProviderConversationPlanV1::from_option(Some(conversation.clone()))
        .map_err(store_error)?;
    let authority = record_native_provider_conversation_id(state, authority, conversation)
        .await
        .map_err(store_error)?;
    Ok((authority, plan))
}

/// The source may still run. Nothing was stopped, and the same request can
/// only be answered differently once it has ended.
fn source_not_ended() -> crate::BackendDispatchError {
    crate::BackendDispatchError::terminal("agent_runtime_source_not_ended")
}

/// Both resume and a new login must keep the admitted mode, launch and stop policy.
fn match_admitted_settings(
    transition: &AgentRuntimeTransitionRecordV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
) -> Result<(), String> {
    let intent = &transition.intent;
    if intent.workspace_move.is_some()
        || body
            .expected_source_revision
            .is_some_and(|revision| revision != intent.source.revision)
        || body.target_interaction_profile != intent.target_interaction_profile
        || body.source_stop_policy != intent.source_stop_policy
        || !asks_admitted_launch(body, intent)
        || !names_target_provider(body, intent)
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    Ok(())
}

/// Whether the launch `body` asks for is the one `intent` was admitted
/// with: what it names matches, and a mode it leaves out is the source's, or
/// for a move to another provider (#2857) the one the move picked for it.
fn asks_admitted_launch(
    body: &AgentRuntimeTransitionApplyBodyV1,
    intent: &AgentRuntimeTransitionIntentV1,
) -> bool {
    body.target_launch_selection.as_ref().is_none_or(|launch| {
        let target = intent.effective_launch_selection();
        launch.model == target.model
            && launch.effort == target.effort
            && match &launch.permission_mode {
                Some(mode) => mode == &intent.effective_permission_mode(),
                None => {
                    intent.moves_provider()
                        || intent.source.permission_mode == intent.effective_permission_mode()
                }
            }
    })
}

/// A retry names the provider its admitted change moves to, or none when it
/// moves none.
fn names_target_provider(
    body: &AgentRuntimeTransitionApplyBodyV1,
    intent: &AgentRuntimeTransitionIntentV1,
) -> bool {
    body.provider_move_from(&intent.source.provider_id) == intent.target_provider_id.as_ref()
}

fn cloud_move_refusal() -> crate::BackendDispatchError {
    crate::BackendDispatchError::terminal("cloud_runtime_unsupported")
        .with_message("This cloud agent needs its original runtime and login.")
}

pub(super) async fn require_local(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<(), crate::BackendDispatchError> {
    if state
        .store
        .agent_runs_in_cloud(agent)
        .await
        .map_err(store_error)?
    {
        return Err(cloud_move_refusal());
    }
    Ok(())
}

/// `provider_conversation_ref` is the conversation the target resumes, and
/// `target_provider` the provider that runs it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn preflight_transition_target(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    target_provider: &ProviderIdV1,
    target_execution_profile: &AgentExecutionProfileV1,
    lookup: AccountLookup,
    effective_launch: &AgentRuntimeLaunchSelectionV1,
    kind: TransitionKind,
    source_already_stopped: bool,
    provider_conversation_ref: &AgentProviderConversationPlanV1,
) -> Result<(), crate::BackendDispatchError> {
    let effective_permission = effective_launch
        .permission_mode
        .as_ref()
        .unwrap_or(&source.permission_mode);
    let profiles = &state.credential_profiles;
    match lookup {
        AccountLookup::Registered => {
            profiles
                .resolve(target_provider, target_execution_profile)
                .await
        }
        AccountLookup::Bound => {
            profiles
                .resolve_bound(target_provider, target_execution_profile)
                .await
        }
    }
    .map_err(|error| crate::BackendDispatchError::from(error.code().to_string()))?;
    match runtime_workspace(state, source).await.map_err(String::from) {
        Ok(_) => {}
        // A target start, terminal or chat, restores a checkout the schedule
        // removed.
        Err(error)
            if super::is_workspace_unavailable(&error)
                && crate::schedule_runtime::lifecycle::checkout_restorable(
                    state,
                    &source.agent_id,
                )
                .await => {}
        Err(error) => return Err(crate::BackendDispatchError::from(error)),
    }
    match kind {
        TransitionKind::StructuredTarget => {
            state
                .structured_runtimes
                .new_session_availability(target_provider)
                .map_err(crate::structured_provider_runtime_error)?;
            let plan = state
                .agent_providers
                .structured_session_plan(dure_app::AgentProviderStructuredSessionRequestV1 {
                    provider_id: target_provider,
                    execution_profile: target_execution_profile,
                    permission_mode: effective_permission,
                    model: effective_launch.model.as_ref(),
                    effort: effective_launch.effort.as_ref(),
                    has_setup_command: false,
                    provider_conversation_ref,
                })
                .map_err(|error| {
                    crate::BackendDispatchError::from(error.code.as_str().to_owned())
                })?;
            if plan.is_none() {
                return Err("agent_runtime_structured_profile_unavailable".into());
            }
        }
        TransitionKind::NativeTarget => {
            if !source_already_stopped
                && source.interaction_profile == AgentInteractionProfileV1::StructuredProtocol
                && state
                    .structured_runtimes
                    .resolve(&source.provider_id)
                    .is_none()
            {
                return Err("agent_runtime_structured_profile_unavailable".into());
            }
            native::preflight_target(
                state,
                target_provider,
                effective_launch,
                effective_permission,
                provider_conversation_ref.as_option(),
            )
            .map_err(crate::BackendDispatchError::from)?;
        }
    }
    Ok(())
}

pub(super) async fn validate_replay(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
    operation_id: &OperationIdV1,
) -> Result<(), String> {
    transition.validate().map_err(store_error)?;
    let (revision_matches, operation_matches) =
        validate_replay_source_fences(state, transition, body).await?;
    if !revision_matches {
        return Err("agent_runtime_transition_conflict".into());
    }
    let execution_matches = body.target_execution_profile.as_ref().map_or_else(
        || keeps_login(&transition.intent),
        |target| transition.intent.target_execution_profile == *target,
    );
    if !operation_matches
        || transition.intent.operation_id != *operation_id
        || transition.intent.source.agent_id != body.agent_id
        || transition.intent.target_interaction_profile != body.target_interaction_profile
        || (transition.predecessor_operation_id.is_none()
            && transition.intent.source_stop_policy != body.source_stop_policy)
        || !execution_matches
        || !names_target_provider(body, &transition.intent)
        // A move stores the launch it picked (#2857), which its request asks
        // for only in part. One into Chat that names none stores the one the
        // conversation last ran on (#1925).
        || if transition.intent.moves_provider() {
            !asks_admitted_launch(body, &transition.intent)
        } else if body.target_launch_selection.is_none()
            && super::session_settings::enters_chat(&transition.intent)
        {
            false
        } else {
            transition.intent.target_launch_selection != body.target_launch_selection
        }
    {
        return Err("agent_runtime_transition_idempotency_conflict".into());
    }
    Ok(())
}

/// Whether `intent` starts on its source's own login, with the generation it was
/// given where the source knew none (`with_generation`).
fn keeps_login(intent: &AgentRuntimeTransitionIntentV1) -> bool {
    let source = &intent.source.execution_profile;
    intent.target_execution_profile == *source
        || matches!(
            source,
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: None,
                ..
            }
        ) && !intent.moves_account()
}

async fn validate_replay_source_fences(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
) -> Result<(bool, bool), String> {
    let direct_revision = body
        .expected_source_revision
        .is_none_or(|revision| revision == transition.intent.source.revision);
    let direct_operation = body
        .expected_operation_id
        .as_ref()
        .is_none_or(|expected| transition.predecessor_operation_id.as_ref() == Some(expected));
    if direct_revision && direct_operation {
        return Ok((true, true));
    }
    // A Preserve apply that converged a completed Hmux successor immediately
    // before admitting `transition` carries the pre-convergence source
    // revision (and, for RepairRequired recovery, the superseded operation ID).
    if body.source_stop_policy != AgentRuntimeSourceStopPolicyV1::Preserve
        || transition.predecessor_operation_id.is_some()
    {
        return Ok((direct_revision, direct_operation));
    }
    let Some(rehost_op) = transition.intent.source.selected_by_operation_id.as_ref() else {
        return Ok((direct_revision, direct_operation));
    };
    if let Some(expected_op) = body.expected_operation_id.as_ref() {
        let Some(prior) = state
            .store
            .agent_runtime_transition(expected_op)
            .await
            .map_err(store_error)?
        else {
            return Ok((direct_revision, false));
        };
        let superseded_by_rehost = prior.intent.source.agent_id == body.agent_id
            && prior.state == AgentRuntimeTransitionStateV1::Superseded
            && prior.superseded_by_operation_id.as_ref() == Some(rehost_op)
            && prior.intent.source.revision.checked_add(1)
                == Some(transition.intent.source.revision);
        if superseded_by_rehost {
            let revision_matches = body
                .expected_source_revision
                .is_none_or(|revision| revision == prior.intent.source.revision);
            return Ok((revision_matches, true));
        }
        return Ok((direct_revision, false));
    }
    let converged_revision = body
        .expected_source_revision
        .is_some_and(|revision| revision.checked_add(1) == Some(transition.intent.source.revision));
    if converged_revision
        && transition.intent.source.interaction_profile == AgentInteractionProfileV1::NativeCli
    {
        let receipt = state
            .store
            .agent_runtime_native_rehost_receipt(&body.agent_id)
            .await
            .map_err(store_error)?;
        let rehost_matches = receipt.as_ref().is_some_and(|receipt| {
            receipt.operation_id == *rehost_op
                && receipt.selection_revision == transition.intent.source.revision
        });
        let rehost_superseded_later = receipt
            .as_ref()
            .is_some_and(|receipt| receipt.selection_revision > transition.intent.source.revision)
            && state
                .store
                .agent_runtime_transition(rehost_op)
                .await
                .map_err(store_error)?
                .is_none();
        if rehost_matches || rehost_superseded_later {
            return Ok((true, true));
        }
    }
    Ok((direct_revision, direct_operation))
}

/// Why a Chat conversation's last turn stopped, as its timeline keeps it
/// until a later turn: also while its runtime is stopped. A store that cannot
/// say gives nothing, so the switch goes on untold: its receipt names no
/// continued turn, and the failed turn keeps its actions.
async fn chat_stopped_turn(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Option<dure_app::AgentTurnFailureReasonV1> {
    match crate::agent_conversation_outcome::read_tail(&state.store, binding, 1).await {
        Ok(page) => page?.latest_failure.map(|failure| failure.reason),
        Err(_) => {
            crate::backend_log::record(crate::backend_log::event::move_context_not_read(
                crate::backend_log::event::MoveReadStep::StoppedTurn,
                crate::backend_log::event::AgentId::of(&binding.agent_id),
                None,
                None,
            ));
            None
        }
    }
}

/// A Chat whose provider has not read the handover of its move yet has it in
/// the Chat alone (#2857): a terminal would start knowing nothing of the work.
async fn refuse_unread_handover(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Result<(), crate::BackendDispatchError> {
    use dure_app::AgentTimelineStore as _;
    let session = &binding.interaction_session_id;
    let unread = state.store.unread_handovers(session, "").await;
    if unread.map_err(store_error)?.is_empty() {
        return Ok(());
    }
    let provider = dure_app::provider_display_name(binding.provider_id.as_str());
    Err(
        crate::BackendDispatchError::terminal("agent_runtime_provider_conversation_unavailable")
            .with_message(&format!(
                "{provider} hasn't been told of the earlier work yet. Send the agent a message, \
                 then switch"
            )),
    )
}
