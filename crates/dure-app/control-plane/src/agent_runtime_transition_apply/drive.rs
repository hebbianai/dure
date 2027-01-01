use super::*;
use crate::agent_runtime_stop_boundary::log_kept;
use dure_app::{
    AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL, AgentGoalStore, AgentLastStartV1, AgentStartCauseV1,
};

/// Drives what a journal holds. `cause` is what starts the Agent (#3249): None
/// for a caller that finishes a change without knowing who asked for it.
pub(crate) async fn drive_locked(
    state: &ServiceState,
    transition: AgentRuntimeTransitionRecordV1,
    cause: Option<AgentStartCauseV1>,
) -> Result<TransitionDriveOutcome, String> {
    drive_prepared(state, transition, None, cause)
        .await
        .map_err(|error| match error {
            DriveError::FirstSetup(error) => error.code,
            DriveError::Failed(error) => error,
            // As it answered before: the registry's code.
            DriveError::Login(failure) => failure.error.code().to_string(),
        })
}

/// What stopped a drive: a failure in the backend's own words, or the
/// target login its preparation refused, kept whole so that a request which
/// drives an admitted change says which check it waits on (#2662).
pub(super) enum DriveError {
    FirstSetup(Box<crate::BackendDispatchError>),
    Failed(String),
    Login(Box<crate::provider_credential_profile::ProviderCredentialLaunchFailureV1>),
}

impl From<String> for DriveError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<&str> for DriveError {
    fn from(error: &str) -> Self {
        Self::Failed(error.to_string())
    }
}

/// A login refused while an admitted change waits on it answers with the
/// registry's code alone, as before, and the check from the closed list as
/// `pendingCheck`. `reasonCheck` stays on a refusal before admission, which
/// clients read as one that changed nothing; this change is under way and
/// finishes by itself once the check passes (#2662).
impl From<DriveError> for crate::BackendDispatchError {
    fn from(error: DriveError) -> Self {
        match error {
            DriveError::FirstSetup(error) => *error,
            DriveError::Failed(error) => error.into(),
            DriveError::Login(failure) => {
                let refused = Self::from(failure.error.code());
                match crate::runtime_login_failures::preparation_check(failure.detail.as_deref()) {
                    Some(check) => {
                        refused.with_details(serde_json::json!({ "pendingCheck": check }))
                    }
                    None => refused,
                }
            }
        }
    }
}

/// `drive_locked` for a transition whose caller prepared its target login
/// before admitting it, so that a login its launch refuses was refused with
/// nothing journaled (#2662). Without one, the login is prepared before the
/// stop. `cause` is what starts the Agent, kept once its target is the
/// Agent's runtime (#3249).
pub(super) async fn drive_prepared(
    state: &ServiceState,
    transition: AgentRuntimeTransitionRecordV1,
    prepared_profile: Option<PreparedProviderCredentialLaunchV1>,
    cause: Option<AgentStartCauseV1>,
) -> Result<TransitionDriveOutcome, DriveError> {
    drive_prepared_with_repeat(state, transition, prepared_profile, cause, None).await
}

/// [`drive_prepared`] for automatic idle rest retries. When `repeat_retained_reason`
/// matches the `SourceRetained` reason of the just-admitted stop, that admitted
/// row is discarded instead of adding another `source_retained` journal row and
/// duplicate `source_kept` log entry.
pub(super) async fn drive_prepared_with_repeat(
    state: &ServiceState,
    mut transition: AgentRuntimeTransitionRecordV1,
    mut prepared_profile: Option<PreparedProviderCredentialLaunchV1>,
    cause: Option<AgentStartCauseV1>,
    repeat_retained_reason: Option<&str>,
) -> Result<TransitionDriveOutcome, DriveError> {
    let agent_id = transition.intent.source.agent_id.clone();
    // A previous backend may have admitted this change before it could
    // check first setup. Recheck before replay can stop the source.
    let intent = &transition.intent;
    if prepared_profile.is_none()
        && transition.state == AgentRuntimeTransitionStateV1::Admitted
        && let Some(error) = state
            .first_setup_on_resume(intent, false)
            .await
            .map_err(store_error)?
    {
        return Err(DriveError::FirstSetup(Box::new(error)));
    }
    // The stop or wake the target launched after, when launched here.
    let mut launched_at_ms = None;

    loop {
        transition = match transition.state {
            AgentRuntimeTransitionStateV1::Admitted => {
                let prepared = match prepared_profile.take() {
                    Some(prepared) => prepared,
                    None => prepare_target(state, &transition.intent)
                        .await
                        .map_err(|failure| DriveError::Login(Box::new(failure)))?,
                };
                let ready = match native::keep_from_background(state, &transition).await {
                    Ok(()) => native::hand_off_before_stop(state, &transition, &prepared).await,
                    Err(kept) => Err(kept),
                };
                let stopped = match ready {
                    // Boxed, as the notice below: a step's own state would make
                    // every caller's future that much larger (#4681).
                    Ok(()) => Box::pin(stop_source(state, &transition)).await,
                    Err(kept) => Err(kept),
                };
                prepared_profile = Some(prepared);
                let retain = match stopped {
                    Ok(stopped) => Ok(stopped),
                    Err(SourceStopFailure::SourceRetained(reason)) => {
                        if repeat_retained_reason == Some(reason.as_str())
                            && matches!(
                                state
                                    .store
                                    .discard_admitted_agent_runtime_transition(
                                        &transition.intent.operation_id,
                                        transition.journal_revision,
                                    )
                                    .await,
                                Ok(true)
                            )
                        {
                            return Ok(TransitionDriveOutcome::SourceRetained(RetainedReason {
                                code: Some(reason),
                                login: None,
                            }));
                        }
                        log_kept(&agent_id, &transition.intent.operation_id, &reason);
                        Err(AgentRuntimeTransitionAdvanceV1::source_retained(Some(
                            &reason,
                        )))
                    }
                    Err(SourceStopFailure::SourceRetainedFor { reason, login }) => Err(
                        AgentRuntimeTransitionAdvanceV1::source_retained_for(&reason, login),
                    ),
                    Err(SourceStopFailure::Failed(error)) => return Err(error.into()),
                };
                match retain {
                    Ok(stopped) => stopped,
                    Err(retain) => {
                        // The journal keeps why, and for which login, and
                        // this answer says what it keeps, so a replay answers
                        // the same (#2662).
                        let kept = advance(state, &transition, retain).await?;
                        return Ok(TransitionDriveOutcome::SourceRetained(RetainedReason::of(
                            &kept,
                        )));
                    }
                }
            }
            AgentRuntimeTransitionStateV1::SourceRetained => {
                return Ok(TransitionDriveOutcome::SourceRetained(RetainedReason::of(
                    &transition,
                )));
            }
            AgentRuntimeTransitionStateV1::SourceStopped => {
                if Box::pin(held_wake::already_continued(state, &transition)).await? {
                    return Ok(TransitionDriveOutcome::Superseded);
                }
                let target = held_wake::watch(
                    state,
                    &transition,
                    Box::pin(async {
                        Box::pin(left_work::keep_restart(state, &transition))
                            .await
                            .map_err(TargetStartFailure::retryable)?;
                        if !transition.permits_target_effects() {
                            return Ok(None);
                        }
                        launched_at_ms = Some(transition.updated_at_ms);
                        start_target(state, &transition, prepared_profile.take())
                            .await
                            .map(Some)
                    }),
                )
                .await;
                match target {
                    Ok(None) => return Ok(TransitionDriveOutcome::Deferred),
                    Ok(Some(started)) => started,
                    Err(TargetStartFailure::RepairRequired {
                        failure,
                        replacement_authority,
                        replacement_workspace,
                    }) => {
                        let parked = advance(
                            state,
                            &transition,
                            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                                replacement_workspace: replacement_workspace
                                    .map(|workspace| *workspace),
                                failure: failure.clone(),
                                replacement_authority: replacement_authority.clone(),
                            },
                        )
                        .await?;
                        held_wake::clear(state, &transition);
                        // A synchronous wake may have no input waiting.
                        // The incomplete scan skips parked transitions.
                        if replacement::can_retry_parked_chat(&parked) {
                            crate::agent_runtime_recovery::request_stable(state, &agent_id).await;
                        }
                        return Ok(TransitionDriveOutcome::RepairRequired);
                    }
                    Err(TargetStartFailure::Retryable(error)) => return Err(error.into()),
                }
            }
            AgentRuntimeTransitionStateV1::RepairRequired => {
                project_move::cleanup_rejected_target(state, &transition).await?;
                transition
                    .target_failure
                    .as_ref()
                    .ok_or_else(|| "agent_runtime_transition_store_failed".to_string())?;
                return Ok(TransitionDriveOutcome::RepairRequired);
            }
            AgentRuntimeTransitionStateV1::TargetStarted => {
                if let Err(code) =
                    super::project_move::verify_target_project(state, &transition.intent).await
                {
                    return reject_workspace_target(state, &transition, code)
                        .await
                        .map_err(Into::into);
                }
                let moves_provider = transition.intent.moves_provider();
                let owes_handover = moves_provider
                    && transition.intent.target_interaction_profile
                        == AgentInteractionProfileV1::NativeCli;
                if moves_provider && !owes_handover {
                    // A Chat's handover waits in its queue, which runs nothing
                    // before the commit: a backend that ends right after it
                    // still hands over. After the commit it is told again,
                    // which adds nothing unless this could not queue it.
                    Box::pin(super::successor_prompt::tell_moved_target(
                        state,
                        &transition,
                    ))
                    .await;
                }
                let attempt = super::native::target_attempt_operation_id(&transition);
                if owes_handover {
                    super::schedule_notice::begin(state, attempt).await;
                }
                let advanced = advance_transition(
                    state,
                    &transition,
                    AgentRuntimeTransitionAdvanceV1::Committed,
                )
                .await;
                if owes_handover && advanced.is_err() {
                    super::schedule_notice::left(state, attempt);
                }
                match advanced {
                    Ok(committed) => {
                        if committed.intent.target_interaction_profile
                            == AgentInteractionProfileV1::NativeCli
                            && committed.intent.source.interaction_profile
                                != AgentInteractionProfileV1::NativeCli
                            && state
                                .store
                                .agent_goal(&agent_id)
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|goal| {
                                    goal.detail.as_deref()
                                        == Some(AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL)
                                })
                        {
                            let _ = state
                                .agent_conversations
                                .publish_goal_change(&agent_id)
                                .await;
                        }
                        if let (Some(cause), Some(target)) = (cause, &committed.target_authority) {
                            crate::agent_last_start::note(
                                &state.store,
                                AgentLastStartV1 {
                                    agent_id: agent_id.clone(),
                                    runtime_ref: target.runtime_ref(),
                                    cause,
                                    // When the journal saw the target start.
                                    started_at_ms: transition.updated_at_ms,
                                },
                            );
                        }
                        Box::pin(super::successor_prompt::tell_committed_target(
                            state,
                            &committed,
                            launched_at_ms.unwrap_or(transition.updated_at_ms),
                            None,
                        ))
                        .await;
                        committed
                    }
                    Err(AdvanceError::Store(error))
                        if transition.intent.workspace_move.is_some()
                            && matches!(
                                error,
                                DomainStoreErrorV1::IdentityConflict { .. }
                                    | DomainStoreErrorV1::IdempotencyConflict { .. }
                                    | DomainStoreErrorV1::RevisionConflict { .. }
                            ) =>
                    {
                        return reject_workspace_target(state, &transition, store_error(error))
                            .await
                            .map_err(Into::into);
                    }
                    Err(AdvanceError::Store(error))
                        if transition.intent.workspace_move.is_none()
                            && is_deterministic_commit_refusal(&error) =>
                    {
                        return reject_uncommitted_target(state, &transition, COMMIT_REFUSED_CODE)
                            .await
                            .map_err(Into::into);
                    }
                    Err(error) => return Err(error.into_code().into()),
                }
            }

            AgentRuntimeTransitionStateV1::Committed => {
                let selection = state
                    .store
                    .agent_runtime_selection(&agent_id)
                    .await
                    .map_err(store_error)?
                    .ok_or_else(|| "agent_runtime_selection_unavailable".to_string())?;
                let expected = transition
                    .intent
                    .target_selection_at(transition.updated_at_ms)
                    .map_err(store_error)?;
                if selection != expected {
                    return Err("agent_runtime_transition_commit_stale".into());
                }
                let authority = transition
                    .target_authority
                    .as_ref()
                    .ok_or_else(|| "agent_runtime_transition_commit_stale".to_string())?;
                return transition_receipt(state, &selection, authority, &transition)
                    .await
                    .map(Box::new)
                    .map(TransitionDriveOutcome::Committed)
                    .map_err(Into::into);
            }
            AgentRuntimeTransitionStateV1::Superseded => {
                return Ok(TransitionDriveOutcome::Superseded);
            }
        };
    }
}

async fn reject_workspace_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    code: String,
) -> Result<TransitionDriveOutcome, String> {
    let rejected = advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::RepairRequired {
            replacement_workspace: transition.target_workspace.clone(),
            failure: AgentRuntimeTargetFailureV1 {
                kind: AgentRuntimeTargetFailureKindV1::TargetInvalid,
                provider_code: code,
                check: None,
            },
            replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                authority: transition
                    .target_authority
                    .clone()
                    .map(AgentRuntimeReplacementAuthorityV1)
                    .map(Box::new),
            },
        },
    )
    .await?;
    project_move::cleanup_rejected_target(state, &rejected).await?;
    Ok(TransitionDriveOutcome::RepairRequired)
}

async fn start_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    prepared: Option<PreparedProviderCredentialLaunchV1>,
) -> Result<AgentRuntimeTransitionRecordV1, TargetStartFailure> {
    let intent = &transition.intent;
    let source = &intent.source;
    let provider = intent.target_provider_id();
    let login = &intent.target_execution_profile;
    let mode = intent.target_interaction_profile;
    let waking = transition.deferred_target.is_some();
    let profile = match prepared {
        Some(profile) => profile,
        None if state
            .store
            .agent_runs_in_cloud(&source.agent_id)
            .await
            .map_err(|error| TargetStartFailure::retryable(store_error(error)))? =>
        {
            let binding = crate::managed_structured_runtime::cloud::resume(state, transition)
                .await
                .map_err(structured_target_failure)?;
            return record_structured_target(state, transition, binding, None).await;
        }
        None if state
            .first_setup_blocks(source, provider, login, mode, waking)
            .await =>
        {
            return Err(TargetStartFailure::repair(
                AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                crate::provider_credential_profile::FIRST_SETUP_OPEN,
            ));
        }
        None => prepare_target(state, intent)
            .await
            .map_err(|error| credential_failure(&error))?,
    };
    account_conversations::share(state, transition).await?;
    match mode {
        AgentInteractionProfileV1::NativeCli => {
            native::start_target(state, transition, profile).await
        }
        AgentInteractionProfileV1::StructuredProtocol => {
            start_structured_target(state, transition, profile).await
        }
    }
}

/// The login a transition's target launches on. A wake or restart on the
/// Agent's own binding keeps its account after the person forgot it
/// (#3202); a switch target takes only a registered account.
async fn prepare_target(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<
    PreparedProviderCredentialLaunchV1,
    crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
> {
    let lookup = if intent.keeps_source_login() {
        AccountLookup::Bound
    } else {
        AccountLookup::Registered
    };
    state
        .credential_profiles
        .prepare_for_launch_found(
            intent.target_provider_id(),
            &intent.target_execution_profile,
            lookup,
        )
        .await
}

/// Deterministic store refusals at commit cannot be resolved by retrying the
/// same record: identity, idempotency, schema, or event-stream rejections.
/// Transient store faults (`Busy`, `Storage`, `Unavailable`) and stale journal
/// revisions (`RevisionConflict`) stay `TargetStarted` for recovery to retry.
fn is_deterministic_commit_refusal(error: &DomainStoreErrorV1) -> bool {
    matches!(
        error,
        DomainStoreErrorV1::IdentityConflict { .. }
            | DomainStoreErrorV1::IdempotencyConflict { .. }
            | DomainStoreErrorV1::InvalidRecord { .. }
            | DomainStoreErrorV1::InvalidEventStream { .. }
    )
}

/// Parks a started non-workspace target whose commit was deterministically
/// refused, retaining its exact target authority in `replacement_authority`
/// without stopping the running agent.
async fn reject_uncommitted_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    code: &str,
) -> Result<TransitionDriveOutcome, String> {
    advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::RepairRequired {
            replacement_workspace: transition.target_workspace.clone(),
            failure: AgentRuntimeTargetFailureV1 {
                kind: AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                provider_code: code.to_owned(),
                check: None,
            },
            replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                authority: transition
                    .target_authority
                    .clone()
                    .map(AgentRuntimeReplacementAuthorityV1)
                    .map(Box::new),
            },
        },
    )
    .await?;
    Ok(TransitionDriveOutcome::RepairRequired)
}

/// The repair a target's login refusal needs, naming the check of the
/// account's folder its preparation failed, so the repair can say what to
/// fix (#2662).
fn credential_failure(
    failure: &crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> TargetStartFailure {
    let error = failure.error;
    let kind = match error {
        ProviderCredentialProfileErrorV1::StaleGeneration => {
            AgentRuntimeTargetFailureKindV1::CredentialStale
        }
        ProviderCredentialProfileErrorV1::RequestInvalid
        | ProviderCredentialProfileErrorV1::Unavailable
        | ProviderCredentialProfileErrorV1::Conflict => {
            AgentRuntimeTargetFailureKindV1::CredentialUnavailable
        }
        ProviderCredentialProfileErrorV1::StoreFailed => {
            return TargetStartFailure::retryable(error.code());
        }
    };
    TargetStartFailure::repair(kind, error.code()).with_check(
        crate::runtime_login_failures::preparation_check(failure.detail.as_deref()),
    )
}
