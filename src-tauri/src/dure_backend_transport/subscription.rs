use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::ipc::Channel;
use tauri::{Manager, State, WebviewWindow};
use tokio::sync::{broadcast, oneshot};
use tokio::time::{Duration, Instant};

use super::{
    required_capabilities, request_id, route_authority, serialize_request, validate_wire_backend,
    DureBackendRouteV1, DureBackendTransportError, DureBackendTransportResult,
    DureBackendTransportState, PersistentConnection, SelectedProfile, WireBackend,
    BACKEND_PROTOCOL_API, SUBSCRIBE_CAPABILITY,
};

const SUBSCRIBE_OPERATION: &str = "agent_conversation.subscribe";
const MAX_SUBSCRIPTIONS: usize = 64;
/// Notices of profiles whose pinned host key was taken back that a worker
/// may be behind by. One further behind connects again, as if named.
const MAX_WITHDRAWAL_NOTICES: usize = 16;
/// How often, at most, a subscription over SSH reads its profile's pinned
/// copy of host keys again as data arrives (#2232).
const COPY_RECHECK: std::time::Duration = std::time::Duration::from_secs(10);

/// A subscription that watches every Agent of one backend. Each is one row:
/// its operation, the capability that admits it, its topic, and what a
/// subscriber is told after its subscription reconnected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BackendFeed {
    operation: &'static str,
    capability: &'static str,
    topic: &'static str,
    reconnect: FeedReconnect,
    /// Whether the app needs it of every backend it reaches, so a profile
    /// whose backend lacks it is out of date (`profile_fit.rs`).
    every_backend: bool,
}

/// What a reconnected feed subscriber is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedReconnect {
    /// The snapshot the new connection opened with, under this field.
    Snapshot(&'static str),
    /// Changes may have been missed: read again everything it shows.
    Resync,
}

/// What every chat Agent on the backend is doing: the app's chat runtime tier.
const ACTIVITY_FEED: BackendFeed = BackendFeed {
    operation: "agent_conversation.activity.subscribe",
    capability: "agent_conversation.activity.v1",
    topic: "agent_conversation.activity",
    reconnect: FeedReconnect::Snapshot("agents"),
    every_backend: true,
};

/// Which Agents' runtime another client changed, such as a CLI rehost.
const RUNTIME_CHANGES_FEED: BackendFeed = BackendFeed {
    operation: "agent_runtime.changes.subscribe",
    capability: "agent_runtime.changes.v1",
    topic: "agent_runtime.changes",
    reconnect: FeedReconnect::Resync,
    every_backend: true,
};

/// Which Agents' manager choice another client changed, such as
/// `dure runs parent`.
const MANAGER_CHANGES_FEED: BackendFeed = BackendFeed {
    operation: "agent_manager.changes.subscribe",
    capability: "agent_manager.v1",
    topic: "agent_manager.changes",
    reconnect: FeedReconnect::Resync,
    every_backend: true,
};

/// Which Agents' mute another client changed: another computer, or a phone
/// (#2247).
const MUTE_CHANGES_FEED: BackendFeed = BackendFeed {
    operation: "agent_mute.changes.subscribe",
    capability: "agent_mute.v1",
    topic: "agent_mute.changes",
    reconnect: FeedReconnect::Resync,
    every_backend: true,
};

/// Which Agents' read mark another client raised, such as another window
/// where the person looked at the Agent (#2056).
const READ_CHANGES_FEED: BackendFeed = BackendFeed {
    operation: "agent_read.changes.subscribe",
    capability: "agent_read.v1",
    topic: "agent_read.changes",
    reconnect: FeedReconnect::Resync,
    every_backend: true,
};

/// The notices (`dure notify`) this app's own backend admits, for the window
/// that shows the app's alerts. Each event names the subscriber it is for,
/// so a reconnect needs no snapshot: a notice missed while it was away is
/// gone (#1246 S3 PR 8b).
const NOTICES_FEED: BackendFeed = BackendFeed {
    operation: "phone_hub.notices.subscribe",
    capability: "phone_hub.v1",
    topic: "phone_hub.notices",
    reconnect: FeedReconnect::Resync,
    // Only a backend that hosts a phone hub takes notices.
    every_backend: false,
};

/// Which Agents' starts wait for the person to trust a folder (#3460).
/// Listening says that this app asks them, and so makes the starts wait.
const FOLDER_QUESTIONS_FEED: BackendFeed = BackendFeed {
    operation: "agent_spawn.folder_questions.changes.subscribe",
    capability: "agent_spawn.folder_questions.v1",
    topic: "agent_spawn.folder_questions.changes",
    reconnect: FeedReconnect::Resync,
    // Of a server, only one that can take the answer is asked.
    every_backend: false,
};

/// Which Agents' unfinished-work state or dismissal changed on the backend (#4859).
const UNFINISHED_CHANGES_FEED: BackendFeed = BackendFeed {
    operation: "agent_unfinished.changes.subscribe",
    capability: "agent_unfinished.v1",
    topic: "agent_unfinished.changes",
    reconnect: FeedReconnect::Resync,
    // Older servers predate unfinished-agent detection; clients degrade quietly.
    every_backend: false,
};

const BACKEND_FEEDS: [BackendFeed; 8] = [
    ACTIVITY_FEED,
    RUNTIME_CHANGES_FEED,
    MANAGER_CHANGES_FEED,
    READ_CHANGES_FEED,
    MUTE_CHANGES_FEED,
    FOLDER_QUESTIONS_FEED,
    NOTICES_FEED,
    UNFINISHED_CHANGES_FEED,
];

/// What a server has that takes the person's answer about a folder.
pub(super) const FOLDER_ANSWERS: &str = "folder_trust.signed.v1";

/// What this app says it takes besides, of this computer's backend: the question
/// of a delegated worker. A server's needs an answer the app can't sign yet.
const DELEGATED_QUESTIONS: &str = "agent_spawn.delegated_folder_questions.v1";

/// What a server has that stops counting an app it no longer hears from, so
/// that no start there waits for one whose computer sleeps (#4448).
const SAYS_ALIVE: &str = "backend.subscription.alive.v1";
/// The server allows four times as long.
const ALIVE_EVERY: Duration = Duration::from_secs(15);

/// Every capability a subscription can need of every backend: one
/// conversation's, and each feed's that every backend serves.
pub(super) fn subscription_capabilities() -> impl Iterator<Item = &'static str> {
    std::iter::once(SUBSCRIBE_CAPABILITY).chain(
        BACKEND_FEEDS
            .into_iter()
            .filter(|feed| feed.every_backend)
            .map(|feed| feed.capability),
    )
}

/// What a subscription watches: one conversation's changes, or a feed about
/// every Agent on the backend. All share admission, capacity, fences and
/// recovery; only the operation, its capability, its topics and what a
/// reconnect tells the subscriber differ.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SubscriptionKind {
    Conversation { interaction_session_id: String },
    Feed(BackendFeed),
}

impl SubscriptionKind {
    fn of(operation: &str, body: &Value) -> Result<Self, DureBackendTransportError> {
        let invalid = || {
            DureBackendTransportError::new(
                "backend_subscription_invalid_request",
                "the backend subscription request is invalid",
            )
        };
        if operation == SUBSCRIBE_OPERATION {
            return body
                .get("interactionSessionId")
                .and_then(Value::as_str)
                .filter(|value| super::valid_token(value, 160))
                .map(|value| Self::Conversation {
                    interaction_session_id: value.to_owned(),
                })
                .ok_or_else(invalid);
        }
        BACKEND_FEEDS
            .into_iter()
            .find(|feed| feed.operation == operation)
            .map(Self::Feed)
            .ok_or_else(invalid)
    }

    fn operation(&self) -> &'static str {
        match self {
            Self::Conversation { .. } => SUBSCRIBE_OPERATION,
            Self::Feed(feed) => feed.operation,
        }
    }

    fn capability(&self) -> &'static str {
        match self {
            Self::Conversation { .. } => SUBSCRIBE_CAPABILITY,
            Self::Feed(feed) => feed.capability,
        }
    }

    fn accepts(&self, topic: Option<&str>) -> bool {
        match self {
            Self::Conversation { .. } => matches!(
                topic,
                Some("agent_conversation.changed" | "agent_conversation.reset_required")
            ),
            Self::Feed(feed) => topic == Some(feed.topic),
        }
    }

    /// What a subscriber is told after its subscription reconnected to a
    /// new connection: a conversation must be read again, and a feed says
    /// what its reconnect row says.
    fn reconnected(
        &self,
        seed: &DureBackendTransportResult,
        request_id: &str,
        subscription_id: &str,
    ) -> Value {
        json!({
            "schemaVersion": 1,
            "kind": "event",
            "subscriptionId": subscription_id,
            "backendId": seed.backend_id,
            "backendGeneration": seed.backend_generation,
            "event": self.reconnected_event(&seed.result, request_id),
        })
    }

    fn reconnected_event(&self, seed_result: &Value, request_id: &str) -> Value {
        match self {
            Self::Conversation {
                interaction_session_id,
            } => json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.reset_required",
                "subscriptionRequestId": request_id,
                "interactionSessionId": interaction_session_id,
            }),
            Self::Feed(feed) => {
                let mut event = json!({
                    "schemaVersion": 1,
                    "topic": feed.topic,
                    "subscriptionRequestId": request_id,
                });
                match feed.reconnect {
                    FeedReconnect::Snapshot(field) => {
                        event[field] = seed_result.get(field).cloned().unwrap_or_else(|| json!([]));
                    }
                    FeedReconnect::Resync => event["resync"] = json!(true),
                }
                event
            }
        }
    }
}

/// Who holds a subscription: a screen's window, whose subscriptions end
/// when it closes, or native code (the phone hub's chat watch,
/// `hub::agent_chat`), whose subscription ends when it drops its
/// [`NativeSubscription`]. No window can end or take over a native one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SubscriptionOwner {
    Window(String),
    Native,
}

impl SubscriptionOwner {
    fn is_window(&self, label: &str) -> bool {
        matches!(self, Self::Window(owner) if owner == label)
    }
}

impl From<&str> for SubscriptionOwner {
    fn from(label: &str) -> Self {
        Self::Window(label.into())
    }
}

/// Where a subscription's messages go.
pub(super) trait SubscriptionSink: Send + 'static {
    /// False once nobody receives them any more, which ends the subscription.
    fn deliver(&self, message: Value) -> bool;
}

impl SubscriptionSink for Channel<Value> {
    fn deliver(&self, message: Value) -> bool {
        self.send(message).is_ok()
    }
}

impl SubscriptionSink for std::sync::mpsc::Sender<Value> {
    fn deliver(&self, message: Value) -> bool {
        self.send(message).is_ok()
    }
}

pub(super) struct ActiveSubscription {
    owner: SubscriptionOwner,
    generation: String,
    cancel: oneshot::Sender<()>,
}

pub(super) struct ActiveSubscriptions {
    entries: StdMutex<BTreeMap<String, ActiveSubscription>>,
    /// The profiles whose pinned host key was taken back
    /// ([`connect_again_without_withdrawn_keys`]).
    withdrawn: broadcast::Sender<Arc<[String]>>,
}

impl Default for ActiveSubscriptions {
    fn default() -> Self {
        Self {
            entries: StdMutex::default(),
            withdrawn: broadcast::channel(MAX_WITHDRAWAL_NOTICES).0,
        }
    }
}

/// Each subscription to one of `profile_ids`, whose pinned host key was
/// taken back, connects again with the profile as it is now. One its copy
/// no longer lets connect ends, and its subscriber is told why.
pub(super) fn connect_again_without_withdrawn_keys(
    subscriptions: &ActiveSubscriptions,
    profile_ids: &[String],
) {
    // No receiver: no subscription is open.
    let _ = subscriptions.withdrawn.send(Arc::from(profile_ids));
}

/// Whether a withdrawal `notice` names `profile_id`. One a worker fell
/// behind on may have, so it counts.
fn withdrawn_from(
    notice: &Result<Arc<[String]>, broadcast::error::RecvError>,
    profile_id: &str,
) -> bool {
    match notice {
        Ok(profile_ids) => profile_ids.iter().any(|withdrawn| withdrawn == profile_id),
        Err(broadcast::error::RecvError::Lagged(_)) => true,
        Err(broadcast::error::RecvError::Closed) => false,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireSubscriptionEvent {
    schema_version: u16,
    api_version: String,
    kind: String,
    backend: WireBackend,
    event: Value,
}

fn remove_if_current(
    subscriptions: &ActiveSubscriptions,
    subscription_id: &str,
    generation: &str,
) {
    if let Ok(mut subscriptions) = subscriptions.entries.lock() {
        if subscriptions
            .get(subscription_id)
            .is_some_and(|active| active.generation == generation)
        {
            subscriptions.remove(subscription_id);
        }
    }
}

fn reserve(
    subscriptions: &ActiveSubscriptions,
    subscription_id: &str,
    owner: impl Into<SubscriptionOwner>,
    generation: &str,
) -> Result<oneshot::Receiver<()>, DureBackendTransportError> {
    let mut subscriptions = subscriptions.entries.lock().map_err(|_| {
        DureBackendTransportError::new(
            "backend_subscription_state_unavailable",
            "the backend subscription state is unavailable",
        )
    })?;
    if subscriptions.contains_key(subscription_id) {
        return Err(DureBackendTransportError::new(
            "backend_subscription_conflict",
            "the backend subscription identity is already active",
        ));
    }
    if subscriptions.len() >= MAX_SUBSCRIPTIONS {
        return Err(DureBackendTransportError::new(
            "backend_subscription_capacity",
            "the backend subscription capacity is exhausted",
        ));
    }
    let (cancel, receiver) = oneshot::channel();
    subscriptions.insert(
        subscription_id.into(),
        ActiveSubscription {
            owner: owner.into(),
            generation: generation.into(),
            cancel,
        },
    );
    Ok(receiver)
}

pub(super) fn cancel_window_subscriptions(
    subscriptions: &ActiveSubscriptions,
    owner_window: &str,
) -> usize {
    let canceled = {
        let mut entries = match subscriptions.entries.lock() {
            Ok(entries) => entries,
            Err(poisoned) => poisoned.into_inner(),
        };
        let subscription_ids = entries
            .iter()
            .filter(|(_, active)| active.owner.is_window(owner_window))
            .map(|(subscription_id, _)| subscription_id.clone())
            .collect::<Vec<_>>();
        subscription_ids
            .into_iter()
            .filter_map(|subscription_id| entries.remove(&subscription_id))
            .collect::<Vec<_>>()
    };
    let count = canceled.len();
    for active in canceled {
        let _ = active.cancel.send(());
    }
    count
}

pub(crate) fn configure_window_lifecycle(
    builder: tauri::Builder<tauri::Wry>,
) -> tauri::Builder<tauri::Wry> {
    // Plugin page-load hooks compose with the Hmux observer's existing hook.
    builder
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("dure-backend-subscriptions")
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Started {
                        webview
                            .state::<DureBackendTransportState>()
                            .cancel_window_subscriptions(webview.label());
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window
                    .state::<DureBackendTransportState>()
                    .cancel_window_subscriptions(window.label());
            }
        })
}

fn subscription_event(
    source: &[u8],
    selected: &SelectedProfile,
    required: &[&str],
    request_id: &str,
    subscription_id: &str,
    kind: &SubscriptionKind,
) -> Result<Value, DureBackendTransportError> {
    let wire: WireSubscriptionEvent = serde_json::from_slice(source).map_err(|_| {
        DureBackendTransportError::new(
            "backend_subscription_malformed_event",
            "the backend subscription event is malformed",
        )
    })?;
    validate_wire_backend(&wire.backend, selected, required)?;
    let event = wire.event.as_object().ok_or_else(|| {
        DureBackendTransportError::new(
            "backend_subscription_malformed_event",
            "the backend subscription event is malformed",
        )
    })?;
    let topic = event.get("topic").and_then(Value::as_str);
    if wire.schema_version != 1
        || wire.api_version != BACKEND_PROTOCOL_API
        || wire.kind != "dure.backend.event"
        || event.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || event.get("subscriptionRequestId").and_then(Value::as_str) != Some(request_id)
        || !kind.accepts(topic)
    {
        return Err(DureBackendTransportError::new(
            "backend_subscription_malformed_event",
            "the backend subscription event is malformed",
        ));
    }
    Ok(json!({
        "schemaVersion": 1,
        "kind": "event",
        "subscriptionId": subscription_id,
        "backendId": wire.backend.id,
        "backendGeneration": wire.backend.generation,
        "event": wire.event,
    }))
}

fn send_terminal_error(
    channel: &dyn SubscriptionSink,
    subscription_id: &str,
    error: &DureBackendTransportError,
) {
    let _ = channel.deliver(json!({
        "schemaVersion": 1,
        "kind": "error",
        "subscriptionId": subscription_id,
        "error": error,
    }));
}

/// One subscription request: what it watches and the body that opens it.
struct SubscriptionRequest {
    kind: SubscriptionKind,
    body: Value,
}

impl SubscriptionRequest {
    fn new(operation: &str, body: Value) -> Result<Self, DureBackendTransportError> {
        Ok(Self {
            kind: SubscriptionKind::of(operation, &body)?,
            body,
        })
    }
}

struct SubscriptionAuthority {
    selected: SelectedProfile,
    request: Vec<u8>,
    required: Vec<&'static str>,
}

/// What the backend of `selected` needs to serve `kind`.
fn capabilities_for(
    selected: &SelectedProfile,
    kind: &SubscriptionKind,
) -> Result<Vec<&'static str>, DureBackendTransportError> {
    use dure_backend_client::ProfileTransport;
    let is_server = matches!(selected.profile.transport, ProfileTransport::Ssh { .. });
    // Otherwise a start there would wait for an answer that can't reach it.
    let asks = *kind == SubscriptionKind::Feed(FOLDER_QUESTIONS_FEED);
    if is_server && asks {
        required_capabilities(selected, FOLDER_ANSWERS)?;
    }
    let declared = &selected.profile.expected.capabilities;
    let form = super::declared_form(kind.capability(), declared);
    let mut required = required_capabilities(selected, form)?;
    if asks && !is_server && declared.iter().any(|it| it == DELEGATED_QUESTIONS) {
        required.push(DELEGATED_QUESTIONS);
    }
    if asks && is_server && declared.iter().any(|it| it == SAYS_ALIVE) {
        required.push(SAYS_ALIVE);
    }
    Ok(required)
}

fn resolve_subscription_authority(
    root: &Path,
    config: &super::RuntimeConfig,
    route: &DureBackendRouteV1,
    request_id: &str,
    kind: &SubscriptionKind,
    body: &Value,
) -> Result<SubscriptionAuthority, DureBackendTransportError> {
    let selected = route_authority::select(root, config, route)?;
    let required = capabilities_for(&selected, kind)?;
    let request =
        serialize_request(&selected, request_id, kind.operation(), body, &required, None)?;
    Ok(SubscriptionAuthority {
        selected,
        request,
        required,
    })
}

fn resolve_following_subscription_authority(
    root: &Path,
    config: &super::RuntimeConfig,
    route: &DureBackendRouteV1,
    request_id: &str,
    kind: &SubscriptionKind,
    body: &Value,
    previous: &SelectedProfile,
) -> Result<SubscriptionAuthority, DureBackendTransportError> {
    let authority = resolve_subscription_authority(root, config, route, request_id, kind, body)?;
    if authority.selected.same_observation_target(previous) {
        Ok(authority)
    } else {
        Err(DureBackendTransportError::new(
            "backend_transport_target_changed",
            "the selected backend target changed while reconnecting",
        ))
    }
}

async fn connect_subscription(
    authority: &SubscriptionAuthority,
    config: &super::RuntimeConfig,
    request_id: &str,
) -> Result<(PersistentConnection, DureBackendTransportResult), DureBackendTransportError> {
    let deadline = Instant::now() + authority.selected.profile.deadline();
    let mut connection =
        PersistentConnection::connect(&authority.selected, config, deadline).await?;
    let response = match connection.exchange(&authority.request, deadline).await {
        Ok(response) => response,
        Err(error) => {
            connection.close().await;
            return Err(error);
        }
    };
    match super::parse_response(
        &response,
        request_id,
        &authority.selected,
        &authority.required,
    ) {
        Ok(initial) => {
            connection.release_startup_materials();
            Ok((connection, initial))
        }
        Err(error) => {
            connection.close().await;
            Err(error)
        }
    }
}

/// The next frame, telling a server that asked for it that this app is there.
async fn next_frame(
    connection: &mut PersistentConnection,
    authority: &SubscriptionAuthority,
    alive: &mut tokio::time::Interval,
) -> Result<Vec<u8>, DureBackendTransportError> {
    if authority.required.contains(&SAYS_ALIVE) {
        connection.read_frame_saying_alive(alive).await
    } else {
        connection.read_frame().await
    }
}

struct SubscriptionWorker {
    connection: PersistentConnection,
    authority: SubscriptionAuthority,
    reconnect_on_start: bool,
    root: PathBuf,
    route: DureBackendRouteV1,
    body: Value,
    config: super::RuntimeConfig,
    request_id: String,
    subscription_id: String,
    kind: SubscriptionKind,
    channel: Box<dyn SubscriptionSink>,
    cancel: oneshot::Receiver<()>,
    withdrawn: broadcast::Receiver<Arc<[String]>>,
    /// When a server that asked for it is told that this app is there.
    alive: tokio::time::Interval,
    /// When the profile's pinned copy of host keys was last read.
    copy_read: Instant,
    subscriptions: Weak<ActiveSubscriptions>,
    recovery: crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle,
}

/// Whether the profile `opened` was connected as pins other host keys now,
/// as `now` reads it: a copy with other bytes, or none it can read. The
/// copy's file identity alone doesn't count: one written again with the same
/// keys pins what it did.
fn pinned_copy_changed(
    opened: &SelectedProfile,
    now: Result<SelectedProfile, DureBackendTransportError>,
) -> bool {
    let Some(opened) = &opened.ssh_references else {
        return false;
    };
    match now {
        Ok(now) => {
            now.ssh_references
                .map(|references| references.known_hosts_file.digest)
                != Some(opened.known_hosts_file.digest)
        }
        Err(_) => true,
    }
}

impl SubscriptionWorker {
    /// Whether the profile's pinned copy of host keys changed since this
    /// subscription connected, read again at most every [`COPY_RECHECK`] as
    /// data arrives. A copy that pins other keys now, or none, ends the link
    /// opened under it, whoever changed it (an older CLI, or
    /// `dure profiles remove`): the subscription connects again with the copy
    /// as it is, or says why it can't. An idle one hears of a withdrawal in
    /// Dure from [`connect_again_without_withdrawn_keys`]. The files are
    /// read off the async workers.
    async fn pinned_copy_changed(&mut self) -> bool {
        if self.authority.selected.ssh_references.is_none()
            || self.copy_read.elapsed() < COPY_RECHECK
        {
            return false;
        }
        self.copy_read = Instant::now();
        let (root, config) = (self.root.clone(), self.config.clone());
        let profile_id = self.authority.selected.profile.id.clone();
        let now = tauri::async_runtime::spawn_blocking(move || {
            super::selected_profile(&root, &config, Some(&profile_id))
        })
        .await
        .unwrap_or_else(|_| {
            Err(DureBackendTransportError::new(
                "backend_transport_state_unavailable",
                "the backend profile could not be read again",
            ))
        });
        pinned_copy_changed(&self.authority.selected, now)
    }

    async fn run(mut self) {
        if self.reconnect_on_start && !self.connect_again().await {
            self.finish().await;
            return;
        }
        'events: loop {
            let next = tokio::select! {
                _ = &mut self.cancel => break,
                notice = self.withdrawn.recv() => Err(notice),
                frame = next_frame(&mut self.connection, &self.authority, &mut self.alive) => Ok(frame),
            };
            let frame = match next {
                Ok(frame) => frame,
                Err(Err(broadcast::error::RecvError::Closed)) => break,
                Err(notice) => {
                    if !withdrawn_from(&notice, &self.authority.selected.profile.id) {
                        continue;
                    }
                    if self.connect_again().await {
                        continue;
                    }
                    break;
                }
            };
            if self.pinned_copy_changed().await {
                if self.connect_again().await {
                    continue;
                }
                break;
            }
            let message = match frame.and_then(|source| {
                subscription_event(
                    &source,
                    &self.authority.selected,
                    &self.authority.required,
                    &self.request_id,
                    &self.subscription_id,
                    &self.kind,
                )
            }) {
                Ok(message) => message,
                Err(mut error) => loop {
                    if !super::local_liveness_failure(&self.authority.selected, &error) {
                        send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                        break 'events;
                    }
                    let Some(ticket) = self
                        .recovery
                        .begin_recovery(&self.authority.selected.profile)
                    else {
                        send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                        break 'events;
                    };
                    let recovered = tokio::select! {
                        _ = &mut self.cancel => break 'events,
                        recovered = self.recovery.wait_for_recovery(&ticket) => recovered,
                    };
                    if let Err(recovery_error) = recovered {
                        error = super::coordinator_error(recovery_error);
                        send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                        break 'events;
                    }
                    let next_authority = match resolve_following_subscription_authority(
                        &self.root,
                        &self.config,
                        &self.route,
                        &self.request_id,
                        &self.kind,
                        &self.body,
                        &self.authority.selected,
                    ) {
                        Ok(authority) => authority,
                        Err(next) => {
                            send_terminal_error(
                                self.channel.as_ref(),
                                &self.subscription_id,
                                &next,
                            );
                            break 'events;
                        }
                    };
                    self.authority = next_authority;
                    match connect_subscription(&self.authority, &self.config, &self.request_id)
                        .await
                    {
                        Ok((connection, seed)) => {
                            let stale = std::mem::replace(&mut self.connection, connection);
                            let reset = self.channel.deliver(self.kind.reconnected(
                                &seed,
                                &self.request_id,
                                &self.subscription_id,
                            ));
                            stale.close().await;
                            if !reset {
                                break 'events;
                            }
                            continue 'events;
                        }
                        Err(next) => error = next,
                    }
                }
            };
            if !self.channel.deliver(message) {
                break;
            }
        }
        self.finish().await;
    }

    /// Connects again with the profile as it is now and tells the
    /// subscriber to read again, as a reconnect does. A local backend that is
    /// gone is recovered first. Where it can't connect, the subscriber is told
    /// why. Answers whether the subscription goes on.
    async fn connect_again(&mut self) -> bool {
        let mut next_authority = match resolve_following_subscription_authority(
            &self.root,
            &self.config,
            &self.route,
            &self.request_id,
            &self.kind,
            &self.body,
            &self.authority.selected,
        ) {
            Ok(authority) => authority,
            Err(error) => {
                send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                return false;
            }
        };
        let connected = match connect_subscription(&next_authority, &self.config, &self.request_id)
            .await
        {
            Err(error) if super::local_liveness_failure(&next_authority.selected, &error) => {
                let Some(ticket) = self
                    .recovery
                    .begin_recovery(&next_authority.selected.profile)
                else {
                    send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                    return false;
                };
                let recovered = tokio::select! {
                    _ = &mut self.cancel => None,
                    recovered = self.recovery.wait_for_recovery(&ticket) => Some(recovered),
                };
                let Some(recovered) = recovered else {
                    return false;
                };
                if let Err(error) = recovered {
                    send_terminal_error(
                        self.channel.as_ref(),
                        &self.subscription_id,
                        &super::coordinator_error(error),
                    );
                    return false;
                }
                next_authority = match resolve_following_subscription_authority(
                    &self.root,
                    &self.config,
                    &self.route,
                    &self.request_id,
                    &self.kind,
                    &self.body,
                    &self.authority.selected,
                ) {
                    Ok(authority) => authority,
                    Err(error) => {
                        send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                        return false;
                    }
                };
                connect_subscription(&next_authority, &self.config, &self.request_id).await
            }
            result => result,
        };
        match connected {
            Ok((connection, seed)) => {
                let stale = std::mem::replace(&mut self.connection, connection);
                self.authority = next_authority;
                let sent = self.channel.deliver(self.kind.reconnected(
                    &seed,
                    &self.request_id,
                    &self.subscription_id,
                ));
                stale.close().await;
                sent
            }
            Err(error) => {
                send_terminal_error(self.channel.as_ref(), &self.subscription_id, &error);
                false
            }
        }
    }

    async fn finish(self) {
        self.connection.close().await;
        if let Some(subscriptions) = self.subscriptions.upgrade() {
            remove_if_current(&subscriptions, &self.subscription_id, &self.request_id);
        }
    }
}

/// Opens a subscription. As a request does, one to this computer's backend
/// joins its start instead of failing on a backend that isn't there yet
/// (#4418); a server's doesn't depend on it.
async fn open_subscription(
    root: &Path,
    state: &DureBackendTransportState,
    route: &DureBackendRouteV1,
    subscription_id: &str,
    owner: impl Into<SubscriptionOwner>,
    request: SubscriptionRequest,
    channel: impl SubscriptionSink,
) -> Result<DureBackendTransportResult, DureBackendTransportError> {
    if !super::valid_token(subscription_id, 160) {
        return Err(DureBackendTransportError::new(
            "backend_subscription_invalid_request",
            "the backend subscription request is invalid",
        ));
    }
    let SubscriptionRequest { kind, body } = request;
    let request_id = request_id()?;
    // Before it connects, so a key taken back while it opens reaches it.
    let withdrawn = state.subscriptions.withdrawn.subscribe();
    let mut cancel = reserve(&state.subscriptions, subscription_id, owner, &request_id)?;
    let opened = async {
        if !dure_backend_client::names_server(root, &state.config, route.profile_id()) {
            // Its window may go while it waits.
            tokio::select! {
                _ = &mut cancel => {
                    return Err(DureBackendTransportError::new(
                        "backend_subscription_canceled",
                        "the backend subscription ended before it opened",
                    ))
                }
                started = state.recovery.wait_for_startup() => {
                    started.map_err(super::coordinator_error)?;
                }
            }
        }
        let mut authority =
            resolve_subscription_authority(root, &state.config, route, &request_id, &kind, &body)?;
        let (connection, initial) =
            match connect_subscription(&authority, &state.config, &request_id).await {
                Ok(opened) => Ok(opened),
                Err(error) if super::local_liveness_failure(&authority.selected, &error) => {
                    let Some(ticket) = state.recovery.begin_recovery(&authority.selected.profile)
                    else {
                        return Err(error);
                    };
                    state
                        .recovery
                        .wait_for_recovery(&ticket)
                        .await
                        .map_err(super::coordinator_error)?;
                    authority = resolve_subscription_authority(
                        root,
                        &state.config,
                        route,
                        &request_id,
                        &kind,
                        &body,
                    )?;
                    connect_subscription(&authority, &state.config, &request_id).await
                }
                Err(error) => Err(error),
            }?;
        Ok((authority, connection, initial))
    }
    .await;
    let (authority, connection, initial) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            remove_if_current(&state.subscriptions, subscription_id, &request_id);
            return Err(error);
        }
    };
    let current = match super::selected_profile(root, &state.config, route.profile_id()) {
        Ok(current) => current,
        Err(error) => {
            connection.close().await;
            remove_if_current(&state.subscriptions, subscription_id, &request_id);
            return Err(error);
        }
    };
    let follows_selected_generation = matches!(route, DureBackendRouteV1::Selected { .. });
    if follows_selected_generation && !current.same_observation_target(&authority.selected) {
        connection.close().await;
        remove_if_current(&state.subscriptions, subscription_id, &request_id);
        return Err(DureBackendTransportError::new(
            "backend_transport_target_changed",
            "the selected backend target changed while the subscription was opening",
        ));
    }
    if !follows_selected_generation && !current.same_connection_identity(&authority.selected) {
        connection.close().await;
        remove_if_current(&state.subscriptions, subscription_id, &request_id);
        return Err(DureBackendTransportError::new(
            "backend_transport_generation_changed",
            "the selected backend changed while the subscription was opening",
        ));
    }
    let reconnect_on_start =
        follows_selected_generation && !current.same_connection_identity(&authority.selected);
    let subscriptions = Arc::downgrade(&state.subscriptions);
    let subscription_id = subscription_id.to_owned();
    tauri::async_runtime::spawn(SubscriptionWorker {
        connection,
        authority,
        reconnect_on_start,
        root: root.to_path_buf(),
        route: route.clone(),
        body,
        config: state.config.clone(),
        request_id,
        subscription_id,
        kind,
        channel: Box::new(channel),
        cancel,
        withdrawn,
        alive: tokio::time::interval(ALIVE_EVERY),
        copy_read: Instant::now(),
        subscriptions,
        recovery: state.recovery.clone(),
    }
    .run());
    Ok(initial)
}

/// A conversation subscription held by native code. Dropping it ends the
/// subscription and releases its capacity.
pub(crate) struct NativeSubscription {
    subscriptions: Weak<ActiveSubscriptions>,
    subscription_id: String,
}

impl Drop for NativeSubscription {
    fn drop(&mut self) {
        let Some(subscriptions) = self.subscriptions.upgrade() else {
            return;
        };
        let active = match subscriptions.entries.lock() {
            Ok(mut entries) => entries.remove(&self.subscription_id),
            Err(poisoned) => poisoned.into_inner().remove(&self.subscription_id),
        };
        if let Some(active) = active {
            let _ = active.cancel.send(());
        }
    }
}

/// Open a subscription for native code: the screen's admission, capacity,
/// fences and recovery, with its messages on the returned receiver in the
/// shape the screen's channel receives them. The receiver closes when the
/// subscription ends.
pub(super) async fn open_native_subscription(
    root: &Path,
    state: &DureBackendTransportState,
    route: &DureBackendRouteV1,
    body: Value,
) -> Result<(NativeSubscription, std::sync::mpsc::Receiver<Value>), DureBackendTransportError> {
    let subscription_id = format!("native-{}", request_id()?);
    let (sender, events) = std::sync::mpsc::channel();
    open_subscription(
        root,
        state,
        route,
        &subscription_id,
        SubscriptionOwner::Native,
        SubscriptionRequest::new(SUBSCRIBE_OPERATION, body)?,
        sender,
    )
    .await?;
    Ok((
        NativeSubscription {
            subscriptions: Arc::downgrade(&state.subscriptions),
            subscription_id,
        },
        events,
    ))
}

#[tauri::command]
pub(crate) async fn dure_backend_subscribe(
    window: WebviewWindow,
    state: State<'_, DureBackendTransportState>,
    route: DureBackendRouteV1,
    subscription_id: String,
    operation: Option<String>,
    body: Value,
    channel: Channel<Value>,
) -> Result<DureBackendTransportResult, DureBackendTransportError> {
    let root = super::app_root()?;
    open_subscription(
        &root,
        &state,
        &route,
        &subscription_id,
        window.label(),
        SubscriptionRequest::new(operation.as_deref().unwrap_or(SUBSCRIBE_OPERATION), body)?,
        channel,
    )
    .await
}

#[tauri::command]
pub(crate) fn dure_backend_unsubscribe(
    window: WebviewWindow,
    state: State<'_, DureBackendTransportState>,
    subscription_id: String,
) -> Result<bool, DureBackendTransportError> {
    if !super::valid_token(&subscription_id, 160) {
        return Err(DureBackendTransportError::new(
            "backend_subscription_invalid_request",
            "the backend subscription request is invalid",
        ));
    }
    let active = {
        let mut subscriptions = state.subscriptions.entries.lock().map_err(|_| {
            DureBackendTransportError::new(
                "backend_subscription_state_unavailable",
                "the backend subscription state is unavailable",
            )
        })?;
        if subscriptions
            .get(&subscription_id)
            .is_some_and(|active| !active.owner.is_window(window.label()))
        {
            return Err(DureBackendTransportError::new(
                "backend_subscription_owner_mismatch",
                "the backend subscription belongs to another window",
            ));
        }
        subscriptions.remove(&subscription_id)
    };
    if let Some(active) = active {
        let _ = active.cancel.send(());
        return Ok(true);
    }
    Ok(false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::dure_backend_transport::{
        BackendProfile, ExpectedBackend, ProfileAuth, ProfileEndpoint, ProfileTransport,
        ProfileTrust, ProtocolRange, ProtocolVersion, RuntimeConfig,
    };
    use dure_backend_client::test_support::write_owner_file;
    use std::os::unix::fs::PermissionsExt as _;
    use tauri::ipc::InvokeResponseBody;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn selected() -> SelectedProfile {
        SelectedProfile {
            profile: BackendProfile {
                ssh: None,
                id: "local".into(),
                default: true,
                transport: ProfileTransport::Local {
                    endpoint: ProfileEndpoint::UnixSocket {
                        path: "/tmp/backend.sock".into(),
                    },
                },
                auth: ProfileAuth::Peer,
                trust: ProfileTrust::LocalPeer,
                expected: ExpectedBackend {
                    backend_id: "backend-1".into(),
                    generation: "generation-1".into(),
                    protocol: ProtocolRange {
                        minimum: ProtocolVersion { major: 1, minor: 0 },
                        maximum: ProtocolVersion { major: 1, minor: 0 },
                    },
                    capabilities: vec![
                        "agent_conversation.subscribe.v7".into(),
                        "backend.connection.persistent".into(),
                    ],
                },
                deadline_ms: 10_000,
            },
            ssh_references: None,
            app_host_id: None,
            catalog_profile_ids: ["local".into()].into_iter().collect(),
        }
    }

    fn event(request_id: &str, generation: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.event",
            "backend": {
                "id": "backend-1",
                "generation": generation,
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": [
                    "agent_conversation.subscribe.v7",
                    "backend.connection.persistent"
                ],
                "observedAtMs": super::super::now_ms().unwrap()
            },
            "event": {
                "schemaVersion": 1,
                "topic": "agent_conversation.changed",
                "subscriptionRequestId": request_id,
                "notification": {
                    "interactionSessionId": "interaction-1",
                    "timelineCursor": { "epoch": "timeline-1", "sequence": 2 },
                    "kinds": ["timeline"]
                }
            }
        }))
        .unwrap()
    }

    fn initial_response(request_id: &str, generation: &str) -> Vec<u8> {
        let mut source = serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.response",
            "requestId": request_id,
            "backend": {
                "id": "backend-1",
                "generation": generation,
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": [
                    "agent_conversation.subscribe.v7",
                    "backend.connection.persistent"
                ],
                "observedAtMs": super::super::now_ms().unwrap()
            },
            "result": { "schemaVersion": 1 }
        }))
        .unwrap();
        source.push(b'\n');
        source
    }

    fn local_catalog(socket_path: &Path, generation: &str) -> Value {
        json!({
            "schemaVersion": 1,
            "kind": "dure.backend_profiles",
            "profiles": [{
                "id": "local",
                "default": true,
                "transport": {
                    "kind": "local",
                    "endpoint": {
                        "kind": "unix_socket",
                        "path": socket_path
                    }
                },
                "auth": { "kind": "peer" },
                "trust": { "kind": "local_peer" },
                "expected": {
                    "backendId": "backend-1",
                    "generation": generation,
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 }
                    },
                    "capabilities": [
                        "agent_conversation.subscribe.v7",
                        "backend.connection.persistent"
                    ]
                },
                "deadlineMs": 10_000
            }]
        })
    }

    #[test]
    fn subscription_events_keep_the_exact_request_and_backend_generation_fence() {
        let selected = selected();
        let required = [SUBSCRIBE_CAPABILITY, super::super::PERSISTENT_CAPABILITY];
        let conversation = SubscriptionKind::Conversation {
            interaction_session_id: "interaction-1".into(),
        };
        let parsed = subscription_event(
            &event("request-1", "generation-1"),
            &selected,
            &required,
            "request-1",
            "subscription-1",
            &conversation,
        )
        .unwrap();
        assert_eq!(parsed["kind"], "event");
        assert_eq!(parsed["subscriptionId"], "subscription-1");
        assert!(
            subscription_event(
                &event("request-stale", "generation-1"),
                &selected,
                &required,
                "request-1",
                "subscription-1",
                &conversation,
            )
            .is_err()
        );
        assert!(
            subscription_event(
                &event("request-1", "generation-stale"),
                &selected,
                &required,
                "request-1",
                "subscription-1",
                &conversation,
            )
            .is_err()
        );
    }

    fn activity_event(request_id: &str, topic: &str) -> Vec<u8> {
        let mut source: Value = serde_json::from_slice(&event(request_id, "generation-1")).unwrap();
        source["event"] = json!({
            "schemaVersion": 1,
            "topic": topic,
            "subscriptionRequestId": request_id,
            "changes": [],
            "removed": ["agent-1"],
        });
        serde_json::to_vec(&source).unwrap()
    }

    #[test]
    fn each_kind_names_its_operation_and_capability_and_accepts_only_its_topics() {
        let conversation = SubscriptionKind::of(
            SUBSCRIBE_OPERATION,
            &json!({ "schemaVersion": 1, "interactionSessionId": "interaction-1" }),
        )
        .unwrap();
        assert_eq!(conversation.operation(), "agent_conversation.subscribe");
        assert_eq!(conversation.capability(), "agent_conversation.subscribe.v7");
        // Feeds watch the whole backend: no conversation names them.
        let activity = SubscriptionKind::of(
            "agent_conversation.activity.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(activity, SubscriptionKind::Feed(ACTIVITY_FEED));
        assert_eq!(
            activity.operation(),
            "agent_conversation.activity.subscribe"
        );
        assert_eq!(activity.capability(), "agent_conversation.activity.v1");
        let runtime_changes = SubscriptionKind::of(
            "agent_runtime.changes.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(
            runtime_changes.operation(),
            "agent_runtime.changes.subscribe"
        );
        assert_eq!(runtime_changes.capability(), "agent_runtime.changes.v1");
        assert!(runtime_changes.accepts(Some("agent_runtime.changes")));
        assert!(!runtime_changes.accepts(Some("agent_conversation.activity")));
        assert!(!activity.accepts(Some("agent_runtime.changes")));
        let manager_changes = SubscriptionKind::of(
            "agent_manager.changes.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(
            manager_changes,
            SubscriptionKind::Feed(MANAGER_CHANGES_FEED)
        );
        assert_eq!(manager_changes.capability(), "agent_manager.v1");
        assert!(manager_changes.accepts(Some("agent_manager.changes")));
        assert!(!manager_changes.accepts(Some("agent_runtime.changes")));
        let read_changes = SubscriptionKind::of(
            "agent_read.changes.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(read_changes, SubscriptionKind::Feed(READ_CHANGES_FEED));
        assert_eq!(read_changes.capability(), "agent_read.v1");
        assert!(read_changes.accepts(Some("agent_read.changes")));
        assert!(!read_changes.accepts(Some("agent_manager.changes")));
        let mute_changes = SubscriptionKind::of(
            "agent_mute.changes.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(mute_changes, SubscriptionKind::Feed(MUTE_CHANGES_FEED));
        assert_eq!(mute_changes.capability(), "agent_mute.v1");
        assert!(mute_changes.accepts(Some("agent_mute.changes")));
        assert!(!mute_changes.accepts(Some("agent_read.changes")));
        // The notices of a backend that hosts a phone hub: not asked of every
        // backend a profile names.
        let notices = SubscriptionKind::of(
            "phone_hub.notices.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(notices, SubscriptionKind::Feed(NOTICES_FEED));
        assert_eq!(notices.capability(), "phone_hub.v1");
        assert!(notices.accepts(Some("phone_hub.notices")));
        assert!(!notices.accepts(Some("agent_manager.changes")));
        assert!(!subscription_capabilities().any(|capability| capability == "phone_hub.v1"));
        let unfinished_changes = SubscriptionKind::of(
            "agent_unfinished.changes.subscribe",
            &json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        assert_eq!(
            unfinished_changes,
            SubscriptionKind::Feed(UNFINISHED_CHANGES_FEED)
        );
        assert_eq!(unfinished_changes.capability(), "agent_unfinished.v1");
        assert!(unfinished_changes.accepts(Some("agent_unfinished.changes")));
        assert!(!unfinished_changes.accepts(Some("agent_mute.changes")));
        assert!(!subscription_capabilities().any(|capability| capability == "agent_unfinished.v1"));
        assert!(SubscriptionKind::of(SUBSCRIBE_OPERATION, &json!({ "schemaVersion": 1 })).is_err());
        assert!(SubscriptionKind::of("agent_conversation.read", &json!({})).is_err());

        let selected = selected();
        let required = [
            ACTIVITY_FEED.capability,
            super::super::PERSISTENT_CAPABILITY,
        ];
        let parsed = subscription_event(
            &activity_event("request-1", "agent_conversation.activity"),
            &selected,
            &required,
            "request-1",
            "subscription-1",
            &activity,
        );
        // The fixture backend does not declare the activity capability.
        assert!(parsed.is_err());
        assert!(subscription_event(
            &activity_event("request-1", "agent_conversation.activity"),
            &selected,
            &[SUBSCRIBE_CAPABILITY],
            "request-1",
            "subscription-1",
            &activity,
        )
        .is_ok());
        assert!(subscription_event(
            &activity_event("request-1", "agent_conversation.changed"),
            &selected,
            &[SUBSCRIBE_CAPABILITY],
            "request-1",
            "subscription-1",
            &activity,
        )
        .is_err());
        assert!(subscription_event(
            &activity_event("request-1", "agent_conversation.activity"),
            &selected,
            &[SUBSCRIBE_CAPABILITY],
            "request-1",
            "subscription-1",
            &conversation,
        )
        .is_err());
    }

    /// Listening makes a server's starts wait, so one that can't take the answer
    /// is not listened to (#3460).
    #[test]
    fn a_servers_folder_questions_are_followed_only_where_it_takes_the_answer() {
        let kind = SubscriptionKind::Feed(FOLDER_QUESTIONS_FEED);
        let asks = FOLDER_QUESTIONS_FEED.capability;
        let mut here = selected();
        here.profile.expected.capabilities.push(asks.into());
        let older = capabilities_for(&here, &kind).unwrap();
        assert!(older.contains(&asks) && !older.contains(&DELEGATED_QUESTIONS));
        let capabilities = &mut here.profile.expected.capabilities;
        capabilities.push(DELEGATED_QUESTIONS.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&DELEGATED_QUESTIONS));

        let mut server = dure_backend_client::test_support::ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let capabilities = &mut server.profile.expected.capabilities;
        capabilities.extend([asks.into(), super::super::PERSISTENT_CAPABILITY.into()]);
        let refused = capabilities_for(&server, &kind).unwrap_err();
        assert_eq!(refused.details, Some(json!({ "capability": FOLDER_ANSWERS })));
        let capabilities = &mut server.profile.expected.capabilities;
        capabilities.extend([FOLDER_ANSWERS.into(), DELEGATED_QUESTIONS.into()]);
        let told = capabilities_for(&server, &kind).unwrap();
        assert!(told.contains(&asks) && !told.contains(&DELEGATED_QUESTIONS));

        // An older server ends the feed at the first byte, so it is sent none.
        assert!(!told.contains(&SAYS_ALIVE));
        let declares = |backend: &mut SelectedProfile| {
            let capabilities = &mut backend.profile.expected.capabilities;
            capabilities.push(SAYS_ALIVE.into());
            capabilities_for(backend, &kind).unwrap()
        };
        assert!(declares(&mut server).contains(&SAYS_ALIVE));
        assert!(!declares(&mut here).contains(&SAYS_ALIVE));
    }

    /// A backend that lists the activity feed's wait form is asked for it, so
    /// its records say what a waiting prompt waits on (#3475). An older one
    /// is asked for today's records, which every app reads.
    #[test]
    fn the_activity_feed_asks_for_the_wait_form_only_where_the_backend_has_it() {
        const WAIT_FORM: &str = "agent_conversation.activity.wait.v1";
        let kind = SubscriptionKind::Feed(ACTIVITY_FEED);
        let mut here = selected();
        let capabilities = &mut here.profile.expected.capabilities;
        capabilities.push(ACTIVITY_FEED.capability.into());
        let older = capabilities_for(&here, &kind).unwrap();
        assert!(older.contains(&ACTIVITY_FEED.capability), "{older:?}");
        assert!(!older.contains(&WAIT_FORM), "{older:?}");
        let capabilities = &mut here.profile.expected.capabilities;
        capabilities.push(WAIT_FORM.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&WAIT_FORM), "{told:?}");
        // The since form holds the wait form too (#4149).
        const SINCE_FORM: &str = "agent_conversation.activity.since.v1";
        let capabilities = &mut here.profile.expected.capabilities;
        capabilities.push(SINCE_FORM.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&SINCE_FORM), "{told:?}");
        const COMPACTION_FORM: &str = "agent_conversation.activity.compaction.v1";
        assert!(!told.contains(&COMPACTION_FORM));
        here.profile
            .expected
            .capabilities
            .push(COMPACTION_FORM.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&COMPACTION_FORM), "{told:?}");
        const FAILURE_FORM: &str = "agent_conversation.activity.failure.v1";
        assert!(!told.contains(&FAILURE_FORM));
        here.profile.expected.capabilities.push(FAILURE_FORM.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&FAILURE_FORM), "{told:?}");
        const QUIET_FORM: &str = "agent_conversation.activity.quiet.v1";
        assert!(!told.contains(&QUIET_FORM));
        here.profile.expected.capabilities.push(QUIET_FORM.into());
        let told = capabilities_for(&here, &kind).unwrap();
        assert!(told.contains(&QUIET_FORM), "{told:?}");
    }

    #[test]
    fn an_older_backend_refuses_a_feed_before_anything_is_sent() {
        for feed in BACKEND_FEEDS {
            let error = required_capabilities(&selected(), feed.capability).unwrap_err();
            assert_eq!(error.code, "backend_transport_capability_missing");
        }
    }

    #[test]
    fn a_reconnected_activity_subscription_is_sent_the_new_snapshot() {
        let agents = json!([{ "agentId": "agent-1", "lifecycle": "running" }]);
        assert_eq!(
            SubscriptionKind::Feed(ACTIVITY_FEED).reconnected_event(
                &json!({ "schemaVersion": 1, "agents": agents }),
                "request-2"
            ),
            json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.activity",
                "subscriptionRequestId": "request-2",
                "agents": agents,
            })
        );
        assert_eq!(
            SubscriptionKind::Conversation {
                interaction_session_id: "interaction-1".into()
            }
            .reconnected_event(&json!({ "schemaVersion": 1 }), "request-2")["topic"],
            "agent_conversation.reset_required"
        );
    }

    #[test]
    fn a_reconnected_runtime_change_subscription_is_told_to_read_everything_again() {
        assert_eq!(
            SubscriptionKind::Feed(RUNTIME_CHANGES_FEED)
                .reconnected_event(&json!({ "schemaVersion": 1 }), "request-2"),
            json!({
                "schemaVersion": 1,
                "topic": "agent_runtime.changes",
                "subscriptionRequestId": "request-2",
                "resync": true,
            })
        );
    }

    #[tokio::test]
    async fn dropping_transport_state_cancels_quiet_subscriptions() {
        let state = DureBackendTransportState::default();
        let subscriptions = Arc::downgrade(&state.subscriptions);
        let canceled = reserve(
            &state.subscriptions,
            "subscription-quiet",
            "window-quiet",
            "generation-quiet",
        )
        .unwrap();

        drop(state);

        tokio::time::timeout(Duration::from_millis(100), canceled)
            .await
            .expect("state shutdown must cancel a quiet subscription")
            .expect_err("state shutdown must drop the cancellation sender");
        assert!(subscriptions.upgrade().is_none());
    }

    #[tokio::test]
    async fn canceling_a_window_releases_its_capacity_and_preserves_other_windows() {
        let state = DureBackendTransportState::default();
        let mut canceled = reserve(
            &state.subscriptions,
            "subscription-canceled",
            "window-canceled",
            "generation-canceled",
        )
        .unwrap();
        let mut retained = reserve(
            &state.subscriptions,
            "subscription-retained",
            "window-retained",
            "generation-retained",
        )
        .unwrap();

        assert_eq!(state.cancel_window_subscriptions("window-canceled"), 1);
        (&mut canceled)
            .await
            .expect("window retirement must signal its subscription worker");
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut retained)
                .await
                .is_err()
        );
        let replacement = reserve(
            &state.subscriptions,
            "subscription-replacement",
            "window-canceled",
            "generation-replacement",
        );
        assert!(replacement.is_ok());
        assert_eq!(state.cancel_window_subscriptions("window-canceled"), 1);
        assert_eq!(state.cancel_window_subscriptions("window-retained"), 1);
    }

    #[tokio::test]
    async fn canceling_a_window_releases_the_full_subscription_capacity() {
        let state = DureBackendTransportState::default();
        let mut cancellations = Vec::new();
        for index in 0..MAX_SUBSCRIPTIONS {
            cancellations.push(
                reserve(
                    &state.subscriptions,
                    &format!("subscription-{index}"),
                    "window-full",
                    &format!("generation-{index}"),
                )
                .unwrap(),
            );
        }
        assert!(
            reserve(
                &state.subscriptions,
                "subscription-over-capacity",
                "window-full",
                "generation-over-capacity",
            )
            .is_err()
        );

        assert_eq!(
            state.cancel_window_subscriptions("window-full"),
            MAX_SUBSCRIPTIONS
        );
        for cancellation in cancellations {
            cancellation
                .await
                .expect("window retirement must signal every subscription worker");
        }
        assert!(
            reserve(
                &state.subscriptions,
                "subscription-after-retirement",
                "window-next",
                "generation-next",
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn canceling_a_quiet_local_subscription_closes_its_connection() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-window-retirement-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let catalog = json!({
            "schemaVersion": 1,
            "kind": "dure.backend_profiles",
            "profiles": [{
                "id": "local",
                "default": true,
                "transport": {
                    "kind": "local",
                    "endpoint": { "kind": "unix_socket", "path": socket_path }
                },
                "auth": { "kind": "peer" },
                "trust": { "kind": "local_peer" },
                "expected": {
                    "backendId": "backend-1",
                    "generation": "generation-1",
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 }
                    },
                    "capabilities": [
                        "agent_conversation.subscribe.v7",
                        "backend.connection.persistent"
                    ]
                },
                "deadlineMs": 10_000
            }]
        });
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{catalog}\n").as_bytes(),
            false,
        );
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            let request: Value = serde_json::from_str(&request).unwrap();
            let request_id = request["requestId"].as_str().unwrap();
            stream
                .get_mut()
                .write_all(&initial_response(request_id, "generation-1"))
                .await
                .unwrap();
            let mut trailing = String::new();
            stream.read_line(&mut trailing).await.unwrap()
        });
        let state = DureBackendTransportState::default();
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };

        open_subscription(
            root,
            &state,
            &route,
            "subscription-quiet",
            "window-quiet",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1"
                }),
            )
            .unwrap(),
            Channel::new(|_| Ok(())),
        )
        .await
        .unwrap();

        assert_eq!(state.cancel_window_subscriptions("window-quiet"), 1);
        assert!(state.subscriptions.entries.lock().unwrap().is_empty());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), server)
                .await
                .expect("window retirement must close the quiet local connection")
                .unwrap(),
            0
        );
    }

    /// The phone hub's chat watch holds a subscription the way a window
    /// does, but no window can end it, and only dropping it lets it go.
    #[tokio::test]
    async fn a_native_subscription_delivers_events_until_it_is_dropped() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-native-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let catalog = local_catalog(&socket_path, "generation-1");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{catalog}\n").as_bytes(),
            false,
        );
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            let request: Value = serde_json::from_str(&request).unwrap();
            let request_id = request["requestId"].as_str().unwrap();
            stream
                .get_mut()
                .write_all(&initial_response(request_id, "generation-1"))
                .await
                .unwrap();
            let mut notification = event(request_id, "generation-1");
            notification.push(b'\n');
            stream.get_mut().write_all(&notification).await.unwrap();
            let mut trailing = String::new();
            stream.read_line(&mut trailing).await.unwrap()
        });
        let state = DureBackendTransportState::default();
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };

        let (subscription, events) = open_native_subscription(
            root,
            &state,
            &route,
            json!({
                "schemaVersion": 1,
                "interactionSessionId": "interaction-1"
            }),
        )
        .await
        .unwrap();
        let delivered = tokio::task::spawn_blocking(move || {
            let first = events.recv_timeout(std::time::Duration::from_secs(5));
            (first, events)
        })
        .await
        .unwrap();
        let (first, events) = delivered;
        let first = first.expect("the backend's change reaches the native caller");
        assert_eq!(first["kind"], "event");
        assert_eq!(first["event"]["topic"], "agent_conversation.changed");

        assert_eq!(state.cancel_window_subscriptions("native"), 0);
        assert_eq!(state.subscriptions.entries.lock().unwrap().len(), 1);

        drop(subscription);
        assert!(state.subscriptions.entries.lock().unwrap().is_empty());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), server)
                .await
                .expect("dropping the native subscription closes its connection")
                .unwrap(),
            0
        );
        let ended = tokio::task::spawn_blocking(move || {
            events.recv_timeout(std::time::Duration::from_secs(5))
        })
        .await
        .unwrap();
        assert_eq!(ended, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }

    #[tokio::test]
    async fn local_eof_keeps_the_channel_and_resumes_future_events_after_one_recovery() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-recovery-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let catalog = local_catalog(&socket_path, "generation-1");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{catalog}\n").as_bytes(),
            false,
        );
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let mut request_ids = Vec::new();
            for attempt in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let request_id = request["requestId"].as_str().unwrap().to_string();
                request_ids.push(request_id.clone());
                stream
                    .get_mut()
                    .write_all(&initial_response(&request_id, "generation-1"))
                    .await
                    .unwrap();
                if attempt == 1 {
                    let mut notification = event(&request_id, "generation-1");
                    notification.push(b'\n');
                    stream.get_mut().write_all(&notification).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
            request_ids
        });
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let selected = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        let (recovery, mut incidents) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                selected.profile.clone(),
            );
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        let (event_sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let initial = open_subscription(
            root,
            &state,
            &route,
            "subscription-1",
            "window-1",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1"
                }),
            )
            .unwrap(),
            Channel::new(move |body| {
                if let InvokeResponseBody::Json(source) = body {
                    let _ = event_sender.send(serde_json::from_str::<Value>(&source)?);
                }
                Ok(())
            }),
        )
        .await
        .unwrap();
        assert_eq!(initial.backend_generation, "generation-1");
        let ticket = tokio::time::timeout(Duration::from_secs(1), incidents.recv())
            .await
            .unwrap()
            .unwrap()
            .ticket;
        assert_eq!(recovery.begin_recovery(&selected.profile).unwrap(), ticket);
        recovery.complete_for_test(&ticket, selected.profile.clone());
        let reset = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reset["event"]["topic"],
            "agent_conversation.reset_required"
        );
        let resumed = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resumed["kind"], "event");
        assert_eq!(resumed["subscriptionId"], "subscription-1");
        assert_eq!(state.cancel_window_subscriptions("window-1"), 1);
        let request_ids = server.await.unwrap();
        assert_eq!(request_ids.len(), 2);
        assert_eq!(request_ids[0], request_ids[1]);
    }

    /// A window subscription to the local fixture profile at `root`, with
    /// what its channel receives.
    async fn subscribed_window(
        root: &Path,
        state: &DureBackendTransportState,
    ) -> tokio::sync::mpsc::UnboundedReceiver<Value> {
        let (event_sender, events) = tokio::sync::mpsc::unbounded_channel();
        open_subscription(
            root,
            state,
            &DureBackendRouteV1::Selected {
                profile_id: Some("local".into()),
            },
            "subscription-1",
            "window-1",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({ "schemaVersion": 1, "interactionSessionId": "interaction-1" }),
            )
            .unwrap(),
            Channel::new(move |body| {
                if let InvokeResponseBody::Json(source) = body {
                    let _ = event_sender.send(serde_json::from_str::<Value>(&source)?);
                }
                Ok(())
            }),
        )
        .await
        .unwrap();
        events
    }

    /// A window's subscription to this computer's backend joins its start, as
    /// a request does (#4418): what the window follows is there with the
    /// backend, not after a pause that grew while it started. It ends with
    /// its window, and with a start that is given up.
    #[tokio::test]
    async fn a_subscription_joins_the_start_and_ends_with_its_window_or_a_failed_start() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-start-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let recovery =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::starting_for_test();
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let subscribe = |subscription_id: &'static str| {
            open_subscription(
                root,
                &state,
                &route,
                subscription_id,
                "window-1",
                SubscriptionRequest::new(
                    SUBSCRIBE_OPERATION,
                    json!({ "schemaVersion": 1, "interactionSessionId": "interaction-1" }),
                )
                .unwrap(),
                Channel::new(|_| Ok(())),
            )
        };
        // No profile is there yet to read.
        let gone = subscribe("subscription-gone");
        tokio::pin!(gone);
        for _ in 0..2 {
            assert!(
                tokio::time::timeout(Duration::from_millis(50), &mut gone)
                    .await
                    .is_err(),
                "a subscription must not fail while the backend starts"
            );
            recovery.start_attempt_failed_for_test();
        }
        assert_eq!(state.cancel_window_subscriptions("window-1"), 1);
        let error = tokio::time::timeout(Duration::from_secs(3), gone)
            .await
            .expect("a closed window leaves nothing waiting")
            .unwrap_err();
        assert_eq!(error.code, "backend_subscription_canceled");

        let failed = subscribe("subscription-failed");
        tokio::pin!(failed);
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut failed)
            .await
            .is_err());
        recovery.give_up_start_for_test();
        let error = tokio::time::timeout(Duration::from_secs(3), failed)
            .await
            .expect("a given-up start settles the subscription")
            .unwrap_err();
        assert_eq!(error.code, "backend_reconcile_failed");
        assert_eq!(state.cancel_window_subscriptions("window-1"), 0);
    }

    /// A key taken back from a profile's pinned copy reaches its open
    /// subscriptions: each connects again with the profile as it is now.
    /// Another profile's withdrawal leaves it alone.
    #[tokio::test]
    async fn a_withdrawal_from_its_profile_makes_a_subscription_connect_again() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-withdrawn-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let catalog = local_catalog(&socket_path, "generation-1");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{catalog}\n").as_bytes(),
            false,
        );
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let (accepted, mut accepts) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let request_id = request["requestId"].as_str().unwrap().to_string();
                stream
                    .get_mut()
                    .write_all(&initial_response(&request_id, "generation-1"))
                    .await
                    .unwrap();
                accepted.send(()).unwrap();
                held.push(stream);
            }
            held
        });
        let state = DureBackendTransportState::default();
        let mut events = subscribed_window(root, &state).await;
        accepts.recv().await.unwrap();

        connect_again_without_withdrawn_keys(&state.subscriptions, &["remote-a".into()]);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), accepts.recv())
                .await
                .is_err(),
            "another profile's withdrawal connected it again"
        );

        connect_again_without_withdrawn_keys(&state.subscriptions, &["local".into()]);
        tokio::time::timeout(Duration::from_secs(5), accepts.recv())
            .await
            .expect("the subscription connects again")
            .unwrap();
        let reset = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reset["event"]["topic"], "agent_conversation.reset_required");
        assert_eq!(state.cancel_window_subscriptions("window-1"), 1);
        drop(server.await.unwrap());
    }

    /// One whose profile can't connect any more ends, and says why.
    #[tokio::test]
    async fn a_subscription_whose_profile_no_longer_connects_ends_with_why() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-refused-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let catalog = local_catalog(&socket_path, "generation-1");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{catalog}\n").as_bytes(),
            false,
        );
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let request_id = request["requestId"].as_str().unwrap().to_string();
            stream
                .get_mut()
                .write_all(&initial_response(&request_id, "generation-1"))
                .await
                .unwrap();
            // Nothing answers there any more.
            drop(listener);
            stream
        });
        let state = DureBackendTransportState::default();
        let mut events = subscribed_window(root, &state).await;
        let held = server.await.unwrap();
        std::fs::remove_file(&socket_path).unwrap();

        connect_again_without_withdrawn_keys(&state.subscriptions, &["local".into()]);

        let ended = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended["kind"], "error");
        assert_eq!(ended["subscriptionId"], "subscription-1");
        for _ in 0..50 {
            if state.subscriptions.entries.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(state.subscriptions.entries.lock().unwrap().is_empty());
        drop(held);
    }

    #[tokio::test]
    async fn selected_subscription_follows_a_new_generation_without_waiting_for_old_eof() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-selected-generation-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let first_socket = root.join("backend-1.sock");
        let second_socket = root.join("backend-2.sock");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{}\n", local_catalog(&first_socket, "generation-1")).as_bytes(),
            false,
        );
        let first_listener = tokio::net::UnixListener::bind(&first_socket).unwrap();
        let root_for_server = root.to_path_buf();
        let second_socket_for_catalog = second_socket.clone();
        let first_server = tokio::spawn(async move {
            let (stream, _) = first_listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let request_id = request["requestId"].as_str().unwrap().to_owned();
            let next_catalog = root_for_server.join("backend-profiles.next.json");
            write_owner_file(
                &next_catalog,
                format!(
                    "{}\n",
                    local_catalog(&second_socket_for_catalog, "generation-2")
                )
                .as_bytes(),
                false,
            );
            std::fs::rename(next_catalog, root_for_server.join("backend-profiles.json")).unwrap();
            stream
                .get_mut()
                .write_all(&initial_response(&request_id, "generation-1"))
                .await
                .unwrap();
            let mut trailing = String::new();
            stream.read_line(&mut trailing).await.unwrap();
            request_id
        });
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let selected = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        let (recovery, mut incidents) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                selected.profile.clone(),
            );
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        let (event_sender, mut events) = tokio::sync::mpsc::unbounded_channel();

        let initial = open_subscription(
            root,
            &state,
            &route,
            "subscription-1",
            "window-1",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1"
                }),
            )
            .unwrap(),
            Channel::new(move |body| {
                if let InvokeResponseBody::Json(source) = body {
                    let _ = event_sender.send(serde_json::from_str::<Value>(&source)?);
                }
                Ok(())
            }),
        )
        .await
        .unwrap();
        assert_eq!(initial.backend_generation, "generation-1");

        let ticket = tokio::time::timeout(Duration::from_secs(1), incidents.recv())
            .await
            .unwrap()
            .unwrap()
            .ticket;
        let second_listener = tokio::net::UnixListener::bind(&second_socket).unwrap();
        let second_server = tokio::spawn(async move {
            let (stream, _) = second_listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let request_id = request["requestId"].as_str().unwrap().to_owned();
            stream
                .get_mut()
                .write_all(&initial_response(&request_id, "generation-2"))
                .await
                .unwrap();
            let mut trailing = String::new();
            stream.read_line(&mut trailing).await.unwrap();
            request_id
        });
        let next = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        recovery.complete_for_test(&ticket, next.profile);

        let reset = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reset["event"]["topic"], "agent_conversation.reset_required");
        assert_eq!(reset["backendGeneration"], "generation-2");

        assert_eq!(state.cancel_window_subscriptions("window-1"), 1);
        let first_request_id = tokio::time::timeout(Duration::from_secs(1), first_server)
            .await
            .unwrap()
            .unwrap();
        let second_request_id = tokio::time::timeout(Duration::from_secs(1), second_server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_request_id, second_request_id);
    }

    #[tokio::test]
    async fn exact_local_generation_recovery_ends_the_stale_subscription() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-generation-recovery-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let first_socket = root.join("backend-1.sock");
        let second_socket = root.join("backend-2.sock");
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!("{}\n", local_catalog(&first_socket, "generation-1")).as_bytes(),
            false,
        );
        let first_listener = tokio::net::UnixListener::bind(&first_socket).unwrap();
        let first_server = tokio::spawn(async move {
            let (stream, _) = first_listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let request_id = request["requestId"].as_str().unwrap();
            stream
                .get_mut()
                .write_all(&initial_response(request_id, "generation-1"))
                .await
                .unwrap();
        });
        let selected_route = DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let selected =
            route_authority::select(root, &RuntimeConfig::default(), &selected_route).unwrap();
        let route = DureBackendRouteV1::Exact {
            authority: route_authority::authority_for(&selected),
        };
        let (recovery, mut incidents) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                selected.profile.clone(),
            );
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        let (event_sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let initial = open_subscription(
            root,
            &state,
            &route,
            "subscription-1",
            "window-1",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1"
                }),
            )
            .unwrap(),
            Channel::new(move |body| {
                if let InvokeResponseBody::Json(source) = body {
                    let _ = event_sender.send(serde_json::from_str::<Value>(&source)?);
                }
                Ok(())
            }),
        )
        .await
        .unwrap();
        assert_eq!(initial.backend_generation, "generation-1");
        first_server.await.unwrap();
        let ticket = tokio::time::timeout(Duration::from_secs(1), incidents.recv())
            .await
            .unwrap()
            .unwrap()
            .ticket;
        let next_catalog = root.join("backend-profiles.next.json");
        write_owner_file(
            &next_catalog,
            format!("{}\n", local_catalog(&second_socket, "generation-2")).as_bytes(),
            false,
        );
        std::fs::rename(next_catalog, root.join("backend-profiles.json")).unwrap();
        let next =
            route_authority::select(root, &RuntimeConfig::default(), &selected_route).unwrap();
        recovery.complete_for_test(&ticket, next.profile);

        let error = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(error["kind"], "error");
        assert_eq!(error["error"]["code"], "backend_transport_authority_changed");
        assert!(
            tokio::time::timeout(Duration::from_millis(100), incidents.recv())
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), async {
            while !state.subscriptions.entries.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    /// A subscription over SSH connects again once its profile's pinned copy
    /// holds other keys or none it can read; a copy written again with the
    /// same keys, and a profile on this computer, leave it be (#2232).
    #[test]
    fn a_copy_that_pins_other_keys_ends_a_link_opened_under_it() {
        let opened = dure_backend_client::test_support::ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let mut rewritten = opened.clone();
        let references = rewritten.ssh_references.as_mut().unwrap();
        references.known_hosts_file.state.inode += 1;
        references.known_hosts_file.state.changed_seconds += 1;
        assert!(!pinned_copy_changed(&opened, Ok(rewritten.clone())));

        rewritten
            .ssh_references
            .as_mut()
            .unwrap()
            .known_hosts_file
            .digest = [1; 32];
        assert!(pinned_copy_changed(&opened, Ok(rewritten)));
        assert!(pinned_copy_changed(
            &opened,
            Err(DureBackendTransportError::new(
                "backend_transport_host_key_not_pinned",
                "the backend profile pins no host key",
            ))
        ));
        let mut local = opened.clone();
        local.ssh_references = None;
        assert!(!pinned_copy_changed(
            &local,
            Err(DureBackendTransportError::new("x", "y"))
        ));
    }

    #[tokio::test]
    async fn ssh_subscription_releases_material_and_reaps_child_when_its_window_closes() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-subscription-ssh-material-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let known_hosts = root.join("known-hosts");
        write_owner_file(&known_hosts, b"fixture-host key\n", false);
        let material_log = root.join("material.log");
        let pid_log = root.join("pid.log");
        let fake_ssh = root.join("ssh-fixture");
        write_owner_file(
            &fake_ssh,
            format!(
                r#"#!/bin/sh
known_hosts_file=''
for argument in "$@"; do
  case "$argument" in
    UserKnownHostsFile=*) known_hosts_file=${{argument#UserKnownHostsFile=}} ;;
  esac
done
printf '%s\n' "$known_hosts_file" > '{}'
printf '%s\n' "$$" > '{}'
while IFS= read -r line; do
  request_id=$(printf '%s\n' "$line" | sed -E 's/.*"requestId":"([^"]+)".*/\1/')
  observed_at_ms=$(($(date +%s) * 1000))
  printf '{{"schemaVersion":1,"apiVersion":"dure.backend-transport/v1","kind":"dure.backend.response","requestId":"%s","backend":{{"id":"remote-backend","generation":"remote-v1","protocol":{{"major":1,"minor":0}},"capabilities":["agent_conversation.subscribe.v7","backend.connection.persistent"],"observedAtMs":%s}},"result":{{"schemaVersion":1}}}}\n' "$request_id" "$observed_at_ms"
done
"#,
                material_log.display(),
                pid_log.display(),
            )
            .as_bytes(),
            true,
        );
        write_owner_file(
            &root.join("backend-profiles.json"),
            format!(
                "{}\n",
                json!({
                    "schemaVersion": 1,
                    "kind": "dure.backend_profiles",
                    "profiles": [{
                        "id": "remote",
                        "default": true,
                        "transport": {
                            "kind": "ssh",
                            "host": "build.example.test",
                            "port": 22,
                            "user": "dure_runner",
                            "endpoint": { "kind": "tcp", "host": "127.0.0.1", "port": 4681 }
                        },
                        "auth": { "kind": "ssh_agent" },
                        "trust": {
                            "kind": "known_hosts",
                            "reference": "known-hosts-profile:remote"
                        },
                        "expected": {
                            "backendId": "remote-backend",
                            "generation": "remote-v1",
                            "protocol": {
                                "minimum": { "major": 1, "minor": 0 },
                                "maximum": { "major": 1, "minor": 0 }
                            },
                            "capabilities": [
                                "agent_conversation.subscribe.v7",
                                "backend.connection.persistent"
                            ]
                        }
                    }]
                })
            )
            .as_bytes(),
            false,
        );
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                ssh_command: fake_ssh,
                route_command: None,
                profile_selector_override: Some("remote".into()),
                ssh_reference_profile_override: Some("remote".into()),
                known_hosts_override: Some(known_hosts),
                identity_override: None,
            },
            ..DureBackendTransportState::default()
        };
        let route = DureBackendRouteV1::Selected {
            profile_id: Some("remote".into()),
        };
        let initial = open_subscription(
            root,
            &state,
            &route,
            "subscription-1",
            "window-1",
            SubscriptionRequest::new(
                SUBSCRIBE_OPERATION,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1"
                }),
            )
            .unwrap(),
            Channel::new(|_| Ok(())),
        )
        .await
        .unwrap();
        assert_eq!(initial.backend_id, "remote-backend");
        let pinned_known_hosts = std::path::PathBuf::from(
            std::fs::read_to_string(&material_log).unwrap().trim(),
        );
        let material_owner = pinned_known_hosts.parent().unwrap();
        let pid = std::fs::read_to_string(&pid_log)
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap();
        let material_was_released = !material_owner.exists();
        let child_was_alive = unsafe { libc::kill(pid, 0) } == 0;

        assert_eq!(state.cancel_window_subscriptions("window-1"), 1);
        let deadline = Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(material_was_released);
        assert!(child_was_alive);
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "window retirement must reap the exact SSH subscription child"
        );
    }
}
