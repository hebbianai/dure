use super::*;

pub(crate) async fn drive_locked(
    state: &ServiceState,
    transition: AgentRuntimeTransitionRecordV1,
) -> Result<TransitionDriveOutcome, String> {
    drive_prepared(state, transition, None).await
}

/// `drive_locked` for a transition whose caller prepared its target login
/// before admitting it, so that a login its launch refuses was refused with
/// nothing journaled (#2662). Without one, the login is prepared before the
/// stop.
pub(super) async fn drive_prepared(
    state: &ServiceState,
    mut transition: AgentRuntimeTransitionRecordV1,
    mut prepared_profile: Option<PreparedProviderCredentialLaunchV1>,
) -> Result<TransitionDriveOutcome, String> {
    let agent_id = transition.intent.source.agent_id.clone();

    loop {
        transition = match transition.state {
            AgentRuntimeTransitionStateV1::Admitted => {
                let prepared = match prepared_profile.take() {
                    Some(prepared) => prepared,
                    None => prepare_target(state, &transition.intent)
                        .await
                        .map_err(|error| error.code().to_string())?,
                };
                let stopped =
                    match native::hand_off_before_stop(state, &transition, &prepared).await {
                        Ok(()) => stop_source(state, &transition).await,
                        Err(kept) => Err(kept),
                    };
                prepared_profile = Some(prepared);
                match stopped {
                    Ok(stopped) => stopped,
                    Err(SourceStopFailure::SourceRetained(reason)) => {
                        advance(
                            state,
                            &transition,
                            AgentRuntimeTransitionAdvanceV1::SourceRetained,
                        )
                        .await?;
                        return Ok(TransitionDriveOutcome::SourceRetained(reason));
                    }
                    Err(SourceStopFailure::Failed(error)) => return Err(error),
                }
            }
            AgentRuntimeTransitionStateV1::SourceRetained => {
                return Ok(TransitionDriveOutcome::SourceRetained(None));
            }
            AgentRuntimeTransitionStateV1::SourceStopped => {
                if !transition.permits_target_effects() {
                    return Ok(TransitionDriveOutcome::Deferred);
                }
                let prepared_profile = match prepared_profile.take() {
                    Some(prepared) => Ok(prepared),
                    None => prepare_target(state, &transition.intent).await,
                };
                let target = match prepared_profile {
                    Ok(prepared) => match account_conversations::share(state, &transition).await {
                        Ok(()) => start_target(state, &transition, prepared).await,
                        Err(failure) => Err(failure),
                    },
                    Err(error) => Err(credential_failure(error)),
                };
                match target {
                    Ok(started) => started,
                    Err(TargetStartFailure::RepairRequired {
                        failure,
                        replacement_authority,
                        replacement_workspace,
                    }) => {
                        advance(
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
                        return Ok(TransitionDriveOutcome::RepairRequired);
                    }
                    Err(TargetStartFailure::Retryable(error)) => return Err(error),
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
                    return reject_workspace_target(state, &transition, code).await;
                }
                match advance_transition(
                    state,
                    &transition,
                    AgentRuntimeTransitionAdvanceV1::Committed,
                )
                .await
                {
                    Ok(committed) => {
                        super::successor_prompt::tell_committed_target(state, &committed).await;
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
                            .await;
                    }
                    Err(AdvanceError::Store(error))
                        if transition.intent.workspace_move.is_none()
                            && is_deterministic_commit_refusal(&error) =>
                    {
                        return reject_uncommitted_target(state, &transition, COMMIT_REFUSED_CODE)
                            .await;
                    }
                    Err(error) => return Err(error.into_code()),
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
                    .map(TransitionDriveOutcome::Committed);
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

/// The login a transition's target launches on. A wake or restart on the
/// Agent's own binding keeps its account after the person forgot it
/// (#3202); a switch target takes only a registered account.
async fn prepare_target(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<PreparedProviderCredentialLaunchV1, ProviderCredentialProfileErrorV1> {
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
        .map_err(|failure| failure.error)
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

fn credential_failure(error: ProviderCredentialProfileErrorV1) -> TargetStartFailure {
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
    TargetStartFailure::repair(kind, error.code())
}
