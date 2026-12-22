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
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentTimelineEpochV1,
    AgentTimelineStore,
};
use dure_app_sqlite::SqliteDomainStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{OwnedSemaphorePermit, broadcast};
use tokio::time::{Duration, Instant};

use crate::agent_conversation::{
    AgentConversationNotificationKindV1, AgentConversationNotificationV1,
};
use crate::agent_conversation_api::{
    AgentConversationRuntimeRegistry, serve_subscription, write_subscription_event,
};
use crate::agent_conversation_outcome::{
    ChatRuntime, ConversationAttention, ConversationOutcome, chat_runtime, latest_turn_completed,
    read_tail,
};
use crate::runtime_login_failures::wire_reason_code;
use crate::structured_provider_runtime::{ProviderWork, StructuredProviderRuntimeRegistry};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub const SUBSCRIBE_OPERATION: &str = "agent_conversation.activity.subscribe";
/// Activity feed capability that negotiates optional `reasonCode` on each
/// agent record (#3475). Subscribers that do not request it receive only the
/// v1 keys, because older apps reject unknown fields in
/// `parseDureAgentActivityV1`.
pub const REASON_CODE_CAPABILITY: &str = "agent_conversation.activity.reason_code.v1";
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
    /// reattached on, beside the error that is (#2662;
    /// `ConversationActivity::waiting_on_login`). Kept off direct serialization
    /// so `SessionChatRuntimeV1` (which flattens this struct and carries its
    /// own `reasonCode`) never duplicates the key, and so v1 activity feed
    /// subscribers (whose `parseDureAgentActivityV1` rejects unknown keys)
    /// never receive it unless they negotiated [`REASON_CODE_CAPABILITY`]
    /// (#3475).
    #[serde(skip)]
    pub(crate) reason_code: Option<String>,
}

/// The wire form of `agent_conversation.activity` a subscriber negotiated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActivityForm {
    /// Strict v1 keys only, for older apps whose parser rejects unknown keys.
    V1,
    /// Negotiated via [`REASON_CODE_CAPABILITY`]: carries optional `reasonCode`
    /// for a known own-login failure.
    ReasonCodeV1,
}

impl ActivityForm {
    pub(crate) fn of(required_capabilities: &[String]) -> Self {
        if required_capabilities
            .iter()
            .any(|capability| capability == REASON_CODE_CAPABILITY)
        {
            Self::ReasonCodeV1
        } else {
            Self::V1
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAgentActivity<'a> {
    #[serde(flatten)]
    activity: &'a AgentActivityV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<&'a str>,
}

fn wire_activities(activities: &[AgentActivityV1], form: ActivityForm) -> Value {
    let records: Vec<WireAgentActivity<'_>> = activities
        .iter()
        .map(|activity| WireAgentActivity {
            activity,
            reason_code: (form == ActivityForm::ReasonCodeV1)
                .then(|| {
                    activity
                        .reason_code
                        .as_deref()
                        .filter(|code| wire_reason_code(code))
                })
                .flatten(),
        })
        .collect();
    json!(records)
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
    /// What runtime recovery keeps of each conversation's own login.
    runtimes: Arc<AgentConversationRuntimeRegistry>,
    agents: BTreeMap<AgentInteractionSessionIdV1, AgentIdV1>,
    sent: BTreeMap<AgentIdV1, AgentActivityV1>,
    /// The last snapshot holds every chat Agent.
    complete: bool,
    /// The conversations that could not be read as they changed.
    unread: BTreeSet<AgentInteractionSessionIdV1>,
    coalesce: Duration,
}

impl ActivityFeed {
    /// Subscribes before the first read, so no change between the snapshot
    /// and the first update is missed.
    pub(crate) async fn open(
        state: &ServiceState,
    ) -> Result<(Self, Vec<AgentActivityV1>), BackendDispatchError> {
        let notifications = state.agent_conversations.notifications();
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
        let mut feed = Self {
            notifications,
            runtimes,
            agents: BTreeMap::new(),
            sent: BTreeMap::new(),
            complete: false,
            unread: BTreeSet::new(),
            coalesce,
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
        self.agents.clear();
        self.sent.clear();
        self.unread.clear();
        self.complete = true;
        let mut after = None;
        'pages: loop {
            let page = store
                .agent_interactions(after.as_ref(), SNAPSHOT_PAGE)
                .await
                .map_err(|_| BackendDispatchError::from("agent_activity_unavailable"))?;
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
                match observe(store, &self.runtimes, &binding.agent_id).await {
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
            let announced = if self.unread.is_empty() {
                Some(self.notifications.recv().await)
            } else {
                let announced = self.notifications.recv();
                tokio::time::timeout(READ_AGAIN, announced).await.ok()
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
                match observe(store, &self.runtimes, &agent_id).await {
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
/// sees it. What runtime recovery keeps of the conversation's own login
/// (`runtimes`) is announced the same way.
pub(crate) async fn observe(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentActivityV1>, String> {
    let (lifecycle, binding) = match chat_runtime(store, agent_id).await? {
        Some(ChatRuntime::Running(binding)) => (ActivityLifecycle::Running, binding),
        Some(ChatRuntime::Changing(binding)) => (ActivityLifecycle::Starting, binding),
        Some(ChatRuntime::RepairRequired(binding) | ChatRuntime::Stopped(binding)) => {
            (ActivityLifecycle::Exited, binding)
        }
        None => return Ok(None),
    };
    activity(store, runtimes, lifecycle, binding)
        .await
        .map(Some)
}

async fn activity(
    store: &SqliteDomainStore,
    runtimes: &AgentConversationRuntimeRegistry,
    lifecycle: ActivityLifecycle,
    binding: AgentInteractionBindingV1,
) -> Result<AgentActivityV1, String> {
    let unavailable = |_| "agent_activity_unavailable".to_string();
    let (working, attention, attention_id, reason_code) = if lifecycle == ActivityLifecycle::Running
    {
        let page = read_tail(store, &binding, 1)
            .await
            .map_err(unavailable)?
            .ok_or_else(|| "agent_activity_binding_changed".to_string())?;
        let login = runtimes.login_failure(&page.binding);
        let outcome = ConversationOutcome::from_page(&page).waiting_on_login(&page, login);
        let attention_id = match (outcome.activity.attention, &outcome.activity.login_wait) {
            (ConversationAttention::Error, Some(wait)) => Some(wait.attention_id.clone()),
            (ConversationAttention::Error, None) => outcome
                .latest_failure
                .map(|failure| failure.as_str().to_owned()),
            _ => outcome.attention_id.map(|id| id.as_str().to_owned()),
        };
        (
            outcome.activity.working,
            outcome.activity.attention,
            attention_id,
            outcome.activity.login_wait.map(|wait| wait.reason_code),
        )
    } else {
        (false, ConversationAttention::None, None, None)
    };
    // `0` before the first finished turn, as a Host's count starts.
    let completed = latest_turn_completed(store, &binding)
        .await
        .map_err(unavailable)?
        .unwrap_or(0);
    Ok(AgentActivityV1 {
        agent_id: binding.agent_id,
        interaction_session_id: binding.interaction_session_id,
        lifecycle,
        // A turn that waits on a person is waiting, as a Host reports it.
        activity: if working && attention == ConversationAttention::None {
            "working"
        } else {
            "waiting"
        },
        attention: attention.as_str(),
        attention_id,
        timeline_epoch: binding.timeline_epoch,
        turn_completed_sequence: completed.to_string(),
        background_work: None,
        reason_code,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeBodyV1 {
    schema_version: u16,
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<UnixStream>,
    request: BackendRequest,
) -> io::Result<()> {
    let form = ActivityForm::of(&request.expected.required_capabilities);
    serve_subscription(
        state,
        reader,
        request,
        move |state, body| async move {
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
                json!({
                    "schemaVersion": 1,
                    "agents": wire_activities(&snapshot, form),
                }),
                (feed, form),
            ))
        },
        stream,
    )
    .await
}

async fn stream(
    state: Arc<ServiceState>,
    stream: UnixStream,
    request_id: String,
    (mut feed, form): (ActivityFeed, ActivityForm),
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

fn event_body(request_id: &str, event: ActivityEvent, form: ActivityForm) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "topic": TOPIC,
        "subscriptionRequestId": request_id,
    });
    match event {
        ActivityEvent::Snapshot(agents) => body["agents"] = wire_activities(&agents, form),
        ActivityEvent::Changes { changes, removed } => {
            body["changes"] = wire_activities(&changes, form);
            body["removed"] = json!(removed);
        }
    }
    body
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
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "0".into(),
            background_work: None,
            reason_code: None,
        };
        assert_eq!(
            event_body(
                "request-1",
                ActivityEvent::Snapshot(vec![activity.clone()]),
                ActivityForm::V1,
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
            ActivityForm::V1,
        );
        assert_eq!(changes["changes"], json!([]));
        assert_eq!(changes["removed"], json!(["agent-2"]));
        assert!(changes.get("agents").is_none());
    }

    /// Older apps reject any unknown key in `parseDureAgentActivityV1`, so
    /// subscribers that did not negotiate `REASON_CODE_CAPABILITY` receive
    /// only the v1 keys. Subscribers that negotiate `REASON_CODE_CAPABILITY`
    /// receive `reasonCode` when it is one of the known own-login codes (#3475).
    #[test]
    fn reason_code_is_emitted_only_when_negotiated_and_known() {
        assert_eq!(
            ActivityForm::of(&["agent_conversation.activity.v1".into()]),
            ActivityForm::V1
        );
        assert_eq!(
            ActivityForm::of(&[REASON_CODE_CAPABILITY.into()]),
            ActivityForm::ReasonCodeV1
        );

        let activity = |reason_code: Option<&str>| AgentActivityV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            lifecycle: ActivityLifecycle::Running,
            activity: "waiting",
            attention: "error",
            attention_id: Some("login:runtime-1:message-1".into()),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            turn_completed_sequence: "3".into(),
            background_work: None,
            reason_code: reason_code.map(str::to_owned),
        };
        let known = activity(Some("managed_provider_credential_stale"));
        let v1_keys = BTreeSet::from([
            "agentId",
            "interactionSessionId",
            "lifecycle",
            "activity",
            "attention",
            "attentionId",
            "timelineEpoch",
            "turnCompletedSequence",
        ]);

        // Older client (V1): omits `reasonCode` on both snapshot and change events.
        let v1_snapshot = wire_activities(std::slice::from_ref(&known), ActivityForm::V1);
        let v1_snapshot_record = v1_snapshot[0].as_object().unwrap();
        assert!(
            v1_snapshot_record
                .keys()
                .all(|key| v1_keys.contains(key.as_str())),
            "{v1_snapshot_record:?}"
        );
        let v1_changes = event_body(
            "request-1",
            ActivityEvent::Changes {
                changes: vec![known.clone()],
                removed: Vec::new(),
            },
            ActivityForm::V1,
        );
        let v1_record = v1_changes["changes"][0].as_object().unwrap();
        assert!(
            v1_record.keys().all(|key| v1_keys.contains(key.as_str())),
            "{v1_record:?}"
        );
        assert_eq!(v1_record["activity"], "waiting");
        assert_eq!(v1_record["attention"], "error");
        assert!(v1_record.get("reasonCode").is_none());

        // Negotiated client (ReasonCodeV1): includes known `reasonCode` on
        // both snapshot and change events.
        let v2_snapshot = wire_activities(std::slice::from_ref(&known), ActivityForm::ReasonCodeV1);
        assert_eq!(
            v2_snapshot[0]["reasonCode"],
            "managed_provider_credential_stale"
        );
        let v2_changes = event_body(
            "request-1",
            ActivityEvent::Changes {
                changes: vec![known],
                removed: Vec::new(),
            },
            ActivityForm::ReasonCodeV1,
        );
        assert_eq!(
            v2_changes["changes"][0]["reasonCode"],
            "managed_provider_credential_stale"
        );

        // Unknown or absent `reasonCode` is never sent on the wire even when negotiated.
        for absent in [None, Some("unknown_runtime_code")] {
            let wire = wire_activities(&[activity(absent)], ActivityForm::ReasonCodeV1);
            assert!(wire[0].get("reasonCode").is_none(), "{wire}");
        }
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
