use std::time::Duration;

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1,
    AgentProviderConversationPlanV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeReplacementAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeTargetFailureKindV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionRecordV1, DomainStore, OperationIdV1,
    RuntimeKindIdV1, SessionBindingRecordV1, WorkflowSessionGenerationV1,
    WorkflowSessionLaunchFailureDispositionV1, WorkflowSessionLaunchFailureV1,
    WorkflowSessionLaunchReceiptV1, WorkflowSessionLaunchRequestV1,
};
#[cfg(test)]
use dure_app::{AgentExecutionProfileV1, AgentRuntimeReplacementAuthorityUpdateV1};
use hmux_client::{
    MANAGED_STOP_OUTCOME_UNKNOWN_CODE, ManagedSessionStopper, ManagedStopConversationFence,
    ManagedStopOutcome, ManagedStopQuiescenceFence, ManagedStopRequest,
    PresentationCheckpointPredecessor,
};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::{
    HmuxSessionInspection, RuntimeWorkspaceError, ServiceState, TargetStartFailure, advance,
    clock_at_least, inspect_native_source, is_fresh_restart, is_source_stop_identity, left_work,
    quiescent_stop_identity, runtime_workspace, stop_identity, store_error,
    validate_source_observation,
};
use crate::agent_runtime_stop_boundary::{KeptCause, SourceStopFailure};
use crate::hmux_session_inspection::{AgentBusyReason, HmuxSessionInspectionFailure};
use crate::managed_stop::stop_within;
use crate::provider_credential_profile::PreparedProviderCredentialLaunchV1;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
    retire_transition_replacement_source,
};

const STOP_RECONCILE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long, of that, a stop is tried again at an idle reading that stays the
/// same, and how often. A Host holds the session's input only for moments,
/// such as while it takes in output.
const HELD_INPUT_TIMEOUT: Duration = Duration::from_secs(2);
const HELD_INPUT_PAUSE: Duration = Duration::from_millis(100);

pub(super) mod handoff;
mod stop;
pub(crate) use stop::retired as source_retired;
use stop::{stop_exact, stop_unreachable};

pub(super) fn preflight_target(
    state: &ServiceState,
    target_provider: &dure_app::ProviderIdV1,
    launch: &dure_app::AgentRuntimeLaunchSelectionV1,
    permission_mode: &dure_app::ProviderPermissionModeV1,
    provider_conversation_ref: Option<&str>,
) -> Result<(), String> {
    let runtime_kind = RuntimeKindIdV1::new("runtime.hmux")
        .map_err(|_| "agent_runtime_native_profile_unavailable".to_string())?;
    if !state.runtime_adapters.contains_runtime_kind(&runtime_kind) {
        return Err("agent_runtime_native_profile_unavailable".into());
    }
    let plan = state
        .agent_providers
        .launch_plan(
            target_provider,
            permission_mode,
            launch.model.as_ref(),
            launch.effort.as_ref(),
            provider_conversation_ref,
        )
        .map_err(|error| error.code.as_str().to_owned())?
        .ok_or_else(|| "agent_runtime_native_profile_unavailable".to_string())?;
    crate::resolve_provider_executable(&plan.executable)
        .map_err(|_| "agent_runtime_native_profile_unavailable".to_string())?;
    Ok(())
}

pub(super) async fn stop_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionRecordV1, SourceStopFailure> {
    let authority = bound_source(state, transition).await?;
    let (_, workspace) = runtime_workspace(state, &transition.intent.source)
        .await
        .map_err(|error| source_context_failure(error.into()))?;
    let conversation = ManagedStopConversationFence::new(
        transition.intent.source.provider_id.as_str(),
        authority.binding.provider_conversation_id.clone(),
    )
    .map_err(|_| KeptCause::RequestNotFormed)?;
    let operation_id = &transition.intent.operation_id;
    let mut observed = observe_source(state, &transition.intent.source, authority).await?;
    keep_ended_source(state, transition, authority, &observed).await?;
    let requires_idle = transition.intent.source_stop_policy.requires_idle();
    let at_limit = match &observed {
        // A move to another provider ends no unsent text (#2857), so a
        // settled session takes the fenced stop, which its Host refuses once
        // a key is typed.
        SourceObservation::Inspected(inspection)
            if !(transition.intent.moves_provider() && inspection.is_stop_boundary()) =>
        {
            stops_at_limit(state, transition, inspection).await
        }
        _ => false,
    };
    if !requires_idle || at_limit {
        match observed {
            SourceObservation::Inspected(inspection) => {
                admit_stop(transition, &inspection)?;
                if !inspection.is_exited_exact() {
                    let provider = inspection.live_provider_process();
                    left_work::note(state, operation_id, provider).await;
                    if transition.intent.moves_provider() {
                        // Nothing fences this stop to an empty prompt or to
                        // the limit, so the last thing before it is another
                        // look, after what takes time to read.
                        let ends_anyway =
                            !requires_idle || stop_reads_limit(state, transition).await;
                        let SourceObservation::Inspected(now) =
                            observe_source(state, &transition.intent.source, authority).await?
                        else {
                            return Err(kept_busy(AgentBusyReason::StateUnavailable));
                        };
                        admit_stop(transition, &now)?;
                        let as_seen = now.is_exited_exact()
                            || now.controller_input_pending == Some(false)
                                && (ends_anyway || types_limit(transition, &now));
                        if !as_seen {
                            return Err(kept_busy(AgentBusyReason::StateUnavailable));
                        }
                    }
                    stop_exact(
                        state,
                        authority,
                        Some(conversation),
                        &workspace,
                        stop_identity(operation_id, 0),
                        None,
                    )
                    .await
                    .map_err(SourceStopFailure::from)?;
                }
            }
            SourceObservation::Unreachable => {
                stop_unreachable_source(state, transition, authority, conversation, &workspace)
                    .await?;
            }
        }
        let stopped = finish_source_stop(state, transition, authority).await?;
        // Only now that the old session has ended. This stop waits for no
        // rest, so the time it takes is taken from none.
        left_work::stop_agreed(state, operation_id).await;
        return Ok(stopped);
    }

    // The exact inspection has its own query timeout. This budget governs only
    // stop reconciliation after the first authoritative quiescence fence.
    let mut tried = left_work::TriedStop::until(Instant::now() + STOP_RECONCILE_TIMEOUT);
    let mut held_until = None;
    loop {
        let inspection = match observed {
            SourceObservation::Inspected(inspection) => inspection,
            SourceObservation::Unreachable => {
                stop_unreachable_source(state, transition, authority, conversation, &workspace)
                    .await?;
                break;
            }
        };
        admit_stop(transition, &inspection)?;
        if inspection.is_exited_exact() {
            break;
        }
        // Legacy stopped-only move plans cannot acquire permission to stop a
        // later live source. New moves carry their immutable idle observation.
        if transition.intent.workspace_move.is_some()
            && transition.intent.source_stop_policy
                == dure_app::AgentRuntimeSourceStopPolicyV1::Preserve
        {
            return Err(KeptCause::NotAsPlanned.into());
        }
        let quiescence = source_stop_fence(state, transition, &inspection).await?;
        if !transition.intent.source_stop_policy.accepts_observation(
            quiescence.runtime_revision(),
            quiescence.observed_through_output_seq(),
        ) {
            return Err(KeptCause::NotAsPlanned.into());
        }
        let stop_id = quiescent_stop_identity(
            operation_id,
            quiescence.runtime_revision(),
            quiescence.observed_through_output_seq(),
        );
        let provider = inspection.live_provider_process();
        tried
            .note(&quiescence, left_work::note(state, operation_id, provider))
            .await;
        match stop_exact(
            state,
            authority,
            Some(conversation.clone()),
            &workspace,
            stop_id,
            Some(quiescence.clone()),
        )
        .await
        {
            Ok(_) => break,
            Err(ExactStopFailure::Refused(cause)) if Instant::now() < tried.deadline => {
                let refreshed = observe_source(state, &transition.intent.source, authority).await?;
                keep_ended_source(state, transition, authority, &refreshed).await?;
                let refreshed = match refreshed {
                    SourceObservation::Inspected(refreshed) => refreshed,
                    unreachable => {
                        observed = unreachable;
                        continue;
                    }
                };
                admit_stop(transition, &refreshed)?;
                if refreshed.is_exited_exact() {
                    break;
                }
                let refreshed_quiescence = source_stop_fence(state, transition, &refreshed).await?;
                if refreshed_quiescence == quiescence {
                    // Nothing here changed, though the Host said so: it
                    // answers that too while something else holds the
                    // session's input, as its own output reader does for
                    // moments (#4040). It may also know what this reading
                    // doesn't show, such as a key pressed at an error, so the
                    // tries end early. Each is fenced as the first was, and a
                    // session that did change is kept.
                    let held_until =
                        *held_until.get_or_insert_with(|| Instant::now() + HELD_INPUT_TIMEOUT);
                    if cause != KeptCause::HostReportsChange || Instant::now() >= held_until {
                        // At the limit the Host refuses for any key pressed
                        // since, also one that emptied the prompt again
                        // (#2857). The look just taken shows an empty prompt,
                        // which is all a move to another provider waits for.
                        if cause == KeptCause::HostReportsChange
                            && transition.intent.moves_provider()
                            && refreshed.limit_failure().is_some()
                            && refreshed.controller_input_pending == Some(false)
                        {
                            stop_exact(
                                state,
                                authority,
                                Some(conversation.clone()),
                                &workspace,
                                stop_identity(operation_id, 0),
                                None,
                            )
                            .await
                            .map_err(SourceStopFailure::from)?;
                            break;
                        }
                        return Err(cause.into());
                    }
                    tokio::time::sleep(HELD_INPUT_PAUSE).await;
                } else {
                    held_until = None;
                }
                observed = SourceObservation::Inspected(refreshed);
            }
            Err(error) => return Err(error.into()),
        }
    }
    finish_source_stop(state, transition, authority).await
}

/// A waiting change applying itself takes only a source that still runs
/// (#3902): nobody asked just then, so a provider that exited by itself, or
/// whose Host is gone, is not started again. Its own stop is the exception,
/// when a backend quit before recording it: the retirement ledger names the
/// managed stop that ended this exact generation. Any stop retires it, so
/// only a transition's stop of its own source counts, and no other
/// transition ran since the admission that saw the provider running: a
/// person's stop or a Host's own `kill` leaves the Agent stopped.
async fn keep_ended_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    observed: &SourceObservation,
) -> Result<(), SourceStopFailure> {
    let runs = matches!(observed, SourceObservation::Inspected(inspection)
        if !inspection.is_exited_exact());
    if !transition.applies_at_rest() || runs {
        return Ok(());
    }
    match stop::retired_by(state, authority).await? {
        Some(stop_id) if is_source_stop_identity(&stop_id) => Ok(()),
        _ => Err(KeptCause::SourceEnded.into()),
    }
}

/// The limit a change goes over at once (#2662): the session's turn settled
/// on its account's limit, so its provider answers nothing until the limit
/// resets, and a change that starts its target now and keeps the
/// conversation, such as a person's switch to another account, waits for no
/// idle moment, whatever else the session holds. Admission and the stop both
/// ask this. A hibernation, even one that wakes after its stop (an update's
/// restart nobody asked for just then), keeps its rule: work its turn left,
/// such as a shell, runs without the provider and isn't ended unasked. So do
/// a project move and a discarding change.
pub(super) fn limit_change_goes_over(
    policy: &dure_app::AgentRuntimeSourceStopPolicyV1,
    starts_now: bool,
    inspection: &HmuxSessionInspection,
) -> Option<dure_app::AgentTurnFailureReasonV1> {
    (*policy == dure_app::AgentRuntimeSourceStopPolicyV1::Preserve && starts_now)
        .then(|| inspection.limit_failure())
        .flatten()
}

/// The same limit where nothing typed it (#2662): this host's latest reading
/// of the source's login says a window that keeps the agent's model waiting
/// is used up and hasn't reset, the one over every model or the model's own.
/// The model is the one the conversation runs, as its successor would launch
/// with it (`session_settings::running_model`). Claude names no limit while
/// its own limit dialog is open, nor when only a subagent's turn failed.
/// Admission asks it only where the session would otherwise keep the change
/// waiting: what runs there stops on the limit, and the new session goes on
/// with it, as after a typed one.
pub(super) async fn limit_read_goes_over(
    state: &ServiceState,
    policy: &dure_app::AgentRuntimeSourceStopPolicyV1,
    starts_now: bool,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
) -> Option<dure_app::AgentTurnFailureReasonV1> {
    if *policy != dure_app::AgentRuntimeSourceStopPolicyV1::Preserve || !starts_now {
        return None;
    }
    login_reading_keeps_waiting(state, source, conversation)
        .await
        .then_some(dure_app::AgentTurnFailureReasonV1::UsageLimit)
}

/// Whether the source login's reading now says a window that keeps the
/// conversation's model waiting is used up ([`reading_keeps_waiting`]): the
/// check that admits a switch from a source that has not settled, which
/// recovery asks too before it starts one there.
pub(crate) async fn login_reading_keeps_waiting(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
) -> bool {
    let Ok(now) = clock_at_least(0) else {
        return false;
    };
    let Some(reading) = state
        .credential_profiles
        .observe_profile_login(&source.provider_id, &source.execution_profile, now)
        .await
    else {
        return false;
    };
    reading_keeps_waiting(state, &reading, source, conversation, now).await
}

/// The window of `reading` that keeps the model the conversation runs
/// waiting at `now`: the one over every model, or the model's own
/// (`session_settings::running_model`), choosing the longest reset when both
/// are used up. Recovery asks it too, so it moves or reports an agent only
/// where its switch goes.
pub(crate) async fn waiting_limit(
    state: &ServiceState,
    reading: &crate::provider_login_observation::ProviderLoginObservationV1,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
    now: i64,
) -> Option<crate::provider_login_observation::LaunchLimit> {
    let general = reading.launch_limit(None, now);
    // Only a full window of a model or a group of them needs the model's
    // records.
    let usage = &reading.usage;
    let of_models = usage.model_weekly.iter().map(|limited| &limited.window);
    let of_groups = usage.group_windows.iter().map(|limited| &limited.usage);
    if !of_models
        .chain(of_groups)
        .any(|window| window.used_percent >= 100.0)
    {
        return general;
    }
    if let Some(model) = super::session_settings::running_model(state, source, conversation).await
        && let Some(limit) = reading.launch_limit(Some(&model), now)
    {
        return Some(limit);
    }
    general
}

/// Whether `reading` of the source's login says a window that keeps the
/// model the conversation runs waiting is used up at `now`.
pub(crate) async fn reading_keeps_waiting(
    state: &ServiceState,
    reading: &crate::provider_login_observation::ProviderLoginObservationV1,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
    now: i64,
) -> bool {
    waiting_limit(state, reading, source, conversation, now)
        .await
        .is_some()
}

/// Whether `inspection` shows the source at its limit, where a change takes
/// the exact stop a discarding one does: fenced to the conversation, which the
/// target resumes. A legacy move keeps its plan. A change that continues a
/// turn asks the login's reading again, as admission did where nothing typed
/// the limit.
async fn stops_at_limit(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    inspection: &HmuxSessionInspection,
) -> bool {
    // A change asked to wait for rest ends no work, so on its own account it
    // waits at the limit too (#3902). The journal alone says so here.
    let waits_on_its_account = transition.never_ends_work() && !transition.intent.moves_account();
    transition.intent.workspace_move.is_none()
        && !waits_on_its_account
        && (types_limit(transition, inspection) || stop_reads_limit(state, transition).await)
}

/// Whether the Host itself says that the limit stopped the source.
fn types_limit(
    transition: &AgentRuntimeTransitionRecordV1,
    inspection: &HmuxSessionInspection,
) -> bool {
    limit_change_goes_over(
        &transition.intent.source_stop_policy,
        transition.deferred_target.is_none(),
        inspection,
    )
    .is_some()
}

/// Whether the stop of a change that continues a turn its admission let go
/// at the limit finds the reading still says so, for the same conversation.
pub(crate) async fn stop_reads_limit(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> bool {
    transition
        .intent
        .continues_turn_stopped_by
        .is_some_and(|reason| {
            reason.account_recovery_cause() == Some(dure_app::AccountRecoveryCauseV1::Limit)
        })
        && limit_read_goes_over(
            state,
            &transition.intent.source_stop_policy,
            transition.deferred_target.is_none(),
            &transition.intent.source,
            transition.intent.provider_conversation_ref.as_option(),
        )
        .await
        .is_some()
}

/// The native source a transition stops, while its Agent is still bound to
/// it. A binding that moved on since admission keeps whatever runs now.
async fn bound_source<'a>(
    state: &ServiceState,
    transition: &'a AgentRuntimeTransitionRecordV1,
) -> Result<&'a AgentCheckpointBindingAuthorityV1, SourceStopFailure> {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return Err(SourceStopFailure::Failed(
            "agent_runtime_native_authority_stale".into(),
        ));
    };
    let current_authority = state
        .store
        .agent_checkpoint_binding_authority(&transition.intent.source.agent_id)
        .await
        .map_err(store_error)?
        .ok_or(KeptCause::AgentMovedOn)?;
    if current_authority != *authority {
        return Err(KeptCause::AgentMovedOn.into());
    }
    Ok(authority)
}

/// What each look at a source must show before the stop may end it: the
/// conversation the transition plans for, and for a restart that starts
/// fresh, still nothing more it would lose (`fresh_start_refusal`). A first
/// message sent meanwhile gives the source a turn or a conversation, so it
/// no longer matches the fresh plan. Either way the source keeps running.
/// A fresh restart's source that has exited, as its own stop leaves it when
/// a backend quit before recording that stop, is stopped as long as its Host
/// names no conversation for it: an exited session keeps no turn count, so
/// the looks before, which showed nothing said, stand for it.
fn admit_stop(
    transition: &AgentRuntimeTransitionRecordV1,
    inspection: &HmuxSessionInspection,
) -> Result<(), SourceStopFailure> {
    let fresh = is_fresh_restart(transition);
    if fresh
        && inspection.is_exited_exact()
        && inspection.provider_id == transition.intent.source.provider_id.as_str()
        && inspection.provider_conversation_identity.is_none()
    {
        return Ok(());
    }
    validate_source_observation(
        &transition.intent.source,
        &transition.intent.provider_conversation_ref,
        inspection,
    )
    .map_err(|_| KeptCause::NotAsPlanned)?;
    if transition.intent.moves_provider()
        && !inspection.is_exited_exact()
        && inspection.holds_unsent_text()
    {
        return Err(kept_busy(AgentBusyReason::InputPending));
    }
    // A restart that accepted ending background work at admission still checks
    // at stop time that no foreground turn, open attention, or unsent text
    // appeared in between (including across recovery).
    if transition.deferred_target == Some(dure_app::AgentRuntimeDeferredTargetV1::WakeAfterStop)
        && transition.intent.source_stop_policy == dure_app::AgentRuntimeSourceStopPolicyV1::Discard
        && !inspection.is_exited_exact()
        && !inspection.is_stop_boundary()
        && !inspection.is_settled_with_background_work()
    {
        return Err(kept_busy(inspection.busy_reason_stopping_background_work()));
    }
    match inspection.fresh_start_refusal() {
        Some(reason) if fresh => Err(SourceStopFailure::SourceRetained(reason.code().to_owned())),
        _ => Ok(()),
    }
}

/// Advances a stopped source. Re-check first: if Hmux replaced the source
/// between inspection and stop, the stop observes it exited, and the
/// transition must never advance to `SourceStopped` while the replacement
/// still runs.
async fn finish_source_stop(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<AgentRuntimeTransitionRecordV1, SourceStopFailure> {
    ensure_exited_source_not_replaced(state, authority).await?;
    advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
    )
    .await
    .map_err(SourceStopFailure::from)
}

/// A source whose Host does not answer shows neither its conversation nor its
/// idle state. Only a switch that recorded the conversation it continues may
/// stop it, and only once its provider is provably gone; anything else stays
/// unreachable, as an inspection would leave it. A restart that starts fresh
/// may too: every look before its stop showed nothing said, and the provider
/// being gone, as its own stop leaves it when a backend quit before recording
/// that stop, leaves nothing a fresh start would lose.
async fn stop_unreachable_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    conversation: ManagedStopConversationFence,
    workspace: &std::path::Path,
) -> Result<(), SourceStopFailure> {
    if transition
        .intent
        .provider_conversation_ref
        .as_option()
        .is_none()
        && !is_fresh_restart(transition)
    {
        return Err(ExactStopFailure::Unreachable(
            "this switch recorded no conversation to continue".into(),
        )
        .into());
    }
    stop_unreachable(
        state,
        authority,
        conversation,
        workspace,
        stop_identity(&transition.intent.operation_id, 0),
    )
    .await
    .map_err(SourceStopFailure::from)
}

/// What a stop sees of its source: its exact inspection, or nothing, because
/// its Host does not answer.
enum SourceObservation {
    Inspected(Box<HmuxSessionInspection>),
    Unreachable,
}

async fn observe_source(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<SourceObservation, SourceStopFailure> {
    match inspect_native_source(state, selection, authority).await {
        Ok(inspection) => Ok(SourceObservation::Inspected(Box::new(inspection))),
        Err(
            HmuxSessionInspectionFailure::DescriptorUnavailable
            | HmuxSessionInspectionFailure::DescriptorUnprobed,
        ) => {
            ensure_exited_source_not_replaced(state, authority).await?;
            Ok(SourceObservation::Unreachable)
        }
        Err(error) => Err(source_inspection_failure(error)),
    }
}

/// An exited native source generation does not vacate its conversation when Hmux
/// already replaced it (e.g. exact Resume via `managed_replace_current_v1`).
/// Treating that retirement as `SourceStopped` would advance into a target
/// launch that immediately hits `hmux_managed_conversation_writer_conflict`.
async fn ensure_exited_source_not_replaced(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<(), SourceStopFailure> {
    use hmux_client::recovery_journal::{
        ManagedRehostResolutionLookup, resolve_managed_rehost_current,
    };

    let root = state.hmux_identity.discovery_root.clone();
    let workspace = authority.runtime_workspace_id.clone();
    let session = authority.binding.session_id.clone();
    let lookup = tokio::task::spawn_blocking(move || {
        resolve_managed_rehost_current(&root, &workspace, &session)
    })
    .await
    .map_err(|_| SourceStopFailure::Failed("agent_runtime_stop_outcome_unknown".into()))?
    .map_err(|_| SourceStopFailure::Failed("agent_runtime_stop_outcome_unknown".into()))?;
    match lookup {
        ManagedRehostResolutionLookup::NotFound => Ok(()),
        ManagedRehostResolutionLookup::Resolved(_) => Err(KeptCause::AnotherSession.into()),
        ManagedRehostResolutionLookup::RetryRequired { .. } => {
            state.managed_rehost_recovery_wake.notify_one();
            Err(SourceStopFailure::Failed(
                "hmux_managed_rehost_retry_required".into(),
            ))
        }
    }
}

/// The fence this transition's stop takes at `inspection`: an idle boundary,
/// or for a restart admitted while the provider held only scheduled prompts,
/// one that accepts those while they are still the same. Anything else
/// retains the source, and a retry admits afresh.
async fn source_stop_fence(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    inspection: &HmuxSessionInspection,
) -> Result<ManagedStopQuiescenceFence, SourceStopFailure> {
    let intent = &transition.intent;
    // A change asked to wait for rest ends no work (#3902). The records
    // decide here as they did at admission, where the Host can't say: a
    // backend that quit in between may meet a shell a later turn started,
    // or a prompt it scheduled. A stop at its account's limit takes no
    // fence and asks nothing again: that session schedules nothing more.
    if transition.never_ends_work() {
        let conversation = intent.provider_conversation_ref.as_option();
        // A turn that settled on an error tells the Host nothing of what it
        // left.
        let mut held = None;
        if inspection.is_settled_on_error() {
            held =
                super::recorded_running_work(state, &intent.source, inspection, conversation).await;
        }
        // Its move into Chat or to another provider ends no prompt scheduled
        // for later either; at a limit, where none runs, it goes to another.
        let moves_at_limit = intent.moves_provider()
            && intent
                .continues_turn_stopped_by
                .is_some_and(crate::limit_stop::is_limit);
        if held.is_none()
            && !moves_at_limit
            && super::at_rest::scheduled_prompts_hold_the_move(
                true,
                &intent.source,
                intent.target_interaction_profile,
                intent.moves_provider(),
                &intent.effective_permission_mode(),
            )
        {
            held = super::scheduled_work(state, &intent.source, inspection, conversation).await;
        }
        if held.is_some() {
            return Err(kept_busy(AgentBusyReason::BackgroundWork));
        }
    }
    let Some(admitted) = &intent.pending_scheduled_prompts else {
        return inspection
            .managed_stop_quiescence_fence()
            .map_err(|_| kept_busy(inspection.busy_reason()));
    };
    match super::only_scheduled_prompts(
        state,
        &intent.source,
        inspection,
        intent.provider_conversation_ref.as_option(),
    )
    .await
    {
        Some((fence, prompts)) if prompts == *admitted => Ok(fence),
        _ => Err(KeptCause::PromptsDiffer.into()),
    }
}

/// A source kept at a look that is no idle boundary. When its Host reports
/// what keeps it busy, such as a turn that started after admission, the
/// refusal names that, the reason admission gives, so a command that waits
/// for idle waits on (hebbianai/dure#2881). Without such a report it names
/// only a [`KeptCause`].
fn kept_busy(reason: AgentBusyReason) -> SourceStopFailure {
    match reason {
        AgentBusyReason::StateUnavailable => KeptCause::StateNotReported.into(),
        reason => SourceStopFailure::SourceRetained(reason.code().to_owned()),
    }
}

pub(crate) async fn stop_current(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    operation_id: &OperationIdV1,
) -> Result<Option<dure_app_sqlite::RestingTurn>, SourceStopFailure> {
    let current_authority = state
        .store
        .agent_checkpoint_binding_authority(&source.agent_id)
        .await
        .map_err(store_error)?
        .ok_or(KeptCause::AgentMovedOn)?;
    if current_authority != *authority {
        return Err(KeptCause::AgentMovedOn.into());
    }
    if stop::retired(state, authority).await? {
        // A prior retirement proves only this generation's exit. The removal
        // transaction still owns logical-chain closure and checkout release.
        return Ok(None);
    }
    // Only a stop the Host accepts at this exact idle reading proves
    // which turn it rested after. A definitive refusal (including work
    // starting meanwhile) leaves the ordinary explicit stop to do.
    if let Some((fence, turn)) =
        crate::child_result_delivery::resting_terminal(state, source, authority).await
    {
        let id = quiescent_stop_identity(
            operation_id,
            fence.runtime_revision(),
            fence.observed_through_output_seq(),
        );
        match stop_exact(
            state,
            authority,
            None,
            &state.hmux_identity.discovery_root,
            format!("close-{id}"),
            Some(fence),
        )
        .await
        {
            Ok(outcome) => return Ok((outcome == ManagedStopOutcome::Stopped).then_some(turn)),
            Err(ExactStopFailure::Refused(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
    // Explicit close owns this session generation, not a healthy conversation
    // or checkout. The stop broker resolves and retires it from discovery even
    // when the query CLI, provider, or original working directory is gone.
    stop_exact(
        state,
        authority,
        None,
        &state.hmux_identity.discovery_root,
        // Do not replay an older release's conversation-fenced broker intent.
        // This close remains idempotent without inheriting that refusal.
        format!("close-{}", stop_identity(operation_id, 0)),
        None,
    )
    .await
    .map(|_| None)
    .map_err(Into::into)
}

fn source_context_failure(error: String) -> SourceStopFailure {
    match error.as_str() {
        "agent_runtime_agent_unavailable" | "agent_runtime_selection_stale" => {
            KeptCause::AgentMovedOn.into()
        }
        _ if super::is_workspace_unavailable(&error) => KeptCause::FolderMissing.into(),
        _ => SourceStopFailure::Failed(error),
    }
}

fn source_inspection_failure(error: HmuxSessionInspectionFailure) -> SourceStopFailure {
    if error == HmuxSessionInspectionFailure::RuntimeIdentityChanged
        || error.proves_identity_mismatch()
    {
        KeptCause::AnotherSession.into()
    } else {
        SourceStopFailure::Failed(error.code().into())
    }
}

async fn stop_managed_request(
    state: &ServiceState,
    workspace: &std::path::Path,
    request: ManagedStopRequest,
) -> Result<ManagedStopOutcome, ExactStopFailure> {
    let stopper =
        ManagedSessionStopper::new(&state.hmux_identity.runtime_executable_path, workspace)
            .with_discovery_root(&state.hmux_identity.discovery_root);
    match stop_within(state.stop_patience, stopper, request)
        .await
        .map_err(|_| ExactStopFailure::Failed("agent_runtime_stop_failed".into()))?
    {
        Ok(receipt) => Ok(receipt.outcome()),
        Err(error) if error.code() == MANAGED_STOP_OUTCOME_UNKNOWN_CODE => Err(
            ExactStopFailure::Failed("agent_runtime_stop_outcome_unknown".into()),
        ),
        Err(error) if error.is_definitive_managed_stop_refusal() => Err(ExactStopFailure::Refused(
            error.managed_stop_refusal_reason().into(),
        )),
        Err(error) => Err(ExactStopFailure::Failed(stop_failed_detail(&error))),
    }
}

/// Name Hmux's own cause and the way out, so a session Hmux cannot stop never
/// leaves the user with only a bare code to retry.
fn stop_failed_detail(cause: &dyn std::fmt::Display) -> String {
    format!(
        "agent_runtime_stop_failed: Hmux could not stop the session: {cause}. \
         If its provider process is still running, end that process (dure ls shows its PID) \
         and run the same stop again; it then completes as already exited."
    )
}

fn target_cleanup_identity(operation_id: &OperationIdV1) -> String {
    let digest = Sha256::digest(
        format!(
            "dure-agent-runtime-target-cleanup/v1\0{}",
            operation_id.as_str()
        )
        .as_bytes(),
    );
    format!("runtime-target-cleanup-{digest:x}")
}

fn target_cleanup_request(
    operation_id: &OperationIdV1,
    session: &WorkflowSessionGenerationV1,
) -> Result<ManagedStopRequest, TargetStartFailure> {
    let channel_epoch = session
        .channel_epoch
        .parse::<u64>()
        .map_err(|_| TargetStartFailure::retryable("agent_runtime_native_target_cleanup_failed"))?;
    ManagedStopRequest::new(
        target_cleanup_identity(operation_id),
        &session.session_id,
        &session.workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &session.runner_principal,
            &session.runner_instance,
            channel_epoch,
            &session.host_instance_id,
            &session.terminal_epoch,
        )
    })
    .map_err(|_| TargetStartFailure::retryable("agent_runtime_native_target_cleanup_failed"))
}

pub(super) fn target_attempt_operation_id(
    transition: &AgentRuntimeTransitionRecordV1,
) -> &OperationIdV1 {
    transition
        .last_repair_operation_id
        .as_ref()
        .unwrap_or(&transition.intent.operation_id)
}

async fn cleanup_permanent_target_failure(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    workspace: &std::path::Path,
    session: &WorkflowSessionGenerationV1,
    failure: TargetStartFailure,
    replacement_authority: Option<&AgentRuntimeReplacementAuthorityV1>,
) -> TargetStartFailure {
    if !matches!(failure, TargetStartFailure::RepairRequired { .. }) {
        return failure;
    }
    let Ok(request) = target_cleanup_request(target_attempt_operation_id(transition), session)
    else {
        return TargetStartFailure::retryable("agent_runtime_native_target_cleanup_failed");
    };
    if stop_managed_request(state, workspace, request)
        .await
        .is_err()
    {
        return TargetStartFailure::retryable("agent_runtime_native_target_cleanup_failed");
    }
    preserve_prepared_replacement(failure, replacement_authority)
}

/// The journal retains the rejected target before this exact-generation cleanup.
/// An uncertain stop remains visible and retries use the same cleanup identity.
pub(super) async fn cleanup_rejected_workspace_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), String> {
    let Some(movement) = &transition.intent.workspace_move else {
        return Ok(());
    };
    let Some(AgentRuntimeReplacementAuthorityV1(AgentRuntimeBindingAuthorityV1::NativeCli {
        authority,
    })) = &transition.replacement_authority
    else {
        return Ok(());
    };
    // Startup failures may retain an earlier replacement. Only this move's
    // destination is owned by the post-start rejection boundary.
    if authority.runtime_workspace_id != movement.target_workspace.workspace_id.as_str() {
        return Ok(());
    }
    let generation = WorkflowSessionGenerationV1 {
        session_id: authority.binding.session_id.clone(),
        workspace_id: authority.runtime_workspace_id.clone(),
        provider_id: transition.intent.source.provider_id.clone(),
        runner_principal: authority.runner_principal.clone(),
        runner_instance: authority.runner_instance.clone(),
        channel_epoch: authority.channel_epoch.clone(),
        host_instance_id: authority.host_instance_id.clone(),
        terminal_epoch: authority.terminal_epoch.clone(),
    };
    let request = target_cleanup_request(target_attempt_operation_id(transition), &generation)
        .map_err(|_| "agent_runtime_native_target_cleanup_failed".to_owned())?;
    stop_managed_request(state, &state.hmux_identity.discovery_root, request)
        .await
        .map(|_| ())
        .map_err(|_| "agent_runtime_native_target_cleanup_failed".to_owned())
}

enum ExactStopFailure {
    RequestInvalid,
    Refused(KeptCause),
    /// Nothing answers for the source, and this keeps the stop from going on
    /// without it: its provider may still run, for example.
    Unreachable(String),
    Failed(String),
}

impl From<ExactStopFailure> for SourceStopFailure {
    fn from(error: ExactStopFailure) -> Self {
        match error {
            ExactStopFailure::RequestInvalid => KeptCause::RequestNotFormed.into(),
            ExactStopFailure::Refused(cause) => cause.into(),
            ExactStopFailure::Unreachable(reason) => Self::Failed(format!(
                "{}: the source's Host does not answer, and {reason}",
                HmuxSessionInspectionFailure::DescriptorUnavailable.code()
            )),
            ExactStopFailure::Failed(code) => Self::Failed(code),
        }
    }
}

fn native_repair(
    kind: AgentRuntimeTargetFailureKindV1,
    code: impl Into<String>,
) -> TargetStartFailure {
    TargetStartFailure::repair(kind, code)
}

fn presentation_predecessor(
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<Option<PresentationCheckpointPredecessor>, TargetStartFailure> {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return Ok(None);
    };
    let channel_epoch = authority.channel_epoch.parse::<u64>().map_err(|_| {
        native_repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            "agent_runtime_native_source_authority_invalid",
        )
    })?;
    PresentationCheckpointPredecessor::new(
        &authority.binding.session_id,
        &authority.runner_principal,
        &authority.runner_instance,
        channel_epoch,
        &authority.host_instance_id,
        &authority.terminal_epoch,
    )
    .map(Some)
    .map_err(|_| {
        native_repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            "agent_runtime_native_source_authority_invalid",
        )
    })
}

async fn retire_structured_replacement_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<Option<AgentRuntimeReplacementAuthorityV1>, TargetStartFailure> {
    retire_transition_replacement_source(&state.structured_runtimes, transition)
        .await
        .map_err(structured_replacement_retirement_failure)
}

fn preserve_prepared_replacement(
    failure: TargetStartFailure,
    replacement_authority: Option<&AgentRuntimeReplacementAuthorityV1>,
) -> TargetStartFailure {
    match replacement_authority {
        Some(authority) => failure.with_replacement_authority(Some(authority.0.clone())),
        None => failure,
    }
}

fn structured_replacement_retirement_failure(
    error: StructuredProviderRuntimeErrorV1,
) -> TargetStartFailure {
    match error.kind {
        StructuredProviderRuntimeErrorKindV1::RequestInvalid
        | StructuredProviderRuntimeErrorKindV1::RuntimeConflict
        | StructuredProviderRuntimeErrorKindV1::CredentialStale => TargetStartFailure::repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            error.code,
        ),
        StructuredProviderRuntimeErrorKindV1::CredentialUnavailable
        | StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired => {
            TargetStartFailure::repair(AgentRuntimeTargetFailureKindV1::LaunchFailed, error.code)
        }
        StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable
        | StructuredProviderRuntimeErrorKindV1::SourceBusy
        | StructuredProviderRuntimeErrorKindV1::LaunchFailed
        | StructuredProviderRuntimeErrorKindV1::StopFailed => {
            TargetStartFailure::retryable(error.code)
        }
    }
}

/// A scheduled agent's checkout may have been removed once it slept or
/// stopped. A wake or restart pays for this lookup only once the folder is
/// known to be missing.
async fn wake_workspace(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    source: &AgentRuntimeSelectionV1,
) -> Result<(String, std::path::PathBuf), TargetStartFailure> {
    match runtime_workspace(state, source).await {
        Err(error) if super::is_workspace_unavailable(error.message()) => {
            crate::schedule_runtime::lifecycle::restore_checkout_for_wake(
                state,
                &source.agent_id,
                &transition.intent.operation_id,
                (
                    transition.intent.target_provider_id(),
                    &transition.intent.target_execution_profile,
                ),
            )
            .await
            .map_err(TargetStartFailure::retryable)?;
            runtime_workspace(state, source).await
        }
        result => result,
    }
    .map_err(wake_workspace_failure)
}

/// A folder that was removed and that no owner restored stays gone, so the
/// start needs repair instead of a retry. Anything else may come back.
fn wake_workspace_failure(error: RuntimeWorkspaceError) -> TargetStartFailure {
    match error {
        RuntimeWorkspaceError::FolderRemoved(_) => native_repair(
            AgentRuntimeTargetFailureKindV1::TargetInvalid,
            super::WORKSPACE_UNAVAILABLE,
        ),
        RuntimeWorkspaceError::Other(message) => TargetStartFailure::retryable(message),
    }
}

/// The exact launch a switch's native target sends. The switch builds it the
/// same way before its source stops, to hand the conversation to it, and when
/// the target starts.
struct NativeTargetLaunch {
    launch: WorkflowSessionLaunchRequestV1,
    workspace: std::path::PathBuf,
    environment: hmux_client::ProviderStateEnvironment,
    presentation_predecessor: Option<PresentationCheckpointPredecessor>,
    /// What a move must still prove before this starts.
    background: Option<super::project_move::background::Proof>,
}

fn move_refused(refused: crate::BackendDispatchError) -> TargetStartFailure {
    native_repair(AgentRuntimeTargetFailureKindV1::TargetInvalid, refused.code)
}

/// Before a move stops its source: a background session of the provider's own
/// that began since the preview keeps the source as it is (#3893). A move that
/// waited, for a login or a restart, isn't planned again before this.
pub(crate) async fn keep_from_background(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), SourceStopFailure> {
    let intent = &transition.intent;
    if intent.workspace_move.is_none()
        || intent.source.interaction_profile != dure_app::AgentInteractionProfileV1::NativeCli
    {
        return Ok(());
    }
    let checked = super::project_move::preflight(state, intent).await;
    if matches!(checked, Ok(None)) {
        return Ok(());
    }
    // The same first looks as the stop's, which would come next.
    let authority = bound_source(state, transition).await?;
    let SourceObservation::Inspected(source) =
        observe_source(state, &intent.source, authority).await?
    else {
        return Ok(());
    };
    if source.is_exited_exact() {
        return Ok(());
    }
    let refused = match checked {
        Ok(Some(proof)) => proof.none_runs(source.live_provider_process()).await.err(),
        Ok(None) => None,
        Err(refused) => Some(refused),
    };
    match refused {
        Some(refused) if super::project_move::background::keeps_source(&refused.code) => {
            Err(SourceStopFailure::SourceRetained(refused.code))
        }
        // Anything else is met again, and answered, where the target starts.
        _ => Ok(()),
    }
}

/// Before the source stops, its conversation's Hmux writer claim is handed to
/// the target's exact create, so nothing else can take the conversation in
/// between. Only a switch that hands its conversation over describes its
/// target this early; a target that can't be described yet leaves the switch
/// as it was, and its start then meets the same failure.
///
/// When another session holds the conversation, Hmux would refuse the
/// target's create, so a source that still runs is kept as it is: nothing
/// stops and nothing starts (hebbianai/dure#2880). A source that has exited,
/// or whose Host does not answer, goes on to its stop as before.
pub(crate) async fn hand_off_before_stop(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    prepared_profile: &PreparedProviderCredentialLaunchV1,
) -> Result<(), SourceStopFailure> {
    if !handoff::applies(state, transition).await {
        return Ok(());
    }
    let Ok(target) = target_launch(state, transition, prepared_profile).await else {
        return Ok(());
    };
    let Some(other) = handoff::prepare(
        state,
        transition,
        &target.launch,
        &target.environment,
        target.presentation_predecessor.as_ref(),
    )
    .await
    else {
        return Ok(());
    };
    // The same first looks as the stop's, which would come next.
    let authority = bound_source(state, transition).await?;
    match observe_source(state, &transition.intent.source, authority).await? {
        SourceObservation::Inspected(inspection) if !inspection.is_exited_exact() => {}
        _ => return Ok(()),
    }
    match &other {
        handoff::OtherWriter::Holds(holder) => tracing::info!(
            workspace = holder.workspace_id(),
            session = holder.session_id(),
            "a runtime switch keeps its source: another session holds its conversation"
        ),
        handoff::OtherWriter::Unknown(error) => tracing::info!(
            error = %error,
            "a runtime switch keeps its source: another session may still hold its conversation"
        ),
    }
    Err(SourceStopFailure::SourceRetained(
        handoff::OtherWriter::REASON.to_owned(),
    ))
}

pub(crate) const NATIVE_REPLACEMENT_STOP_REFUSED_CODE: &str =
    "agent_runtime_native_target_identity_mismatch";

pub(crate) enum ReplacementStopFailure {
    Refused,
    Retryable(String),
}

/// Stops one exact uncommitted native replacement generation before Repair,
/// Close, or Native rehost takes over. Checks the permanent retirement ledger
/// first so an already-retired target needs no second broker stop.
pub(crate) async fn stop_replacement_target(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    scope: &str,
    operation_id: &OperationIdV1,
) -> Result<(), ReplacementStopFailure> {
    stop_replacement_target_with_id(
        state,
        authority,
        format!("{scope}-{}", stop_identity(operation_id, 0)),
    )
    .await
}

async fn stop_replacement_target_with_id(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    stop_id: String,
) -> Result<(), ReplacementStopFailure> {
    match stop::retired(state, authority).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(SourceStopFailure::SourceRetained(_) | SourceStopFailure::SourceRetainedFor { .. }) => {
            return Err(ReplacementStopFailure::Refused);
        }
        Err(SourceStopFailure::Failed(code)) => {
            return Err(ReplacementStopFailure::Retryable(code));
        }
    }
    match stop_exact(
        state,
        authority,
        None,
        &state.hmux_identity.discovery_root,
        stop_id,
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(ExactStopFailure::Refused(_) | ExactStopFailure::RequestInvalid) => {
            Err(ReplacementStopFailure::Refused)
        }
        Err(ExactStopFailure::Unreachable(reason)) => {
            Err(ReplacementStopFailure::Retryable(format!(
                "{}: {reason}",
                HmuxSessionInspectionFailure::DescriptorUnavailable.code()
            )))
        }
        Err(ExactStopFailure::Failed(code)) => Err(ReplacementStopFailure::Retryable(code)),
    }
}

/// Retires an uncommitted native target carried in `replacement_authority`
/// before Repair starts any successor session beside it.
pub(super) async fn retire_native_replacement_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), TargetStartFailure> {
    let Some(AgentRuntimeReplacementAuthorityV1(AgentRuntimeBindingAuthorityV1::NativeCli {
        authority,
    })) = transition.replacement_authority.as_ref()
    else {
        return Ok(());
    };
    stop_replacement_target_with_id(
        state,
        authority,
        target_cleanup_identity(target_attempt_operation_id(transition)),
    )
    .await
    .map_err(|error| match error {
        ReplacementStopFailure::Refused => native_repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            NATIVE_REPLACEMENT_STOP_REFUSED_CODE,
        ),
        ReplacementStopFailure::Retryable(code) => TargetStartFailure::retryable(code),
    })
}

pub(super) async fn start_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    prepared_profile: PreparedProviderCredentialLaunchV1,
) -> Result<AgentRuntimeTransitionRecordV1, TargetStartFailure> {
    let NativeTargetLaunch {
        launch,
        workspace,
        environment,
        presentation_predecessor,
        background,
    } = target_launch(state, transition, &prepared_profile).await?;
    if let Some(proof) = background {
        proof.none_runs_at_start().await.map_err(move_refused)?;
    }
    retire_native_replacement_target(state, transition).await?;
    // Again with the request as it now stands: the handoff names its exact
    // digest, which a launch default changed since the stop also changes.
    // The source has stopped, so another holder found here changes nothing:
    // the target's create meets Hmux's own answer.
    handoff::prepare(
        state,
        transition,
        &launch,
        &environment,
        presentation_predecessor.as_ref(),
    )
    .await;
    let replacement_authority = retire_structured_replacement_source(state, transition).await?;
    // On another account the person's trust in the folder still stands. Where
    // it can't be carried, the provider asks.
    let _ = state
        .credential_profiles
        .carry_account_trust_to(&launch.provider_id, &prepared_profile, &workspace)
        .await;
    let launch_receipt = state
        .credential_aware_workflow_launcher
        .launch_with_provider_state(launch.clone(), environment, presentation_predecessor)
        .await
        .map_err(native_launch_failure)
        .map_err(|failure| {
            preserve_prepared_replacement(failure, replacement_authority.as_ref())
        })?;
    // The agent's new Host, for who may fetch what the person gives its
    // commands (#2843).
    state.credential_aware_workflow_launcher.give_started_host(
        transition.intent.source.agent_id.as_str(),
        &launch_receipt.session,
    );
    finish_target_start(
        state,
        transition,
        &launch,
        &workspace,
        launch_receipt,
        replacement_authority.as_ref(),
    )
    .await
}

async fn target_launch(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    prepared_profile: &PreparedProviderCredentialLaunchV1,
) -> Result<NativeTargetLaunch, TargetStartFailure> {
    let source = &transition.intent.source;
    let target_provider = transition.intent.target_provider_id();
    let provider_home = crate::provider_credential_profile::provider_state_directory(
        target_provider,
        prepared_profile.resolved(),
    );
    let launch = super::session_settings::successor_launch_selection(
        &transition.intent,
        provider_home.clone(),
        super::session_settings::relaunched_at_ms(state, source).await,
    )
    .await;
    let permission_mode = transition.intent.effective_permission_mode();
    let target_conversation = transition.intent.target_conversation_plan();
    let account_moved = match target_conversation.as_option() {
        Some(conversation) => {
            transition.intent.moves_account()
                || state
                    .store
                    .conversation_moved_account(target_provider, conversation)
                    .await
                    .map_err(|error| TargetStartFailure::retryable(store_error(error)))?
        }
        None => false,
    };
    let names_default_mode = state
        .store
        .agent_changed_provider_by_itself(&source.agent_id, Some(&transition.intent.operation_id))
        .await
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    // The launch defaults as they stand when the process starts: a resumed
    // session takes up a feature a person turned on or off since.
    let provider_defaults = state
        .store
        .provider_launch_defaults()
        .await
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    let request = dure_app::AgentProviderSessionLaunchRequestV1 {
        provider_id: target_provider,
        permission_mode: &permission_mode,
        model: launch.model.as_ref(),
        effort: launch.effort.as_ref(),
        provider_conversation_ref: target_conversation.as_option(),
        conversation_placeholder: hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
        account_moved,
        launch_features: provider_defaults.launch_features(target_provider),
        names_default_mode,
    };
    let mut provider = match &transition.intent.workspace_move {
        Some(movement) => state.agent_providers.project_move_session_launch_plan(
            request,
            std::path::Path::new(&movement.target_workspace.root_path),
        ),
        None => state.agent_providers.session_launch_plan(request),
    }
    .map_err(|error| {
        native_repair(
            AgentRuntimeTargetFailureKindV1::TargetInvalid,
            error.code.as_str(),
        )
    })?
    .ok_or_else(|| TargetStartFailure::retryable("agent_runtime_native_profile_unavailable"))?;
    super::session_settings::start_unwritten_conversation(
        transition,
        provider_home,
        &mut provider.launch.arguments,
    )
    .await;
    let provider_executable = crate::resolve_provider_executable(&provider.launch.executable)
        .map_err(|_| TargetStartFailure::retryable("agent_runtime_native_profile_unavailable"))?;
    let provider_executable = provider_executable
        .to_str()
        .ok_or_else(|| TargetStartFailure::retryable("agent_runtime_native_profile_unavailable"))?
        .to_owned();
    let background = super::project_move::preflight(state, &transition.intent)
        .await
        .map_err(move_refused)?;
    let (workspace_id, workspace) = if let Some(movement) = &transition.intent.workspace_move {
        (
            movement.target_workspace.workspace_id.to_string(),
            std::path::PathBuf::from(&movement.target_workspace.root_path),
        )
    } else {
        let (workspace_id, root) = wake_workspace(state, transition, source).await?;
        let folder = state
            .store
            .agent_runtime_transition_start_folder(&transition.intent.operation_id)
            .await
            .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
        (
            workspace_id,
            folder.map(std::path::PathBuf::from).unwrap_or(root),
        )
    };
    let working_directory = workspace
        .to_str()
        .ok_or_else(|| {
            TargetStartFailure::retryable(format!(
                "{}: the Agent's folder {} is not valid UTF-8",
                super::WORKSPACE_UNAVAILABLE,
                workspace.display()
            ))
        })?
        .to_owned();
    let identity = target_identity(target_attempt_operation_id(transition));
    let launch = WorkflowSessionLaunchRequestV1 {
        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").map_err(|_| {
            TargetStartFailure::retryable("agent_runtime_native_profile_unavailable")
        })?,
        launch_idempotency_key: identity.launch_idempotency_key,
        session_id: identity.session_id,
        workspace_id,
        provider_id: target_provider.clone(),
        provider_conversation_ref: transition
            .intent
            .target_conversation_plan()
            .as_option()
            .map(str::to_owned),
        permission_mode,
        provider_executable,
        provider_arguments: provider.launch.arguments,
        provider_resume: dure_app::WorkflowSessionResumePlanV1::from_arguments(
            provider.resume_arguments,
            &transition.intent.target_execution_profile,
        ),
        // Sent once the change commits (`successor_prompt`).
        initial_prompt: None,
        working_directory,
        prelaunch_command: None,
        first_run_prompts: provider.first_run_prompts,
        // The Host sees that this start goes on with an agent.
        unattended: false,
    };
    launch.validate().map_err(|_| {
        native_repair(
            AgentRuntimeTargetFailureKindV1::TargetInvalid,
            "agent_runtime_native_launch_invalid",
        )
    })?;
    Ok(NativeTargetLaunch {
        launch,
        workspace,
        environment: prepared_profile.environment(),
        presentation_predecessor: presentation_predecessor(transition)?,
        background,
    })
}

async fn finish_target_start(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    launch: &WorkflowSessionLaunchRequestV1,
    workspace: &std::path::Path,
    launch_receipt: WorkflowSessionLaunchReceiptV1,
    replacement_authority: Option<&AgentRuntimeReplacementAuthorityV1>,
) -> Result<AgentRuntimeTransitionRecordV1, TargetStartFailure> {
    if launch_receipt.validate_for_request(launch).is_err() {
        let session = &launch_receipt.session;
        return Err(cleanup_permanent_target_failure(
            state,
            transition,
            workspace,
            session,
            native_repair(
                AgentRuntimeTargetFailureKindV1::IdentityMismatch,
                "agent_runtime_native_target_identity_mismatch",
            ),
            replacement_authority,
        )
        .await);
    }
    let WorkflowSessionLaunchReceiptV1 {
        launch_idempotency_key,
        session,
    } = launch_receipt;
    let target_selection = transition
        .intent
        .target_selection_at(
            clock_at_least(transition.updated_at_ms).map_err(TargetStartFailure::retryable)?,
        )
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    let provisional_authority = match target_authority(
        state,
        transition,
        &session,
        &target_selection,
        transition
            .intent
            .target_conversation_plan()
            .as_option()
            .map(str::to_owned),
    )
    .await
    {
        Ok(authority) => authority,
        Err(failure) => {
            return Err(cleanup_permanent_target_failure(
                state,
                transition,
                workspace,
                &session,
                failure,
                replacement_authority,
            )
            .await);
        }
    };
    let inspection =
        match inspect_native_source(state, &target_selection, &provisional_authority).await {
            Ok(inspection) => inspection,
            Err(code) => {
                let failure = native_target_inspection_failure(code);
                return Err(cleanup_permanent_target_failure(
                    state,
                    transition,
                    workspace,
                    &session,
                    failure,
                    replacement_authority,
                )
                .await);
            }
        };
    if transition.intent.workspace_move.is_some()
        && (inspection.is_exited_exact()
            || !inspection.working_directory.as_ref().is_some_and(|cwd| {
                cwd.path == launch.working_directory
                    && cwd.terminal_epoch == inspection.terminal_epoch
            }))
    {
        return Err(cleanup_permanent_target_failure(
            state,
            transition,
            workspace,
            &session,
            native_repair(
                AgentRuntimeTargetFailureKindV1::IdentityMismatch,
                "agent_project_move_target_not_ready",
            ),
            replacement_authority,
        )
        .await);
    }
    let provider_conversation_id = match validate_target_observation(
        transition.intent.target_provider_id(),
        &transition.intent.target_conversation_plan(),
        &inspection,
    ) {
        Ok(provider_conversation_id) => provider_conversation_id,
        Err(()) => {
            return Err(cleanup_permanent_target_failure(
                state,
                transition,
                workspace,
                &session,
                native_repair(
                    AgentRuntimeTargetFailureKindV1::IdentityMismatch,
                    "agent_runtime_native_target_identity_mismatch",
                ),
                replacement_authority,
            )
            .await);
        }
    };
    let authority = match target_authority(
        state,
        transition,
        &session,
        &target_selection,
        provider_conversation_id,
    )
    .await
    {
        Ok(authority) => authority,
        Err(failure) => {
            return Err(cleanup_permanent_target_failure(
                state,
                transition,
                workspace,
                &session,
                failure,
                replacement_authority,
            )
            .await);
        }
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli { authority }),
            launch_idempotency_key: Some(launch_idempotency_key),
        },
    )
    .await
    .map_err(TargetStartFailure::retryable)
}

fn native_target_inspection_failure(failure: HmuxSessionInspectionFailure) -> TargetStartFailure {
    if failure.proves_identity_mismatch() {
        native_repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            failure.code(),
        )
    } else {
        TargetStartFailure::retryable(failure.code())
    }
}

fn native_launch_failure(failure: WorkflowSessionLaunchFailureV1) -> TargetStartFailure {
    match failure.disposition {
        WorkflowSessionLaunchFailureDispositionV1::Retryable => {
            TargetStartFailure::retryable(failure.code)
        }
        WorkflowSessionLaunchFailureDispositionV1::Rejected => {
            native_repair(AgentRuntimeTargetFailureKindV1::LaunchFailed, failure.code)
        }
    }
}

async fn target_authority(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    session: &WorkflowSessionGenerationV1,
    target: &AgentRuntimeSelectionV1,
    provider_conversation_id: Option<String>,
) -> Result<AgentCheckpointBindingAuthorityV1, TargetStartFailure> {
    let source = &transition.intent.source;
    let credential_reference_id = transition
        .intent
        .target_execution_profile
        .reference_id()
        .map(str::to_owned);
    let existing = state
        .store
        .agent_checkpoint_binding_authority(&source.agent_id)
        .await
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    if let Some(existing) = existing.as_ref().filter(|authority| {
        authority.binding.agent_id == source.agent_id
            && authority.binding.runtime_kind_id.as_str() == "runtime.hmux"
            && authority.binding.session_id == session.session_id
            && authority.binding.provider_conversation_id == provider_conversation_id
            && authority.binding.credential_reference_id == credential_reference_id
            && authority.runtime_workspace_id == session.workspace_id
            && authority.runner_principal == session.runner_principal
            && authority.runner_instance == session.runner_instance
            && authority.channel_epoch == session.channel_epoch
            && authority.host_instance_id == session.host_instance_id
            && authority.terminal_epoch == session.terminal_epoch
    }) {
        return Ok(existing.clone());
    }
    let binding_generation = existing.as_ref().map_or(Ok(1), |authority| {
        authority
            .binding
            .binding_generation
            .checked_add(1)
            .ok_or_else(|| {
                native_repair(
                    AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                    "agent_runtime_native_binding_failed",
                )
            })
    })?;
    let updated_at_ms = clock_at_least(
        existing
            .as_ref()
            .map_or(transition.updated_at_ms, |authority| {
                authority.updated_at_ms.max(transition.updated_at_ms)
            }),
    )
    .map_err(TargetStartFailure::retryable)?;
    let authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: source.agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").map_err(|_| {
                native_repair(
                    AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                    "agent_runtime_native_binding_failed",
                )
            })?,
            session_id: session.session_id.clone(),
            provider_conversation_id,
            credential_reference_id,
            binding_generation,
            bound_at_ms: updated_at_ms,
        },
        runtime_workspace_id: session.workspace_id.clone(),
        runner_principal: session.runner_principal.clone(),
        runner_instance: session.runner_instance.clone(),
        channel_epoch: session.channel_epoch.clone(),
        host_instance_id: session.host_instance_id.clone(),
        terminal_epoch: session.terminal_epoch.clone(),
        updated_at_ms,
    };
    AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: authority.clone(),
    }
    .validate_for_transition_target(target, &transition.intent.target_conversation_plan())
    .map_err(|_| {
        native_repair(
            AgentRuntimeTargetFailureKindV1::IdentityMismatch,
            "agent_runtime_native_target_identity_mismatch",
        )
    })?;
    Ok(authority)
}

fn validate_target_observation(
    target_provider: &dure_app::ProviderIdV1,
    provider_conversation: &AgentProviderConversationPlanV1,
    inspection: &HmuxSessionInspection,
) -> Result<Option<String>, ()> {
    if inspection.provider_id != target_provider.as_str() {
        return Err(());
    }
    // Hmux forgets the live identity projection after an immediate provider
    // exit, but the exact generation still comes from the managed-create
    // request that claimed this conversation. Commit its tombstone so ordinary
    // Terminal recovery can resume it instead of stranding SourceStopped.
    if inspection.is_exited_exact() {
        return Ok(provider_conversation.as_option().map(str::to_owned));
    }
    let observed = inspection
        .provider_conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.clone());
    if provider_conversation
        .as_option()
        .is_some_and(|expected| observed.as_deref() != Some(expected))
    {
        return Err(());
    }
    Ok(observed)
}

fn target_identity(operation_id: &OperationIdV1) -> dure_app::AgentRuntimeNativeLaunchIdentityV1 {
    dure_app::agent_runtime_native_launch_identity_v1(operation_id)
}

pub(super) fn legacy_target_launch_idempotency_key(
    operation_id: &OperationIdV1,
    session_id: &str,
) -> Result<String, String> {
    let identity = target_identity(operation_id);
    if identity.session_id != session_id {
        return Err("agent_runtime_native_target_identity_mismatch".into());
    }
    Ok(identity.launch_idempotency_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionProfileV1,
        ProviderIdV1, ProviderPermissionModeV1,
    };

    fn structured_source() -> AgentRuntimeSelectionV1 {
        AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn target_identity_is_stable_and_scoped_to_one_transition() {
        let first = target_identity(&OperationIdV1::new("runtime-transition-1").unwrap());
        let replay = target_identity(&OperationIdV1::new("runtime-transition-1").unwrap());
        let other = target_identity(&OperationIdV1::new("runtime-transition-2").unwrap());

        assert_eq!(first.launch_idempotency_key, replay.launch_idempotency_key);
        assert_eq!(first.session_id, replay.session_id);
        assert_ne!(first.launch_idempotency_key, other.launch_idempotency_key);
        assert_ne!(first.session_id, other.session_id);
        assert_eq!(
            legacy_target_launch_idempotency_key(
                &OperationIdV1::new("runtime-transition-1").unwrap(),
                &first.session_id,
            )
            .unwrap(),
            first.launch_idempotency_key,
        );
        assert!(
            legacy_target_launch_idempotency_key(
                &OperationIdV1::new("runtime-transition-1").unwrap(),
                &other.session_id,
            )
            .is_err()
        );
        let operation_id = OperationIdV1::new("runtime-transition-1").unwrap();
        assert!(
            dure_app::validate_agent_runtime_native_launch_identity_v1(
                &operation_id,
                &first.session_id,
                &first.launch_idempotency_key,
            )
            .is_ok()
        );
        assert!(
            dure_app::validate_agent_runtime_native_launch_identity_v1(
                &operation_id,
                "successor-session",
                "successor-create-key",
            )
            .is_ok()
        );
        assert!(
            dure_app::validate_agent_runtime_native_launch_identity_v1(
                &operation_id,
                &first.session_id,
                "successor-create-key",
            )
            .is_err()
        );
        assert!(
            dure_app::validate_agent_runtime_native_launch_identity_v1(
                &operation_id,
                "successor-session",
                &first.launch_idempotency_key,
            )
            .is_err()
        );
    }

    #[test]
    fn target_cleanup_is_fenced_to_the_exact_returned_generation() {
        let operation_id = OperationIdV1::new("runtime-transition-1").unwrap();
        let session = WorkflowSessionGenerationV1 {
            session_id: "target-session".into(),
            workspace_id: "target-workspace".into(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            runner_principal: "target-runner".into(),
            runner_instance: "target-instance".into(),
            channel_epoch: "7".into(),
            host_instance_id: "target-host".into(),
            terminal_epoch: "target-terminal".into(),
        };

        let Ok(request) = target_cleanup_request(&operation_id, &session) else {
            panic!("valid returned generation must produce an exact cleanup request")
        };

        assert_eq!(request.stop_id(), target_cleanup_identity(&operation_id));
        assert_eq!(request.session_id(), session.session_id);
        assert_eq!(request.workspace_id(), session.workspace_id);
        assert_eq!(request.expected_runner_principal(), Some("target-runner"));
        assert_eq!(request.expected_runner_instance(), Some("target-instance"));
        assert_eq!(request.expected_channel_epoch(), Some(7));
        assert_eq!(request.expected_host_instance_id(), Some("target-host"));
        assert_eq!(request.expected_terminal_epoch(), Some("target-terminal"));
    }

    #[test]
    fn exact_exited_target_remains_committable_after_live_identity_projection_is_gone() {
        let inspection: HmuxSessionInspection = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "session_class": "managed",
            "lifecycle": "exited",
            "provider_id": "claude",
            "runner_principal": "local-user",
            "runner_instance": "runner-1",
            "channel_epoch": "1",
            "host_instance_id": "host-1",
            "terminal_epoch": "terminal-1",
            "output_seq": "0",
            "health": "exited",
            "agentRuntimeState": null,
            "providerConversationIdentity": null
        }))
        .unwrap();

        assert!(
            validate_target_observation(
                &structured_source().provider_id,
                &AgentProviderConversationPlanV1::resume("conversation-1").unwrap(),
                &inspection,
            )
            .is_ok()
        );
    }

    #[test]
    fn stale_native_source_evidence_retains_the_source() {
        for code in [
            "agent_runtime_agent_unavailable",
            "agent_runtime_selection_stale",
            "agent_runtime_workspace_unavailable",
            "agent_runtime_workspace_unavailable: the Agent's folder /gone no longer exists",
        ] {
            assert!(matches!(
                source_context_failure(code.into()),
                SourceStopFailure::SourceRetained(_)
            ));
        }
        for failure in [
            HmuxSessionInspectionFailure::AuthorityStale,
            HmuxSessionInspectionFailure::RuntimeIdentityChanged,
            HmuxSessionInspectionFailure::DescriptorMismatch,
            HmuxSessionInspectionFailure::AgentRuntimeStateMismatch,
            HmuxSessionInspectionFailure::ProviderConversationIdentityMismatch,
        ] {
            assert!(matches!(
                source_inspection_failure(failure),
                SourceStopFailure::SourceRetained(_)
            ));
        }
        assert!(matches!(
            source_inspection_failure(HmuxSessionInspectionFailure::DescriptorUnavailable),
            SourceStopFailure::Failed(code) if code == "hmux_descriptor_unavailable"
        ));
    }

    #[test]
    fn native_target_inspection_maps_typed_identity_and_transport_failures() {
        assert!(matches!(
            native_target_inspection_failure(HmuxSessionInspectionFailure::DescriptorMalformed),
            TargetStartFailure::RepairRequired {
                failure,
                replacement_authority:
                    AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
                replacement_workspace: None,
            }
                if failure.kind == AgentRuntimeTargetFailureKindV1::IdentityMismatch
                    && failure.provider_code == "hmux_descriptor_malformed"
        ));
        assert!(matches!(
            native_target_inspection_failure(HmuxSessionInspectionFailure::DescriptorUnavailable),
            TargetStartFailure::Retryable(code) if code == "hmux_descriptor_unavailable"
        ));
    }
}
