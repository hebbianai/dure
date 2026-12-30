//! One event-driven execution loop for queued human input and explicit goals.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AgentGoalRecordV1, AgentGoalStatusV1, AgentGoalStore, AgentIdV1, AgentInteractionProfileV1,
    AgentQueuedTurnStore, AgentRecoveryStore, AgentRuntimeTransitionStore, AgentTimelineStore,
};
use tokio::sync::{broadcast, mpsc};
use tokio::task::{Id, JoinSet};

use crate::agent_conversation::AgentConversationNotificationKindV1;
use crate::agent_conversation_api::AgentConversationApiErrorV1;
use crate::agent_recovery::AgentRecoveryHoldV1;
use crate::backend_log::{
    self,
    event::{AgentId, ChatStep, Reason, chat_step_failed, chat_work_stopped},
};
use crate::{
    ServiceState, agent_goal, agent_recovery, agent_runtime_recovery, host_pass, now_ms, phone_hub,
};

pub(crate) mod cut_turn;

/// The wait before the first retry of owed work; each further failure in a
/// row doubles it, up to `RETRY_MAX_MS`.
const RETRY_MIN_MS: i64 = 1_000;
const RETRY_MAX_MS: i64 = 30_000;

/// Why a step stopped short. Owed work is still durable but has no other
/// wake-up: the input is still queued, or the loop could not read whether
/// anything was due. A goal or recovery outcome is recorded by its owner and
/// is not owed.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Stalled {
    code: &'static str,
    owed: bool,
}

impl Stalled {
    pub(crate) fn owed(code: &'static str) -> Self {
        Self { code, owed: true }
    }

    fn settled(code: &'static str) -> Self {
        Self { code, owed: false }
    }
}

/// A recovery store failure left no outcome recorded on the attempt, so the
/// loop owes another try; every other recovery error settled its attempt.
fn recovery_stalled(code: &'static str) -> Stalled {
    if code == "agent_recovery_store_failed" {
        Stalled::owed(code)
    } else {
        Stalled::settled(code)
    }
}

/// A step the loop runs at a time rather than on a notification.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Owed {
    /// Re-read which Agents have work, as at startup.
    Scan,
    Agent(AgentIdV1),
}

/// When the loop next owes a step: a recovery that waits for its provider's
/// limit to reset, a refused steer waiting for another offer, or a failed
/// step that needs a retry without waiting for another notification.
#[derive(Default)]
struct Wakes {
    at_ms: BTreeMap<Owed, Wake>,
    /// The current run of failures of each retried step, and its reason.
    failures: BTreeMap<Owed, (u32, &'static str)>,
    /// The last settled (`retries: false`) failure logged per Agent, kept until
    /// that Agent succeeds, retries, fails for another reason, or receives a
    /// state/timeline/recovery change.
    settled_failures: BTreeMap<AgentIdV1, &'static str>,
}

/// A recovery has a wall-clock target. A provider delay must also expire
/// after the requested interval on the same monotonic clock as its timer.
struct Wake {
    at_ms: i64,
    deadline: Option<tokio::time::Instant>,
}

impl Wake {
    fn remaining(&self, now_ms: i64) -> Duration {
        let wall = Duration::from_millis(self.at_ms.saturating_sub(now_ms).max(0) as u64);
        self.deadline.map_or(wall, |t| {
            let remaining = t.saturating_duration_since(tokio::time::Instant::now());
            wall.min(Duration::from_millis(
                remaining.as_nanos().div_ceil(1_000_000) as u64,
            ))
        })
    }
}

impl Wakes {
    fn hold(&mut self, owed: Owed, at_ms: i64, now_ms: i64) {
        self.failures.remove(&owed);
        if let Owed::Agent(agent_id) = &owed {
            self.settled_failures.remove(agent_id);
        }
        let delay = Duration::from_millis(at_ms.saturating_sub(now_ms).max(0) as u64);
        let deadline = tokio::time::Instant::now().checked_add(delay);
        self.at_ms.insert(owed, Wake { at_ms, deadline });
    }

    fn settle(&mut self, owed: &Owed) {
        self.failures.remove(owed);
        self.at_ms.remove(owed);
        if let Owed::Agent(agent_id) = owed {
            self.settled_failures.remove(agent_id);
        }
    }

    /// Records a settled failure that will not be retried by this loop.
    /// Repeated scans for the same unchanged reason log only once until
    /// something changes for the Agent.
    fn settled_failed(&mut self, agent_id: AgentIdV1, code: &'static str) {
        let owed = Owed::Agent(agent_id.clone());
        self.failures.remove(&owed);
        self.at_ms.remove(&owed);
        if self.settled_failures.insert(agent_id.clone(), code) != Some(code) {
            backend_log::record(chat_step_failed(
                AgentId::of(&agent_id),
                ChatStep::Continue,
                Reason::of(code),
                false,
            ));
        }
    }

    /// Clears any deduplicated settled failure for `agent_id` once a new event
    /// arrives for it, so a later failure under the new state is logged again.
    fn changed(&mut self, agent_id: &AgentIdV1) {
        self.settled_failures.remove(agent_id);
    }

    /// Clears all deduplicated settled failures when notifications lagged so a
    /// missed state or timeline change does not suppress a new failure.
    fn clear_settled_failures(&mut self) {
        self.settled_failures.clear();
    }

    /// Schedules the next attempt of a failed step. A run of failures
    /// reports once for each reason.
    fn failed(&mut self, owed: Owed, code: &'static str, now_ms: i64) {
        if let Owed::Agent(agent_id) = &owed {
            self.settled_failures.remove(agent_id);
        }
        let (failures, reported) = self.failures.get(&owed).copied().unwrap_or((0, ""));
        if reported != code {
            let (agent, step) = match &owed {
                Owed::Scan => (None, ChatStep::ReadWork),
                Owed::Agent(agent_id) => (AgentId::of(agent_id), ChatStep::Continue),
            };
            backend_log::record(chat_step_failed(agent, step, Reason::of(code), true));
        }
        let failures = failures.saturating_add(1);
        self.at_ms.insert(
            owed.clone(),
            Wake {
                at_ms: now_ms.saturating_add(retry_delay_ms(failures)),
                deadline: None,
            },
        );
        self.failures.insert(owed, (failures, code));
    }

    /// Schedules a scan unless one is already due. Notifications that could
    /// not be resolved in a burst share it.
    fn owe_scan(&mut self, code: &'static str, now_ms: i64) {
        if !self.at_ms.contains_key(&Owed::Scan) {
            self.failed(Owed::Scan, code, now_ms);
        }
    }

    /// How long until the earliest wake, capped so a far reset re-reads the
    /// clock: a computer that slept past it continues soon after waking.
    fn until_next(&self, now_ms: i64) -> Option<Duration> {
        let earliest = self
            .at_ms
            .values()
            .map(|wake| wake.remaining(now_ms))
            .min()?;
        Some(earliest.min(Duration::from_secs(60)))
    }

    /// Removes and returns the steps due now. A failure run is kept until the
    /// step settles, so its next failure waits longer.
    fn take_due(&mut self, now_ms: i64) -> Vec<Owed> {
        let due: Vec<_> = self
            .at_ms
            .iter()
            .filter(|(_, wake)| wake.remaining(now_ms).is_zero())
            .map(|(owed, _)| owed.clone())
            .collect();
        for owed in &due {
            self.at_ms.remove(owed);
        }
        due
    }
}

pub(crate) fn retry_delay_ms(failures: u32) -> i64 {
    RETRY_MIN_MS
        .saturating_mul(1 << failures.saturating_sub(1).min(5))
        .min(RETRY_MAX_MS)
}

fn clock() -> Result<i64, &'static str> {
    now_ms().map_err(|_| "agent_conversation_clock_unavailable")
}

async fn enqueue_active(
    state: &ServiceState,
    pending: &mut BTreeSet<AgentIdV1>,
) -> Result<(), &'static str> {
    pending.extend(
        state
            .store
            .agents_with_recovery()
            .await
            .map_err(|_| "agent_recovery_store_failed")?,
    );
    pending.extend(
        state
            .store
            .agents_with_queued_turns()
            .await
            .map_err(|_| "agent_queue_store_failed")?,
    );
    pending.extend(
        state
            .store
            .active_agent_goals()
            .await
            .map_err(|_| "agent_goal_store_failed")?
            .into_iter()
            .map(|goal| goal.agent_id),
    );
    Ok(())
}

async fn scan(
    state: &ServiceState,
    pending: &mut BTreeSet<AgentIdV1>,
    wakes: &mut Wakes,
) -> Result<(), &'static str> {
    let registered = pend_registered(state, pending, wakes).await;
    match enqueue_active(state, pending).await.and(registered) {
        Ok(()) => wakes.settle(&Owed::Scan),
        Err(code) => wakes.failed(Owed::Scan, code, clock()?),
    }
    Ok(())
}

/// Pends the Agents of the conversations registered since this last ran: a
/// conversation a relaunch took over after a cut turn may have nothing else
/// that pends it (#3099). Those whose binding could not be read are kept for
/// the scan's retry.
async fn pend_registered(
    state: &ServiceState,
    pending: &mut BTreeSet<AgentIdV1>,
    wakes: &mut Wakes,
) -> Result<(), &'static str> {
    // A registration cleared the login failure or park recovery kept of
    // them (#2662): their readers read them again, also when nothing else
    // they read changes.
    for agent_id in state.agent_conversation_runtimes.take_cleared_waits() {
        wakes.changed(&agent_id);
        let _ = state
            .agent_conversations
            .publish_recovery_change(&agent_id)
            .await;
    }
    let mut unread = Vec::new();
    for interaction_session_id in state.agent_conversation_runtimes.take_registered() {
        match state.store.agent_interaction(&interaction_session_id).await {
            Ok(Some(binding)) => {
                wakes.changed(&binding.agent_id);
                pending.insert(binding.agent_id);
            }
            Ok(None) => {}
            Err(_) => unread.push(interaction_session_id),
        }
    }
    if unread.is_empty() {
        return Ok(());
    }
    state.agent_conversation_runtimes.keep_registered(unread);
    Err("agent_conversation_store_failed")
}

/// One step for an Agent. The result is its earliest scheduled wake-up.
pub(crate) async fn advance(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    goal: Option<&AgentGoalRecordV1>,
) -> Result<Option<i64>, Stalled> {
    state.compactions.check_action(agent_id);
    let recovery = agent_recovery::advance(state, agent_id).await;
    let wake_at_ms = match recovery {
        Ok(AgentRecoveryHoldV1::WaitsUntil(at)) => Some(at),
        _ => None,
    };
    // A native terminal Agent has no structured conversation to queue turns,
    // recover cut turns, or advance goals in, even when its prior Chat
    // conversation binding remains stored. Pause any active goal left from
    // before the switch; account recovery above is all this loop runs for it.
    if state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?
        .is_some_and(|selection| {
            selection.interaction_profile == AgentInteractionProfileV1::NativeCli
        })
    {
        if let Some(goal) = goal {
            agent_goal::settle_stopped(state, goal)
                .await
                .map_err(Stalled::owed)?;
        }
        return recovery.map(|_| wake_at_ms).map_err(Stalled::settled);
    }
    let Some(binding) = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?
    else {
        return recovery.map(|_| wake_at_ms).map_err(recovery_stalled);
    };
    // Before what waits: that was sent behind the lost turn. A question that
    // could not be asked never ends a goal.
    let now = clock().map_err(Stalled::owed)?;
    let mut wake_at_ms = match cut_turn::ask_for_lost_answer(state, &binding, now).await {
        Ok(until) => wake_at_ms.into_iter().chain(until).min(),
        Err(stalled) if goal.is_none() => return Err(stalled),
        Err(_) => wake_at_ms,
    };
    if matches!(recovery, Ok(AgentRecoveryHoldV1::Released)) {
        // A notice that can't be put back now is tried again later. It ends
        // no goal and holds up nothing else that waits.
        let retry = match crate::child_result_notices::retry(state, &binding, now).await {
            Ok(retry) => retry,
            Err(code) => {
                backend_log::record(chat_step_failed(
                    AgentId::of(agent_id),
                    ChatStep::Continue,
                    Reason::of(code),
                    true,
                ));
                Some(now.saturating_add(RETRY_MAX_MS))
            }
        };
        wake_at_ms = wake_at_ms.into_iter().chain(retry).min();
    }
    if state
        .store
        .has_queued_agent_turns(&binding.interaction_session_id)
        .await
        .map_err(|_| Stalled::owed("agent_queue_store_failed"))?
    {
        return match state.agent_conversations.start_queued_turn(&binding).await {
            Ok(started) => {
                let Ok(provider) = state.agent_conversation_runtimes.resolve(&binding) else {
                    return Ok(wake_at_ms);
                };
                let mut wake_at_ms = wake_at_ms;
                if provider.steers() {
                    let retry = state
                        .store
                        .next_queued_steer_retry_at_ms(
                            &binding.interaction_session_id,
                            &binding.runtime,
                        )
                        .await
                        .map_err(|_| Stalled::owed("agent_queue_store_failed"))?;
                    wake_at_ms = wake_at_ms.into_iter().chain(retry).min();
                }
                if started.is_some() {
                    return Ok(wake_at_ms);
                }
                let delay = provider.admission(None).and_then(super::Admission::delay);
                match delay {
                    Some(delay) => {
                        let at = clock()
                            .map_err(Stalled::owed)?
                            .saturating_add(delay.as_millis() as i64 + 1);
                        Ok(Some(wake_at_ms.map_or(at, |wake| wake.min(at))))
                    }
                    None => Ok(wake_at_ms),
                }
            }
            // A close fences this exact runtime before it stops its client.
            // Unlike a missing store record this cannot be fixed by retrying.
            Err(AgentConversationApiErrorV1::NotFound)
                if matches!(
                    state.agent_conversation_runtimes.resolve(&binding),
                    Err(AgentConversationApiErrorV1::NotFound)
                ) =>
            {
                Ok(wake_at_ms)
            }
            // No provider takes the input and no effect was claimed. Runtime
            // recovery relaunches the conversation, or wakes it from
            // hibernation. Its completion, or the
            // registration of a runtime launched by anyone, wakes this loop
            // to start the input.
            Err(AgentConversationApiErrorV1::RuntimeUnavailable) => {
                agent_runtime_recovery::request_stable(state, agent_id).await;
                Ok(wake_at_ms)
            }
            // A failed claim leaves the input queued. A provider refusal has
            // recorded its outcome; the retry claims the next input, if any.
            Err(error) => Err(Stalled::owed(error.code())),
        };
    }
    if recovery.map_err(recovery_stalled)?.owns() {
        return Ok(wake_at_ms);
    }
    // A provider that ended in the middle of a turn took no ending with it,
    // so the turn read as running until the person wrote again. Runtime
    // recovery relaunches the conversation as it does for input that waits:
    // the relaunch closes that turn as cut off, keeping what it received,
    // and the next message finds a provider (#2583).
    if turn_left_without_provider(state, &binding).await? {
        agent_runtime_recovery::request_stable(state, agent_id).await;
    } else {
        match cut_turn::tell(state, &binding).await {
            // The relaunched conversation is told that its turn was cut off
            // (#3099). That input is queued now: the step it wakes starts
            // it, and a goal goes on after its turn.
            Ok(true) => return Ok(wake_at_ms),
            Ok(false) => {}
            // A notice that could not be given never ends a goal: the
            // goal's step goes on without it.
            Err(stalled) if goal.is_some() => {
                backend_log::record(chat_step_failed(
                    AgentId::of(agent_id),
                    ChatStep::TellCutTurn,
                    Reason::of(stalled.code),
                    false,
                ));
            }
            Err(stalled) => return Err(stalled),
        }
    }
    match goal {
        Some(goal) => agent_goal::advance(state, goal)
            .await
            .map(|()| None)
            .map_err(Stalled::settled),
        None => Ok(wake_at_ms),
    }
}

/// Ends the goal whose step failed. False when that could not be recorded:
/// the goal is still active and its step is owed again.
async fn fail_goal(state: &ServiceState, agent_id: &AgentIdV1, revision: u64, code: &str) -> bool {
    let Ok(now) = now_ms() else {
        return false;
    };
    match state
        .store
        .fail_agent_goal(agent_id, revision, code, now)
        .await
    {
        Ok(Some(_)) => {
            if let Err(error) = state
                .agent_conversations
                .publish_goal_change(agent_id)
                .await
            {
                backend_log::record(chat_step_failed(
                    AgentId::of(agent_id),
                    ChatStep::PublishGoal,
                    Reason::of(error.code()),
                    false,
                ));
            }
            true
        }
        Ok(None) => true,
        Err(_) => false,
    }
}

async fn run_inner(state: Arc<ServiceState>) -> Result<(), &'static str> {
    state.wait_for_mutation_authority().await;
    let mut notifications = state.agent_conversations.state_notifications();
    // Native terminal failures live in their Hosts, not in conversation
    // notifications; recovery's reader of the Host pass wakes the same owner
    // for them. The phone hub's watch reads the same pass for its alerts,
    // and nudges it through the hub; the hub's rows read it too.
    // Child-result delivery reads it for the terminal children it keeps an
    // inspection of.
    let (native_wake, mut native_failures) = mpsc::unbounded_channel();
    let pass = tokio::spawn(host_pass::run(
        Arc::clone(&state),
        vec![
            Box::new(agent_recovery::NativeFailures::new(
                native_wake,
                state.native_limits.clone(),
                Arc::clone(&state.native_recovery_watches),
            )),
            Box::new(phone_hub::AlertWatch::new(&state)),
            Box::new(phone_hub::LiveStates::new()),
            Box::new(state.child_hosts.reader()),
            Box::new(state.wake_watch.reader()),
            Box::new(state.at_rest.reader()),
            Box::new(state.start_queue.reader()),
            Box::new(host_pass::ProviderConversations),
        ],
        state.phone_hub.nudges(),
    ));
    let _pass = pass_guard(pass);
    let mut pending = BTreeSet::new();
    let mut running: HashMap<Id, (AgentIdV1, Option<u64>)> = HashMap::new();
    let mut wakes = Wakes::default();
    let mut jobs = JoinSet::new();
    scan(&state, &mut pending, &mut wakes).await?;
    loop {
        let ready: Vec<_> = pending
            .iter()
            .filter(|agent_id| !running.values().any(|(running, _)| running == *agent_id))
            .cloned()
            .collect();
        for agent_id in ready {
            pending.remove(&agent_id);
            let goal = match state.store.agent_goal(&agent_id).await {
                Ok(goal) => goal.filter(|goal| goal.status == AgentGoalStatusV1::Active),
                Err(_) => {
                    wakes.failed(Owed::Agent(agent_id), "agent_goal_store_failed", clock()?);
                    continue;
                }
            };
            let revision = goal.as_ref().map(|goal| goal.revision);
            let worker = Arc::clone(&state);
            let target = agent_id.clone();
            let task = jobs.spawn(async move { advance(&worker, &target, goal.as_ref()).await });
            running.insert(task.id(), (agent_id, revision));
        }
        let next_wake = wakes.until_next(clock()?);
        tokio::select! {
            _ = tokio::time::sleep(next_wake.unwrap_or_default()), if next_wake.is_some() => {
                for owed in wakes.take_due(clock()?) {
                    match owed {
                        Owed::Agent(agent_id) => { pending.insert(agent_id); }
                        Owed::Scan => scan(&state, &mut pending, &mut wakes).await?,
                    }
                }
            }
            _ = state.goal_wakeup.notified() => scan(&state, &mut pending, &mut wakes).await?,
            // A provider that takes input now, possibly launched outside
            // runtime recovery: input that waited for it starts, and a
            // conversation it took over after a cut turn is told (#3099).
            () = state.agent_conversation_runtimes.registered() => scan(&state, &mut pending, &mut wakes).await?,
            Some(agent_id) = native_failures.recv() => {
                wakes.changed(&agent_id);
                pending.insert(agent_id);
            }
            notification = notifications.recv() => match notification {
                Ok(notification) => {
                    if notification.kinds.iter().all(|kind| *kind == AgentConversationNotificationKindV1::LiveText) { continue; }
                    let only_meta = notification.kinds.iter().all(|kind| matches!(kind, AgentConversationNotificationKindV1::LiveText | AgentConversationNotificationKindV1::Goal | AgentConversationNotificationKindV1::Recovery));
                    let state_change = notification.kinds.iter().any(|kind| {
                        matches!(
                            kind,
                            AgentConversationNotificationKindV1::Runtime
                                | AgentConversationNotificationKindV1::PendingRequests
                                | AgentConversationNotificationKindV1::Recovery
                                | AgentConversationNotificationKindV1::Goal
                        )
                    });
                    let timeline_change = notification
                        .kinds
                        .contains(&AgentConversationNotificationKindV1::Timeline);
                    match state.store.agent_interaction(&notification.interaction_session_id).await {
                        Ok(Some(binding)) => {
                            if state_change {
                                state.agent_unfinished.runtime_changed(&binding.agent_id);
                            } else if timeline_change {
                                let working = crate::agent_conversation_outcome::read_tail(
                                    &state.store,
                                    &binding,
                                    1,
                                )
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|page| page.active_turn.is_some());
                                state
                                    .agent_unfinished
                                    .chat_timeline_changed(&binding.agent_id, working);
                            }
                            if !only_meta {
                                wakes.changed(&binding.agent_id);
                                pending.insert(binding.agent_id);
                            }
                        }
                        Ok(None) => {}
                        Err(_) if !only_meta => wakes.owe_scan("agent_conversation_store_failed", clock()?),
                        Err(_) => {}
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    wakes.clear_settled_failures();
                    scan(&state, &mut pending, &mut wakes).await?;
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            completed = jobs.join_next_with_id(), if !jobs.is_empty() => {
                let Some(completed) = completed else { continue; };
                let (id, outcome) = match completed {
                    Ok((id, result)) => (id, result),
                    Err(error) => (error.id(), Err(Stalled::owed("agent_conversation_worker_failed"))),
                };
                let Some((agent_id, revision)) = running.remove(&id) else { continue; };
                let owed = Owed::Agent(agent_id.clone());
                match outcome {
                    Ok(Some(at)) => wakes.hold(owed, at, clock()?),
                    Ok(None) => wakes.settle(&owed),
                    Err(stalled) => {
                        let goal_recorded = match revision {
                            Some(revision) => fail_goal(&state, &agent_id, revision, stalled.code).await,
                            None => true,
                        };
                        if stalled.owed || !goal_recorded {
                            wakes.failed(owed, stalled.code, clock()?);
                        } else {
                            wakes.settled_failed(agent_id, stalled.code);
                        }
                    }
                }
            }
        }
    }
}

/// Whether a turn is running in the conversation while no provider takes it:
/// the conversation's runtime left the registry, as a provider whose
/// connection ended does.
pub(crate) async fn turn_left_without_provider(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Result<bool, Stalled> {
    let without_provider = match state.agent_conversation_runtimes.resolve(binding) {
        Ok(commands) => !commands.connection_open(),
        Err(AgentConversationApiErrorV1::RuntimeUnavailable) => true,
        Err(_) => false,
    };
    if !without_provider {
        return Ok(false);
    }
    shows_a_running_turn(state, binding)
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))
}

/// Whether the conversation shows a turn that has not ended: one its
/// provider runs, and one that is being handed to it.
pub(crate) async fn shows_a_running_turn(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
) -> Result<bool, dure_app::DomainStoreErrorV1> {
    let read = state
        .store
        .read_agent_timeline(&dure_app::AgentTimelineReadRequestV1 {
            schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: dure_app::AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 1,
        })
        .await?;
    Ok(matches!(
        read,
        dure_app::AgentTimelineReadV1::Page { page } if page.active_turn.is_some()
    ))
}

/// Stops the Host pass when the loop that consumes its wakes ends.
fn pass_guard(task: tokio::task::JoinHandle<()>) -> impl Drop {
    struct Abort(tokio::task::JoinHandle<()>);
    impl Drop for Abort {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    Abort(task)
}

/// Ends only when notifications close or the clock is unreadable: a store
/// failure leaves its work owed instead.
pub(crate) async fn run(state: Arc<ServiceState>) {
    if let Err(code) = run_inner(state).await {
        backend_log::record(chat_work_stopped(Reason::of(code)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_doubles_up_to_the_cap() {
        let delays: Vec<_> = (1..=7).map(retry_delay_ms).collect();
        assert_eq!(delays, [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]);
        assert_eq!(retry_delay_ms(u32::MAX), RETRY_MAX_MS);
    }

    #[test]
    fn a_due_step_is_taken_once_and_unresolved_notifications_share_one_scan() {
        let agent = Owed::Agent(AgentIdV1::new("agent-1").unwrap());
        let mut wakes = Wakes::default();
        wakes.failed(agent.clone(), "agent_queue_store_failed", 0);
        wakes.owe_scan("agent_conversation_store_failed", 0);
        wakes.owe_scan("agent_conversation_store_failed", 0);
        assert_eq!(wakes.until_next(0), Some(Duration::from_secs(1)));
        assert!(wakes.take_due(999).is_empty());

        assert_eq!(wakes.take_due(1_000), [Owed::Scan, agent.clone()]);
        assert_eq!(
            wakes.until_next(1_000),
            None,
            "a taken step is not due again"
        );

        // The run continues: the next failure waits twice as long.
        wakes.failed(agent.clone(), "agent_queue_store_failed", 1_000);
        assert_eq!(wakes.until_next(1_000), Some(Duration::from_secs(2)));
        // A recovery hold replaces the retry and ends the run.
        wakes.hold(agent.clone(), 10_000, 1_000);
        assert_eq!(wakes.until_next(1_000), Some(Duration::from_secs(9)));
        wakes.settle(&agent);
        wakes.failed(agent.clone(), "agent_queue_store_failed", 1_000);
        assert_eq!(wakes.until_next(1_000), Some(Duration::from_secs(1)));
    }

    #[test]
    fn failed_steps_record_chat_step_failed_once_per_reason() {
        let _ = backend_log::take_recorded();
        let agent_id = AgentIdV1::new("agent-0123456789abcdef0123456789abcdef").unwrap();
        let mut wakes = Wakes::default();
        wakes.failed(Owed::Scan, "agent_conversation_store_failed", 0);
        wakes.failed(Owed::Scan, "agent_conversation_store_failed", 1_000);
        wakes.failed(Owed::Agent(agent_id.clone()), "agent_queue_store_failed", 0);
        wakes.failed(
            Owed::Agent(agent_id.clone()),
            "agent_queue_store_failed",
            1_000,
        );
        let events = backend_log::take_recorded();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].name(), "chat_step_failed");
        assert_eq!(events[0].field("agent"), Some(&serde_json::Value::Null));
        assert_eq!(
            events[0].field("step"),
            Some(&serde_json::json!("read_work"))
        );
        assert_eq!(
            events[0].field("reason"),
            Some(&serde_json::json!("agent_conversation_store_failed"))
        );
        assert_eq!(events[0].field("retries"), Some(&serde_json::json!(true)));
        assert_eq!(events[1].name(), "chat_step_failed");
        assert_eq!(
            events[1].field("agent"),
            Some(&serde_json::json!(agent_id.as_str()))
        );
        assert_eq!(
            events[1].field("step"),
            Some(&serde_json::json!("continue"))
        );
        assert_eq!(
            events[1].field("reason"),
            Some(&serde_json::json!("agent_queue_store_failed"))
        );
        assert_eq!(events[1].field("retries"), Some(&serde_json::json!(true)));
    }

    #[test]
    fn settled_failures_log_once_per_reason_until_changed_or_cleared() {
        let _ = backend_log::take_recorded();
        let agent_id = AgentIdV1::new("agent-0123456789abcdef0123456789abcdef").unwrap();
        let mut wakes = Wakes::default();

        // Repeated settled failures with the same reason log only once.
        wakes.settled_failed(agent_id.clone(), "agent_recovery_failed");
        wakes.settled_failed(agent_id.clone(), "agent_recovery_failed");
        wakes.settled_failed(agent_id.clone(), "agent_recovery_failed");
        let events = backend_log::take_recorded();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "chat_step_failed");
        assert_eq!(
            events[0].field("reason"),
            Some(&serde_json::json!("agent_recovery_failed"))
        );
        assert_eq!(events[0].field("retries"), Some(&serde_json::json!(false)));

        // A different reason logs once for the new reason.
        wakes.settled_failed(agent_id.clone(), "agent_recovery_accounts_exhausted");
        wakes.settled_failed(agent_id.clone(), "agent_recovery_accounts_exhausted");
        let events = backend_log::take_recorded();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].field("reason"),
            Some(&serde_json::json!("agent_recovery_accounts_exhausted"))
        );

        // A change notification or step settlement resets deduplication.
        wakes.changed(&agent_id);
        wakes.settled_failed(agent_id.clone(), "agent_recovery_accounts_exhausted");
        assert_eq!(backend_log::take_recorded().len(), 1);

        wakes.settle(&Owed::Agent(agent_id.clone()));
        wakes.settled_failed(agent_id.clone(), "agent_recovery_accounts_exhausted");
        assert_eq!(backend_log::take_recorded().len(), 1);

        // Broadcast lag clears dedup so a missed state change logs once more.
        wakes.clear_settled_failures();
        wakes.settled_failed(agent_id, "agent_recovery_accounts_exhausted");
        assert_eq!(backend_log::take_recorded().len(), 1);
    }
}
