//! The change an Agent keeps until it rests (#3902): how a runtime change
//! stands to it, the request that asks for it, and the try that applies it.
//! The backend alone owns the wait. A change that waits never ends work and
//! never starts an Agent that isn't running.

use super::*;
use dure_app::{
    AGENT_RUNTIME_AT_REST_MAX_WAIT_MS, AgentInteractionBindingV1, AgentRuntimeAtRestChangeV1,
    AgentRuntimeAtRestChoiceV1, AgentRuntimeAtRestEndKindV1 as Kind, AgentRuntimeAtRestEndV1,
    AgentRuntimeAtRestPutV1, AgentRuntimeAtRestRowV1 as Row, AgentRuntimeAtRestStore,
    AgentRuntimeRequestOutcomeV1, AgentTurnFailureReasonV1, ProviderPermissionModeV1,
    agent_runtime_at_rest_change_id,
};

use super::admission::TargetActivation;
use super::request_replay::{Applied, apply_marked};
use crate::provider_credential_profile::ProviderCredentialProfileErrorV1;

const INVALID: &str = "agent_runtime_transition_request_invalid";
const CONFLICT: &str = "agent_runtime_transition_conflict";
const IDEMPOTENCY_CONFLICT: &str = "agent_runtime_transition_idempotency_conflict";

/// How a request stands to the change its Agent keeps: what its journal will
/// say of it.
#[derive(Clone, Default)]
pub(super) struct AtRest {
    end: Option<AgentRuntimeAtRestEndV1>,
    /// What a replay of a request that carried `atRest` must match: its
    /// body with the field, so the same ID with another field is another
    /// request.
    fingerprint: Option<String>,
    /// The change it replaces or ends holds its person's agreement, for the
    /// account this request names too, that the accounts share the
    /// conversation's folder.
    agreed: bool,
    /// The limit its Agent still stands at, which the change that applies
    /// itself tells it to go on from (#4621).
    goes_on: Option<AgentTurnFailureReasonV1>,
    /// How the request asked to wait, which a folder question about its move
    /// keeps with it (#2857).
    wait: Option<AskedV1>,
}

impl AtRest {
    /// The backend's own changes: recovery, a limit move, a restart, a wake,
    /// a rehost. The Agent's waiting change is carried over them.
    pub(super) fn none() -> Self {
        Self::default()
    }

    fn of(kind: Kind, change_id: Option<String>) -> Self {
        Self {
            end: Some(AgentRuntimeAtRestEndV1 { change_id, kind }),
            fingerprint: None,
            agreed: false,
            goes_on: None,
            wait: None,
        }
    }

    /// A person's change that asks for no wait ends the change their Agent
    /// keeps, in the transaction that commits it. Only the row's ID is
    /// needed for that, so a row this build can't read is removed as any
    /// other and refuses nothing. A row whose ID is none can't be named: it
    /// stays, and nothing reads it.
    pub(super) async fn ended_by_a_person(
        state: &ServiceState,
        body: &AgentRuntimeTransitionApplyBodyV1,
    ) -> Result<Self, String> {
        let row = state
            .store
            .agent_runtime_at_rest_row(&body.agent_id)
            .await
            .map_err(store_error)?;
        let now = clock_at_least(0)?;
        let goes_on = match &row {
            // Boxed, as it reads the Host: every apply holds this frame.
            Some(row) => Box::pin(goes_on_with(state, row, body, now)).await?,
            None => None,
        };
        Ok(row
            .map(|row| Self {
                agreed: agreed_for(&row, body, now),
                goes_on,
                ..Self::of(Kind::Immediate, Some(row.change_id().to_owned()))
            })
            .filter(|ends| ends.end.as_ref().is_some_and(|end| end.validate().is_ok()))
            .unwrap_or_default())
    }

    pub(super) fn mark(&self) -> Option<&AgentRuntimeAtRestEndV1> {
        self.end.as_ref()
    }

    /// The limit the Agent is told to go on from, with another model.
    pub(super) fn goes_on(&self) -> Option<AgentTurnFailureReasonV1> {
        self.goes_on
    }

    /// What a replay of the request for `body` must match.
    pub(super) fn fingerprint(
        &self,
        body: &AgentRuntimeTransitionApplyBodyV1,
    ) -> Result<String, String> {
        match &self.fingerprint {
            Some(fingerprint) => Ok(fingerprint.clone()),
            None => super::request_replay::fingerprint(body),
        }
    }

    pub(super) fn wait(&self) -> Option<&AskedV1> {
        self.wait.as_ref()
    }

    /// The request asked to wait: a busy source is no refusal until its
    /// target passed every check.
    pub(super) fn asked_to_wait(&self) -> bool {
        self.end.as_ref().is_some_and(|end| end.kind == Kind::Asked)
    }

    pub(super) fn never_ends_work(&self) -> bool {
        self.end
            .as_ref()
            .is_some_and(AgentRuntimeAtRestEndV1::never_ends_work)
    }

    /// Whether the accounts may share the conversation's folder for `body`:
    /// its person agreed in this request, or for the same account in the
    /// change it replaces or ends.
    pub(super) fn shares_conversations(&self, body: &AgentRuntimeTransitionApplyBodyV1) -> bool {
        body.share_conversations || self.agreed
    }
}

/// Whether the change `row` holds has its person's agreement, for the
/// account `body` names, that the accounts share the conversation's folder.
/// It was given for that account. A request that names it again, to choose
/// something beside it or to apply it at once, stands on it: no client is
/// shown the agreement, so none could send it again. Only a change that
/// still waits at `now_ms` lends it. One that ended, by its cause or its
/// deadline, only shows why: its person agrees again for the next.
fn agreed_for(row: &Row, body: &AgentRuntimeTransitionApplyBodyV1, now_ms: i64) -> bool {
    let Row::Change(held) = row else {
        return false;
    };
    held.waits_at(now_ms)
        && held.shares_conversations
        && held.choice.account.as_ref().is_some_and(|pick| {
            body.target_execution_profile
                .as_ref()
                .is_some_and(|target| pick.id.as_deref() == target.reference_id())
        })
}

/// The limit `body` tells its Agent to go on from, when it applies at once
/// what `row` holds: the change its person asked that with, with the same
/// model, while the Agent still stands at that stop. Another model is
/// another choice, and ends the wish.
async fn goes_on_with(
    state: &ServiceState,
    row: &Row,
    body: &AgentRuntimeTransitionApplyBodyV1,
    now_ms: i64,
) -> Result<Option<AgentTurnFailureReasonV1>, String> {
    let Some(from) = wish_kept_by(row, body, now_ms) else {
        return Ok(None);
    };
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?
    else {
        return Ok(None);
    };
    Ok(still_stands(state, &selection, &authority, Some(from)).await)
}

/// The stop the change `row` holds goes on from, where `body` replaces that
/// change and keeps its model: a pick beside it, or a part taken back. It
/// stays that stop, whatever the Agent stands at by now.
fn wish_kept_by<'a>(
    row: &'a Row,
    body: &AgentRuntimeTransitionApplyBodyV1,
    now_ms: i64,
) -> Option<&'a str> {
    let Row::Change(held) = row else {
        return None;
    };
    let model = held.choice.model.as_ref()?;
    let keeps_model = body
        .target_launch_selection
        .as_ref()
        .is_some_and(|launch| launch.model == model.id);
    held.goes_on_from
        .as_deref()
        .filter(|_| keeps_model && held.waits_at(now_ms))
}

/// The limit an Agent is told to go on from, while it still stands at `from`,
/// the stop its person saw. The stop's ID says so, also once the limit itself
/// was reset.
async fn still_stands(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    from: Option<&str>,
) -> Option<AgentTurnFailureReasonV1> {
    let from = from?;
    standing_stop(state, source, authority)
        .await
        .filter(|stop| stop.id == from)
        .map(|_| AgentTurnFailureReasonV1::UsageLimit)
}

/// What a change waits on: a running turn, work the turn left, a question or
/// an approval on screen, unsent input. This one list decides, not the
/// refusal's code. Anything else, such as a state that can't be read or an
/// answer that only means "look again", is the refusal it is today.
fn waits_on(reason: &str) -> bool {
    [
        AgentBusyReason::Working,
        AgentBusyReason::BackgroundWork,
        AgentBusyReason::AttentionRequired,
        AgentBusyReason::InputPending,
    ]
    .iter()
    .any(|waited| waited.code() == reason)
}

/// Whether a target check's refusal is about the target. One the store
/// answered, or a change made meanwhile, says nothing of it: the change
/// waits for the next look instead of ending for good.
pub(super) fn refuses_target(refusal: &crate::BackendDispatchError) -> bool {
    !unreadable(&refusal.code) && !waits_on(refusal_reason(refusal))
}

/// Whether `code` says that something couldn't be read, or changed meanwhile.
fn unreadable(code: &str) -> bool {
    [
        "agent_runtime_transition_store_failed",
        "agent_runtime_clock_unavailable",
        // What the checks of a move to another provider read (#2857).
        "agent_spawn_store_busy",
        "agent_spawn_store_failed",
        dure_app::PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
        ProviderCredentialProfileErrorV1::StoreFailed.code(),
        CONFLICT,
    ]
    .contains(&code)
}

/// Only an account, a model, an effort and a move to another provider may
/// wait. That move picks a permission mode no wider than its Agent's when it
/// applies. The Agent stays what it is, or moves from its terminal into Chat
/// on the provider it has: the Host pass reads
/// a Terminal Agent's rest and its continuation step a Chat's. The way back
/// from Chat never waits. Nor does a change of permission mode: an Agent
/// must not leave itself a wider one for its next rest.
fn may_wait(
    source: &AgentRuntimeSelectionV1,
    target_interaction_profile: AgentInteractionProfileV1,
    moves_provider: bool,
    permission_mode: &ProviderPermissionModeV1,
) -> bool {
    if moves_provider {
        return target_interaction_profile == source.interaction_profile;
    }
    (target_interaction_profile == source.interaction_profile
        || target_interaction_profile == AgentInteractionProfileV1::StructuredProtocol)
        && *permission_mode == source.permission_mode
}

/// Whether prompts its Agent scheduled for later hold this change's move into
/// Chat or to another provider, where they end: the move of a change that ends
/// no work and may wait. Of a request that asked to wait and may not they hold
/// nothing.
pub(super) fn scheduled_prompts_hold_the_move(
    never_ends_work: bool,
    source: &AgentRuntimeSelectionV1,
    target_interaction_profile: AgentInteractionProfileV1,
    moves_provider: bool,
    permission_mode: &ProviderPermissionModeV1,
) -> bool {
    never_ends_work
        && (moves_provider
            || (target_interaction_profile != source.interaction_profile
                && target_interaction_profile == AgentInteractionProfileV1::StructuredProtocol))
        && may_wait(
            source,
            target_interaction_profile,
            moves_provider,
            permission_mode,
        )
}

/// Whether the busy refusal `refusal` leaves this request's change waiting
/// instead of refusing it.
pub(super) fn waits_for(
    at_rest: &AtRest,
    refusal: &crate::BackendDispatchError,
    source: &AgentRuntimeSelectionV1,
    target_interaction_profile: AgentInteractionProfileV1,
    moves_provider: bool,
    permission_mode: &ProviderPermissionModeV1,
) -> bool {
    at_rest.asked_to_wait()
        && waits_on(refusal_reason(refusal))
        && may_wait(
            source,
            target_interaction_profile,
            moves_provider,
            permission_mode,
        )
}

/// What a change that waits keeps of its request.
pub(super) fn kept_choice(
    source: &AgentRuntimeSelectionV1,
    target_provider: Option<&ProviderIdV1>,
    target_interaction_profile: AgentInteractionProfileV1,
    target: &AgentExecutionProfileV1,
    launch: &AgentRuntimeLaunchSelectionV1,
) -> AgentRuntimeAtRestChoiceV1 {
    match target_provider {
        Some(provider) => AgentRuntimeAtRestChoiceV1::moving_to(provider.clone(), target),
        None => {
            AgentRuntimeAtRestChoiceV1::between(source, target_interaction_profile, target, launch)
        }
    }
}

/// A busy source that a request which asked to wait leaves as it is.
pub(super) struct KeptSource {
    pub(super) source: AgentRuntimeSelectionV1,
    pub(super) choice: AgentRuntimeAtRestChoiceV1,
    /// The busy answer a request without the wait would have got.
    pub(super) refusal: crate::BackendDispatchError,
}

/// The waiting change as clients read it: in the projection, and as the
/// answer to the request that asked for it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRuntimeAtRestProjectionV1 {
    change_id: String,
    asked_revision: i64,
    choice: AgentRuntimeAtRestChoiceV1,
    asked_at_ms: i64,
    deadline_ms: i64,
    /// The stop its Agent is told to go on from once the change applied, if
    /// it still stands there. A client that shows another stop knows by it
    /// that the Agent is told nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    goes_on_from: Option<String>,
    /// Why the change ended without applying. A change without one waits.
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

impl AgentRuntimeAtRestProjectionV1 {
    fn at(change: &AgentRuntimeAtRestChangeV1, now_ms: i64) -> Self {
        Self {
            change_id: change.change_id.clone(),
            asked_revision: change.asked_revision,
            choice: change.choice.clone(),
            asked_at_ms: change.asked_at_ms,
            deadline_ms: change.deadline_ms,
            goes_on_from: change.goes_on_from.clone(),
            cause: change.cause_at(now_ms).map(str::to_owned),
        }
    }
}

/// The change `agent_id` keeps, as its clients and its reader see it. A row
/// this build can't read is no change to any of them: it is said once and
/// passed over, and what a person asks next replaces or removes it.
async fn held(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeAtRestChangeV1>, String> {
    let row = state
        .store
        .agent_runtime_at_rest_row(agent_id)
        .await
        .map_err(store_error)?;
    if let Some(Row::Unread { error, .. }) = &row {
        state.at_rest.says_unread_row(error.to_string());
    }
    Ok(row.and_then(Row::into_change))
}

/// What `agent_id` keeps for its rest, for its projection.
pub(super) async fn projected(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<Box<AgentRuntimeAtRestProjectionV1>>, String> {
    let held = held(state, agent_id).await?;
    let now = clock_at_least(0)?;
    Ok(held.map(|held| Box::new(AgentRuntimeAtRestProjectionV1::at(&held, now))))
}

/// What holds the change `body`'s Agent keeps, by a look at its source now:
/// the busy reason, with the work its provider's records name, as a refusal
/// says them (#2961). It only reads: it asks for no change, so it never ends
/// work and never starts an Agent. Without a reason nothing it can name holds
/// the change: none waits, the Agent rests or has ended, or can't be read.
///
/// Where a restart may end the background work of a terminal Agent now,
/// `backgroundProcesses` names the processes such a restart stops when it
/// carries them back as `stopProcesses` (#4681), also where no change waits.
/// It is left out when there are none, or they can't be told. Beside it,
/// `moreBackgroundProcesses` counts those it doesn't stop, if any.
pub(crate) async fn holding(
    state: &ServiceState,
    body: AgentRuntimeInspectBodyV1,
) -> Result<serde_json::Value, String> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
        return Err("agent_runtime_projection_inspect_request_invalid".into());
    }
    let (change, observed) = {
        let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
        (
            held(state, &body.agent_id).await?,
            crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?,
        )
    };
    let now = clock_at_least(0)?;
    let terminal = match &observed {
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match &**authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                Some((selection.clone(), authority.clone()))
            }
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
        },
        _ => None,
    };
    // The session is asked without the lock: a try at its Agent's rest
    // finds the lock free.
    let refusal = match (change, observed) {
        (
            Some(change),
            crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            },
        ) if change.waits_at(now) => holds(state, &selection, &authority, &change).await,
        _ => None,
    };
    let mut answer =
        serde_json::json!({ "schemaVersion": AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 });
    let refusal = refusal.filter(|refusal| waits_on(refusal_reason(refusal)));
    let ends_no_work = refusal
        .as_ref()
        .is_some_and(|refusal| refusal_reason(refusal) != AgentBusyReason::BackgroundWork.code());
    if let Some((source, authority)) = terminal.filter(|_| !ends_no_work) {
        let (named, more) = background_processes(state, &source, &authority).await;
        if !named.is_empty()
            && let Ok(named) = serde_json::to_value(named)
        {
            answer["backgroundProcesses"] = named;
            if more > 0 {
                answer["moreBackgroundProcesses"] = more.into();
            }
        }
    }
    if let Some(refusal) = refusal {
        answer["reasonCode"] = refusal_reason(&refusal).into();
        if let Some(work) = refusal
            .details
            .as_ref()
            .and_then(|details| details.get("backgroundWork"))
        {
            answer["backgroundWork"] = work.clone();
        }
    }
    Ok(answer)
}

/// The processes a restart of `source` that ends its background work would
/// stop, while it would be admitted (`stopBackgroundWork`).
async fn background_processes(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
) -> (Vec<left_work::NamedProcessV1>, usize) {
    let Ok(inspection) = inspect_native_source(state, source, authority).await else {
        return Default::default();
    };
    let admitted = inspection.is_stop_boundary() || inspection.is_settled_with_background_work();
    match inspection.live_provider_process().filter(|_| admitted) {
        Some(provider) => left_work::named(state, provider).await,
        None => Default::default(),
    }
}

/// The busy refusal `change` would get from `source` now, if any.
async fn holds(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    change: &AgentRuntimeAtRestChangeV1,
) -> Option<crate::BackendDispatchError> {
    let to_another = change.choice.move_to.is_some();
    let native = match authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let busy = refuse_busy_structured_source(state, source, binding).await;
            return match busy {
                Ok(_) if to_another => {
                    let conversation = authority.provider_conversation_ref();
                    let scheduled = refuse_recorded_work(state, source, conversation, None);
                    scheduled.await.err()
                }
                busy => busy.err(),
            };
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => authority,
    };
    let inspection = inspect_native_source(state, source, native).await.ok()?;
    if inspection.is_exited_exact() {
        return None;
    }
    let conversation = authority.provider_conversation_ref();
    // Prompts scheduled for later hold only a move into Chat or to another
    // provider, unless text that was not sent stands beside them.
    let moves = to_another || change.choice.still_moves_from(source.interaction_profile);
    let busy = if inspection.is_stop_boundary() {
        if inspection.is_settled_on_error() {
            recorded_running_work(state, source, &inspection, conversation).await
        } else {
            None
        }
    } else if inspection.managed_stop_scheduled_work_fence().is_ok() {
        None
    } else {
        Some(source_busy_refusal(state, source, &inspection, conversation).await)
    };
    match busy {
        None if to_another && inspection.holds_unsent_text() => {
            Some(source_busy(AgentBusyReason::InputPending, None))
        }
        None if moves => scheduled_work(state, source, &inspection, conversation).await,
        busy => busy,
    }
}

/// The `atRest` field of a transition request: it applies when its Agent
/// rests instead of being refused while it is busy.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AskedV1 {
    /// The waiting change this request was built on, which it replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replaces: Option<String>,
    /// How long the change may wait: a day when left out, never more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within_ms: Option<i64>,
    /// Once the change applied, the Agent is told to go on from the limit it
    /// stands at now (#4621). A request that keeps the model of the change it
    /// replaces keeps that change's wish without it. A backend that takes the
    /// field declares `agent_runtime.transition.at_rest.goes_on.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    goes_on: bool,
}

/// The stop an Agent stands at, by its source's own ID for it. A stop after
/// more work has another one.
struct Stop {
    id: String,
    at_limit: bool,
}

/// The stop `source` stands at now. `None` when it works, rests after a turn
/// that ended well, or can't be read.
async fn standing_stop(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Option<Stop> {
    match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            let host = inspect_native_source(state, source, authority).await.ok()?;
            host.last_turn_failure()?;
            let shown = host.agent_runtime_state.as_ref()?;
            let now = clock_at_least(0).ok()?;
            // It also knows the limit of a provider that names no reason.
            let limit = crate::limit_stop::terminal_reading(
                state,
                source,
                &host.terminal_epoch,
                shown,
                now,
            )
            .await
            .ok()?;
            Some(Stop {
                id: format!("{}:{}", host.terminal_epoch, shown.attention_id()?),
                at_limit: limit.is_some(),
            })
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            chat_stop(state, binding).await
        }
    }
}

async fn chat_stop(state: &ServiceState, binding: &AgentInteractionBindingV1) -> Option<Stop> {
    let page = crate::agent_conversation_outcome::read_tail(&state.store, binding, 1)
        .await
        .ok()??;
    let failure = page.latest_failure?;
    Some(Stop {
        id: failure.item_id.as_str().to_owned(),
        at_limit: crate::limit_stop::is_limit(failure.reason),
    })
}

/// The answer to a request whose change waits. It is sent only to a request
/// that carried `atRest`, and has no receipt: it says what was asked to
/// wait. What its Agent runs on since is in its projection, also where the
/// terminal took part of the change at once. `background_work` is what the
/// busy refusal named (`source_busy`), for the person who waits (#2961). It is
/// not stored, so a replay names none.
fn waiting(
    change: &AgentRuntimeAtRestChangeV1,
    reason_code: &str,
    background_work: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut answer = serde_json::json!({
        "schemaVersion": AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        // As it was when asked: a replay reads the same.
        "atRest": AgentRuntimeAtRestProjectionV1::at(change, change.asked_at_ms),
        "reasonCode": reason_code,
    });
    if let Some(work) = background_work {
        answer["backgroundWork"] = work.clone();
    }
    answer
}

/// A transition request that carries `atRest`. An Agent at rest takes the
/// change at once, as any request. A busy one keeps it, once its target
/// passed every check, and the request is answered that it waits. One
/// request replaces the change it was built on, and a target equal to what
/// the Agent runs on removes it: there is no other way to cancel.
pub(crate) async fn ask(
    state: &ServiceState,
    attempt_id: &str,
    raw: &serde_json::Value,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    let mut raw = raw.clone();
    let asked: AskedV1 = raw
        .as_object_mut()
        .and_then(|body| body.remove("atRest"))
        .and_then(|asked| serde_json::from_value(asked).ok())
        .ok_or(INVALID)?;
    let body: AgentRuntimeTransitionApplyBodyV1 =
        serde_json::from_value(raw).map_err(|_| INVALID.to_string())?;
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    ask_locked(state, attempt_id, body, asked).await
}

/// The same for a caller that holds the Agent's lock.
pub(crate) async fn ask_locked(
    state: &ServiceState,
    attempt_id: &str,
    body: AgentRuntimeTransitionApplyBodyV1,
    asked: AskedV1,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    // It never ends work, and it is built on what its person saw. A move to
    // another provider picks nothing else: the row holds it alone.
    if body.source_stop_policy != AgentRuntimeSourceStopPolicyV1::Preserve
        || body.expected_source_revision.is_none()
        || body.only_if_ended
        || body.expected_operation_id.is_some()
        || body.expected_journal_revision.is_some()
        || (body.target_provider_id.is_some() && body.target_launch_selection.is_some())
        || asked
            .within_ms
            .is_some_and(|within| !(1..=AGENT_RUNTIME_AT_REST_MAX_WAIT_MS).contains(&within))
    {
        return Err(INVALID.into());
    }
    let store = &state.store;
    let change_id = agent_runtime_at_rest_change_id(attempt_id);
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&body, &asked)).map_err(|_| INVALID.to_string())?)
    );
    // The same request reads the answer it got.
    if let Some(receipt) = store
        .agent_runtime_request_receipt(&change_id)
        .await
        .map_err(store_error)?
    {
        return match receipt.outcome {
            AgentRuntimeRequestOutcomeV1::AtRest {
                change,
                reason_code,
            } if receipt.fingerprint == fingerprint => Ok(waiting(&change, &reason_code, None)),
            _ => Err(IDEMPOTENCY_CONFLICT.into()),
        };
    }
    let at_rest = AtRest {
        fingerprint: Some(fingerprint.clone()),
        wait: Some(asked.clone()),
        ..AtRest::of(Kind::Asked, asked.replaces.clone())
    };
    let (_, idempotency_key) = runtime_transition_identity(attempt_id)?;
    // The same ID with another `atRest` is another request. An answer stored
    // under its key holds this fingerprint, and a journal it admitted says
    // what it replaced (not how long it would have waited: nothing waits).
    // The answer is read first: the store reads no journal under a key that
    // was answered without one.
    let answered = store
        .agent_runtime_request_receipt(&idempotency_key)
        .await
        .map_err(store_error)?;
    let replays = match answered {
        Some(answered) if answered.fingerprint != fingerprint => {
            return Err(IDEMPOTENCY_CONFLICT.into());
        }
        Some(_) => true,
        None => {
            let journal = store
                .agent_runtime_transition_by_idempotency_key(&idempotency_key)
                .await
                .map_err(store_error)?;
            if journal
                .as_ref()
                .is_some_and(|journal| journal.ends_at_rest.as_ref() != at_rest.mark())
            {
                return Err(IDEMPOTENCY_CONFLICT.into());
            }
            journal.is_some()
        }
    };
    // Two clients can't overwrite each other unseen: a request names the
    // waiting change it was built on, or none. One that already ran is
    // answered as it was. A row no client can read is none a request has to
    // name: this request replaces it.
    let row = store
        .agent_runtime_at_rest_row(&body.agent_id)
        .await
        .map_err(store_error)?;
    let asked_at = clock_at_least(0)?;
    let goes_on = match &row {
        Some(row) => Box::pin(goes_on_with(state, row, &body, asked_at)).await?,
        None => None,
    };
    let kept_wish = row
        .as_ref()
        .and_then(|row| wish_kept_by(row, &body, asked_at))
        .map(str::to_owned);
    let at_rest = AtRest {
        agreed: row
            .as_ref()
            .is_some_and(|row| agreed_for(row, &body, asked_at)),
        goes_on,
        ..at_rest
    };
    let (held, unread) = match &row {
        Some(Row::Change(held)) => (Some(held.change_id.clone()), None),
        Some(Row::Unread { change_id, .. }) => (None, Some(change_id.clone())),
        None => (None, None),
    };
    if !replays && held != asked.replaces {
        return Err(CONFLICT.into());
    }
    let agent_id = body.agent_id.clone();
    let shares_conversations = at_rest.shares_conversations(&body);
    // Read before the try, which may stop its source.
    let goes_on_from = if asked.goes_on {
        Box::pin(limit_stood_at(state, &agent_id)).await?
    } else {
        kept_wish
    };
    let asked_launch = body.target_launch_selection.clone();
    let kept = match apply_marked(
        state,
        attempt_id,
        body,
        TargetActivation::Immediate,
        &at_rest,
    )
    .await
    {
        Ok(Applied::Receipt(receipt)) => {
            // It applied, which removed the change it replaced with its
            // commit, or its Agent already runs on it: nothing waits, a row
            // that could not be read included.
            let mut removed = false;
            for replaced in asked.replaces.iter().chain(&unread) {
                removed |= store
                    .remove_agent_runtime_at_rest_change(&agent_id, replaced)
                    .await
                    .map_err(store_error)?;
            }
            Box::pin(crate::folder_questions::moves::settled(state, &agent_id)).await?;
            if removed {
                if let Some(Row::Change(change)) = &row {
                    Box::pin(tell_ended(state, change, "withdrawn")).await;
                }
                crate::agent_runtime_changes::announce(state, &agent_id).await;
            }
            return Ok(serde_json::json!({
                "schemaVersion": AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                "receipt": receipt,
            }));
        }
        Ok(Applied::Kept(kept)) => *kept,
        Ok(Applied::TargetRefused(error)) => return Err(error),
        Err(error) => match kept_by_its_stop(state, &idempotency_key, asked_launch, error).await? {
            Ok(kept) => kept,
            Err(error) => return Err(error),
        },
    };
    let reason_code = refusal_reason(&kept.refusal).to_owned();
    let now = clock_at_least(0)?;
    let change = store
        .put_agent_runtime_at_rest_change(&AgentRuntimeAtRestPutV1 {
            change: AgentRuntimeAtRestChangeV1 {
                agent_id: agent_id.clone(),
                change_id,
                asked_revision: kept.source.revision,
                // A Chat its Agent moves into holds no stop to go on from.
                goes_on_from: goes_on_from.filter(|_| {
                    kept.choice.interaction_profile.is_none() && kept.choice.move_to.is_none()
                }),
                choice: kept.choice,
                shares_conversations,
                asked_at_ms: now,
                deadline_ms: now + asked.within_ms.unwrap_or(AGENT_RUNTIME_AT_REST_MAX_WAIT_MS),
                cause: None,
                tries: 0,
            },
            replaces: asked.replaces,
            fingerprint,
            reason_code: reason_code.clone(),
        })
        .await
        .map_err(|error| match error {
            DomainStoreErrorV1::IdempotencyConflict { .. } => IDEMPOTENCY_CONFLICT.to_owned(),
            error => store_error(error),
        })?;
    // Its person chose this now: a move that still waits for their answer about
    // a folder must not take the Agent later (#2857).
    Box::pin(crate::folder_questions::moves::settled(state, &agent_id)).await?;
    if change.choice.account.is_none()
        && let Some(Row::Change(previous)) = &row
        && previous.change_id != change.change_id
    {
        Box::pin(tell_ended(state, previous, "withdrawn")).await;
    }
    let chat = kept.source.interaction_profile == AgentInteractionProfileV1::StructuredProtocol;
    state
        .at_rest
        .watch(&agent_id, chat, Some(change.deadline_ms));
    crate::agent_runtime_changes::announce(state, &agent_id).await;
    // Work its turn left can hold a move into Chat where a terminal's change
    // goes ahead: over prompts scheduled for later, or at its account's
    // limit. What the person chose with the move is then applied now, as it
    // would be without it, and the answer still says that the change waits:
    // the move does.
    let choice = &change.choice;
    let mut restarted = false;
    if choice.interaction_profile.is_some()
        && (choice.account.is_some() || choice.model.is_some() || choice.effort.is_some())
        && reason_code == AgentBusyReason::BackgroundWork.code()
    {
        restarted = Box::pin(try_locked(state, &agent_id, Look::AtRest))
            .await
            .restarted();
    }
    // The work was read in the session before: it says nothing of a new one.
    let background_work = kept
        .refusal
        .details
        .as_ref()
        .filter(|_| !restarted)
        .and_then(|details| details.get("backgroundWork"));
    Ok(waiting(&change, &reason_code, background_work))
}

/// The limit stop `agent_id` stands at, by its ID.
async fn limit_stood_at(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<String>, String> {
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = crate::agent_runtime_projection::read_locked(state, agent_id).await?
    else {
        return Ok(None);
    };
    Ok(standing_stop(state, &selection, &authority)
        .await
        .filter(|stop| stop.at_limit)
        .map(|stop| stop.id))
}

/// The source a stop kept busy, from the journal the request admitted while
/// its Agent seemed at rest: the second busy answer a change waits after. It
/// chose the model and effort of `asked_launch`, or none: the journal of a move
/// into Chat can name the ones its conversation last ran on (#1925).
async fn kept_by_its_stop(
    state: &ServiceState,
    idempotency_key: &str,
    asked_launch: Option<AgentRuntimeLaunchSelectionV1>,
    error: crate::BackendDispatchError,
) -> Result<Result<KeptSource, crate::BackendDispatchError>, String> {
    if !crate::agent_runtime_stop_boundary::retained_reason(&error).is_some_and(waits_on) {
        return Ok(Err(error));
    }
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(idempotency_key)
        .await
        .map_err(store_error)?;
    let waitable = journal.filter(|journal| {
        let intent = &journal.intent;
        journal.state == AgentRuntimeTransitionStateV1::SourceRetained
            && intent.workspace_move.is_none()
            && may_wait(
                &intent.source,
                intent.target_interaction_profile,
                intent.moves_provider(),
                &intent.effective_permission_mode(),
            )
    });
    Ok(match waitable {
        Some(journal) => {
            let intent = journal.intent;
            let launch = asked_launch.unwrap_or_else(|| {
                AgentRuntimeAtRestChoiceV1::default().launch_over(&intent.source)
            });
            Ok(KeptSource {
                choice: kept_choice(
                    &intent.source,
                    intent.target_provider_id.as_ref(),
                    intent.target_interaction_profile,
                    &intent.target_execution_profile,
                    &launch,
                ),
                source: intent.source,
                refusal: error,
            })
        }
        None => Err(error),
    })
}

/// What a try of an Agent's waiting change came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tried {
    /// Nothing waits for this Agent.
    Nothing,
    /// The Agent runs on the change, in a new session.
    Applied,
    /// The Agent runs on what the change chose for its terminal, in a new
    /// session. Its move into Chat waits on: prompts the Agent scheduled for
    /// later hold that, and only that.
    AppliedInPart,
    /// The change is over and the Agent's session is the one it was: it ran
    /// on what the change chose already, or took it in place.
    InPlace,
    /// The Agent is not at rest, or can't be read: the change waits on.
    Waits,
    /// The change ended without applying. Its row keeps why.
    Ended,
}

impl Tried {
    /// Whether the try started a new session for its Agent.
    pub(crate) fn restarted(self) -> bool {
        matches!(self, Self::Applied | Self::AppliedInPart)
    }
}

/// How far a look at an Agent's waiting change goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Look {
    /// Its Host showed it at rest, or something is about to use its rest:
    /// the change is tried.
    AtRest,
    /// What became of its last try is settled. Only a Chat's change is tried
    /// then: no Host reading says when a Chat rests.
    Settle,
}

/// Looks at the change `agent_id` keeps, under the Agent's operation lock,
/// which the caller holds. A failure the store or the clock answers leaves
/// the change waiting for the next look.
pub(crate) async fn try_locked(state: &ServiceState, agent_id: &AgentIdV1, look: Look) -> Tried {
    let tried = match look_locked(state, agent_id, look).await {
        Ok(tried) => tried,
        Err(error) => {
            // Said once between two ticks: a Chat's step comes at every
            // notification of its conversation.
            state
                .at_rest
                .says_unread_row(format!("{agent_id}: {error}"));
            Tried::Waits
        }
    };
    // A change whose deadline passed ends with nothing written: the look
    // that first finds it over tells its clients, where only a tick did.
    let waits_on = matches!(tried, Tried::Waits | Tried::AppliedInPart);
    let watched = !waits_on && state.at_rest.forget(agent_id);
    if watched || !matches!(tried, Tried::Nothing | Tried::Waits) {
        crate::agent_runtime_changes::announce(state, agent_id).await;
    }
    if !waits_on {
        tell_ended_if_needed(state, agent_id).await;
    }
    tried
}

fn is_chat(authority: &AgentRuntimeBindingAuthorityV1) -> bool {
    matches!(
        authority,
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
    )
}

async fn look_locked(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    look: Look,
) -> Result<Tried, String> {
    let store = &state.store;
    let Some(mut change) = held(state, agent_id).await? else {
        return Ok(Tried::Nothing);
    };
    // An ended change stays to be read. Its deadline ends it with nothing
    // written, so a client that is gone leaves no change that applies later
    // than it said.
    let waits = change.waits_at(clock_at_least(0)?);
    // What became of its last try, also when a backend quit before it read
    // that: the try's own identity finds its answer or its journal. An ended
    // change is settled too, since its try may have stopped its Agent.
    //
    // It found its Agent on what the change chose already, which commits
    // nothing, and a backend quit before the row went.
    if found_it_chosen(state, &change).await? {
        return over(state, &change, Tried::InPlace).await;
    }
    if let Some(journal) = journal_of_try(state, &change).await? {
        match journal.state {
            // Its commit removed the row with it. This is its own commit,
            // not another change made meanwhile.
            AgentRuntimeTransitionStateV1::Committed
                if !change
                    .choice
                    .still_moves_from(journal.intent.target_interaction_profile) =>
            {
                return over(state, &change, Tried::Applied).await;
            }
            // At every look, until its way back is admitted and takes this
            // journal's place.
            AgentRuntimeTransitionStateV1::RepairRequired => {
                return go_back(state, &change, &journal).await;
            }
            // The stop kept the source, or someone chose another target for
            // it: the next try is a new request. So is the one after a try
            // that applied all but the move into Chat, whose commit kept the
            // row for the move, when a backend quit before it counted that.
            // A tick makes it for a Chat, not a step: nothing bounds how
            // often a Chat's step comes, and this journal's own announcement
            // brings the next one.
            AgentRuntimeTransitionStateV1::Committed
            | AgentRuntimeTransitionStateV1::SourceRetained
            | AgentRuntimeTransitionStateV1::Superseded => {
                if waits {
                    if look == Look::AtRest && is_chat(&journal.intent.source_authority) {
                        return Ok(Tried::Waits);
                    }
                    store
                        .count_agent_runtime_at_rest_try(agent_id, &change.change_id)
                        .await
                        .map_err(store_error)?;
                    change.tries += 1;
                }
            }
            // Under way: runtime recovery drives it, and a later look reads
            // how it ended.
            AgentRuntimeTransitionStateV1::Admitted
            | AgentRuntimeTransitionStateV1::SourceStopped
            | AgentRuntimeTransitionStateV1::TargetStarted => return Ok(Tried::Waits),
        }
    }
    if !waits {
        return Ok(Tried::Nothing);
    }
    // Its person chose a move in its place, which waits for their answer about
    // a folder: this one would take the Agent where they no longer want it.
    if Box::pin(crate::folder_questions::moves::chosen_by_the_person(
        state, agent_id,
    ))
    .await?
    {
        return Ok(Tried::Waits);
    }
    // Only a runtime that runs is asked. Admission checks it again, with its
    // provider, under this same lock. A tick that can't read it says nothing
    // and reads it again.
    let observed = match crate::agent_runtime_projection::read_locked(state, agent_id).await {
        Err(_) if look == Look::Settle => return Ok(Tried::Waits),
        observed => observed?,
    };
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection: source,
        authority,
    } = observed
    else {
        return Ok(Tried::Waits);
    };
    state
        .at_rest
        .watch(agent_id, is_chat(&authority), Some(change.deadline_ms));
    // Recovery took it there meanwhile, or its person did: a move is over with
    // the provider, whichever of its logins it runs on.
    let there = change.choice.move_to.as_ref();
    if there.is_some_and(|to| to.provider_id == source.provider_id) {
        return over(state, &change, Tried::InPlace).await;
    }
    match &*authority {
        // A terminal Agent is tried when a Host reading showed it at rest.
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } if look == Look::Settle => {
            return Ok(Tried::Waits);
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } => {}
        // A Chat's continuation step tries its change as its turn ends, and
        // every tick tries it again, should that step have come a moment
        // early. A turn its conversation shows is asked of nobody: that is
        // most of a Chat's steps, and also the turn that is being handed to
        // its provider, which the provider does not report yet.
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            if crate::agent_conversation::continuation::shows_a_running_turn(state, binding)
                .await
                .map_err(store_error)?
            {
                return Ok(Tried::Waits);
            }
        }
    }
    let body = match body_over(state, &source, &change).await {
        Ok(body) => body,
        Err(cause) if unreadable(&cause) => return Ok(Tried::Waits),
        Err(cause) => return end(state, &change, &cause).await,
    };
    let in_terminal = without_the_move(&source, &change, &body);
    let from = change.goes_on_from.as_deref();
    let goes_on = Box::pin(still_stands(state, &source, &authority, from)).await;
    let mut tried = request(state, &change, body, goes_on).await;
    // Prompts scheduled for later hold the move into Chat where a terminal's
    // change goes ahead, also at its account's limit. They hold the move,
    // and only the move: what else the change chose is asked for in the
    // terminal, under the same identity, since the refused request left
    // nothing under it. Where a shell or a subagent still runs that request
    // is refused too, and the whole change waits; at its account's limit it
    // goes over them, as without the move. Its commit takes what it applied
    // out of the row, so the next try finds only the move left.
    let holds_the_move = matches!(&tried, Err(refusal)
        if refusal.code == SOURCE_BUSY_CODE
            && refusal_reason(refusal) == AgentBusyReason::BackgroundWork.code());
    let mut in_part = false;
    if holds_the_move && let Some(body) = in_terminal {
        tried = request(state, &change, body, goes_on).await;
        in_part = true;
    }
    match tried {
        // Its commit kept the row for the move: the next try is a new
        // request.
        Ok(Applied::Receipt(_)) if in_part => {
            store
                .count_agent_runtime_at_rest_try(agent_id, &change.change_id)
                .await
                .map_err(store_error)?;
            Ok(Tried::AppliedInPart)
        }
        // A new session runs on it, unless its Agent ran on what it chose
        // already or took it in place: then nothing restarted.
        Ok(Applied::Receipt(receipt)) => {
            let tried = if receipt.authority == *authority {
                Tried::InPlace
            } else {
                Tried::Applied
            };
            over(state, &change, tried).await
        }
        // Its target can't be used as things are now.
        Ok(Applied::TargetRefused(error)) => end(state, &change, &error.code).await,
        Ok(Applied::Kept(_)) => Ok(Tried::Waits),
        Err(_) => match journal_of_try(state, &change).await? {
            Some(journal) if journal.state == AgentRuntimeTransitionStateV1::RepairRequired => {
                go_back(state, &change, &journal).await
            }
            // Busy after all, changing, or unreadable: nothing was stopped.
            _ => Ok(Tried::Waits),
        },
    }
}

/// One request of the current try, under the try's identity: the change
/// applies itself.
async fn request(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
    body: AgentRuntimeTransitionApplyBodyV1,
    goes_on: Option<AgentTurnFailureReasonV1>,
) -> Result<Applied, crate::BackendDispatchError> {
    let attempt_id = format!("{}:{}", change.change_id, change.tries);
    Box::pin(apply_marked(
        state,
        &attempt_id,
        body,
        TargetActivation::AtRest,
        &AtRest {
            goes_on,
            ..AtRest::of(Kind::Applies, Some(change.change_id.clone()))
        },
    ))
    .await
}

/// The request `body` for an Agent that stays in its terminal: what the
/// change chose without its move into Chat. `None` when the change has no
/// move left to make, or nothing else that `source` does not run on
/// already. Asked for all the same, that would be answered as unchanged,
/// which reads as the whole change done and would take the move with it.
fn without_the_move(
    source: &AgentRuntimeSelectionV1,
    change: &AgentRuntimeAtRestChangeV1,
    body: &AgentRuntimeTransitionApplyBodyV1,
) -> Option<AgentRuntimeTransitionApplyBodyV1> {
    if !change.choice.still_moves_from(source.interaction_profile) {
        return None;
    }
    let account = body
        .target_execution_profile
        .as_ref()
        .unwrap_or(&source.execution_profile);
    let rest = AgentRuntimeAtRestChoiceV1::between(
        source,
        source.interaction_profile,
        account,
        &change.choice.launch_over(source),
    );
    (!rest.is_empty()).then(|| AgentRuntimeTransitionApplyBodyV1 {
        target_interaction_profile: source.interaction_profile,
        ..body.clone()
    })
}

/// Whether the current try found its Agent on what the change chose
/// already: the answer it stored under its own identity says so.
async fn found_it_chosen(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
) -> Result<bool, String> {
    let (_, idempotency_key) = change.try_identity().map_err(|_| INVALID.to_string())?;
    let answered = state
        .store
        .agent_runtime_request_receipt(&idempotency_key)
        .await
        .map_err(store_error)?;
    Ok(matches!(
        answered.map(|receipt| receipt.outcome),
        Some(AgentRuntimeRequestOutcomeV1::Unchanged { .. })
    ))
}

/// The journal the current try admitted, if it admitted one. A try that was
/// answered without one has none, and the store reads no journal under its
/// key, so the answer is read first.
async fn journal_of_try(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, String> {
    let (_, idempotency_key) = change.try_identity().map_err(|_| INVALID.to_string())?;
    let store = &state.store;
    let answered = store
        .agent_runtime_request_receipt(&idempotency_key)
        .await
        .map_err(store_error)?;
    if answered.is_some_and(|receipt| {
        !matches!(
            receipt.outcome,
            AgentRuntimeRequestOutcomeV1::Transition { .. }
        )
    }) {
        return Ok(None);
    }
    store
        .agent_runtime_transition_by_idempotency_key(&idempotency_key)
        .await
        .map_err(store_error)
}

/// The request the change makes of `source`, what its Agent runs on now:
/// only what the person chose changes, so a pick made meanwhile is not
/// undone. An account is taken with the login it has now, and an Agent that
/// became a Chat meanwhile stays one. An account that can't be named any
/// more is the error: the change ends with it.
async fn body_over(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    change: &AgentRuntimeAtRestChangeV1,
) -> Result<AgentRuntimeTransitionApplyBodyV1, String> {
    let move_to = change.choice.move_to.as_ref();
    let provider_id = move_to.map_or(&source.provider_id, |to| &to.provider_id);
    let account = move_to
        .map(|to| &to.account)
        .or(change.choice.account.as_ref());
    let target_execution_profile = match account {
        // The request names no login and runs on the one its Agent has. One
        // known by its ID alone must still be registered to start again:
        // forgotten meanwhile, the change can never apply, so it ends with
        // that cause, as a chosen account's does, instead of waiting out
        // its day.
        None => {
            state
                .credential_profiles
                .with_generation(&source.provider_id, &source.execution_profile)
                .await
                .map_err(|error| error.code().to_string())?;
            None
        }
        Some(pick) => Some(match &pick.id {
            None => AgentExecutionProfileV1::ProviderDefault,
            Some(reference_id) => {
                let registered = state
                    .credential_profiles
                    .registered_reference(provider_id, reference_id)
                    .await
                    .map_err(|error| error.code().to_string())?;
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: reference_id.clone(),
                    credential_generation: Some(registered.profile().credential_generation.clone()),
                }
            }
        }),
    };
    Ok(AgentRuntimeTransitionApplyBodyV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: source.agent_id.clone(),
        target_interaction_profile: change
            .choice
            .interaction_profile
            .unwrap_or(source.interaction_profile),
        expected_source_revision: Some(source.revision),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: change.shares_conversations,
        target_execution_profile,
        target_provider_id: move_to.map(|to| to.provider_id.clone()),
        // Without a model or effort of its choice, the Agent keeps what it
        // last ran on, as in a change that doesn't wait.
        target_launch_selection: (change.choice.model.is_some() || change.choice.effort.is_some())
            .then(|| change.choice.launch_over(source)),
    })
}

/// The Agent runs on the change: `tried` says how. Its commit removed the
/// row; a change that already matched what the Agent ran on committed
/// nothing, so the row goes here.
async fn over(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
    tried: Tried,
) -> Result<Tried, String> {
    state
        .store
        .remove_agent_runtime_at_rest_change(&change.agent_id, &change.change_id)
        .await
        .map_err(store_error)?;
    Ok(tried)
}

async fn end(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
    cause: &str,
) -> Result<Tried, String> {
    state
        .store
        .end_agent_runtime_at_rest_change(&change.agent_id, &change.change_id, cause)
        .await
        .map_err(store_error)?;
    Ok(Tried::Ended)
}

/// Deterministic inbox message IDs for one ended waiting change, so a
/// restarted backend never delivers a duplicate message.
fn ended_notice_ids(change_id: &str) -> crate::agent_inbox::InboxMessageIds {
    let mut hash = Sha256::new();
    hash.update(b"dure-at-rest-ended/v1\0");
    hash.update(change_id.as_bytes());
    let digest: String = hash.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    crate::agent_inbox::InboxMessageIds {
        interaction_id: format!("message.account-switch-ended.{digest}"),
        input_id: format!("account-switch-ended-{digest}"),
    }
}

fn ended_account_switch_message(
    change: &AgentRuntimeAtRestChangeV1,
    account: &str,
    cause: &str,
) -> crate::agent_inbox::InboxMessage {
    let (title, markdown) = if cause == "withdrawn" {
        (
            "Scheduled account switch withdrawn".to_owned(),
            format!("Your scheduled account switch to {account} was withdrawn."),
        )
    } else if cause == dure_app::AGENT_RUNTIME_AT_REST_DEADLINE_PASSED {
        let deadline = chrono::DateTime::from_timestamp_millis(change.deadline_ms)
            .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .unwrap_or_else(|| change.deadline_ms.to_string());
        (
            "Scheduled account switch timed out".to_owned(),
            format!(
                "Your scheduled account switch to `{account}` did not happen before its deadline \
                ({deadline}) because the session did not become idle in time. Nothing was \
                switched; this session is still running on its previous account."
            ),
        )
    } else {
        (
            "Scheduled account switch ended".to_owned(),
            format!(
                "Your scheduled account switch to `{account}` could not be applied ({cause}). \
                Nothing was switched; this session is still running on its previous account."
            ),
        )
    };
    crate::agent_inbox::InboxMessage {
        ids: ended_notice_ids(&change.change_id),
        title,
        markdown,
        from: None,
        hearing: crate::agent_inbox::Hearing::NextStep,
        chat_notice: None,
    }
}

/// Tells the Agent in its inbox once when an account switch it kept ended
/// without applying (deadline passed or a recorded cause), so a scheduled
/// switch never vanishes silently (#4644). An Agent that can't receive yet
/// (such as while restarting back onto its previous account) is tried again
/// on the next tick.
async fn tell_ended_if_needed(state: &ServiceState, agent_id: &AgentIdV1) {
    let Ok(Some(change)) = held(state, agent_id).await else {
        return;
    };
    let Ok(now) = clock_at_least(0) else {
        return;
    };
    let Some(cause) = change.cause_at(now) else {
        return;
    };
    tell_ended(state, &change, cause).await;
}

async fn tell_ended(state: &ServiceState, change: &AgentRuntimeAtRestChangeV1, cause: &str) {
    let Some(account_pick) = &change.choice.account else {
        return;
    };
    if state.at_rest.was_notified(&change.change_id) {
        return;
    }
    let Ok(outcomes) = state.store.restart_outcomes(&change.change_id).await else {
        return;
    };
    if outcomes.as_ref().is_some_and(|list| list.is_empty())
        || (outcomes.is_none() && cause == "withdrawn")
    {
        return;
    }
    let reports_restart = outcomes.is_some();
    let account = account_pick.id.as_deref().unwrap_or("default");
    let mut message = ended_account_switch_message(change, account, cause);
    let recipient = crate::child_result_delivery::ChildParent::Agent {
        agent_id: change.agent_id.clone(),
        session: None,
    };
    let settled = match crate::agent_inbox::AgentInbox::of(state, &recipient).await {
        Ok(None) => true,
        Ok(Some(inbox)) => {
            if let Some(outcomes) = outcomes {
                message.markdown += &left_work::switch_text(state, outcomes, None).await;
            }
            inbox.deliver(state, message).await.is_ok()
        }
        Err(_) => false,
    };
    if settled {
        if reports_restart {
            let _ = state
                .store
                .consume_restart_outcomes(&change.change_id)
                .await;
        } else {
            let _ = state.store.drop_expired_restart(&change.change_id).await;
        }
        state.at_rest.mark_notified(&change.change_id);
    }
}

/// A commit or withdrawal removes the waiting row. Use the same two
/// notices on recovery as at commit and withdrawal, under the same lock.
pub(crate) async fn settle_restarts(state: &ServiceState) {
    let Ok(changes) = state.store.settled_restart_changes().await else {
        return;
    };
    'changes: for change in changes {
        let Some(_guard) = state.agent_operations.try_acquire(&change.agent_id) else {
            continue;
        };
        let Ok(outcomes) = state.store.restart_outcomes(&change.change_id).await else {
            continue;
        };
        let Some(outcomes) = outcomes else {
            let _ = state.store.drop_expired_restart(&change.change_id).await;
            continue;
        };
        // The Agent may have restarted again. The operation that switched
        // accounts still owns the notice, even when it is no longer current.
        for operation in outcomes.keys() {
            let Ok(record) = state.store.agent_runtime_transition(operation).await else {
                continue 'changes;
            };
            if let Some(committed) = record
                && committed.state == AgentRuntimeTransitionStateV1::Committed
                && committed.intent.moves_account()
                && committed
                    .ends_at_rest
                    .as_ref()
                    .and_then(|end| end.change_id.as_ref())
                    == Some(&change.change_id)
            {
                let Ok(Some(current)) = state.store.agent_runtime_selection(&change.agent_id).await
                else {
                    continue 'changes;
                };
                Box::pin(successor_prompt::tell_committed_target(
                    state,
                    &committed,
                    committed.updated_at_ms,
                    Some(&current),
                ))
                .await;
                continue 'changes;
            }
        }
        tell_ended(state, &change, "withdrawn").await;
    }
}

/// The target did not start after the source stopped, and nobody watches:
/// the change ends with why, and the Agent goes back to what it ran on, as
/// the successor a person would choose for it. The why is written once. The
/// way back is asked for at every look until it is admitted, so a backend
/// that quit in between, or a store that failed, does not leave the Agent
/// stopped. A way back whose own start fails leaves the Agent as any change
/// whose target failed, for its person. The way back names no login: that
/// is the one the Agent ran on, with the generation it has now where nobody
/// claimed one, since no successor starts on a login nobody claimed.
async fn go_back(
    state: &ServiceState,
    change: &AgentRuntimeAtRestChangeV1,
    failed: &AgentRuntimeTransitionRecordV1,
) -> Result<Tried, String> {
    let cause = failed
        .target_failure
        .as_ref()
        .and_then(|failure| serde_json::to_value(failure.kind).ok())
        .and_then(|kind| kind.as_str().map(str::to_owned))
        .unwrap_or_else(|| COMMIT_REFUSED_CODE.to_owned());
    let first = change.cause.is_none();
    if first {
        end(state, change, &cause).await?;
    }
    let source = &failed.intent.source;
    let body = AgentRuntimeTransitionApplyBodyV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: source.agent_id.clone(),
        target_interaction_profile: source.interaction_profile,
        expected_source_revision: Some(source.revision),
        expected_operation_id: Some(failed.intent.operation_id.clone()),
        expected_journal_revision: None,
        source_stop_policy: failed.intent.source_stop_policy,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_provider_id: None,
        // Its terminal starts with what the conversation last ran on.
        target_launch_selection: None,
    };
    let attempt_id = format!("{}:{}:back", change.change_id, change.tries);
    if let Err(error) = Box::pin(apply_marked(
        state,
        &attempt_id,
        body,
        TargetActivation::Recovery,
        &AtRest::none(),
    ))
    .await
    {
        tracing::warn!(
            agent_id = %source.agent_id,
            error = %error.code,
            "an Agent did not go back to what it ran on after its waiting change failed"
        );
    }
    Ok(if first { Tried::Ended } else { Tried::Nothing })
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::AgentRuntimeAtRestPickV1;

    const ASKED_AT: i64 = 1_000;

    /// A change that waits for `account`, with or without its person's
    /// agreement that the accounts share the conversation's folder.
    fn held(account: Option<&str>, agreed: bool) -> AgentRuntimeAtRestChangeV1 {
        AgentRuntimeAtRestChangeV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            change_id: agent_runtime_at_rest_change_id("request-1"),
            asked_revision: 1,
            choice: AgentRuntimeAtRestChoiceV1 {
                account: account.map(|id| AgentRuntimeAtRestPickV1 {
                    id: Some(id.to_owned()),
                }),
                ..AgentRuntimeAtRestChoiceV1::default()
            },
            shares_conversations: agreed,
            goes_on_from: None,
            asked_at_ms: ASKED_AT,
            deadline_ms: ASKED_AT + AGENT_RUNTIME_AT_REST_MAX_WAIT_MS,
            cause: None,
            tries: 0,
        }
    }

    /// A request for `account` that carries no agreement.
    fn to(account: Option<&str>) -> AgentRuntimeTransitionApplyBodyV1 {
        AgentRuntimeTransitionApplyBodyV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: account.map(|id| {
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: id.to_owned(),
                    credential_generation: None,
                }
            }),
            target_provider_id: None,
            target_launch_selection: None,
        }
    }

    #[test]
    fn an_agreement_holds_for_the_account_that_waits_and_for_no_other() {
        let now = ASKED_AT + 1;
        let row = Row::Change(held(Some("home"), true));
        assert!(agreed_for(&row, &to(Some("home")), now));
        // Nobody agreed to another account, or to a request that names none.
        assert!(!agreed_for(&row, &to(Some("work")), now));
        assert!(!agreed_for(&row, &to(None), now));
        // Nobody agreed at all, or the change names no account.
        let not_agreed = Row::Change(held(Some("home"), false));
        assert!(!agreed_for(&not_agreed, &to(Some("home")), now));
        let no_account = Row::Change(held(None, true));
        assert!(!agreed_for(&no_account, &to(Some("home")), now));
    }

    #[test]
    fn a_change_that_ended_lends_no_agreement() {
        let mut ended = held(Some("home"), true);
        let deadline = ended.deadline_ms;
        assert!(agreed_for(
            &Row::Change(ended.clone()),
            &to(Some("home")),
            deadline - 1
        ));
        assert!(!agreed_for(
            &Row::Change(ended.clone()),
            &to(Some("home")),
            deadline
        ));
        ended.cause = Some("qa_target_rejected".to_owned());
        assert!(!agreed_for(
            &Row::Change(ended),
            &to(Some("home")),
            ASKED_AT + 1
        ));
    }
}
