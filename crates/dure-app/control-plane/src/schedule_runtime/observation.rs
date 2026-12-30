//! Read-only projection of the current runtime authority. Launch acceptance,
//! Host attention and the retained Dispatch report remain separate facts.
use super::*;
use crate::agent_conversation_outcome::ConversationAttention;
use crate::agent_runtime_projection::AgentRuntimeObservedV1;
use crate::agent_runtime_transition_apply::deferred::{MessageWake, message_wake};
use crate::agent_runtime_transition_apply::{
    native::login_reading_keeps_waiting, native_source_conversation,
};
use crate::hmux_session_inspection::AgentRuntimeAttention;
use dure_app::{
    AccountRecoveryCauseV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeTransitionStateV1,
    AgentSpawnJournalStore, ScheduleBlockReasonV1 as Reason, ScheduleLaunchStateV1,
    ScheduleProgressV1 as Progress,
};
use futures_util::{StreamExt, stream};

pub(super) async fn occurrences(
    state: &ServiceState,
    occurrences: &[ScheduleOccurrenceRecordV2],
    include_runtime: bool,
    form: ScheduleForm,
) -> Value {
    let ScheduleForm {
        progress,
        cleanup,
        account_keeps,
        ..
    } = form;
    // One shared budget bounds the whole history read, including stale Hosts.
    let budget = if cleanup {
        super::cleanup::TIMEOUT
    } else {
        Duration::from_millis(800)
    };
    let deadline = tokio::time::Instant::now() + budget;
    let values: Vec<Value> = stream::iter(occurrences.to_vec())
        .map(|occurrence| async move {
            let mut value = json!(occurrence);
            if account_keeps
                && occurrence.error_code.as_deref()
                    == Some(dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1)
                && let Ok(Some(target)) = state
                    .store
                    .schedule_occurrence_target(&occurrence.idempotency_key)
                    .await
                && let Some(template) = target.run_template()
                && let Ok(set) =
                    crate::project_accounts::effective_set_for_project(state, &template.project_id)
                && let Err(error) = crate::project_accounts::check_account_start(
                    state,
                    &set,
                    &template.provider_id,
                    &template.execution_profile,
                    now_ms().unwrap_or_default(),
                    false,
                )
                .await
                && let Some(details) = error.details
            {
                value["accountKeep"] = details;
            }
            if progress
                && !occurrence.run.as_ref().is_some_and(|run| run.completed)
                && let Some(Progress::Blocked { reason, .. }) = occurrence.progress
            {
                value["blockedReason"] = json!(reason);
            }
            if !include_runtime {
                return value;
            }
            if let Some(folder) = waits_about(state, &occurrence).await {
                value["runtime"] = json!({
                    "state": "unavailable",
                    "errorCode": crate::folder_questions::WAITING,
                    "folder": folder,
                    "observedAtMs": now_ms().unwrap_or(0),
                });
                return value;
            }
            let watched = match occurrence.agent_id {
                // A prompt that waits for its agent: how that agent stands
                // now says why.
                Some(_) => occurrence.launch_state == ScheduleLaunchStateV1::Pending,
                None => {
                    occurrence.launch_state == ScheduleLaunchStateV1::Started
                        && (cleanup || !occurrence.run.as_ref().is_some_and(|run| run.completed))
                }
            };
            if !watched {
                return value;
            }
            let observe = async {
                let observed = runtime(state, &occurrence).await;
                let fact = if cleanup {
                    super::cleanup::inspect(state, &occurrence).await
                } else {
                    None
                };
                (observed, fact)
            };
            let (observed, fact) = tokio::time::timeout_at(deadline, observe)
                .await
                .unwrap_or((Err("schedule_runtime_observation_timeout"), None));
            let (mut runtime, turn) = observed
                .unwrap_or_else(|code| (json!({"state": "unavailable", "errorCode": code}), None));
            // Paused schedules are no longer polled. A requested live read
            // can still show that a previously blocked Run went on to work.
            if value.get("blockedReason").is_some()
                && turn.is_some_and(|t| t.decision(occurrence.progress) == Progress::Progressed)
            {
                value = json!(occurrence);
            }
            runtime["observedAtMs"] = json!(now_ms().unwrap_or(0));
            value["runtime"] = runtime;
            if let Some(fact) = fact {
                value["cleanup"] = fact;
            }
            value
        })
        .buffered(8)
        .collect()
        .await;
    json!(values)
}

/// The folder a run has not started in because the person has yet to answer
/// whether to trust it.
pub(super) async fn waits_about(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
) -> Option<String> {
    if occurrence.launch_state != ScheduleLaunchStateV1::Pending {
        return None;
    }
    let operation = OperationIdV1::new(occurrence.operation_id.clone()?).ok()?;
    let (standing, _) = folder_questions::standing(state, &operation).await.ok()?;
    if standing == Standing::Settled {
        return None;
    }
    let start = folder_questions::held(state, &operation).await.ok()??;
    Some(start.folder)
}

async fn runtime(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
) -> Result<(Value, Option<Turn>), &'static str> {
    if let Some(agent) = &occurrence.agent_id {
        return Ok((prompted_agent_runtime(state, agent).await?, None));
    }
    let agent = spawned_agent(state, occurrence).await?;
    let _guard = state.agent_operations.acquire(&agent).await;
    stands(state, read(state, &agent).await?).await
}

async fn spawned_agent(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
) -> Result<dure_app::AgentIdV1, &'static str> {
    let operation = OperationIdV1::new(
        occurrence
            .operation_id
            .clone()
            .ok_or("schedule_runtime_unbound")?,
    )
    .map_err(|_| "schedule_runtime_unbound")?;
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .map_err(|_| "schedule_runtime_unavailable")?
        .ok_or("schedule_runtime_unbound")?;
    Ok(spawn.plan.agent_id)
}

/// The turn behind the display state. A queued Chat input can look busy
/// before any turn runs. A terminal can look idle after many finished turns.
#[derive(Default)]
pub(crate) struct Turn {
    sequence: u64,
    working: bool,
    gate: Option<Reason>,
}

impl Turn {
    pub(super) fn decision(&self, previous: Option<Progress>) -> Progress {
        let baseline = match previous {
            Some(Progress::Blocked {
                turn,
                reason: Reason::SignIn | Reason::UsageLimit,
            }) => turn,
            _ => 0,
        };
        if !matches!(self.gate, Some(Reason::SignIn | Reason::UsageLimit))
            && (self.working || self.sequence > baseline)
        {
            return Progress::Progressed;
        }
        if let Some(blocked @ Progress::Blocked { .. }) = previous {
            return blocked;
        }
        Progress::Blocked {
            reason: self.gate.unwrap_or(Reason::NoTurn),
            turn: self.sequence,
        }
    }
}

pub(super) async fn turn(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
) -> Option<Turn> {
    let agent = spawned_agent(state, occurrence).await.ok()?;
    let _guard = state.agent_operations.try_acquire(&agent)?;
    let observed = read(state, &agent).await.ok()?;
    if let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = &observed
        && matches!(
            **authority,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        )
        && !has_turn_hooks(selection.provider_id.as_str())
    {
        return None;
    }
    stands(state, observed).await.ok()?.1
}

fn account_gate(reason: dure_app::AgentTurnFailureReasonV1) -> Option<Reason> {
    match reason.account_recovery_cause()? {
        AccountRecoveryCauseV1::Limit => Some(Reason::UsageLimit),
        AccountRecoveryCauseV1::SignedOut => Some(Reason::SignIn),
    }
}

/// A runtime that hibernated: its agent sleeps until something wakes it.
const SLEEPING: &str = "schedule_runtime_sleeping";

/// The runtime state of one agent a schedule started, whichever interface it
/// runs on.
#[cfg(test)]
pub(crate) async fn agent_runtime(
    state: &ServiceState,
    agent: &dure_app::AgentIdV1,
) -> Result<Value, &'static str> {
    let _guard = state.agent_operations.acquire(agent).await;
    Ok(stands(state, read(state, agent).await?).await?.0)
}

/// The runtime state of the agent a schedule's prompt waits for. Asleep in a
/// terminal with its login at a usage limit, it says when that limit resets,
/// beside the code a client that predates it reads as asleep: the schedule
/// wakes it only then (#4000).
async fn prompted_agent_runtime(
    state: &ServiceState,
    agent: &dure_app::AgentIdV1,
) -> Result<Value, &'static str> {
    let _guard = state.agent_operations.acquire(agent).await;
    let observed = read(state, agent).await?;
    if let AgentRuntimeObservedV1::Transitioning { transition, .. } = &observed {
        let wake = message_wake(state, transition).await;
        if let MessageWake::WaitsUntil(resets_at_ms) = wake {
            return Ok(json!({
                "state": "unavailable",
                "errorCode": SLEEPING,
                "limitResetsAtMs": resets_at_ms,
            }));
        }
        if matches!(wake, MessageWake::Wakes)
            && let Ok(Some(_)) = state.first_setup_on_resume(&transition.intent, true).await
        {
            return Err(crate::provider_credential_profile::FIRST_SETUP_OPEN);
        }
    }
    Ok(stands(state, observed).await?.0)
}

/// What a runtime whose start failed says of itself while it waits for its
/// repair: that it failed, and whether on the agent's own login, as a provider
/// stopped at its sign-in says. A client that predates the code reads it as
/// any runtime that is changing.
pub(crate) fn waits_for_repair(transition: &dure_app::AgentRuntimeTransitionRecordV1) -> Value {
    let mut value = json!({
        "state": "unavailable",
        "errorCode": "schedule_runtime_repair_required",
    });
    let on_its_login = transition
        .target_failure
        .as_ref()
        .is_some_and(|failure| failure.kind.is_login_failure());
    if on_its_login {
        value["signedOut"] = json!(true);
    }
    value
}

/// The agent's runtime as its journal has it, read under the agent's lock.
async fn read(
    state: &ServiceState,
    agent: &dure_app::AgentIdV1,
) -> Result<AgentRuntimeObservedV1, &'static str> {
    crate::agent_runtime_projection::read_locked(state, agent)
        .await
        .map_err(|_| "schedule_runtime_unavailable")
}

/// How a runtime read under its agent's lock stands now.
async fn stands(
    state: &ServiceState,
    observed: AgentRuntimeObservedV1,
) -> Result<(Value, Option<Turn>), &'static str> {
    let (selection, authority) = match observed {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (selection, authority),
        // Idle hibernation and stops are named, so a finished run does not
        // read as an unknown runtime. Older clients still see them as
        // unavailable.
        AgentRuntimeObservedV1::Transitioning { transition, .. } if transition.is_dormant() => {
            return Err(SLEEPING);
        }
        // So is a start that failed and waits for its repair (#4001). The
        // journal keeps that failure, so it is read here each time.
        AgentRuntimeObservedV1::Transitioning { transition, .. }
            if transition.state == AgentRuntimeTransitionStateV1::RepairRequired =>
        {
            let value = waits_for_repair(&transition);
            let gate = if value["signedOut"] == true {
                Reason::SignIn
            } else {
                Reason::StartFailed
            };
            return Ok((
                value,
                Some(Turn {
                    gate: Some(gate),
                    ..Turn::default()
                }),
            ));
        }
        stopped if stopped.is_stopped() => return Err("schedule_runtime_stopped"),
        _ => return Err("schedule_runtime_not_stable"),
    };
    let authority = match *authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => authority,
        // The chat runtime has no terminal session to probe. Its conversation
        // says whether a turn is running, waiting on a person or failed.
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let page = super::conversation::read(state, &binding).await?;
            // Input behind a login its runtime could not be reattached on
            // waits on that error, which names that login, and stays queued
            // (#2662).
            let conversation = crate::agent_conversation_outcome::ConversationOutcome::read(
                &page,
                &state.agent_conversation_runtimes,
            )
            .activity;
            let display = json!({
                "state": "unavailable",
                "errorCode": "schedule_runtime_not_native",
                "conversation": conversation.schedule_observation(),
            });
            let gate = match conversation.attention {
                ConversationAttention::Error
                    if display["conversation"]["reasonCode"].is_string() =>
                {
                    Some(Reason::SignIn)
                }
                ConversationAttention::Error => page
                    .latest_failure
                    .as_ref()
                    .and_then(|failure| account_gate(failure.reason)),
                _ => None,
            };
            let turn = state
                .store
                .latest_agent_turn_started(&binding)
                .await
                .ok()
                .map(|sequence| Turn {
                    sequence: sequence.unwrap_or_default() as u64,
                    // A Chat question or approval comes from a turn.
                    working: page.active_turn.is_some() || !page.pending_requests.is_empty(),
                    gate,
                });
            return Ok((display, turn));
        }
    };
    let session = dure_app::WorkflowSessionGenerationV1::from_checkpoint_authority(
        &authority,
        &selection.provider_id,
    );
    let result = crate::query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &session.session_id,
        &session.workspace_id,
        &crate::authority_stop_fence(&authority),
    )
    .await;
    let observed = match result {
        Ok(observed) if observed.provider_id == session.provider_id.as_str() => observed,
        Ok(_) => return Err("hmux_descriptor_mismatch"),
        Err(error) => {
            return Ok((
                json!({"state": "unavailable", "session": session, "permissionMode": selection.permission_mode, "errorCode": error.code()}),
                None,
            ));
        }
    };
    let signed_out = observed.is_signed_out();
    let Some(runtime) = &observed.agent_runtime_state else {
        return Ok((
            json!({"state": "unavailable", "session": session, "permissionMode": selection.permission_mode, "errorCode": "hmux_agent_runtime_state_unavailable"}),
            None,
        ));
    };
    let mut value = json!({"state": "observed", "session": session, "permissionMode": selection.permission_mode,
        "lifecycle": runtime.lifecycle, "activity": runtime.activity, "attention": runtime.attention});
    // Beside its input request, so a client that predates it still reads
    // the occurrence as waiting for input.
    if signed_out {
        value["signedOut"] = json!(true);
    }
    let mut turn = terminal_turn(&observed);
    // Claude's limit dialog has no failure hook. Only the login's existing
    // reading can distinguish it from an ordinary terminal question.
    if let Some(turn) = &mut turn
        && turn.gate == Some(Reason::Question)
        && observed.terminal_dialog().is_some()
        && login_reading_keeps_waiting(
            state,
            &selection,
            native_source_conversation(&authority, &observed).as_deref(),
        )
        .await
    {
        turn.gate = Some(Reason::UsageLimit);
    }
    Ok((value, turn))
}

fn has_turn_hooks(provider: &str) -> bool {
    matches!(provider, "codex" | "claude") || dure_app::managed_hook_reports_activity_v1(provider)
}

pub(crate) fn terminal_turn(observed: &crate::HmuxSessionInspection) -> Option<Turn> {
    // The bundled providers always launch with their integration, even
    // before someone reviews Codex's hooks. An optional reporter may be
    // absent, so wait for the provider's own event in that case.
    let provider = observed.provider_id.as_str();
    if !has_turn_hooks(provider)
        || (dure_app::managed_hook_reports_activity_v1(provider)
            && !dure_app::managed_hook_integration_required_v1(provider)
            && !observed.provider_reported())
    {
        return None;
    }
    let runtime = observed.agent_runtime_state.as_ref()?;
    let signed_out = observed.is_signed_out();
    let gate = match runtime.attention {
        AgentRuntimeAttention::InputRequired if signed_out => Some(Reason::SignIn),
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => {
            Some(Reason::Question)
        }
        AgentRuntimeAttention::Error => runtime.turn_failure().and_then(account_gate),
        AgentRuntimeAttention::None => None,
    };
    let sequence = observed.turn_completed_count()?;
    Some(Turn {
        sequence,
        working: runtime.is_turn_running()
            || observed.has_background_work()
            || observed.last_turn_failure().is_some()
            || (sequence == 0 && observed.provider_conversation_identity.is_some()),
        gate,
    })
}
