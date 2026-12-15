//! The watch's second source: what each chat agent of this backend is doing
//! (#1246 S3, PR 3).
//!
//! A chat agent has no Host. Its committed conversation plays that part, and
//! `ActivityFeed` reads it after each change, in this process. So nothing is
//! polled, and the watch compares what the feed shows as it does a Host's
//! reading.
//!
//! The watch raises over the network, and a change must not wait for that: a
//! task of its own reads the feed and keeps the newest state of each agent
//! until the watch takes it ([`ChatFeed::next`]). Nothing piles up behind a
//! slow push service but one state an agent.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dure_app::{AgentIdV1, AgentInteractionSessionIdV1, AgentTimelineEpochV1};
use dure_app_sqlite::{AgentTimelineRowKey, SqliteDomainStore};
use dure_phone_hub::attention::{Episode, EpisodeKind, Heard, Reading};
use hmux_session_protocol::{AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle};
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;

use super::alerts::{ListedChats, TURN_FINISHED_LIFETIME_MS};
use crate::agent_conversation::AgentConversationNotificationV1;
use crate::agent_conversation_activity::{
    ActivityEvent, ActivityFeed, ActivityLifecycle, AgentActivityV1,
};

/// Changes announced within this time are read once. A phone can wait a
/// second, and a busy conversation is then read that often at most.
const COALESCE: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(1)
};

/// What the feed has for the watch.
#[derive(Debug)]
pub(super) enum ChatNews {
    /// The newest state of one chat agent.
    Shows(AgentActivityV1),
    /// It is on the chat runtime no more.
    Left(AgentIdV1),
    /// Every agent of a list went by since.
    Listed(ListedChats),
}

/// The feed, for as long as this is kept.
pub(super) struct ChatFeed {
    latest: Arc<Latest>,
    reader: JoinHandle<()>,
}

#[derive(Default)]
struct Latest {
    waiting: Mutex<Waiting>,
    came: Notify,
}

#[derive(Default)]
struct Waiting {
    /// The agents that changed since the watch took them; `None` for one that
    /// left.
    agents: BTreeMap<AgentIdV1, Option<AgentActivityV1>>,
    /// The last list, until the watch went through its agents.
    listed: Option<ListedChats>,
}

impl ChatFeed {
    pub(super) fn open(
        store: Arc<SqliteDomainStore>,
        notifications: broadcast::Receiver<AgentConversationNotificationV1>,
    ) -> Self {
        let latest = Arc::new(Latest::default());
        let reader = tokio::spawn(read(store, notifications, Arc::clone(&latest)));
        Self { latest, reader }
    }

    /// The feed failed, and has nothing new to tell. Another one starts from
    /// a list of every agent.
    pub(super) fn ended(&self) -> bool {
        self.reader.is_finished()
    }

    /// The next news. Dropped before it answers, it took none.
    pub(super) async fn next(&self) -> ChatNews {
        loop {
            let came = self.latest.came.notified();
            if let Some(news) = self.latest.waiting().take() {
                return news;
            }
            came.await;
        }
    }
}

impl Drop for ChatFeed {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Latest {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, event: ActivityEvent, complete: bool) {
        self.waiting().add(event, complete);
        self.came.notify_one();
    }
}

impl Waiting {
    fn add(&mut self, event: ActivityEvent, complete: bool) {
        match event {
            ActivityEvent::Snapshot(agents) => {
                self.listed = Some(ListedChats {
                    agents: agents.iter().map(|agent| agent.agent_id.clone()).collect(),
                    complete,
                });
                // What waited is older than the list.
                self.agents = agents
                    .into_iter()
                    .map(|agent| (agent.agent_id.clone(), Some(agent)))
                    .collect();
            }
            ActivityEvent::Changes { changes, removed } => {
                // The list still waits: it is told as of now.
                if let Some(listed) = &mut self.listed {
                    let here = changes.iter().map(|agent| agent.agent_id.clone());
                    listed.agents.extend(here);
                    listed.agents.retain(|agent| !removed.contains(agent));
                }
                self.agents.extend(
                    changes
                        .into_iter()
                        .map(|agent| (agent.agent_id.clone(), Some(agent))),
                );
                self.agents
                    .extend(removed.into_iter().map(|agent| (agent, None)));
            }
        }
    }

    fn take(&mut self) -> Option<ChatNews> {
        if let Some((agent_id, shows)) = self.agents.pop_first() {
            return Some(shows.map_or(ChatNews::Left(agent_id), ChatNews::Shows));
        }
        self.listed.take().map(ChatNews::Listed)
    }
}

async fn read(
    store: Arc<SqliteDomainStore>,
    notifications: broadcast::Receiver<AgentConversationNotificationV1>,
    latest: Arc<Latest>,
) {
    let opened = ActivityFeed::open_with(&store, notifications, COALESCE).await;
    let Ok((mut feed, snapshot)) = opened else {
        return;
    };
    latest.add(ActivityEvent::Snapshot(snapshot), feed.snapshot_complete());
    while let Ok(event) = feed.next(&store).await {
        latest.add(event, feed.snapshot_complete());
    }
}

/// The conversation a chat agent's reading is of.
#[derive(Clone, Debug)]
pub(super) struct Conversation {
    interaction_session_id: AgentInteractionSessionIdV1,
    timeline_epoch: AgentTimelineEpochV1,
}

/// A chat agent's state as the attention rule reads it, with its conversation.
/// The epoch is the desktop's (`src/lib/agents/structuredAgentRuntime.ts`):
/// both name an episode alike, or a phone is told twice.
pub(super) fn reading(activity: &AgentActivityV1) -> (Reading, Conversation) {
    let conversation = Conversation {
        interaction_session_id: activity.interaction_session_id.clone(),
        timeline_epoch: activity.timeline_epoch.clone(),
    };
    let reading = Reading {
        terminal_epoch: format!(
            "{}:{}",
            activity.interaction_session_id.as_str(),
            activity.timeline_epoch.as_str()
        ),
        lifecycle: match activity.lifecycle {
            ActivityLifecycle::Starting => AgentRuntimeLifecycle::Starting,
            ActivityLifecycle::Running => AgentRuntimeLifecycle::Running,
            ActivityLifecycle::Exited => AgentRuntimeLifecycle::Exited,
        },
        attention: match activity.attention {
            "approval_required" => AgentRuntimeAttention::ApprovalRequired,
            "input_required" => AgentRuntimeAttention::InputRequired,
            "error" => AgentRuntimeAttention::Error,
            _ => AgentRuntimeAttention::None,
        },
        attention_id: activity.attention_id.clone(),
        startup_gate: None,
        turn_completed_count: activity.turn_completed_sequence.parse().unwrap_or(0),
        activity: match activity.activity {
            "working" => AgentRuntimeActivity::Working,
            _ => AgentRuntimeActivity::Waiting,
        },
        input_reason: None,
        held_prompts: None,
    };
    (reading, conversation)
}

impl Conversation {
    /// Whether `episode` is no news, only history: a conversation that is
    /// resumed or filled from its provider's records gains rows of turns that
    /// ended long ago, and may start a timeline anew.
    ///
    /// So a finished turn counts while it is fresh, and so does a failed one
    /// in a timeline nothing was heard of. A failure in a known timeline
    /// stands until someone goes on, however late it is told. What cannot be
    /// read is told: one alert too many costs less than one lost.
    pub(super) async fn already_past(
        &self,
        store: &SqliteDomainStore,
        reading: &Reading,
        episode: &Episode,
        known: Option<&Heard>,
        now_ms: u64,
    ) -> bool {
        let new_here = known.is_none_or(|heard| heard.epoch != reading.terminal_epoch);
        let row = match (episode.kind, reading.attention) {
            (EpisodeKind::TurnFinished, _) => {
                let Ok(sequence) = i64::try_from(reading.turn_completed_count) else {
                    return false;
                };
                AgentTimelineRowKey::Sequence(sequence)
            }
            (EpisodeKind::Approval, AgentRuntimeAttention::Error) if new_here => {
                let Some(failure) = reading.attention_id.as_deref() else {
                    return false;
                };
                AgentTimelineRowKey::Item(failure)
            }
            _ => return false,
        };
        let written = store
            .agent_timeline_row_time(&self.interaction_session_id, &self.timeline_epoch, row)
            .await;
        match written {
            Ok(Some(at)) => {
                let at = u64::try_from(at).unwrap_or(0);
                now_ms.saturating_sub(at) >= TURN_FINISHED_LIFETIME_MS
            }
            Ok(None) | Err(_) => false,
        }
    }
}

/// The agents the watch is still to tell something of, each with its newest
/// state: the feed says it only once.
pub(super) type Untold = BTreeMap<AgentIdV1, AgentActivityV1>;

#[cfg(test)]
#[path = "chat_watch_tests.rs"]
pub(super) mod tests;
