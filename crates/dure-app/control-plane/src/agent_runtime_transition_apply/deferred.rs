//! Headless entry points reuse transition admission, fenced stop, and recovery.
use super::*;
use dure_app::{AgentQueuedTurnStore, AgentRuntimeTransitionWakeRequestV1, AgentStartCauseV1};

pub(crate) mod idle;
mod idle_policy;
mod reclamation;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HibernateBodyV1 {
    pub(crate) schema_version: u16,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) expected_source_revision: i64,
    #[serde(default)]
    pub(crate) expected_idle: Option<ObservedIdleV1>,
    /// Wake the same conversation once its stop is recorded, as a restart
    /// someone asked for, such as an update to the installed Host
    /// (`agent_runtime.hibernate.wake_after_stop.v1`). Never with
    /// `expected_idle`: an idle runtime nobody asked about stays asleep.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) wake_after_stop: bool,
    /// That restart waits for the prompts the provider scheduled to run
    /// later, as for running work: an Agent that holds them waits for its
    /// person (`agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1`).
    /// Only with `wake_after_stop`. Left out when false, so that the bodies
    /// an idle attempt's identity hashes stay as they were.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) scheduled_work_holds: bool,
    /// That restart may end running background work left after the provider's
    /// turn ended, while still refusing an active foreground turn, open
    /// attention, or unsent typed text
    /// (`agent_runtime.hibernate.wake_after_stop.stop_background.v1`). Only
    /// with `wake_after_stop` and never with `scheduled_work_holds`. Left out
    /// when false, so that existing attempt identities stay unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) stop_background_work: bool,
    /// Start an Agent whose session already ended by itself again, on this
    /// conversation or, where its person chose so, on a new one
    /// (`agent_runtime.hibernate.wake_after_stop.ended_conversation.v1`).
    /// Only with `wake_after_stop`, and with none of the other options: they
    /// are about a session that runs, and this never stops one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended_conversation: Option<EndedConversationV1>,
}

/// The conversation of an ended session, as the client that asks knows it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EndedConversationV1 {
    /// `null` starts a new conversation. Never left out: no answer is not
    /// the choice to start over.
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) id: Option<String>,
}

impl HibernateBodyV1 {
    fn activation(&self) -> admission::TargetActivation {
        if self.ended_conversation.is_some() {
            admission::TargetActivation::WakeEnded
        } else if self.wake_after_stop {
            admission::TargetActivation::WakeAfterStop {
                scheduled_work_holds: self.scheduled_work_holds,
                stop_background_work: self.stop_background_work,
            }
        } else {
            admission::TargetActivation::Deferred
        }
    }
}

/// Each way a hibernation can be asked for, with the domain of its attempt's
/// identity. The way is part of the request's identity: the same attempt sent
/// another way is a conflict, never a replay of what it did not ask for.
const HIBERNATION_WAYS: [(admission::TargetActivation, &[u8]); 5] = [
    (
        admission::TargetActivation::Deferred,
        b"dure-agent-runtime-hibernate-attempt/v1\0",
    ),
    (
        admission::TargetActivation::WakeAfterStop {
            scheduled_work_holds: false,
            stop_background_work: false,
        },
        b"dure-agent-runtime-hibernate-wake-after-stop-attempt/v1\0",
    ),
    (
        admission::TargetActivation::WakeAfterStop {
            scheduled_work_holds: true,
            stop_background_work: false,
        },
        b"dure-agent-runtime-hibernate-wake-after-stop-scheduled-holds-attempt/v1\0",
    ),
    (
        admission::TargetActivation::WakeAfterStop {
            scheduled_work_holds: false,
            stop_background_work: true,
        },
        b"dure-agent-runtime-hibernate-wake-after-stop-background-attempt/v1\0",
    ),
    (
        admission::TargetActivation::WakeEnded,
        b"dure-agent-runtime-hibernate-wake-ended-attempt/v1\0",
    ),
];

/// The idle observer supplies its original source, not a request to find a new
/// idle generation. The existing transition journal retains the admitted fence.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ObservedIdleV1 {
    pub(crate) source_authority: AgentRuntimeBindingAuthorityV1,
    pub(crate) runtime_revision: u64,
    pub(crate) observed_through_output_seq: u64,
}

impl ObservedIdleV1 {
    fn policy(&self) -> AgentRuntimeSourceStopPolicyV1 {
        AgentRuntimeSourceStopPolicyV1::PreserveObserved {
            runtime_revision: self.runtime_revision,
            observed_through_output_seq: self.observed_through_output_seq,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WakeBodyV1 {
    pub(crate) schema_version: u16,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) operation_id: OperationIdV1,
    pub(crate) expected_journal_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_provider_conversation_ref: Option<String>,
}

pub(crate) async fn hibernate(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    hibernate_locked(state, attempt_id, body, AgentStartCauseV1::Request).await
}

/// [`hibernate`], for a caller that holds the Agent's operation lock from
/// its own check on: a Chat's move to this build (#2553). `cause` is what
/// starts the Agent when it wakes after its stop.
pub(crate) async fn hibernate_locked(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
    cause: AgentStartCauseV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body.expected_source_revision < 1
        || (body.wake_after_stop && body.expected_idle.is_some())
        || (body.scheduled_work_holds && !body.wake_after_stop)
        || (body.stop_background_work && (!body.wake_after_stop || body.scheduled_work_holds))
        || body.ended_conversation.as_ref().is_some_and(|ended| {
            !body.wake_after_stop
                || body.scheduled_work_holds
                || body.stop_background_work
                || AgentProviderConversationPlanV1::from_option(ended.id.clone()).is_err()
        })
        || body.expected_idle.as_ref().is_some_and(|idle| {
            idle.runtime_revision == 0
                || idle.source_authority.provider_conversation_ref().is_none()
                || !matches!(
                    idle.source_authority,
                    AgentRuntimeBindingAuthorityV1::NativeCli { .. }
                )
        })
    {
        return Err("agent_runtime_hibernate_request_invalid".into());
    }
    if !state.is_mutation_authority() {
        return Err("recovering: backend authority is switching generations".into());
    }
    let source_stop_policy = if body.stop_background_work {
        AgentRuntimeSourceStopPolicyV1::Discard
    } else {
        body.expected_idle.as_ref().map_or(
            AgentRuntimeSourceStopPolicyV1::Preserve,
            ObservedIdleV1::policy,
        )
    };
    let activation = body.activation();
    let mut asked = None;
    for (way, domain) in HIBERNATION_WAYS {
        let identity = runtime_operation_identity(domain, &[attempt_id.as_bytes()])?;
        if way == activation {
            asked = Some(identity);
        } else if state
            .store
            .agent_runtime_transition_by_idempotency_key(&identity.1)
            .await
            .map_err(store_error)?
            .is_some()
        {
            return Err("agent_runtime_transition_idempotency_conflict".into());
        }
    }
    let Some((operation_id, idempotency_key)) = asked else {
        return Err("agent_runtime_hibernate_request_invalid".into());
    };
    if let Some(existing) = state
        .store
        .agent_runtime_transition_by_idempotency_key(&idempotency_key)
        .await
        .map_err(store_error)?
    {
        if existing.intent.source.agent_id != body.agent_id
            || existing.intent.source.revision != body.expected_source_revision
            || existing.deferred_target.is_none()
            || existing.intent.source_stop_policy != source_stop_policy
            || body
                .expected_idle
                .as_ref()
                .is_some_and(|idle| existing.intent.source_authority != idle.source_authority)
            || body.ended_conversation.as_ref().is_some_and(|ended| {
                existing.intent.provider_conversation_ref.as_option() != ended.id.as_deref()
            })
        {
            return Err("agent_runtime_transition_idempotency_conflict".into());
        }
        // Response loss never authorizes another stop, including after wake.
        // The replay answers as the request's own drive did, read back from
        // its journal; one in flight or committed answers with the projection.
        if let Some(outcome) = replayed_outcome(&existing, body.wake_after_stop) {
            hibernate_answer(body.wake_after_stop, outcome)?;
        }
        return inspect_projection_locked(state, body.agent_id)
            .await
            .map_err(Into::into);
    }
    // The change its Agent keeps for its rest goes first (#3902). It
    // restarts the Agent, so the restart an update asks for is that one and
    // not a second: the answer is what the Agent runs on now. A sleep finds
    // the revision it named gone and is refused as for any other change.
    // The start of an ended session never takes one that runs, so there the
    // change goes on waiting.
    if body.ended_conversation.is_none()
        && at_rest::try_locked(state, &body.agent_id, at_rest::Look::AtRest).await
            == at_rest::Tried::Applied
        && body.wake_after_stop
    {
        return inspect_projection_locked(state, body.agent_id)
            .await
            .map_err(Into::into);
    }
    let (source, authority) =
        match crate::agent_runtime_projection::read_locked(state, &body.agent_id).await? {
            crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            } => (selection, authority),
            _ => return Err("agent_runtime_hibernate_source_unavailable".into()),
        };
    if (body.stop_background_work || body.ended_conversation.is_some())
        && !matches!(
            &*authority,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        )
    {
        return Err("agent_runtime_hibernate_request_invalid".into());
    }
    if let Some(expected) = &body.expected_idle {
        if expected.source_authority != *authority
            || source.revision != body.expected_source_revision
        {
            return Err("agent_runtime_transition_conflict".into());
        }
    }
    let target_execution_profile = match (&*authority, &source.execution_profile) {
        (
            AgentRuntimeBindingAuthorityV1::NativeCli { .. },
            AgentExecutionProfileV1::CredentialReference {
                reference_id,
                credential_generation: None,
            },
        ) => {
            // Legacy adoption knows the logical account, not the generation
            // used by the running process. Pin only its future resume target;
            // normal admission and launch still verify the registered directory.
            let registered = state
                .credential_profiles
                .registered_reference(&source.provider_id, reference_id)
                .await
                .map_err(|error| error.code().to_string())?;
            Some(AgentExecutionProfileV1::CredentialReference {
                reference_id: reference_id.clone(),
                credential_generation: Some(registered.profile().credential_generation.clone()),
            })
        }
        _ => None,
    };
    let transition_body = AgentRuntimeTransitionApplyBodyV1 {
        schema_version: body.schema_version,
        agent_id: body.agent_id.clone(),
        expected_source_revision: Some(body.expected_source_revision),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy,
        only_if_ended: false,
        share_conversations: false,
        target_interaction_profile: source.interaction_profile,
        target_execution_profile,
        target_launch_selection: None,
        target_provider_id: None,
    };
    let admission = admission::load_or_admit_with_activation(
        state,
        &transition_body,
        operation_id,
        idempotency_key,
        &request_replay::fingerprint(&transition_body)?,
        activation,
        body.ended_conversation.as_ref(),
        &at_rest::AtRest::none(),
    )
    .await?;
    let AdmissionOutcome::Transition(transition, prepared) = admission else {
        return Err("agent_runtime_transition_conflict".into());
    };
    state.agent_runtime_recovery_wake.notify_one();
    // A stop that woke its runtime goes on to start it here, as recovery
    // would after a restart.
    let outcome = drive_prepared(
        state,
        *transition,
        prepared.map(|prepared| *prepared),
        Some(cause),
    )
    .await?;
    hibernate_answer(body.wake_after_stop, outcome)?;
    inspect_projection_locked(state, body.agent_id)
        .await
        .map_err(Into::into)
}

/// What a hibernation answers for the outcome of its drive, the first time
/// and on a replay. A retained source is a refusal, not a successful
/// hibernation; only the deferred stop boundary is projected as sleeping. A
/// restart whose wake the store refused sleeps as any hibernation does, and
/// the request that asked for the restart is told so.
fn hibernate_answer(
    wake_after_stop: bool,
    outcome: TransitionDriveOutcome,
) -> Result<(), crate::BackendDispatchError> {
    if wake_after_stop || !matches!(outcome, TransitionDriveOutcome::Deferred) {
        drive_outcome(outcome)?;
    }
    Ok(())
}

/// The outcome a hibernation's own drive ended at, read back from its journal
/// as the driver reads it, without effects. A plain hibernation's drive ends
/// at the stop, so what a later wake did is not its outcome.
fn replayed_outcome(
    journal: &AgentRuntimeTransitionRecordV1,
    wake_after_stop: bool,
) -> Option<TransitionDriveOutcome> {
    match journal.state {
        AgentRuntimeTransitionStateV1::SourceRetained => Some(
            TransitionDriveOutcome::SourceRetained(RetainedReason::of(journal)),
        ),
        AgentRuntimeTransitionStateV1::SourceStopped if journal.is_dormant() => {
            Some(TransitionDriveOutcome::Deferred)
        }
        AgentRuntimeTransitionStateV1::RepairRequired if wake_after_stop => {
            Some(TransitionDriveOutcome::RepairRequired)
        }
        AgentRuntimeTransitionStateV1::Superseded if wake_after_stop => {
            Some(TransitionDriveOutcome::Superseded)
        }
        _ => None,
    }
}

pub(crate) async fn wake(
    state: &ServiceState,
    attempt_id: &str,
    body: WakeBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body.expected_journal_revision < 1
    {
        return Err("agent_runtime_wake_request_invalid".into());
    }
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    if !state.is_mutation_authority() {
        return Err("recovering: backend authority is switching generations".into());
    }
    let current = state
        .store
        .agent_runtime_transition(&body.operation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_runtime_wake_transition_unavailable".to_string())?;
    if current.intent.source.agent_id != body.agent_id {
        return Err("agent_runtime_transition_conflict".into());
    }
    // A historical pane cannot wake a different conversation and only discover
    // that mismatch after launch. The journal remains the identity authority.
    if body
        .expected_provider_conversation_ref
        .as_deref()
        .is_some_and(|expected| {
            current.intent.provider_conversation_ref.as_option() != Some(expected)
        })
    {
        return Err("agent_runtime_transition_conflict".into());
    }
    // Bind replay to the exact journal cycle and revision, as repair does. An
    // earlier input cannot authorize a later hibernation of this same Agent.
    let canonical = serde_json::to_string(&body)
        .map_err(|_| "agent_runtime_wake_request_invalid".to_string())?;
    let (wake_operation_id, _) = runtime_operation_identity(
        b"dure-agent-runtime-wake-attempt/v1\0",
        &[canonical.as_bytes(), attempt_id.as_bytes()],
    )?;
    let authorization = authorize_wake_locked(
        state,
        &current,
        body.expected_journal_revision,
        wake_operation_id,
    )
    .await?;
    if let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(transition) = authorization {
        state.agent_runtime_recovery_wake.notify_one();
        drive_outcome(drive_locked(state, transition, Some(AgentStartCauseV1::Request)).await?)?;
    }
    inspect_projection_locked(state, body.agent_id)
        .await
        .map_err(Into::into)
}

/// The transition runtime recovery drives for an Agent, held under its lock.
/// A dormant Chat runtime whose conversation holds queued input is woken
/// where it stopped, as `wake` does when a person asks, so that input starts
/// once its provider runs again: whoever queued it, such as `dure send`
/// through the app, the composer or a Message the backend writes, like a
/// child's result (#2071). Any other transition is returned as it is; a
/// dormant runtime nobody gave input to stays asleep. The cause says that the
/// input starts the Agent.
pub(crate) async fn wake_for_queued_input(
    state: &ServiceState,
    transition: AgentRuntimeTransitionRecordV1,
) -> Result<(AgentRuntimeTransitionRecordV1, Option<AgentStartCauseV1>), crate::BackendDispatchError>
{
    let Some(conversation) = transition.dormant_conversation() else {
        return Ok((transition, None));
    };
    if !state
        .store
        .has_queued_agent_turns(&conversation.interaction_session_id)
        .await
        .map_err(store_error)?
    {
        return Ok((transition, None));
    }
    let woken = wake_once(
        state,
        &transition,
        b"dure-agent-runtime-queued-input-wake/v1\0",
    )
    .await?;
    Ok((woken, Some(AgentStartCauseV1::Message)))
}

/// Wakes a terminal Agent that hibernated, where it stopped, for the prompt
/// its schedule keeps for it (#3508). A terminal has no queue whose input
/// wakes it, as a Chat's does ([`wake_for_queued_input`]), so the schedule
/// wakes it as `wake` does when a person opens the Agent, and is what started
/// it. Runtime recovery finishes a start that breaks off here. The schedule
/// hands its prompt on once the Agent runs. Only a runtime that hibernated
/// while it ran is woken: an Agent that was ended stays its person's to start
/// (#3249), and nothing is asked of one that runs, is changing runtime or
/// needs repair. One whose provider takes no typed prompt before its first
/// turn sleeps on, since it would be started for nothing, and so does one
/// whose login is at its usage limit, until that limit resets or account
/// recovery may move it ([`scheduled_wake`]). An Agent another operation
/// holds is left to it: the schedule asks again at its next tick.
pub(crate) async fn wake_for_scheduled_prompt(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(), crate::BackendDispatchError> {
    let Some(_guard) = state.agent_operations.try_acquire(agent_id) else {
        return Ok(());
    };
    if !state.is_mutation_authority() {
        return Err("recovering: backend authority is switching generations".into());
    }
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
        transition,
        source_close: None,
    } = crate::agent_runtime_projection::read_locked(state, agent_id).await?
    else {
        return Ok(());
    };
    let ScheduledWake::Wakes = scheduled_wake(state, &transition).await else {
        return Ok(());
    };
    let woken = wake_once(
        state,
        &transition,
        b"dure-agent-runtime-scheduled-prompt-wake/v1\0",
    )
    .await?;
    state.agent_runtime_recovery_wake.notify_one();
    let start = || drive_locked(state, woken, Some(AgentStartCauseV1::Schedule));
    drive_outcome(crate::boxed_operation(start).await?)?;
    Ok(())
}

/// What a schedule's prompt does with an Agent whose runtime is changing.
pub(crate) enum ScheduledWake {
    /// It wakes the Agent now.
    Wakes,
    /// It wakes the Agent once the usage limit of its login has reset, at
    /// this time.
    WaitsUntil(i64),
    /// It leaves the Agent to whoever wakes or repairs it.
    Never,
}

/// What a schedule's prompt does with the Agent in `transition`. It wakes
/// one that hibernated while it ran in a terminal, on a provider that takes
/// a typed prompt before its first turn. One whose login this host's latest
/// usage reading found used up sleeps on until that window resets (#4000):
/// started now, its turn would only stop at the limit. Each tick of the
/// schedule reads the limit again. Where account recovery would move the
/// Agent to another login at that limit, it is woken all the same: only
/// recovery ranks the logins, and it takes the Agent from the limit its turn
/// stops at. A clock, a reading or a policy that cannot be read holds
/// nothing.
pub(crate) async fn scheduled_wake(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> ScheduledWake {
    let intent = &transition.intent;
    let provider_id = intent.target_provider_id();
    let in_a_terminal = matches!(
        intent.source_authority,
        AgentRuntimeBindingAuthorityV1::NativeCli { .. }
    );
    let prompted_at_start = crate::interaction_wake::reaches_a_fresh_process(provider_id.as_str());
    if !transition.is_dormant() || !in_a_terminal || !prompted_at_start {
        return ScheduledWake::Never;
    }
    let Ok(now) = now_ms() else {
        return ScheduledWake::Wakes;
    };
    let launch = intent.effective_launch_selection();
    let model = launch.model.as_ref().map(|model| model.as_str());
    let login = &intent.target_execution_profile;
    let logins = &state.credential_profiles;
    let reset = logins.observe_launch_limit_reset(provider_id, login, model, now);
    let Some(resets_at_ms) = reset.await else {
        return ScheduledWake::Wakes;
    };
    let agent_id = &intent.source.agent_id;
    match crate::agent_recovery::moves_at_a_limit(state, agent_id, provider_id, now).await {
        Some(false) => ScheduledWake::WaitsUntil(resets_at_ms),
        _ => ScheduledWake::Wakes,
    }
}

/// Records in `asleep`'s journal the wake `cause` asks for, and answers the
/// journal as that wake leaves it. The wake is named after the sleep, which
/// is the journal at this revision, so a cause asks for it once.
async fn wake_once(
    state: &ServiceState,
    asleep: &AgentRuntimeTransitionRecordV1,
    cause: &[u8],
) -> Result<AgentRuntimeTransitionRecordV1, crate::BackendDispatchError> {
    let (wake_operation_id, _) = runtime_operation_identity(
        cause,
        &[
            asleep.intent.operation_id.as_str().as_bytes(),
            &asleep.journal_revision.to_be_bytes(),
        ],
    )?;
    let (AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken)
    | AgentRuntimeTransitionEffectAuthorizationV1::Replayed(woken)) =
        authorize_wake_locked(state, asleep, asleep.journal_revision, wake_operation_id).await?;
    Ok(woken)
}

/// Records in `current`'s journal, at `expected_journal_revision`, that
/// `wake_operation_id` wakes its dormant runtime. The journal refuses a
/// runtime that is no longer that dormant one. A Chat whose provider this host
/// does not have now stays asleep: once woken, it could not be stopped until
/// its provider started.
async fn authorize_wake_locked(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
    expected_journal_revision: i64,
    wake_operation_id: OperationIdV1,
) -> Result<AgentRuntimeTransitionEffectAuthorizationV1, crate::BackendDispatchError> {
    if current.dormant_conversation().is_some() {
        state
            .structured_runtimes
            .new_session_availability(&current.intent.source.provider_id)
            .map_err(crate::structured_provider_runtime_error)?;
    }
    state
        .store
        .authorize_agent_runtime_transition_wake(&AgentRuntimeTransitionWakeRequestV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: current.intent.operation_id.clone(),
            expected_journal_revision,
            wake_operation_id,
            woken_at_ms: clock_at_least(current.updated_at_ms)?,
        })
        .await
        .map_err(|error| store_error(error).into())
}
