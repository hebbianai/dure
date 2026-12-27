//! One follow per running Claude conversation. Coalesce file writes and
//! accepted inputs by agent, including conversations without an open view.
mod messages;
mod notice;
use crate::{
    BackendDispatchError, ServiceState,
    agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds},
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
use notice::{agent_notice, duration, notice_prefix, notify};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};

pub(super) const OPERATION: &str = "agent_runtime.compaction.v1";
const PAGE: &str = follow::COMPACTION_PAGE;
const COMMAND: &str = "/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";

/// A dismissal and one recipient belong to the episode, even across a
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
    told: bool,
    told_agent: bool,
}

/// The first crossing we can see on a cold read. This also keeps inbox
/// IDs stable when a later receipt or a seventh boundary arrived meanwhile.
/// At most six boundaries need testing: then frequency itself holds.
fn first_crossing(stops: &[Stop], arrivals: &[i64], now: i64) -> i64 {
    let mut first = arrivals.get(45).copied().unwrap_or(now);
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
        let messages = arrivals.iter().rev().nth(45).map_or(0, |at| at + WINDOW);
        let until = often.max(long).max(messages);
        let latest = end.max(arrivals.last().copied().unwrap_or_default());
        if until > now {
            if self.key.is_empty() || latest >= self.until + WINDOW {
                self.started = first_crossing(stops, arrivals, now);
                self.key = format!("{conversation}:{}", self.started);
                self.told = false;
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
        self.rule(now).is_some() && !self.told
    }
}

#[derive(Clone, Copy, Ord, PartialOrd, PartialEq, Eq)]
enum Change {
    Append,
    Report,
    Bind,
    Ended,
}

#[derive(Default)]
struct Pending {
    agents: Mutex<BTreeMap<AgentIdV1, Change>>,
    ready: Notify,
}

impl Pending {
    fn mark(&self, id: &AgentIdV1, change: Change) {
        let mut agents = self.agents.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = agents.entry(id.clone()).or_insert(change);
        *entry = change.max(*entry);
        self.ready.notify_one();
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
    messages: messages::Messages,
    live: bool,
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

#[derive(Default)]
pub(super) struct Compactions {
    tracks: Mutex<BTreeMap<AgentIdV1, Arc<AsyncMutex<Track>>>>,
    pending: Arc<Pending>,
}

impl Compactions {
    /// A fresh observation from child delivery. Repeated observations of
    /// the same live conversation do not touch the Host or the transcript.
    pub(super) fn observed(&self, id: &AgentIdV1, conversation: Option<&str>) {
        let Some(conversation) = conversation else {
            return;
        };
        let slot = self.track(id);
        if let Ok(track) = slot.try_lock()
            && track.conversation == conversation
            && track.follow.is_some()
        {
            return;
        }
        self.pending.mark(id, Change::Bind);
    }

    pub(super) fn runtime_changed(&self, id: &AgentIdV1) {
        self.pending.mark(id, Change::Bind);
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

/// A Run was discovered, its conversation changed or its file grew.
pub(super) async fn run_loop(state: Arc<ServiceState>) {
    let pending = &state.compactions.pending;
    let accepted = pending.clone();
    state
        .agent_conversations
        .service()
        .on_accepted_input(move |id| accepted.mark(id, Change::Bind));
    if state.is_mutation_authority()
        && let Ok(agents) = state.store.possible_chat_agents().await
    {
        for agent in agents {
            pending.mark(&agent.agent_id, Change::Bind);
        }
    }
    loop {
        pending.ready.notified().await;
        let changed = std::mem::take(
            &mut *pending
                .agents
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if !state.is_mutation_authority() {
            continue;
        }
        for (id, change) in changed {
            let track = state.compactions.track(&id);
            let mut track = track.lock().await;
            if change == Change::Ended {
                track.follow = None;
            }
            if change >= Change::Bind && !track.bind(&state, &id, true).await {
                if change == Change::Ended {
                    state.agent_runtime_changes.announce(&id);
                }
                continue;
            }
            let Ok(now) = now_ms() else { continue };
            let changed = track.update(&state, now, change != Change::Append).await;
            if changed || change == Change::Ended {
                state.agent_runtime_changes.announce(&id);
            }
            if track.live
                && (changed
                    || change != Change::Append
                    || (track.chat.is_none() && track.episode.rule(now) == Some("often")))
                && track.report(&state, &id, now).await
            {
                state.agent_runtime_changes.announce(&id);
            }
        }
    }
}

impl Track {
    async fn bind(&mut self, state: &ServiceState, id: &AgentIdV1, live_only: bool) -> bool {
        let Some(agent_turn_model::CurrentConversation {
            selection,
            id: conversation,
            runs: live,
            chat,
        }) = agent_turn_model::current(state, id).await
        else {
            // A transition need not be a new conversation. Keep the two
            // decisions until a different conversation is observed.
            self.live = false;
            self.unfollow();
            return false;
        };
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
        }
        self.live = live;
        self.chat = chat;
        if self.follow.is_some() || selection.provider_id.as_str() != "claude" {
            return true;
        }
        let Ok(roots) =
            crate::agent_runtime_native_io::native_transcript_roots(state, &selection).await
        else {
            return self.chat.is_some();
        };
        let sink = Sink(id.clone(), state.compactions.pending.clone());
        let found = tokio::task::spawn_blocking(move || {
            let file = FollowedConversation {
                provider: "claude".into(),
                conversation_id: conversation,
            };
            let path = follow::transcript_path(&file, |provider, conversation| {
                newest_conversation_file(&roots, &[], provider, conversation)
            })
            .ok()?;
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

    async fn update(&mut self, state: &ServiceState, now: i64, refresh: bool) -> bool {
        let since = self
            .day_start
            .unwrap_or(now)
            .min(now - WINDOW)
            .max(now - 26 * 3_600_000);
        let mut changed = false;
        if !self.path.as_os_str().is_empty() {
            let reader = self.reader.clone();
            let path = self.path.clone();
            changed = tokio::task::spawn_blocking(move || {
                reader
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .read(&path, since)
                    .is_ok_and(|r| r.changed)
            })
            .await
            .unwrap_or(false);
        }
        if (changed || refresh)
            && let Some(binding) = &self.chat
        {
            let prefix = notice_prefix(&binding.agent_id, &self.conversation);
            changed |= self.messages.read(state, binding, now, &prefix).await;
        }
        if changed || refresh {
            let reader = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
            self.episode.update(
                &self.conversation,
                &reader.stops,
                &self.messages.times(),
                now,
            );
            if self.episode.needs_notice(now)
                && self
                    .messages
                    .heard
                    .is_some_and(|at| at + WINDOW > self.episode.started)
            {
                self.episode.told = true;
                self.episode.told_agent = true;
            }
        }
        changed
    }

    async fn report(&mut self, state: &ServiceState, id: &AgentIdV1, now: i64) -> bool {
        if !self.episode.needs_notice(now) {
            return false;
        }
        let agent = self.episode.rule(now) != Some("long");
        let markdown = if agent {
            let reader = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
            let r = measure(&reader.stops, now, now);
            agent_notice(&r, &self.messages.breakdown(), reader.commands(now))
        } else {
            format!(
                "This agent spent {} of the last 3 hours compacting its conversation instead of working.\n\nCompact with a short summary when the turn ends: `dure send {} -- \"{COMMAND}\"`",
                duration(self.episode.figure),
                id.as_str()
            )
        };
        if let Some(recipient) = notify(state, id, &self.episode, agent, markdown).await {
            self.episode.told = true;
            self.episode.told_agent = recipient == notice::Recipient::Agent;
            return true;
        }
        false
    }
}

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
            r.schema_version == 1 && (now - 26 * 3_600_000..=now + 60_000).contains(&r.day_start_ms)
        })
        .ok_or_else(|| BackendDispatchError::terminal("agent_runtime_inspect_request_invalid"))?;
    let id = &request.agent_id;
    let slot = state.compactions.track(id);
    let mut track = slot.lock().await;
    let mut answer = json!({"schemaVersion":1});
    if !track.bind(state, id, false).await {
        return Ok(answer);
    }
    track.day_start = Some(request.day_start_ms);
    if track.update(state, now, true).await {
        state.agent_runtime_changes.announce(id);
    }
    if track.live && track.episode.needs_notice(now) {
        state.compactions.pending.mark(id, Change::Report);
    }
    if let Some(key) = request.hide_episode
        && track.episode.shows(now)
        && track.episode.key == key
    {
        track.episode.hide(&key);
        state.agent_runtime_changes.announce(id);
    }
    let reader = track.reader.lock().unwrap_or_else(PoisonError::into_inner);
    let reading = measure(&reader.stops, now, request.day_start_ms);
    let episode = &track.episode;
    let arrivals = track.messages.times();
    let line = episode.line(now);
    if reading.today_count > 0 || reading.count > 0 || !arrivals.is_empty() {
        // Keep the original flag exclusive to the original action. A v1
        // client with no load copy must never offer to compact for volume.
        let next = [
            episode.long,
            episode.often,
            episode.messages,
            arrivals.first().map_or(0, |t| t + WINDOW),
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
            "heldSeconds":reading.held_ms/1000,"todayCount":reading.today_count,
            "todaySeconds":reading.today_ms/1000,"showLine":line==Some("long"),
            "figureSeconds":episode.figure,"episode":episode.key,"untilMs":next,
        });
        if let Some(rule) = line {
            value["line"] = json!(rule);
        }
        if !track.path.as_os_str().is_empty() {
            value["compactionCount"] = json!(reading.count);
            value["long"] = json!(reading.long_until.is_some());
        }
        if track.chat.is_some() {
            value["messageCount"] = json!(arrivals.len());
            value["senders"] = json!(track.messages.breakdown());
        }
        value["toldAgent"] = json!(episode.told_agent);
        answer["compaction"] = value;
    }
    Ok(answer)
}

#[cfg(test)]
pub(super) async fn report_current_for_test(state: &ServiceState, id: &AgentIdV1) {
    state
        .compactions
        .track(id)
        .lock()
        .await
        .report(state, id, now_ms().unwrap())
        .await;
}

#[cfg(test)]
pub(super) async fn report_for_test(state: &ServiceState, id: &AgentIdV1) {
    let track = state.compactions.track(id);
    let mut track = track.lock().await;
    let now = 10 * WINDOW;
    track.episode.observe(
        "test",
        &[Stop {
            start: now - 5_400_000,
            end: now,
        }],
        now,
    );
    track.report(state, id, now).await;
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
        memory.told = true;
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
        memory.told = true;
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
        memory.told = true;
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
