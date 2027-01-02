//! Optional session-idle admission inside the existing backend lifetime.
//! This observes policy eligibility; Hmux remains the destructive authority.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::agent_operation_lock::AgentGuard;
use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore as _, AgentStartCauseV1,
};
use serde::Serialize;
use tokio::sync::Mutex;

use super::{
    HibernateBodyV1, ObservedIdleV1, hibernate_locked_with_repeat, idle_policy, session_has_inbox,
};
use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_runtime_transition_apply::left_work::{descendants, table_with};
use crate::agent_runtime_transition_apply::source_background_work::work_records_readable;
use crate::agent_runtime_transition_apply::{
    AgentRuntimeProjectionInspectObservationV1, RuntimeWorkspaceError,
    converge_native_provider_conversation, inspect_native_source, refusal_reason,
    runtime_operation_identity, runtime_workspace,
};
use crate::hmux_session_inspection::AgentRuntimeAttention;

const POLICY_ENV: &str = "DURE_SESSION_IDLE_AFTER_MS";
const SCAN_INTERVAL: Duration = Duration::from_secs(15);

/// Which attempt an Agent idle for `elapsed` is at, or `None` before the first
/// is due. A refused attempt is not repeated, so with a long `after` a Host
/// that missed one question would hold the Agent for that long again; the next
/// attempt comes after [`LONGEST_PAUSE`] at the latest.
pub(crate) fn attempt_interval(after: Duration, elapsed: Duration) -> Option<u128> {
    if elapsed < after {
        return None;
    }
    elapsed
        .as_millis()
        .checked_div(after.min(LONGEST_PAUSE).as_millis())
}

pub(crate) fn native_idle_attempt(
    body: &HibernateBodyV1,
    policy_revision: Option<u64>,
    after: Duration,
    elapsed: Duration,
) -> Result<Option<String>, String> {
    if after.is_zero() {
        return Err("runtime_idle_policy_unavailable".into());
    }
    let Some(interval) = attempt_interval(after, elapsed) else {
        return Ok(None);
    };
    let revision = policy_revision.ok_or_else(|| "runtime_idle_policy_unavailable".to_owned())?;
    body.expected_idle
        .as_ref()
        .ok_or("runtime_idle_source_unavailable")?;
    let request =
        serde_json::to_vec(body).map_err(|_| "runtime_idle_source_unavailable".to_owned())?;
    // Replays keep the exact request across backend lifetimes. A fresh stop
    // fence after a confirmed refusal is a new request, not a conflicting replay.
    // Including output here does not change the semantic idle eligibility clock.
    runtime_operation_identity(
        b"dure-native-semantic-idle-attempt/v2\0",
        &[
            &request,
            &revision.to_be_bytes(),
            &after.as_millis().to_be_bytes(),
            &interval.to_be_bytes(),
        ],
    )
    .map(|(_, attempt)| Some(attempt))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IdleStatus {
    schema_version: u16,
    configuration: &'static str,
    after_ms: Option<u64>,
    policy_revision: Option<u64>,
    observed_at_ms: Option<i64>,
    /// Each receipt describes a bounded page, not a complete session census.
    partial: bool,
    reason_code: Option<String>,
    agents: Vec<AgentIdleObservation>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdleObservation {
    agent_id: AgentIdV1,
    state: &'static str,
    observed_idle_ms: Option<u64>,
    reason_code: Option<String>,
    clock_source: Option<&'static str>,
}

impl AgentIdleObservation {
    fn of(agent_id: AgentIdV1, look: Look, clock: &'static str) -> Self {
        let (state, idle, reason_code) = match look {
            Look::Active => ("observing", None, None),
            Look::Idle(idle) => ("observing", Some(idle), None),
            Look::Held(idle, reason) => ("protected", idle, Some(reason)),
            Look::Rests(idle) => ("hibernate_requested", Some(idle), None),
        };
        Self {
            agent_id,
            state,
            observed_idle_ms: idle.and_then(|idle| u64::try_from(idle.as_millis()).ok()),
            reason_code,
            clock_source: idle.map(|_| clock),
        }
    }
}

pub(crate) struct IdleRuntime {
    seed: Result<idle_policy::Policy, &'static str>,
    // A disable receipt waits for admitted work; observation never waits for a stop.
    admission: Mutex<()>,
    status: Mutex<IdleStatus>,
    /// Per scheduled Chat, why its schedule's last idle hibernation was
    /// refused (#2554). Shown with the policy's own Agents and backed off
    /// while it repeats; memory only, so a backend restart starts over.
    scheduled_refusals: std::sync::Mutex<BTreeMap<AgentIdV1, ScheduledRefusal>>,
    /// Per terminal Agent, why its last automatic idle rest was refused.
    /// Backed off exponentially while the same refusal repeats at the same
    /// observed terminal state; memory only, so a backend restart starts over.
    terminal_refusals: std::sync::Mutex<BTreeMap<AgentIdV1, TerminalRefusal>>,
    /// Per terminal Agent whose Host doesn't say when its failure began, as
    /// older ones don't: that failure and when this backend first saw it.
    /// Memory only, so a backend restart starts over.
    failures: std::sync::Mutex<BTreeMap<AgentIdV1, (String, Instant)>>,
    /// Per terminal Agent resting before its provider's first report (such as a
    /// resumed Antigravity terminal): its quiet `(terminal_epoch,
    /// runtime_revision, output_seq)` stamp and when this backend first saw it
    /// resting there. Any output, draft, or runtime change resets the clock.
    before_first_report: std::sync::Mutex<BTreeMap<AgentIdV1, (String, Instant)>>,
}

/// What a refused idle hibernation of a scheduled Chat observed.
pub(crate) struct ScheduledRefusalObservation<'a> {
    pub(crate) reason_code: &'a str,
    pub(crate) stored_retained_reason: Option<String>,
    pub(crate) work: String,
    pub(crate) position: String,
    pub(crate) runtime_generation: &'a str,
}

/// A refused idle hibernation of a scheduled Chat.
#[derive(Clone, Debug)]
struct ScheduledRefusal {
    reason_code: String,
    /// The `SourceRetained` reason recorded in the transition journal, when
    /// the refusal came from a kept stop.
    stored_retained_reason: Option<String>,
    /// A digest of what the refusal named, never the names themselves: a
    /// label can hold a command line.
    work: String,
    /// The conversation's position when it was refused; any new activity
    /// moves it and starts the backoff over.
    position: String,
    /// The runtime it was refused on: a stop, a hibernation or a move ends
    /// that runtime, and with it the refusal.
    runtime_generation: String,
    refusals: u32,
    last_refused_ms: i64,
}

/// The observed idle state of a terminal Agent when a rest attempt was
/// refused. A person's message, a new turn, a restart or an attention change
/// changes this stamp and starts retries fresh.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TerminalIdleStamp {
    source_revision: i64,
    terminal_epoch: String,
    runtime_revision: u64,
    turn_completed_count: Option<u64>,
    attention_id: Option<String>,
}

/// A refused automatic idle rest of a terminal Agent.
#[derive(Clone, Debug)]
struct TerminalRefusal {
    reason_code: String,
    stored_retained_reason: Option<String>,
    stamp: TerminalIdleStamp,
    refusals: u32,
    last_refused_ms: i64,
}

/// A conversation's position: its newest row. Any new activity moves it.
pub(crate) fn conversation_position(page: &dure_app::AgentTimelinePageV1) -> String {
    format!(
        "{}:{}",
        page.final_cursor.epoch.as_str(),
        page.final_cursor.sequence
    )
}

/// Whether a scheduled Chat's refusal still holds: the Chat is awake on the
/// runtime it was refused on, at the same conversation position. A stop, a
/// hibernation (by hand or otherwise), a move to another runtime or new
/// activity ends it; so does anything that can't be read.
async fn refusal_holds(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    refusal: &ScheduledRefusal,
) -> bool {
    let Ok(AgentRuntimeObservedV1::Stable { authority, .. }) =
        crate::agent_runtime_projection::read_from(&state.store, agent_id).await
    else {
        return false;
    };
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = *authority else {
        return false;
    };
    if binding.runtime.runtime_generation != refusal.runtime_generation {
        return false;
    }
    matches!(
        crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1).await,
        Ok(Some(page)) if conversation_position(&page) == refusal.position
    )
}

/// How long a repeated refusal waits before the idle rule asks again:
/// `base`, `2 * base`, `4 * base`, then every `8 * base` (with `base` capped
/// at [`LONGEST_PAUSE`]). For the default 30-minute pause that is 30 minutes,
/// 1 hour, 2 hours, then every 4 hours.
pub(crate) fn refusal_backoff_ms(base: Duration, refusals: u32) -> i64 {
    let base_ms = i64::try_from(base.min(LONGEST_PAUSE).as_millis())
        .unwrap_or(i64::MAX)
        .max(1);
    base_ms.saturating_mul(1_i64 << refusals.clamp(1, 4).saturating_sub(1))
}

/// How long a repeated refusal waits before the schedule asks again:
/// 30 minutes, 1 hour, 2 hours, then every 4 hours.
pub(crate) fn scheduled_backoff_ms(refusals: u32) -> i64 {
    refusal_backoff_ms(LONGEST_PAUSE, refusals)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IdleInspection {
    #[serde(flatten)]
    status: IdleStatus,
    reclamation: super::reclamation::ReclamationObservation,
    last_week: Option<super::reclamation::WeekOfRests>,
}

impl Default for IdleRuntime {
    fn default() -> Self {
        Self::from_value(None)
    }
}

impl IdleStatus {
    fn from_policy(policy: Result<idle_policy::Record, &'static str>) -> Self {
        let (configuration, after_ms, revision, reason) = match policy {
            Ok(record) => (
                if record.policy.after_ms().is_some() {
                    "enabled"
                } else {
                    "disabled"
                },
                record.policy.after_ms(),
                Some(record.revision),
                None,
            ),
            Err(reason) => ("invalid", None, None, Some(reason.to_owned())),
        };
        Self {
            schema_version: 1,
            configuration,
            after_ms,
            policy_revision: revision,
            observed_at_ms: None,
            partial: false,
            reason_code: reason,
            agents: Vec::new(),
        }
    }

    fn same_policy(&self, other: &Self) -> bool {
        self.policy_revision == other.policy_revision
            && self.configuration == other.configuration
            && self.after_ms == other.after_ms
    }
}

fn policy_error(error: crate::ControlPlaneError) -> &'static str {
    match error {
        crate::ControlPlaneError::Invalid(code) if code.starts_with("runtime_idle_") => code,
        _ => "runtime_idle_policy_unavailable",
    }
}

impl IdleRuntime {
    pub(crate) fn from_environment() -> Self {
        let value = std::env::var_os(POLICY_ENV);
        Self::from_value(value.as_ref().map(|value| value.to_str().unwrap_or("")))
    }

    pub(crate) fn from_value(value: Option<&str>) -> Self {
        let seed = idle_policy::Policy::from_environment_value(value);
        let mut status = IdleStatus::from_policy(seed.map(|_| idle_policy::Record::default()));
        if let Ok(policy) = seed {
            status.after_ms = policy.after_ms();
            if status.after_ms.is_some() {
                status.configuration = "enabled";
            }
        }
        Self {
            seed,
            admission: Mutex::new(()),
            status: Mutex::new(status),
            scheduled_refusals: std::sync::Mutex::new(BTreeMap::new()),
            terminal_refusals: std::sync::Mutex::new(BTreeMap::new()),
            failures: std::sync::Mutex::new(BTreeMap::new()),
            before_first_report: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    /// How long `agent_id` has stood at `failure`, as far as this backend saw.
    fn failed_for(&self, agent_id: &AgentIdV1, failure: String) -> Duration {
        let now = Instant::now();
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seen = failures
            .entry(agent_id.clone())
            .or_insert_with(|| (failure.clone(), now));
        if seen.0 != failure {
            *seen = (failure, now);
        }
        now.saturating_duration_since(seen.1)
    }

    /// How long `agent_id` has quietly rested before its provider's first
    /// report at `stamp`, as far as this backend saw. Any change to the stamp
    /// starts the clock over.
    pub(crate) fn rested_before_first_report_for(
        &self,
        agent_id: &AgentIdV1,
        stamp: String,
    ) -> Duration {
        self.rested_before_first_report_at(agent_id, stamp, Instant::now())
    }

    fn rested_before_first_report_at(
        &self,
        agent_id: &AgentIdV1,
        stamp: String,
        now: Instant,
    ) -> Duration {
        let mut observed = self
            .before_first_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seen = observed
            .entry(agent_id.clone())
            .or_insert_with(|| (stamp.clone(), now));
        if seen.0 != stamp {
            *seen = (stamp, now);
        }
        now.saturating_duration_since(seen.1)
    }

    /// Forgets a terminal Agent's before-first-report idle observation once it
    /// rests, reports provider state, becomes active, or changes state.
    pub(crate) fn clear_before_first_report(&self, agent_id: &AgentIdV1) {
        self.before_first_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(agent_id);
    }

    /// Prunes before-first-report observations for agents that are no longer
    /// candidates after a full scan sweep.
    fn retain_before_first_report(&self, active: &BTreeSet<AgentIdV1>) {
        self.before_first_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|agent_id, _| active.contains(agent_id));
    }

    /// Whether the schedule may try to hibernate `agent_id` now: unless its
    /// last try was refused at this same conversation position and runtime
    /// generation and that refusal's backoff has not passed.
    pub(crate) fn scheduled_try_due(
        &self,
        agent_id: &AgentIdV1,
        position: &str,
        runtime_generation: &str,
        now_ms: i64,
    ) -> bool {
        let refusals = self
            .scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        refusals.get(agent_id).is_none_or(|refusal| {
            refusal.position != position
                || refusal.runtime_generation != runtime_generation
                || now_ms.saturating_sub(refusal.last_refused_ms)
                    >= scheduled_backoff_ms(refusal.refusals)
        })
    }

    /// Records a refused idle hibernation of a scheduled Chat. The same
    /// reason, retained cause, work and position count as a repeat; anything
    /// else starts over.
    pub(crate) fn record_scheduled_refusal(
        &self,
        agent_id: &AgentIdV1,
        observation: ScheduledRefusalObservation<'_>,
        now_ms: i64,
    ) {
        let mut refusals = self
            .scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let repeats = refusals
            .get(agent_id)
            .filter(|last| {
                last.reason_code == observation.reason_code
                    && last.stored_retained_reason == observation.stored_retained_reason
                    && last.work == observation.work
                    && last.position == observation.position
                    && last.runtime_generation == observation.runtime_generation
            })
            .map_or(0, |last| last.refusals);
        refusals.insert(
            agent_id.clone(),
            ScheduledRefusal {
                reason_code: observation.reason_code.to_owned(),
                stored_retained_reason: observation.stored_retained_reason,
                work: observation.work,
                position: observation.position,
                runtime_generation: observation.runtime_generation.to_owned(),
                refusals: repeats.saturating_add(1),
                last_refused_ms: now_ms,
            },
        );
    }

    /// The `SourceRetained` reason already stored for `agent_id` at `position`
    /// on `runtime_generation`, when a backed-off retry is due.
    pub(crate) fn scheduled_retained_reason(
        &self,
        agent_id: &AgentIdV1,
        position: &str,
        runtime_generation: &str,
    ) -> Option<String> {
        self.scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(agent_id)
            .filter(|last| {
                last.position == position && last.runtime_generation == runtime_generation
            })
            .and_then(|last| last.stored_retained_reason.clone())
    }

    /// What the last try to hibernate `agent_id` was refused with.
    pub(crate) fn last_refusal(&self, agent_id: &AgentIdV1) -> Option<String> {
        self.scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(agent_id)
            .map(|refusal| refusal.reason_code.clone())
    }

    /// Forgets a Chat's refusal once it hibernated or works again.
    pub(crate) fn clear_scheduled_refusal(&self, agent_id: &AgentIdV1) {
        self.scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(agent_id);
    }

    /// Whether an automatic idle rest of terminal `agent_id` at `stamp` may be
    /// tried at `now_ms`. `Ok(prior_retained_reason)` means due now (with any
    /// already-recorded `SourceRetained` reason for this exact stamp);
    /// `Err(reason_code)` holds the Agent until the refusal's backoff elapses.
    pub(crate) fn terminal_try_due(
        &self,
        agent_id: &AgentIdV1,
        stamp: &TerminalIdleStamp,
        after: Duration,
        now_ms: i64,
    ) -> Result<Option<String>, String> {
        let refusals = self
            .terminal_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(refusal) = refusals.get(agent_id) else {
            return Ok(None);
        };
        if &refusal.stamp != stamp {
            return Ok(None);
        }
        if now_ms.saturating_sub(refusal.last_refused_ms)
            < refusal_backoff_ms(after, refusal.refusals)
        {
            return Err(refusal.reason_code.clone());
        }
        Ok(refusal.stored_retained_reason.clone())
    }

    /// Records a refused automatic idle rest of a terminal Agent. The same
    /// reason, retained cause and observed stamp count as a repeat; anything
    /// else starts over.
    pub(crate) fn record_terminal_refusal(
        &self,
        agent_id: &AgentIdV1,
        reason_code: &str,
        stored_retained_reason: Option<String>,
        stamp: TerminalIdleStamp,
        now_ms: i64,
    ) {
        let mut refusals = self
            .terminal_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let repeats = refusals
            .get(agent_id)
            .filter(|last| {
                last.reason_code == reason_code
                    && last.stored_retained_reason == stored_retained_reason
                    && last.stamp == stamp
            })
            .map_or(0, |last| last.refusals);
        refusals.insert(
            agent_id.clone(),
            TerminalRefusal {
                reason_code: reason_code.to_owned(),
                stored_retained_reason,
                stamp,
                refusals: repeats.saturating_add(1),
                last_refused_ms: now_ms,
            },
        );
    }

    /// Forgets a terminal Agent's refusal once it rests, works again, or
    /// changes state.
    pub(crate) fn clear_terminal_refusal(&self, agent_id: &AgentIdV1) {
        self.terminal_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(agent_id);
    }

    /// Each scheduled Chat whose last idle hibernation was refused, as a
    /// protected Agent with the refusal's reason, beside the policy's own;
    /// only while the refusal still holds, and one that no longer does is
    /// forgotten.
    async fn add_scheduled_refusals(&self, state: &ServiceState, status: &mut IdleStatus) {
        let refusals = self
            .scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(agent_id, refusal)| (agent_id.clone(), refusal.clone()))
            .collect::<Vec<_>>();
        for (agent_id, refusal) in refusals {
            if status.agents.iter().any(|agent| agent.agent_id == agent_id) {
                continue;
            }
            if !refusal_holds(state, &agent_id, &refusal).await {
                self.forget_scheduled_refusal(&agent_id, &refusal);
                continue;
            }
            // The CLI and the desktop refuse an answer with more rows than
            // one census page holds; the rest stays for the next read.
            if status.agents.len() >= 64 {
                status.partial = true;
                break;
            }
            status.agents.push(AgentIdleObservation {
                agent_id,
                state: "protected",
                observed_idle_ms: None,
                reason_code: Some(refusal.reason_code),
                clock_source: Some("conversation"),
            });
        }
    }

    /// Forgets `refusal` unless a newer one replaced it meanwhile.
    fn forget_scheduled_refusal(&self, agent_id: &AgentIdV1, refusal: &ScheduledRefusal) {
        let mut refusals = self
            .scheduled_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if refusals.get(agent_id).is_some_and(|current| {
            current.last_refused_ms == refusal.last_refused_ms
                && current.position == refusal.position
                && current.runtime_generation == refusal.runtime_generation
        }) {
            refusals.remove(agent_id);
        }
    }

    fn refresh(&self, state: &ServiceState, status: &mut IdleStatus) {
        let current =
            IdleStatus::from_policy(idle_policy::load(state, self.seed).map_err(policy_error));
        if !status.same_policy(&current) {
            *status = current;
        }
    }

    pub(crate) async fn observe(&self, state: &ServiceState) -> IdleStatus {
        let mut observed = self.observe_policy(state).await;
        self.add_scheduled_refusals(state, &mut observed).await;
        observed
    }

    /// The policy's own status, without the scheduled Chats' refusals: what
    /// its census starts from and publishes.
    async fn observe_policy(&self, state: &ServiceState) -> IdleStatus {
        let mut status = self.status.lock().await;
        self.refresh(state, &mut status);
        status.clone()
    }

    pub(crate) async fn inspect_with_outcomes(&self, state: &ServiceState) -> IdleInspection {
        // Do not hold the policy lock across journal I/O or join the scheduler.
        // Disabled policies still expose previous stop/wake outcomes.
        IdleInspection {
            status: self.observe(state).await,
            reclamation: super::reclamation::observe(state).await,
            last_week: super::reclamation::last_week(state).await,
        }
    }

    pub(crate) async fn configure(
        &self,
        state: &ServiceState,
        body: idle_policy::ConfigureBody,
    ) -> Result<IdleStatus, crate::BackendDispatchError> {
        let _admission = self.admission.lock().await;
        let record = idle_policy::configure(state, body).map_err(policy_error)?;
        let mut status = self.status.lock().await;
        *status = IdleStatus::from_policy(Ok(record));
        Ok(status.clone())
    }

    #[cfg(test)]
    pub(crate) async fn inspect(&self) -> IdleStatus {
        self.status.lock().await.clone()
    }

    async fn publish(&self, state: &ServiceState, observation: IdleStatus) {
        let mut status = self.status.lock().await;
        self.refresh(state, &mut status);
        // A completed old-policy census cannot overwrite a concurrent configure.
        if status.same_policy(&observation) {
            *status = observation;
        }
    }
}

/// How long an Agent that a schedule started is idle before it rests.
/// Nobody watches it, so this holds whatever the policy says, unless that is
/// shorter.
const SCHEDULED_AFTER: Duration = Duration::from_secs(30 * 60);
/// The most Agents one pass stops: after an update, every Agent that nobody
/// used for a day is due at once.
const RESTS_PER_PASS: usize = 4;
/// The longest an Agent isn't looked at again.
const LONGEST_PAUSE: Duration = Duration::from_secs(30 * 60);
/// How long the list of the Agents that schedules started is good for.
const SCHEDULED_LIST_AGE: Duration = Duration::from_secs(10 * 60);

/// What keeps an Agent awake that a person started in a folder that is gone.
pub(crate) const FOLDER_GONE: &str = "runtime_idle_folder_gone";

/// What keeps an Agent awake whose failed turn account recovery continues.
const RECOVERY_CONTINUES: &str = "runtime_idle_recovery_continues";
/// What keeps an Agent awake whose person has something to answer.
pub(crate) const WAITS_FOR_ANSWER: &str = "runtime_idle_waits_for_answer";

/// What one look at an Agent came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Look {
    /// It works or waits for somebody.
    Active,
    /// Idle for this long, not yet long enough.
    Idle(Duration),
    /// Long enough, but this keeps it awake.
    Held(Option<Duration>, String),
    /// It was asked to rest.
    Rests(Duration),
}

/// The rule one Agent is held to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IdleRule {
    pub(crate) after: Duration,
    /// The policy's revision, part of an attempt's identity.
    pub(crate) revision: u64,
    /// A schedule started the Agent.
    pub(crate) scheduled: bool,
}

/// Where the worker stands between two passes.
#[derive(Default)]
pub(crate) struct IdleScan {
    policy: Option<IdleStatus>,
    cursor: Option<AgentIdV1>,
    /// What the last look at each Agent showed, and when the next is due.
    looks: BTreeMap<AgentIdV1, (Instant, AgentIdleObservation)>,
    scheduled: Option<ScheduledAgents>,
}

/// The Agents that schedules started, as last read.
struct ScheduledAgents {
    read: Instant,
    agents: BTreeSet<AgentIdV1>,
    /// Every Agent this answers for, whoever started it.
    asked: BTreeSet<AgentIdV1>,
}

impl IdleScan {
    /// Whether a schedule started each of `agents`. The list is read again
    /// once it is old, or an Agent this scan never looked at came.
    async fn learn_scheduled(
        &mut self,
        state: &ServiceState,
        agents: &[AgentIdV1],
    ) -> Result<(), dure_app::DomainStoreErrorV1> {
        let kept = self
            .scheduled
            .take()
            .filter(|last| last.read.elapsed() < SCHEDULED_LIST_AGE);
        if let Some(last) = &kept
            && agents.iter().all(|agent| last.asked.contains(agent))
        {
            self.scheduled = kept;
            return Ok(());
        }
        let mut asked = kept.map(|last| last.asked).unwrap_or_default();
        asked.extend(agents.iter().cloned());
        self.scheduled = Some(ScheduledAgents {
            read: Instant::now(),
            agents: state.store.scheduled_agents().await?,
            asked,
        });
        Ok(())
    }

    fn is_scheduled(&self, agent: &AgentIdV1) -> bool {
        self.scheduled
            .as_ref()
            .is_some_and(|last| last.agents.contains(agent))
    }
}

pub(crate) async fn run(state: Arc<ServiceState>) {
    let mut scan = IdleScan::default();
    let mut timer = tokio::time::interval(SCAN_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        pass(&state, &mut scan, SCHEDULED_AFTER).await;
    }
}

/// One pass of the one idle rule, over a page of the Agents that run, in a
/// terminal or as a Chat. Being idle only grows, so an Agent is looked at
/// again when it could be due, and at least every [`LONGEST_PAUSE`].
pub(crate) async fn pass(state: &ServiceState, scan: &mut IdleScan, scheduled_after: Duration) {
    let mut status = state.runtime_idle.observe_policy(state).await;
    let same = |policy: &IdleStatus| policy.same_policy(&status);
    if !scan.policy.as_ref().is_some_and(same) {
        *scan = IdleScan {
            policy: Some(status.clone()),
            ..IdleScan::default()
        };
    }
    let policy_after = status.after_ms.map(Duration::from_millis);
    status.agents.clear();
    status.partial = false;
    let mut unavailable = None;
    if !state.is_mutation_authority() {
        *scan = IdleScan::default();
        unavailable = Some("runtime_idle_authority_unavailable");
    } else {
        match page(state, scan).await {
            Ok(candidates) => look_at(state, scan, candidates, scheduled_after, &mut status).await,
            Err(_) => {
                scan.cursor = None;
                unavailable = Some("runtime_idle_candidates_unavailable");
            }
        }
    }
    // Without a policy only the Agents of schedules rest, and the status is
    // the policy's.
    if policy_after.is_some() {
        status.observed_at_ms = crate::now_ms().ok();
        status.reason_code = unavailable.map(str::to_owned);
        state.runtime_idle.publish(state, status).await;
    }
}

/// The next Agents to look at: those that rest already are left out.
async fn page(
    state: &ServiceState,
    scan: &mut IdleScan,
) -> Result<Vec<AgentIdV1>, dure_app::DomainStoreErrorV1> {
    let candidates = state
        .store
        .agent_runtime_idle_candidates(scan.cursor.as_ref())
        .await?;
    scan.learn_scheduled(state, &candidates).await?;
    Ok(candidates)
}

async fn look_at(
    state: &ServiceState,
    scan: &mut IdleScan,
    candidates: Vec<AgentIdV1>,
    scheduled_after: Duration,
    status: &mut IdleStatus,
) {
    let started = Instant::now();
    let policy_after = status.after_ms.map(Duration::from_millis);
    let full = candidates.len() == 64;
    let whole_sweep = scan.cursor.is_none() && !full;
    let sweep_agents: Option<BTreeSet<AgentIdV1>> =
        whole_sweep.then(|| candidates.iter().cloned().collect());
    status.partial = scan.cursor.is_some() || full;
    let last = scan.cursor.take();
    let mut done = last;
    let mut rests = 0;
    let mut ended_early = false;
    for agent_id in candidates {
        let scheduled = scan.is_scheduled(&agent_id);
        let after = match policy_after {
            Some(after) if scheduled => after.min(scheduled_after),
            None if scheduled => scheduled_after,
            Some(after) => after,
            None => {
                done = Some(agent_id);
                continue;
            }
        };
        if let Some((next, seen)) = scan.looks.get(&agent_id)
            && *next > started
        {
            status.agents.push(seen.clone());
            done = Some(agent_id);
            continue;
        }
        if rests == RESTS_PER_PASS {
            ended_early = true;
            break;
        }
        let rule = IdleRule {
            after,
            revision: status.policy_revision.unwrap_or_default(),
            scheduled,
        };
        let (look, clock) = {
            // A disable receipt waits for this one look, and no more follow.
            let _admission = state.runtime_idle.admission.lock().await;
            let current = state.runtime_idle.observe_policy(state).await;
            if !status.same_policy(&current) || !state.is_mutation_authority() {
                scan.cursor = None;
                return;
            }
            look(state, &agent_id, rule).await
        };
        let asked_to_rest = matches!(look, Look::Rests(_));
        rests += usize::from(asked_to_rest);
        let pause = (after / 6).min(LONGEST_PAUSE);
        let pause = match &look {
            Look::Idle(idle) => after.saturating_sub(*idle).min(pause),
            _ => pause,
        };
        let seen = AgentIdleObservation::of(agent_id.clone(), look, clock);
        status.agents.push(seen.clone());
        // One that rests is no candidate until a message wakes it, and then
        // what this look saw is over.
        if asked_to_rest {
            scan.looks.remove(&agent_id);
        } else {
            scan.looks
                .insert(agent_id.clone(), (Instant::now() + pause, seen));
        }
        done = Some(agent_id);
    }
    if ended_early || full {
        status.partial = true;
        scan.cursor = done;
    } else if let Some(active) = sweep_agents {
        state.runtime_idle.retain_before_first_report(&active);
    }
    // An Agent that is gone, or rests, is not looked at again.
    scan.looks
        .retain(|_, (next, _)| *next + LONGEST_PAUSE > started);
}

/// Looks at one Agent, and lets it rest where the rule says so. A terminal
/// Agent is idle by its Host's clock. A Chat has no Host, so its conversation
/// is the clock. Each reads the source again under the Agent's lock; this
/// only picks which, and names the clock.
async fn look(state: &ServiceState, agent_id: &AgentIdV1, rule: IdleRule) -> (Look, &'static str) {
    let selection = state.store.agent_runtime_selection(agent_id).await;
    let (looked, clock) = match selection {
        Ok(Some(selection))
            if selection.interaction_profile == AgentInteractionProfileV1::StructuredProtocol =>
        {
            let looked = crate::schedule_runtime::conversation::look(state, agent_id, rule).await;
            (looked, "conversation")
        }
        Ok(_) => (look_at_terminal(state, agent_id, rule).await, "host"),
        Err(_) => (Err("runtime_idle_source_unavailable".to_owned()), "host"),
    };
    let look = looked.unwrap_or_else(|reason| Look::Held(None, reason));
    (look, clock)
}

/// Holds a terminal Agent to `rule`. The Host keeps the idle clock; repeated
/// refusals at the same observed state back off exponentially and avoid adding
/// duplicate stored rows until a turn, message or state change starts fresh.
pub(crate) async fn look_at_terminal(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    rule: IdleRule,
) -> Result<Look, String> {
    let Captured {
        body,
        idle,
        source,
        process,
        stamp,
    } = match capture(state, agent_id).await {
        Ok(captured) => captured,
        Err(reason) => {
            if !is_transient_capture_error(&reason) {
                state.runtime_idle.clear_terminal_refusal(agent_id);
                state.runtime_idle.clear_before_first_report(agent_id);
            }
            return Err(reason);
        }
    };
    let attempt = native_idle_attempt(&body, Some(rule.revision), rule.after, idle)?;
    let Some(attempt) = attempt else {
        state.runtime_idle.clear_terminal_refusal(agent_id);
        return Ok(Look::Idle(idle));
    };
    // Nobody asked for this rest, so a message has to end it. A schedule
    // wakes its own Agent by a new Run.
    if !rule.scheduled {
        let provider = source.provider_id.as_str();
        if !crate::interaction_wake::reaches_a_fresh_process(provider) {
            let reason = "runtime_idle_not_woken_by_message".to_owned();
            return Ok(Look::Held(Some(idle), reason));
        }
        // It couldn't start there again.
        if matches!(
            runtime_workspace(state, &source).await,
            Err(RuntimeWorkspaceError::FolderRemoved(_))
        ) {
            return Ok(Look::Held(Some(idle), FOLDER_GONE.into()));
        }
    }
    let now = crate::now_ms().map_err(|_| "runtime_idle_clock_unavailable".to_owned())?;
    let prior_retained_reason = match state
        .runtime_idle
        .terminal_try_due(agent_id, &stamp, rule.after, now)
    {
        Ok(prior) => prior,
        Err(reason) => return Ok(Look::Held(Some(idle), reason)),
    };
    if !rule.scheduled
        && let Some(process) = process
        && command_runs_under(process).await?
    {
        let reason = "runtime_idle_command_running".to_owned();
        return Ok(Look::Held(Some(idle), reason));
    }
    if !state.is_mutation_authority() {
        return Err("runtime_idle_authority_unavailable".into());
    }
    Ok(
        match rest_with_repeat(state, &attempt, body, prior_retained_reason.as_deref()).await {
            Ok(_) => {
                state.runtime_idle.clear_terminal_refusal(agent_id);
                state.runtime_idle.clear_before_first_report(agent_id);
                Look::Rests(idle)
            }
            Err(error) => {
                let reason = refusal_reason(&error).to_owned();
                if is_terminal_rest_refusal(&error) {
                    let refused_at = crate::now_ms().unwrap_or(now);
                    state.runtime_idle.record_terminal_refusal(
                        agent_id,
                        &reason,
                        retained_reason_of(&error),
                        stamp,
                        refused_at,
                    );
                }
                Look::Held(Some(idle), reason)
            }
        },
    )
}

fn is_terminal_rest_refusal(error: &crate::BackendDispatchError) -> bool {
    error.code == crate::agent_runtime_stop_boundary::SOURCE_RETAINED_CODE
        || error.code == "agent_runtime_source_busy"
}

fn is_transient_capture_error(code: &str) -> bool {
    matches!(
        code,
        "runtime_idle_agent_busy"
            | "runtime_idle_authority_unavailable"
            | "runtime_idle_policy_unavailable"
            | "runtime_idle_source_unavailable"
            | "hmux_descriptor_timeout"
            | "hmux_descriptor_unavailable"
    )
}

/// How much later than its provider a shell starts at the earliest to be a
/// command's, not that of a helper the provider starts with itself.
const HELPERS_START_WITHIN_MS: u64 = 2 * 60 * 1_000;

/// Whether a command that the provider in `process` started still runs under
/// it, whether or not the provider says so. Providers start a command in a
/// session of its own and keep helpers, such as an MCP server, in theirs. For
/// one that doesn't, a shell that started after its helpers is a command too.
/// A process table that can't be read, or is incomplete, holds the Agent.
async fn command_runs_under(process: u32) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let table = table_with(process, Duration::from_millis(500))?;
        let started = |pid| {
            hebbian_process_sampler::process_start_time(pid)
                .and_then(hebbian_process_sampler::process_start_unix_ms)
        };
        Ok::<_, std::io::Error>(command_under(&table, process, started))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
    .ok_or_else(|| "runtime_idle_source_unavailable".to_owned())
}

/// `None` when nothing says since when `root` runs, or in which session.
fn command_under(
    table: &[hebbian_process_sampler::ProcessRecord],
    root: u32,
    started: impl Fn(u32) -> Option<u64>,
) -> Option<bool> {
    let since = started(root)?;
    let session = table.iter().find(|one| one.pid == root)?.session_id;
    let is_shell = |command: &str| {
        let program = command.split_whitespace().next().unwrap_or_default();
        let name = program.rsplit('/').next().unwrap_or_default();
        matches!(
            name.trim_start_matches('-'),
            "sh" | "bash" | "zsh" | "dash" | "fish" | "ksh"
        )
    };
    Some(descendants(table, root).into_iter().any(|one| {
        // One that ended since runs nothing any more.
        started(one.pid).is_some_and(|at| {
            one.session_id != session
                || (is_shell(&one.command) && at > since.saturating_add(HELPERS_START_WITHIN_MS))
        })
    }))
}

/// [`look_at_terminal`] for an Agent that a schedule started, with what held
/// it as the error.
#[cfg(test)]
pub(crate) async fn hibernate_if_host_idle(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    revision: u64,
    after: Duration,
) -> Result<(), String> {
    let rule = IdleRule {
        after,
        revision,
        scheduled: true,
    };
    match look_at_terminal(state, agent_id, rule).await? {
        Look::Held(_, reason) => Err(reason),
        _ => Ok(()),
    }
}

/// Refuses an Agent whose failed turn account recovery is going to continue
/// (#3928). A store that can't say keeps it awake too.
pub(crate) async fn refuse_what_recovery_continues(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(), String> {
    match crate::agent_recovery::holds_turn(state, agent_id).await {
        Ok(false) => Ok(()),
        Ok(true) => Err(RECOVERY_CONTINUES.into()),
        Err(_) => Err("runtime_idle_source_unavailable".into()),
    }
}

/// Refuses an Agent that somebody keeps awake (#3928), or whose move to another
/// provider waits for an answer (#2857). A store that can't say keeps it awake
/// too.
async fn refuse_kept_awake(state: &ServiceState, agent_id: &AgentIdV1) -> Result<(), String> {
    match state.store.agent_kept_awake(agent_id).await {
        Ok(true) => return Err("runtime_idle_kept_awake".into()),
        Err(_) => return Err("runtime_idle_source_unavailable".into()),
        Ok(false) => {}
    }
    // Trust moves the Agent from where it runs, so it waits there.
    match Box::pin(crate::folder_questions::moves::waits(state, agent_id)).await {
        Ok(false) => Ok(()),
        Ok(true) => Err("runtime_idle_waits_for_answer".into()),
        Err(_) => Err("runtime_idle_source_unavailable".into()),
    }
}

/// The `SourceRetained` reason recorded by a failed stop, including a
/// diagnostic `keptCause`, when `error` is `agent_runtime_source_retained`.
pub(crate) fn retained_reason_of(error: &crate::BackendDispatchError) -> Option<String> {
    if error.code != crate::agent_runtime_stop_boundary::SOURCE_RETAINED_CODE {
        return None;
    }
    error
        .details
        .as_ref()
        .and_then(|details| {
            details
                .get("reasonCode")
                .or_else(|| details.get("keptCause"))
        })
        .and_then(serde_json::Value::as_str)
        .filter(|reason| !reason.is_empty())
        .map(str::to_owned)
}

/// The stop every idle rule ends in, terminal or chat. The rule read the
/// Agent's source under an earlier guard, so the Agent may be kept awake
/// since: that is asked again here, under the guard that stops it, with
/// [`refuse_what_a_rest_would_lose`].
#[cfg(test)]
pub(crate) async fn rest(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    rest_with_repeat(state, attempt_id, body, None).await
}

/// [`rest`], carrying any `SourceRetained` reason already stored for the same
/// unchanged idle state so a backed-off retry discards a duplicate admitted row.
pub(crate) async fn rest_with_repeat(
    state: &ServiceState,
    attempt_id: &str,
    body: HibernateBodyV1,
    repeat_retained_reason: Option<&str>,
) -> Result<AgentRuntimeProjectionInspectObservationV1, crate::BackendDispatchError> {
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    refuse_kept_awake(state, &body.agent_id).await?;
    if let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_locked(state, &body.agent_id).await?
    {
        refuse_what_a_rest_would_lose(state, &selection, &authority).await?;
    }
    hibernate_locked_with_repeat(
        state,
        attempt_id,
        body,
        AgentStartCauseV1::Request,
        repeat_retained_reason,
    )
    .await
}

/// Refuses an Agent that would miss something in its sleep, which nobody asked
/// for (#3928): one whose records of scheduled wakes can't be read, and a
/// terminal without an inbox whose child may still report, since a result
/// wakes only an Agent that has one. A message from another computer waits for
/// an inbox whether or not the Agent runs, so it holds nothing here.
async fn refuse_what_a_rest_would_lose(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<(), String> {
    if let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = authority
        && !session_has_inbox(state, authority, &selection.provider_id).await
        && crate::run_links::waits_for_a_child(state, &selection.agent_id)
            .await
            .map_err(|_| "runtime_idle_source_unavailable".to_owned())?
    {
        return Err("runtime_idle_waits_for_child".into());
    }
    if let Some(conversation) = authority.provider_conversation_ref()
        && !work_records_readable(state, selection, conversation).await
    {
        return Err("runtime_idle_records_unreadable".into());
    }
    Ok(())
}

/// [`lock_stable_source`] for an idle rule, which leaves an Agent that
/// somebody keeps awake alone.
pub(crate) async fn lock_restable_source(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<
    (
        AgentGuard,
        Box<AgentRuntimeSelectionV1>,
        Box<AgentRuntimeBindingAuthorityV1>,
    ),
    String,
> {
    let source = lock_stable_source(state, agent_id).await?;
    refuse_kept_awake(state, agent_id).await?;
    Ok(source)
}

/// Take the Agent's operation lock within an idle scan's budget and read its
/// stable runtime source. Every idle rule, terminal or chat, starts here, as
/// does a Chat's move to this build, and keeps the guard for as long as it
/// inspects that source.
pub(crate) async fn lock_stable_source(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<
    (
        AgentGuard,
        Box<AgentRuntimeSelectionV1>,
        Box<AgentRuntimeBindingAuthorityV1>,
    ),
    String,
> {
    let guard = tokio::time::timeout(
        Duration::from_secs(1),
        state.agent_operations.acquire(agent_id),
    )
    .await
    .map_err(|_| "runtime_idle_agent_busy".to_owned())?;
    if !state.is_mutation_authority() {
        return Err("runtime_idle_authority_unavailable".into());
    }
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_locked(state, agent_id).await?
    else {
        return Err("runtime_idle_source_not_stable".into());
    };
    Ok((guard, selection, authority))
}

/// An Agent's stable native source as an idle rule reads it.
struct Captured {
    /// Its fenced hibernation.
    body: HibernateBodyV1,
    /// How long its Host has seen it idle.
    idle: Duration,
    source: AgentRuntimeSelectionV1,
    /// The process its Host runs the provider in.
    process: Option<u32>,
    /// The observed state stamp used to back off repeated identical refusals.
    stamp: TerminalIdleStamp,
}

async fn capture(state: &ServiceState, agent_id: &AgentIdV1) -> Result<Captured, String> {
    let (_guard, mut selection, mut authority) = lock_restable_source(state, agent_id).await?;
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority: native } = authority.as_mut() else {
        return Err("runtime_idle_source_unsupported".into());
    };
    // The Host pass read this exact Host gone, so a session show would show
    // only that: all that may be left is a managed rehost's successor to
    // publish.
    let inspected = if state.host_absences.archives(native) {
        None
    } else {
        Some(inspect_native_source(state, &selection, native).await)
    };
    // Healthy sessions retain the existing hot path. A retired or missing
    // descriptor needs durable successor publication before idle observation.
    let needs_publication = match &inspected {
        None
        | Some(Err(
            crate::HmuxSessionInspectionFailure::DescriptorUnavailable
            | crate::HmuxSessionInspectionFailure::DescriptorUnprobed,
        )) => true,
        Some(Ok(inspection)) => inspection.is_exited_exact(),
        Some(Err(_)) => false,
    };
    let inspection = if needs_publication
        && crate::agent_runtime_native_rehost::request::publish_swept_successor_locked(
            state, &selection, native,
        )
        .await
        .map_err(|error| error.code)?
    {
        let AgentRuntimeObservedV1::Stable {
            selection: published_selection,
            authority: published_authority,
        } = read_locked(state, agent_id).await?
        else {
            return Err("runtime_idle_source_not_stable".into());
        };
        selection = published_selection;
        authority = published_authority;
        let AgentRuntimeBindingAuthorityV1::NativeCli { authority: native } = authority.as_ref()
        else {
            return Err("runtime_idle_source_unsupported".into());
        };
        inspect_native_source(state, &selection, native).await
    } else {
        inspected.ok_or("runtime_idle_host_gone")?
    }
    .map_err(|error| error.code().to_owned())?;
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority: native } = authority.as_mut() else {
        return Err("runtime_idle_source_unsupported".into());
    };
    // Share admission's convergence to the conversation the Host reports. A
    // pane need not be mounted to retain the identity learned by its Host, and
    // hibernation must wake the conversation the process runs now.
    let (converged, conversation) =
        converge_native_provider_conversation(state, &selection, native.clone(), &inspection)
            .await
            .map_err(|error| error.code)?;
    if conversation.as_option().is_none() {
        return Err("agent_runtime_provider_conversation_unavailable".into());
    }
    *native = converged;
    let attention = inspection
        .agent_runtime_state
        .as_ref()
        .map_or(AgentRuntimeAttention::None, |state| state.attention);
    // Its Host refuses these too, without saying which.
    if matches!(
        attention,
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired
    ) {
        return Err(WAITS_FOR_ANSWER.into());
    }
    let fence = inspection
        .managed_stop_quiescence_fence()
        .map_err(str::to_owned)?;
    let elapsed = if attention == AgentRuntimeAttention::Error {
        state.runtime_idle.clear_before_first_report(agent_id);
        refuse_what_recovery_continues(state, agent_id).await?;
        if inspection.controller_input_pending != Some(false) {
            return Err("hmux_semantic_idle_observation_unavailable".into());
        }
        // A Host counts no idle time after a failed turn, but newer ones say
        // when that failure began.
        match inspection.attention_since_unix_ms() {
            Some(since) => Duration::from_millis({
                let now = crate::now_ms().map_err(|_| "runtime_idle_policy_unavailable")?;
                now.unsigned_abs().saturating_sub(since)
            }),
            None => {
                let failure = inspection.attention_id().unwrap_or_default();
                let failure = format!("{}:{failure}", inspection.terminal_epoch);
                state.runtime_idle.failed_for(agent_id, failure)
            }
        }
    } else {
        match inspection.semantic_idle_age() {
            Ok(age) => {
                state.runtime_idle.clear_before_first_report(agent_id);
                age
            }
            Err("hmux_semantic_idle_observation_unavailable")
                if inspection.rests_before_first_report_for_idle() =>
            {
                let stamp = format!(
                    "{}:{}:{}",
                    inspection.terminal_epoch,
                    fence.runtime_revision(),
                    fence.observed_through_output_seq()
                );
                state
                    .runtime_idle
                    .rested_before_first_report_for(agent_id, stamp)
            }
            Err(reason) => {
                state.runtime_idle.clear_before_first_report(agent_id);
                return Err(reason.to_owned());
            }
        }
    };
    let stamp = TerminalIdleStamp {
        source_revision: selection.revision,
        terminal_epoch: inspection.terminal_epoch.clone(),
        runtime_revision: fence.runtime_revision(),
        turn_completed_count: inspection.turn_completed_count(),
        attention_id: inspection.attention_id().map(str::to_owned),
    };
    Ok(Captured {
        body: HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            expected_source_revision: selection.revision,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: Some(ObservedIdleV1 {
                source_authority: *authority,
                runtime_revision: fence.runtime_revision(),
                observed_through_output_seq: fence.observed_through_output_seq(),
            }),
        },
        idle: elapsed,
        source: *selection,
        process: inspection.live_provider_process(),
        stamp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #3928: a command the provider runs keeps the Agent awake, though the
    /// provider doesn't report it; what the provider started with doesn't.
    #[test]
    fn a_command_has_its_own_session_or_is_a_shell_that_started_late() {
        const STARTED: u64 = 1_000_000;
        const LATER: u64 = STARTED + 60 * 60 * 1_000;
        // The provider is 10, started by the Host's 1. 20 and 30 are below it.
        const ITS_OWN: u32 = 30;
        let holds = |parent: u32, session: u32, command: &str, started: u64| {
            let row = |pid, parent_pid, session_id, command: &str| {
                hebbian_process_sampler::ProcessRecord {
                    pid,
                    parent_pid,
                    session_id,
                    command: command.into(),
                }
            };
            let table = [
                row(30, parent, session, command),
                row(20, 10, 1, "node /opt/mcp-server.js"),
                row(10, 1, 1, "claude"),
            ];
            command_under(&table, 10, |pid| match pid {
                10 => Some(STARTED),
                20 => Some(LATER),
                30 => Some(started),
                _ => None,
            })
        };
        let holds =
            |parent, session, command, started| holds(parent, session, command, started).unwrap();
        assert!(holds(10, 1, "/bin/zsh -c sleep 600", LATER));
        assert!(holds(20, 1, "-bash", LATER));
        assert!(!holds(10, 1, "/bin/sh /opt/mcp.sh", STARTED + 5_000));
        assert!(!holds(10, 1, "node watcher.js", LATER), "a late helper");
        // Whatever its name, and also when it started with the provider.
        assert!(holds(10, ITS_OWN, "python3 -m http.server", STARTED));
        assert!(holds(20, ITS_OWN, "/bin/sh server.sh", STARTED + 5_000));
        assert!(!holds(1, ITS_OWN, "/bin/zsh", LATER), "somebody else's");
        assert_eq!(command_under(&[], 10, |_| None), None);
    }

    /// The real process table answers for a process that runs.
    #[tokio::test]
    async fn a_running_provider_without_a_command_is_read() {
        let mut provider = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let runs = command_runs_under(provider.id()).await;
        provider.kill().unwrap();
        provider.wait().unwrap();
        assert_eq!(runs, Ok(false));
    }

    /// The real process table shows a server the provider left running, though
    /// no shell runs it and it started with the provider.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_real_command_without_a_shell_is_seen() {
        // `setsid` becomes the program, as a provider's own start of one does.
        let mut provider = std::process::Command::new("sh")
            .args(["-c", "setsid sleep 20 & wait"])
            .spawn()
            .unwrap();
        let mut runs = Ok(false);
        for _ in 0..50 {
            runs = command_runs_under(provider.id()).await;
            if runs == Ok(true) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        provider.kill().unwrap();
        provider.wait().unwrap();
        assert_eq!(runs, Ok(true));
    }

    /// A refusal that repeats is asked again after 30 minutes, 1 hour,
    /// 2 hours, then every 4 hours (#2554). New activity, other work or a
    /// clear starts over at once. Whether it is shown is the workflow
    /// tests' part: that needs the conversation.
    #[test]
    fn a_scheduled_refusal_backs_off_while_it_repeats() {
        const HALF_HOUR: i64 = 30 * 60 * 1_000;
        let idle = IdleRuntime::from_value(None);
        let agent = AgentIdV1::new("scheduled-chat").unwrap();
        let refuse = |work: &str, at: i64| {
            idle.record_scheduled_refusal(
                &agent,
                ScheduledRefusalObservation {
                    reason_code: "agent_background_work",
                    stored_retained_reason: None,
                    work: work.into(),
                    position: "epoch:5".into(),
                    runtime_generation: "runtime-1",
                },
                at,
            );
        };
        assert!(idle.scheduled_try_due(&agent, "epoch:5", "runtime-1", 0));

        let mut at = 0;
        for wait in [
            HALF_HOUR,
            2 * HALF_HOUR,
            4 * HALF_HOUR,
            8 * HALF_HOUR,
            8 * HALF_HOUR,
        ] {
            refuse("work-a", at);
            assert!(!idle.scheduled_try_due(&agent, "epoch:5", "runtime-1", at + wait - 1));
            assert!(idle.scheduled_try_due(&agent, "epoch:5", "runtime-1", at + wait));
            at += wait;
        }

        // New activity in the conversation or a rotated runtime generation:
        // asked again at once.
        assert!(idle.scheduled_try_due(&agent, "epoch:6", "runtime-1", at + 1));
        assert!(idle.scheduled_try_due(&agent, "epoch:5", "runtime-2", at + 1));
        // Other work at the same position starts the backoff over.
        refuse("work-b", at);
        assert!(idle.scheduled_try_due(&agent, "epoch:5", "runtime-1", at + HALF_HOUR));

        idle.clear_scheduled_refusal(&agent);
        assert!(idle.scheduled_try_due(&agent, "epoch:5", "runtime-1", at + 1));
    }

    #[test]
    fn terminal_refusal_backs_off_exponentially_and_resets_on_new_turn_or_reason_change() {
        let idle = IdleRuntime::from_value(None);
        let agent = AgentIdV1::new("terminal-agent").unwrap();
        let after = Duration::from_secs(60);
        let base_ms = 60_000_i64;
        let stamp = |runtime_revision: u64, turns: u64| TerminalIdleStamp {
            source_revision: 1,
            terminal_epoch: "epoch-1".into(),
            runtime_revision,
            turn_completed_count: Some(turns),
            attention_id: None,
        };
        let initial = stamp(3, 1);
        assert_eq!(idle.terminal_try_due(&agent, &initial, after, 0), Ok(None));

        let mut at = 0;
        for wait in [base_ms, 2 * base_ms, 4 * base_ms, 8 * base_ms, 8 * base_ms] {
            idle.record_terminal_refusal(
                &agent,
                "agent_runtime_source_retained",
                Some("host_reports_change".into()),
                initial.clone(),
                at,
            );
            assert_eq!(
                idle.terminal_try_due(&agent, &initial, after, at + wait - 1),
                Err("agent_runtime_source_retained".into())
            );
            assert_eq!(
                idle.terminal_try_due(&agent, &initial, after, at + wait),
                Ok(Some("host_reports_change".into()))
            );
            at += wait;
        }

        // A new turn changes the stamp and starts fresh immediately without
        // carrying the previous retained reason.
        let after_turn = stamp(4, 2);
        assert_eq!(
            idle.terminal_try_due(&agent, &after_turn, after, at + 1),
            Ok(None)
        );

        // A different retained reason at the same stamp resets the backoff.
        idle.record_terminal_refusal(
            &agent,
            "agent_runtime_source_retained",
            Some("host_still_starting".into()),
            initial.clone(),
            at,
        );
        assert_eq!(
            idle.terminal_try_due(&agent, &initial, after, at + base_ms),
            Ok(Some("host_still_starting".into()))
        );

        idle.clear_terminal_refusal(&agent);
        assert_eq!(
            idle.terminal_try_due(&agent, &initial, after, at + 1),
            Ok(None)
        );
    }

    #[test]
    fn before_first_report_idle_clock_advances_only_while_stamp_is_unchanged() {
        let idle = IdleRuntime::from_value(None);
        let agent = AgentIdV1::new("resumed-agy").unwrap();
        let start = Instant::now();
        assert_eq!(
            idle.rested_before_first_report_at(&agent, "epoch-1:2:5".into(), start),
            Duration::ZERO
        );
        assert_eq!(
            idle.rested_before_first_report_at(
                &agent,
                "epoch-1:2:5".into(),
                start + Duration::from_secs(12),
            ),
            Duration::from_secs(12)
        );
        // Typing or erasing a draft advances output_seq and resets the clock.
        assert_eq!(
            idle.rested_before_first_report_at(
                &agent,
                "epoch-1:2:7".into(),
                start + Duration::from_secs(15),
            ),
            Duration::ZERO
        );
        assert_eq!(
            idle.rested_before_first_report_at(
                &agent,
                "epoch-1:2:7".into(),
                start + Duration::from_secs(20),
            ),
            Duration::from_secs(5)
        );
        idle.clear_before_first_report(&agent);
        assert_eq!(
            idle.rested_before_first_report_at(
                &agent,
                "epoch-1:2:7".into(),
                start + Duration::from_secs(25),
            ),
            Duration::ZERO
        );
    }

    #[test]
    fn a_refused_rest_is_tried_again_after_half_an_hour_at_the_latest() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        let day = minutes(24 * 60);
        assert_eq!(attempt_interval(day, day - Duration::from_millis(1)), None);
        let first = attempt_interval(day, day).unwrap();
        assert_eq!(attempt_interval(day, day + minutes(29)), Some(first));
        assert_eq!(attempt_interval(day, day + minutes(30)), Some(first + 1));
        assert_eq!(attempt_interval(minutes(1), minutes(2)), Some(2));
    }

    #[test]
    fn native_idle_attempt_survives_restart_and_is_scoped_to_policy_source_and_interval() {
        use dure_app::{
            AgentCheckpointBindingAuthorityV1, RuntimeKindIdV1, SessionBindingRecordV1,
        };
        // Selection, full native authority and semantic activity: the
        // fields of a body an attempt is scoped to.
        type IdleSource = (i64, AgentRuntimeBindingAuthorityV1, u64);
        let agent = AgentIdV1::new("idle-agent").unwrap();
        let source = (
            3,
            AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: AgentCheckpointBindingAuthorityV1 {
                    schema_version: 1,
                    binding: SessionBindingRecordV1 {
                        agent_id: agent.clone(),
                        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                        session_id: "session-1".into(),
                        provider_conversation_id: Some("conversation-1".into()),
                        credential_reference_id: None,
                        binding_generation: 1,
                        bound_at_ms: 10,
                    },
                    runtime_workspace_id: "workspace-1".into(),
                    runner_principal: "principal-1".into(),
                    runner_instance: "instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-1".into(),
                    terminal_epoch: "terminal-1".into(),
                    updated_at_ms: 10,
                },
            },
            7,
        );
        let threshold = Duration::from_secs(60);
        let body = |source: &IdleSource| HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            expected_source_revision: source.0,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: Some(ObservedIdleV1 {
                source_authority: source.1.clone(),
                runtime_revision: source.2,
                observed_through_output_seq: 1,
            }),
        };
        let attempt = |source: &IdleSource, policy, seconds| {
            native_idle_attempt(
                &body(source),
                policy,
                threshold,
                Duration::from_secs(seconds),
            )
            .unwrap()
        };
        assert_eq!(attempt(&source, Some(2), 59), None);
        let first = attempt(&source, Some(2), 60).unwrap();
        let mut fresh_fence = body(&source);
        fresh_fence
            .expected_idle
            .as_mut()
            .unwrap()
            .observed_through_output_seq += 1;
        assert_ne!(
            native_idle_attempt(&fresh_fence, Some(2), threshold, Duration::from_secs(90)).unwrap(),
            Some(first.clone()),
            "fresh output after a retained stop needs a distinct exact request without resetting semantic idle age"
        );
        let restored = serde_json::from_slice(&serde_json::to_vec(&source).unwrap()).unwrap();
        assert_eq!(
            attempt(&restored, Some(2), 90),
            Some(first.clone()),
            "no backend-local clock or random generation enters a native attempt"
        );
        assert_ne!(attempt(&source, Some(2), 120), Some(first.clone()));
        assert_ne!(attempt(&source, Some(3), 90), Some(first.clone()));
        let mut changed = source.clone();
        changed.0 += 1;
        assert_ne!(attempt(&changed, Some(2), 90), Some(first.clone()));
        changed = source.clone();
        changed.2 += 1;
        assert_ne!(attempt(&changed, Some(2), 90), Some(first.clone()));
        changed = source.clone();
        let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &mut changed.1 else {
            unreachable!()
        };
        authority.host_instance_id = "host-2".into();
        assert_ne!(attempt(&changed, Some(2), 90), Some(first));
        assert!(native_idle_attempt(&body(&source), None, threshold, threshold).is_err());
        assert!(native_idle_attempt(&body(&source), Some(2), Duration::ZERO, threshold).is_err());
    }

    #[tokio::test]
    async fn policy_requires_explicit_bounded_configuration() {
        let unset = IdleRuntime::default().inspect().await;
        assert_eq!(unset.configuration, "enabled");
        assert_eq!(unset.after_ms, Some(86_400_000));
        for value in [
            "",
            "0",
            "999",
            "-1",
            "1000 ",
            "01000",
            "2592000001",
            "18446744073709551616",
        ] {
            let policy = IdleRuntime::from_value(Some(value));
            assert!(policy.inspect().await.after_ms.is_none());
            assert_eq!(policy.inspect().await.configuration, "invalid");
        }
        let policy = IdleRuntime::from_value(Some("1800000"));
        let status = policy.inspect().await;
        assert_eq!(status.configuration, "enabled");
        assert_eq!(status.after_ms, Some(1_800_000));
        assert_eq!(
            status.observed_at_ms, None,
            "configuration is not observation evidence"
        );
    }
}
