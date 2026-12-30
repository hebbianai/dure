//! Says when to look at the change an Agent keeps for its rest (#3902).
//!
//! The change, its request and its try are
//! [`crate::agent_runtime_transition_apply`]'s. This reader of the shared
//! [`crate::host_pass`] watches the Agents that keep one: as soon as a Host
//! reading shows such an Agent at rest at a new revision, the loop tries its
//! change under the Agent's operation lock. A reading is only when to look:
//! the try reads the session itself and refuses one that is busy.
//!
//! No Host reading shows a Chat's rest. Its continuation step
//! ([`crate::agent_conversation::continuation`]) tries its change as its turn
//! ends, before the input that waited for that, and each tick here tries it
//! again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentRuntimeAtRestStore,
    WorkflowSessionGenerationV1,
};
use dure_app_sqlite::NativeTerminalAgentV1;
use tokio::sync::Notify;
use tokio::time::{Duration, MissedTickBehavior};

use crate::agent_runtime_transition_apply::{Look, Tried, try_at_rest_locked};
use crate::host_pass::{Between, HostReader, HostReading};
use crate::interaction_wake::SessionWatchKey;
use crate::{ServiceState, now_ms};

/// How often the loop reads which changes wait, settles what became of each
/// one's last try, and tries again the ones last read at rest.
const TICK: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Watched {
    /// The session the Agent ran in when the pass last listed it.
    session: Option<SessionWatchKey>,
    /// The Host revision the change was last tried at, so a Host that shows
    /// the same rest again is not tried at every reading.
    tried_revision: Option<String>,
    /// The last reading showed the Agent at rest. What still holds its
    /// change may be something the Host's revision does not count, such as
    /// unsent text, so each tick tries it again.
    rests: bool,
    /// A Chat, as its last look found it: the pass is not widened for it.
    chat: bool,
    /// When this Agent's waiting change expires, so the loop wakes then
    /// instead of waiting for the next 30-second tick.
    deadline_ms: Option<i64>,
}

#[derive(Default)]
struct WatchState {
    agents: BTreeMap<AgentIdV1, Watched>,
    due: BTreeSet<AgentIdV1>,
    /// Ended change IDs whose Agent inbox has been notified (or found gone),
    /// kept in memory to avoid repeating delivery on every tick while the
    /// ended row remains for display; pruned when the row goes.
    notified: BTreeSet<String>,
    /// What the last tick could not read, so each is said once.
    unread: Vec<String>,
}

/// The Agents that keep a change for their rest, shared by the loop and its
/// [`HostReader`].
#[derive(Default)]
pub(crate) struct AtRestWatch {
    state: Mutex<WatchState>,
    due: Notify,
    deadline_changed: Notify,
}

impl AtRestWatch {
    fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Watches `agent_id`, whose change waits: a Chat or not, as it was
    /// just found, and its deadline when known. No Host reading is kept of a
    /// Chat, also none from its time as a terminal Agent: a tick settles a
    /// Chat's change, where a reading at rest would have it tried anew each
    /// time.
    pub(crate) fn watch(&self, agent_id: &AgentIdV1, chat: bool, deadline_ms: Option<i64>) {
        let notify_deadline = {
            let mut state = self.lock();
            let state = &mut *state;
            let watched = state.agents.entry(agent_id.clone()).or_default();
            let previous_deadline = watched.deadline_ms;
            if chat {
                *watched = Watched {
                    chat,
                    deadline_ms: deadline_ms.or(previous_deadline),
                    ..Watched::default()
                };
                state.due.remove(agent_id);
            } else {
                watched.chat = false;
                if deadline_ms.is_some() {
                    watched.deadline_ms = deadline_ms;
                }
            }
            watched.deadline_ms != previous_deadline
        };
        if notify_deadline {
            self.deadline_changed.notify_one();
        }
    }

    /// Whether the ended change `change_id` has already been reported to its
    /// Agent's inbox in this backend process.
    pub(crate) fn was_notified(&self, change_id: &str) -> bool {
        self.lock().notified.contains(change_id)
    }

    /// Records that the ended change `change_id` was reported to its Agent's
    /// inbox (or that the Agent is gone for good).
    pub(crate) fn mark_notified(&self, change_id: &str) {
        self.lock().notified.insert(change_id.to_owned());
    }

    /// How long until the earliest watched waiting change expires, plus a
    /// small margin so the clock is past the deadline when the loop wakes.
    fn next_deadline_delay(&self, now_ms: i64) -> Option<Duration> {
        let earliest = self
            .lock()
            .agents
            .values()
            .filter_map(|watched| watched.deadline_ms)
            .min()?;
        let wait_ms = u64::try_from(earliest.saturating_sub(now_ms).max(0))
            .unwrap_or(u64::MAX)
            .saturating_add(50);
        Some(Duration::from_millis(wait_ms))
    }

    /// A look found that `agent_id`'s change no longer waits. Returns
    /// whether it was watched until now.
    pub(crate) fn forget(&self, agent_id: &AgentIdV1) -> bool {
        let mut state = self.lock();
        state.due.remove(agent_id);
        state.agents.remove(agent_id).is_some()
    }

    /// Sets the watch to the Agents whose change still waits (with their
    /// deadlines), prunes notified change IDs whose rows are gone, and marks
    /// due the ones last read at rest. Returns the Agents no longer watched.
    fn sync(
        &self,
        waiting: &BTreeMap<AgentIdV1, i64>,
        active_change_ids: &BTreeSet<String>,
    ) -> Vec<AgentIdV1> {
        let mut state = self.lock();
        state
            .notified
            .retain(|change_id| active_change_ids.contains(change_id));
        let dropped: Vec<AgentIdV1> = state
            .agents
            .keys()
            .filter(|agent_id| !waiting.contains_key(*agent_id))
            .cloned()
            .collect();
        state
            .agents
            .retain(|agent_id, _| waiting.contains_key(agent_id));
        state.due.retain(|agent_id| waiting.contains_key(agent_id));
        for (agent_id, deadline_ms) in waiting {
            state
                .agents
                .entry(agent_id.clone())
                .or_default()
                .deadline_ms = Some(*deadline_ms);
        }
        let resting: Vec<AgentIdV1> = state
            .agents
            .iter()
            .filter(|(_, watched)| watched.rests)
            .map(|(agent_id, _)| agent_id.clone())
            .collect();
        state.due.extend(resting);
        dropped
    }

    /// Says what a tick could not read, each once: a row that stays
    /// unreadable is one log line, not one at every tick.
    fn says_unread(&self, unread: Vec<String>) {
        let mut state = self.lock();
        for error in &unread {
            if !state.unread.contains(error) {
                warn_unread(error);
            }
        }
        state.unread = unread;
    }

    /// Says one row, or one Agent's change, that could not be read, unless
    /// a tick or an earlier read of it said so already.
    pub(crate) fn says_unread_row(&self, error: String) {
        let mut state = self.lock();
        if !state.unread.contains(&error) {
            warn_unread(&error);
            state.unread.push(error);
        }
    }

    fn take_due(&self) -> BTreeSet<AgentIdV1> {
        std::mem::take(&mut self.lock().due)
    }

    /// Whether a terminal Agent keeps a change: only its rest is read from
    /// a Host.
    fn watches_a_terminal(&self) -> bool {
        self.lock().agents.values().any(|watched| !watched.chat)
    }

    fn lists(
        &self,
        agent_id: &AgentIdV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        let mut state = self.lock();
        let Some(watched) = state.agents.get_mut(agent_id) else {
            return false;
        };
        watched.session = authority.map(SessionWatchKey::of_authority);
        authority.is_some()
    }

    fn agent_in(&self, session: &SessionWatchKey) -> Option<AgentIdV1> {
        self.lock()
            .agents
            .iter()
            .find(|(_, watched)| watched.session.as_ref() == Some(session))
            .map(|(agent_id, _)| agent_id.clone())
    }

    fn observe(&self, reading: &HostReading) {
        let mut state = self.lock();
        let Some(watched) = state.agents.get_mut(&reading.agent_id) else {
            return;
        };
        watched.rests = reading.runtime.may_be_at_rest(reading.terminal_epoch());
        if !watched.rests {
            return;
        }
        let revision = reading.runtime.revision();
        if watched.tried_revision.as_deref() == Some(revision) {
            return;
        }
        watched.tried_revision = Some(revision.to_owned());
        state.due.insert(reading.agent_id.clone());
        self.due.notify_one();
    }

    pub(crate) fn reader(self: &Arc<Self>) -> AtRestHostReader {
        AtRestHostReader {
            watch: Arc::clone(self),
        }
    }
}

/// Host pass reader for [`AtRestWatch`]. While a change waits, the pass
/// lists every open terminal Agent, and reads the working ones at its quick
/// pace, so the change applies as its Agent's turn ends.
pub(crate) struct AtRestHostReader {
    watch: Arc<AtRestWatch>,
}

impl HostReader for AtRestHostReader {
    fn widens(&mut self, _: &ServiceState) -> bool {
        self.watch.watches_a_terminal()
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        self.watch.lists(&agent.agent_id, authority)
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        self.watch.observe(reading);
    }

    fn finish(&mut self, _: bool) {}

    fn reads_between(&mut self, _: &ServiceState, between: Between) -> bool {
        matches!(between, Between::Quick | Between::Nudged) && self.watch.watches_a_terminal()
    }

    fn reads_working(&self) -> bool {
        self.watch.watches_a_terminal()
    }
}

fn warn_unread(error: &str) {
    tracing::warn!(error = %error, "a change kept for an Agent's rest was not read and is passed over");
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        let next_deadline = state
            .is_mutation_authority()
            .then(|| now_ms().ok())
            .flatten()
            .and_then(|now| state.at_rest.next_deadline_delay(now));
        let tick = tokio::select! {
            _ = interval.tick() => true,
            () = state.at_rest.due.notified() => false,
            () = state.at_rest.deadline_changed.notified() => continue,
            _ = async {
                match next_deadline {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            } => true,
        };
        if state.is_mutation_authority() {
            round(&state, tick).await;
        }
    }
}

/// One round of the loop. At a tick the watch is set to the changes that
/// still wait, and every change's last try is settled, which is also how a
/// backend that restarted finds them. An ended change is settled too: its
/// try may have stopped its Agent, which then goes back to what it ran on.
/// Every round tries the changes whose Agent a reading showed at rest, and
/// a tick tries a Chat's, which no reading shows.
pub(crate) async fn round(state: &ServiceState, tick: bool) {
    let mut settle = BTreeSet::new();
    if tick {
        Box::pin(crate::agent_runtime_transition_apply::settle_restarts(
            state,
        ))
        .await;
        state.compactions.restore_actions(state).await;
        state.compactions.retry_actions();
        let rows = match state.store.agent_runtime_at_rest_changes().await {
            Ok(rows) => rows,
            Err(error) => {
                state.at_rest.says_unread(vec![error.to_string()]);
                return;
            }
        };
        let Ok(now) = now_ms() else {
            return;
        };
        // Each row is read by itself. One that can't be read is said once
        // and passed over: the other Agents' changes go on.
        let mut held = Vec::with_capacity(rows.len());
        let mut unread = Vec::new();
        for row in rows {
            match row {
                Ok(change) => held.push(change),
                Err(error) => unread.push(error.to_string()),
            }
        }
        state.at_rest.says_unread(unread);
        let waiting: BTreeMap<AgentIdV1, i64> = held
            .iter()
            .filter(|change| change.waits_at(now))
            .map(|change| (change.agent_id.clone(), change.deadline_ms))
            .collect();
        let active_change_ids: BTreeSet<String> =
            held.iter().map(|change| change.change_id.clone()).collect();
        // A change whose deadline passed ends with nothing written, so its
        // clients are told here to read it again.
        for agent_id in state.at_rest.sync(&waiting, &active_change_ids) {
            crate::agent_runtime_changes::announce(state, &agent_id).await;
        }
        settle = held.into_iter().map(|change| change.agent_id).collect();
    }
    let due = state.at_rest.take_due();
    for agent_id in settle.difference(&due) {
        look(state, agent_id, Look::Settle).await;
    }
    for agent_id in &due {
        look(state, agent_id, Look::AtRest).await;
    }
}

/// Looks at one Agent's change, unless someone is changing the Agent just
/// now: the next tick looks again.
async fn look(state: &ServiceState, agent_id: &AgentIdV1, look: Look) -> Option<Tried> {
    let _agent_guard = state.agent_operations.try_acquire(agent_id)?;
    Some(try_at_rest_locked(state, agent_id, look).await)
}

/// A prompt held for `session` is about to be delivered. A change its Agent
/// keeps for its rest goes first, and the prompt follows the Agent to the
/// session the change starts. Returns whether the prompt may be delivered to
/// `session` now.
pub(crate) async fn before_prompt(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> bool {
    let Some(agent_id) = state
        .at_rest
        .agent_in(&SessionWatchKey::of_session(session))
    else {
        return true;
    };
    !look(state, &agent_id, Look::AtRest)
        .await
        .is_none_or(Tried::restarted)
}
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::host_pass::HostPass;
    use crate::host_pass::tests::{FakeHosts, OTHER};

    /// What the Host of `name` shows at `revision`: at rest, but for `shown`.
    fn state(name: &str, revision: u32, shown: Value) -> Value {
        let mut state = json!({
            "terminal_epoch": format!("{name}-terminal"),
            "revision": revision.to_string(),
            "observed_through_output_seq": "9",
            "turn_completed_count": "1",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "background_work": false,
        });
        for (field, value) in shown.as_object().unwrap() {
            state[field] = value.clone();
        }
        state
    }

    async fn read(hosts: &FakeHosts, pass: &mut HostPass, reader: &mut AtRestHostReader) {
        pass.read(&hosts.state, &mut [reader as &mut dyn HostReader])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_pass_is_widened_for_a_terminal_agents_change_only() {
        let hosts = FakeHosts::new().await;
        let watch = Arc::new(AtRestWatch::default());
        let mut reader = watch.reader();
        // No Host reading shows a Chat's rest.
        watch.watch(&AgentIdV1::new("chat-1").unwrap(), true, None);
        assert!(!reader.widens(&hosts.state) && !reader.reads_working());
        watch.watch(&AgentIdV1::new("terminal-1").unwrap(), false, None);
        assert!(reader.widens(&hosts.state) && reader.reads_working());
    }

    #[tokio::test]
    async fn a_chat_keeps_no_reading_from_its_time_as_a_terminal_agent() {
        let mut hosts = FakeHosts::new().await;
        let agent = hosts.add("a", OTHER).await;
        hosts.show("a", state("a", 1, json!({})));
        let watch = Arc::new(AtRestWatch::default());
        let mut reader = watch.reader();
        let mut pass = HostPass::default();
        watch.watch(&agent, false, Some(10_000));
        read(&hosts, &mut pass, &mut reader).await;
        let waiting = BTreeMap::from([(agent.clone(), 10_000)]);
        assert_eq!(watch.take_due(), BTreeSet::from([agent.clone()]));
        assert!(watch.sync(&waiting, &BTreeSet::new()).is_empty());

        // It became a Chat and keeps a change again: a tick settles it, and
        // the old reading does not have it tried anew instead.
        watch.watch(&agent, true, Some(10_000));
        assert!(watch.sync(&waiting, &BTreeSet::new()).is_empty());
        assert!(watch.take_due().is_empty());
    }

    #[tokio::test]
    async fn a_watched_agent_is_due_when_its_host_shows_it_at_rest() {
        let mut hosts = FakeHosts::new().await;
        let agent = hosts.add("a", OTHER).await;
        hosts.add("b", OTHER).await;
        hosts.show("a", state("a", 1, json!({"activity": "working"})));
        hosts.show("b", state("b", 1, json!({})));
        let watch = Arc::new(AtRestWatch::default());
        let mut reader = watch.reader();
        // Nothing waits: the pass is not widened for this reader.
        assert!(!reader.widens(&hosts.state));
        watch.watch(&agent, false, Some(20_000));
        assert!(reader.widens(&hosts.state) && reader.reads_working());
        let mut pass = HostPass::default();

        // Its turn runs, and the Agent at rest keeps no change.
        read(&hosts, &mut pass, &mut reader).await;
        assert!(watch.take_due().is_empty());

        // The turn ends between two passes: the quick read sees it.
        hosts.show("a", state("a", 2, json!({})));
        pass.read_working(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert_eq!(watch.take_due(), BTreeSet::from([agent.clone()]));
        // The same rest is not tried at every reading,
        read(&hosts, &mut pass, &mut reader).await;
        assert!(watch.take_due().is_empty());
        // but each tick tries it again while the change waits.
        let waiting = BTreeMap::from([(agent.clone(), 20_000)]);
        assert!(watch.sync(&waiting, &BTreeSet::new()).is_empty());
        assert_eq!(watch.take_due(), BTreeSet::from([agent.clone()]));
        // The Agent's session is the one a held prompt is asked about.
        let session = watch.lock().agents[&agent].session.clone().unwrap();
        assert_eq!(watch.agent_in(&session), Some(agent.clone()));

        // A question on screen is not rest, at any tick.
        hosts.show(
            "a",
            state(
                "a",
                3,
                json!({"attention": "input_required", "attention_id": "question-1"}),
            ),
        );
        read(&hosts, &mut pass, &mut reader).await;
        assert!(watch.sync(&waiting, &BTreeSet::new()).is_empty());
        assert!(watch.take_due().is_empty());

        // The change is gone: the watch says who to tell, and lets go.
        assert_eq!(watch.sync(&BTreeMap::new(), &BTreeSet::new()), vec![agent]);
        assert!(!reader.widens(&hosts.state));
    }

    #[test]
    fn rest_is_an_ended_turn_that_left_nothing_running_and_asks_nothing() {
        let rests = |shown: Value| {
            let state: crate::hmux_session_inspection::AgentRuntimeState =
                serde_json::from_value(state("a", 1, shown)).unwrap();
            state.may_be_at_rest("a-terminal")
        };
        assert!(rests(json!({})));
        // A turn that ended on an error rests too.
        assert!(rests(
            json!({"attention": "error", "attention_id": "error-1"})
        ));
        // Prompts scheduled for later hold nothing.
        assert!(rests(
            json!({"background_work": true, "scheduled_only": true})
        ));
        // At its account's limit, whatever the turn left running: a change
        // to another account goes over it.
        assert!(rests(
            json!({"attention": "error", "attention_id": "error-1",
            "turn_failure": "usage_limit", "background_work": true})
        ));

        assert!(!rests(json!({"activity": "working"})));
        assert!(!rests(json!({"background_work": true})));
        assert!(!rests(
            json!({"attention": "error", "attention_id": "error-1",
            "background_work": true})
        ));
        for asks in ["input_required", "approval_required"] {
            assert!(!rests(json!({"attention": asks, "attention_id": "ask-1"})));
        }
        assert!(!rests(json!({"lifecycle": "exited"})));
        assert!(!rests(json!({"lifecycle": "starting"})));
        // Another generation's state says nothing of this one.
        assert!(!rests(json!({"terminal_epoch": "other-terminal"})));
    }
}
