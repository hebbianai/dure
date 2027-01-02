//! What each chat-runtime Agent on this backend is doing, for the app and for
//! the Session listing row its runtime runs in (`session_chat_runtime`). A
//! terminal Agent's state comes from its Host; a chat Agent has no Host, so
//! its committed conversation plays that part. One subscription per backend
//! sends a snapshot of every chat Agent's state, then one update for each
//! Agent whose state changed. The conversation is read through the one
//! classifier (`agent_conversation_outcome`), so the app, schedules and
//! child-result delivery read a conversation the same way.
//!
//! A conversation is read again only after the conversation service
//! announced a change to it; streamed text alone is ignored, and changes that
//! arrive close together are read once. When announcements were dropped,
//! the next event is a fresh snapshot.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use dure_app::{
    AGENT_INPUT_UNCONFIRMED_ERROR_CODE, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelinePageV1, AgentTimelineStore, AgentTurnFailureCauseV1, AgentTurnFailureReasonV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_backend_client::local_stream::LocalStream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, broadcast};
use tokio::time::{Duration, Instant};

use crate::agent_conversation::{
    AgentConversationNotificationKindV1, AgentConversationNotificationV1,
};
use crate::agent_conversation_api::{
    AgentConversationRuntimeRegistry, serve_subscription, write_subscription_event,
};
use crate::agent_conversation_outcome::{
    CLOUD_TURN_ROWS, ChatRuntime, ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS,
    chat_runtime, cloud_turn_unconfirmed, latest_turn_completed, read_tail, resting_chats,
};
use crate::backend_log::event::RequestStep as Step;
use crate::chat_limits::stopped_at_limit;
use crate::request_execution::during;
use crate::structured_provider_runtime::{ProviderWork, StructuredProviderRuntimeRegistry};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub const SUBSCRIBE_OPERATION: &str = "agent_conversation.activity.subscribe";
/// The feed's form whose records say what a prompt waiting on a person
/// waits on (`wait`), which a subscriber asks for among its required
/// capabilities (#3475). Other subscribers get today's records.
pub const WAIT_CAPABILITY: &str = "agent_conversation.activity.wait.v1";
const COMPACTION_CAPABILITY: &str = "agent_conversation.activity.compaction.v1";
/// The wait form whose records also say when the open request began, or the
/// turn failed (`attentionSinceUnixMs`, #4149), asked for the same way.
pub const SINCE_CAPABILITY: &str = "agent_conversation.activity.since.v1";
/// The compaction form whose records also say why the turn failed
/// (`turnFailure`, #4550), asked for the same way.
pub const FAILURE_CAPABILITY: &str = "agent_conversation.activity.failure.v1";
/// Older clients reject unexpected keys on this feed.
const QUIET_CAPABILITY: &str = "agent_conversation.activity.quiet.v1";
/// The longest code a `wait` carries; a longer one is no code the clients
/// word.
const WAIT_CODE_BYTES: usize = 128;
/// How many of a conversation's newest rows say what it is doing: a cloud
/// turn's loss is two, committed together.
const ACTIVITY_ROWS: usize = 2;
const TOPIC: &str = "agent_conversation.activity";
const SNAPSHOT_PAGE: usize = 256;
/// Bounds the snapshot frame. An Agent past it still appears with its next
/// change.
const MAX_SNAPSHOT_AGENTS: usize = 4096;
/// Changes announced within this window are read once.
const COALESCE: Duration = Duration::from_millis(250);
/// How long after a conversation could not be read it is read again, when
/// nothing is announced meanwhile: it may wait on a person, and change no more.
const READ_AGAIN: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(5)
};

/// Whether the chat runtime is starting (a runtime change is in progress),
/// running, or closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivityLifecycle {
    Starting,
    Running,
    Exited,
}

/// Why a turn failed: Dure's reason, and what the provider reported of it
/// where its conversation holds that.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TurnFailure {
    pub(crate) reason: AgentTurnFailureReasonV1,
    pub(crate) cause: Option<AgentTurnFailureCauseV1>,
}

impl TurnFailure {
    /// The conversation's latest failure, with its cause where `page` still
    /// holds both: the cause's rows stand before it, under the same prompt.
    /// One Dure closed because nobody knows whether the agent has its prompt
    /// says so with the code of the row that tells it (#4817).
    fn read(page: &AgentTimelinePageV1) -> Option<Self> {
        let failure = page.latest_failure.as_ref()?;
        let prompt = page
            .rows
            .iter()
            .find(|row| row.item.item_id == failure.item_id)
            .and_then(|row| row.item.client_message_id.as_ref());
        let cause = prompt.and_then(|prompt| {
            let bodies = || {
                page.rows
                    .iter()
                    .filter(|row| row.item.client_message_id.as_ref() == Some(prompt))
                    .map(|row| &row.item.body)
            };
            bodies()
                .find_map(AgentTurnFailureCauseV1::read)
                .or_else(|| bodies().find_map(unconfirmed_cause))
        });
        Some(Self {
            reason: failure.reason,
            cause,
        })
    }

    /// Only plain tokens and a status: never the provider's words.
    pub(crate) fn record(&self) -> Value {
        let mut record = json!({ "reason": self.reason.as_token() });
        let Some(cause) = &self.cause else {
            return record;
        };
        if let Some(error) = cause.error.as_deref().filter(|error| wait_code(error)) {
            record["error"] = json!(error);
        }
        if let Some(status) = cause.status {
            record["status"] = json!(status);
        }
        if let Some(version) = cause
            .required_runtime_version
            .as_deref()
            .filter(|version| version_token(version))
        {
            record["requiredRuntimeVersion"] = json!(version);
        }
        record
    }
}

fn unconfirmed_cause(body: &AgentTimelineItemBodyV1) -> Option<AgentTurnFailureCauseV1> {
    matches!(body, AgentTimelineItemBodyV1::Error { code, .. }
        if code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .then(|| AgentTurnFailureCauseV1 {
        error: Some(AGENT_INPUT_UNCONFIRMED_ERROR_CODE.to_owned()),
        status: None,
        required_runtime_version: None,
    })
}

/// One chat Agent's state, in the shape of a Host's runtime state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentActivityV1 {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) interaction_session_id: AgentInteractionSessionIdV1,
    pub(crate) lifecycle: ActivityLifecycle,
    /// `working` or `waiting`.
    pub(crate) activity: &'static str,
    pub(crate) attention: &'static str,
    /// What the attention waits on: the open request a person must answer,
    /// or the failed turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) attention_id: Option<String>,
    /// When the open request `attention_id` names began, or the turn it names
    /// failed (#4550), in Unix milliseconds. The feed sends it only in its
    /// since form, as it does `reason_code` in its wait form.
    #[serde(skip)]
    pub(crate) attention_since_ms: Option<u64>,
    /// Start on the computer running the agent. The backend omits it after
    /// 45 minutes even if compaction continues. Readers clamp elapsed time
    /// at zero and never order by this observation.
    #[serde(skip)]
    pub(crate) compacting_since_ms: Option<u64>,
    /// A live driver reports a quiet foreground shell independently of the journal.
    #[serde(skip)]
    pub(crate) quiet_since_ms: Option<u64>,
    /// Until when a failed turn is no error, because Dure repairs it (#4529).
    /// Nothing is announced then, so the feed reads the conversation again.
    #[serde(skip)]
    pub(crate) held_until_ms: Option<u64>,
    /// Why the turn `attention_id` names failed. The feed sends it only in
    /// its failure form.
    #[serde(skip)]
    pub(crate) turn_failure: Option<TurnFailure>,
    pub(crate) timeline_epoch: AgentTimelineEpochV1,
    /// The row of the newest finished turn, as a decimal; `0` before the
    /// first. It grows exactly when a turn finishes.
    pub(crate) turn_completed_sequence: String,
    /// Whether work its provider started, such as a shell or a subagent,
    /// still runs after the turn ended, once a reader asked the provider
    /// ([`Self::add_background_work`]). The conversation alone can't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) background_work: Option<bool>,
    /// The runtime's code for the own login its runtime could not be
    /// reattached on, or for the refusal only a person can start it again
    /// after, beside the error that is (#2662;
    /// `ConversationActivity::waiting_on_person`). The feed sends it only in
    /// its wait form ([`record`]): the app's reader of this record, in every
    /// release before that form, refuses a record with a field it doesn't
    /// know (`parseDureAgentActivityV1`). A Session listing names a login's
    /// beside the row's state (`session_chat_runtime`).
    #[serde(skip)]
    pub(crate) reason_code: Option<String>,
    /// The check of the account's folder that login failed, if one did,
    /// which a Session listing names beside its code. The feed sends it as
    /// it does the code.
    #[serde(skip)]
    pub(crate) reason_check: Option<&'static str>,
    /// What the person `reason_code` waits on must do, by its name
    /// ([`crate::runtime_login_failures::WaitsFor::as_str`]): only what a reader is told, so a wait that
    /// changes nothing else announces nothing.
    #[serde(skip)]
    pub(crate) wait_kind: Option<&'static str>,
    /// Whether Dure doesn't know how the Agent's last turn in a cloud ended
    /// (`cloud_turn_unconfirmed`, #4607), where the reader asked for it
    /// ([`ActivityFeed::open_with_cloud_turns`]), also once the Agent ended.
    /// Only the phone hub's feed does: the app reads the same from the
    /// conversation itself.
    #[serde(skip)]
    pub(crate) cloud_turn_unconfirmed: bool,
    /// Whether a usage or rate limit stopped the Agent's last turn (#4724).
    /// Read for the phone hub's feed alone; never sent over the socket.
    #[serde(skip)]
    pub(crate) at_limit: bool,
}

impl AgentActivityV1 {
    /// Adds what its provider reports about work it started that still runs
    /// after the turn ended, in a Host's shape: such work keeps the Agent
    /// `working`, so a reader that doesn't know the field takes it for busy
    /// (#2723). Only a turn that ended with nothing to answer can leave such
    /// work, as a Host allows it only at a ready prompt, so no provider is
    /// asked otherwise. The field stays absent then, and when the provider
    /// doesn't report it, can't say or hasn't answered by `deadline`. A
    /// provider that runs a turn the conversation records a moment later
    /// makes the Agent `working` with the field absent, as in any turn
    /// (#2836).
    pub(crate) async fn add_background_work(
        &mut self,
        runtimes: &Arc<StructuredProviderRuntimeRegistry>,
        binding: &AgentInteractionBindingV1,
        deadline: Instant,
    ) {
        if self.lifecycle != ActivityLifecycle::Running
            || self.activity != "waiting"
            || self.attention != ConversationAttention::None.as_str()
        {
            return;
        }
        match runtimes.source_work(binding, deadline).await.ok().flatten() {
            Some(ProviderWork::Turn) => self.activity = "working",
            Some(ProviderWork::Background) => {
                self.activity = "working";
                self.background_work = Some(true);
            }
            Some(ProviderWork::Idle) => self.background_work = Some(false),
            None => {}
        }
    }
}

/// What a subscriber is sent after its snapshot.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ActivityEvent {
    /// Announcements were dropped: every chat Agent's state again.
    Snapshot(Vec<AgentActivityV1>),
    /// The Agents whose state changed, and those no longer on the chat
    /// runtime.
    Changes {
        changes: Vec<AgentActivityV1>,
        removed: Vec<AgentIdV1>,
    },
}

/// One subscriber's view: what it was last sent, so an announcement that
/// changes nothing it shows sends nothing.
pub(crate) struct ActivityFeed {
    notifications: broadcast::Receiver<AgentConversationNotificationV1>,
    /// What runtime recovery keeps of each conversation's own login, or of
    /// a runtime only a person can start again.
    runtimes: Arc<AgentConversationRuntimeRegistry>,
    agents: BTreeMap<AgentInteractionSessionIdV1, AgentIdV1>,
    sent: BTreeMap<AgentIdV1, AgentActivityV1>,
    /// The last snapshot holds every chat Agent.
    complete: bool,
    /// The conversations that could not be read as they changed.
    unread: BTreeSet<AgentInteractionSessionIdV1>,
    coalesce: Duration,
    /// Whether it reads the Agents' cloud turns
    /// ([`AgentActivityV1::cloud_turn_unconfirmed`]).
    cloud_turns: bool,
}

impl ActivityFeed {
    /// Subscribes before the first read, so no change between the snapshot
    /// and the first update is missed.
    pub(crate) async fn open(
        state: &ServiceState,
    ) -> Result<(Self, Vec<AgentActivityV1>), BackendDispatchError> {
        let notifications = state.agent_conversations.state_notifications();
        let runtimes = Arc::clone(&state.agent_conversation_runtimes);
        Self::open_with(&state.store, runtimes, notifications, COALESCE).await
    }

    /// [`Self::open`] with the store and the runtime registry alone, reading
    /// the changes announced within `coalesce` once.
    pub(crate) async fn open_with(
        store: &SqliteDomainStore,
        runtimes: Arc<AgentConversationRuntimeRegistry>,
        notifications: broadcast::Receiver<AgentConversationNotificationV1>,
        coalesce: Duration,
    ) -> Result<(Self, Vec<AgentActivityV1>), BackendDispatchError> {
        Self::opened(store, runtimes, notifications, coalesce, false).await
    }

    /// [`Self::open_with`], also reading whether each Agent's last turn in a
    /// cloud is unconfirmed.
    pub(crate) async fn open_with_cloud_turns(
        store: &SqliteDomainStore,
        runtimes: Arc<AgentConversationRuntimeRegistry>,
        notifications: broadcast::Receiver<AgentConversationNotificationV1>,
        coalesce: Duration,
    ) -> Result<(Self, Vec<AgentActivityV1>), BackendDispatchError> {
        Self::opened(store, runtimes, notifications, coalesce, true).await
    }

    async fn opened(
        store: &SqliteDomainStore,
        runtimes: Arc<AgentConversationRuntimeRegistry>,
        notifications: broadcast::Receiver<AgentConversationNotificationV1>,
        coalesce: Duration,
        cloud_turns: bool,
    ) -> Result<(Self, Vec<AgentActivityV1>), BackendDispatchError> {
        let mut feed = Self {
            notifications,
            runtimes,
            agents: BTreeMap::new(),
            sent: BTreeMap::new(),
            complete: false,
            unread: BTreeSet::new(),
            coalesce,
            cloud_turns,
        };
        let snapshot = feed.snapshot(store).await?;
        Ok((feed, snapshot))
    }

    /// Whether the last snapshot holds every chat Agent: none was left out
    /// because it could not be read, or past the bound.
    pub(crate) fn snapshot_complete(&self) -> bool {
        self.complete
    }

    async fn snapshot(
        &mut self,
        store: &SqliteDomainStore,
    ) -> Result<Vec<AgentActivityV1>, BackendDispatchError> {
        let _reading = store.reading_agent_list();
        self.agents.clear();
        self.sent.clear();
        self.unread.clear();
        self.complete = true;
        let mut after = None;
        'pages: loop {
            let page = during(
                Step::ActivityPage,
                store.agent_interactions(after.as_ref(), SNAPSHOT_PAGE),
            )
            .await
            .map_err(|_| BackendDispatchError::from("agent_activity_unavailable"))?;
            let mut rests = during(Step::ActivityRests, resting_chats(store, &page)).await;
            for binding in &page {
                if self.agents.len() >= MAX_SNAPSHOT_AGENTS {
                    self.complete = false;
                    break 'pages;
                }
                self.agents.insert(
                    binding.interaction_session_id.clone(),
                    binding.agent_id.clone(),
                );
                // An Agent that cannot be read now is left out, as if
                // unobserved, and read again soon.
                match self
                    .observe(store, &binding.agent_id, rests.remove(&binding.agent_id))
                    .await
                {
                    Ok(Some(activity)) => {
                        self.sent.insert(binding.agent_id.clone(), activity);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.complete = false;
                        self.unread.insert(binding.interaction_session_id.clone());
                    }
                }
            }
            if page.len() < SNAPSHOT_PAGE {
                break;
            }
            after = page
                .last()
                .map(|binding| binding.interaction_session_id.clone());
        }
        Ok(self.sent.values().cloned().collect())
    }

    /// Waits for the next change a subscriber is shown. `Err` once the
    /// conversation service is gone or a snapshot cannot be read.
    pub(crate) async fn next(
        &mut self,
        store: &SqliteDomainStore,
    ) -> Result<ActivityEvent, BackendDispatchError> {
        loop {
            let mut changed = BTreeSet::new();
            let mut lagged = false;
            // Only a visible compaction needs a deadline. Expire lost
            // ends once, without asking any provider for a status update.
            let now = unix_ms();
            let expiry = compaction_delay(self.sent.values(), now);
            if expiry == Some(Duration::ZERO) {
                let mut changes = Vec::new();
                for agent in self.sent.values_mut() {
                    if agent
                        .compacting_since_ms
                        .is_some_and(|since| now.saturating_sub(since) >= MAX_COMPACTION_MS)
                    {
                        agent.compacting_since_ms = None;
                        changes.push(agent.clone());
                    }
                }
                return Ok(ActivityEvent::Changes {
                    changes,
                    removed: vec![],
                });
            }
            let retry = (!self.unread.is_empty()).then_some(READ_AGAIN);
            // One that could not be read when its hold ended waits as the others do.
            let held = self
                .sent
                .values()
                .filter(|agent| !self.unread.contains(&agent.interaction_session_id))
                .filter_map(|agent| agent.held_until_ms);
            let settles = held
                .min()
                .map(|until| Duration::from_millis(until.saturating_sub(now)));
            let waits = expiry.into_iter().chain(retry).chain(settles);
            let announced = if let Some(delay) = waits.min() {
                tokio::time::timeout(delay, self.notifications.recv())
                    .await
                    .ok()
            } else {
                Some(self.notifications.recv().await)
            };
            match announced {
                Some(Ok(notification)) => absorb(&mut changed, notification),
                Some(Err(broadcast::error::RecvError::Lagged(_))) => lagged = true,
                Some(Err(broadcast::error::RecvError::Closed)) => {
                    return Err(BackendDispatchError::from("agent_activity_closed"));
                }
                None => {}
            }
            // Taken as they come: a fast stream of text would fill the channel.
            let until = Instant::now() + self.coalesce;
            loop {
                match tokio::time::timeout_at(until, self.notifications.recv()).await {
                    Ok(Ok(notification)) => absorb(&mut changed, notification),
                    Ok(Err(broadcast::error::RecvError::Lagged(_))) => lagged = true,
                    Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => break,
                }
            }
            if lagged {
                return Ok(ActivityEvent::Snapshot(self.snapshot(store).await?));
            }
            changed.append(&mut self.unread);
            let now = unix_ms();
            changed.extend(
                self.sent
                    .values()
                    .filter(|agent| agent.held_until_ms.is_some_and(|until| until <= now))
                    .map(|agent| agent.interaction_session_id.clone()),
            );
            let mut changes = Vec::new();
            let mut removed = Vec::new();
            for interaction_session_id in changed {
                let agent_id = match self.agent_of(store, &interaction_session_id).await {
                    Ok(Some(agent_id)) => agent_id,
                    Ok(None) => continue,
                    Err(_) => {
                        self.unread.insert(interaction_session_id);
                        continue;
                    }
                };
                match self.observe(store, &agent_id, None).await {
                    Ok(Some(activity)) => {
                        if self.sent.get(&agent_id) != Some(&activity) {
                            self.sent.insert(agent_id, activity.clone());
                            changes.push(activity);
                        }
                    }
                    Ok(None) => {
                        if self.sent.remove(&agent_id).is_some() {
                            removed.push(agent_id);
                        }
                    }
                    Err(_) => {
                        self.unread.insert(interaction_session_id);
                    }
                }
            }
            if !changes.is_empty() || !removed.is_empty() {
                return Ok(ActivityEvent::Changes { changes, removed });
            }
        }
    }

    async fn observe(
        &self,
        store: &SqliteDomainStore,
        agent_id: &AgentIdV1,
        rest: Option<ChatRuntime>,
    ) -> Result<Option<AgentActivityV1>, String> {
        observe_runtime(
            store,
            &self.runtimes,
            agent_id,
            self.cloud_turns,
            rest,
            |_| {},
        )
        .await
    }

    async fn agent_of(
        &mut self,
        store: &SqliteDomainStore,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Option<AgentIdV1>, dure_app::DomainStoreErrorV1> {
        if let Some(agent_id) = self.agents.get(interaction_session_id) {
            return Ok(Some(agent_id.clone()));
        }
        let Some(binding) = store.agent_interaction(interaction_session_id).await? else {
            return Ok(None);
        };
        self.agents
            .insert(interaction_session_id.clone(), binding.agent_id.clone());
        Ok(Some(binding.agent_id))
    }

    /// As if the read of this conversation's last change had failed.
    #[cfg(test)]
    pub(crate) fn fail_to_read(&mut self, session: &AgentInteractionSessionIdV1) {
        if let Some(agent_id) = self.agents.get(session) {
            self.sent.remove(agent_id);
        }
        self.unread.insert(session.clone());
    }
}

/// Streamed text belongs to the running turn and changes no state.
fn absorb(
    changed: &mut BTreeSet<AgentInteractionSessionIdV1>,
    notification: AgentConversationNotificationV1,
) {
    if !notification
        .kinds
        .iter()
        .all(|kind| *kind == AgentConversationNotificationKindV1::LiveText)
    {
        changed.insert(notification.interaction_session_id);
    }
}

/// The Agent's state while it is on the chat runtime; `None` while it runs on
/// a terminal, whose Host reports it. The runtime projection says whether the
/// runtime runs, is changing or was stopped; the conversation says what it
/// is doing. Observation takes no Agent lock, so it never waits behind a
/// long operation: every runtime commit announces itself, and the next read
/// sees it. What runtime recovery keeps of the conversation's own login, or
/// of a runtime only a person can start again (`runtimes`), is announced
/// the same way.
#[cfg(test)]
pub(crate) async fn observe(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentActivityV1>, String> {
    observe_with(store, runtimes, agent_id, false, |_| {}).await
}

/// Read activity, including unconfirmed cloud turns when requested.
/// A listing can inspect the same committed page without adding its queue
/// evidence to the activity feed or reading the conversation again.
pub(crate) async fn observe_with(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    agent_id: &AgentIdV1,
    cloud_turns: bool,
    inspect: impl FnOnce(&AgentTimelinePageV1),
) -> Result<Option<AgentActivityV1>, String> {
    observe_runtime(store, runtimes, agent_id, cloud_turns, None, inspect).await
}

async fn observe_runtime(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    agent_id: &AgentIdV1,
    cloud_turns: bool,
    rest: Option<ChatRuntime>,
    inspect: impl FnOnce(&AgentTimelinePageV1),
) -> Result<Option<AgentActivityV1>, String> {
    let runtime = match rest {
        Some(rest) => Some(rest),
        None => during(Step::RuntimeSnapshot, chat_runtime(store, agent_id)).await?,
    };
    if !matches!(runtime, Some(ChatRuntime::Running(_))) {
        let rests = runtime.as_ref().is_some_and(ChatRuntime::rests_at_limit);
        runtimes.note_limit_stop(agent_id, rests);
    }
    let (lifecycle, binding) = match runtime {
        Some(ChatRuntime::Running(binding)) => (ActivityLifecycle::Running, binding),
        Some(ChatRuntime::Changing(binding)) => (ActivityLifecycle::Starting, binding),
        Some(
            ChatRuntime::RepairRequired(binding)
            | ChatRuntime::Stopped(binding)
            | ChatRuntime::Dormant { binding, .. },
        ) => (ActivityLifecycle::Exited, binding),
        None => return Ok(None),
    };
    activity(store, runtimes, lifecycle, binding, cloud_turns, inspect)
        .await
        .map(Some)
}

const MAX_COMPACTION_MS: u64 = 45 * 60_000;

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn compaction_delay<'a>(
    agents: impl Iterator<Item = &'a AgentActivityV1>,
    now: u64,
) -> Option<Duration> {
    let since = agents.filter_map(|a| a.compacting_since_ms).min()?;
    Some(Duration::from_millis(
        MAX_COMPACTION_MS.saturating_sub(now.saturating_sub(since)),
    ))
}

async fn activity(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    lifecycle: ActivityLifecycle,
    binding: AgentInteractionBindingV1,
    cloud_turns: bool,
    inspect: impl FnOnce(&AgentTimelinePageV1),
) -> Result<AgentActivityV1, String> {
    let unavailable = |_| "agent_activity_unavailable".to_string();
    // The one reading a conversation in a cloud needs more rows for. A start
    // that can't be read now is no word that it runs here: as with any other
    // read, what was told before stands, and it is read again soon.
    let in_cloud = cloud_turns
        && store
            .agent_runs_in_cloud(&binding.agent_id)
            .await
            .map_err(unavailable)?;
    let mut unconfirmed = false;
    let mut at_limit = false;
    let mut attention_since_ms = None;
    let mut held_until_ms = None;
    let mut turn_failure = None;
    let (working, attention, attention_id, wait) = if lifecycle == ActivityLifecycle::Running {
        let limit = if in_cloud {
            CLOUD_TURN_ROWS
        } else {
            ACTIVITY_ROWS
        };
        let mut page = during(Step::ActivityTail, read_tail(store, &binding, limit))
            .await
            .map_err(unavailable)?
            .ok_or_else(|| "agent_activity_binding_changed".to_string())?;
        inspect(&page);
        let limited = stopped_at_limit(&page);
        runtimes.note_limit_stop(&binding.agent_id, limited);
        if in_cloud {
            unconfirmed = cloud_turn_unconfirmed(&page, true);
            let older = page.rows.len().saturating_sub(ACTIVITY_ROWS);
            page.rows.drain(..older);
        }
        let outcome = ConversationOutcome::read(&page, runtimes);
        at_limit = limited
            && outcome.activity.attention == ConversationAttention::Error
            && outcome.activity.person_wait.is_none();
        if !outcome.activity.working && outcome.activity.attention == ConversationAttention::None {
            held_until_ms = page
                .latest_failure
                .as_ref()
                .and_then(|failure| failure.held_until_ms)
                .and_then(|until| u64::try_from(until).ok());
        }
        let attention_id = match (outcome.activity.attention, &outcome.activity.person_wait) {
            (ConversationAttention::Error, Some(wait)) => Some(wait.attention_id.clone()),
            (ConversationAttention::Error, None) => {
                // Its cause may stand behind a queued message or a restart.
                turn_failure = during(
                    Step::ActivityFailure,
                    read_tail(store, &binding, OUTCOME_TAIL_ROWS),
                )
                .await
                .map_err(unavailable)?
                .as_ref()
                .and_then(TurnFailure::read);
                attention_since_ms = page
                    .latest_failure
                    .as_ref()
                    .and_then(|failure| u64::try_from(failure.created_at_ms).ok());
                outcome
                    .latest_failure
                    .map(|failure| failure.as_str().to_owned())
            }
            _ => {
                attention_since_ms = page
                    .pending_requests
                    .iter()
                    .find(|open| Some(&open.request.request_id) == outcome.attention_id.as_ref())
                    .and_then(|open| u64::try_from(open.request.created_at_ms).ok());
                outcome.attention_id.map(|id| id.as_str().to_owned())
            }
        };
        (
            outcome.activity.working,
            outcome.activity.attention,
            attention_id,
            outcome.activity.person_wait,
        )
    } else {
        if in_cloud {
            unconfirmed = ended_cloud_turn_unconfirmed(store, &binding)
                .await
                .map_err(unavailable)?;
        }
        (false, ConversationAttention::None, None, None)
    };
    let reason_check = wait.as_ref().and_then(|wait| wait.check);
    let wait_kind = wait.as_ref().map(|wait| wait.waits_for.as_str());
    // `0` before the first finished turn, as a Host's count starts.
    let completed = during(
        Step::ActivityCompletedTurn,
        latest_turn_completed(store, &binding),
    )
    .await
    .map_err(unavailable)?
    .unwrap_or(0);
    let foreground = working && attention == ConversationAttention::None;
    let commands = foreground
        .then(|| runtimes.for_stop(&binding).ok())
        .flatten();
    let compacting_since_ms = commands
        .as_ref()
        .and_then(|commands| commands.compacting_since_ms())
        .filter(|since| unix_ms().saturating_sub(*since) < MAX_COMPACTION_MS);
    let quiet_since_ms = commands
        .filter(|_| compacting_since_ms.is_none())
        .and_then(|commands| commands.quiet_since_ms());
    Ok(AgentActivityV1 {
        agent_id: binding.agent_id,
        interaction_session_id: binding.interaction_session_id,
        lifecycle,
        // A turn that waits on a person is waiting, as a Host reports it.
        activity: if foreground { "working" } else { "waiting" },
        attention: attention.as_str(),
        attention_id,
        compacting_since_ms,
        quiet_since_ms,
        held_until_ms,
        attention_since_ms,
        turn_failure,
        timeline_epoch: binding.timeline_epoch,
        turn_completed_sequence: completed.to_string(),
        background_work: None,
        reason_code: wait.map(|wait| wait.reason_code),
        reason_check,
        wait_kind,
        cloud_turn_unconfirmed: unconfirmed,
        at_limit,
    })
}

/// Whether the last cloud turn of an Agent that no runtime runs is
/// unconfirmed. Read from the conversation as it is bound now, as the desktop
/// reads it: what ended the Agent may have moved it to another runtime.
pub(crate) async fn ended_cloud_turn_unconfirmed(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, dure_app::DomainStoreErrorV1> {
    let Some(bound) = store
        .agent_interaction(&binding.interaction_session_id)
        .await?
    else {
        return Ok(false);
    };
    Ok(read_tail(store, &bound, CLOUD_TURN_ROWS)
        .await?
        .is_some_and(|page| cloud_turn_unconfirmed(&page, true)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeBodyV1 {
    schema_version: u16,
}

/// What a subscriber's records may say, each form with all of the one
/// before: an app refuses a record with a field it didn't ask for.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Form {
    Plain,
    Wait,
    Since,
    Compaction,
    Failure,
    Quiet,
}

impl Form {
    fn asked(required: &[String]) -> Self {
        let asks = |form| required.iter().any(|capability| capability == form);
        if asks(QUIET_CAPABILITY) {
            Self::Quiet
        } else if asks(FAILURE_CAPABILITY) {
            Self::Failure
        } else if asks(COMPACTION_CAPABILITY) {
            Self::Compaction
        } else if asks(SINCE_CAPABILITY) {
            Self::Since
        } else if asks(WAIT_CAPABILITY) {
            Self::Wait
        } else {
            Self::Plain
        }
    }
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    let form = Form::asked(&request.expected.required_capabilities);
    serve_subscription(
        state,
        reader,
        request,
        |state, body| async move {
            match serde_json::from_value::<SubscribeBodyV1>(body) {
                Ok(body) if body.schema_version == 1 => {}
                _ => {
                    return Err(BackendDispatchError::terminal(
                        "agent_activity_request_invalid",
                    ));
                }
            }
            let (feed, snapshot) = ActivityFeed::open(&state).await?;
            Ok((
                json!({ "schemaVersion": 1, "agents": records(&snapshot, form) }),
                feed,
            ))
        },
        move |state, stream_to, request_id, feed, permit| {
            stream(state, stream_to, request_id, feed, form, permit)
        },
    )
    .await
}

async fn stream(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    mut feed: ActivityFeed,
    form: Form,
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let event = tokio::select! {
            read = reader.read_u8() => {
                let _ = read;
                return Ok(());
            }
            event = feed.next(&state.store) => event,
        };
        // The subscriber reconnects for a fresh snapshot.
        let Ok(event) = event else {
            return Ok(());
        };
        write_subscription_event(&mut writer, &state, event_body(&request_id, event, form)).await?;
    }
}

fn event_body(request_id: &str, event: ActivityEvent, form: Form) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "topic": TOPIC,
        "subscriptionRequestId": request_id,
    });
    match event {
        ActivityEvent::Snapshot(agents) => body["agents"] = records(&agents, form),
        ActivityEvent::Changes { changes, removed } => {
            body["changes"] = records(&changes, form);
            body["removed"] = json!(removed);
        }
    }
    body
}

fn records(agents: &[AgentActivityV1], form: Form) -> Value {
    Value::Array(agents.iter().map(|agent| record(agent, form)).collect())
}

/// One Agent's record. From the wait form on, a prompt that waits on a
/// person also says what on (#3475): its kind (`login`, `resume` or
/// `person`), the runtime's code and the check of the account's folder that
/// failed, if one did. A record without it waits on nobody, so a reader
/// drops the wait it had. A code that isn't a plain token is left out, and
/// the kind still says the prompt waits. The since form also says when the
/// open request began (#4149), or the turn failed (#4550); the failure form
/// says why it did.
fn record(agent: &AgentActivityV1, form: Form) -> Value {
    let mut record = json!(agent);
    if form >= Form::Failure
        && let Some(failure) = &agent.turn_failure
    {
        record["turnFailure"] = failure.record();
    }
    if form >= Form::Quiet
        && let Some(since) = agent.quiet_since_ms
    {
        record["quietSinceUnixMs"] = json!(since);
    }
    if form >= Form::Compaction
        && let Some(since) = agent.compacting_since_ms
    {
        record["compactingSinceUnixMs"] = json!(since);
    }
    if form >= Form::Since
        && let Some(since) = agent.attention_since_ms
    {
        record["attentionSinceUnixMs"] = json!(since);
    }
    if form >= Form::Wait
        && let Some(kind) = agent.wait_kind
    {
        let mut waiting = json!({ "kind": kind });
        if let Some(code) = agent.reason_code.as_deref().filter(|code| wait_code(code)) {
            waiting["code"] = json!(code);
        }
        if let Some(check) = agent.reason_check {
            waiting["check"] = json!(check);
        }
        record["wait"] = waiting;
    }
    record
}

fn version_token(version: &str) -> bool {
    (1..=64).contains(&version.len())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
}

fn wait_code(code: &str) -> bool {
    (1..=WAIT_CODE_BYTES).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_name_their_topic_and_carry_either_a_snapshot_or_changes() {
        let activity = AgentActivityV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: "approval_required",
            attention_id: Some("permission-1".into()),
            attention_since_ms: Some(1),
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            turn_failure: None,
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "0".into(),
            background_work: None,
            reason_code: None,
            reason_check: None,
            wait_kind: None,
            cloud_turn_unconfirmed: false,
            at_limit: false,
        };
        assert_eq!(
            event_body(
                "request-1",
                ActivityEvent::Snapshot(vec![activity.clone()]),
                Form::Plain,
            ),
            json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.activity",
                "subscriptionRequestId": "request-1",
                "agents": [{
                    "agentId": "agent-1",
                    "interactionSessionId": "interaction-1",
                    "lifecycle": "running",
                    "activity": "waiting",
                    "attention": "approval_required",
                    "attentionId": "permission-1",
                    "timelineEpoch": "timeline-1",
                    "turnCompletedSequence": "0",
                }],
            })
        );
        let changes = event_body(
            "request-1",
            ActivityEvent::Changes {
                changes: Vec::new(),
                removed: vec![AgentIdV1::new("agent-2").unwrap()],
            },
            Form::Plain,
        );
        assert_eq!(changes["changes"], json!([]));
        assert_eq!(changes["removed"], json!(["agent-2"]));
        assert!(changes.get("agents").is_none());
    }

    /// The app's reader of the feed, in every release so far, refuses a
    /// record with a field it doesn't know (`parseDureAgentActivityV1`), so
    /// the feed leaves out the code of a login that failed (#2662) unless
    /// its subscriber asked for the wait form. The Chat still reads as
    /// waiting on an error, which every app shows.
    #[test]
    fn the_feed_sends_only_fields_every_app_reads() {
        let activity = AgentActivityV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: "error",
            attention_id: Some("login:managed_provider_credential_stale:message-1".into()),
            attention_since_ms: None,
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            turn_failure: None,
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "3".into(),
            background_work: None,
            reason_code: Some("managed_provider_credential_stale".into()),
            reason_check: None,
            wait_kind: Some("login"),
            cloud_turn_unconfirmed: false,
            at_limit: false,
        };
        let body = event_body(
            "request-1",
            ActivityEvent::Changes {
                changes: vec![activity],
                removed: Vec::new(),
            },
            Form::Plain,
        );
        let record = body["changes"][0].as_object().unwrap();
        let read = BTreeSet::from([
            "agentId",
            "interactionSessionId",
            "lifecycle",
            "activity",
            "attention",
            "attentionId",
            "timelineEpoch",
            "turnCompletedSequence",
        ]);
        assert!(
            record.keys().all(|key| read.contains(key.as_str())),
            "{record:?}"
        );
        assert_eq!(record["activity"], "waiting");
        assert_eq!(record["attention"], "error");
    }

    /// A subscriber that asked for the wait form is told what a prompt
    /// waiting on a person waits on, in closed, token-checked values only
    /// (#3475).
    #[test]
    fn the_wait_form_names_what_a_prompt_waits_on() {
        let waiting = |code: &str, check, wait_kind| AgentActivityV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: "error",
            attention_id: Some(format!("wait:{code}:message-1")),
            attention_since_ms: None,
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            turn_failure: None,
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "3".into(),
            background_work: None,
            reason_code: Some(code.into()),
            reason_check: check,
            wait_kind,
            cloud_turn_unconfirmed: false,
            at_limit: false,
        };
        let sent = |agent: AgentActivityV1| {
            event_body(
                "request-1",
                ActivityEvent::Snapshot(vec![agent]),
                Form::Wait,
            )["agents"][0]
                .get("wait")
                .cloned()
        };
        assert_eq!(
            sent(waiting(
                "managed_provider_credential_unavailable",
                Some("provider_account_login_untrusted"),
                Some("login"),
            )),
            Some(json!({
                "kind": "login",
                "code": "managed_provider_credential_unavailable",
                "check": "provider_account_login_untrusted",
            }))
        );
        assert_eq!(
            sent(waiting(
                "managed_provider_stop_failed",
                None,
                Some("resume")
            )),
            Some(json!({ "kind": "resume", "code": "managed_provider_stop_failed" }))
        );
        assert_eq!(
            sent(waiting(
                "claude_conversation_host_attach_failed",
                None,
                Some("person"),
            )),
            Some(json!({ "kind": "person", "code": "claude_conversation_host_attach_failed" }))
        );
        // A code that isn't a plain token is left out: the prompt still
        // waits. An error that waits on nobody, such as a failed turn, sends
        // no wait.
        for code in [
            "Bad Code",
            "code:with:colons",
            &"x".repeat(WAIT_CODE_BYTES + 1),
        ] {
            assert_eq!(
                sent(waiting(code, None, Some("resume"))),
                Some(json!({ "kind": "resume" })),
                "{code}"
            );
        }
        assert_eq!(sent(waiting("turn_failed", None, None)), None);
        // Without the form, nothing of it is sent.
        let plain = event_body(
            "request-1",
            ActivityEvent::Snapshot(vec![waiting(
                "managed_provider_stop_failed",
                None,
                Some("resume"),
            )]),
            Form::Plain,
        );
        assert!(plain["agents"][0].get("wait").is_none(), "{plain}");
        // Changes carry it as a snapshot does.
        let changed = event_body(
            "request-1",
            ActivityEvent::Changes {
                changes: vec![waiting(
                    "managed_provider_stop_failed",
                    None,
                    Some("resume"),
                )],
                removed: Vec::new(),
            },
            Form::Wait,
        );
        assert_eq!(
            changed["changes"][0]["wait"],
            json!({ "kind": "resume", "code": "managed_provider_stop_failed" })
        );
    }

    /// A subscriber that asked for the since form is told when an open
    /// request began, and all of the wait form; one that asked for less is
    /// not (#4149).
    #[test]
    fn the_since_form_says_when_a_request_began() {
        let asking = AgentActivityV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: "approval_required",
            attention_id: Some("permission-1".into()),
            attention_since_ms: Some(1_700_000_000_000),
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            turn_failure: None,
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "0".into(),
            background_work: None,
            reason_code: Some("managed_provider_stop_failed".into()),
            reason_check: None,
            wait_kind: Some("resume"),
            // The app reads this from the conversation: no form sends it.
            cloud_turn_unconfirmed: true,
            at_limit: true,
        };
        let form = |capabilities: &[&str]| {
            Form::asked(&capabilities.iter().map(|&it| it.into()).collect::<Vec<_>>())
        };
        let asked = record(
            &asking,
            form(&["agent_conversation.activity.v1", SINCE_CAPABILITY]),
        );
        assert_eq!(asked["attentionSinceUnixMs"], json!(1_700_000_000_000_u64));
        assert_eq!(asked["wait"]["kind"], "resume");
        assert!(!asked.to_string().contains("nconfirmed"), "{asked}");
        for less in [form(&[WAIT_CAPABILITY]), form(&[])] {
            let told = record(&asking, less);
            assert!(told.get("attentionSinceUnixMs").is_none(), "{told}");
        }
        let working = AgentActivityV1 {
            activity: "working",
            attention: "none",
            attention_id: None,
            attention_since_ms: None,
            compacting_since_ms: Some(1234),
            held_until_ms: None,
            ..asking.clone()
        };
        assert_eq!(
            record(
                &working,
                form(&["agent_conversation.activity.compaction.v1"])
            )["compactingSinceUnixMs"],
            1234
        );
        assert!(
            record(&working, Form::Since)
                .get("compactingSinceUnixMs")
                .is_none()
        );
        assert_eq!(
            compaction_delay([&working].into_iter(), 1234),
            Some(Duration::from_secs(45 * 60))
        );
        let ordinary = AgentActivityV1 {
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            ..working.clone()
        };
        let quiet = AgentActivityV1 {
            quiet_since_ms: Some(4567),
            ..ordinary.clone()
        };
        assert_eq!(
            record(&quiet, form(&[QUIET_CAPABILITY]))["quietSinceUnixMs"],
            4567
        );
        assert_eq!(
            record(&quiet, Form::Failure),
            record(&ordinary, Form::Failure)
        );
        assert_eq!(compaction_delay([&ordinary].into_iter(), 1234), None);
        let settled = AgentActivityV1 {
            attention_since_ms: None,
            compacting_since_ms: None,
            quiet_since_ms: None,
            held_until_ms: None,
            ..asking
        };
        let told = record(&settled, Form::Since);
        assert!(told.get("attentionSinceUnixMs").is_none(), "{told}");
        // Only plain tokens of a failure's cause leave the backend (#4550).
        let failed = AgentActivityV1 {
            turn_failure: Some(TurnFailure {
                reason: AgentTurnFailureReasonV1::ProviderError,
                cause: Some(AgentTurnFailureCauseV1 {
                    error: Some("See /private/path".into()),
                    status: Some(400),
                    required_runtime_version: Some("2.1.400".into()),
                }),
            }),
            ..settled
        };
        assert_eq!(
            record(&failed, form(&[FAILURE_CAPABILITY]))["turnFailure"],
            json!({
                "reason": "provider_error",
                "status": 400,
                "requiredRuntimeVersion": "2.1.400",
            })
        );
        assert!(
            record(&failed, Form::Compaction)
                .get("turnFailure")
                .is_none()
        );
    }

    #[test]
    fn only_committed_changes_are_read_again() {
        let mut changed = BTreeSet::new();
        let session = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
        let notification = |kinds| AgentConversationNotificationV1 {
            interaction_session_id: session.clone(),
            timeline_cursor: dure_app::AgentTimelineCursorV1 {
                epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
                sequence: 1,
            },
            kinds,
        };
        absorb(
            &mut changed,
            notification(vec![AgentConversationNotificationKindV1::LiveText]),
        );
        assert!(changed.is_empty());
        absorb(
            &mut changed,
            notification(vec![
                AgentConversationNotificationKindV1::LiveText,
                AgentConversationNotificationKindV1::PendingRequests,
            ]),
        );
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), vec![session]);
    }
}
