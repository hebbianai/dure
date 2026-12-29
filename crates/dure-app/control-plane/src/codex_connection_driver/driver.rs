use std::ffi::OsString;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use dure_backend_client::local_stream::{LocalListener, LocalStream, UncheckedStream};
use futures_util::{SinkExt, StreamExt};
use hmux_session_protocol::exit::ProviderExitDiagnostic;
use serde_json::{Value, json};
use tokio::process::Child;
#[cfg(unix)]
use tokio::process::Command;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, accept_async_with_config, client_async_with_config};

use crate::codex_connection_driver_protocol::{
    THREAD_ATTACH_METHOD, UPSTREAM_REFUSED_METHOD, advertise_thread_attach,
};

// A program of its own, beside the backend and without its log.
#[allow(clippy::print_stderr)]
pub mod native;
pub(crate) mod state;
#[cfg(windows)]
pub(crate) mod windows;

use state::*;

/// The largest message the driver builds or passes on: what a client reads.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// The largest message a Chat's driver reads from its Codex. One over
/// [`MAX_MESSAGE_BYTES`] up to this size is refused in its place, and the
/// driver runs on; past it the driver ends with its Codex, as every larger
/// message once ended it, cutting the turn in it (#3099: a whole history of
/// 200 MB, read in one reply).
pub(crate) const MAX_UPSTREAM_MESSAGE_BYTES: usize = 1024 * 1024 * 1024;
/// A first app-server start can index the whole rollout history under Codex's
/// 15-minute backfill lease before it listens. Stopping it earlier leaves the
/// lease held and every Codex session sharing that home fails until it lapses.
/// A server that exits is still reported as soon as it exits.
pub(crate) const UPSTREAM_READY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub(crate) const UPSTREAM_READY_INTERVAL: Duration = Duration::from_millis(25);
/// How long a client may take until its connection is one. A silent one must
/// not hold up the next.
pub(crate) const CLIENT_PATIENCE: Duration = Duration::from_secs(10);

/// Starts every error code of this driver, as launch details carry it.
pub(crate) const ERROR_PREFIX: &str = "dure_codex_connection_driver_";

#[derive(Debug)]
pub struct CodexConnectionDriverError {
    pub(crate) reason: &'static str,
}

impl CodexConnectionDriverError {
    fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    // Hmux keeps this with the exact failed session, visible to `dure sessions
    // show`. Only the driver's fixed reason goes there, never Codex's stderr.
    fn report_exit(&self) {
        let diagnostic =
            ProviderExitDiagnostic::from_stderr_tail(None, None, self.reason, false, str::to_owned);
        let _ = hmux_runtime_contract::leave_provider_exit_diagnostic(&diagnostic);
    }

    // The recorded diagnostic is untrusted. Reconstruct only a known startup
    // error, even if another program supplied the diagnostic.
    pub(crate) fn launch_detail(diagnostic: &ProviderExitDiagnostic) -> Option<String> {
        if diagnostic.stderr_truncated {
            return None;
        }
        [
            "arguments_invalid",
            "socket_target_invalid",
            "socket_parent_invalid",
            "socket_parent_unsafe",
            "socket_path_too_long",
            "native_socket_directory_failed",
            "upstream_launch_failed",
            "upstream_socket_unsafe",
            "upstream_readiness_failed",
            "upstream_exited",
            "upstream_connect_failed",
            "upstream_handshake_failed",
            "upstream_closed",
            "upstream_read_failed",
            "upstream_write_failed",
            "upstream_initialize_invalid",
            "upstream_initialize_failed",
            "message_type_invalid",
            "message_too_large",
            "message_json_invalid",
            "endpoint_bind_failed",
            "endpoint_permissions_failed",
            "endpoint_accept_failed",
        ]
        .into_iter()
        .find(|reason| *reason == diagnostic.stderr_tail)
        .map(|reason| Self::new(reason).to_string())
    }
}

impl std::fmt::Display for CodexConnectionDriverError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{ERROR_PREFIX}{}", self.reason)
    }
}

impl std::error::Error for CodexConnectionDriverError {}

pub(crate) struct DriverOptions {
    pub(crate) endpoint: PathBuf,
    /// On Windows the driver chooses it itself (`windows`).
    #[cfg(unix)]
    pub(crate) upstream: PathBuf,
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<OsString>,
}

impl DriverOptions {
    fn parse(
        arguments: impl Iterator<Item = OsString>,
    ) -> Result<Self, CodexConnectionDriverError> {
        let mut endpoint = None;
        #[cfg(unix)]
        let mut upstream = None;
        let mut arguments = arguments;
        loop {
            let argument = arguments
                .next()
                .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
            if argument == "--" {
                break;
            }
            let value = arguments
                .next()
                .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
            match argument.to_str() {
                Some("--endpoint") if endpoint.is_none() => endpoint = Some(PathBuf::from(value)),
                #[cfg(unix)]
                Some("--upstream") if upstream.is_none() => upstream = Some(PathBuf::from(value)),
                _ => return Err(CodexConnectionDriverError::new("arguments_invalid")),
            }
        }
        let executable = arguments
            .next()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
        let arguments = arguments.collect::<Vec<_>>();
        if arguments.is_empty() {
            return Err(CodexConnectionDriverError::new("arguments_invalid"));
        }
        let endpoint =
            endpoint.ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
        #[cfg(unix)]
        let upstream =
            upstream.ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
        #[cfg(unix)]
        if endpoint == upstream || endpoint.parent() != upstream.parent() {
            return Err(CodexConnectionDriverError::new("arguments_invalid"));
        }
        Ok(Self {
            endpoint,
            #[cfg(unix)]
            upstream,
            executable,
            arguments,
        })
    }
}

pub(crate) type Socket = WebSocketStream<LocalStream>;

pub async fn run_from_arguments(
    arguments: impl Iterator<Item = OsString>,
) -> Result<(), CodexConnectionDriverError> {
    run_chat(arguments)
        .await
        .inspect_err(CodexConnectionDriverError::report_exit)
}

async fn run_chat(
    arguments: impl Iterator<Item = OsString>,
) -> Result<(), CodexConnectionDriverError> {
    let options = DriverOptions::parse(arguments)?;
    validate_socket_target(&options.endpoint)?;
    #[cfg(unix)]
    validate_socket_target(&options.upstream)?;
    let mut command = codex(&options.executable)?;
    command
        .args(&options.arguments)
        .env_remove(hmux_runtime_contract::HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    let result = {
        let mut child = command
            .spawn()
            .map_err(|_| CodexConnectionDriverError::new("upstream_launch_failed"))?;
        let result = run_driver(&options, &mut child).await;
        cleanup_socket(&options.upstream);
        result
    };
    #[cfg(windows)]
    let result = {
        let folder = windows::SocketFolder::create()?;
        let (mut child, server) = folder.start_server(&mut command)?;
        match connect_upstream(&server, &mut child, MAX_UPSTREAM_MESSAGE_BYTES).await {
            Ok(upstream) => drive(&options, upstream, &mut child).await,
            Err(error) => Err(error),
        }
    };
    cleanup_socket(&options.endpoint);
    result
}

#[cfg(unix)]
pub(crate) async fn run_driver(
    options: &DriverOptions,
    child: &mut Child,
) -> Result<(), CodexConnectionDriverError> {
    let upstream = connect_upstream(&options.upstream, child, MAX_UPSTREAM_MESSAGE_BYTES).await?;
    drive(options, upstream, child).await
}

pub(crate) async fn drive(
    options: &DriverOptions,
    mut upstream: Socket,
    child: &mut Child,
) -> Result<(), CodexConnectionDriverError> {
    let mut initialize_result = initialize_upstream(&mut upstream).await?;
    if !advertise_thread_attach(&mut initialize_result) {
        return Err(CodexConnectionDriverError::new(
            "upstream_initialize_invalid",
        ));
    }
    let listener = bind_endpoint(&options.endpoint)?;
    let mut state = DriverState::new(initialize_result);
    loop {
        let accepted = if state.retained.can_read_upstream() {
            tokio::select! {
                status = child.wait() => return child_exited(status),
                accepted = listener.accept() => accepted
                    .map_err(|_| CodexConnectionDriverError::new("endpoint_accept_failed"))?,
                message = upstream.next() => {
                    let message = message.ok_or_else(|| CodexConnectionDriverError::new("upstream_closed"))?
                        .map_err(|_| CodexConnectionDriverError::new("upstream_read_failed"))?;
                    capture_upstream_message(&mut upstream, &mut state, message).await?;
                    continue;
                }
            }
        } else {
            tokio::select! {
                status = child.wait() => return child_exited(status),
                accepted = listener.accept() => accepted
                    .map_err(|_| CodexConnectionDriverError::new("endpoint_accept_failed"))?,
            }
        };
        let Some(downstream) = taken_client(accepted).await else {
            // An uninitialized client owns no provider work. Reject only this
            // connection, including queued peers that closed while the UI ran.
            continue;
        };
        serve_downstream(&mut upstream, downstream, child, &mut state).await?;
    }
}

async fn serve_downstream(
    upstream: &mut Socket,
    mut downstream: Socket,
    child: &mut Child,
    state: &mut DriverState,
) -> Result<(), CodexConnectionDriverError> {
    let connection_id = state.next_connection()?;
    let mut initialize_replied = false;
    let mut ready = false;
    loop {
        let can_read_upstream = state.retained.can_read_upstream();
        tokio::select! {
            status = child.wait() => return child_exited(status),
            message = downstream.next() => {
                let Some(message) = message else {
                    state.detach(connection_id)?;
                    return Ok(());
                };
                let message = match message {
                    Ok(message) => message,
                    Err(_) => {
                        state.detach(connection_id)?;
                        return Ok(());
                    }
                };
                match message {
                    Message::Ping(payload) => {
                        if downstream.send(Message::Pong(payload)).await.is_err() {
                            state.detach(connection_id)?;
                            return Ok(());
                        }
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) => {
                        state.detach(connection_id)?;
                        return Ok(());
                    }
                    Message::Text(_) | Message::Binary(_) => {
                        let message = message_json(message)?;
                        let outcome = handle_downstream_message(
                            upstream,
                            &mut downstream,
                            state,
                            connection_id,
                            &mut initialize_replied,
                            &mut ready,
                            message,
                        ).await?;
                        if !outcome {
                            state.detach(connection_id)?;
                            return Ok(());
                        }
                    }
                    Message::Frame(_) => {
                        return Err(CodexConnectionDriverError::new("downstream_message_invalid"));
                    }
                }
            }
            message = upstream.next(), if can_read_upstream => {
                let message = message.ok_or_else(|| CodexConnectionDriverError::new("upstream_closed"))?
                    .map_err(|_| CodexConnectionDriverError::new("upstream_read_failed"))?;
                if !handle_upstream_for_downstream(
                    upstream,
                    &mut downstream,
                    state,
                    connection_id,
                    ready,
                    message,
                ).await? {
                    state.detach(connection_id)?;
                    return Ok(());
                }
            }
        }
    }
}

async fn handle_downstream_message(
    upstream: &mut Socket,
    downstream: &mut Socket,
    state: &mut DriverState,
    connection_id: u64,
    initialize_replied: &mut bool,
    ready: &mut bool,
    mut message: Value,
) -> Result<bool, CodexConnectionDriverError> {
    let method = message.get("method").and_then(Value::as_str);
    if !*ready {
        if method == Some("initialize") && !*initialize_replied {
            let id = message
                .get("id")
                .cloned()
                .ok_or_else(|| CodexConnectionDriverError::new("downstream_initialize_invalid"))?;
            *initialize_replied = true;
            return send_json(
                downstream,
                &json!({ "id": id, "result": state.initialize_result }),
            )
            .await;
        }
        if method == Some("initialized") && *initialize_replied && message.get("id").is_none() {
            *ready = true;
            return replay_retained(downstream, &mut state.retained, connection_id).await;
        }
        return Err(CodexConnectionDriverError::new(
            "downstream_initialize_invalid",
        ));
    }
    if matches!(method, Some("initialize" | "initialized")) {
        return Err(CodexConnectionDriverError::new(
            "downstream_initialize_invalid",
        ));
    }
    if method == Some(THREAD_ATTACH_METHOD) {
        return handle_thread_attach(upstream, downstream, state, connection_id, message).await;
    }
    if method.is_some() {
        if message.get("id").is_some() {
            let kind = if method == Some("turn/start") {
                message
                    .pointer("/params/threadId")
                    .and_then(Value::as_str)
                    .filter(|thread_id| {
                        state
                            .attached_thread
                            .as_ref()
                            .is_some_and(|attached| attached.thread_id.as_str() == *thread_id)
                    })
                    .map(|thread_id| ClientRequestKind::TurnStart {
                        thread_id: thread_id.into(),
                    })
                    .unwrap_or(ClientRequestKind::Passthrough)
            } else {
                ClientRequestKind::Passthrough
            };
            state.route_client_request(connection_id, &mut message, kind)?;
        }
        send_upstream(upstream, &message).await?;
        Ok(true)
    } else if message.get("id").is_some()
        && (message.get("result").is_some() || message.get("error").is_some())
    {
        let id = message
            .get("id")
            .ok_or_else(|| CodexConnectionDriverError::new("downstream_message_invalid"))?;
        if !state.retained.remove_server_request(id)? {
            return Err(CodexConnectionDriverError::new("server_response_stale"));
        }
        send_upstream(upstream, &message).await?;
        Ok(true)
    } else {
        Err(CodexConnectionDriverError::new(
            "downstream_message_invalid",
        ))
    }
}

async fn handle_thread_attach(
    upstream: &mut Socket,
    downstream: &mut Socket,
    state: &mut DriverState,
    connection_id: u64,
    mut message: Value,
) -> Result<bool, CodexConnectionDriverError> {
    let downstream_id = message
        .get("id")
        .cloned()
        .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
    let attach = message
        .get("params")
        .and_then(Value::as_object)
        .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
    let method = attach
        .get("method")
        .and_then(Value::as_str)
        .filter(|method| matches!(*method, "thread/start" | "thread/resume"))
        .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
    let params = attach
        .get("params")
        .filter(|params| params.is_object())
        .cloned()
        .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
    let intent = ThreadAttachIntent {
        method: method.into(),
        params,
    };

    if let Some(attached) = state.attached_thread.as_ref() {
        let matches_attached = if intent.method == "thread/start" {
            intent == attached.launch
        } else {
            intent.params.get("threadId").and_then(Value::as_str)
                == Some(attached.thread_id.as_str())
        };
        if !matches_attached {
            return Err(CodexConnectionDriverError::new("thread_attach_conflict"));
        }
        if !attached.materialized {
            return send_json(
                downstream,
                &json!({ "id": downstream_id, "result": attached.result }),
            )
            .await;
        }
        let (refresh, paged) = attached.refresh_params(&intent);
        let base_result = attached.result.clone();
        let request = message
            .as_object_mut()
            .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
        request.insert("method".into(), Value::String("thread/read".into()));
        request.insert("params".into(), refresh);
        state.route_client_request(
            connection_id,
            &mut message,
            ClientRequestKind::ThreadRefresh { base_result, paged },
        )?;
        send_upstream(upstream, &message).await?;
        return Ok(true);
    }

    let mut pending_conflict = false;
    for route in state.client_requests.values_mut() {
        let ClientRequestKind::ThreadLaunch(pending) = &route.kind else {
            continue;
        };
        if intent.joins(pending) {
            route.connection_id = connection_id;
            route.downstream_id = downstream_id;
            return Ok(true);
        }
        pending_conflict = true;
    }
    if pending_conflict {
        return Err(CodexConnectionDriverError::new("thread_attach_conflict"));
    }

    let request = message
        .as_object_mut()
        .ok_or_else(|| CodexConnectionDriverError::new("thread_attach_invalid"))?;
    request.insert("method".into(), Value::String(intent.method.clone()));
    request.insert("params".into(), intent.params.clone());
    state.route_client_request(
        connection_id,
        &mut message,
        ClientRequestKind::ThreadLaunch(intent),
    )?;
    send_upstream(upstream, &message).await?;
    Ok(true)
}

async fn capture_upstream_message(
    upstream: &mut Socket,
    state: &mut DriverState,
    message: Message,
) -> Result<(), CodexConnectionDriverError> {
    match message {
        Message::Ping(payload) => upstream
            .send(Message::Pong(payload))
            .await
            .map_err(|_| CodexConnectionDriverError::new("upstream_write_failed")),
        Message::Pong(_) => Ok(()),
        Message::Close(_) => Err(CodexConnectionDriverError::new("upstream_closed")),
        Message::Text(_) | Message::Binary(_) => {
            let (message, refused) = read_upstream(upstream, message).await?;
            if let Some(refused) = refused {
                retain_upstream_event(&mut state.retained, refused)?;
            }
            let Some(message) = message else {
                return Ok(());
            };
            observe_thread_materialized(state, &message);
            if complete_client_request(state, &message)?.is_some() {
                return Ok(());
            }
            retain_upstream_event(&mut state.retained, message)
        }
        Message::Frame(_) => Err(CodexConnectionDriverError::new("upstream_message_invalid")),
    }
}

async fn handle_upstream_for_downstream(
    upstream: &mut Socket,
    downstream: &mut Socket,
    state: &mut DriverState,
    connection_id: u64,
    ready: bool,
    message: Message,
) -> Result<bool, CodexConnectionDriverError> {
    let message = match message {
        Message::Ping(payload) => {
            upstream
                .send(Message::Pong(payload))
                .await
                .map_err(|_| CodexConnectionDriverError::new("upstream_write_failed"))?;
            return Ok(true);
        }
        Message::Pong(_) => return Ok(true),
        Message::Close(_) => return Err(CodexConnectionDriverError::new("upstream_closed")),
        Message::Text(_) | Message::Binary(_) => {
            let (message, refused) = read_upstream(upstream, message).await?;
            if let Some(refused) = refused
                && !(ready && send_json(downstream, &refused).await?)
            {
                state.retained.retain_notification(refused)?;
            }
            match message {
                Some(message) => message,
                None => return Ok(true),
            }
        }
        Message::Frame(_) => {
            return Err(CodexConnectionDriverError::new("upstream_message_invalid"));
        }
    };
    observe_thread_materialized(state, &message);
    if let Some((route, mut response)) = complete_client_request(state, &message)? {
        if route.connection_id != connection_id || !ready {
            return Ok(true);
        }
        response
            .as_object_mut()
            .ok_or_else(|| CodexConnectionDriverError::new("upstream_message_invalid"))?
            .insert("id".into(), route.downstream_id);
        return send_json(downstream, &response).await;
    }
    let method = message.get("method").and_then(Value::as_str);
    let Some(_) = method else {
        return Err(CodexConnectionDriverError::new("upstream_message_invalid"));
    };
    if message.get("id").is_some() {
        let key = state
            .retained
            .retain_server_request(message.clone(), false)?;
        if !ready {
            state.retained.queue_server_request(&key)?;
            return Ok(true);
        }
        let delivered = send_json(downstream, &message).await?;
        state
            .retained
            .record_server_request_delivery(&key, connection_id, delivered)?;
        return Ok(delivered);
    }
    state.retained.resolve_from_notification(&message);
    if !ready {
        state.retained.retain_notification(message)?;
        return Ok(true);
    }
    match send_json(downstream, &message).await? {
        true => Ok(true),
        false => {
            state.retained.retain_notification(message)?;
            Ok(false)
        }
    }
}

async fn replay_retained(
    downstream: &mut Socket,
    retained: &mut RetainedUpstream,
    connection_id: u64,
) -> Result<bool, CodexConnectionDriverError> {
    while let Some(delivery) = retained.deliveries.pop_front() {
        match delivery {
            RetainedDelivery::Notification {
                message,
                encoded_bytes,
            } => {
                retained.encoded_bytes = retained.encoded_bytes.saturating_sub(encoded_bytes);
                if !send_json(downstream, &message).await? {
                    retained.encoded_bytes = retained.encoded_bytes.saturating_add(encoded_bytes);
                    retained
                        .deliveries
                        .push_front(RetainedDelivery::Notification {
                            message,
                            encoded_bytes,
                        });
                    return Ok(false);
                }
            }
            RetainedDelivery::ServerRequest(key) => {
                let Some(message) = retained.server_requests.get_mut(&key).map(|request| {
                    request.queued = false;
                    request.message.clone()
                }) else {
                    continue;
                };
                if !send_json(downstream, &message).await? {
                    retained.queue_server_request(&key)?;
                    return Ok(false);
                }
                retained.record_server_request_delivery(&key, connection_id, true)?;
            }
        }
    }
    let replay = retained
        .server_requests
        .iter()
        .filter(|(_, request)| request.delivered_to != Some(connection_id))
        .map(|(key, request)| (key.clone(), request.message.clone()))
        .collect::<Vec<_>>();
    for (key, message) in replay {
        if !send_json(downstream, &message).await? {
            retained.queue_server_request(&key)?;
            return Ok(false);
        }
        retained.record_server_request_delivery(&key, connection_id, true)?;
    }
    Ok(true)
}

async fn initialize_upstream(upstream: &mut Socket) -> Result<Value, CodexConnectionDriverError> {
    send_upstream(
        upstream,
        &json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "dure",
                    "title": "Dure",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "capabilities": {
                    "experimentalApi": false,
                    "requestAttestation": false,
                },
            },
        }),
    )
    .await?;
    let result = loop {
        let message = upstream
            .next()
            .await
            .ok_or_else(|| CodexConnectionDriverError::new("upstream_closed"))?
            .map_err(|_| CodexConnectionDriverError::new("upstream_read_failed"))?;
        match message {
            Message::Ping(payload) => upstream
                .send(Message::Pong(payload))
                .await
                .map_err(|_| CodexConnectionDriverError::new("upstream_write_failed"))?,
            Message::Pong(_) => {}
            Message::Close(_) => return Err(CodexConnectionDriverError::new("upstream_closed")),
            Message::Text(_) | Message::Binary(_) => {
                let message = message_json(message)?;
                if message.get("id").and_then(Value::as_u64) != Some(1) {
                    return Err(CodexConnectionDriverError::new(
                        "upstream_initialize_invalid",
                    ));
                }
                if let Some(result) = message.get("result") {
                    break result.clone();
                }
                return Err(CodexConnectionDriverError::new(
                    "upstream_initialize_failed",
                ));
            }
            Message::Frame(_) => {
                return Err(CodexConnectionDriverError::new(
                    "upstream_initialize_invalid",
                ));
            }
        }
    };
    send_upstream(upstream, &json!({ "method": "initialized", "params": {} })).await?;
    Ok(result)
}

#[cfg(windows)]
use windows::codex;

#[cfg(unix)]
#[expect(clippy::unnecessary_wraps, reason = "Windows can find no Node")]
fn codex(executable: impl AsRef<std::ffi::OsStr>) -> Result<Command, CodexConnectionDriverError> {
    Ok(Command::new(executable))
}

/// The connection of a client of this account that says what it is in time.
pub(crate) async fn taken_client(client: UncheckedStream) -> Option<Socket> {
    let connecting = async {
        let stream = client.check().await.ok()?;
        enlarge_send_buffer(&stream);
        accept_async_with_config(stream, Some(websocket_configuration()))
            .await
            .ok()
    };
    tokio::time::timeout(CLIENT_PATIENCE, connecting)
        .await
        .ok()
        .flatten()
}

/// The connection to the app-server `child` serves at `server`, reading
/// messages of up to `limit` bytes.
#[cfg(windows)]
async fn connect_upstream(
    server: &windows::AppServer,
    child: &mut Child,
    limit: usize,
) -> Result<Socket, CodexConnectionDriverError> {
    let deadline = Instant::now() + UPSTREAM_READY_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(stream) = server.connect().await? {
            return handshake_upstream(stream, limit).await;
        }
        tokio::select! {
            biased;
            status = child.wait() => return child_exited(status),
            () = tokio::time::sleep(UPSTREAM_READY_INTERVAL) => {}
        }
    }
    Err(CodexConnectionDriverError::new("upstream_readiness_failed"))
}

/// The connection to the app-server `child` serves at `path`, reading
/// messages of up to `limit` bytes.
#[cfg(unix)]
pub(crate) async fn connect_upstream(
    path: &Path,
    child: &mut Child,
    limit: usize,
) -> Result<Socket, CodexConnectionDriverError> {
    let daemon_directory = dunce::canonicalize("/tmp")
        .map(|root| root.join(format!("codex-daemon-{}", unsafe { libc::geteuid() })))
        .map_err(|_| CodexConnectionDriverError::new("upstream_socket_unsafe"))?;
    connect_upstream_in(path, child, &daemon_directory, limit).await
}

/// Codex 0.156+ binds inside its per-user daemon directory and publishes the
/// requested path as a symlink. Accept only the alias Codex itself derives:
/// sha256 of the canonical requested path, in a user-owned 0700 directory.
#[cfg(unix)]
pub(crate) fn codex_protected_socket_path(
    alias: &Path,
    daemon_directory: &Path,
) -> Result<PathBuf, CodexConnectionDriverError> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let unsafe_socket = || CodexConnectionDriverError::new("upstream_socket_unsafe");
    let parent = dunce::canonicalize(alias.parent().ok_or_else(unsafe_socket)?)
        .map_err(|_| unsafe_socket())?;
    let name = alias.file_name().ok_or_else(unsafe_socket)?;
    let hash = Sha256::digest(parent.join(name).as_os_str().as_bytes());
    Ok(daemon_directory.join(format!("{hash:x}")))
}

#[cfg(unix)]
fn codex_rendezvous_socket(
    alias: &Path,
    daemon_directory: &Path,
) -> Result<PathBuf, CodexConnectionDriverError> {
    let unsafe_socket = || CodexConnectionDriverError::new("upstream_socket_unsafe");
    let physical = codex_protected_socket_path(alias, daemon_directory)?;
    if fs::read_link(alias).map_err(|_| unsafe_socket())? != physical {
        return Err(unsafe_socket());
    }
    let uid = unsafe { libc::geteuid() };
    let directory = fs::symlink_metadata(daemon_directory).map_err(|_| unsafe_socket())?;
    let socket = fs::symlink_metadata(&physical).map_err(|_| unsafe_socket())?;
    if !directory.is_dir()
        || directory.uid() != uid
        || directory.permissions().mode() & 0o777 != 0o700
        || !socket.file_type().is_socket()
        || socket.uid() != uid
    {
        return Err(unsafe_socket());
    }
    Ok(physical)
}

#[cfg(unix)]
pub(crate) async fn connect_upstream_in(
    path: &Path,
    child: &mut Child,
    daemon_directory: &Path,
    limit: usize,
) -> Result<Socket, CodexConnectionDriverError> {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};

    let deadline = Instant::now() + UPSTREAM_READY_TIMEOUT;
    while Instant::now() < deadline {
        let connected = match fs::symlink_metadata(path) {
            Ok(metadata)
                if metadata.file_type().is_socket()
                    && metadata.uid() == unsafe { libc::geteuid() } =>
            {
                fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                    .map_err(|_| CodexConnectionDriverError::new("upstream_socket_unsafe"))?;
                LocalStream::connect(path).await
            }
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let socket = codex_rendezvous_socket(path, daemon_directory)?;
                LocalStream::connect(socket).await
            }
            Err(error) if error.kind() == NotFound => Err(error),
            _ => return Err(CodexConnectionDriverError::new("upstream_socket_unsafe")),
        };
        // bind publishes a path before listen. It may also disappear between
        // validation and connect. Recheck ownership on every attempt.
        match connected {
            Ok(stream) => return handshake_upstream(stream, limit).await,
            Err(error) if matches!(error.kind(), ConnectionRefused | NotFound) => {}
            Err(_) => return Err(CodexConnectionDriverError::new("upstream_connect_failed")),
        }
        tokio::select! {
            biased;
            status = child.wait() => return child_exited(status),
            _ = tokio::time::sleep_until(deadline.min(Instant::now() + UPSTREAM_READY_INTERVAL)) => {}
        }
    }
    Err(CodexConnectionDriverError::new("upstream_readiness_failed"))
}

/// Where a server is that runs already.
#[cfg(unix)]
pub(crate) type UpstreamAddress = PathBuf;
#[cfg(windows)]
pub(crate) type UpstreamAddress = windows::AppServer;

#[cfg(windows)]
async fn open_upstream(server: &UpstreamAddress) -> Result<Socket, CodexConnectionDriverError> {
    let stream = server
        .connect()
        .await?
        .ok_or_else(|| CodexConnectionDriverError::new("upstream_connect_failed"))?;
    handshake_upstream(stream, MAX_MESSAGE_BYTES).await
}

#[cfg(unix)]
pub(crate) async fn open_upstream(path: &Path) -> Result<Socket, CodexConnectionDriverError> {
    let stream = LocalStream::connect(path)
        .await
        .map_err(|_| CodexConnectionDriverError::new("upstream_connect_failed"))?;
    handshake_upstream(stream, MAX_MESSAGE_BYTES).await
}

pub(crate) async fn handshake_upstream(
    stream: LocalStream,
    limit: usize,
) -> Result<Socket, CodexConnectionDriverError> {
    enlarge_send_buffer(&stream);
    let request = "ws://localhost/"
        .into_client_request()
        .map_err(|_| CodexConnectionDriverError::new("upstream_handshake_failed"))?;
    let configuration = WebSocketConfig::default()
        .max_message_size(Some(limit))
        .max_frame_size(Some(limit));
    client_async_with_config(request, stream, Some(configuration))
        .await
        .map(|(socket, _)| socket)
        .map_err(|_| CodexConnectionDriverError::new("upstream_handshake_failed"))
}

fn validate_socket_target(path: &Path) -> Result<(), CodexConnectionDriverError> {
    crate::private_driver_socket::validate_socket_target(path)
        .map_err(CodexConnectionDriverError::new)
}

pub(crate) fn bind_endpoint(path: &Path) -> Result<LocalListener, CodexConnectionDriverError> {
    crate::private_driver_socket::bind_endpoint(path).map_err(CodexConnectionDriverError::new)
}

use crate::private_driver_socket::{cleanup_socket, enlarge_send_buffer};

pub(crate) fn websocket_configuration() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
}

pub(crate) fn message_json(message: Message) -> Result<Value, CodexConnectionDriverError> {
    let bytes = match message {
        Message::Text(source) => source.as_bytes().to_vec(),
        Message::Binary(source) => source.to_vec(),
        _ => return Err(CodexConnectionDriverError::new("message_type_invalid")),
    };
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(CodexConnectionDriverError::new("message_too_large"));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| CodexConnectionDriverError::new("message_json_invalid"))
}

/// The answer in place of a message from Codex larger than the driver builds.
pub(crate) const TOO_LARGE: &str = "Dure could not read this message: it is larger than 64 MiB";

/// A message from Codex as the driver passes it on. One larger than
/// [`MAX_MESSAGE_BYTES`] is read only for what it answers or asks: a reply
/// becomes an error answer to its request, a request Codex made is refused
/// to Codex, and a notification is dropped (`None`). Either ended the driver
/// and its Codex before, and the turn running in it. The second value tells
/// the backend what was refused ([`UPSTREAM_REFUSED_METHOD`]), never what
/// it held.
async fn read_upstream(
    upstream: &mut Socket,
    message: Message,
) -> Result<(Option<Value>, Option<Value>), CodexConnectionDriverError> {
    let size = match &message {
        Message::Text(source) => source.len(),
        Message::Binary(source) => source.len(),
        _ => return Err(CodexConnectionDriverError::new("message_type_invalid")),
    };
    if size <= MAX_MESSAGE_BYTES {
        return message_json(message).map(|message| (Some(message), None));
    }
    #[derive(serde::Deserialize)]
    struct Envelope {
        id: Option<Value>,
        method: Option<String>,
    }
    let bytes = match &message {
        Message::Text(source) => source.as_bytes(),
        Message::Binary(source) => source,
        _ => return Err(CodexConnectionDriverError::new("message_type_invalid")),
    };
    let envelope: Envelope = serde_json::from_slice(bytes)
        .map_err(|_| CodexConnectionDriverError::new("message_json_invalid"))?;
    let refused = |id| json!({ "id": id, "error": { "code": -32603, "message": TOO_LARGE } });
    let kind = match (&envelope.id, &envelope.method) {
        (Some(_), None) => "reply",
        (Some(_), Some(_)) => "request",
        (None, _) => "notification",
    };
    let told = json!({
        "method": UPSTREAM_REFUSED_METHOD,
        "params": {
            "kind": kind,
            "method": envelope.method,
            "id": envelope.id,
            "bytes": size,
        },
    });
    match envelope {
        Envelope {
            id: Some(id),
            method: None,
        } => Ok((Some(refused(id)), Some(told))),
        Envelope {
            id: Some(id),
            method: Some(_),
        } => send_upstream(upstream, &refused(id))
            .await
            .map(|()| (None, Some(told))),
        Envelope { id: None, .. } => Ok((None, Some(told))),
    }
}

async fn send_json(socket: &mut Socket, value: &Value) -> Result<bool, CodexConnectionDriverError> {
    let source = serde_json::to_string(value)
        .map_err(|_| CodexConnectionDriverError::new("message_json_invalid"))?;
    Ok(socket.send(Message::Text(source.into())).await.is_ok())
}

async fn send_upstream(
    socket: &mut Socket,
    value: &Value,
) -> Result<(), CodexConnectionDriverError> {
    if send_json(socket, value).await? {
        Ok(())
    } else {
        Err(CodexConnectionDriverError::new("upstream_write_failed"))
    }
}

fn child_exited<T>(
    status: std::io::Result<std::process::ExitStatus>,
) -> Result<T, CodexConnectionDriverError> {
    let _ = status;
    Err(CodexConnectionDriverError::new("upstream_exited"))
}
