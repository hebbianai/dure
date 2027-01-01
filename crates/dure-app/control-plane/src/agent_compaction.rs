//! One follow per running Claude or Codex conversation. Coalesce file writes and
//! accepted inputs by agent, including conversations without an open view.
pub(crate) mod hand_off;
pub(crate) mod handover;
mod messages;
mod notice;
pub(crate) mod phone;
pub(crate) mod queue_wait;
mod worker;
use crate::{
    BackendDispatchError, ServiceState,
    agent_inbox::{Advice, AgentInbox, Hearing, InboxMessage, InboxMessageIds},
    agent_turn_model,
    child_result_delivery::ChildParent,
    now_ms,
};
use dure_app::AgentIdV1;
use dure_provider_profile::transcript::{
    compaction::{Reader, Reading, Stop, WINDOW, measure},
    follow::{self, FollowMessage, FollowPage, FollowSink, FollowedConversation},
    newest_conversation_file,
};
use notice::{agent_notice, notice_prefix};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use worker::bound;
pub(super) use worker::run_loop;

pub(super) const OPERATION: &str = "agent_runtime.load.v1";
const HISTORY: i64 = 26 * 3_600_000;
const MESSAGE_LIMIT: usize = 45;
const PAGE: &str = follow::COMPACTION_PAGE;
const COMMAND: &str = "/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";

struct TerminalRetry {
    agent: bool,
    after: i64,
}

/// A dismissal and one accepted notice belong to the episode, even across a
/// change in the leading rule. Only the accepted input survives a restart.
#[derive(Default)]
struct Episode {
    conversation: String,
    key: String,
    until: i64,
    started: i64,
    often: i64,
    messages: i64,
    long: i64,
    figure: i64,
    last_stop: Option<i64>,
    hidden: bool,
    settled: bool,
    attempts: u8,
    refused: Option<dure_app::AgentTurnIdV1>,
    retry: Option<TerminalRetry>,
    told_agent: bool,
}

/// The first crossing we can see on a cold read. This also keeps inbox
/// IDs stable when a later receipt or a seventh boundary arrived meanwhile.
/// At most six boundaries need testing: then frequency itself holds.
fn first_crossing(stops: &[Stop], arrivals: &[i64], now: i64) -> i64 {
    let mut first = arrivals.get(MESSAGE_LIMIT).copied().unwrap_or(now);
    let mut recent: Vec<_> = stops
        .iter()
        .copied()
        .filter(|s| s.end > now - WINDOW && s.end <= now)
        .collect();
    recent.sort_unstable_by_key(|s| s.end);
    for (i, stop) in recent.iter().take(6).enumerate() {
        if measure(&recent[..=i], stop.end, stop.end).until.is_some() {
            first = first.min(stop.end);
            break;
        }
    }
    first
}

impl Episode {
    fn record(&mut self, agent: bool, number: u8, outcome: Advice) {
        match outcome {
            Advice::Accepted => {
                self.settled = true;
                self.told_agent = agent;
            }
            Advice::Unknown => self.settled = true,
            Advice::Refused(turn) => {
                self.attempts = number;
                self.refused = Some(turn);
                self.settled = number >= 3;
            }
            Advice::Wait | Advice::WaitForChange | Advice::RetryTerminal => {}
        }
    }

    /// Replay the union of the rules' active intervals from the receipt.
    /// Three full hours below all three limits separate two episodes.
    fn restore(
        &mut self,
        prior: notice::Prior,
        reader: &Reader,
        arrivals: &[messages::Arrival],
        terminal: &[std::ops::Range<i64>],
        now: i64,
    ) {
        let mut intervals = Vec::new();
        // The Chat journal has no gap. The missing start of a truncated
        // transcript is bridged where a crossing depends on that transcript,
        // or where the agent was in a terminal during the gap, less than
        // three hours before.
        let mut add = |start: i64, end, transcript| {
            let continuous = reader.limited_since().is_some_and(|edge| {
                prior.at < edge
                    && start < edge + WINDOW
                    && (transcript
                        || terminal
                            .iter()
                            .any(|it| it.start < edge && it.end > prior.at.max(start - WINDOW)))
            });
            intervals.push((if continuous { prior.at } else { start }, end));
        };
        for group in arrivals.windows(MESSAGE_LIMIT + 1) {
            if group[MESSAGE_LIMIT].at < group[0].at + WINDOW {
                add(
                    group[MESSAGE_LIMIT].at,
                    group[0].at + WINDOW,
                    group.iter().any(|input| input.terminal),
                );
            }
        }
        let mut recent: Vec<_> = reader
            .stops
            .iter()
            .copied()
            .filter(|s| s.end <= now && s.end > prior.at - WINDOW)
            .collect();
        recent.sort_unstable_by_key(|s| s.end);
        for (i, stop) in recent.iter().enumerate() {
            // If an older stop contributes, frequency already lasts
            // through that contribution, until the sixth newest expires.
            if let Some(until) = measure(&recent[i.saturating_sub(5)..=i], stop.end, stop.end).until
            {
                add(stop.end, until, true);
            }
        }
        intervals.sort_unstable();
        let mut until = prior.at;
        for (start, end) in intervals {
            if start >= until + WINDOW {
                return;
            }
            until = until.max(end);
        }
        if now >= until + WINDOW {
            return;
        }
        self.until = until;
        self.started = prior.started;
        self.key = format!("{}:{}", self.conversation, self.started);
        if !prior.hand_off {
            self.record(prior.agent, prior.number, prior.outcome);
        }
    }

    #[cfg(test)]
    fn observe(&mut self, conversation: &str, stops: &[Stop], now: i64) {
        self.update(conversation, stops, &[], now);
    }

    /// Arrivals are chronological. Between completions counters only fall,
    /// so each rule has a precise expiry and needs no polling.
    fn update(&mut self, conversation: &str, stops: &[Stop], arrivals: &[i64], now: i64) {
        if self.conversation != conversation {
            *self = Self {
                conversation: conversation.into(),
                ..Self::default()
            };
        }
        let end = stops
            .iter()
            .map(|s| s.end)
            .filter(|e| *e <= now)
            .max()
            .unwrap_or_default();
        let reading = measure(stops, end, end);
        let often = reading.often_until.unwrap_or_default();
        let long = reading.long_until.unwrap_or_default();
        let messages = arrivals
            .iter()
            .rev()
            .nth(MESSAGE_LIMIT)
            .map_or(0, |at| at + WINDOW);
        let until = often.max(long).max(messages);
        let latest = end.max(arrivals.last().copied().unwrap_or_default());
        if until > now {
            if self.key.is_empty() || latest >= self.until + WINDOW {
                self.started = first_crossing(stops, arrivals, now);
                self.key = format!("{conversation}:{}", self.started);
                self.settled = false;
                self.attempts = 0;
                self.refused = None;
                self.retry = None;
                self.told_agent = false;
                self.hidden = false;
            }
            self.until = until;
        }
        self.often = often;
        self.messages = messages;
        self.long = long;
        // An input arriving later must not tick the displayed duration
        // down as earlier intervals leave the reader's time horizon.
        if self.last_stop != Some(end) {
            self.last_stop = Some(end);
            self.figure = reading.held_ms / 1000;
        }
    }

    fn rule(&self, now: i64) -> Option<&'static str> {
        if self.often > now {
            Some("often")
        } else if self.messages > now {
            Some("messages")
        } else if self.long > now {
            Some("long")
        } else {
            None
        }
    }
    fn to_agent(&self, now: i64) -> bool {
        self.rule(now) != Some("long")
    }

    // A terminal wait belongs to its recipient. For example, a sixth
    // compaction addresses the agent even if its manager is still resting.
    fn retry_after(&self, now: i64) -> Option<i64> {
        let retry = self.retry.as_ref()?;
        (retry.agent == self.to_agent(now)).then_some(retry.after)
    }

    fn line(&self, now: i64) -> Option<&'static str> {
        self.rule(now).filter(|_| !self.hidden)
    }
    fn hide(&mut self, key: &str) {
        if self.key == key {
            self.hidden = true;
        }
    }
    fn shows(&self, now: i64) -> bool {
        self.line(now).is_some()
    }
    fn needs_notice(&self, now: i64) -> bool {
        self.rule(now).is_some() && !self.settled
    }
}

#[derive(Clone, Copy, Ord, PartialOrd, PartialEq, Eq)]
enum Change {
    Append,
    Queue,
    Report,
    Retry,
    Bind,
    State,
    Ended,
}

struct Waiting {
    recipient: AgentIdV1,
    // A state change arrived too early. The next eligible Host pass
    // after this instant will release it without another change or timer.
    deferred: Option<i64>,
}

#[derive(Default)]
struct Pending {
    agents: Mutex<BTreeMap<AgentIdV1, Change>>,
    ready: Notify,
    // Both notices can be waiting for different recipients at once.
    load: Recipients,
    queue: Recipients,
}

#[derive(Default)]
struct Recipients {
    waiting: Mutex<BTreeMap<AgentIdV1, Waiting>>,
}

impl Pending {
    /// Recheck a waiting manager's subjects when the manager takes
    /// a new input. There is no queue entry to wake a resting recipient.
    fn changed(&self, id: &AgentIdV1) {
        self.mark(id, Change::State);
        self.retry(id, true);
        self.retry_queue(Some(id));
    }

    fn retry(&self, id: &AgentIdV1, changed: bool) {
        for (subject, target) in self
            .load
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter_mut()
        {
            if &target.recipient == id
                && (changed
                    || target
                        .deferred
                        .is_some_and(|at| now_ms().is_ok_and(|now| now >= at)))
            {
                target.deferred = None;
                self.mark(subject, Change::Retry);
            }
        }
    }

    fn mark(&self, id: &AgentIdV1, change: Change) {
        let mut agents = self.agents.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = agents.entry(id.clone()).or_insert(change);
        *entry = match (*entry, change) {
            (Change::Bind, Change::Retry) | (Change::Retry, Change::Bind) => Change::State,
            (Change::Queue, Change::Append) | (Change::Append, Change::Queue) => Change::Report,
            _ => change.max(*entry),
        };
        self.ready.notify_one();
    }
}

impl Recipients {
    fn wait_for(&self, id: &AgentIdV1, recipient: &AgentIdV1) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                id.clone(),
                Waiting {
                    recipient: recipient.clone(),
                    deferred: None,
                },
            );
    }

    fn forget(&self, id: &AgentIdV1) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }
}

struct Sink(AgentIdV1, Arc<Pending>);
impl FollowSink for Sink {
    fn deliver(&self, event: FollowMessage) -> bool {
        self.1.mark(
            &self.0,
            if event == FollowMessage::Ended {
                Change::Ended
            } else {
                Change::Append
            },
        );
        true
    }
}

#[derive(Default)]
struct Track {
    conversation: String,
    path: PathBuf,
    follow: Option<u64>,
    reader: Arc<Mutex<Reader>>,
    episode: Episode,
    day_start: Option<i64>,
    chat: Option<dure_app::AgentInteractionBindingV1>,
    history: messages::History,
    messages: messages::Messages,
    live: bool,
    recovered: bool,
}
impl Drop for Track {
    fn drop(&mut self) {
        self.unfollow();
    }
}
impl Track {
    fn unfollow(&mut self) {
        if let Some(id) = self.follow.take() {
            follow::unfollow(PAGE, id);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct TerminalState {
    generation: String,
    conversation: Option<String>,
    ready: bool,
    idle: bool,
    turns: String,
}

#[derive(Default)]
pub(super) struct Compactions {
    presses: phone::Presses,
    /// Shared by starting an action and writing a phone's message, and by
    /// nothing slower: other operations hold an agent for minutes. Taken after
    /// the agent's own lock, never before it.
    starts: crate::agent_operation_lock::AgentOperationLocks,
    restored: tokio::sync::OnceCell<()>,
    actions: Mutex<std::collections::BTreeSet<AgentIdV1>>,
    writes: Mutex<BTreeMap<AgentIdV1, String>>,
    terminals: Mutex<BTreeMap<AgentIdV1, TerminalState>>,
    tracks: Mutex<BTreeMap<AgentIdV1, Arc<AsyncMutex<Track>>>>,
    pending: Arc<Pending>,
    queue_deadlines: Mutex<BTreeMap<AgentIdV1, i64>>,
    settled_queues: Mutex<BTreeMap<AgentIdV1, queue_wait::Pile>>,
}

impl Compactions {
    fn watch_action(&self, id: &AgentIdV1, active: bool) {
        let mut ids = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
        if active {
            ids.insert(id.clone());
            self.pending.changed(id);
        } else {
            ids.remove(id);
            self.writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(id);
        }
    }
    #[cfg(test)]
    pub(crate) fn watches_for_test(&self, id: &AgentIdV1) -> bool {
        self.actions.lock().unwrap().contains(id)
    }

    pub(crate) fn check_action(&self, id: &AgentIdV1) {
        if self
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(id)
        {
            self.pending.mark(id, Change::Retry)
        }
    }
    pub(crate) async fn restore_actions(&self, state: &ServiceState) {
        let _ = self
            .restored
            .get_or_try_init(|| async {
                for id in state.store.context_actions().await? {
                    self.watch_action(&id, true);
                }
                Ok::<_, dure_app::DomainStoreErrorV1>(())
            })
            .await;
    }

    pub(crate) fn retry_actions(&self) {
        self.pending.retry_queue(None);
        for id in self
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            self.pending.mark(id, Change::Retry)
        }
    }

    /// Reuse the provider conversation pass. Revisions and output
    /// sequence numbers alone never retry a terminal delivery.
    pub(super) fn terminal(&self, reading: &crate::host_pass::HostReading) {
        let id = &reading.agent_id;
        let current = TerminalState {
            generation: reading.terminal_epoch().into(),
            conversation: reading.authority.binding.provider_conversation_id.clone(),
            ready: crate::agent_inbox::accepts_advice(&reading.runtime),
            idle: reading.runtime.ready_for_wake(reading.terminal_epoch()),
            turns: reading.reported["turn_completed_count"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        let previous = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), current.clone());
        let changed = previous.as_ref() != Some(&current);
        if current.ready {
            self.pending.retry(id, changed);
        }
        if !changed {
            return;
        }
        if current.ready || current.idle {
            self.pending.retry_queue(Some(id));
        }
        if !current.ready {
            self.writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(id);
        }
        self.check_action(id);
        if previous.is_none_or(|p| {
            p.generation != current.generation || p.conversation != current.conversation
        }) || self.existing(id).is_some_and(|slot| {
            slot.try_lock()
                .is_ok_and(|t| t.follow.is_none() && t.chat.is_none())
        }) {
            self.pending.mark(id, Change::Bind);
        }
    }

    fn existing(&self, id: &AgentIdV1) -> Option<Arc<AsyncMutex<Track>>> {
        self.tracks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// A fresh observation from child delivery. Repeated observations of
    /// the same live conversation do not touch the Host or the transcript.
    pub(super) fn observed(&self, id: &AgentIdV1, conversation: Option<&str>) {
        let Some(conversation) = conversation else {
            return;
        };
        if let Some(slot) = self.existing(id)
            && let Ok(track) = slot.try_lock()
            && track.conversation == conversation
            && track.follow.is_some()
        {
            return;
        }
        self.pending.mark(id, Change::Bind);
    }

    pub(super) fn runtime_changed(&self, id: &AgentIdV1) {
        self.pending.changed(id);
    }

    fn track(&self, id: &AgentIdV1) -> Arc<AsyncMutex<Track>> {
        self.tracks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.clone())
            .or_default()
            .clone()
    }
}

impl Track {
    async fn bind(
        &mut self,
        state: &ServiceState,
        id: &AgentIdV1,
        current: agent_turn_model::CurrentConversation,
        live_only: bool,
    ) -> bool {
        let agent_turn_model::CurrentConversation {
            selection,
            id: conversation,
            runs: live,
            chat,
        } = current;
        let provider = selection.provider_id.as_str();
        if !live {
            self.live = false;
            self.unfollow();
            if live_only {
                return false;
            }
        }
        if self.conversation != conversation
            || self
                .chat
                .as_ref()
                .zip(chat.as_ref())
                .is_some_and(|(a, b)| a.timeline_epoch != b.timeline_epoch)
        {
            *self = Self::default();
            self.conversation = conversation.clone();
            self.reader = Arc::new(Mutex::new(Reader::with_sender(messages::terminal_sender)));
        }
        if matches!(provider, "claude" | "codex") && self.history.revision != selection.revision {
            let Some(history) = messages::History::read(state, &selection, &conversation).await
            else {
                return false;
            };
            if history.former_chat != self.history.former_chat {
                self.messages = messages::Messages::default();
            }
            self.history = history;
        }
        if chat.is_some() != self.chat.is_some() {
            // Switch the source of inputs without losing the episode.
            self.messages = messages::Messages::default();
        }
        if chat.is_some() && self.chat.is_none() {
            state
                .compactions
                .terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(id);
        }
        self.live = live;
        self.chat = chat;
        if self.follow.is_some() || !matches!(provider, "claude" | "codex") {
            return true;
        }
        let Ok(roots) =
            crate::agent_runtime_native_io::native_transcript_roots(state, &selection).await
        else {
            return self.chat.is_some();
        };
        let sink = Sink(id.clone(), state.compactions.pending.clone());
        let cached = self.path.clone();
        let provider = provider.to_owned();
        let found = tokio::task::spawn_blocking(move || {
            let file = FollowedConversation {
                provider,
                conversation_id: conversation,
            };
            // Even without a watch, Host state changes and accepted Chat
            // inputs revisit this track. Retry the slot without scanning
            // the session directories again while the file still exists.
            let path = if !cached.as_os_str().is_empty() && cached.try_exists().unwrap_or(true) {
                cached
            } else {
                follow::transcript_path(&file, |provider, conversation| {
                    newest_conversation_file(&roots, &[], provider, conversation)
                })
                .ok()?
            };
            let page = FollowPage {
                window: PAGE.into(),
                generation: 0,
            };
            let watch = if live {
                follow::follow(path.clone(), file, page, sink).ok()
            } else {
                None
            };
            Some((path, watch))
        })
        .await;
        let Ok(Some((path, watch))) = found else {
            return self.chat.is_some();
        };
        self.path = path;
        self.follow = watch;
        true
    }

    async fn update(
        &mut self,
        state: &ServiceState,
        id: &AgentIdV1,
        now: i64,
        refresh: bool,
    ) -> bool {
        let cold = !self.recovered;
        let mut prior = Vec::new();
        if cold {
            let Ok(previous) =
                notice::previous(state, id, &self.conversation, self.chat.as_ref()).await
            else {
                return false;
            };
            prior = previous;
            prior.retain(|p| (now - HISTORY..=now).contains(&p.at));
        }
        let mut replay_from = prior
            .iter()
            .map(|p| p.at - WINDOW)
            .min()
            .unwrap_or(now - WINDOW);
        let since = self
            .day_start
            .unwrap_or(now)
            .min(now - WINDOW)
            .max(now - HISTORY);
        let mut changed = false;
        if !self.path.as_os_str().is_empty() {
            let reader = self.reader.clone();
            let path = self.path.clone();
            let start = since.min(replay_from);
            let chat = self.chat.is_some();
            let terminal_inputs = !self.history.terminal.is_empty();
            let result = tokio::task::spawn_blocking(move || {
                let mut reader = reader.lock().unwrap_or_else(PoisonError::into_inner);
                let read = reader.read(&path, start)?;
                // A Chat conversation may have run in a terminal when it
                // heard the advice, before its inbox existed.
                if cold {
                    let mut edge = start;
                    while (!chat || edge > now - HISTORY)
                        && reader.advice_at.is_none_or(|at| at - WINDOW < edge)
                        && (reader.stops.iter().any(|s| s.end <= edge + 2 * WINDOW)
                            || terminal_inputs
                                && reader
                                    .inputs()
                                    .filter(|(at, _)| *at <= edge + 2 * WINDOW)
                                    .nth(MESSAGE_LIMIT)
                                    .is_some())
                    {
                        // Even when the first block contained the whole
                        // episode, the reader set older records aside. Bring
                        // them back to the receipt's window in one read.
                        edge = reader.advice_at.map_or(edge - WINDOW, |at| at - WINDOW);
                        if chat {
                            edge = edge.max(now - HISTORY);
                        }
                        let extension = reader.read(&path, edge)?;
                        if extension.bytes == 0 && reader.advice_at.is_none() {
                            break;
                        }
                    }
                }
                Ok::<_, std::io::Error>((read.changed, reader.advice_at))
            })
            .await;
            let (news, typed) = match result {
                Ok(Ok(facts)) => facts,
                // Chat deliveries have their own cursor and remain
                // available even if the provider has archived the file.
                _ if chat => (false, None),
                _ => return false,
            };
            changed = news;
            if cold
                && let Some(at) = typed
                && at <= now
                && (!chat || at >= now - HISTORY)
            {
                replay_from = replay_from.min(at - WINDOW);
                prior.push(notice::Prior {
                    at,
                    hand_off: false,
                    started: at,
                    agent: true,
                    number: 1,
                    outcome: Advice::Accepted,
                });
            }
        }
        let mut earlier = Vec::new();
        if changed || refresh || cold {
            let before = self.messages.count();
            if let Some(binding) = self.chat.as_ref().or(self.history.former_chat.as_ref()) {
                let Some((news, times)) =
                    self.messages.read(state, binding, now, replay_from).await
                else {
                    return false;
                };
                earlier = times;
                changed |= news;
            }
            let reader = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
            if !self.history.terminal.is_empty() {
                earlier.extend(self.messages.terminal(
                    &reader,
                    &self.history.terminal,
                    now,
                    replay_from,
                ));
                changed |= before != self.messages.count();
            }
            let times = self.messages.times();
            self.episode
                .update(&self.conversation, &reader.stops, &times, now);
            if cold {
                // A receipt takes precedence over another attempt that the
                // previous backend made later in the same episode.
                prior.sort_by_key(|p| (p.hand_off, matches!(p.outcome, Advice::Accepted), p.at));
                let earlier = self.messages.replay(earlier);
                for receipt in prior {
                    self.episode
                        .restore(receipt, &reader, &earlier, &self.history.terminal, now);
                }
                self.recovered = true;
            }
        }
        changed
    }

    fn delivery(&self, id: &AgentIdV1, now: i64, state_change: bool) -> Option<notice::Delivery> {
        if !self.episode.needs_notice(now)
            || self
                .episode
                .retry_after(now)
                .is_some_and(|at| !state_change || now < at)
        {
            return None;
        }
        let agent = self.episode.to_agent(now);
        let markdown = if agent {
            let reader = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
            let r = measure(&reader.stops, now, now);
            agent_notice(
                &r,
                &self.messages.description(),
                self.messages.count(),
                reader.commands(now),
            )
        } else {
            notice::manager_notice(id, self.episode.figure)
        };
        let prefix = notice_prefix(id, &self.episode.conversation);
        let mut input_id = format!("{prefix}{}", self.episode.started);
        if self.episode.attempts > 0 {
            input_id.push_str(&format!("-{}", self.episode.attempts + 1));
        }
        let ids = InboxMessageIds {
            interaction_id: format!("message.{input_id}"),
            input_id,
        };
        Some(notice::Delivery {
            ids,
            markdown,
            agent,
            refused: self.episode.refused.clone(),
        })
    }
}

async fn report_current(
    state: &ServiceState,
    id: &AgentIdV1,
    slot: &AsyncMutex<Track>,
    now: i64,
    state_change: bool,
) -> bool {
    let track = slot.lock().await;
    let pending = &state.compactions.pending.load;
    let Some(delivery) = track.delivery(id, now, state_change) else {
        if state_change
            && let Some(at) = track.episode.retry_after(now)
            && now < at
            && let Some(waiting) = pending
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_mut(id)
        {
            waiting.deferred = Some(at);
        }
        return false;
    };
    let key = track.episode.key.clone();
    let number = track.episode.attempts + 1;
    let agent = delivery.agent;
    drop(track);
    pending.forget(id);
    let outcome = delivery.send(state, id).await;
    let mut track = slot.lock().await;
    if track.episode.key != key {
        return false;
    }
    let episode = &mut track.episode;
    episode.retry = match outcome {
        Advice::WaitForChange => Some(TerminalRetry { agent, after: 0 }),
        Advice::RetryTerminal => Some(TerminalRetry {
            agent,
            after: now + 300_000,
        }),
        _ => {
            episode.record(agent, number, outcome);
            None
        }
    };
    if episode.settled {
        pending.forget(id);
    }
    episode.settled
}

/// Load v1 uses a fixed three-hour window. Unknown request fields are
/// refused, so adding a field requires a separate capability.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    agent_id: AgentIdV1,
    day_start_ms: i64,
    hide_episode: Option<String>,
}

pub(super) async fn read(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let now = now_ms().map_err(|_| "backend_clock_invalid")?;
    let request: Request = serde_json::from_value(body.clone())
        .ok()
        .filter(|r: &Request| {
            r.schema_version == 1 && (now - HISTORY..=now + 60_000).contains(&r.day_start_ms)
        })
        .ok_or_else(|| BackendDispatchError::terminal("agent_runtime_inspect_request_invalid"))?;
    let id = &request.agent_id;
    let mut answer = read_load(state, &request, now).await?;
    hand_off::show(state, id, now, &mut answer).await?;
    if let Some(digest) = crate::inbox_wake_policy::digest(state, id).await? {
        if answer["load"].is_null() {
            answer["load"] = json!({"heldUpSeconds":0,"todayCompactionCount":0,"todayHeldUpSeconds":0,"untilMs":0});
        }
        answer["load"]["digest"] = digest;
    }
    Ok(answer)
}

async fn read_load(
    state: &ServiceState,
    request: &Request,
    now: i64,
) -> Result<Value, BackendDispatchError> {
    let id = &request.agent_id;
    let mut answer = json!({"schemaVersion":1});
    let handover::Shown { handover, messages } =
        handover::load(state, id, request.hide_episode.as_deref()).await?;
    if handover.is_some() || messages.is_some() {
        answer["load"] = json!({"heldUpSeconds":0,
            "todayCompactionCount":0,"todayHeldUpSeconds":0,"untilMs":0});
        if let Some(handover) = &handover {
            answer["load"]["handover"] = handover.clone();
        }
        if let Some(messages) = &messages {
            answer["load"]["messages"] = messages.clone();
        }
    }
    let Some(slot) = bound(state, id, false, false).await else {
        return Ok(answer);
    };
    let mut track = slot.lock().await;
    track.day_start = Some(request.day_start_ms);
    if track.update(state, id, now, true).await {
        state.agent_runtime_changes.announce(id);
    }
    if track.live && track.episode.retry_after(now).is_none() && track.episode.needs_notice(now) {
        state.compactions.pending.mark(id, Change::Report);
    }
    if let Some(key) = &request.hide_episode
        && track.episode.shows(now)
        && &track.episode.key == key
    {
        track.episode.hide(key);
        state.agent_runtime_changes.announce(id);
    }
    let local = track.live
        && track.episode.line(now) == Some("long")
        && matches!(state.store.agent_runs_in_cloud(id).await, Ok(false));
    let reader = track.reader.lock().unwrap_or_else(PoisonError::into_inner);
    let reading = measure(&reader.stops, now, request.day_start_ms);
    let episode = &track.episode;
    let count = track.messages.count();
    let line = episode.line(now);
    if reading.today_count > 0 || reading.count > 0 || count > 0 {
        let episode_end = episode.until + WINDOW;
        let has_episode = !episode.key.is_empty() && now < episode_end;
        let next = [
            episode_end,
            episode.long,
            episode.often,
            episode.messages,
            track.messages.next_expiry(),
            reader
                .stops
                .iter()
                .filter(|s| s.end <= now && s.end > now - WINDOW)
                .map(|s| s.end + WINDOW)
                .min()
                .unwrap_or_default(),
        ]
        .into_iter()
        .filter(|at| *at > now)
        .min()
        .unwrap_or_default();
        let mut value = json!({
            "todayCompactionCount": reading.today_count,
            "todayHeldUpSeconds": reading.today_ms / 1000,
            "heldUpSeconds": episode.figure,
            "untilMs": next,
            "toldAgent": has_episode && episode.told_agent,
        });
        if has_episode {
            value["episode"] = json!(episode.key);
        }
        if let Some(rule) = line {
            value["line"] = json!(rule);
        }
        if !track.path.as_os_str().is_empty() {
            value["compactionCount"] = json!(reading.count);
            value["long"] = json!(reading.long_until.is_some());
        }
        if track.chat.is_some() || count > 0 {
            value["messageCount"] = json!(count);
            value["senders"] = json!(track.messages.breakdown());
        }
        // A handover can't start while messages still wait for their turn.
        let waiting = messages
            .as_ref()
            .is_some_and(|m| m.get("waiting").is_some());
        if let Some(messages) = messages {
            value["messages"] = messages;
        }
        if let Some(handover) = handover {
            value["handover"] = handover;
        } else if line == Some("long")
            && !waiting
            && track.live
            && track.chat.as_ref().is_none_or(|b| {
                b.provider_id.as_str() == "claude" && b.provider_conversation_ref.is_some()
            })
            && local
        {
            value["canHandover"] = json!(true);
        }
        answer["load"] = value;
    }
    Ok(answer)
}

#[cfg(test)]
pub(super) async fn report_current_for_test(state: &ServiceState, id: &AgentIdV1) {
    let slot = state.compactions.track(id);
    report_current(state, id, &slot, now_ms().unwrap(), false).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::transcript::compaction::Stop;

    #[test]
    fn one_notice_and_one_dismissal_until_three_hours_below_or_a_fresh_conversation() {
        let mut memory = Episode::default();
        let end = 10 * WINDOW;
        let first = Stop {
            start: end - 3_600_000,
            end,
        };
        let until = end + WINDOW - 2_700_000;
        memory.observe("chat", &[first], end);
        assert!(memory.shows(end));
        assert!(memory.needs_notice(end));
        memory.settled = true;
        memory.hide(&memory.key.clone());
        assert!(!memory.shows(end));
        assert!(!memory.shows(until));
        let again = Stop {
            start: until + WINDOW - 3_600_001,
            end: until + WINDOW - 1,
        };
        memory.observe("chat", &[again], again.end);
        assert!(!memory.shows(again.end));
        assert!(!memory.needs_notice(again.end));
        let next = Stop {
            start: again.end + 2 * WINDOW,
            end: again.end + 2 * WINDOW + 3_600_000,
        };
        memory.observe("chat", &[next], next.end);
        assert!(memory.shows(next.end));
        assert!(memory.needs_notice(next.end));
        memory.settled = true;
        memory.hide(&memory.key.clone());
        memory.observe("fresh", &[next], next.end);
        assert!(memory.shows(next.end));
        assert!(memory.needs_notice(next.end));
    }

    #[test]
    fn the_figure_stays_until_the_rule_fails_even_when_some_time_ages_out() {
        let mut memory = Episode::default();
        let end = 10 * WINDOW;
        let stops = [
            Stop {
                start: end - WINDOW,
                end: end - WINDOW + 900_000,
            },
            Stop {
                start: end - 2_700_000,
                end,
            },
        ];
        memory.observe("chat", &stops, end);
        memory.observe("chat", &stops, end + 800_000);
        assert_eq!(memory.figure, 3600);
        assert!(memory.shows(end + 899_999));
        assert!(!memory.shows(end + 900_000));
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;
    #[test]
    fn often_precedes_messages_then_long_and_switching_rules_keeps_the_episode() {
        let now = 10 * WINDOW;
        let long = Stop {
            start: now - 3_600_000,
            end: now,
        };
        let mut memory = Episode::default();
        let mut events = vec![long];
        memory.update("chat", &events, &[], now);
        assert_eq!(memory.line(now), Some("long"));
        let arrivals = vec![now; 46];
        memory.update("chat", &events, &arrivals, now);
        assert_eq!(memory.line(now), Some("messages"));
        memory.settled = true;
        let key = memory.key.clone();
        memory.hide(&key);
        events.extend(
            [Stop {
                start: now,
                end: now,
            }; 5],
        );
        memory.update("chat", &events, &arrivals, now);
        assert_eq!(memory.rule(now), Some("often"));
        assert_eq!(memory.line(now), None);
        assert_eq!(memory.key, key);
        assert!(!memory.needs_notice(now));
        let next = now + 2 * WINDOW;
        memory.update("chat", &[], &[next; 46], next);
        assert_eq!(memory.line(next), Some("messages"));
        assert!(memory.needs_notice(next));
    }
}

#[cfg(test)]
mod tracking_tests {
    use super::*;
    #[test]
    fn a_terminal_retry_needs_a_state_change_after_five_minutes() {
        let now = 10 * WINDOW;
        let mut track = Track::default();
        track.episode.update("work", &[], &[now; 46], now);
        let id = AgentIdV1::new("worker").unwrap();
        track.episode.retry = Some(TerminalRetry {
            agent: true,
            after: now + 300_000,
        });
        assert!(track.delivery(&id, now + 299_999, true).is_none());
        assert!(track.delivery(&id, now + 300_000, false).is_none());
        assert!(track.delivery(&id, now + 300_000, true).is_some());
        track.episode.record(true, 1, Advice::Unknown);
        assert!(!track.episode.told_agent);
        assert!(track.delivery(&id, now + 300_001, true).is_none());
    }

    #[test]
    fn three_refusals_settle_an_episode_without_claiming_delivery() {
        let now = 10 * WINDOW;
        let mut episode = Episode::default();
        episode.update("work", &[], &[now; 46], now);
        for n in 1..=3 {
            let turn = dure_app::AgentTurnIdV1::new(format!("turn-{n}")).unwrap();
            episode.record(true, n, Advice::Refused(turn));
            assert_eq!(episode.needs_notice(now), n < 3);
            assert!(!episode.told_agent);
        }
    }

    #[tokio::test]
    async fn an_unknown_id_never_acquires_a_track() {
        let (_root, state) = crate::service_fixture::goal_runtime_fixture().await;
        let request =
            json!({"schemaVersion":1,"agentId":"absent","dayStartMs":now_ms().unwrap()-1});
        read(&state, &request).await.unwrap();
        assert!(state.compactions.tracks.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
pub(super) async fn manager_stops_for_test(
    state: &ServiceState,
    id: &AgentIdV1,
    ends: &[i64],
    now: i64,
) {
    let slot = state.compactions.track(id);
    let mut track = slot.lock().await;
    track.conversation = "test".into();
    let mut previous = 0;
    track.reader.lock().unwrap().stops = ends
        .iter()
        .map(|&end| {
            let start = previous.max(end - 3_600_000);
            previous = end;
            Stop { start, end }
        })
        .collect();
    track.update(state, id, now, true).await;
    drop(track);
    report_current(state, id, &slot, now, false).await;
}

#[cfg(test)]
pub(super) async fn verify_unblocked_for_test(state: &ServiceState, id: &AgentIdV1) {
    let other = AgentIdV1::new("another").unwrap();
    let slot = state.compactions.track(&other);
    slot.lock().await.conversation = "second".into();
    state.compactions.pending.mark(&other, Change::Report);
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while slot.lock().await.episode.conversation != "second" {
            tokio::task::yield_now().await;
        }
        assert!(state.compactions.track(id).try_lock().is_ok());
    })
    .await
    .expect("another agent can report while the first terminal is blocked");
}

#[cfg(test)]
#[path = "agent_compaction_tests.rs"]
pub(super) mod checks;
