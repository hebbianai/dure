//! One follow per running Claude conversation, including children whose
//! manager has no view open. File events are coalesced per agent. No scan.
use crate::{
    BackendDispatchError, ServiceState,
    agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds},
    agent_turn_model,
    child_result_delivery::ChildParent,
    now_ms,
};
use dure_app::AgentIdV1;
use dure_provider_profile::transcript::{
    compaction::{Reader, Stop, WINDOW, measure},
    follow::{self, FollowMessage, FollowPage, FollowSink, FollowedConversation},
    newest_conversation_file,
};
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

/// Only these two decisions cannot be recovered from the transcript.
#[derive(Default)]
struct Episode {
    conversation: String,
    key: String,
    until: i64,
    figure: i64,
    hidden: bool,
    told: bool,
}

impl Episode {
    fn observe(&mut self, conversation: &str, stops: &[Stop], now: i64) {
        if self.conversation != conversation {
            *self = Self {
                conversation: conversation.into(),
                ..Self::default()
            };
        }
        let Some(end) = stops.iter().map(|s| s.end).filter(|end| *end <= now).max() else {
            self.until = 0;
            return;
        };
        let reading = measure(stops, end, end);
        if let Some(until) = reading.until {
            if self.key.is_empty() || end >= self.until + WINDOW {
                self.key = format!("{conversation}:{end}");
                self.told = false;
                self.hidden = false;
            }
            self.until = until;
            self.figure = reading.held_ms / 1000;
        }
    }
    async fn report(&mut self, state: &ServiceState, id: &AgentIdV1, now: i64) {
        if self.needs_notice(now) && notify(state, id, self).await {
            self.told = true;
        }
    }
    fn hide(&mut self, key: &str) {
        if self.key == key {
            self.hidden = true;
        }
    }
    fn shows(&self, now: i64) -> bool {
        now < self.until && !self.hidden
    }
    fn needs_notice(&self, now: i64) -> bool {
        now < self.until && !self.told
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
        if self
            .tracks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
        {
            self.pending.mark(id, Change::Bind);
        }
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
            let changed = track.update(now).await;
            if changed || change == Change::Ended {
                state.agent_runtime_changes.announce(&id);
            }
            if (changed || change != Change::Append) && track.follow.is_some() {
                track.episode.report(&state, &id, now).await;
            }
        }
    }
}

impl Track {
    async fn bind(&mut self, state: &ServiceState, id: &AgentIdV1, live_only: bool) -> bool {
        let Some((selection, conversation, live)) = agent_turn_model::current(state, id).await
        else {
            // A transition need not be a new conversation. Keep the two
            // decisions until a different conversation is observed.
            self.unfollow();
            return false;
        };
        if !live {
            self.unfollow();
            if live_only {
                return false;
            }
        }
        if self.conversation != conversation {
            *self = Self::default();
            self.conversation = conversation.clone();
        }
        if self.follow.is_some() {
            return true;
        }
        let Ok(roots) =
            crate::agent_runtime_native_io::native_transcript_roots(state, &selection).await
        else {
            return false;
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
            return false;
        };
        self.path = path;
        self.follow = watch;
        true
    }

    async fn update(&mut self, now: i64) -> bool {
        let since = self
            .day_start
            .unwrap_or(now)
            .min(now - WINDOW)
            .max(now - 26 * 3_600_000);
        let reader = self.reader.clone();
        let path = self.path.clone();
        let changed = tokio::task::spawn_blocking(move || {
            reader
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read(&path, since)
                .is_ok_and(|read| read.changed)
        })
        .await
        .unwrap_or(false);
        if changed {
            let reader = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
            self.episode.observe(&self.conversation, &reader.stops, now);
        }
        changed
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
        .ok_or_else(|| BackendDispatchError::terminal("agent_compaction_request_invalid"))?;
    let id = &request.agent_id;
    let slot = state.compactions.track(id);
    let mut track = slot.lock().await;
    let mut answer = json!({"schemaVersion":1});
    if !track.bind(state, id, false).await {
        return Ok(answer);
    }
    track.day_start = Some(request.day_start_ms);
    if track.update(now).await {
        if track.episode.needs_notice(now) && track.follow.is_some() {
            state.compactions.pending.mark(id, Change::Report);
        }
        state.agent_runtime_changes.announce(id);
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
    if reading.today_count > 0 || reading.held_ms > 0 {
        answer["compaction"] = json!({
            "heldSeconds":reading.held_ms/1000,"todayCount":reading.today_count,
            "todaySeconds":reading.today_ms/1000,"showLine":episode.shows(now) && reading.until.is_some(),
            "figureSeconds":episode.figure,"episode":episode.key,"untilMs":episode.until,
        });
    }
    Ok(answer)
}

/// The existing inbox deduplicates the stable input ID across retries.
/// Neither a manager choice alone nor a sleeping manager warrants a wake.
async fn notify(state: &ServiceState, id: &AgentIdV1, episode: &Episode) -> bool {
    let Ok(Some(_)) = crate::agent_manager::run_parent(&state.store, id).await else {
        return false;
    };
    let Ok(Some(manager)) = crate::agent_manager::manager_of(&state.store, id).await else {
        return false;
    };
    if !matches!(
        crate::run_links::child_runtime(state, &manager).await,
        Ok(crate::run_links::ChildRuntime::Chat(_) | crate::run_links::ChildRuntime::Terminal(..))
    ) {
        return false;
    }
    let parent = ChildParent::Agent {
        agent_id: manager,
        session: None,
    };
    let Ok(Some(inbox)) = AgentInbox::of(state, &parent).await else {
        return false;
    };
    let id = id.as_str();
    let minutes = episode.figure / 60;
    let duration = match (minutes / 60, minutes % 60) {
        (0, m) if episode.figure % 60 != 0 => format!("{m} min {} sec", episode.figure % 60),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    };
    let markdown = format!(
        "This agent spent {duration} of the last 3 hours compacting its conversation instead of working.\n\nCompact with a short summary when the turn ends: `dure send {id} -- \"{COMMAND}\"`"
    );
    use sha2::{Digest, Sha256};
    let key = format!("{:x}", Sha256::digest(format!("{id}:{}", episode.key)));
    let ids = InboxMessageIds {
        interaction_id: format!("message.compaction.{key}"),
        input_id: format!("compaction-{key}"),
    };
    inbox
        .deliver(
            state,
            InboxMessage {
                ids,
                title: format!("Compacting · {id}"),
                markdown,
                from: None,
                hearing: Hearing::NextStep,
                chat_notice: None,
            },
        )
        .await
        .is_ok()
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
    track.episode.report(state, id, now).await;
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
