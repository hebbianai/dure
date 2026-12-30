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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dure_app::{AgentIdV1, AgentInteractionSessionIdV1, AgentTimelineEpochV1};
use dure_app_sqlite::{AgentTimelineRowKey, SqliteDomainStore};
use dure_phone_hub::attention::{Episode, EpisodeKind, Heard, Reading};
use dure_phone_hub::row_state::{self, ChatActivity, TimelineMark};
use dure_phone_hub::watched_rows::{WatchedRows, Writer};
use hmux_session_protocol::AgentRuntimeLifecycle;
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;

use super::alerts::{ListedChats, TURN_FINISHED_LIFETIME_MS};
use crate::agent_conversation::AgentConversationNotificationV1;
use crate::agent_conversation_activity::{
    ActivityEvent, ActivityFeed, ActivityLifecycle, AgentActivityV1,
};
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;

/// Changes announced within this time are read once. A phone can wait a
/// second, and a busy conversation is then read that often at most.
const COALESCE: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(1)
};

/// How many of a timeline's newest rows date a chat agent's row: the page
/// the desktop's conversation holds (`agentChatSessionController.ts`).
const DATED_FROM_ROWS: u32 = 128;

/// The hub's rows a feed writes, and as which writer.
pub(super) type RowsSink = (Arc<WatchedRows>, Writer);

/// What the feed has for the watch.
#[derive(Debug)]
pub(super) enum ChatNews {
    /// The newest state of one chat agent.
    Shows(Box<AgentActivityV1>),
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
    /// A feed of the chat agents, which also writes each one it tells into
    /// `rows`, before its news waits for the watch.
    pub(super) fn open(
        store: Arc<SqliteDomainStore>,
        runtimes: Arc<AgentConversationRuntimeRegistry>,
        notifications: broadcast::Receiver<AgentConversationNotificationV1>,
        rows: Option<RowsSink>,
    ) -> Self {
        let latest = Arc::new(Latest::default());
        let reader = tokio::spawn(read(
            store,
            runtimes,
            notifications,
            Arc::clone(&latest),
            rows,
        ));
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
            return Some(
                shows
                    .map(Box::new)
                    .map_or(ChatNews::Left(agent_id), ChatNews::Shows),
            );
        }
        self.listed.take().map(ChatNews::Listed)
    }
}

async fn read(
    store: Arc<SqliteDomainStore>,
    runtimes: Arc<AgentConversationRuntimeRegistry>,
    notifications: broadcast::Receiver<AgentConversationNotificationV1>,
    latest: Arc<Latest>,
    rows: Option<RowsSink>,
) {
    let opened =
        ActivityFeed::open_with_cloud_turns(&store, runtimes, notifications, COALESCE).await;
    let Ok((mut feed, snapshot)) = opened else {
        return;
    };
    // It writes the rows while it reads, however it ends.
    let writes = rows.map(|(rows, writer)| {
        rows.chat_joins(writer);
        Writes { rows, writer }
    });
    let event = ActivityEvent::Snapshot(snapshot);
    if let Some(writes) = &writes {
        writes.write(&store, &event, feed.snapshot_complete()).await;
    }
    latest.add(event, feed.snapshot_complete());
    while let Ok(event) = feed.next(&store).await {
        if let Some(writes) = &writes {
            writes.write(&store, &event, feed.snapshot_complete()).await;
        }
        latest.add(event, feed.snapshot_complete());
    }
}

/// A feed writing the hub's chat rows: it stops writing them once it ends,
/// or is dropped.
struct Writes {
    rows: Arc<WatchedRows>,
    writer: Writer,
}

impl Writes {
    /// What `event` tells of the chat agents, each with the time its row was
    /// last active. A list read whole names every chat agent there is.
    async fn write(&self, store: &SqliteDomainStore, event: &ActivityEvent, complete: bool) {
        let (told, removed): (&[AgentActivityV1], &[AgentIdV1]) = match event {
            ActivityEvent::Snapshot(agents) => (agents, &[]),
            ActivityEvent::Changes { changes, removed } => (changes, removed),
        };
        for agent in told {
            let at = activity_at(store, agent).await;
            self.rows
                .chat_read(agent.agent_id.as_str(), &chat_activity(agent), at);
        }
        for agent in removed {
            self.rows.chat_left(agent.as_str());
        }
        if let ActivityEvent::Snapshot(agents) = event
            && complete
        {
            let listed: BTreeSet<String> = agents
                .iter()
                .map(|agent| agent.agent_id.as_str().to_owned())
                .collect();
            self.rows.chat_listed(&listed);
        }
    }
}

impl Drop for Writes {
    fn drop(&mut self) {
        self.rows.chat_leaves(self.writer);
    }
}

/// When `activity`'s row was last active, by its timeline's newest committed
/// rows (`row_state::chat_activity_at`). None when they cannot be read.
async fn activity_at(store: &SqliteDomainStore, activity: &AgentActivityV1) -> Option<u64> {
    let marks = store
        .agent_timeline_tail_marks(
            &activity.interaction_session_id,
            &activity.timeline_epoch,
            DATED_FROM_ROWS,
        )
        .await
        .ok()?;
    let marks: Vec<TimelineMark> = marks
        .into_iter()
        .map(|mark| TimelineMark {
            kind: mark.kind,
            state: mark.state,
            created_at_ms: mark.created_at_ms,
        })
        .collect();
    row_state::chat_activity_at(&marks)
}

/// The conversation a chat agent's reading is of.
#[derive(Clone, Debug)]
pub(super) struct Conversation {
    pub(super) interaction_session_id: AgentInteractionSessionIdV1,
    timeline_epoch: AgentTimelineEpochV1,
}

/// A chat agent's state as the attention rule reads it, with its conversation.
/// The rule is the one the hub's rows read it by (`row_state::chat_reading`),
/// which the desktop shares (`src/lib/agents/structuredAgentRuntime.ts`):
/// both name an episode alike, or a phone is told twice.
pub(super) fn reading(activity: &AgentActivityV1) -> (Reading, Conversation) {
    let conversation = Conversation {
        interaction_session_id: activity.interaction_session_id.clone(),
        timeline_epoch: activity.timeline_epoch.clone(),
    };
    (
        row_state::chat_reading(&chat_activity(activity)),
        conversation,
    )
}

/// The feed's record of a chat agent, as the hub's rule reads it.
pub(super) fn chat_activity(activity: &AgentActivityV1) -> ChatActivity {
    ChatActivity {
        interaction_session_id: activity.interaction_session_id.as_str().to_owned(),
        timeline_epoch: activity.timeline_epoch.as_str().to_owned(),
        lifecycle: match activity.lifecycle {
            ActivityLifecycle::Starting => AgentRuntimeLifecycle::Starting,
            ActivityLifecycle::Running => AgentRuntimeLifecycle::Running,
            ActivityLifecycle::Exited => AgentRuntimeLifecycle::Exited,
        },
        activity: activity.activity.to_owned(),
        attention: activity.attention.to_owned(),
        attention_id: activity.attention_id.clone(),
        attention_since_ms: activity.attention_since_ms,
        compacting_since_ms: activity.compacting_since_ms,
        turn_completed_sequence: activity.turn_completed_sequence.clone(),
        cloud_turn_unconfirmed: activity.cloud_turn_unconfirmed,
        turn_failure: activity
            .turn_failure
            .as_ref()
            .and_then(|failure| serde_json::from_value(failure.record()).ok()),
        at_limit: activity.at_limit,
    }
}

impl Conversation {
    /// Whether `episode` is no news, only history: a conversation that is
    /// resumed or filled from its provider's records gains rows of turns that
    /// ended long ago, and may start a timeline anew.
    ///
    /// So a failed turn in a timeline nothing was heard of counts while it is
    /// fresh. A failure in a known timeline stands until someone goes on,
    /// however late it is told. What cannot be read is told: one alert too
    /// many costs less than one lost. A finished turn alerts nothing by
    /// itself (#3124), so it is never due here.
    pub(super) async fn already_past(
        &self,
        store: &SqliteDomainStore,
        reading: &Reading,
        episode: &Episode,
        known: Option<&Heard>,
        now_ms: u64,
    ) -> bool {
        let new_here = known.is_none_or(|heard| heard.epoch != reading.terminal_epoch);
        let (EpisodeKind::Failure, true, Some(failure)) =
            (episode.kind, new_here, reading.attention_id.as_deref())
        else {
            return false;
        };
        let row = AgentTimelineRowKey::Item(failure);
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

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
#[path = "chat_watch_tests.rs"]
pub(super) mod tests;
