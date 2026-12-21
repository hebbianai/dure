//! Chat with an agent that speaks the Agent Client Protocol (#1925), today
//! Antigravity's `agy acp`, behind the `acp-connection-driver` that Hmux owns
//! and that keeps the agent running across backend restarts.
//!
//! The agent keeps the conversation. An attach opens it (`session/new`) or
//! loads it again (`session/load`), and a Dure turn is one `session/prompt`,
//! whose answer ends it. The agent's updates stream into the timeline, and
//! its approvals become the conversation's permission cards. It takes no
//! forms, so the agent asks its questions in its reply. A reattach
//! learns how a turn it did not see end ended from the driver's prompt
//! receipt, and reads what the agent did meanwhile from the newest turn of
//! the load's replay; older turns are the timeline's already.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use dure_app::*;
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};
use tokio::time::{Duration, Instant, timeout};

use crate::acp_connection_driver::{OPEN_REQUESTS_METHOD, PROMPT_STATUS_METHOD};
use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1 as Error, AgentProviderCommandFuture,
    AgentProviderCommands,
};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::json_rpc_socket_client::{
    JsonRpcSocketClient, JsonRpcSocketClientError, JsonRpcSocketIncoming, JsonRpcSocketIncomingV1,
};
use crate::managed_provider_connection::{
    ActivityFuture, AttachLogin, AttachedProviderConnection, ManagedProviderConnection,
    RequestPatience,
};
use crate::provider_timeline_journal::{
    ProviderTimelineJournal, digest, now_ms, protocol_error, store_error,
};
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

mod projection;
#[cfg(test)]
mod tests;
use projection::*;

/// What a `session/load` replays before its answer, at most.
const MAX_REPLAY_BYTES: usize = 256 * 1024 * 1024;
/// How long a `session/load` may take to replay a long conversation.
const LOAD_PATIENCE: Duration = Duration::from_secs(120);
/// A turn's `session/prompt` is answered when the turn ends.
const TURN_PATIENCE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often a reattach reads whether the turn it found running has ended.
const RECEIPT_INTERVAL: Duration = Duration::from_secs(1);
/// How long a turn's end waits for the updates the agent sent before it.
const UPDATES_PATIENCE: Duration = Duration::from_secs(5);

/// ACP's permission modes, the one that asks before most first. A mode the
/// agent reports outside this order refuses nothing.
const MODES: [&str; 4] = ["plan", "default", "accept-edits", "auto"];

/// A request the agent waits on the person for, as it asked it.
struct Pending {
    request: Value,
    turn: Option<TurnContext>,
}

struct State {
    projection: Projection,
    active: Option<TurnContext>,
    pending: BTreeMap<String, Pending>,
}

struct AcpTimelineBridge<S> {
    me: Weak<Self>,
    binding: AgentInteractionBindingV1,
    cwd: PathBuf,
    session: String,
    client: JsonRpcSocketClient,
    service: Arc<AgentConversationService<S>>,
    journal: ProviderTimelineJournal<S>,
    state: Mutex<State>,
    /// The sequence of the newest incoming message the bridge has projected.
    projected: watch::Sender<u64>,
    established: AtomicBool,
    connected: AtomicBool,
    accepting: AtomicBool,
}

/// What the driver says of a prompt it was sent.
enum Receipt {
    /// It never reached the agent.
    Missing,
    Pending,
    Answered(Result<Value, JsonRpcSocketClientError>),
}

pub(crate) async fn attach<S>(
    binding: &AgentInteractionBindingV1,
    endpoint: &Path,
    cwd: &Path,
    login: AttachLogin<'_>,
    settings: &ProviderTurnSettings,
    service: Arc<AgentConversationService<S>>,
) -> Result<AttachedProviderConnection, StructuredProviderRuntimeErrorV1>
where
    S: AgentTimelineStore + 'static,
{
    attach_inner(binding, endpoint, cwd, login, settings, service)
        .await
        .map_err(|error| {
            StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::LaunchFailed,
                error.code,
            )
            .with_detail(Some(error.detail))
        })
}

async fn attach_inner<S>(
    binding: &AgentInteractionBindingV1,
    endpoint: &Path,
    cwd: &Path,
    login: AttachLogin<'_>,
    settings: &ProviderTurnSettings,
    service: Arc<AgentConversationService<S>>,
) -> Result<AttachedProviderConnection, Error>
where
    S: AgentTimelineStore + 'static,
{
    let (client, incoming) = JsonRpcSocketClient::connect(endpoint)
        .await
        .map_err(agent_error)?;
    let client = client.with_patience(login.patience());
    let early = incoming.collect_early(&client, MAX_REPLAY_BYTES);
    client
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                },
                "clientInfo": {"name": "dure", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
        .await
        .map_err(agent_error)?;
    let opening = json!({"cwd": cwd, "mcpServers": []});
    let (session, opened, replayed_through) = match &binding.provider_conversation_ref {
        Some(session) => {
            let mut load = opening;
            load["sessionId"] = json!(session);
            let reply = client
                .clone()
                .with_patience(RequestPatience::until(Instant::now() + LOAD_PATIENCE))
                .request_ordered("session/load", load)
                .await
                .map_err(agent_error)?;
            (session.clone(), reply.result, reply.incoming_before)
        }
        None => {
            let opened = client
                .request("session/new", opening)
                .await
                .map_err(agent_error)?;
            let session = opened["sessionId"]
                .as_str()
                .ok_or_else(|| protocol_error("the agent opened a session without its ID"))?
                .to_owned();
            (session, opened, 0)
        }
    };
    let reported = apply_settings(&client, &session, &opened, settings).await?;
    let journal = ProviderTimelineJournal::new(Arc::clone(&service), binding).await?;
    let existing = journal.existing_rows().await?;
    let active = existing.active_turn.as_ref().map(|turn| TurnContext {
        turn_id: turn.turn_id.clone(),
        client_message_id: turn.client_message_id.clone(),
    });
    let receipt = match &active {
        Some(turn) => Some(prompt_status(&client, &turn.client_message_id).await?),
        None => None,
    };
    let open = client
        .request(OPEN_REQUESTS_METHOD, json!({}))
        .await
        .map_err(agent_error)?;
    if early.overflowed() {
        return Err(protocol_error(
            "the agent's replay of the conversation is too large",
        ));
    }
    // From here on the attach asks the agent nothing: what it sends waits in
    // a bounded queue until the bridge's handler reads it.
    let handed = early.hand_over().await.map_err(agent_error)?;
    let bridge = Arc::new_cyclic(|me| AcpTimelineBridge {
        me: me.clone(),
        binding: binding.clone(),
        cwd: cwd.to_path_buf(),
        session: session.clone(),
        client,
        service: Arc::clone(&service),
        journal,
        state: Mutex::new(State {
            projection: Projection::new(&session, &existing),
            active: active.clone(),
            pending: BTreeMap::new(),
        }),
        projected: watch::Sender::new(0),
        established: AtomicBool::new(binding.provider_conversation_ref.is_some()),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    });
    {
        let mut state = bridge.state.lock().await;
        // Only a turn that reached the agent ran while nobody listened.
        let newest = if matches!(receipt, Some(Receipt::Pending | Receipt::Answered(_))) {
            newest_turn(&handed.early, &session, replayed_through)
        } else {
            u64::MAX
        };
        for event in handed.early {
            let replayed = event.sequence <= replayed_through;
            if replayed && event.sequence <= newest && event.method == "session/update" {
                continue;
            }
            let sequence = event.sequence;
            bridge.on_event(&mut state, event, replayed).await?;
            bridge.projected.send_replace(sequence);
        }
        state.projection.end_replay();
        for request in open["requests"].as_array().into_iter().flatten() {
            let method = request["method"].as_str().unwrap_or_default();
            if method != "session/request_permission" {
                bridge.refuse(request["id"].clone(), method).await;
                continue;
            }
            let key = bridge.request_id(&request["id"])?;
            let turn = state.active.clone();
            state.pending.entry(key.to_string()).or_insert(Pending {
                request: request.clone(),
                turn,
            });
        }
        bridge.reconcile(&mut state).await?;
    }
    bridge.journal.settle_history().await?;
    bridge.journal.start_session().await?;
    let initialized = item(
        &session,
        &format!("initialized:{}", binding.runtime.runtime_generation),
        None,
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: format!("provider.{}", binding.provider_id.as_str()),
            kind: "provider_session_initialized".into(),
            value: reported,
        },
        now_ms()?,
    )?;
    bridge.journal.append_once(vec![initialized]).await?;
    if let Some(turn) = active {
        match receipt {
            Some(Receipt::Answered(answer)) => bridge.end_turn(&turn, answer).await?,
            Some(Receipt::Pending) => bridge.watch_receipt(turn),
            _ => {
                let lost = JsonRpcSocketClientError {
                    code: "prompt_lost".into(),
                    detail: "The agent never received this message. Send it again.".into(),
                };
                bridge.end_turn(&turn, Err(lost)).await?;
            }
        }
    }
    let binding = service
        .binding(&binding.interaction_session_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| protocol_error("the conversation's binding is gone after its attach"))?;
    Ok(AttachedProviderConnection {
        binding,
        connection: bridge.clone(),
        commands: bridge.clone(),
        handler: bridge.spawn(handed.incoming),
    })
}

/// Sets the launch's permission mode, model and effort on `session`, which
/// `opened` describes, and returns what the agent then runs with. Only a
/// mode that asks before less than the person chose refuses the launch: a
/// model or effort the agent didn't take shows as what it runs instead.
async fn apply_settings(
    client: &JsonRpcSocketClient,
    session: &str,
    opened: &Value,
    settings: &ProviderTurnSettings,
) -> Result<Value, Error> {
    let mut mode = opened
        .pointer("/modes/currentModeId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let chosen = match settings.permission_mode {
        ProviderPermissionModeV1::Plan => Some("plan"),
        ProviderPermissionModeV1::Default => Some("default"),
        ProviderPermissionModeV1::AutoEdit => Some("accept-edits"),
        // The launch's own flag skips every approval.
        ProviderPermissionModeV1::SkipPermissions => None,
    };
    if let Some(chosen) = chosen {
        if mode.as_deref() != Some(chosen)
            && client
                .request(
                    "session/set_mode",
                    json!({"sessionId": session, "modeId": chosen}),
                )
                .await
                .is_ok()
        {
            mode = Some(chosen.to_owned());
        }
        let rank = |mode: &str| MODES.iter().position(|known| *known == mode);
        if let (Some(actual), Some(wanted)) = (mode.as_deref().and_then(rank), rank(chosen))
            && actual > wanted
        {
            return Err(Error::new(
                "provider_permission_mode_wider",
                format!(
                    "The agent runs in its {} mode, which asks before less than the mode you chose.",
                    MODES[actual]
                ),
            ));
        }
    }
    let mut model = opened
        .pointer("/models/currentModelId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(wanted) = &settings.model
        && client
            .request(
                "session/set_model",
                json!({"sessionId": session, "modelId": wanted.as_str()}),
            )
            .await
            .is_ok()
    {
        model = Some(wanted.as_str().to_owned());
    }
    let thought = opened["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["category"] == "thought_level");
    let mut effort = thought
        .and_then(|option| option["currentValue"].as_str())
        .map(str::to_owned);
    if let (Some(wanted), Some(option)) = (&settings.effort, thought)
        && client
            .request(
                "session/set_config_option",
                json!({"sessionId": session, "configId": option["id"], "value": wanted.as_str()}),
            )
            .await
            .is_ok()
    {
        effort = Some(wanted.as_str().to_owned());
    }
    Ok(json!({"model": model, "permissionMode": mode, "effort": effort}))
}

async fn prompt_status(
    client: &JsonRpcSocketClient,
    message: &AgentClientMessageIdV1,
) -> Result<Receipt, Error> {
    let status = client
        .request(PROMPT_STATUS_METHOD, json!({"clientMessageId": message}))
        .await
        .map_err(agent_error)?;
    Ok(match status["status"].as_str() {
        Some("pending") => Receipt::Pending,
        Some("answered") => Receipt::Answered(receipt_answer(&status["answer"])),
        _ => Receipt::Missing,
    })
}

/// A receipt's answer, as a request to the agent would have returned it.
fn receipt_answer(answer: &Value) -> Result<Value, JsonRpcSocketClientError> {
    if let Some(result) = answer.get("result") {
        return Ok(result.clone());
    }
    Err(JsonRpcSocketClientError {
        code: format!(
            "request_failed_{}",
            answer.pointer("/error/code").unwrap_or(&Value::Null)
        ),
        detail: answer
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("The agent ended the turn with an error.")
            .into(),
    })
}

/// The sequence of the replay's newest prompt to `session`: the start of the
/// turn the agent may have gone on with while nobody listened.
fn newest_turn(events: &[JsonRpcSocketIncomingV1], session: &str, through: u64) -> u64 {
    events
        .iter()
        .filter(|event| {
            event.sequence <= through
                && event.method == "session/update"
                && event.params["sessionId"] == session
                && event.params["update"]["sessionUpdate"] == "user_message_chunk"
        })
        .map(|event| event.sequence)
        .max()
        .unwrap_or(u64::MAX)
}

fn agent_error(error: JsonRpcSocketClientError) -> Error {
    Error::new(error.code, error.detail)
}

impl<S> AcpTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    /// The ID of the agent's request `id` on the timeline: one of this
    /// runtime's, as an agent started again counts its requests anew.
    fn request_id(&self, id: &Value) -> Result<AgentInteractionRequestIdV1, Error> {
        let key = format!("{}:{id}", self.binding.runtime.runtime_generation);
        AgentInteractionRequestIdV1::new(format!("acp-{}", digest(&key))).map_err(store_error)
    }

    async fn on_event(
        &self,
        state: &mut State,
        event: JsonRpcSocketIncomingV1,
        replayed: bool,
    ) -> Result<(), Error> {
        match (event.method.as_str(), event.id) {
            ("session/update", None) => {
                // An update with no row to show for it is left out, rather
                // than ending the Chat at each replay of it.
                let Ok(changes) = state.projection.update(
                    &event.params,
                    state.active.as_ref(),
                    replayed,
                    now_ms()?,
                ) else {
                    return Ok(());
                };
                self.apply(changes).await
            }
            ("$/cancel_request", None) => {
                let key = self.request_id(&event.params["requestId"])?;
                if state.pending.remove(key.as_str()).is_some() {
                    self.reconcile(state).await?;
                }
                Ok(())
            }
            (method @ "session/request_permission", Some(id)) => {
                let key = self.request_id(&id)?;
                let request =
                    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": event.params});
                let turn = state.active.clone();
                state
                    .pending
                    .insert(key.to_string(), Pending { request, turn });
                self.reconcile(state).await
            }
            (method, Some(id)) => {
                self.refuse(id, method).await;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Stores `changes` in their order: a row once, text as it comes.
    async fn apply(&self, changes: Vec<Change>) -> Result<(), Error> {
        let mut rows = Vec::new();
        let mut texts = Vec::new();
        for change in changes {
            match change {
                Change::Row(row) => {
                    self.commit_texts(&mut texts).await?;
                    rows.push(row);
                }
                Change::Text(text) => {
                    self.journal.append_once(std::mem::take(&mut rows)).await?;
                    texts.push(text);
                }
            }
        }
        self.commit_texts(&mut texts).await?;
        self.journal.append_once(rows).await
    }

    async fn commit_texts(&self, texts: &mut Vec<AgentTimelineMutationV1>) -> Result<(), Error> {
        for chunk in std::mem::take(texts).chunks(MAX_AGENT_TIMELINE_EVENT_MUTATIONS_V1) {
            self.journal.commit(chunk.to_vec()).await?;
        }
        Ok(())
    }

    /// Tells the agent Dure doesn't answer its request `method`.
    async fn refuse(&self, id: Value, method: &str) {
        let refusal = JsonRpcSocketClientError {
            code: "method_not_supported".into(),
            detail: format!("Dure does not answer {method}"),
        };
        let _ = self.client.respond(id, Err(refusal)).await;
    }

    /// Shows what the agent waits on now. A request no card can show is
    /// dismissed, so the agent doesn't wait on it forever.
    async fn reconcile(&self, state: &mut State) -> Result<(), Error> {
        let mut requests = Vec::new();
        let mut dismissed = Vec::new();
        for (key, pending) in &state.pending {
            let id = AgentInteractionRequestIdV1::new(key.clone()).map_err(store_error)?;
            match pending_draft(&id, &pending.request, pending.turn.as_ref(), &self.cwd) {
                Ok(draft) => requests.push(draft),
                Err(_) => dismissed.push(key.clone()),
            }
        }
        for key in dismissed {
            if let Some(pending) = state.pending.remove(&key) {
                let reply = projection::dismissed();
                let _ = self
                    .client
                    .respond(pending.request["id"].clone(), Ok(reply))
                    .await;
            }
        }
        self.service
            .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                runtime: self.binding.runtime.clone(),
                observed_through_sequence: self.journal.sequence().await,
                requests,
                observed_at_ms: now_ms()?,
            })
            .await
            .map_err(store_error)?;
        Ok(())
    }

    /// Ends `turn` as the agent's `answer` to its prompt says, once the
    /// updates the agent sent before that answer are on the timeline.
    async fn end_turn(
        &self,
        turn: &TurnContext,
        answer: Result<Value, JsonRpcSocketClientError>,
    ) -> Result<(), Error> {
        let mut state = self.state.lock().await;
        if state.active.as_ref() != Some(turn) {
            return Ok(());
        }
        let at = now_ms()?;
        let changes = state.projection.end_turn(at);
        self.apply(changes).await?;
        // The conversation itself ends a turn whose start failed.
        if self.journal.runs_turn(&turn.client_message_id).await? {
            let (boundary, error) = turn_end(&answer);
            let mut rows = Vec::new();
            if let Some(body) = error {
                rows.push(item(
                    &self.session,
                    &format!("error:{}", turn.turn_id),
                    Some(turn),
                    body,
                    at,
                )?);
            }
            let key = format!("turn:{}:{}", turn.turn_id, boundary.row_name());
            rows.push(item(&self.session, &key, Some(turn), boundary.body(), at)?);
            self.journal.append_once(rows).await?;
        }
        state.active = None;
        // What the agent asked in the turn ends with it.
        state
            .pending
            .retain(|_, pending| pending.turn.as_ref() != Some(turn));
        self.reconcile(&mut state).await
    }

    /// Waits until the updates delivered before message `sequence` are
    /// projected, or a while, if the connection ends meanwhile.
    async fn projected_through(&self, sequence: u64) {
        let mut projected = self.projected.subscribe();
        let _ = timeout(
            UPDATES_PATIENCE,
            projected.wait_for(|done| *done >= sequence),
        )
        .await;
    }

    /// Sends `turn`'s prompt and ends the turn with its answer. A connection
    /// that ends first leaves the turn to the next attach.
    fn send_prompt(&self, turn: TurnContext, prompt: Value) {
        let Some(bridge) = self.me.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let client = bridge
                .client
                .clone()
                .with_patience(RequestPatience::until(Instant::now() + TURN_PATIENCE));
            let answer = match client.request_ordered("session/prompt", prompt).await {
                Ok(reply) => {
                    bridge.projected_through(reply.incoming_before).await;
                    Ok(reply.result)
                }
                Err(error) if error.code.starts_with("request_failed_") => Err(error),
                Err(_) => return,
            };
            let _ = bridge.end_turn(&turn, answer).await;
        });
    }

    /// Reads the driver's receipt of a turn this connection did not send
    /// until it says how the turn ended.
    fn watch_receipt(&self, turn: TurnContext) {
        let Some(bridge) = self.me.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            while bridge.is_connected() {
                tokio::time::sleep(RECEIPT_INTERVAL).await;
                let Ok(reply) = bridge
                    .client
                    .request_ordered(
                        PROMPT_STATUS_METHOD,
                        json!({"clientMessageId": turn.client_message_id}),
                    )
                    .await
                else {
                    return;
                };
                if reply.result["status"] == "answered" {
                    bridge.projected_through(reply.incoming_before).await;
                    let answer = receipt_answer(&reply.result["answer"]);
                    let _ = bridge.end_turn(&turn, answer).await;
                    return;
                }
            }
        });
    }

    fn spawn(self: &Arc<Self>, mut incoming: JsonRpcSocketIncoming) -> tokio::task::JoinHandle<()> {
        let bridge = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(event) = incoming.recv().await {
                let sequence = event.sequence;
                let mut state = bridge.state.lock().await;
                if bridge.on_event(&mut state, event, false).await.is_err() {
                    break;
                }
                drop(state);
                bridge.projected.send_replace(sequence);
            }
            bridge.connected.store(false, Ordering::SeqCst);
        })
    }

    fn exact_binding(&self, binding: &AgentInteractionBindingV1) -> Result<(), Error> {
        if !self.is_connected()
            || !self.binding.same_runtime_authority(binding)
            || binding
                .provider_conversation_ref
                .as_deref()
                .is_some_and(|id| id != self.session)
        {
            return Err(protocol_error("the agent's runtime binding is stale"));
        }
        Ok(())
    }
}

impl<S> ManagedProviderConnection for AcpTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst) && self.client.is_connected()
    }

    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            let state = self.state.lock().await;
            self.accepting.store(false, Ordering::SeqCst);
            state.active.is_none()
        })
    }

    fn activity(&self) -> ActivityFuture<'_> {
        Box::pin(async move {
            let state = self.state.lock().await;
            self.is_connected().then(|| AgentActivityEvidence {
                working: state.active.is_some(),
                attention_required: !state.pending.is_empty(),
                ..AgentActivityEvidence::default()
            })
        })
    }

    fn cancel_drain(&self) {
        self.accepting.store(true, Ordering::SeqCst);
    }
}

impl<S> AgentProviderCommands for AcpTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let mut state = self.state.lock().await;
            if !self.accepting.load(Ordering::SeqCst) {
                return Err(Error::new(
                    "runtime_draining",
                    "The agent is switching runtimes",
                ));
            }
            let receipt = json!({"sessionId": self.session});
            match &state.active {
                Some(turn) if turn.client_message_id == intent.client_message_id => {
                    return Ok(receipt);
                }
                Some(_) => return Err(Error::new("turn_busy", "The agent already runs a turn")),
                None => {}
            }
            if !self.established.load(Ordering::SeqCst) {
                self.journal
                    .commit(vec![
                        AgentTimelineMutationV1::EstablishProviderConversation {
                            provider_conversation_ref: self.session.clone(),
                            established_at_ms: now_ms()?,
                        },
                    ])
                    .await?;
                self.established.store(true, Ordering::SeqCst);
            }
            let turn = TurnContext {
                turn_id: intent.turn_id.clone(),
                client_message_id: intent.client_message_id.clone(),
            };
            state.active = Some(turn.clone());
            self.send_prompt(
                turn,
                json!({
                    "sessionId": self.session,
                    "prompt": [{"type": "text", "text": intent.input}],
                    "clientMessageId": intent.client_message_id,
                }),
            );
            Ok(receipt)
        })
    }

    fn answer_pending<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentPendingAnswerIntentV1,
        request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            if request.request.request_id != intent.request_id {
                return Err(protocol_error("the answer is for another request"));
            }
            let mut state = self.state.lock().await;
            let pending = state
                .pending
                .get(intent.request_id.as_str())
                .ok_or_else(|| protocol_error("the agent no longer waits on this request"))?;
            let reply = pending_answer(&pending.request, &intent.answer)?;
            self.client
                .respond(pending.request["id"].clone(), Ok(reply.clone()))
                .await
                .map_err(agent_error)?;
            self.service
                .complete_pending_answer_success(
                    &intent.idempotency_key,
                    &intent.interaction_session_id,
                    reply.clone(),
                )
                .await
                .map_err(store_error)?;
            state.pending.remove(intent.request_id.as_str());
            Ok(reply)
        })
    }

    fn interrupt_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let state = self.state.lock().await;
            let active = state
                .active
                .as_ref()
                .ok_or_else(|| Error::new("turn_not_active", "The agent runs no Dure turn"))?;
            if active.turn_id != request.turn_id
                || active.client_message_id != request.client_message_id
            {
                return Err(Error::new(
                    "stale_turn",
                    "The agent's running turn is not the one to stop",
                ));
            }
            // The agent answers the turn's prompt as cancelled.
            self.client
                .notify("session/cancel", json!({"sessionId": self.session}))
                .await
                .map_err(agent_error)?;
            Ok(json!({}))
        })
    }
}
