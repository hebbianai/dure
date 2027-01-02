//! One pass reads the Hmux Hosts of this backend's native terminal Agents.
//!
//! A native terminal Agent's state lives only in its Host. Every 15 s, with
//! mutation authority, the pass lists the Agents, checks their exact Hosts in
//! bounded batches and hands each reading to the readers that asked for that
//! Agent. Account recovery is one reader; child-result delivery is another,
//! for the terminal children it keeps an inspection of. The pass lists
//! recovery's candidates unless a reader widens it to every open native
//! terminal Agent; a reader still sees only the Agents it asks for.
//!
//! A probe that shows an Agent's exact Host generation gone for good (no Host
//! record for its session, or that generation exited) archives the Agent
//! ([`HostAbsences`]): the next passes do not probe it until a day has gone
//! by or a new generation replaces it, and its readers see it as a Host that
//! did not answer, as they did. A healthy reading drops an archive.
//!
//! Between two passes the same loop reads a few Agents again, for the readers
//! that read between passes (the phone hub's watch, child-result delivery):
//! every 5 s, the working Agents without a healthy subscription, and at once,
//! the Agents someone nudged it to read ([`Nudges`]). Such a read lists
//! nothing and completes no pass. Runtime-only subscriptions nudge this same
//! loop. When both runtime and conversation changes are covered, a quiet
//! Host's last probe can serve the listed passes for up to five minutes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, DomainStore};
use dure_app_sqlite::NativeTerminalAgentV1;
use serde::Deserialize;
use tokio::sync::{Notify, watch};
use tokio::time::{Duration, Instant, MissedTickBehavior};

use crate::agent_runtime_projection::{self, AgentRuntimeObservedV1};
use crate::agent_runtime_session_lookup::session_owners;
use crate::agent_runtime_transition_apply::record_native_provider_conversation_id;
use crate::hmux_session_inspection::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeState,
    ProviderConversationIdentity,
};
use crate::{ServiceState, query_hmux_sessions};

mod absences;
mod subscriptions;
pub(crate) use absences::HostAbsences;
mod kept;
#[cfg(test)]
pub(crate) use kept::VOUCHES_FOR;
pub(crate) use kept::{Due, KeptInspections};

pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(15);
/// The quick pace, between two passes, of the Agents last read working.
const QUICK_INTERVAL: Duration = Duration::from_secs(5);
/// Bound change-driven batches while keeping the first change immediate.
const CHANGE_GAP: Duration = Duration::from_millis(150);
/// One probe batch, the most targets `hmux session probe-batch` takes.
const BATCH: u32 = hmux_client::MAX_EXACT_SESSION_PROBE_TARGETS as u32;
/// Shared by discovery and the batch's probes, inside the query timeout.
pub(crate) const PROBE_BUDGET: Duration = Duration::from_secs(2);
/// How many Agents a nudged session is read for: one per exact generation,
/// and a few legacy duplicates.
const SESSION_OWNERS: u32 = 4;
/// How many sessions a read may wait for, and are remembered as not here.
const MAX_NUDGED: usize = BATCH as usize;
/// How long a session no Host answered for is answered so without a read.
const NOT_HERE_FOR: Duration = Duration::from_secs(30);

/// What one Agent's exact Host shows in one pass.
pub(crate) struct HostReading {
    pub(crate) agent_id: AgentIdV1,
    /// The checkpoint's Host generation the probe observed.
    pub(crate) authority: AgentCheckpointBindingAuthorityV1,
    pub(crate) runtime: AgentRuntimeState,
    /// The same state as the Host reported it, for a reader that reads more
    /// of it than [`AgentRuntimeState`] keeps.
    pub(crate) reported: serde_json::Value,
}

impl HostReading {
    pub(crate) fn terminal_epoch(&self) -> &str {
        &self.authority.terminal_epoch
    }

    /// Whether the Host reported the agent at work: neither waiting on a
    /// person, nor idle, nor exited.
    pub(crate) fn working(&self) -> bool {
        self.runtime.lifecycle != AgentRuntimeLifecycle::Exited
            && self.runtime.activity == AgentRuntimeActivity::Working
            && self.runtime.attention == AgentRuntimeAttention::None
    }

    /// Whether the Host reported an active foreground turn: neither waiting on a
    /// person, nor idle, nor exited, nor merely running background work beside
    /// a ready prompt.
    pub(crate) fn turn_running(&self) -> bool {
        self.working() && self.runtime.is_turn_running()
    }
}

/// A read between two passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Between {
    /// The quick pace: the Agents whose last reading showed them working.
    Quick,
    /// The Agents bound to the sessions someone nudged the pass to read.
    Nudged,
}

/// One user of the pass's readings.
pub(crate) trait HostReader: Send {
    /// Whether the pass lists every open native terminal Agent instead of
    /// only account recovery's candidates. Asked of every reader as each pass
    /// starts, so a reader settles there what it does in the pass.
    fn widens(&mut self, _state: &ServiceState) -> bool {
        false
    }

    /// Whether to read this listed Agent's Host in this pass. Asked once per
    /// Agent and pass, with its checkpoint authority when it has one; the
    /// Host of an Agent without one is never probed. An Agent only the
    /// widening lists is not offered while its authority cannot be read: it
    /// goes to [`HostReader::unread`] instead.
    fn wants(
        &mut self,
        state: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool;

    /// The pass skips this Agent, which only the widening lists, because its
    /// authority cannot be read: which session it is bound to is not known
    /// in this pass.
    fn unread(&mut self, _state: &ServiceState, _agent: &NativeTerminalAgentV1) {}

    /// What the Host of an Agent this reader wanted shows now. A Host that
    /// does not answer gives no reading.
    fn read(&mut self, state: &ServiceState, reading: &HostReading);

    /// The pass ended. It is `complete` when it read every listed Agent; a
    /// store or payload failure cuts it short.
    fn finish(&mut self, complete: bool);

    /// Whether this reader reads `between` two passes now. Asked as each
    /// such read starts. A reader that says yes is handed the read's readings
    /// of the Agents it wanted in the last pass, or was nudged to read, and
    /// then `finish(false)`: a read between passes never completes one.
    fn reads_between(&mut self, _state: &ServiceState, _between: Between) -> bool {
        false
    }

    /// Also take subscription changes, without taking ordinary phone nudges.
    fn reads_host_changes(&self) -> bool {
        false
    }

    /// A watch still raising alerts needs its nudge once it catches up.
    fn defers_nudges(&self) -> bool {
        false
    }

    /// Only the alert watch can answer a phone's request, including a
    /// negative answer when the Host could not be read.
    fn answers_here(&self) -> bool {
        false
    }

    /// Whether this reader acts on `reading` as it is handed it now. A
    /// nudged read answers that a session is here only with such a reading
    /// ([`Nudges::here`]).
    fn acts_on(&self, _reading: &HostReading) -> bool {
        false
    }

    /// Whether this reader may read again, between two passes, the Agents
    /// it read working. The pass keeps them for the quick pace only for
    /// such a reader, so with none it never wakes for one.
    fn reads_working(&self) -> bool {
        false
    }
}

/// Follows the provider conversation of every open native terminal Agent while
/// its exact Host generation runs (#2366). The pass itself records a changed
/// conversation from each healthy probe; this reader widens the pass so Agents
/// without recovery or a paired phone are probed too, and stays out of
/// quick-pace and nudged reads.
#[derive(Default)]
pub(crate) struct ProviderConversations;

impl HostReader for ProviderConversations {
    fn widens(&mut self, _: &ServiceState) -> bool {
        true
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && authority.is_some()
    }

    fn read(&mut self, state: &ServiceState, reading: &HostReading) {
        state.compactions.terminal(reading);
        state.agent_unfinished.observe_terminal(reading);
    }

    fn finish(&mut self, _: bool) {}
}

/// Asks the pass to read Agents between two passes, by the Hmux session
/// their current binding names. Clones share one queue, which holds at most
/// one read per session: the nudges that come while a probe runs become one
/// read after it, and no session is probed twice at once.
#[derive(Clone, Default)]
pub(crate) struct Nudges(Arc<NudgeQueue>);

#[derive(Default)]
struct NudgeQueue {
    waiting: Mutex<Waiting>,
    nudged: Notify,
    /// A whole pass is wanted now ([`Nudges::pass_now`]), and when it was
    /// last asked for.
    pass_wanted: Notify,
    pass_asked_at: Mutex<Option<Instant>>,
    #[cfg(test)]
    patient: std::sync::atomic::AtomicBool,
}

/// An answer to whoever waits for a session's read: whether a Host answered.
type Answer = watch::Sender<Option<bool>>;

#[derive(Default)]
struct Waiting {
    /// The sessions to read, with whoever waits for each one's answer.
    sessions: BTreeMap<String, Option<Answer>>,
    /// The sessions no Host answered for lately, and since when.
    not_here: HashMap<String, Instant>,
}

impl Waiting {
    /// The read of `session`, waiting already or now, unless the queue is full.
    fn admit(&mut self, session: &str) -> Option<&mut Option<Answer>> {
        if self.sessions.len() >= MAX_NUDGED && !self.sessions.contains_key(session) {
            return None;
        }
        Some(self.sessions.entry(session.to_owned()).or_default())
    }
}

impl Nudges {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0
            .waiting
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// How long an answer is waited for: [`PROBE_BUDGET`].
    pub(crate) fn budget(&self) -> Duration {
        #[cfg(test)]
        if self.0.patient.load(std::sync::atomic::Ordering::SeqCst) {
            return Duration::from_secs(60);
        }
        PROBE_BUDGET
    }

    /// Wait a minute for answers from now on. So a test can tell one that
    /// came from a wait that ran out, however slow its machine is.
    #[cfg(test)]
    pub(crate) fn wait_long(&self) {
        let patient = &self.0.patient;
        patient.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Read the Agent bound to `session` soon.
    pub(crate) fn nudge(&self, session: &str) {
        if self.waiting().admit(session).is_some() {
            self.0.nudged.notify_one();
        }
    }

    /// Read the Agent bound to `session` now, and say whether a Host of this
    /// computer answered for an Agent of this backend bound to it with a
    /// reading a reader acts on ([`HostReader::acts_on`]). A session with no
    /// such reading is answered so for [`NOT_HERE_FOR`] without a read.
    /// `None` when it was not read within [`Self::budget`], or could not be.
    pub(crate) async fn here(&self, session: &str) -> Option<bool> {
        let mut answer = {
            let mut waiting = self.waiting();
            if waiting
                .not_here
                .get(session)
                .is_some_and(|since| since.elapsed() < NOT_HERE_FOR)
            {
                return Some(false);
            }
            waiting
                .admit(session)?
                .get_or_insert_with(|| watch::channel(None).0)
                .subscribe()
        };
        self.0.nudged.notify_one();
        tokio::time::timeout(self.budget(), answer.wait_for(Option::is_some))
            .await
            .ok()?
            .ok()
            .and_then(|here| *here)
    }

    /// Once a read waits.
    pub(crate) async fn nudged(&self) {
        self.0.nudged.notified().await;
    }

    /// Asks for a whole pass now rather than at the next 15 s: a phone came
    /// to look while no reader read for it (`WatchedRows::wakes`). At most
    /// once a [`PASS_INTERVAL`], so a phone that keeps asking costs no more
    /// passes than the pace.
    pub(crate) fn pass_now(&self) {
        let mut asked = self
            .0
            .pass_asked_at
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if asked.is_some_and(|at| at.elapsed() < PASS_INTERVAL) {
            return;
        }
        *asked = Some(Instant::now());
        self.0.pass_wanted.notify_one();
    }

    /// Whether a whole pass was asked for ([`Self::pass_now`]).
    #[cfg(test)]
    pub(crate) fn pass_asked(&self) -> bool {
        self.0
            .pass_asked_at
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// Once a whole pass is wanted.
    async fn pass_wanted(&self) {
        self.0.pass_wanted.notified().await;
    }

    /// Wakes the pass if a read still waits: a reader that sat it out caught
    /// up.
    pub(crate) fn wake(&self) {
        if self.waits() {
            self.0.nudged.notify_one();
        }
    }

    fn waits(&self) -> bool {
        !self.waiting().sessions.is_empty()
    }

    // An ended session must not occupy a place forever while no reader
    // takes nudges. A live here() waiter still needs an explicit answer.
    // Only what waited before the pass listed its agents (`queued`) goes: a
    // nudge that came since may name a session the list is too old to have.
    fn retain_listed(&self, targets: &[Target], queued: &BTreeSet<String>) {
        if queued.is_empty() {
            return;
        }
        let listed = targets
            .iter()
            .map(|t| t.authority.binding.session_id.as_str())
            .collect::<BTreeSet<_>>();
        self.waiting().sessions.retain(|session, answer| {
            !queued.contains(session)
                || listed.contains(session.as_str())
                || answer.as_ref().is_some_and(|a| a.receiver_count() > 0)
        });
    }

    fn queued(&self) -> BTreeSet<String> {
        self.waiting().sessions.keys().cloned().collect()
    }

    fn take(&self) -> BTreeMap<String, Option<Answer>> {
        std::mem::take(&mut self.waiting().sessions)
    }

    /// A reader acted on a reading of `session` now, or none did.
    fn heard(&self, session: &str, here: bool) {
        let mut waiting = self.waiting();
        waiting
            .not_here
            .retain(|_, since| since.elapsed() < NOT_HERE_FOR);
        if here {
            waiting.not_here.remove(session);
        } else if waiting.not_here.len() < MAX_NUDGED {
            waiting.not_here.insert(session.to_owned(), Instant::now());
        }
    }
}

/// Reads the Hosts every 15 s while this backend has mutation authority,
/// and between two passes what [`HostPass::keep_reading`] reads, until the
/// task is aborted.
pub(crate) async fn run(
    state: Arc<ServiceState>,
    mut readers: Vec<Box<dyn HostReader>>,
    nudges: Nudges,
) {
    let mut readers = readers
        .iter_mut()
        .map(|reader| &mut **reader as &mut dyn HostReader)
        .collect::<Vec<_>>();
    HostPass::default()
        .keep_reading(&state, &mut readers, &nudges)
        .await;
}

/// The passes of one reading loop.
#[derive(Default)]
pub(crate) struct HostPass {
    subscriptions: subscriptions::Subscriptions,
    /// The Agent the last pass began with.
    began_with: Option<AgentIdV1>,
    next_change: Option<Instant>,
    /// Agents last read working, plus subscribed Agents whose change
    /// could not be read yet (even if last read resting).
    working: Vec<Target>,
}

/// A Host to probe, and the readers that asked for it.
#[derive(Clone)]
struct Target {
    agent_id: AgentIdV1,
    authority: AgentCheckpointBindingAuthorityV1,
    readers: Vec<usize>,
}

impl HostPass {
    /// A pass every 15 s, and one at once when it is asked for
    /// ([`Nudges::pass_now`]). Between two passes, for the readers that read
    /// between: a quick read of the working Agents 5 s after the last pass
    /// or quick read, which a nudge does not put off, and each nudge's read
    /// once the pass is free.
    pub(crate) async fn keep_reading(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
        nudges: &Nudges,
    ) {
        self.subscriptions.nudges = Some(nudges.clone());
        let mut timer = tokio::time::interval(PASS_INTERVAL);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // When the working Agents are read next, while some work.
        let mut quick: Option<Instant> = None;
        loop {
            let between = tokio::select! {
                biased;
                _ = timer.tick() => None,
                // The next pass comes a whole interval after this one.
                () = nudges.pass_wanted() => {
                    timer.reset();
                    None
                }
                () = tokio::time::sleep_until(quick.unwrap_or_else(Instant::now)),
                    if quick.is_some() => Some(Between::Quick),
                () = nudges.nudged() => Some(Between::Nudged),
            };
            if !state.is_mutation_authority() {
                self.subscriptions.clear();
                self.working.clear();
                quick = None;
                continue;
            }
            let outcome = match between {
                None => self.read(state, readers).await,
                Some(Between::Quick) => self.read_working(state, readers).await,
                Some(Between::Nudged) => self.read_nudged(state, readers, nudges).await,
            };
            if let Err(code) = outcome {
                crate::backend_log::record(crate::backend_log::event::host_round_failed(
                    crate::backend_log::event::Reason::of(code),
                ));
            }
            if between != Some(Between::Nudged) || quick.is_none() {
                quick = self.needs_quick().then(|| Instant::now() + QUICK_INTERVAL);
            }
        }
    }

    /// Lists the Agents, probes the Hosts the readers want and hands each
    /// reader its readings, then ends the pass for every reader.
    pub(crate) async fn read(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
    ) -> Result<(), &'static str> {
        let outcome = self.read_hosts(state, readers).await;
        for reader in readers.iter_mut() {
            reader.finish(outcome.is_ok());
        }
        state.agent_unfinished.sweep_due_rests();
        outcome
    }

    async fn read_hosts(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
    ) -> Result<(), &'static str> {
        let mut every_agent = false;
        for reader in readers.iter_mut() {
            every_agent |= reader.widens(state);
        }
        self.working.clear();
        let queued = self.subscriptions.queued();
        let mut agents = list(state, every_agent).await?;
        self.rotate(&mut agents);
        let mut targets = Vec::new();
        for agent in &agents {
            let authority = match state
                .store
                .agent_checkpoint_binding_authority(&agent.agent_id)
                .await
            {
                Ok(authority) => authority,
                // An Agent only the widening, or its provider's quota groups,
                // lists costs only its own reading, so recovery's candidates
                // are read as without them.
                Err(_) if !agent.recovery_candidate => {
                    crate::backend_log::record(crate::backend_log::event::host_round_skipped(
                        crate::backend_log::event::AgentId::of(&agent.agent_id),
                    ));
                    for reader in readers.iter_mut() {
                        reader.unread(state, agent);
                    }
                    continue;
                }
                Err(_) => return Err("host_pass_store_failed"),
            };
            let wanted_by = readers
                .iter_mut()
                .enumerate()
                .filter_map(|(index, reader)| {
                    reader
                        .wants(state, agent, authority.as_ref())
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            // An archived Agent's Host is gone: its readers see a Host that
            // did not answer without a probe, unless recovery still owns an
            // attempt of it.
            let archived = !agent.unfinished_attempt
                && authority
                    .as_ref()
                    .is_some_and(|authority| state.host_absences.archives(authority));
            if let Some(authority) = authority
                && !wanted_by.is_empty()
                && !archived
            {
                targets.push(Target {
                    agent_id: agent.agent_id.clone(),
                    authority,
                    readers: wanted_by,
                });
            }
        }
        self.subscriptions.reconcile(state, &targets, &queued);
        self.read_targets(state, readers, &mut targets, None)
            .await?;
        Ok(())
    }

    fn needs_quick(&self) -> bool {
        self.working
            .iter()
            .any(|t| self.subscriptions.quick_read(t).is_some())
    }

    /// Retry the exact Host even if it was resting before the missed
    /// change. Keep any readers that sat this read out.
    fn retry(&mut self, target: &Target) {
        if let Some(working) = self
            .working
            .iter_mut()
            .find(|t| t.agent_id == target.agent_id)
        {
            working.authority = target.authority.clone();
            for &index in &target.readers {
                if !working.readers.contains(&index) {
                    working.readers.push(index);
                }
            }
        } else {
            self.working.push(target.clone());
        }
    }

    /// The quick pace reads working Agents without a healthy stream and
    /// retries missed changes. It lists nothing and completes no pass.
    pub(crate) async fn read_working(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
    ) -> Result<(), &'static str> {
        if !self.needs_quick() {
            return Ok(());
        }
        let quick = takers(state, readers, Between::Quick);
        let mut takers = quick.clone();
        let mut targets = self
            .working
            .iter()
            .filter_map(|target| {
                // A retry is still a change for its original readers.
                // In particular the watch takes nudges with a screen
                // attached, but skips unrelated working agents.
                let retry = self.subscriptions.quick_read(target)? == Between::Nudged;
                let mut receiving = Vec::new();
                for &index in &target.readers {
                    if retry && !takers[index] {
                        takers[index] = readers[index].reads_between(state, Between::Nudged);
                        if !takers[index]
                            && readers[index].defers_nudges()
                            && let Some(nudges) = &self.subscriptions.nudges
                        {
                            nudges.nudge(&target.authority.binding.session_id);
                        }
                    }
                    if quick[index] || (retry && takers[index]) {
                        receiving.push(index);
                    }
                }
                // Preparation adds change-only readers when it consumes
                // the flag, even if nobody takes ordinary quick reads.
                let change_only = retry
                    && target
                        .readers
                        .iter()
                        .any(|&index| readers[index].reads_host_changes());
                (change_only || !receiving.is_empty()).then(|| Target {
                    agent_id: target.agent_id.clone(),
                    authority: target.authority.clone(),
                    readers: receiving,
                })
            })
            .collect::<Vec<_>>();
        let outcome = self
            .read_targets(state, readers, &mut targets, Some(&mut takers))
            .await;
        end_between(readers, &takers);
        outcome.map(drop)
    }

    /// Reads the Agents bound to the sessions `nudges` names, for the readers
    /// that read between now, and tells whoever asked whether a Host
    /// answered. While no reader takes them, they wait. A session the store
    /// cannot look up gets no answer.
    pub(crate) async fn read_nudged(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
        nudges: &Nudges,
    ) -> Result<(), &'static str> {
        if !nudges.waits() {
            return Ok(());
        }
        // Wait before taking the queue. All changes during the gap,
        // including the last one, will share this read.
        if let Some(next) = self.next_change
            && next > Instant::now()
            && !self.subscriptions.changes().is_empty()
        {
            tokio::time::sleep_until(next).await;
        }
        let mut takers = takers(state, readers, Between::Nudged);
        let deferred = readers
            .iter()
            .zip(&takers)
            .any(|(reader, took)| !took && reader.defers_nudges());
        let taking = (0..takers.len())
            .filter(|&index| takers[index])
            .collect::<Vec<_>>();
        let answers_here = taking.iter().any(|&index| readers[index].answers_here());
        // Leave phone requests queued until their watch can take them.
        // The child and wake readers need not wait for a slow push service.
        let changes = self.subscriptions.changes();
        let waiting = if answers_here {
            nudges.take()
        } else {
            let mut waiting = BTreeMap::new();
            nudges.waiting().sessions.retain(|id, answer| {
                let keep = deferred || answer.is_some();
                if changes.contains(id) || (!keep && !taking.is_empty()) {
                    waiting.insert(id.clone(), None);
                    return keep;
                }
                true
            });
            waiting
        };
        // A change with no consumer still invalidates the next listed
        // pass. Do not prepare it or even look up its owners yet.
        if waiting.is_empty()
            || (taking.is_empty() && !readers.iter().any(|r| r.reads_host_changes()))
        {
            end_between(readers, &takers);
            return Ok(());
        }
        // Let tests deliver a frame after dequeue even when SQLite
        // completes the owner lookup on its first poll.
        #[cfg(test)]
        tokio::task::yield_now().await;
        let mut targets = Vec::new();
        let mut looked_up = BTreeSet::new();
        for session in waiting.keys() {
            let Some(owners) = session_owners(state, session, None, SESSION_OWNERS).await else {
                continue;
            };
            looked_up.insert(session.as_str());
            targets.extend(owners.into_iter().map(|authority| Target {
                agent_id: authority.binding.agent_id.clone(),
                authority,
                readers: taking.clone(),
            }));
        }
        let outcome = self
            .read_targets(state, readers, &mut targets, Some(&mut takers))
            .await;
        end_between(readers, &takers);
        let answered = outcome?;
        if !answers_here {
            return Ok(());
        }
        for (session, answer) in &waiting {
            if !looked_up.contains(session.as_str()) {
                continue;
            }
            let here = answered.contains(session);
            if here || answer.is_some() || !changes.contains(session) {
                nudges.heard(session, here);
            }
            if let Some(answer) = answer {
                let _ = answer.send(Some(here));
            }
        }
        Ok(())
    }

    /// Probes `targets` in batches and hands each reading to the readers that
    /// asked for its Agent. Keeps the Agents read working for the quick pace,
    /// for the readers that read them so; a reader that sat a read between
    /// passes out keeps the pace it had. Returns the sessions with a
    /// reading one of its readers acts on. Each batch's readers are asked
    /// that before they are handed any of its readings.
    async fn read_targets(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
        targets: &mut [Target],
        mut between: Option<&mut [bool]>,
    ) -> Result<BTreeSet<String>, &'static str> {
        let mut answered = BTreeSet::new();
        let mut changed_sessions = BTreeSet::new();
        for batch in targets.chunks_mut(BATCH as usize) {
            let mut cached = Vec::with_capacity(batch.len());
            for target in batch.iter_mut() {
                if target.readers.is_empty() && !readers.iter().any(|r| r.reads_host_changes()) {
                    cached.push(None);
                    continue;
                }
                let (receipt, changed) = self.subscriptions.prepare(target, between.is_none());
                cached.push(receipt);
                if changed && between.is_some() {
                    changed_sessions.insert(target.authority.binding.session_id.clone());
                }
            }
            // A change can race the owner lookup. Decide at preparation,
            // then include every binding of the session even if the first
            // binding consumed the flag. The probe still checks each fence.
            let mut consumed = false;
            if let Some(takers) = between.as_deref_mut() {
                for target in batch
                    .iter_mut()
                    .filter(|t| changed_sessions.contains(&t.authority.binding.session_id))
                {
                    consumed = true;
                    for (index, reader) in readers.iter().enumerate() {
                        if reader.reads_host_changes() && !target.readers.contains(&index) {
                            target.readers.push(index);
                            takers[index] = true;
                        }
                    }
                }
            }
            let result = probe(state, batch, &mut self.subscriptions, cached).await;
            if consumed {
                self.next_change = Some(Instant::now() + CHANGE_GAP);
            }
            for target in batch.iter() {
                if !target.readers.is_empty() && self.subscriptions.restore_missed(target) {
                    self.retry(target);
                }
            }
            let probed = result?;
            for gone in &probed.gone {
                self.working.retain(|t| t.authority != gone.authority);
            }
            settle_absences(state, &probed);
            let converged = settle_conversations(state, &probed.conversations).await;
            let readings = probed
                .readings
                .into_iter()
                .map(|(target, runtime, reported)| {
                    let authority = converged
                        .get(&target.agent_id)
                        .cloned()
                        .unwrap_or_else(|| target.authority.clone());
                    let reading = HostReading {
                        agent_id: target.agent_id.clone(),
                        authority,
                        runtime,
                        reported,
                    };
                    let acted_on = target
                        .readers
                        .iter()
                        .any(|&index| readers[index].acts_on(&reading));
                    (target, reading, acted_on)
                })
                .collect::<Vec<_>>();
            for (target, reading, acted_on) in readings {
                for &index in &target.readers {
                    readers[index].read(state, &reading);
                }
                // A reader that sat this read out was not shown it, so the
                // Agent's last reading it saw still keeps its pace.
                let mut pacing = self
                    .working
                    .iter()
                    .position(|working| working.agent_id == target.agent_id)
                    .map(|at| self.working.remove(at).readers)
                    .unwrap_or_default();
                pacing.retain(|index| !target.readers.contains(index));
                if reading.working() {
                    pacing.extend(
                        target
                            .readers
                            .iter()
                            .copied()
                            .filter(|&index| readers[index].reads_working()),
                    );
                }
                if !pacing.is_empty() {
                    self.working.push(Target {
                        agent_id: target.agent_id.clone(),
                        authority: reading.authority.clone(),
                        readers: pacing,
                    });
                }
                if acted_on {
                    answered.insert(target.authority.binding.session_id.clone());
                }
            }
        }
        Ok(answered)
    }

    /// Begins with the Agent after the one the last pass began with, and
    /// wraps around. Each Agent in turn leads the first batch, so a slow
    /// Host does not starve the same Agents of every pass.
    fn rotate(&mut self, agents: &mut [NativeTerminalAgentV1]) {
        let start = self.began_with.as_ref().map_or(0, |began_with| {
            agents.partition_point(|agent| agent.agent_id <= *began_with)
        });
        agents.rotate_left(if start == agents.len() { 0 } else { start });
        self.began_with = agents.first().map(|agent| agent.agent_id.clone());
    }
}

/// Which readers read `between` now, by their place.
fn takers(
    state: &ServiceState,
    readers: &mut [&mut dyn HostReader],
    between: Between,
) -> Vec<bool> {
    readers
        .iter_mut()
        .map(|reader| reader.reads_between(state, between))
        .collect()
}

/// Ends a read between two passes for the readers that took it.
fn end_between(readers: &mut [&mut dyn HostReader], takers: &[bool]) {
    for (reader, took) in readers.iter_mut().zip(takers) {
        if *took {
            reader.finish(false);
        }
    }
}

/// Every Agent of this pass in Agent order: recovery's candidates, or every
/// open native terminal Agent.
async fn list(
    state: &ServiceState,
    every_agent: bool,
) -> Result<Vec<NativeTerminalAgentV1>, &'static str> {
    let mut agents = Vec::<NativeTerminalAgentV1>::new();
    loop {
        let after = agents.last().map(|agent| agent.agent_id.clone());
        let page = if every_agent {
            state
                .store
                .agent_native_terminal_agents(after.as_ref(), BATCH)
                .await
        } else {
            state
                .store
                .agent_native_recovery_candidates(after.as_ref(), BATCH)
                .await
                .map(|page| page.into_iter().map(Into::into).collect())
        }
        .map_err(|_| "host_pass_store_failed")?;
        let complete = page.len() < BATCH as usize;
        agents.extend(page);
        if complete {
            return Ok(agents);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeBatchReceipt {
    results: Vec<ProbeReceipt>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeReceipt {
    session_id: String,
    workspace_id: String,
    status: String,
    runner_principal: Option<String>,
    runner_instance: Option<String>,
    channel_epoch: Option<String>,
    host_instance_id: Option<String>,
    terminal_epoch: Option<String>,
    /// Read on its own, so one Host's unreadable state hides only its own
    /// reading instead of the whole batch.
    agent_runtime_state: Option<serde_json::Value>,
    /// Read on its own, so one Host's unreadable conversation identity hides
    /// only its own conversation update instead of the whole batch.
    provider_conversation_identity: Option<serde_json::Value>,
}

impl ProbeReceipt {
    /// The healthy probe of exactly this checkpoint's Host generation.
    fn observes(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        self.status == "healthy" && self.is_generation(authority)
    }

    /// Whether this probe shows the checkpoint's Host generation gone for
    /// good: the session has no Host record at all, or its record is exactly
    /// this generation, exited. Every other answer may still change.
    fn gone(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        match self.status.as_str() {
            "not_found" => self.is_session(authority),
            "exited" => self.is_generation(authority),
            _ => false,
        }
    }

    fn is_session(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        self.session_id == authority.binding.session_id
            && self.workspace_id == authority.runtime_workspace_id
    }

    fn is_generation(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        self.is_session(authority)
            && self.runner_principal.as_deref() == Some(authority.runner_principal.as_str())
            && self.runner_instance.as_deref() == Some(authority.runner_instance.as_str())
            && self.channel_epoch.as_deref() == Some(authority.channel_epoch.as_str())
            && self.host_instance_id.as_deref() == Some(authority.host_instance_id.as_str())
            && self.terminal_epoch.as_deref() == Some(authority.terminal_epoch.as_str())
    }

    fn runtime(&self) -> Option<(AgentRuntimeState, serde_json::Value)> {
        let reported = self.agent_runtime_state.clone()?;
        Some((serde_json::from_value(reported.clone()).ok()?, reported))
    }

    fn conversation(
        &self,
        authority: &AgentCheckpointBindingAuthorityV1,
    ) -> Option<ProviderConversationIdentity> {
        let reported = self.provider_conversation_identity.clone()?;
        let identity: ProviderConversationIdentity = serde_json::from_value(reported).ok()?;
        identity.matches_authority(authority).then_some(identity)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversationAgent {
    agent_id: AgentIdV1,
    name: String,
}

impl ConversationAgent {
    pub(crate) async fn named(state: &ServiceState, agent_id: AgentIdV1) -> Option<Self> {
        let name = match crate::agent_name::called_now(&state.store, &agent_id)
            .await
            .ok()?
        {
            Some(name) => name,
            None => state.store.agent(&agent_id).await.ok()??.display_name,
        };
        let name = crate::account_usage::by_agent::agent_name(agent_id.as_str(), &name).to_owned();
        Some(Self { agent_id, name })
    }
}

/// A superseded run needs two positive observations: its exact Host is
/// gone and another Agent runs the same provider conversation now. Neither
/// a later binding nor an unreachable Host establishes either fact.
pub(crate) async fn superseded(
    state: &ServiceState,
    provider: &dure_app::ProviderIdV1,
    source: Option<&AgentCheckpointBindingAuthorityV1>,
) -> HashMap<String, ConversationAgent> {
    use crate::backend_log::event::RequestStep as Step;
    use crate::request_execution::during;
    use dure_app::AgentRuntimeBindingAuthorityV1;

    let probe = |targets| async move {
        during(Step::HmuxProbe, query_batch(state, targets))
            .await
            .unwrap_or_default()
    };
    let conversation = source.and_then(|a| a.binding.provider_conversation_id.as_deref());
    if source.is_some() && conversation.is_none() {
        return HashMap::new();
    }
    let candidates = state
        .store
        .shared_conversation_agents(provider, conversation)
        .await
        .unwrap_or_default();
    if candidates.is_empty() {
        return HashMap::new();
    }
    if let Some(old) = source {
        // Ask the inspected Agent's own Host first so a running Agent never
        // waits on unreachable Hosts from older records of its conversation.
        let Ok((
            AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            },
            false,
        )) = agent_runtime_projection::read_unwaited(state, &old.binding.agent_id).await
        else {
            return HashMap::new();
        };
        if &selection.provider_id != provider
            || !matches!(
                *authority,
                AgentRuntimeBindingAuthorityV1::NativeCli { authority } if &authority == old
            )
        {
            return HashMap::new();
        }
        let receipts = probe(selectors(std::iter::once(old))).await;
        if !receipts.iter().any(|p| p.gone(old)) {
            return HashMap::new();
        }
    }
    let mut live = HashMap::<String, Vec<ConversationAgent>>::new();
    let mut terminals = Vec::new();
    for (agent_id, name) in candidates {
        if source.is_some_and(|old| old.binding.agent_id == agent_id) {
            continue;
        }
        let Ok((
            AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            },
            false,
        )) = agent_runtime_projection::read_unwaited(state, &agent_id).await
        else {
            continue;
        };
        let Some(id) = authority.provider_conversation_ref().map(str::to_owned) else {
            continue;
        };
        if &selection.provider_id != provider || conversation.is_some_and(|wanted| wanted != id) {
            continue;
        }
        let name = crate::account_usage::by_agent::agent_name(agent_id.as_str(), &name).to_owned();
        let agent = ConversationAgent { agent_id, name };
        match *authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                terminals.push((authority, id, agent));
            }
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                if let Some(runtime) = state.structured_runtimes.resolve(provider)
                    && matches!(
                        during(Step::ChatSession, runtime.live_generation(&binding)).await,
                        Ok(Some(_))
                    )
                {
                    live.entry(id).or_default().push(agent);
                }
            }
        }
    }
    let mut gone = Vec::new();
    if let (Some(old), Some(id)) = (source, conversation) {
        gone.push((old.binding.agent_id.as_str(), id.to_owned()));
    }
    for batch in terminals.chunks(BATCH as usize) {
        let receipts = probe(selectors(batch.iter().map(|(authority, ..)| authority))).await;
        for (authority, id, agent) in batch {
            if let Some(probe) = receipts.iter().find(|p| p.observes(authority)) {
                if probe.conversation(authority).is_some_and(|c| {
                    c.provider_id() == provider.as_str() && c.conversation_id == *id
                }) {
                    live.entry(id.clone()).or_default().push(agent.clone());
                }
            } else if source.is_none() && receipts.iter().any(|p| p.gone(authority)) {
                gone.push((agent.agent_id.as_str(), id.clone()));
            }
        }
    }
    gone.into_iter()
        .filter_map(|(old, id)| {
            let [holder] = live.get(&id)?.as_slice() else {
                return None;
            };
            (holder.agent_id.as_str() != old).then(|| (old.to_owned(), holder.clone()))
        })
        .collect()
}

/// Hmux refuses a batch that names one session twice.
fn selectors<'a>(
    authorities: impl Iterator<Item = &'a AgentCheckpointBindingAuthorityV1>,
) -> Vec<serde_json::Value> {
    let mut named = BTreeSet::new();
    authorities.map(|authority| (
        authority.binding.session_id.as_str(),
        authority.runtime_workspace_id.as_str(),
    ))
    .filter(|session| named.insert(*session))
    .map(|(session_id, workspace_id)| {
        serde_json::json!({ "sessionId": session_id, "workspaceId": workspace_id })
    })
    .collect()
}

/// What one probe batch shows.
#[derive(Default)]
struct Probed<'a> {
    /// What each healthy exact Host shows of its agent.
    readings: Vec<(&'a Target, AgentRuntimeState, serde_json::Value)>,
    /// The targets whose exact Host answered healthy, read or not.
    healthy: Vec<&'a Target>,
    /// The targets whose exact Host generation is gone for good.
    gone: Vec<&'a Target>,
    /// The targets whose healthy exact Host reported a different valid
    /// conversation for the same generation than their binding records.
    conversations: Vec<(&'a Target, ProviderConversationIdentity)>,
}

/// Probes one batch of exact Hosts. A Host the batch cannot reach shows
/// nothing. Agents bound to one session, such as legacy duplicates, share one
/// target: Hmux refuses a batch that names a session twice.
async fn probe<'a>(
    state: &ServiceState,
    batch: &'a [Target],
    subscriptions: &mut subscriptions::Subscriptions,
    cached: Vec<Option<ProbeReceipt>>,
) -> Result<Probed<'a>, &'static str> {
    // In the batch's order, which the rotation sets.
    let selectors = selectors(batch.iter().zip(&cached).filter_map(|(target, saved)| {
        (saved.is_none() && !target.readers.is_empty()).then_some(&target.authority)
    }));
    let results = if selectors.is_empty() {
        Vec::new()
    } else {
        query_batch(state, selectors).await?
    };
    let mut probed = Probed::default();
    for (target, saved) in batch.iter().zip(cached) {
        let authority = &target.authority;
        if let Some(probe) = saved
            .as_ref()
            .or_else(|| results.iter().find(|probe| probe.observes(authority)))
        {
            probed.healthy.push(target);
            let conversation = probe.conversation(authority);
            let settled = probe.provider_conversation_identity.is_none()
                || conversation.as_ref().is_some_and(|identity| {
                    authority.binding.provider_conversation_id.as_deref()
                        == Some(identity.conversation_id.as_str())
                });
            if !settled && let Some(identity) = conversation {
                probed.conversations.push((target, identity));
            }
            if let Some((runtime, reported)) = probe.runtime() {
                if saved.is_none() {
                    // Never retry a conversation write from a cached observation.
                    let cacheable = settled && runtime.is_well_formed(&authority.terminal_epoch);
                    subscriptions.remember(target, probe, cacheable);
                }
                probed.readings.push((target, runtime, reported));
            }
        } else if results.iter().any(|probe| probe.gone(authority)) {
            subscriptions.gone(target);
            probed.gone.push(target);
        }
    }
    Ok(probed)
}

/// Read exact generations without running any pass readers or reconciling
/// the store. None means proven gone. A missing answer proves neither state.
pub(crate) async fn read_terminal_hosts(
    state: &ServiceState,
    authorities: &[&AgentCheckpointBindingAuthorityV1],
) -> HashMap<AgentIdV1, Option<HostReading>> {
    let mut readings = HashMap::new();
    for batch in authorities.chunks(BATCH as usize) {
        let Ok(results) = query_batch(state, selectors(batch.iter().copied())).await else {
            continue;
        };
        for &authority in batch {
            let agent_id = authority.binding.agent_id.clone();
            if let Some(receipt) = results.iter().find(|r| r.observes(authority)) {
                if let Some((runtime, reported)) = receipt.runtime()
                    && runtime.is_well_formed(&authority.terminal_epoch)
                {
                    readings.insert(
                        agent_id.clone(),
                        Some(HostReading {
                            agent_id,
                            authority: authority.clone(),
                            runtime,
                            reported,
                        }),
                    );
                }
            } else if results.iter().any(|r| r.gone(authority)) {
                readings.insert(agent_id, None);
            }
        }
    }
    readings
}

async fn query_batch(
    state: &ServiceState,
    selectors: Vec<serde_json::Value>,
) -> Result<Vec<ProbeReceipt>, &'static str> {
    let Ok(value) = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "session".into(),
            "probe-batch".into(),
            "--targets-json".into(),
            serde_json::Value::Array(selectors).to_string(),
            "--probe-budget-ms".into(),
            PROBE_BUDGET.as_millis().to_string(),
            "--include-runtime-state".into(),
            "--include-provider-conversation-identity".into(),
        ],
    )
    .await
    else {
        return Ok(Vec::new());
    };
    let receipt: ProbeBatchReceipt =
        serde_json::from_value(value).map_err(|_| "hmux_session_payload_invalid")?;
    Ok(receipt.results)
}

/// Keeps the archive true to what a batch showed: drops the archive a healthy
/// Host proves wrong, and archives each Agent whose exact Host generation is
/// gone. A managed rehost's source is archived too: the idle scan still
/// publishes its successor.
fn settle_absences(state: &ServiceState, probed: &Probed<'_>) {
    // The Work list says of a first message an archived Host held that
    // nobody knows more: open lists read again as the archive turns.
    let mut turns = false;
    for target in &probed.healthy {
        turns |= state.host_absences.archives(&target.authority);
        state.host_absences.clear(&target.authority);
    }
    for target in &probed.gone {
        let newly_gone = !state.host_absences.archives(&target.authority);
        turns |= newly_gone;
        state.host_absences.record(&target.authority);
        if newly_gone {
            state.agent_unfinished.runtime_changed(&target.agent_id);
        }
    }
    if turns {
        state.phone_hub.personal_progress.invalidate();
    }
}

/// Records each changed conversation a healthy exact Host reported on the
/// Agent's checkpoint binding, through the single conversation writer (#2366).
/// Never blocks the pass on another operation, and skips Agents whose runtime
/// is closed or transitioning so a frozen source authority stays untouched.
async fn settle_conversations(
    state: &ServiceState,
    conversations: &[(&Target, ProviderConversationIdentity)],
) -> HashMap<AgentIdV1, AgentCheckpointBindingAuthorityV1> {
    if conversations.is_empty() || !state.is_mutation_authority() {
        return HashMap::new();
    }
    let mut converged = HashMap::new();
    for (target, identity) in conversations {
        let Some(_guard) = state.agent_operations.try_acquire(&target.agent_id) else {
            continue;
        };
        // A close or a transition froze the source it read, conversation
        // included, and compares the binding with it later.
        let provider_matches =
            match agent_runtime_projection::read_locked(state, &target.agent_id).await {
                Ok(AgentRuntimeObservedV1::Stable { selection, .. }) => {
                    selection.provider_id.as_str() == identity.provider_id()
                }
                Ok(AgentRuntimeObservedV1::Unmanaged) => state
                    .store
                    .agent(&target.agent_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|agent| agent.provider_id.as_str() == identity.provider_id()),
                _ => false,
            };
        if !provider_matches {
            continue;
        }
        // The write compares with the authority read for this pass, so one
        // that moved before the lock was taken is refused there.
        if let Ok(authority) = record_native_provider_conversation_id(
            state,
            target.authority.clone(),
            &identity.conversation_id,
        )
        .await
        {
            converged.insert(target.agent_id.clone(), authority);
        }
    }
    converged
}

#[cfg(test)]
pub(crate) mod tests;
