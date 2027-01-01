//! Headless entry points reuse transition admission, fenced stop, and recovery.
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds, Resting};
use crate::child_result_delivery::ChildParent;
use dure_app::{AgentQueuedTurnStore, AgentRuntimeTransitionWakeRequestV1, AgentStartCauseV1};
use tokio::sync::OwnedMutexGuard;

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
    /// The processes the person agreed to lose by that restart, exactly as
    /// `backgroundProcesses` of `agent_runtime.at_rest.inspect` named them
    /// (#4681). Once the old session has ended, Dure stops those of them that
    /// it noted itself right before (`left_work`). Only with
    /// `stop_background_work`. It needs no capability of its own: only a
    /// backend that answered with that list is sent one. Left out when empty,
    /// which stops none, so that existing attempt identities stay unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) stop_processes: Vec<left_work::AgreedProcessV1>,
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

const WAKE_ENDED_DOMAIN: &[u8] = b"dure-agent-runtime-hibernate-wake-ended-attempt/v1\0";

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
    (admission::TargetActivation::WakeEnded, WAKE_ENDED_DOMAIN),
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
    /// Wake it for this Message (`agent_runtime.wake.message.v1`). Left out when there is none, so
    /// that a plain wake keeps the identity it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<WakeMessageV1>,
}

/// What a sender has for an Agent that rests in its terminal.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WakeMessageV1 {
    /// A Message the backend gives it.
    Given { title: String, text: String },
    /// One the sender opens itself, in the inbox of the Session the answer
    /// names, to follow it there (`dure send --track`).
    Follows,
}

pub(crate) async fn hibernate(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    hibernate_locked(state, attempt_id, body, AgentStartCauseV1::Request).await
}

/// What became of the processes that the restart `body` asked for under
/// `attempt_id` was to stop. `None` where it carried no list, or made no stop
/// of its own that this backend still knows of.
pub(crate) async fn after_agreed(
    state: &ServiceState,
    attempt_id: &str,
    body: &HibernateBodyV1,
) -> Option<left_work::AfterStopV1> {
    if body.stop_processes.is_empty() {
        return None;
    }
    let activation = body.activation();
    let (_, domain) = HIBERNATION_WAYS
        .iter()
        .find(|(way, _)| *way == activation)?;
    let (operation, _) = runtime_operation_identity(domain, &[attempt_id.as_bytes()]).ok()?;
    left_work::after_agreed(state, &operation).await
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
    // Keep the shared transition future off the caller's stack. The idle
    // and explicit hibernation paths can both be nested in a larger turn.
    Box::pin(change_locked(state, attempt_id, body, cause, false, None)).await
}

/// [`hibernate_locked`] for automatic idle rest retries: when a retry hits the
/// same `SourceRetained` reason already recorded, its admitted row is discarded
/// instead of appending another `source_retained` row.
pub(super) async fn hibernate_locked_with_repeat(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
    cause: AgentStartCauseV1,
    repeat_retained_reason: Option<&str>,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    Box::pin(change_locked(
        state,
        attempt_id,
        body,
        cause,
        false,
        repeat_retained_reason,
    ))
    .await
}

/// Only a persisted handover can choose a fresh successor. Nothing in an
/// external hibernate request (including its attempt ID) can select it.
pub(crate) async fn handover_locked(
    state: &ServiceState,
    action: &dure_app_sqlite::ContextAction,
) -> Result<(), crate::BackendDispatchError> {
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: action.agent.clone(),
        expected_source_revision: action.revision,
        expected_idle: None,
        wake_after_stop: true,
        scheduled_work_holds: true,
        stop_background_work: false,
        stop_processes: Vec::new(),
        ended_conversation: None,
    };
    change_locked(
        state,
        &action.key,
        body,
        AgentStartCauseV1::Request,
        true,
        None,
    )
    .await
    .map(|_| ())
}

async fn change_locked(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
    cause: AgentStartCauseV1,
    handover: bool,
    repeat_retained_reason: Option<&str>,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body.expected_source_revision < 1
        || (body.wake_after_stop && body.expected_idle.is_some())
        || (body.scheduled_work_holds && !body.wake_after_stop)
        || (body.stop_background_work && (!body.wake_after_stop || body.scheduled_work_holds))
        || (!body.stop_processes.is_empty() && !body.stop_background_work)
        || body.stop_processes.len() > left_work::MOST_AGREED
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
        let identity = if handover && way == activation {
            (
                runtime_operation_identity(b"dure-handover/v1", &[attempt_id.as_bytes()])?.0,
                attempt_id.to_owned(),
            )
        } else {
            runtime_operation_identity(domain, &[attempt_id.as_bytes()])?
        };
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
    if !handover
        && body.ended_conversation.is_none()
        && at_rest::try_locked(state, &body.agent_id, at_rest::Look::AtRest)
            .await
            .restarted()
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
        target_execution_profile: None,
        target_launch_selection: None,
        target_provider_id: None,
    };
    let admission = admission::load_or_admit_with_activation(
        state,
        &transition_body,
        (operation_id, idempotency_key),
        &request_replay::fingerprint(&transition_body)?,
        activation,
        body.ended_conversation.as_ref(),
        (&at_rest::AtRest::none(), None, None),
    )
    .await?;
    let AdmissionOutcome::Transition(transition, prepared) = admission else {
        return Err("agent_runtime_transition_conflict".into());
    };
    state
        .left_work
        .agree(&transition.intent.operation_id, &body.stop_processes);
    state.agent_runtime_recovery_wake.notify_one();
    // A stop that woke its runtime goes on to start it here, as recovery
    // would after a restart.
    let outcome = drive::drive_prepared_with_repeat(
        state,
        *transition,
        prepared.map(|prepared| *prepared),
        Some(cause),
        repeat_retained_reason,
    )
    .await?;
    hibernate_answer(body.wake_after_stop, outcome)?;
    inspect_projection_locked(state, body.agent_id)
        .await
        .map_err(Into::into)
}

/// Retry an ended conversation whose wake was rejected. The caller still
/// holds the Agent lock. Replacement admission transfers the stopped source
/// and leaves any change waiting for rest alone.
pub(crate) async fn retry_ended_locked(
    state: &ServiceState,
    attempt_id: &str,
    current: &AgentRuntimeTransitionRecordV1,
) -> Result<(), crate::BackendDispatchError> {
    // A lost answer to the original wake must not turn into a new attempt.
    // Subsequent attempts are replayed by apply_locked itself.
    let (_, key) = runtime_operation_identity(WAKE_ENDED_DOMAIN, &[attempt_id.as_bytes()])?;
    if state
        .store
        .agent_runtime_transition_by_idempotency_key(&key)
        .await
        .map_err(store_error)?
        .is_some()
    {
        return Ok(());
    }
    let source = &current.intent.source;
    apply_locked(
        state,
        attempt_id,
        AgentRuntimeTransitionApplyBodyV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: source.agent_id.clone(),
            expected_source_revision: Some(source.revision),
            expected_operation_id: Some(current.intent.operation_id.clone()),
            expected_journal_revision: None,
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: true,
            share_conversations: false,
            target_interaction_profile: source.interaction_profile,
            target_execution_profile: None,
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await?;
    Ok(())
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
    wake_reporting(state, attempt_id, body, None).await
}

pub(crate) async fn wake_reporting(
    state: &ServiceState,
    attempt_id: &str,
    body: WakeBodyV1,
    prompt: Option<&mut crate::first_prompt::FirstPrompt>,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body.expected_journal_revision < 1
    {
        return Err("agent_runtime_wake_request_invalid".into());
    }
    let guard = state.agent_operations.acquire(&body.agent_id).await;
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
    if let Some(message) = body.message.clone() {
        let given = matches!(message, WakeMessageV1::Given { .. });
        let _guard = wake_with_message(state, attempt_id, &body, message, guard, prompt).await?;
        return inspect_projection_locked(state, body.agent_id)
            .await
            .map_err(|error| {
                // Any other refusal says that the Message went nowhere.
                if given {
                    crate::BackendDispatchError::terminal(GIVEN_UNREAD).with_message(
                        "the agent has the message, but its runtime could not be read",
                    )
                } else {
                    error.into()
                }
            });
    }
    // Bind replay to the exact journal cycle and revision, as repair does. An
    // earlier input cannot authorize a later hibernation of this same Agent.
    let canonical = serde_json::to_string(&body)
        .map_err(|_| "agent_runtime_wake_request_invalid".to_string())?;
    let (wake_operation_id, _) = runtime_operation_identity(
        b"dure-agent-runtime-wake-attempt/v1\0",
        &[canonical.as_bytes(), attempt_id.as_bytes()],
    )?;
    if let Some(dure_app::AgentRuntimeDeferredTargetV1::Requested { operation_id, .. }) =
        &current.deferred_target
        && operation_id != &wake_operation_id
        && let Some(holder) = held_wake::session(state, &current).await
    {
        return Err(held_wake::refusal(&holder));
    }
    let authorization = authorize_wake_locked(
        state,
        &current,
        body.expected_journal_revision,
        wake_operation_id,
    )
    .await?;
    if let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(transition) = authorization {
        state.agent_runtime_recovery_wake.notify_one();
        match drive_locked(state, transition, Some(AgentStartCauseV1::Request)).await {
            Ok(outcome) => {
                drive_outcome(outcome)?;
            }
            Err(code) => {
                if code == hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
                    && let Some(session) =
                        held_wake::session_for_operation(state, &body.operation_id)
                {
                    return Err(held_wake::refusal(&session));
                }
                return Err(code.into());
            }
        }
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

/// Gives a sender's Message to the terminal Agent that rests at `body`'s
/// operation, which wakes it (#3928). The sender waits for the answer, so
/// what keeps the Agent asleep is refused at once with its reason, and
/// nothing is kept. Of two Messages to one sleep, the second finds the Agent
/// the first woke, starts nothing and is given to it too. The Message goes to
/// the inbox of the Session the Agent runs in now, under `attempt_id`, so an
/// attempt asked again gives it once.
///
/// It takes the Agent's operation in `guard` and gives it back at the end.
/// Between two tries to type the Message it lets go of it, so a Stop asked for
/// meanwhile goes first, and the sender is told that the Message wasn't given.
async fn wake_with_message(
    state: &ServiceState,
    attempt_id: &str,
    body: &WakeBodyV1,
    message: WakeMessageV1,
    mut guard: OwnedMutexGuard<()>,
    mut prompt: Option<&mut crate::first_prompt::FirstPrompt>,
) -> Result<OwnedMutexGuard<()>, crate::BackendDispatchError> {
    use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};

    // Before the start: an inbox that refused it later would have woken the
    // Agent for nothing.
    if let WakeMessageV1::Given { title, text } = &message
        && (title.trim().is_empty()
            || text.trim().is_empty()
            || title.len() > agent_orchestration::domain::MAX_TITLE_BYTES
            || title.len() + text.len() > agent_orchestration::domain::MAX_MARKDOWN_BYTES)
    {
        return Err("agent_runtime_wake_request_invalid".into());
    }
    let started = match read_locked(state, &body.agent_id).await? {
        AgentRuntimeObservedV1::Stable { selection, .. }
            if selection.selected_by_operation_id.as_ref() == Some(&body.operation_id) =>
        {
            false
        }
        AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close: None,
        } if transition.intent.operation_id == body.operation_id => {
            if transition.is_dormant()
                && transition.journal_revision != body.expected_journal_revision
            {
                return Err("agent_runtime_transition_conflict".into());
            }
            // Nothing could follow a Message there.
            if matches!(message, WakeMessageV1::Follows)
                && !rested_with_an_inbox(state, &transition).await
            {
                return Err(crate::BackendDispatchError::terminal(WITHOUT_INBOX)
                    .with_message("the agent rests and has no inbox to follow a message in"));
            }
            start_for_message_locked(state, *transition, AgentStartCauseV1::Message).await?;
            true
        }
        _ => return Err("agent_runtime_transition_conflict".into()),
    };
    let WakeMessageV1::Given { title, text } = message else {
        return Ok(guard);
    };
    let (operation_id, _) = runtime_operation_identity(
        b"dure-agent-runtime-wake-message/v1\0",
        &[body.operation_id.as_str().as_bytes(), attempt_id.as_bytes()],
    )?;
    let recipient = ChildParent::Agent {
        agent_id: body.agent_id.clone(),
        session: None,
    };
    let ids = || InboxMessageIds {
        interaction_id: format!("message.wake.{}", operation_id.as_str()),
        input_id: format!("wake-{}", operation_id.as_str()),
    };
    let mut tries = 0;
    loop {
        let inbox = AgentInbox::of(state, &recipient)
            .await?
            .ok_or("agent_runtime_transition_conflict")?;
        // A terminal that just started takes no typed Message until its
        // provider is up, and nothing else keeps this one: the Host keeps
        // only the first one, and not for every provider.
        let typed = matches!(inbox, AgentInbox::Terminal(_));
        let message = InboxMessage {
            ids: ids(),
            title: title.clone(),
            markdown: text.clone(),
            from: None,
            hearing: Hearing::OwnTurn,
            chat_notice: None,
        };
        let first = started && tries == 0;
        let given = inbox
            .deliver_with(state, message, first, None, prompt.as_deref_mut())
            .await;
        tries += 1;
        if given.is_ok() || !typed || tries == TYPED_TRIES {
            return given.map(|()| guard);
        }
        drop(guard);
        tokio::time::sleep(TYPED_RETRY).await;
        guard = state.agent_operations.acquire(&body.agent_id).await;
        if !state.is_mutation_authority() {
            return Err("recovering: backend authority is switching generations".into());
        }
        // Whoever stopped the Agent and started it again meanwhile has another
        // runtime, which this Message wasn't given for.
        match read_locked(state, &body.agent_id).await? {
            AgentRuntimeObservedV1::Stable { selection, .. }
                if selection.selected_by_operation_id.as_ref() == Some(&body.operation_id) => {}
            _ => return Err("agent_runtime_transition_conflict".into()),
        }
    }
}

/// How often, and how far apart, a Message is typed into a terminal that just
/// started, before its sender is told that it wasn't.
const TYPED_TRIES: u32 = 40;
const TYPED_RETRY: std::time::Duration = std::time::Duration::from_millis(500);

/// Starts the terminal Agent in `transition` for a Message, or finishes the
/// start an earlier one asked for.
async fn start_for_message_locked(
    state: &ServiceState,
    transition: AgentRuntimeTransitionRecordV1,
    cause: AgentStartCauseV1,
) -> Result<(), crate::BackendDispatchError> {
    let woken = if transition.is_dormant() {
        match message_wake(state, &transition).await {
            MessageWake::Wakes => {}
            MessageWake::WaitsUntil(resets_at_ms) => {
                return Err(crate::BackendDispatchError::terminal(AT_LIMIT)
                    .with_message("the agent rests and its account is at its usage limit")
                    .with_details(serde_json::json!({ "limitResetsAtMs": resets_at_ms })));
            }
            MessageWake::Never => {
                return Err(crate::BackendDispatchError::terminal(NOT_BY_MESSAGE)
                    .with_message("the agent rests and a message can't wake it"));
            }
        }
        let cause = b"dure-agent-runtime-message-wake/v1\0";
        wake_once(state, &transition, cause).await?
    } else {
        transition
    };
    state.agent_runtime_recovery_wake.notify_one();
    let start = || drive_locked(state, woken, Some(cause));
    drive_outcome(crate::boxed_operation(start).await?)?;
    Ok(())
}

/// The account is at its usage limit, so a Message leaves its Agent asleep, and
/// no Agent of another provider moves there.
pub(super) const AT_LIMIT: &str = "agent_runtime_wake_at_limit";
/// A followed Message has no inbox to be opened in.
const WITHOUT_INBOX: &str = "agent_runtime_wake_without_inbox";
/// The Message was given, but the answer that says so could not be read.
const GIVEN_UNREAD: &str = "agent_runtime_wake_outcome_unknown";
/// No Message wakes this Agent.
const NOT_BY_MESSAGE: &str = "agent_runtime_wake_not_by_message";

/// `agent_id` when it rests in its terminal and a Message wakes it now, by the
/// records alone.
pub(crate) async fn rests_for_a_message(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Option<Resting> {
    use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};

    let Ok(AgentRuntimeObservedV1::Transitioning {
        transition,
        source_close: None,
    }) = read_from(&state.store, agent_id).await
    else {
        return None;
    };
    let MessageWake::Wakes = message_wake(state, &transition).await else {
        return None;
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return None;
    };
    Some(Resting {
        session: dure_app::WorkflowSessionGenerationV1::from_checkpoint_authority(
            authority,
            &transition.intent.source.provider_id,
        ),
        agent_id: agent_id.clone(),
        provider_id: transition.intent.target_provider_id().clone(),
        has_inbox: rested_with_an_inbox(state, &transition).await,
    })
}

/// Whether a Dispatch binds the Session `transition` rests from, whose inbox
/// its next Session takes over. A store that can't say leaves it to the
/// delivery.
async fn rested_with_an_inbox(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> bool {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return false;
    };
    session_has_inbox(state, authority, &transition.intent.source.provider_id).await
}

/// Whether a Dispatch binds this terminal Session, so that it has an inbox.
async fn session_has_inbox(
    state: &ServiceState,
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
    provider_id: &dure_app::ProviderIdV1,
) -> bool {
    let session =
        dure_app::WorkflowSessionGenerationV1::from_checkpoint_authority(authority, provider_id);
    let bound = state.store.inspect_orchestration_dispatch_session(&session);
    bound.await.map_or(true, |bound| bound.target.is_some())
}

/// Wakes a terminal Agent that hibernated, where it stopped, for a Message
/// its sender keeps for it: a schedule's prompt (#3508), a child's result, a
/// mention or a message from another computer (#3928). A terminal has no
/// queue whose input wakes it, as a Chat's does ([`wake_for_queued_input`]).
/// Runtime recovery finishes a start that breaks off here. The sender hands
/// its Message on once the Agent runs. Only a runtime that hibernated while
/// it ran is woken: an Agent that was ended stays its person's to start
/// (#3249), and nothing is asked of one that runs, is changing runtime or
/// needs repair, nor of one that [`message_wake`] leaves asleep. An Agent
/// another operation holds is left to it: the sender asks again. Whether it
/// was started here.
pub(crate) async fn wake_for_kept_message(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    cause: AgentStartCauseV1,
) -> Result<bool, crate::BackendDispatchError> {
    let Some(_guard) = state.agent_operations.try_acquire(agent_id) else {
        return Ok(false);
    };
    if !state.is_mutation_authority() {
        return Err("recovering: backend authority is switching generations".into());
    }
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
        transition,
        source_close: None,
    } = crate::agent_runtime_projection::read_locked(state, agent_id).await?
    else {
        return Ok(false);
    };
    let MessageWake::Wakes = message_wake(state, &transition).await else {
        return Ok(false);
    };
    start_for_message_locked(state, *transition, cause).await?;
    Ok(true)
}

/// What a Message does with an Agent whose runtime is changing.
pub(crate) enum MessageWake {
    /// It wakes the Agent now.
    Wakes,
    /// It wakes the Agent once the usage limit of its login has reset, at
    /// this time.
    WaitsUntil(i64),
    /// It leaves the Agent to whoever wakes or repairs it.
    Never,
}

/// What a Message, such as a schedule's prompt, does with the Agent in
/// `transition`. It wakes
/// one that hibernated while it ran in a terminal, on a provider that a
/// message may start (`reaches_a_fresh_process`). One whose login this host's latest
/// usage reading found used up sleeps on until that window resets (#4000):
/// started now, its turn would only stop at the limit. Each try of its
/// sender reads the limit again. Where account recovery would move the
/// Agent to another login at that limit, it is woken all the same: only
/// recovery ranks the logins, and it takes the Agent from the limit its turn
/// stops at. A clock, a reading or a policy that cannot be read holds
/// nothing.
pub(crate) async fn message_wake(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> MessageWake {
    let intent = &transition.intent;
    let provider_id = intent.target_provider_id();
    let in_a_terminal = matches!(
        intent.source_authority,
        AgentRuntimeBindingAuthorityV1::NativeCli { .. }
    );
    let prompted_at_start = crate::interaction_wake::reaches_a_fresh_process(provider_id.as_str());
    if !transition.is_dormant() || !in_a_terminal || !prompted_at_start {
        return MessageWake::Never;
    }
    let Ok(now) = now_ms() else {
        return MessageWake::Wakes;
    };
    let login = &intent.target_execution_profile;
    let launch = super::session_settings::inherited_launch_selection(state, intent).await;
    let model = launch.model.as_ref().map(|model| model.as_str());
    let logins = &state.credential_profiles;
    let reset = logins.observe_launch_limit_reset(provider_id, login, model, now);
    let Some(resets_at_ms) = reset.await else {
        return MessageWake::Wakes;
    };
    let agent_id = &intent.source.agent_id;
    match crate::agent_recovery::moves_at_a_limit(state, agent_id, provider_id, now).await {
        Some(false) => MessageWake::WaitsUntil(resets_at_ms),
        _ => MessageWake::Wakes,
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

/// A Chat whose provider this host does not have stays asleep. Once woken,
/// it could not be stopped until its provider started.
pub(crate) async fn require_wake_available(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
) -> Result<(), crate::BackendDispatchError> {
    let intent = &current.intent;
    if current.is_dormant() {
        crate::agent_spawn_preview::require_active_provider(intent.target_provider_id().as_str())?;
    }
    if current.is_dormant()
        && let Some(error) = state
            .first_setup_on_resume(intent, true)
            .await
            .map_err(store_error)?
    {
        return Err(error);
    }
    if current.dormant_conversation().is_some() {
        state
            .structured_runtimes
            .new_session_availability(&current.intent.source.provider_id)
            .map_err(crate::structured_provider_runtime_error)?;
    }
    Ok(())
}

/// Records in `current`'s journal, at `expected_journal_revision`, that
/// `wake_operation_id` wakes its dormant runtime. The journal refuses a
/// runtime that is no longer that dormant one.
async fn authorize_wake_locked(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
    expected_journal_revision: i64,
    wake_operation_id: OperationIdV1,
) -> Result<AgentRuntimeTransitionEffectAuthorizationV1, crate::BackendDispatchError> {
    require_wake_available(state, current).await?;
    // Nothing has been sent to Hmux under this wake's key yet. If the
    // subfolder frozen when the Agent went to sleep is gone (or no longer
    // inside the same checkout), clear it in the wake authorization
    // transaction so the Agent wakes at the checkout root and every retry of
    // this wake keeps that decision (#2062).
    let clear_start_folder = if current.is_dormant() {
        Box::pin(should_clear_dormant_start_folder(state, current)).await?
    } else {
        false
    };
    state
        .store
        .authorize_agent_runtime_transition_wake_checking_start_folder(
            &AgentRuntimeTransitionWakeRequestV1 {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                operation_id: current.intent.operation_id.clone(),
                expected_journal_revision,
                wake_operation_id,
                woken_at_ms: clock_at_least(current.updated_at_ms)?,
            },
            clear_start_folder,
        )
        .await
        .map_err(|error| store_error(error).into())
}

async fn should_clear_dormant_start_folder(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
) -> Result<bool, crate::BackendDispatchError> {
    let Some(folder) = state
        .store
        .agent_runtime_transition_start_folder(&current.intent.operation_id)
        .await
        .map_err(|error| crate::BackendDispatchError::from(store_error(error)))?
    else {
        return Ok(false);
    };
    let Ok((_, root)) = runtime_workspace(state, &current.intent.source).await else {
        return Ok(true);
    };
    Ok(tokio::task::spawn_blocking(move || {
        dure_git_checkout::same_checkout_subfolder(&root, std::path::Path::new(&folder)).is_none()
    })
    .await
    .unwrap_or(true))
}
