use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use dure_backend_client::local_stream::{LocalStream, connect_to_own};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Duration, timeout};
use tokio_tungstenite::client_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::managed_provider_connection::{REQUEST_TIMEOUT, RequestPatience};

pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = MAX_MESSAGE_BYTES;
const COMMAND_CAPACITY: usize = 64;
const INCOMING_CAPACITY: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct JsonRpcSocketClientError {
    pub code: String,
    pub detail: String,
}

impl JsonRpcSocketClientError {
    fn new(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for JsonRpcSocketClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for JsonRpcSocketClientError {}

#[derive(Clone, Debug)]
pub(crate) struct JsonRpcSocketIncomingV1 {
    pub method: String,
    pub id: Option<Value>,
    pub params: Value,
    /// Its place among the notifications and server requests the connection
    /// delivered, from 1. An [`OrderedReply`] says which of them came first.
    pub sequence: u64,
}

/// A reply, and how many notifications and server requests the connection
/// had delivered before it: those whose `sequence` is at most
/// `incoming_before` came first.
#[derive(Clone, Debug)]
pub(crate) struct OrderedReply {
    pub result: Value,
    pub incoming_before: u64,
}

/// How a connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectionEnd {
    /// This client let go of it ([`JsonRpcSocketClient::detach`]) before it
    /// ended otherwise.
    Detached,
    /// It closed or broke.
    Closed,
}

type PendingReply = oneshot::Sender<(Result<Value, JsonRpcSocketClientError>, u64)>;

/// A request that failed, and whether the app server may have taken it.
#[derive(Debug)]
pub(crate) struct LostRequest {
    pub error: JsonRpcSocketClientError,
    /// It was written to the connection and no reply came.
    pub unanswered: bool,
}

enum ClientCommand {
    Request {
        id: u64,
        method: String,
        params: Value,
        reply: PendingReply,
        /// Set once the request was written to the connection.
        sent: Arc<AtomicBool>,
    },
    Notification {
        method: String,
        params: Value,
        written: oneshot::Sender<Result<(), JsonRpcSocketClientError>>,
    },
    Response {
        id: Value,
        result: Result<Value, JsonRpcSocketClientError>,
        delivered: Option<watch::Sender<bool>>,
        written: oneshot::Sender<Result<(), JsonRpcSocketClientError>>,
    },
}

#[derive(Clone)]
pub(crate) struct JsonRpcSocketClient {
    commands: mpsc::Sender<ClientCommand>,
    close: watch::Sender<bool>,
    detach: watch::Sender<bool>,
    end: watch::Receiver<Option<ConnectionEnd>>,
    connected: Arc<AtomicBool>,
    delivered: Arc<AtomicU64>,
    next_request_id: Arc<AtomicU64>,
    patience: RequestPatience,
}

pub(crate) struct JsonRpcSocketIncoming {
    receiver: mpsc::Receiver<JsonRpcSocketIncomingV1>,
}

struct ConnectionGuard {
    close: watch::Sender<bool>,
    connected: Arc<AtomicBool>,
    armed: bool,
}

impl ConnectionGuard {
    fn new(close: &watch::Sender<bool>, connected: &Arc<AtomicBool>) -> Self {
        Self {
            close: close.clone(),
            connected: Arc::clone(connected),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if self.armed {
            self.connected.store(false, Ordering::SeqCst);
            self.close.send_replace(true);
        }
    }
}

impl JsonRpcSocketIncoming {
    pub(crate) async fn recv(&mut self) -> Option<JsonRpcSocketIncomingV1> {
        self.receiver.recv().await
    }

    /// Takes messages out as they arrive while the caller still waits for
    /// replies, until [`EarlyIncoming::hand_over`]. A full incoming channel
    /// stops the connection's reader, and then the replies are never read
    /// (#2501). The collection is bounded by the messages' encoded size, not
    /// their count: past `max_bytes` it closes `client`'s connection, so
    /// every waiting request fails at once, and nothing is handed over.
    pub(crate) fn collect_early(
        mut self,
        client: &JsonRpcSocketClient,
        max_bytes: usize,
    ) -> EarlyIncoming {
        let (stop, mut stopped) = oneshot::channel::<()>();
        let overflowed = Arc::new(AtomicBool::new(false));
        let over = Arc::clone(&overflowed);
        let client = client.clone();
        let collector = tokio::spawn(async move {
            let mut early = Vec::new();
            let mut bytes = 0_usize;
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    event = self.receiver.recv() => {
                        let Some(event) = event else { break };
                        bytes = bytes.saturating_add(encoded_len(&event));
                        early.push(event);
                        if bytes > max_bytes {
                            over.store(true, Ordering::SeqCst);
                            client.disconnect();
                            break;
                        }
                    }
                }
            }
            (early, self)
        });
        EarlyIncoming {
            stop,
            overflowed,
            collector,
        }
    }
}

/// The messages a connection delivers while its opener waits for replies
/// ([`JsonRpcSocketIncoming::collect_early`]).
pub(crate) struct EarlyIncoming {
    stop: oneshot::Sender<()>,
    overflowed: Arc<AtomicBool>,
    collector: tokio::task::JoinHandle<(Vec<JsonRpcSocketIncomingV1>, JsonRpcSocketIncoming)>,
}

/// What arrived while the opener waited, in order, and the channel the
/// messages after it arrive on.
pub(crate) struct HandedOverIncoming {
    pub early: Vec<JsonRpcSocketIncomingV1>,
    pub incoming: JsonRpcSocketIncoming,
}

impl EarlyIncoming {
    /// Whether the collection passed its bound and closed the connection.
    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed.load(Ordering::SeqCst)
    }

    /// Stops collecting and hands over what arrived, then the channel.
    pub(crate) async fn hand_over(self) -> Result<HandedOverIncoming, JsonRpcSocketClientError> {
        let _ = self.stop.send(());
        let (early, incoming) = self.collector.await.map_err(|_| {
            JsonRpcSocketClientError::new("incoming_collector_failed", "collector ended")
        })?;
        if self.overflowed.load(Ordering::SeqCst) {
            return Err(JsonRpcSocketClientError::new(
                "incoming_backlog_exceeded",
                "messages before the replies passed their bound",
            ));
        }
        Ok(HandedOverIncoming { early, incoming })
    }
}

/// The bytes a message takes, as a bound on what is held for it.
fn encoded_len(event: &JsonRpcSocketIncomingV1) -> usize {
    event.method.len() + event.params.to_string().len()
}

impl JsonRpcSocketClient {
    /// Connects. The peer has as long to take the connection as `patience`
    /// gives a request, and each request then waits as it says.
    pub(crate) async fn connect(
        socket_path: &Path,
        patience: RequestPatience,
    ) -> Result<(Self, JsonRpcSocketIncoming), JsonRpcSocketClientError> {
        let request = "ws://localhost/".into_client_request().map_err(|error| {
            JsonRpcSocketClientError::new("handshake_invalid", error.to_string())
        })?;
        let configuration = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_FRAME_BYTES));
        let handshake = async {
            let stream = connect_to_own(socket_path).await.map_err(|error| {
                JsonRpcSocketClientError::new("connect_failed", error.to_string())
            })?;
            client_async_with_config(request, stream, Some(configuration))
                .await
                .map_err(|error| {
                    JsonRpcSocketClientError::new("handshake_failed", error.to_string())
                })
        };
        let (socket, _) = timeout(patience.request_timeout(), handshake)
            .await
            .map_err(|_| {
                JsonRpcSocketClientError::new("handshake_failed", "handshake timed out")
            })??;
        let (commands, command_receiver) = mpsc::channel(COMMAND_CAPACITY);
        let (incoming_sender, incoming_receiver) = mpsc::channel(INCOMING_CAPACITY);
        let (close, close_receiver) = watch::channel(false);
        let (detach, detach_receiver) = watch::channel(false);
        let (end_sender, end) = watch::channel(None);
        let connected = Arc::new(AtomicBool::new(true));
        let delivered = Arc::new(AtomicU64::new(0));
        tokio::spawn(run_connection(
            socket,
            command_receiver,
            incoming_sender,
            ConnectionSignals {
                connected: Arc::clone(&connected),
                delivered: Arc::clone(&delivered),
                close: close_receiver,
                detach: detach_receiver,
                end: end_sender,
            },
        ));
        Ok((
            Self {
                commands,
                close,
                detach,
                end,
                connected,
                delivered,
                next_request_id: Arc::new(AtomicU64::new(1)),
                patience,
            },
            JsonRpcSocketIncoming {
                receiver: incoming_receiver,
            },
        ))
    }

    pub(crate) fn request_timeout(&self) -> Duration {
        self.patience.request_timeout()
    }

    pub(crate) async fn request(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<Value, JsonRpcSocketClientError> {
        self.request_ordered(method, params)
            .await
            .map(|reply| reply.result)
    }

    /// [`Self::request`], saying which incoming messages arrived before the
    /// reply.
    pub(crate) async fn request_ordered(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<OrderedReply, JsonRpcSocketClientError> {
        self.request_tracked(method.into(), params, self.request_timeout(), false)
            .await
            .map_err(|lost| lost.error)
    }

    /// An optional read with its own deadline.
    pub(crate) async fn request_if_answered(
        &self,
        method: impl Into<String>,
        params: Value,
        deadline: Duration,
    ) -> Option<Value> {
        let (reply, response) = oneshot::channel();
        let request = ClientCommand::Request {
            id: self.next_request_id.fetch_add(1, Ordering::Relaxed),
            method: method.into(),
            params,
            reply,
            sent: Arc::default(),
        };
        timeout(deadline, async {
            self.commands.send(request).await.ok()?;
            response.await.ok()?.0.ok()
        })
        .await
        .ok()
        .flatten()
    }

    /// [`Self::request_ordered`] with its own limit, for a request whose
    /// answer comes only when long work ends, such as a whole turn.
    pub(crate) async fn request_with_timeout(
        &self,
        method: impl Into<String>,
        params: Value,
        deadline: Duration,
    ) -> Result<OrderedReply, JsonRpcSocketClientError> {
        let mut guard = ConnectionGuard::new(&self.close, &self.connected);
        let result = self
            .request_tracked(method.into(), params, deadline, false)
            .await;
        if !matches!(&result, Err(lost) if lost.error.code == "request_timeout") {
            guard.disarm();
        }
        result.map_err(|lost| lost.error)
    }

    /// [`Self::request`] for a request that must not be sent twice: its
    /// failure says whether the app server may have taken it.
    pub(crate) async fn request_once(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<Value, LostRequest> {
        self.request_tracked(method.into(), params, self.request_timeout(), true)
            .await
            .map(|reply| reply.result)
    }

    async fn request_tracked(
        &self,
        method: String,
        params: Value,
        deadline: Duration,
        keep_reply: bool,
    ) -> Result<OrderedReply, LostRequest> {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = oneshot::channel();
        let sent = Arc::new(AtomicBool::new(false));
        let closed =
            || JsonRpcSocketClientError::new("connection_closed", "app-server disconnected");
        let operation = async {
            self.commands
                .send(ClientCommand::Request {
                    id,
                    method,
                    params,
                    reply,
                    sent: Arc::clone(&sent),
                })
                .await
                .map_err(|_| LostRequest {
                    error: closed(),
                    unanswered: false,
                })?;
            let (result, incoming_before) = response.await.map_err(|_| LostRequest {
                error: closed(),
                unanswered: sent.load(Ordering::SeqCst),
            })?;
            // An error that comes as the reply is the app server's answer,
            // or says that the request never left.
            result
                .map(|result| OrderedReply {
                    result,
                    incoming_before,
                })
                .map_err(|error| LostRequest {
                    error,
                    unanswered: false,
                })
        };
        tokio::pin!(operation);
        match timeout(deadline, &mut operation).await {
            Ok(result) => result,
            Err(_) => {
                let unanswered = sent.load(Ordering::SeqCst);
                if !unanswered {
                    // A write that stalls can block every other command.
                    self.disconnect();
                } else if keep_reply {
                    // The caller's deadline belongs to the conversation. Only
                    // the original reply or the connection ending settles it.
                    return operation.await;
                }
                Err(LostRequest {
                    error: JsonRpcSocketClientError::new("request_timeout", "request timed out"),
                    unanswered,
                })
            }
        }
    }

    pub(crate) async fn notify(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<(), JsonRpcSocketClientError> {
        let (written, receipt) = oneshot::channel();
        let mut guard = ConnectionGuard::new(&self.close, &self.connected);
        let operation = async {
            self.commands
                .send(ClientCommand::Notification {
                    method: method.into(),
                    params,
                    written,
                })
                .await
                .map_err(|_| {
                    JsonRpcSocketClientError::new("connection_closed", "app-server disconnected")
                })?;
            receipt.await.map_err(|_| {
                JsonRpcSocketClientError::new("connection_closed", "app-server disconnected")
            })?
        };
        match timeout(REQUEST_TIMEOUT, operation).await {
            Ok(result) => {
                guard.disarm();
                result
            }
            Err(_) => Err(JsonRpcSocketClientError::new(
                "notification_timeout",
                "notification write timed out",
            )),
        }
    }

    pub(crate) async fn respond(
        &self,
        id: Value,
        result: Result<Value, JsonRpcSocketClientError>,
    ) -> Result<(), JsonRpcSocketClientError> {
        self.respond_with_delivery(id, result, None).await
    }

    pub(crate) async fn respond_with_delivery(
        &self,
        id: Value,
        result: Result<Value, JsonRpcSocketClientError>,
        delivered: Option<watch::Sender<bool>>,
    ) -> Result<(), JsonRpcSocketClientError> {
        let (written, receipt) = oneshot::channel();
        let mut guard = ConnectionGuard::new(&self.close, &self.connected);
        let operation = async {
            self.commands
                .send(ClientCommand::Response {
                    id,
                    result,
                    delivered,
                    written,
                })
                .await
                .map_err(|_| {
                    JsonRpcSocketClientError::new("connection_closed", "app-server disconnected")
                })?;
            receipt.await.map_err(|_| {
                JsonRpcSocketClientError::new("connection_closed", "app-server disconnected")
            })?
        };
        match timeout(REQUEST_TIMEOUT, operation).await {
            Ok(result) => {
                guard.disarm();
                result
            }
            Err(_) => Err(JsonRpcSocketClientError::new(
                "response_timeout",
                "response write timed out",
            )),
        }
    }

    /// Pause between attempts at an authoritative read. Never repeat a command.
    pub(crate) async fn retry_read(&self, code: &str, delay: &mut Duration) -> bool {
        if code != "request_timeout" {
            return false;
        }
        // Three consecutive missed 30 s reads allow a busy provider the
        // same latitude as a running attach, then let the manager replace it.
        if *delay >= Duration::from_secs(4) {
            self.disconnect();
            return false;
        }
        tokio::select! {
            _ = self.ended() => false,
            () = tokio::time::sleep(*delay) => {
                *delay *= 2;
                self.is_connected()
            }
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub(crate) fn disconnect(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.close.send_replace(true);
    }

    /// Lets go of the connection as a client that goes away while its peer
    /// runs on: sends a Close and nothing after it, failing what callers
    /// send from then on, and goes on delivering what the peer sent before
    /// it took the Close until the connection ends. A peer that keeps what
    /// follows for its next client, as the Codex connection driver does,
    /// then loses nothing between the two (#2467).
    pub(crate) fn detach(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.detach.send_replace(true);
    }

    /// How the connection ended, once it has.
    pub(crate) async fn ended(&self) -> ConnectionEnd {
        let mut end = self.end.clone();
        match end.wait_for(Option::is_some).await {
            Ok(end) => end.unwrap_or(ConnectionEnd::Closed),
            Err(_) => ConnectionEnd::Closed,
        }
    }

    /// How many notifications and server requests the connection delivered.
    pub(crate) fn delivered(&self) -> u64 {
        self.delivered.load(Ordering::SeqCst)
    }
}

/// What a connection's task shares with its client.
struct ConnectionSignals {
    connected: Arc<AtomicBool>,
    delivered: Arc<AtomicU64>,
    close: watch::Receiver<bool>,
    detach: watch::Receiver<bool>,
    end: watch::Sender<Option<ConnectionEnd>>,
}

async fn run_connection(
    mut socket: tokio_tungstenite::WebSocketStream<LocalStream>,
    mut commands: mpsc::Receiver<ClientCommand>,
    incoming: mpsc::Sender<JsonRpcSocketIncomingV1>,
    signals: ConnectionSignals,
) {
    let ConnectionSignals {
        connected,
        delivered: delivered_count,
        mut close,
        mut detach,
        end,
    } = signals;
    let mut pending = BTreeMap::<u64, PendingReply>::new();
    let mut delivered = 0_u64;
    let mut detached = false;
    let mut pending_incoming: Option<JsonRpcSocketIncomingV1> = None;
    'connection: loop {
        tokio::select! {
            biased;
            _ = close.changed() => break,
            _ = detach.changed(), if !detached => {
                connected.store(false, Ordering::SeqCst);
                let sent = tokio::select! {
                    biased;
                    _ = close.changed() => break 'connection,
                    sent = socket.close(None) => sent,
                };
                if sent.is_err() { break; }
                detached = true;
            }
            command = commands.recv() => {
                let Some(command) = command else { break };
                if detached {
                    fail_after_detach(command);
                    continue;
                }
                let (value, written, sent) = match command {
                    ClientCommand::Request { id, method, params, reply, sent } => {
                        // Reclaim abandoned reads. Never evict an outstanding
                        // command to make room, or send one we cannot track.
                        pending.retain(|_, reply| !reply.is_closed());
                        if reply.is_closed() { continue; }
                        if pending.len() == COMMAND_CAPACITY {
                            let error = JsonRpcSocketClientError::new("request_timeout", "request timed out");
                            let _ = reply.send((Err(error), delivered));
                            continue;
                        }
                        pending.insert(id, reply);
                        (
                            json!({ "id": id, "method": method, "params": params }),
                            None,
                            Some(sent),
                        )
                    }
                    ClientCommand::Notification { method, params, written } => {
                        (
                            json!({ "method": method, "params": params }),
                            Some((None, written)),
                            None,
                        )
                    }
                    ClientCommand::Response {
                        id,
                        result,
                        delivered,
                        written,
                    } => (
                        match result {
                            Ok(result) => json!({ "id": id, "result": result }),
                            Err(error) => json!({
                                "id": id,
                                "error": { "code": -32000, "message": error.detail },
                            }),
                        },
                        Some((delivered, written)),
                        None,
                    ),
                };
                let send = tokio::select! {
                    biased;
                    _ = close.changed() => break 'connection,
                    send = socket.send(Message::Text(value.to_string().into())) => send,
                };
                match send {
                    Ok(()) => {
                        // A request that was written may reach the app
                        // server. One whose write failed did not arrive
                        // whole, so the app server cannot have taken it.
                        if let Some(sent) = sent {
                            sent.store(true, Ordering::SeqCst);
                        }
                        if let Some((delivered, written)) = written {
                            if let Some(delivered) = delivered {
                                delivered.send_replace(true);
                            }
                            let _ = written.send(Ok(()));
                        }
                    }
                    Err(error) => {
                        if let Some((_, written)) = written {
                            let _ = written.send(Err(JsonRpcSocketClientError::new(
                                "write_failed",
                                error.to_string(),
                            )));
                        }
                        break;
                    }
                }
            }
            permit = incoming.reserve(), if pending_incoming.is_some() => {
                let Ok(permit) = permit else { break };
                if let Some(event) = pending_incoming.take() {
                    permit.send(event);
                    delivered += 1;
                    delivered_count.store(delivered, Ordering::SeqCst);
                }
            }
            message = socket.next(), if pending_incoming.is_none() => {
                let Some(Ok(message)) = message else { break };
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) if bytes.len() <= MAX_MESSAGE_BYTES => {
                        match String::from_utf8(bytes.to_vec()) {
                            Ok(text) => text,
                            Err(_) => break,
                        }
                    }
                    // Nothing may follow this client's Close, a Pong included.
                    Message::Ping(_) if detached => continue,
                    Message::Ping(payload) => {
                        let pong = tokio::select! {
                            biased;
                            _ = close.changed() => break 'connection,
                            pong = socket.send(Message::Pong(payload)) => pong,
                        };
                        if pong.is_err() { break; }
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Close(_) => break,
                    Message::Frame(_) | Message::Binary(_) => break,
                };
                if text.len() > MAX_MESSAGE_BYTES { break; }
                let Ok(value) = serde_json::from_str::<Value>(&text) else { break };
                if let Some(id) = value.get("id").and_then(Value::as_u64)
                    && (value.get("result").is_some() || value.get("error").is_some())
                {
                    if let Some(reply) = pending.remove(&id) {
                        let _ = reply.send((rpc_result(&value), delivered));
                    }
                    continue;
                }
                let Some(method) = value.get("method").and_then(Value::as_str) else { continue };
                let event = JsonRpcSocketIncomingV1 {
                    method: method.to_owned(),
                    id: value.get("id").cloned(),
                    params: value.get("params").cloned().unwrap_or_else(|| json!({})),
                    sequence: delivered + 1,
                };
                match incoming.try_send(event) {
                    Ok(()) => {
                        delivered += 1;
                        delivered_count.store(delivered, Ordering::SeqCst);
                    }
                    Err(mpsc::error::TrySendError::Full(event)) => {
                        pending_incoming = Some(event);
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
        }
    }
    connected.store(false, Ordering::SeqCst);
    // The requests that wait get no reply: each caller sees its reply end.
    // Whether its request was written then says whether the app server may
    // have taken it.
    pending.clear();
    end.send_replace(Some(if detached {
        ConnectionEnd::Detached
    } else {
        ConnectionEnd::Closed
    }));
}

/// Fails what a caller sends after the client let go: nothing may follow
/// its Close.
fn fail_after_detach(command: ClientCommand) {
    let error = JsonRpcSocketClientError::new("connection_detached", "app-server let go");
    match command {
        ClientCommand::Request { reply, .. } => {
            let _ = reply.send((Err(error), 0));
        }
        ClientCommand::Notification { written, .. } | ClientCommand::Response { written, .. } => {
            let _ = written.send(Err(error));
        }
    }
}

fn rpc_result(value: &Value) -> Result<Value, JsonRpcSocketClientError> {
    if let Some(result) = value.get("result") {
        return Ok(result.clone());
    }
    let error = value.get("error").and_then(Value::as_object);
    let code = error
        .and_then(|error| error.get("code"))
        .map(Value::to_string)
        .unwrap_or_else(|| "unknown".into());
    let detail = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("app-server request failed");
    Err(JsonRpcSocketClientError::new(
        format!("request_failed_{code}"),
        detail,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_backend_client::local_stream::LocalListener;
    use tokio_tungstenite::accept_async;

    #[tokio::test]
    async fn correlates_responses_and_delivers_server_requests() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let request = socket.next().await.expect("request").expect("frame");
            let request: Value =
                serde_json::from_str(request.to_text().expect("text")).expect("request json");
            socket
                .send(Message::Text(
                    json!({ "id": request["id"], "result": { "ok": true } })
                        .to_string()
                        .into(),
                ))
                .await
                .expect("response");
            socket
                .send(Message::Text(
                    json!({
                        "id": "approval-1",
                        "method": "item/commandExecution/requestApproval",
                        "params": { "threadId": "thread-1" },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("server request");
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        assert_eq!(
            client
                .request("fixture/read", json!({}))
                .await
                .expect("response"),
            json!({ "ok": true })
        );
        let request = incoming.recv().await.expect("incoming request");
        assert_eq!(request.id, Some(json!("approval-1")));
        assert_eq!(request.method, "item/commandExecution/requestApproval");
        fixture.await.expect("fixture task");
        assert!(incoming.recv().await.is_none());
    }

    /// A reply says how many incoming messages arrived before it, in the
    /// order each incoming message carries.
    #[tokio::test]
    async fn a_reply_names_the_incoming_messages_that_arrived_before_it() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let request = socket.next().await.expect("request").expect("frame");
            let request: Value =
                serde_json::from_str(request.to_text().expect("text")).expect("request json");
            for message in [
                json!({ "method": "item/agentMessage/delta", "params": { "delta": "before" } }),
                json!({ "id": request["id"], "result": { "ok": true } }),
                json!({ "method": "item/agentMessage/delta", "params": { "delta": "after" } }),
            ] {
                socket
                    .send(Message::Text(message.to_string().into()))
                    .await
                    .expect("send");
            }
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let reply = client
            .request_ordered("fixture/read", json!({}))
            .await
            .expect("reply");
        assert_eq!(
            (reply.result, reply.incoming_before),
            (json!({ "ok": true }), 1)
        );
        let before = incoming.recv().await.expect("before");
        let after = incoming.recv().await.expect("after");
        assert_eq!(
            [
                (before.sequence, before.params),
                (after.sequence, after.params)
            ],
            [
                (1, json!({ "delta": "before" })),
                (2, json!({ "delta": "after" }))
            ]
        );
        fixture.await.expect("fixture task");
    }

    /// A client that lets go sends a Close and nothing after it, and still
    /// delivers what the peer sent before it took the Close; the connection
    /// then ends as detached (#2467). The peer here lets go as the Codex
    /// connection driver does: it drops the connection without a Close.
    #[tokio::test]
    async fn a_client_that_lets_go_delivers_what_came_before_the_peer_took_its_close() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            for index in 1..=50 {
                let message =
                    json!({ "method": "item/agentMessage/delta", "params": { "delta": index } });
                socket
                    .send(Message::Text(message.to_string().into()))
                    .await
                    .expect("send");
            }
            // Only now does the peer read, and the client's Close is first.
            let close = socket.next().await.expect("close").expect("frame");
            assert!(close.is_close(), "{close:?}");
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let first = incoming.recv().await.expect("first");
        client.detach();
        assert!(!client.is_connected());
        let refused = client
            .request("fixture/read", json!({}))
            .await
            .expect_err("nothing follows the Close");
        assert_eq!(refused.code, "connection_detached");
        // Such a request never left (#4301).
        let lost = client
            .request_once("fixture/read", json!({}))
            .await
            .expect_err("nothing follows the Close");
        assert!(!lost.unanswered, "{lost:?}");
        let mut deltas = vec![first.params["delta"].clone()];
        while let Some(event) = incoming.recv().await {
            deltas.push(event.params["delta"].clone());
        }
        assert_eq!(
            deltas,
            (1..=50).map(|index| json!(index)).collect::<Vec<_>>()
        );
        assert_eq!(client.ended().await, ConnectionEnd::Detached);
        assert_eq!(client.delivered(), 50);
        fixture.await.expect("fixture task");
    }

    /// A connection that ended before its client let go ended as closed,
    /// however soon the client lets go after.
    #[tokio::test]
    async fn a_connection_that_ends_before_its_client_lets_go_ends_closed() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            drop(accept_async(stream).await.expect("websocket"));
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        assert!(incoming.recv().await.is_none());
        client.detach();
        assert_eq!(client.ended().await, ConnectionEnd::Closed);
        fixture.await.expect("fixture task");
    }

    /// A fixture that answers one request after `before` notifications with
    /// a server request among them, then sends one more notification.
    fn backlog_fixture(socket_path: &Path, before: usize) -> tokio::task::JoinHandle<()> {
        let listener = LocalListener::bind(socket_path).expect("bind fixture");
        tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let request = socket.next().await.expect("request").expect("frame");
            let request: Value =
                serde_json::from_str(request.to_text().expect("text")).expect("request json");
            for index in 0..before {
                let message = if index == before / 2 {
                    json!({ "id": "approval-1", "method": "item/commandExecution/requestApproval",
                        "params": { "index": index } })
                } else {
                    json!({ "method": "item/agentMessage/delta", "params": { "index": index } })
                };
                if socket
                    .send(Message::Text(message.to_string().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            for message in [
                json!({ "id": request["id"], "result": { "ok": true } }),
                json!({ "method": "item/agentMessage/delta", "params": { "index": before } }),
            ] {
                if socket
                    .send(Message::Text(message.to_string().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        })
    }

    /// Messages taken out while a request waits never hold up its reply, and
    /// are handed over once, in order, before the ones after them (#2501).
    #[tokio::test]
    async fn early_messages_are_taken_out_while_a_request_waits() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let fixture = backlog_fixture(&socket_path, 1000);
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let early = incoming.collect_early(&client, usize::MAX);

        let reply = client.request("fixture/read", json!({})).await;

        assert_eq!(reply, Ok(json!({ "ok": true })));
        let HandedOverIncoming {
            early,
            mut incoming,
        } = early.hand_over().await.expect("hand over");
        let mut indexes = early
            .iter()
            .map(|event| event.params["index"].as_u64().expect("index"))
            .collect::<Vec<_>>();
        while indexes.len() < 1001 {
            let event = incoming.recv().await.expect("after");
            indexes.push(event.params["index"].as_u64().expect("index"));
        }
        assert_eq!(indexes, (0..=1000).collect::<Vec<_>>());
        assert_eq!(early[500].id, Some(json!("approval-1")));
        fixture.await.expect("fixture task");
    }

    /// Past its bound the collection fails the waiting request at once and
    /// says so, instead of dropping a message.
    #[tokio::test]
    async fn an_early_backlog_past_its_bound_fails_the_waiting_request() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let fixture = backlog_fixture(&socket_path, 1000);
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let early = incoming.collect_early(&client, 10_000);

        let started = std::time::Instant::now();
        let reply = client.request("fixture/read", json!({})).await;

        assert_eq!(
            reply.map_err(|error| error.code),
            Err("connection_closed".to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(early.overflowed());
        assert_eq!(
            early.hand_over().await.err().map(|error| error.code),
            Some("incoming_backlog_exceeded".to_owned())
        );
        fixture.await.expect("fixture task");
    }

    #[tokio::test]
    async fn accepts_a_large_single_frame_thread_snapshot() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let request = socket.next().await.expect("request").expect("frame");
            let request: Value =
                serde_json::from_str(request.to_text().expect("text")).expect("request json");
            socket
                .send(Message::Text(
                    json!({
                        "id": request["id"],
                        "result": { "snapshot": "x".repeat(5 * 1024 * 1024) },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("large response");
        });

        let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let response = client
            .request("thread/resume", json!({ "threadId": "thread-1" }))
            .await
            .expect("large snapshot");
        assert_eq!(
            response
                .get("snapshot")
                .and_then(Value::as_str)
                .map(str::len),
            Some(5 * 1024 * 1024)
        );
        fixture.await.expect("fixture task");
    }

    /// Only a request that was written to the connection and got no reply
    /// may have reached the app server (#4301).
    #[tokio::test]
    async fn a_request_the_app_server_never_answered_says_so() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let request = socket.next().await.expect("request").expect("frame");
            let request: Value =
                serde_json::from_str(request.to_text().expect("text")).expect("request json");
            let refusal = json!({
                "id": request["id"],
                "error": { "code": -32000, "message": "turn changed" },
            });
            socket
                .send(Message::Text(refusal.to_string().into()))
                .await
                .expect("refusal");
            // The second request is read, and the app server ends.
            let _unanswered = socket.next().await.expect("request").expect("frame");
        });
        let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");

        let refused = client
            .request_once("turn/steer", json!({}))
            .await
            .expect_err("refused");
        assert_eq!(refused.error.code, "request_failed_-32000");
        assert!(!refused.unanswered);

        let unanswered = client
            .request_once("turn/steer", json!({}))
            .await
            .expect_err("unanswered");
        fixture.await.expect("fixture task");
        assert_eq!(unanswered.error.code, "connection_closed");
        assert!(unanswered.unanswered);

        let not_sent = client
            .request_once("turn/steer", json!({}))
            .await
            .expect_err("not sent");
        assert_eq!(not_sent.error.code, "connection_closed");
        assert!(!not_sent.unanswered);
    }

    /// A request that timed out after it was written to the connection may
    /// have reached the app server too.
    #[tokio::test]
    async fn a_request_that_timed_out_after_it_left_says_so() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let _request = socket.next().await.expect("request").expect("frame");
            socket.next().await
        });
        let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");

        let lost = client
            .request_tracked(
                "turn/steer".into(),
                json!({}),
                Duration::from_millis(300),
                false,
            )
            .await
            .expect_err("request must time out");

        assert_eq!(lost.error.code, "request_timeout");
        assert!(lost.unanswered);
        assert!(client.is_connected());
        drop(client);
        fixture.await.expect("fixture task");
    }

    #[tokio::test(start_paused = true)]
    async fn unanswered_requests_are_bounded_before_writing_any_more() {
        let root = tempfile::tempdir().unwrap();
        let path = crate::fixture_stream::endpoint(root.path(), "rpc.sock");
        let listener = LocalListener::bind(&path).unwrap();
        let (read, mut reads) = mpsc::unbounded_channel();
        let peer = tokio::spawn(async move {
            let mut socket = accept_async(crate::fixture_stream::accepted(&listener).await)
                .await
                .unwrap();
            while let Some(Ok(Message::Text(_))) = socket.next().await {
                read.send(()).unwrap();
            }
        });
        let (client, _incoming) = JsonRpcSocketClient::connect(&path, Default::default())
            .await
            .unwrap();
        let mut tasks = Vec::new();
        for _ in 0..COMMAND_CAPACITY {
            let client = client.clone();
            tasks.push(tokio::spawn(async move {
                client.request_once("turn/steer", Value::Null).await
            }));
            reads.recv().await.unwrap();
        }
        let full = client.request_once("extra", Value::Null).await.unwrap_err();
        assert!(!full.unanswered);
        assert!(client.is_connected());
        client.disconnect();
        for task in tasks {
            assert!(task.await.unwrap().unwrap_err().unanswered);
        }
        peer.await.unwrap();
        assert!(reads.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn late_and_unknown_ids_cannot_answer_the_next_request() {
        let root = tempfile::tempdir().unwrap();
        let socket_path = crate::fixture_stream::endpoint(root.path(), "rpc.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let peer = tokio::spawn(async move {
            let mut socket = accept_async(crate::fixture_stream::accepted(&listener).await)
                .await
                .unwrap();
            let mut ids = Vec::new();
            for _ in 0..3 {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                ids.push(request["id"].clone());
            }
            for id in [json!(999), ids[0].clone(), ids[2].clone(), ids[1].clone()] {
                socket
                    .send(Message::Text(
                        json!({"id":id,"result":id}).to_string().into(),
                    ))
                    .await
                    .unwrap();
            }
            socket.next().await
        });
        let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        assert_eq!(
            client.request("first", Value::Null).await.unwrap_err().code,
            "request_timeout"
        );
        assert!(client.is_connected());
        {
            let pending = client.request_once("turn/start", Value::Null);
            tokio::pin!(pending);
            assert!(
                timeout(Duration::from_secs(31), &mut pending)
                    .await
                    .is_err()
            );
            assert_eq!(
                client.request("second", Value::Null).await.unwrap(),
                json!(3)
            );
            assert_eq!(pending.await.unwrap(), json!(2));
        }
        drop(client);
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn an_explicit_long_request_limit_still_retires_the_connection() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let _request = socket.next().await.expect("request").expect("frame");
            socket.next().await
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let error = client
            .request_with_timeout("fixture/hang", json!({}), Duration::from_millis(20))
            .await
            .expect_err("request must time out");
        assert_eq!(error.code, "request_timeout");
        assert!(!client.is_connected());
        assert!(incoming.recv().await.is_none());
        fixture.await.expect("fixture task");
    }

    /// A request nothing depends on is given up alone: the connection goes on,
    /// and the late reply to it reaches nobody else.
    #[tokio::test]
    async fn an_unanswered_question_leaves_the_connection_as_it_is() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            let mut ids = Vec::new();
            while let Some(Ok(Message::Text(request))) = socket.next().await {
                let request: Value = serde_json::from_str(&request).expect("request");
                ids.push(request["id"].clone());
                // Both answers come once the second request is there.
                if ids.len() < 2 {
                    continue;
                }
                for (id, result) in ids.drain(..).zip(["late", "in time"]) {
                    let reply = json!({ "id": id, "result": result }).to_string();
                    socket
                        .send(Message::Text(reply.into()))
                        .await
                        .expect("reply");
                }
            }
        });

        let (client, _incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let unanswered = client
            .request_if_answered("fixture/hang", json!({}), Duration::from_millis(20))
            .await;
        assert_eq!(unanswered, None);
        assert!(client.is_connected());
        let answered = client
            .request_if_answered("fixture/next", json!({}), REQUEST_TIMEOUT)
            .await;
        assert_eq!(answered, Some(json!("in time")));
        assert!(client.is_connected());
        drop(client);
        fixture.await.expect("fixture task");
    }

    /// A patient connection's requests wait until its moment, and once that
    /// is near or past, as long as any other's.
    #[tokio::test(start_paused = true)]
    async fn a_patient_connection_waits_until_its_moment() {
        for (patience, waits) in [(90, 90), (10, 30), (0, 30)] {
            let root = tempfile::tempdir().expect("tempdir");
            let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
            let listener = LocalListener::bind(&socket_path).expect("bind fixture");
            let fixture = tokio::spawn(async move {
                let stream = crate::fixture_stream::accepted(&listener).await;
                let mut socket = accept_async(stream).await.expect("websocket");
                while let Some(Ok(_)) = socket.next().await {}
            });
            let asked = tokio::time::Instant::now();
            let until = asked + Duration::from_secs(patience);
            let (client, _incoming) =
                JsonRpcSocketClient::connect(&socket_path, RequestPatience::until(until))
                    .await
                    .expect("connect");

            let error = client.request("fixture/hang", json!({})).await.unwrap_err();

            assert_eq!(error.code, "request_timeout");
            assert_eq!(asked.elapsed().as_secs(), waits, "{patience} s");
            drop(client);
            fixture.await.expect("fixture task");
        }
    }

    #[tokio::test]
    async fn responding_to_a_server_request_waits_for_the_socket_write() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            socket
                .send(Message::Text(
                    json!({
                        "id": "approval-1",
                        "method": "item/commandExecution/requestApproval",
                        "params": { "threadId": "thread-1" },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("server request");
            let response = socket.next().await.expect("response").expect("frame");
            serde_json::from_str::<Value>(response.to_text().expect("text")).expect("response json")
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        let request = incoming.recv().await.expect("incoming request");
        client
            .respond(
                request.id.expect("request id"),
                Ok(json!({ "decision": "accept" })),
            )
            .await
            .expect("written response");
        let response = fixture.await.expect("fixture task");
        assert_eq!(response["id"], "approval-1");
        assert_eq!(response["result"]["decision"], "accept");
    }

    /// A handler's own reply to a server request never deadlocks behind a full
    /// incoming channel (#2511), and every queued notification still arrives
    /// once and in order.
    #[tokio::test]
    async fn responding_to_a_server_request_does_not_wait_behind_a_full_incoming_channel() {
        let root = tempfile::tempdir().expect("tempdir");
        let socket_path = crate::fixture_stream::endpoint(root.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).expect("bind fixture");
        let backlog = INCOMING_CAPACITY + 64;
        let fixture = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.expect("websocket");
            socket
                .send(Message::Text(
                    json!({
                        "id": "stale-1",
                        "method": "unsupported/request",
                        "params": {},
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("server request");
            for index in 0..backlog {
                socket
                    .send(Message::Text(
                        json!({
                            "method": "item/agentMessage/delta",
                            "params": { "index": index },
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .expect("notification");
            }
            let response = timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("response before timeout")
                .expect("response")
                .expect("frame");
            serde_json::from_str::<Value>(response.to_text().expect("text")).expect("response json")
        });

        let (client, mut incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .expect("connect");
        // Wait until the incoming channel has filled completely.
        let filled = tokio::time::Instant::now() + Duration::from_secs(5);
        while client.delivered() < INCOMING_CAPACITY as u64 {
            assert!(
                tokio::time::Instant::now() < filled,
                "incoming channel never filled: {}",
                client.delivered()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let request = incoming.recv().await.expect("server request");
        assert_eq!(request.id, Some(json!("stale-1")));
        // Give the connection task a moment to refill the freed slot and park
        // the next incoming notification.
        let refilled = tokio::time::Instant::now() + Duration::from_secs(5);
        while client.delivered() <= INCOMING_CAPACITY as u64 {
            assert!(
                tokio::time::Instant::now() < refilled,
                "incoming channel never refilled"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        timeout(
            Duration::from_secs(2),
            client.respond(
                request.id.expect("request id"),
                Err(JsonRpcSocketClientError {
                    code: "unsupported_server_request".into(),
                    detail: "unsupported".into(),
                }),
            ),
        )
        .await
        .expect("response must not wait behind a full incoming channel")
        .expect("written response");

        let response = fixture.await.expect("fixture task");
        assert_eq!(response["id"], "stale-1");
        assert_eq!(response["error"]["message"], "unsupported");

        let mut seen = Vec::with_capacity(backlog);
        while let Some(event) = incoming.recv().await {
            seen.push((
                event.sequence,
                event.params["index"].as_u64().expect("index"),
            ));
        }
        let expected: Vec<(u64, u64)> = (0..backlog as u64).map(|i| (i + 2, i)).collect();
        assert_eq!(seen, expected);
    }
}
