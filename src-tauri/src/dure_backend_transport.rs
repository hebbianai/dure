//! The desktop app's side of the backend transport: one request queue, a
//! cached persistent connection per profile, window subscriptions and the
//! commands the webview calls.
//!
//! Reading the profile catalog, pinning SSH materials, the SSH argv and the
//! connection itself belong to `dure-backend-client`, which the control plane
//! uses too. Domain merge and retry policy stays in each web client, while the
//! daemonless CLI keeps its independent one-shot transport.

pub(crate) mod alone;
mod one_machine;
mod operation_capability;
mod profile_fit;
mod proven_servers;
pub(crate) mod subscription;

pub(crate) use one_machine::OneMachine;
#[cfg(test)]
pub(crate) use operation_capability::operation_capability;
use operation_capability::{
    account_usage_by_agent_optional, declared_form, operation_body_capability,
    schedule_account_keep, schedule_progress, schedule_removal_pause, turn_notice, window_may_send,
    WindowRefusal, ACCOUNT_USAGE_BY_AGENT, ACCOUNT_USAGE_BY_AGENT_OPERATION,
};
pub(crate) use proven_servers::ProvenServer;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use crate::ssh::route::remove_left_route_folders;
use dure_app::{
    is_durable_agent_observation, AgentInputOriginV1, AGENT_PERSON_INPUT_CAPABILITY_V1,
};
use dure_backend_client::pinned_keys::PinnedKey;
// The app's transport, its subscriptions and its tests use the client's
// profile, wire and connection items as their own.
pub(crate) use dure_backend_client::*;
pub use dure_backend_client::{
    DureBackendRouteAuthorityV1, DureBackendRouteV1, DureBackendTransportResult,
};
use dure_phone_hub::agent_chat::ChatHint;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::State;
use tokio::sync::{broadcast, Mutex, Semaphore};
use tokio::time::{timeout_at, Instant};

/// Removes the temporary SSH folders earlier runs left, of backend connections
/// and of routes through jump hosts, off the main thread,
/// and says how many there were.
pub(crate) fn remove_left_ssh_folders_in_background() {
    let spawned = std::thread::Builder::new()
        .name("ssh-folders".into())
        .spawn(|| match remove_left_ssh_folders() + remove_left_route_folders() {
            0 => {}
            count => eprintln!("[backend] removed {count} temporary SSH folders earlier runs left"),
        });
    if let Err(error) = spawned {
        eprintln!("[backend] could not look for temporary SSH folders: {error}");
    }
}

const SUBSCRIBE_CAPABILITY: &str = "agent_conversation.subscribe.v7";

const MAX_QUEUE_COUNT: usize = 32;
const MAX_QUEUE_KIB: usize = 2 * 1024;
/// Removals of backends a waiting request may fall behind on.
const MAX_REMOVED_NOTICES: usize = 16;

struct CachedConnection {
    selected: SelectedProfile,
    connection: PersistentConnection,
    /// The one key it is held to, if it is.
    only_key: Option<PinnedKey>,
}

/// Which of a profile's kept connections a request goes over. Each serves one request
/// at a time, and a watch waits at the backend for something to happen: it has one of its
/// own, so that no other request has to connect anew beside it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Line {
    Requests,
    Watch,
}

impl Line {
    const ALL: [Self; 2] = [Self::Requests, Self::Watch];

    fn of(operation: &str) -> Self {
        match operation {
            "team.personal_watch" => Self::Watch,
            _ => Self::Requests,
        }
    }
}

type ConnectionCell = Arc<Mutex<Option<CachedConnection>>>;

pub struct DureBackendTransportState {
    pub(crate) shared_project: StdMutex<Option<crate::folder_trust::SharedRefusal>>,
    queue_slots: Arc<Semaphore>,
    queue_bytes: Arc<Semaphore>,
    connections: StdMutex<BTreeMap<(String, Line), ConnectionCell>>,
    subscriptions: Arc<subscription::ActiveSubscriptions>,
    /// The profiles of each backend that a removal has just stopped.
    removed: broadcast::Sender<Arc<[String]>>,
    proven: proven_servers::ProvenServers,
    config: RuntimeConfig,
    recovery: crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle,
}

impl Default for DureBackendTransportState {
    fn default() -> Self {
        Self {
            shared_project: StdMutex::default(),
            queue_slots: Arc::new(Semaphore::new(MAX_QUEUE_COUNT)),
            queue_bytes: Arc::new(Semaphore::new(MAX_QUEUE_KIB)),
            connections: StdMutex::new(BTreeMap::new()),
            subscriptions: Arc::new(subscription::ActiveSubscriptions::default()),
            removed: broadcast::channel(MAX_REMOVED_NOTICES).0,
            proven: proven_servers::ProvenServers::default(),
            config: RuntimeConfig::default(),
            recovery: crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::disabled(),
        }
    }
}

fn local_liveness_failure(
    selected: &SelectedProfile,
    error: &DureBackendTransportError,
) -> bool {
    matches!(&selected.profile.transport, ProfileTransport::Local { .. })
        && matches!(
            error.code.as_str(),
            BACKEND_NOT_CONNECTED
                | "backend_transport_timeout"
                | "backend_transport_unavailable"
                | "backend_transport_eof"
        )
}

fn coordinator_error(
    error: crate::dure_backend_coordinator::BackendCoordinatorError,
) -> DureBackendTransportError {
    DureBackendTransportError::new(error.0, error.1)
}

fn queue_timeout(message: &str) -> DureBackendTransportError {
    DureBackendTransportError::new("backend_transport_queue_timeout", message)
}

fn queue_unavailable() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_state_unavailable",
        "the backend request queue is unavailable",
    )
}

#[derive(Clone, Copy)]
struct SupportedOperation<'a> {
    name: &'a str,
    capability: &'static str,
    durable_observation: bool,
    hint: Option<ChatHint>,
    /// Asked right before each time the backend gets it. None: it always is wanted.
    wanted: Option<&'a Wanted>,
}

/// Whether whoever asked for a request still wants it: a phone's ends with its pairing.
pub(crate) type Wanted = dyn Fn() -> bool + Send + Sync;

/// How often it is asked while a connection is made for the request.
const WANTED_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

/// Answers once the request is not wanted any more.
async fn given_up(wanted: &Wanted) {
    while wanted() {
        tokio::time::sleep(WANTED_INTERVAL).await;
    }
}

fn not_wanted() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_not_wanted",
        "whoever asked for the backend request gave it up",
    )
}

impl<'a> SupportedOperation<'a> {
    fn required(
        self,
        selected: &SelectedProfile,
        body: &Value,
    ) -> Result<Vec<&'static str>, DureBackendTransportError> {
        let declared = &selected.profile.expected.capabilities;
        if self.name == ACCOUNT_USAGE_BY_AGENT_OPERATION {
            let mut required = required_capabilities(selected, ACCOUNT_USAGE_BY_AGENT)?;
            if self.capability != ACCOUNT_USAGE_BY_AGENT {
                required_capabilities(selected, self.capability)?;
                required.push(self.capability);
            }
            for extra in account_usage_by_agent_optional(body, declared) {
                if !required.contains(&extra) {
                    required.push(extra);
                }
            }
            return Ok(required);
        }
        let mut required =
            required_capabilities(selected, declared_form(self.capability, declared))?;
        if let Some(selection) = self
            .hint
            .and_then(|hint| hint.selection_capability(self.name, declared))
        {
            required.push(selection);
        }
        if let Some(progress) = schedule_progress(self.name, declared) {
            required.push(progress);
        }
        if let Some(keep) = schedule_account_keep(self.name, declared) {
            required.push(keep);
        }
        if let Some(removal_pause) = schedule_removal_pause(self.name, declared) {
            required.push(removal_pause);
        }
        if let Some(notice) = turn_notice(self.name, declared) {
            required.push(notice);
        }
        if let Some(choice) = launch_choice_capability(self.name, body) {
            required_capabilities(selected, choice)?;
            required.push(choice);
        }
        if self.name == dure_app::AGENT_START_QUEUE_ENQUEUE_OPERATION && !body["issue"].is_null() {
            // A batched start can have the wake policy as its primary capability.
            for capability in dure_app::agent_start_queue_capabilities(self.name, body) {
                if !required.contains(&capability) {
                    required_capabilities(selected, capability)?;
                    required.push(capability);
                }
            }
        }
        Ok(required)
    }

    fn parse(name: &'a str, body: &Value) -> Result<Self, DureBackendTransportError> {
        let capability = operation_body_capability(name, body).ok_or_else(|| {
            DureBackendTransportError::new(
                "backend_transport_operation_unsupported",
                "the requested backend operation is unsupported",
            )
        })?;
        Ok(Self {
            name,
            capability,
            durable_observation: is_durable_agent_observation(name),
            hint: None,
            wanted: None,
        })
    }
}

/// Waits until the backend of `profile_id` is one that a removal has stopped.
async fn backend_removed(notices: &mut broadcast::Receiver<Arc<[String]>>, profile_id: &str) {
    loop {
        match notices.recv().await {
            Ok(removed) if removed.iter().any(|removed| removed == profile_id) => return,
            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

async fn retire_connection(cached: &mut Option<CachedConnection>) {
    if let Some(cached) = cached.take() {
        cached.connection.close().await;
    }
}

impl DureBackendTransportState {
    pub(crate) fn with_recovery(
        recovery: crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle,
    ) -> Self {
        Self {
            recovery,
            // The Hmux of this very release carries a profile that follows
            // an SSH config alias along the alias's route
            // (`hmux ssh-route-stdio`).
            config: RuntimeConfig {
                route_command: crate::hmux::bundled_hmux_cli(),
                ..RuntimeConfig::default()
            },
            ..Self::default()
        }
    }

    pub(crate) fn cancel_window_subscriptions(&self, owner_window: &str) -> usize {
        subscription::cancel_window_subscriptions(&self.subscriptions, owner_window)
    }

    /// Ends this app's own links to the backend profiles `profile_ids`, whose
    /// pinned host key was taken back: each one's cached request connection
    /// closes, once a request still on it is answered, and each of its
    /// subscriptions connects again with the profile as it is now, which a
    /// copy without the key refuses.
    pub(crate) async fn end_links_of_withdrawn_profiles(&self, profile_ids: &[String]) {
        subscription::connect_again_without_withdrawn_keys(&self.subscriptions, profile_ids);
        for cell in self.take_connection_cells(profile_ids) {
            retire_connection(&mut *cell.lock().await).await;
        }
    }

    fn take_connection_cells(&self, profile_ids: &[String]) -> Vec<ConnectionCell> {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        profile_ids
            .iter()
            .flat_map(|profile_id| Line::ALL.map(|line| (profile_id.clone(), line)))
            .filter_map(|kept| connections.remove(&kept))
            .collect()
    }

    /// Ends this app's own links to the backend of `profile_id`, which a
    /// removal has just stopped (#2245). What serves them on the server runs
    /// from the release that the removal deletes next, and an older one ends
    /// only with its link. Nothing there answers any more, so a request still
    /// waiting on one ends too. The other profiles under `root` that reach the
    /// same account go with it, as the removal takes them all.
    pub(crate) async fn end_links_of_removed_backend(&self, root: &Path, profile_id: &str) {
        let profile_ids: Arc<[String]> = profiles_of_same_account(root, profile_id).into();
        // Taken before the notice: a request that has one of these heard it, and
        // a later one connects anew, to a backend that no longer answers.
        let cells = self.take_connection_cells(&profile_ids);
        // No receiver: no request waits.
        let _ = self.removed.send(Arc::clone(&profile_ids));
        subscription::connect_again_without_withdrawn_keys(&self.subscriptions, &profile_ids);
        for cell in cells {
            retire_connection(&mut *cell.lock().await).await;
        }
    }

    /// The host key each server proved to this app, by its profile, as that
    /// changes.
    pub(crate) fn proven_servers(
        &self,
    ) -> tokio::sync::watch::Receiver<BTreeMap<String, ProvenServer>> {
        self.proven.follow()
    }

    fn prune_connection_cells(
        &self,
        retained_profile_ids: &BTreeSet<String>,
    ) -> Result<(), DureBackendTransportError> {
        let mut connections = self.connections.lock().map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_state_unavailable",
                "the backend transport state is unavailable",
            )
        })?;
        connections.retain(|(profile_id, _), _| retained_profile_ids.contains(profile_id));
        Ok(())
    }

    fn connection_cell(
        &self,
        profile_id: &str,
        line: Line,
    ) -> Result<ConnectionCell, DureBackendTransportError> {
        let mut connections = self.connections.lock().map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_state_unavailable",
                "the backend transport state is unavailable",
            )
        })?;
        let kept = (profile_id.to_owned(), line);
        if let Some(connection) = connections.get(&kept) {
            return Ok(Arc::clone(connection));
        }
        if connections.len() >= MAX_PROFILES * Line::ALL.len() {
            return Err(DureBackendTransportError::new(
                "backend_transport_profile_capacity",
                "the backend connection profile capacity is exhausted",
            ));
        }
        let connection = Arc::new(Mutex::new(None));
        connections.insert(kept, Arc::clone(&connection));
        Ok(connection)
    }

    /// One request on a profile's selected backend for a native caller (the
    /// phone hub's chat, `hub::agent_chat`), answered with the operation's
    /// result. The same admission, capability check and recovery as a
    /// request from the screen. `input_origin` marks a phone's message as the
    /// person's own ([`Self::request`]).
    pub(crate) async fn request_result(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        input_origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, DureBackendTransportError> {
        self.request_result_while(
            profile_id,
            operation,
            body,
            input_origin.map(ChatHint::Input),
            None,
        )
        .await
    }

    /// [`Self::request_result`] for as long as `wanted` says so: waiting for the
    /// backend, or for a connection to it, takes a while.
    pub(crate) async fn request_result_while(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        hint: Option<ChatHint>,
        wanted: Option<&Wanted>,
    ) -> Result<Value, DureBackendTransportError> {
        let route = DureBackendRouteV1::Selected {
            profile_id: Some(profile_id.to_string()),
        };
        let mut guarded = Wiped::request(operation, body);
        self.request_while(
            &app_root()?,
            &route,
            operation,
            guarded.take(),
            hint,
            wanted,
        )
        .await
        .map(|response| response.result)
    }

    /// One conversation subscription on a profile's selected backend for a
    /// native caller (the phone hub's chat watch, `hub::agent_chat`): the
    /// screen's `agent_conversation.subscribe`, with its messages on the
    /// returned receiver. Dropping the subscription ends it.
    pub(crate) async fn subscribe_native(
        &self,
        profile_id: &str,
        body: Value,
    ) -> Result<
        (
            subscription::NativeSubscription,
            std::sync::mpsc::Receiver<Value>,
        ),
        DureBackendTransportError,
    > {
        let route = DureBackendRouteV1::Selected {
            profile_id: Some(profile_id.to_string()),
        };
        subscription::open_native_subscription(&app_root()?, self, &route, body).await
    }

    /// One request on `route`. `input_origin` marks turn input as the
    /// person's own, which reaches a backend that reads the mark.
    pub(crate) async fn request(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
        operation: &str,
        body: Value,
        input_origin: Option<AgentInputOriginV1>,
    ) -> Result<DureBackendTransportResult, DureBackendTransportError> {
        self.request_while(
            root,
            route,
            operation,
            body,
            input_origin.map(ChatHint::Input),
            None,
        )
        .await
    }

    /// Waits while this computer's backend starts, unless `route` leads to a
    /// server, which doesn't depend on it (#4418).
    async fn join_start(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
    ) -> Result<(), DureBackendTransportError> {
        if dure_backend_client::names_server(root, &self.config, route.profile_id()) {
            return Ok(());
        }
        self.recovery
            .wait_for_startup()
            .await
            .map_err(coordinator_error)
    }

    /// The exact backend `route` leads to now. A backend that still starts may
    /// come up as another one, after an update for example, so what is asked
    /// for during the start is answered with the one that started.
    async fn assert_route(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
    ) -> Result<DureBackendRouteAuthorityV1, DureBackendTransportError> {
        self.join_start(root, route).await?;
        let selected = route_authority::select(root, &self.config, route)?;
        Ok(route_authority::authority_for(&selected))
    }

    async fn request_while(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
        operation: &str,
        body: Value,
        hint: Option<ChatHint>,
        wanted: Option<&Wanted>,
    ) -> Result<DureBackendTransportResult, DureBackendTransportError> {
        let guarded = Wiped::request(operation, body);
        let body = &guarded.0;
        let operation = SupportedOperation {
            hint,
            wanted,
            ..SupportedOperation::parse(operation, body)?
        };
        if !body.is_object() {
            return Err(DureBackendTransportError::new(
                "backend_transport_invalid_request",
                "the backend request body is invalid",
            ));
        }
        self.join_start(root, route).await?;
        let mut selected = route_authority::select(root, &self.config, route)?;
        // A single-use submission retains its identity across local recovery.
        let alone_id = (served_alone(operation.name)
            || kept_for_the_person(operation.name).is_some())
        .then(request_id)
        .transpose()?;
        let mut prior_failure = None;
        let follows_selected_generation =
            operation.durable_observation && matches!(route, DureBackendRouteV1::Selected { .. });
        loop {
            if !operation.durable_observation {
                self.recovery
                    .wait_before_request(&selected.profile)
                    .await
                    .map_err(coordinator_error)?;
            }
            selected = route_authority::select(root, &self.config, route)?;
            let alone = alone_id.as_ref().filter(|_| {
                served_alone(operation.name) || alone::app_answers(&selected, operation.name)
            });
            let answer = if let Some(id) = alone {
                self.request_alone(root, route, &selected, operation, body, id)
                    .await
            } else {
                self.request_selected(
                    root,
                    route,
                    &selected,
                    operation,
                    body,
                    follows_selected_generation,
                )
                .await
            };
            match answer {
                Ok(result) => return Ok(result),
                Err(error)
                    if prior_failure.is_none() && local_liveness_failure(&selected, &error) =>
                {
                    let Some(ticket) = self.recovery.begin_recovery(&selected.profile) else {
                        return Err(error);
                    };
                    self.recovery
                        .wait_for_recovery(&ticket)
                        .await
                        .map_err(coordinator_error)?;
                    selected = route_authority::select(root, &self.config, route)?;
                    prior_failure = Some(error);
                }
                Err(error) if alone_id.is_some() => {
                    return Err(error.isolated_failure(prior_failure));
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn request_selected(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
        selected: &SelectedProfile,
        operation: SupportedOperation<'_>,
        body: &Value,
        follows_selected_generation: bool,
    ) -> Result<DureBackendTransportResult, DureBackendTransportError> {
        let input_origin =
            declared_input_origin(selected, operation.hint.and_then(ChatHint::input_origin));
        let mut required_capabilities = operation.required(selected, body)?;
        if input_origin.is_some() {
            required_capabilities.push(AGENT_PERSON_INPUT_CAPABILITY_V1);
        }
        let request_id = request_id()?;
        let request_source = serialize_request(
            selected,
            &request_id,
            operation.name,
            body,
            &required_capabilities,
            input_origin,
        )?;
        let request_kib = request_source.len().div_ceil(1024) as u32;
        self.prune_connection_cells(&selected.catalog_profile_ids)?;
        self.proven
            .keep_only(selected, &selected.catalog_profile_ids);
        // Before it has a connection that a removal may end.
        let mut removed = self.removed.subscribe();
        let connection = self.connection_cell(&selected.profile.id, Line::of(operation.name))?;
        let deadline = Instant::now() + selected.profile.deadline();
        let queue_slot = timeout_at(deadline, Arc::clone(&self.queue_slots).acquire_owned())
            .await
            .map_err(|_| queue_timeout("the backend request queue exceeded its deadline"))?
            .map_err(|_| queue_unavailable())?;
        let queue_bytes = timeout_at(
            deadline,
            Arc::clone(&self.queue_bytes).acquire_many_owned(request_kib),
        )
        .await
        .map_err(|_| queue_timeout("the backend request byte queue exceeded its deadline"))?
        .map_err(|_| queue_unavailable())?;
        // persistent_v1 serves one request at a time on each connection. Keep
        // one reusable connection per profile and `Line`, but give an overlapping
        // caller its own exchange under the same global count and byte permits.
        let (mut cached, reusable) = match connection.try_lock_owned() {
            Ok(cached) => (cached, true),
            Err(_) => (Arc::new(Mutex::new(None)).lock_owned().await, false),
        };
        if cached
            .as_ref()
            .is_some_and(|connection| !connection.selected.same_connection_identity(selected))
        {
            retire_connection(&mut cached).await;
        }
        let mut last_error = None;
        let mut connected_before = false;
        let mut not_proved = false;
        for attempt in 0..=2 {
            // One over SSH is there before it has signed in, and what it is handed
            // waits in it until then.
            let fresh = cached.is_none();
            if fresh {
                // Only the first new connection is held to one key
                // (`proven_servers`).
                let only_key = match std::mem::replace(&mut connected_before, true) {
                    false => self.proven.key_to_try(selected),
                    true => None,
                };
                let connection = match &only_key {
                    Some(key) => {
                        PersistentConnection::connect_pinned_to(
                            selected,
                            &self.config,
                            deadline,
                            key,
                        )
                        .await?
                    }
                    None => PersistentConnection::connect(selected, &self.config, deadline).await?,
                };
                *cached = Some(CachedConnection {
                    selected: selected.clone(),
                    connection,
                    only_key,
                });
            }
            if operation.wanted.is_some_and(|wanted| !wanted()) {
                if fresh {
                    // The next one would find it there and take it for signed in.
                    retire_connection(&mut cached).await;
                }
                return Err(not_wanted());
            }
            let connection = &mut cached
                .as_mut()
                .expect("connection was initialized")
                .connection;
            let exchange = async {
                tokio::select! {
                    biased;
                    response = connection.exchange(&request_source, deadline) => (response, false),
                    () = backend_removed(&mut removed, &selected.profile.id) => (
                        Err(DureBackendTransportError::new(
                            "backend_transport_unavailable",
                            "the backend was removed while the request waited",
                        )),
                        true,
                    ),
                }
            };
            let response = match operation.wanted.filter(|_| fresh) {
                None => Some(exchange.await),
                Some(wanted) => tokio::select! {
                    biased;
                    () = given_up(wanted) => None,
                    response = exchange => Some(response),
                },
            };
            let Some((response, was_removed)) = response else {
                // What still waits in it goes with it.
                retire_connection(&mut cached).await;
                return Err(not_wanted());
            };
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    // `ssh` ended: the server holds another key, or there is no
                    // way to it. A try with all the keys says which.
                    let missed = fresh
                        && error.code == "backend_transport_ssh_failed"
                        && cached
                            .as_ref()
                            .is_some_and(|cached| cached.only_key.is_some());
                    not_proved |= missed;
                    retire_connection(&mut cached).await;
                    // Never replay an answer whose receipt was lost.
                    if let Some(unconfirmed) =
                        error.unconfirmed_ssh_answer(selected, operation.name)
                    {
                        return Err(unconfirmed);
                    }
                    // A replaced backend answers a new connection the same way,
                    // and a route that failed fails again: its reason would
                    // only be lost to the deadline.
                    let retry = (attempt == 0 || missed)
                        && !was_removed
                        && Instant::now() < deadline
                        && error.code != BACKEND_REPLACED_CODE
                        && !error.of_route();
                    last_error = Some(error);
                    if retry {
                        continue;
                    }
                    break;
                }
            };
            let parsed = parse_response(
                &response,
                &request_id,
                selected,
                &required_capabilities,
            );
            let handshake_failed = parsed.as_ref().is_err_and(|error| {
                matches!(
                    error.code.as_str(),
                    "backend_transport_malformed_response"
                        | "backend_transport_handshake_mismatch"
                        | BACKEND_REPLACED_CODE
                )
            });
            if handshake_failed {
                retire_connection(&mut cached).await;
            } else if let Some(cached) = cached.as_mut() {
                cached.connection.release_startup_materials();
            }
            let current = match selected_profile(root, &self.config, route.profile_id()) {
                Ok(current) => current,
                Err(error) => {
                    retire_connection(&mut cached).await;
                    return Err(error);
                }
            };
            if follows_selected_generation && !current.same_observation_target(selected) {
                retire_connection(&mut cached).await;
                return Err(DureBackendTransportError::new(
                    "backend_transport_target_changed",
                    "the selected backend target changed while the request was in flight",
                ));
            }
            if !follows_selected_generation && !current.same_connection_identity(selected) {
                retire_connection(&mut cached).await;
                return Err(DureBackendTransportError::new(
                    "backend_transport_generation_changed",
                    "the selected backend changed while the request was in flight",
                ));
            }
            if !handshake_failed {
                let held_to = cached.as_ref().and_then(|cached| cached.only_key.as_ref());
                if let Some(key) = held_to {
                    self.proven.proved(selected, key);
                } else if not_proved {
                    self.proven.did_not_prove(selected);
                }
            }
            if !reusable {
                retire_connection(&mut cached).await;
            }
            drop(queue_bytes);
            drop(queue_slot);
            return parsed;
        }
        drop(queue_bytes);
        drop(queue_slot);
        Err(last_error.unwrap_or_else(|| {
            DureBackendTransportError::new(
                "backend_transport_unavailable",
                "the backend request failed",
            )
        }))
    }

    #[cfg(all(test, unix))]
    async fn close(&self) {
        let connections = self
            .connections
            .lock()
            .map(|mut connections| std::mem::take(&mut *connections))
            .unwrap_or_default();
        for (_, connection) in connections {
            let mut cached = connection.lock().await;
            retire_connection(&mut cached).await;
        }
    }

    #[cfg(all(test, unix))]
    async fn has_cached_connection(&self, profile_id: &str) -> bool {
        let connection = self
            .connections
            .lock()
            .ok()
            .and_then(|connections| {
                connections
                    .get(&(profile_id.to_owned(), Line::Requests))
                    .cloned()
            });
        match connection {
            Some(connection) => connection.lock().await.is_some(),
            None => false,
        }
    }
}

/// Each backend profile of this app's root that loses a pinned host key in
/// Dure (`ssh::accepted`) also loses this app's own links to it: its cached
/// request connection closes and its subscriptions connect again, which its
/// copy now refuses. A session already attached through it (`dure attach`,
/// its own process) stays until it closes, as the key popover says.
pub(crate) fn end_links_of_profiles_that_lose_a_key(app: &tauri::AppHandle) {
    use tauri::Manager as _;
    let app = app.clone();
    crate::ssh::accepted::tell_lost_to(move |root, profiles| {
        if !app_root().is_ok_and(|own| own == root) {
            return;
        }
        let app = app.clone();
        let profiles = profiles.to_vec();
        tauri::async_runtime::spawn(async move {
            if let Some(transport) = app.try_state::<DureBackendTransportState>() {
                transport.end_links_of_withdrawn_profiles(&profiles).await;
            }
        });
    });
}

/// The Dure application root every backend request resolves profiles in.
pub(super) fn app_root() -> Result<PathBuf, DureBackendTransportError> {
    crate::app_home::app_root_resolution()
        .map(|(root, _)| root)
        .map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_profile_unavailable",
                "the Dure application root is unavailable",
            )
        })
}

/// `profile_id`, and the other profiles under `root` that reach the same account
/// on the same server.
fn profiles_of_same_account(root: &Path, profile_id: &str) -> Vec<String> {
    let destination = |profile: &BackendProfile| match &profile.transport {
        ProfileTransport::Ssh {
            host, port, user, ..
        } => Some((host.clone(), *port, user.clone())),
        ProfileTransport::Local { .. } => None,
    };
    let profiles = read_catalog(root).map_or_else(|_| Vec::new(), |catalog| catalog.profiles);
    let removed = profiles
        .iter()
        .find(|profile| profile.id() == profile_id)
        .and_then(destination);
    let others = profiles
        .iter()
        .filter(|profile| profile.id() != profile_id)
        .filter(|profile| removed.is_some() && destination(profile) == removed)
        .map(|profile| profile.id().to_owned());
    std::iter::once(profile_id.to_owned())
        .chain(others)
        .collect()
}

/// Whether the app still has the profile `profile_id`. Also while the list can't
/// be read: that says nothing of one profile.
pub(crate) fn knows_profile(profile_id: &str) -> bool {
    app_root()
        .and_then(|root| read_catalog(&root))
        .map_or(true, |catalog| {
            let mut profiles = catalog.profiles.iter();
            profiles.any(|profile| profile.id() == profile_id)
        })
}

/// Saved connection names, the computer each backend runs on with the app SSH
/// Host it is the backend of, the update another computer made that its
/// profile followed, and what it lacks of what this app asks for;
/// credentials and socket paths stay native.
#[tauri::command]
pub fn dure_backend_profiles() -> Result<Value, DureBackendTransportError> {
    listed_profiles(&app_root()?)
}

fn listed_profiles(root: &Path) -> Result<Value, DureBackendTransportError> {
    let catalog = read_catalog(root)?;
    let (links, unread) = host_links::profile_links(root, &catalog.profiles);
    if let Some(error) = &unread {
        eprintln!(
            "[backend] Listed profiles without Host links ({}): {}",
            error.code, error.message
        );
    }
    Ok(json!({
        "schemaVersion": 1,
        "profiles": catalog
            .profiles
            .iter()
            .map(|profile| ProfileSummary {
                host_link_unread: unread.is_some() && host_links::linked_by_file(profile),
                ..ProfileSummary::of(profile, &links)
            })
            .collect::<Vec<_>>(),
    }))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileSummary<'a> {
    id: &'a str,
    default: bool,
    kind: &'static str,
    /// As a route to the profile names it, with its linked Host.
    target: route_authority::DureBackendPresentationTargetV1,
    /// `target` may lack a linked Host only because the links could not be
    /// read (#4302). Left out otherwise, and ignored by a reader that
    /// doesn't know it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    host_link_unread: bool,
    /// The update another computer made to its backend that `dure backend
    /// repin --if-updated` followed for the generation it pins now (#1995).
    #[serde(skip_serializing_if = "Option::is_none")]
    last_automatic_repin: Option<&'a host_links::AutomaticRepin>,
    #[serde(flatten)]
    fit: profile_fit::ProfileFit,
}

impl<'a> ProfileSummary<'a> {
    fn of(profile: &'a BackendProfile, links: &'a [host_links::HostLink]) -> Self {
        let link = links.iter().find(|link| link.profile_id == profile.id);
        Self {
            id: &profile.id,
            default: profile.default,
            kind: match &profile.transport {
                ProfileTransport::Local { .. } => "local",
                ProfileTransport::Ssh { .. } => "ssh",
            },
            target: route_authority::target_for(profile, link.map(|link| link.host_id.as_str())),
            host_link_unread: false,
            last_automatic_repin: link
                .and_then(|link| link.automatic_repin_of(&profile.expected.generation)),
            fit: profile_fit::profile_fit(&profile.expected),
        }
    }
}

/// A window may send only what `operations.json` lists for windows
/// (`operation_capability.rs`): what it lists under `local` only to this
/// computer's backend, and a request for the person's consent only from one
/// of the app's full windows. The phone hub's operations, team hosting among
/// them, are the app's own (`hub/backend_hub.rs`): a window that needs one of
/// these gets a typed command of its own, which checks who calls.
fn sent_by_windows(
    operation: &str,
    route: &DureBackendRouteV1,
    full_window: bool,
) -> Result<(), DureBackendTransportError> {
    let Err(refusal) = window_may_send(
        operation,
        route.profile_id(),
        full_window,
        cfg!(debug_assertions),
    ) else {
        return Ok(());
    };
    let (code, message, why) = match refusal {
        WindowRefusal::NotListed => (
            "backend_transport_operation_not_listed",
            "this version of the app does not send this operation",
            "operations.json does not list it for windows of this build",
        ),
        WindowRefusal::LocalOnly => (
            "backend_transport_operation_local_only",
            "this operation goes to the backend on this computer alone",
            "it goes to the backend on this computer alone",
        ),
        WindowRefusal::FullWindowOnly => (
            "backend_transport_operation_full_window_only",
            "only one of the app's own windows asks for consent",
            "only a page in one of the app's full windows sends it",
        ),
    };
    // The name is the page's: kept short, and on one line.
    let named: String = operation.chars().take(80).collect();
    eprintln!("[backend] Refused {named:?} from a window: {why}");
    Err(DureBackendTransportError::new(code, message))
}

/// One request from a window. `input_origin` marks turn input as the
/// person's own: the app's composer sends it, never input it carries for
/// another sender.
#[tauri::command]
pub async fn dure_backend_request<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    state: State<'_, DureBackendTransportState>,
    route: DureBackendRouteV1,
    operation: String,
    body: Value,
    input_origin: Option<AgentInputOriginV1>,
) -> Result<DureBackendTransportResult, DureBackendTransportError> {
    let caller = crate::full_window::caller(&webview);
    sent_by_windows(&operation, &route, caller.is_some())?;
    let root = app_root()?;
    let registration = (cfg!(windows)
        && operation == "projects.register"
        && caller.as_deref() == Some(crate::full_window::MAIN_WINDOW_LABEL)
        && matches!(&route, DureBackendRouteV1::Exact { .. })
        && route.profile_id() == Some("local")
        && !dure_backend_client::names_server(&root, &state.config, route.profile_id()))
    .then(|| body.clone());
    let mut result = state
        .request(&root, &route, &operation, body, input_origin)
        .await;
    if let (Some(body), Err(error)) = (registration, &mut result) {
        crate::folder_trust::hold_shared_refusal(&state, &root, route, body, error);
    }
    result
}

#[tauri::command]
pub async fn dure_backend_route_assert(
    state: State<'_, DureBackendTransportState>,
    route: DureBackendRouteV1,
) -> Result<DureBackendRouteAuthorityV1, DureBackendTransportError> {
    state.assert_route(&app_root()?, &route).await
}

#[cfg(all(test, unix))]
mod tests {
    mod concurrency;
    mod ssh_profiles;

    use super::*;
    use dure_backend_client::test_support::{
        local_profile, remote_profile, replace_catalog, replace_catalog_profiles, response_for,
        ssh_selected, write_catalog, write_catalog_profiles, write_owner_file,
        write_ssh_reference_fixture,
    };
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::Duration;

    /// The phone hub's operations, team hosting included, are the app's own
    /// (lead review of #1514), and so is anything else the list leaves out.
    #[test]
    fn a_window_sends_only_what_the_list_names() {
        for operation in [
            "phone_hub.status",
            "phone_hub.enable",
            "phone_hub.disable",
            "phone_hub.pair",
            "phone_hub.draw_code",
            "phone_hub.withdraw_code",
            "phone_hub.devices",
            "phone_hub.revoke",
            "phone_hub.alert",
            "phone_hub.alert_rules",
            "phone_hub.alert_told",
            "phone_hub.phone_answers",
            "phone_hub.notify",
            "phone_hub.notice_receipt",
            "phone_hub.start_over",
            "phone_hub.team_create",
            "phone_hub.team_seal",
            "phone_hub.team_list",
            "phone_hub.team_freeze",
            "phone_hub.team_unfreeze",
            "phone_hub.team_delete",
            "phone_hub.later_one",
            "agent_runtime.conversation_account.inspect",
            "schedule.delete",
            "backend.shutdown",
            "",
        ] {
            let local = DureBackendRouteV1::Selected {
                profile_id: Some("local".into()),
            };
            let refused = sent_by_windows(operation, &local, true).unwrap_err();
            assert_eq!(refused.code(), "backend_transport_operation_not_listed", "{operation}");
        }
    }

    /// The command itself checks who calls and where to: a page outside the
    /// app's full windows doesn't ask for consent, and what goes to this
    /// computer's backend alone goes on no other route. Each is refused
    /// before the request reads any home or backend.
    #[test]
    fn a_window_asks_for_consent_only_from_a_full_window_and_only_here() {
        use crate::full_window::test_support::{self, invoke, window};
        use crate::full_window::MAIN_WINDOW_LABEL;
        use tauri::Manager;

        let app = test_support::app(
            tauri::test::mock_builder()
                .manage(DureBackendTransportState::default())
                .invoke_handler(tauri::generate_handler![dure_backend_request]),
        );
        let request = |page: &tauri::WebviewWindow<tauri::test::MockRuntime>,
                       profile: &str,
                       operation: &str| {
            invoke(
                page,
                "dure_backend_request",
                json!({
                    "route": { "kind": "selected", "profileId": profile },
                    "operation": operation,
                    "body": { "schemaVersion": 1 },
                }),
            )
            .unwrap_err()
        };
        let popout = window(&app, "win-popout-agent-1");
        for operation in [
            "client_link.consent.ask",
            "client_link.consent.wait",
            "client_link.consent.put",
            "client_link.relay.ask",
            "client_link.relay.put",
        ] {
            let refused = request(&popout, "local", operation);
            assert!(
                refused.contains("backend_transport_operation_full_window_only"),
                "{operation}: {refused}"
            );
        }
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        for operation in [
            "client_link.consents",
            "client_link.consent.put",
            "client_link.relay.ask",
            "client_link.relay.put",
            "client_link.relay.remove",
        ] {
            let refused = request(&main, "remote-a", operation);
            assert!(
                refused.contains("backend_transport_operation_local_only"),
                "{operation}: {refused}"
            );
        }
        // Main, led to another site, is no full window's page either.
        main.navigate("https://example.com/".parse().unwrap()).unwrap();
        let refused = request(&main, "local", "client_link.consent.ask");
        assert!(
            refused.contains("backend_transport_operation_full_window_only"),
            "{refused}"
        );
    }

    /// The profile list names each profile's kind and what its backend lacks
    /// of what the app asks for, from the profile alone (#1751).
    #[test]
    fn a_profile_summary_says_what_its_backend_lacks() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let summary = serde_json::to_value(ProfileSummary::of(&selected.profile, &[])).unwrap();
        assert_eq!(summary["id"], "remote-build");
        assert_eq!(summary["default"], true);
        assert_eq!(summary["kind"], "ssh");
        // As a route to the profile names it.
        let route = serde_json::to_value(route_authority::authority_for(&selected)).unwrap();
        assert_eq!(summary["target"], route["target"]);
        assert_eq!(summary["target"]["hostId"], "remote-build");
        assert_eq!(summary["protocolSupported"], true);
        let missing = summary["missingCapabilities"].as_array().unwrap();
        assert!(missing.contains(&json!("backend.release.v1")));
        assert!(!missing.contains(&json!(PERSISTENT_CAPABILITY)));
        assert_eq!(summary["takesFolderAnswers"], false);
        assert_eq!(summary["offersProviderChoice"], false);
        assert_eq!(summary.as_object().unwrap().len(), 8);
    }

    /// A profile pinned for an app SSH Host names that Host (#1949); one
    /// linked to no Host names none.
    #[test]
    fn a_profile_summary_names_the_host_it_was_pinned_for() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let link = |profile_id: &str, host_id: &str| host_links::HostLink {
            profile_id: profile_id.into(),
            host_id: host_id.into(),
            generation: None,
            automatic_repin: None,
        };
        let links = [link("remote-other", "ssh-other"), link("remote-build", "ssh-build")];
        let summary = serde_json::to_value(ProfileSummary::of(&selected.profile, &links)).unwrap();
        assert_eq!(summary["target"]["appHostId"], "ssh-build");
        assert_eq!(summary["target"]["hostId"], "remote-build");
        assert!(summary.get("lastAutomaticRepin").is_none());
        let unlinked =
            serde_json::to_value(ProfileSummary::of(&selected.profile, &links[..1])).unwrap();
        assert!(unlinked["target"].get("appHostId").is_none());
    }

    /// A profile whose CLI followed another computer's update of its backend
    /// says so, for the generation it pins now; a note an earlier pin left
    /// says nothing (#1995).
    #[test]
    fn a_profile_summary_names_the_update_it_followed_for_its_generation() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let followed = |generation: &str| host_links::HostLink {
            profile_id: "remote-build".into(),
            host_id: "ssh-build".into(),
            generation: Some(generation.into()),
            automatic_repin: Some(host_links::AutomaticRepin {
                to_release: "0.2.141".into(),
                at_ms: 1_765_000_000_000,
            }),
        };
        let summary =
            serde_json::to_value(ProfileSummary::of(&selected.profile, &[followed("remote-v1")]))
                .unwrap();
        assert_eq!(
            summary["lastAutomaticRepin"],
            json!({ "toRelease": "0.2.141", "atMs": 1_765_000_000_000_u64 })
        );
        let stale =
            serde_json::to_value(ProfileSummary::of(&selected.profile, &[followed("remote-v0")]))
                .unwrap();
        assert!(stale.get("lastAutomaticRepin").is_none());
        assert_eq!(stale["target"]["appHostId"], "ssh-build");
    }

    /// The list tells a computer without a catalog from one whose catalog
    /// can't be read, and says which profiles may have a Host link it could
    /// not read; only those carry the field (#4302).
    #[test]
    fn the_profile_list_says_what_it_could_not_read() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let refused = || listed_profiles(root).unwrap_err().code;
        assert_eq!(refused(), "backend_transport_profile_unavailable");
        let catalog = root.join("backend-profiles.json");
        std::os::unix::fs::symlink(root.join("elsewhere"), &catalog).unwrap();
        assert_eq!(refused(), "backend_transport_profile_unreadable");
        std::fs::remove_file(&catalog).unwrap();

        write_catalog_profiles(
            root,
            vec![local_profile(&root.join("backend.sock")), remote_profile("remote-a", false)],
        );
        let unread = || {
            let list = listed_profiles(root).unwrap();
            assert_eq!(list["schemaVersion"], 1);
            let profiles = list["profiles"].as_array().unwrap();
            profiles.iter().map(|one| one.get("hostLinkUnread").cloned()).collect::<Vec<_>>()
        };
        assert_eq!(unread(), [None, None]);
        let links = root.join(host_links::HOST_LINKS_FILE);
        std::os::unix::fs::symlink(root.join("elsewhere"), links).unwrap();
        assert_eq!(unread(), [None, Some(json!(true))]);
    }

    /// `backend.ping` needs nothing beyond the connection itself, so a profile
    /// from before the release report can still be asked whether its backend
    /// answers, and the request names that capability once.
    #[test]
    fn a_ping_needs_only_the_persistent_connection() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let capability = operation_capability("backend.ping").unwrap();
        assert_eq!(capability, PERSISTENT_CAPABILITY);
        assert_eq!(
            required_capabilities(&selected, capability).unwrap(),
            vec![PERSISTENT_CAPABILITY]
        );
    }

    #[test]
    fn restoring_an_issue_requires_progress_and_keeps_queue_and_batch_capabilities() {
        let mut selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let queue = "agent_spawn.queue.v1";
        let progress = "work_claim.progress.v1";
        let batch = "agent_runtime.inbox_wake_policy.v1";
        let enqueue = "agent_spawn.queue.enqueue";
        selected.profile.expected.capabilities.push(queue.into());
        let mut body = json!({"start":{"providerId":"codex"}});
        let plain = SupportedOperation::parse(enqueue, &body).unwrap();
        assert_eq!(
            plain.required(&selected, &body).unwrap(),
            required_capabilities(&selected, queue).unwrap()
        );
        body["issue"] = json!("8");
        assert_eq!(launch_choice_capability("agent_spawn.start", &body), None);
        let error = plain.required(&selected, &body).unwrap_err();
        assert_eq!(error.details, Some(json!({"capability":progress})));
        selected.profile.expected.capabilities.push(progress.into());
        selected.profile.expected.capabilities.push(batch.into());
        for batched in [false, true] {
            if batched {
                body["start"]["notifyBatchMs"] = json!(600_000);
            }
            let operation = SupportedOperation::parse(enqueue, &body).unwrap();
            let required = operation.required(&selected, &body).unwrap();
            assert!(required.contains(&queue));
            assert!(required.contains(&progress));
            assert_eq!(required.contains(&batch), batched);
        }
    }

    #[test]
    fn orchestration_uses_the_negotiated_generic_backend_capability() {
        assert_eq!(
            operation_capability("orchestration.invoke"),
            Some("orchestration.invoke")
        );
        assert_eq!(operation_capability("orchestration.events.read"), None);
    }

    #[test]
    fn agent_spawn_operations_use_their_exact_negotiated_capabilities() {
        for operation in ["agent_spawn.apply", "agent_spawn.status"] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(
            operation_capability("agent_spawn.preview"),
            Some("agent_spawn.preview.v2")
        );
        assert_eq!(operation_capability("agent_spawn.abort"), None);
    }

    #[test]
    fn the_conversation_account_question_needs_no_capability_of_its_own() {
        assert_eq!(
            operation_capability("agent_runtime.conversation_account.inspect"),
            Some("agent_runtime.projection.inspect")
        );
    }

    #[test]
    fn what_holds_a_waiting_change_is_asked_of_a_backend_that_keeps_one() {
        assert_eq!(
            operation_capability("agent_runtime.at_rest.inspect"),
            Some("agent_runtime.transition.at_rest.v1")
        );
    }

    #[test]
    fn agent_runtime_lifecycle_uses_its_exact_negotiated_capabilities() {
        for operation in [
            "agent_runtime.native_rehost.reconcile",
            "agent_runtime.native_resume.publish",
            "agent_runtime.projection.inspect",
            "agent_runtime.repair_intent.inspect.v1",
            "agent_runtime.stop",
            "agent_runtime.remove",
            "agent_runtime.transition",
            // Resume after a failed Resume, and the resource monitor's cleanup.
            "agent_runtime.hibernate",
            "agent_runtime.wake",
            "agent_runtime.idle.inspect",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("agent_runtime.force"), None);
    }

    #[test]
    fn dispatch_stop_uses_its_exact_negotiated_capabilities() {
        for operation in [
            "dispatch.stop.preview",
            "dispatch.stop.apply",
            "dispatch.stop.status",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("dispatch.stop.cancel"), None);
    }

    #[test]
    fn an_operation_with_its_own_capability_is_refused_to_local_and_ssh_profiles_without_it() {
        for operation in [
            "agent_runtime.projection.inspect",
            "agent_runtime.repair_intent.inspect.v1",
            // All answers of an ask at once; the key for one stays (#2359).
            "agent_runtime.native.answer_questions",
        ] {
            let operation = operation_capability(operation).unwrap();
            let missing = Some(json!({ "capability": operation }));
            let remote = ssh_selected(ProfileEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 4681,
            });
            let remote_error = required_capabilities(&remote, operation).unwrap_err();
            assert_eq!(remote_error.code, "backend_transport_capability_missing");
            assert_eq!(remote_error.details, missing);

            let mut local = remote;
            local.profile.transport = ProfileTransport::Local {
                endpoint: ProfileEndpoint::UnixSocket {
                    path: PathBuf::from("/tmp/dure-control-plane.sock"),
                },
            };
            local.profile.auth = ProfileAuth::Peer;
            local.profile.trust = ProfileTrust::LocalPeer;
            local.profile.expected.capabilities = vec![PERSISTENT_CAPABILITY.into()];
            local.ssh_references = None;
            let local_error = required_capabilities(&local, operation).unwrap_err();
            assert_eq!(local_error.code, "backend_transport_capability_missing");
            assert_eq!(local_error.details, missing);
        }
    }

    #[test]
    fn backend_release_is_refused_without_contact_for_a_backend_older_than_the_report() {
        let capability = operation_capability("backend.release").unwrap();
        assert_eq!(capability, "backend.release.v1");
        // A profile records its backend's capabilities when it is added, so a
        // backend from before the release report declares none for it.
        let mut selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let error = required_capabilities(&selected, capability).unwrap_err();
        assert_eq!(error.code, "backend_transport_capability_missing");
        assert_eq!(error.details, Some(json!({ "capability": capability })));

        selected.profile.expected.capabilities.push(capability.into());
        assert_eq!(
            required_capabilities(&selected, capability).unwrap(),
            vec![capability, PERSISTENT_CAPABILITY]
        );
    }

    #[test]
    fn checkpoint_binding_uses_its_exact_negotiated_capability() {
        assert_eq!(
            operation_capability("agent_checkpoint.binding.ensure"),
            Some("agent_checkpoint.binding.ensure")
        );
    }

    #[test]
    fn workflow_delegation_uses_its_exact_negotiated_capabilities() {
        assert_eq!(
            operation_capability("workflow.delegate_once"),
            Some("workflow.delegate_once")
        );
    }

    #[test]
    fn project_operations_use_their_exact_negotiated_capabilities() {
        for operation in ["projects.list", "projects.register"] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("projects.delete"), None);
    }

    #[test]
    fn provider_launch_defaults_use_their_exact_negotiated_capabilities() {
        assert_eq!(
            operation_capability("provider_launch_defaults.get"),
            Some("provider_launch_defaults.get")
        );
        assert_eq!(
            operation_capability("provider_launch_defaults.put"),
            Some("provider_launch_defaults.put")
        );
        assert_eq!(operation_capability("provider_launch_defaults.delete"), None);
    }

    #[test]
    fn agent_conversation_requests_use_only_public_negotiated_capabilities() {
        for operation in [
            "agent_conversation.inspect",
            "agent_conversation.recover",
            "agent_conversation.start_turn",
            "agent_conversation.continue_turn",
            "agent_conversation.answer_pending",
            "agent_conversation.interrupt_turn",
            "provider_credential_profile.register",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(
            operation_capability("provider_credential_profile.select"),
            Some("provider_credential_profile.register")
        );
        assert_eq!(
            operation_capability("agent_conversation.read"),
            Some("agent_conversation.read.v7")
        );
        assert_eq!(SUBSCRIBE_CAPABILITY, "agent_conversation.subscribe.v7");
        assert_eq!(operation_capability("agent_conversation.subscribe"), None);
    }

    fn selected_route(profile_id: &str) -> DureBackendRouteV1 {
        DureBackendRouteV1::Selected {
            profile_id: Some(profile_id.into()),
        }
    }

    #[tokio::test]
    async fn managed_recovery_accepts_a_new_generation_for_the_same_local_profile() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-managed-recovery-generation-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut next_profile = local_profile(&root.join("backend-next.sock"));
        next_profile["expected"]["generation"] =
            Value::from("local-v1-22222222222222222222222222222222");
        write_catalog(root, local_profile(&root.join("backend.sock")));
        let current = selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();
        replace_catalog(root, next_profile);
        let next = selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();
        let (recovery, mut requests) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                current.profile.clone(),
            );

        let ticket = recovery.begin_recovery(&current.profile).unwrap();
        assert_eq!(requests.recv().await.unwrap().ticket, ticket);
        recovery.complete_for_test(&ticket, next.profile);

        assert!(recovery.wait_for_recovery(&ticket).await.is_ok());
    }

    #[tokio::test]
    async fn repeated_local_requests_reuse_one_profile_generation_connection() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-local-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            for _ in 0..2 {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["connection"]["mode"], "persistent_v1");
                stream
                    .get_mut()
                    .write_all(&response_for(
                        &request,
                        "dure-local",
                        "local-v1-11111111111111111111111111111111",
                    ))
                    .await
                    .unwrap();
            }
        });
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let request_body = || {
            json!({
                "schemaVersion": 1,
                "namespace": {
                    "tenantId": "tenant",
                    "userId": "user",
                    "clientId": "client"
                }
            })
        };
        let first_route = selected_route("local");
        let second_route = selected_route("local");
        let first = state
            .request(
                root,
                &first_route,
                "client_view.authority.read",
                request_body(),
                None,
            )
            .await;
        // One that nobody wants any more reaches no backend, and leaves the connection
        // as it is for the next.
        let unwanted = state
            .request_while(
                root,
                &first_route,
                "client_view.authority.read",
                request_body(),
                None,
                Some(&|| false),
            )
            .await;
        assert_eq!(unwanted.unwrap_err().code, "backend_transport_not_wanted");
        let second = state
            .request(
                root,
                &second_route,
                "client_view.authority.read",
                request_body(),
                None,
            )
            .await;
        for result in [first.unwrap(), second.unwrap()] {
            assert_eq!(result.backend_id, "dure-local");
        }
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .expect("the request must reach the fixture backend")
            .unwrap();
        state.close().await;
    }

    /// The composer's mark on turn input reaches a backend that reads it,
    /// and the request then requires that; a backend that doesn't is sent
    /// the same input unmarked, since it refuses envelope members it doesn't
    /// know.
    #[tokio::test]
    async fn the_persons_mark_reaches_only_a_backend_that_reads_it() {
        for declared in [true, false] {
            let temporary = tempfile::Builder::new()
                .prefix("dure-person-input-")
                .tempdir_in("/tmp")
                .unwrap();
            let root = temporary.path();
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
            let socket_path = root.join("backend.sock");
            let mut capabilities = vec![PERSISTENT_CAPABILITY, "agent_conversation.start_turn"];
            if declared {
                capabilities.push(AGENT_PERSON_INPUT_CAPABILITY_V1);
            }
            let mut profile = local_profile(&socket_path);
            profile["expected"]["capabilities"] = json!(capabilities);
            write_catalog(root, profile);
            let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let mut response: Value = serde_json::from_slice(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .unwrap();
                response["backend"]["capabilities"] = json!(capabilities);
                stream
                    .get_mut()
                    .write_all(format!("{response}\n").as_bytes())
                    .await
                    .unwrap();
                request
            });
            let state = DureBackendTransportState {
                config: RuntimeConfig {
                    profile_selector_override: Some("local".into()),
                    ..RuntimeConfig::default()
                },
                ..DureBackendTransportState::default()
            };
            state
                .request(
                    root,
                    &selected_route("local"),
                    "agent_conversation.start_turn",
                    json!({ "schemaVersion": 1 }),
                    Some(AgentInputOriginV1::Person),
                )
                .await
                .unwrap();
            let request = tokio::time::timeout(Duration::from_secs(1), server)
                .await
                .expect("the request must reach the fixture backend")
                .unwrap();
            let required = request["expected"]["requiredCapabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(AGENT_PERSON_INPUT_CAPABILITY_V1));
            if declared {
                assert_eq!(request["inputOrigin"], "person", "{request}");
                assert!(required, "{request}");
            } else {
                assert!(request.get("inputOrigin").is_none(), "{request}");
                assert!(!required, "{request}");
            }
            state.close().await;
        }
    }

    /// A profile whose pinned host key was taken back loses the connection
    /// the app keeps open to it; its next request connects anew.
    #[tokio::test]
    async fn a_withdrawn_profile_loses_its_cached_connection() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-withdrawn-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
            let mut after = String::new();
            stream.read_line(&mut after).await.unwrap()
        });
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        state
            .request(
                root,
                &selected_route("local"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1, "namespace": {
                    "tenantId": "tenant", "userId": "user", "clientId": "client"
                }}),
                None,
            )
            .await
            .unwrap();
        assert!(state.has_cached_connection("local").await);

        state.end_links_of_withdrawn_profiles(&["remote-a".into()]).await;
        assert!(state.has_cached_connection("local").await);
        state.end_links_of_withdrawn_profiles(&["local".into()]).await;

        assert!(!state.has_cached_connection("local").await);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), server)
                .await
                .expect("the backend sees the connection close")
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn exact_route_change_is_rejected_before_the_replacement_backend_sees_a_request() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-exact-route-before-effect-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let original_socket = root.join("original.sock");
        write_catalog(root, local_profile(&original_socket));
        let captured = route_authority::authority_for(
            &selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap(),
        );

        let replacement_socket = root.join("replacement.sock");
        replace_catalog(root, local_profile(&replacement_socket));
        let listener = tokio::net::UnixListener::bind(&replacement_socket).unwrap();
        let replacement_observer = tokio::spawn(async move {
            let accepted = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
            let Ok(Ok((stream, _))) = accepted else {
                return false;
            };
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
            true
        });
        let state = DureBackendTransportState::default();

        let error = state
            .request(
                root,
                &DureBackendRouteV1::Exact {
                    authority: captured,
                },
                "client_view.authority.read",
                json!({ "schemaVersion": 1 }),
                None,
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, "backend_transport_authority_changed");
        assert!(
            !replacement_observer.await.unwrap(),
            "the replacement backend observed a request before route authority was checked"
        );
    }

    #[tokio::test]
    async fn unrelated_profile_change_keeps_the_exact_selected_route_valid() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-exact-route-unrelated-profile-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let local = local_profile(&socket_path);
        write_catalog_profiles(
            root,
            vec![local.clone(), remote_profile("remote-build", false)],
        );
        let captured = route_authority::authority_for(
            &selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap(),
        );
        let mut changed_remote = remote_profile("remote-build", false);
        changed_remote["expected"]["generation"] = Value::String("generation-remote-next".into());
        replace_catalog_profiles(root, vec![local, changed_remote]);

        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
        });
        let state = DureBackendTransportState::default();
        let result = state
            .request(
                root,
                &DureBackendRouteV1::Exact {
                    authority: captured,
                },
                "client_view.authority.read",
                json!({ "schemaVersion": 1 }),
                None,
            )
            .await
            .unwrap();

        assert_eq!(result.backend_id, "dure-local");
        server.await.unwrap();
        state.close().await;
    }

    #[tokio::test]
    async fn selected_read_reconstructs_a_complete_route_authority() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-selected-route-authority-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
        });
        let state = DureBackendTransportState::default();

        let result = state
            .request(
                root,
                &selected_route("local"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1 }),
                None,
            )
            .await
            .unwrap();
        let route = serde_json::to_value(result.route_authority).unwrap();

        assert_eq!(route["schemaVersion"], 1);
        assert_eq!(route["profileId"], "local");
        assert_eq!(route["backend"]["id"], "dure-local");
        assert_eq!(route["target"], json!({ "source": "local", "hostId": "local" }));
        assert!(route["revision"]
            .as_str()
            .is_some_and(|revision| revision.starts_with("sha256:") && revision.len() == 71));
        server.await.unwrap();
        state.close().await;
    }

    #[tokio::test]
    async fn request_started_before_profile_catalog_waits_for_startup_readiness() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-request-before-profile-ready-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let recovery =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::starting_for_test();
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        let route = selected_route("local");
        let body = json!({
            "schemaVersion": 1,
            "spawnOperationId": "spawn-1"
        });
        let request = state.request(root, &route, "dispatch.stop.status", body, None);
        tokio::pin!(request);

        let premature = tokio::time::timeout(Duration::from_millis(50), &mut request).await;
        assert!(
            premature.is_err(),
            "the original status request must remain pending until startup publishes readiness"
        );
        // The first attempt was not ready in the CLI's 15 s, and is repeated.
        recovery.start_attempt_failed_for_test();
        let refused = tokio::time::timeout(Duration::from_millis(50), &mut request).await;
        assert!(
            refused.is_err(),
            "a request must not fail while the start is repeated"
        );

        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["operation"], "dispatch.stop.status");
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
        });
        let selected = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        recovery.complete_startup_for_test(selected.profile);

        let result = tokio::time::timeout(Duration::from_secs(1), &mut request)
            .await
            .expect("the original request must resume after startup readiness")
            .unwrap();

        assert_eq!(result.backend_id, "dure-local");
        server.await.unwrap();
        state.close().await;
    }

    /// An update replaces the backend, so a new agent sent while it starts must
    /// go to the one that started, not to the one the catalog still names. A
    /// server is asked at once.
    #[tokio::test]
    async fn a_route_read_during_the_start_names_the_backend_that_started() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-route-during-start-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut old = local_profile(&root.join("backend.sock"));
        old["expected"]["generation"] = json!("local-v1-00000000000000000000000000000000");
        write_catalog_profiles(root, vec![old, remote_profile("server", false)]);
        let recovery =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::starting_for_test();
        let state = DureBackendTransportState {
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };
        // Its key may be withdrawn or unread: it is a server all the same.
        let server: BackendProfile =
            serde_json::from_value(remote_profile("server", false)).unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            state
                .join_start(root, &selected_route("server"))
                .await
                .unwrap();
            assert!(recovery.wait_before_request(&server).await.is_ok());
        })
        .await
        .expect("a server doesn't wait for this computer's backend");

        let route = selected_route("local");
        let asserted = state.assert_route(root, &route);
        tokio::pin!(asserted);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut asserted)
                .await
                .is_err(),
            "the route is not known before the start is over"
        );
        replace_catalog(root, local_profile(&root.join("backend.sock")));
        let selected = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        recovery.complete_startup_for_test(selected.profile);
        let authority = tokio::time::timeout(Duration::from_secs(1), &mut asserted)
            .await
            .expect("the route is read once the backend started")
            .unwrap();
        assert_eq!(
            json!(authority)["backend"]["generation"],
            "local-v1-11111111111111111111111111111111"
        );
    }

    #[tokio::test]
    async fn eof_reconnect_retries_once_with_the_same_request_identity() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-retry-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let mut request_ids = Vec::new();
            for attempt in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                request_ids.push(request["requestId"].as_str().unwrap().to_string());
                if attempt == 1 {
                    stream
                        .get_mut()
                        .write_all(&response_for(
                            &request,
                            "dure-local",
                            "local-v1-11111111111111111111111111111111",
                        ))
                        .await
                        .unwrap();
                }
            }
            request_ids
        });
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let result = state
            .request(
                root,
                &selected_route("local"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1, "namespace": {
                    "tenantId": "tenant", "userId": "user", "clientId": "client"
                }}),
                None,
            )
            .await
            .unwrap();
        assert_eq!(result.backend_id, "dure-local");
        let request_ids = server.await.unwrap();
        assert_eq!(request_ids.len(), 2);
        assert_eq!(request_ids[0], request_ids[1]);
        state.close().await;
    }

    #[tokio::test]
    async fn an_ssh_child_that_ended_before_the_answer_is_replaced_and_the_answer_sent_once() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        write_ssh_reference_fixture(root);
        let operation = "agent_runtime.native.answer_questions";
        let mut profile = remote_profile("remote-a", true);
        profile["expected"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!(operation_capability(operation).unwrap()));
        let mut response: Value = serde_json::from_slice(&response_for(
            &json!({"requestId": "REQUEST_ID"}),
            "backend-remote-a",
            "generation-remote-a",
        ))
        .unwrap();
        response["backend"]["capabilities"] = profile["expected"]["capabilities"].clone();
        write_catalog(root, profile);
        let ssh = root.join("ssh");
        let sent = root.join("sent");
        write_owner_file(
            &ssh,
            format!(
                r#"#!/bin/sh
IFS= read -r line || exit 1
printf '%s\n' "$line" >> '{}'
id=$(printf '%s\n' "$line" | sed -E 's/.*"requestId":"([^"]+)".*/\1/')
printf '%s\n' '{response}' | sed "s/REQUEST_ID/$id/"
exit 255
"#,
                sent.display()
            )
            .as_bytes(),
            true,
        );
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                ssh_command: ssh,
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let route = selected_route("remote-a");
        state
            .request(
                root,
                &route,
                "client_view.authority.read",
                json!({"schemaVersion": 1}),
                None,
            )
            .await
            .unwrap();
        // Wait for EOF on the kept connection before handing it the answer.
        let cell = state.connection_cell("remote-a", Line::Requests).unwrap();
        {
            let mut cached = cell.lock().await;
            let connection = &mut cached.as_mut().unwrap().connection;
            assert_eq!(
                connection.read_frame().await.unwrap_err().code,
                "backend_transport_ssh_failed"
            );
        }
        state
            .request(root, &route, operation, json!({"schemaVersion": 1}), None)
            .await
            .unwrap();
        state.close().await;
        let log = std::fs::read_to_string(sent).unwrap();
        let operations: Vec<_> = log
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["operation"].clone())
            .collect();
        assert_eq!(
            operations,
            [json!("client_view.authority.read"), json!(operation)]
        );
    }

    #[tokio::test]
    async fn a_lost_ssh_answer_receipt_is_unconfirmed_and_never_replayed() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        write_ssh_reference_fixture(root);
        // The remote reads the request and disconnects before its reply.
        let ssh = root.join("ssh");
        let sent = root.join("sent");
        write_owner_file(
            &ssh,
            format!(
                "#!/bin/sh\nIFS= read -r line && echo sent >> '{}'\nexit 255\n",
                sent.display()
            )
            .as_bytes(),
            true,
        );
        for operation in [
            "agent_runtime.native.answer_questions",
            "agent_runtime.native.answer",
            "agent_runtime.native.answer_question",
        ] {
            let mut profile = remote_profile("remote-a", true);
            profile["expected"]["capabilities"][1] =
                json!(operation_capability(operation).unwrap());
            replace_catalog(root, profile);
            let state = DureBackendTransportState {
                config: RuntimeConfig {
                    ssh_command: ssh.clone(),
                    ..RuntimeConfig::default()
                },
                ..DureBackendTransportState::default()
            };
            let error = state
                .request(
                    root,
                    &selected_route("remote-a"),
                    operation,
                    json!({ "schemaVersion": 1 }),
                    None,
                )
                .await
                .unwrap_err();
            assert_eq!(std::fs::read_to_string(&sent).unwrap(), "sent\n");
            assert_eq!(error.code, "agent_runtime_native_answer_unconfirmed");
            std::fs::write(&sent, "").unwrap();
            state.close().await;
        }
    }

    /// The second try would take the same route, log in to its jump hosts
    /// again, and lose the first one's reason to the request's deadline (#2458).
    #[tokio::test]
    async fn a_route_that_failed_is_not_taken_again_for_the_same_request() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-route-failed-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        write_ssh_reference_fixture(root);
        write_catalog(root, remote_profile("remote-a", true));
        let routes = json!({
            "schemaVersion": 1,
            "kind": "dure.backend_ssh_routes",
            "routes": [{ "profileId": "remote-a", "sshConfigAlias": "build-box" }],
        });
        write_owner_file(&root.join("backend-ssh-routes.json"), routes.to_string().as_bytes(), false);
        let jump_host = json!({ "name": "bastion-2", "failure": "timedOut" });
        let report = json!({
            "schemaVersion": 1,
            "code": "hmux_ssh_jump_host_failed",
            "message": "the jump host bastion-2 didn't answer in time",
            "jumpHost": jump_host,
        });
        // `ssh` whose route command reports, and an Hmux that has the command.
        let (ssh, hmux, dials) = (root.join("ssh"), root.join("hmux"), root.join("dials"));
        write_owner_file(
            &ssh,
            format!(
                "#!/bin/sh\necho dialled >> '{dials}'\nprintf '%s' '{report}' > '{root}/report'\n\
                 for word in \"$@\"; do case \"$word\" in\n\
                 ProxyCommand=*) to=${{word##*--report \\'}}; to=${{to%\\'}};;\nesac; done\n\
                 chmod 600 '{root}/report' && mv '{root}/report' \"$to\"\nexit 255\n",
                dials = dials.display(),
                report = report.to_string().replace('\'', "'\\''"),
                root = root.display(),
            )
            .as_bytes(),
            true,
        );
        write_owner_file(
            &hmux,
            b"#!/bin/sh\necho '{\"capabilities\":[\"ssh_route_stdio_v1\"]}'\n",
            true,
        );
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                ssh_command: ssh,
                route_command: Some(hmux),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let failed = state
            .request(
                root,
                &selected_route("remote-a"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1, "namespace": {
                    "tenantId": "tenant", "userId": "user", "clientId": "client"
                }}),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(failed.code, "backend_transport_ssh_route_failed", "{failed:?}");
        assert_eq!(failed.details.unwrap()["jumpHost"], jump_host);
        assert_eq!(std::fs::read_to_string(&dials).unwrap().lines().count(), 1);
        state.close().await;
    }

    async fn request_across_profile_generation_change(
        operation: &'static str,
        body: Value,
    ) -> (
        Result<DureBackendTransportResult, DureBackendTransportError>,
        bool,
    ) {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-generation-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let root_for_server = root.to_path_buf();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let mut next_profile = local_profile(&root_for_server.join("backend-next.sock"));
            next_profile["expected"]["generation"] =
                Value::String("local-v1-22222222222222222222222222222222".into());
            replace_catalog(&root_for_server, next_profile);
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
        });
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let result = state
            .request(root, &selected_route("local"), operation, body, None)
            .await;
        let cached = state.has_cached_connection("local").await;
        server.await.unwrap();
        state.close().await;
        (result, cached)
    }

    #[tokio::test]
    async fn durable_observation_keeps_a_completed_inflight_response() {
        let (result, cached) = request_across_profile_generation_change(
            "agent_conversation.read",
            json!({
                "schemaVersion": 1,
                "interactionSessionId": "interaction-1",
                "cursor": null,
                "limit": 100,
            }),
        )
        .await;
        let result = result.unwrap();
        assert_eq!(
            result.backend_generation,
            "local-v1-11111111111111111111111111111111"
        );
        assert!(cached);
    }

    #[tokio::test]
    async fn durable_observation_bypasses_active_recovery_while_mutation_waits() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-active-recovery-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        write_catalog(root, local_profile(&socket_path));
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            stream
                .get_mut()
                .write_all(&response_for(
                    &request,
                    "dure-local",
                    "local-v1-11111111111111111111111111111111",
                ))
                .await
                .unwrap();
        });
        let route = selected_route("local");
        let selected = route_authority::select(root, &RuntimeConfig::default(), &route).unwrap();
        let (recovery, _incidents) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                selected.profile.clone(),
            );
        let ticket = recovery.begin_recovery(&selected.profile).unwrap();
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            recovery: recovery.clone(),
            ..DureBackendTransportState::default()
        };

        let observed = tokio::time::timeout(
            Duration::from_millis(250),
            state.request(
                root,
                &route,
                "agent_conversation.read",
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": "interaction-1",
                    "cursor": null,
                    "limit": 100,
                }),
                None,
            ),
        )
        .await
        .expect("durable observation must not wait for backend recovery")
        .unwrap();
        assert_eq!(
            observed.backend_generation,
            "local-v1-11111111111111111111111111111111"
        );

        let mutation = tokio::time::timeout(
            Duration::from_millis(50),
            state.request(
                root,
                &route,
                "agent_runtime.transition",
                json!({ "schemaVersion": 1 }),
                None,
            ),
        )
        .await;
        assert!(
            mutation.is_err(),
            "mutation must wait for recovery authority"
        );

        recovery.complete_for_test(&ticket, selected.profile);
        server.await.unwrap();
        state.close().await;
    }

    #[tokio::test]
    async fn mutation_discards_a_response_from_a_superseded_generation() {
        let (result, cached) = request_across_profile_generation_change(
            "agent_runtime.transition",
            json!({ "schemaVersion": 1 }),
        )
        .await;
        assert_eq!(
            result.unwrap_err().code,
            "backend_transport_generation_changed"
        );
        assert!(!cached);
    }

    #[tokio::test]
    async fn queue_count_backpressure_waits_for_capacity() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-queue-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        write_catalog(root, local_profile(&root.join("never-opened.sock")));
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let capacity = Arc::clone(&state.queue_slots)
            .acquire_many_owned(MAX_QUEUE_COUNT as u32)
            .await
            .unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            drop(capacity);
        });
        let error = state
            .request(
                root,
                &selected_route("local"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1 }),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "backend_transport_unavailable");
        assert!(!state.has_cached_connection("local").await);
        release.await.unwrap();
    }

    #[tokio::test]
    async fn repeated_ssh_requests_reuse_and_then_reap_the_exact_child() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-ssh-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let known_hosts = root.join("known-hosts");
        write_owner_file(&known_hosts, b"fixture\n", false);
        let spawn_log = root.join("spawn.log");
        let material_log = root.join("material.log");
        let argument_log = root.join("arguments.log");
        let fake_ssh = root.join("ssh-fixture");
        write_owner_file(
            &fake_ssh,
            format!(
                r#"#!/bin/sh
known_hosts_file=''
printf '%s\n' "$@" > '{}'
for argument in "$@"; do
  case "$argument" in
    UserKnownHostsFile=*) known_hosts_file=${{argument#UserKnownHostsFile=}} ;;
  esac
done
printf '%s\n' "$known_hosts_file" > '{}'
printf '%s\n' "$$" >> '{}'
while IFS= read -r line; do
  request_id=$(printf '%s\n' "$line" | sed -E 's/.*"requestId":"([^"]+)".*/\1/')
  observed_at_ms=$(($(date +%s) * 1000))
  printf '{{"schemaVersion":1,"apiVersion":"dure.backend-transport/v1","kind":"dure.backend.response","requestId":"%s","backend":{{"id":"remote-backend","generation":"remote-v1","protocol":{{"major":1,"minor":0}},"capabilities":["backend.connection.persistent","backend.transport.ssh_gateway","client_view.authority.read"],"observedAtMs":%s}},"result":{{"schemaVersion":1,"authority":null}}}}\n' "$request_id" "$observed_at_ms"
done
"#,
                argument_log.display(),
                material_log.display(),
                spawn_log.display()
            )
            .as_bytes(),
            true,
        );
        write_catalog(
            root,
            json!({
                "id": "remote",
                "default": true,
                "transport": {
                    "kind": "ssh",
                    "host": "build.example.test",
                    "port": 22,
                    "user": "dure_runner",
                    "endpoint": {
                        "kind": "unix_socket",
                        "path": "/srv/dure/backend/control-plane.sock"
                    }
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
                        "backend.connection.persistent",
                        "backend.transport.ssh_gateway",
                        "client_view.authority.read"
                    ]
                }
            }),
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
        state
            .request(
                root,
                &selected_route("remote"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1, "namespace": {
                    "tenantId": "tenant", "userId": "user", "clientId": "client"
                }}),
                None,
            )
            .await
            .unwrap();
        let pid = std::fs::read_to_string(&spawn_log)
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap();
        let pinned_known_hosts = PathBuf::from(
            std::fs::read_to_string(&material_log).unwrap().trim(),
        );
        let material_owner = pinned_known_hosts.parent().unwrap();
        assert!(
            !material_owner.exists(),
            "pinned SSH material survived the first validated backend frame"
        );
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            0,
            "the cached SSH child did not survive material release"
        );
        let arguments = std::fs::read_to_string(&argument_log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(arguments.contains(&"GlobalKnownHostsFile=/dev/null".into()));
        assert!(arguments.contains(&"IdentitiesOnly=no".into()));
        assert!(!arguments.iter().any(|arg| arg.starts_with("IdentityFile=")));
        state
            .request(
                root,
                &selected_route("remote"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1, "namespace": {
                    "tenantId": "tenant", "userId": "user", "clientId": "client"
                }}),
                None,
            )
            .await
            .unwrap();
        let pids = std::fs::read_to_string(&spawn_log).unwrap();
        let pids = pids.lines().collect::<Vec<_>>();
        assert_eq!(pids.len(), 1, "SSH transport spawned more than one child");
        state.close().await;
        let deadline = Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "exact SSH child survived cleanup"
        );
    }

    #[tokio::test]
    async fn request_deadline_retires_a_nonresponsive_connection() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-persistent-timeout-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let mut profile = local_profile(&socket_path);
        profile["deadlineMs"] = Value::from(50);
        write_catalog(root, profile);
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
        });
        let state = DureBackendTransportState {
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let error = state
            .request(
                root,
                &selected_route("local"),
                "client_view.authority.read",
                json!({ "schemaVersion": 1 }),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "backend_transport_timeout");
        assert!(!state.has_cached_connection("local").await);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn close_drops_the_cached_exact_connection() {
        let state = DureBackendTransportState::default();
        state.close().await;
        assert!(state.connections.lock().unwrap().is_empty());
    }
}
