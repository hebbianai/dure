//! Chat with an agent that speaks the Agent Client Protocol (#1925), today
//! Antigravity's `agy acp` and OpenCode's `opencode acp`, behind the
//! `acp-connection-driver` that Hmux owns and that keeps the agent running
//! across backend restarts.
//!
//! The agent keeps the conversation. An attach opens it (`session/new`) or
//! loads it again (`session/load`), and a Dure turn is one `session/prompt`,
//! whose answer ends it. The agent's updates stream into the timeline, and
//! its approvals become the conversation's permission cards. It takes no
//! forms, so the agent asks its questions in its reply. A turn whose last
//! message tells a failure ends failed, with those words. A reattach
//! learns how a turn it did not see end ended from the driver's prompt
//! receipt, and reads what the agent did meanwhile from the newest turn of
//! the load's replay. With no turn running, it adds the turns the replay has
//! after those the timeline holds, which ran in a terminal ([`history`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::*;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio::time::Duration;

use crate::acp_connection_driver::{OPEN_REQUESTS_METHOD, PROMPT_STATUS_METHOD, STEER_METHOD};
use crate::agent_conversation::steer_unanswered;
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
};
use crate::provider_timeline_journal::{
    ProviderTimelineJournal, digest, now_ms, protocol_error, store_error,
};
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

mod dure_tools;
mod history;
mod projection;
#[cfg(test)]
mod tests;
use dure_tools::DureTools;
use projection::*;

/// What a `session/load` replays before its answer, at most.
const MAX_REPLAY_BYTES: usize = 256 * 1024 * 1024;
/// How long a `session/load` may take to replay a long conversation.
const LOAD_PATIENCE: Duration = Duration::from_secs(120);
/// A turn's `session/prompt` is answered when the turn ends.
const TURN_PATIENCE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often a reattach reads whether the turn it found running has ended.
const RECEIPT_INTERVAL: Duration = Duration::from_secs(1);

/// ACP's permission modes, the one that asks before most first. A mode the
/// agent reports outside this order refuses nothing.
const MODES: [&str; 4] = ["plan", "default", "accept-edits", "auto"];

/// A request the agent waits on the person for, as it asked it.
struct Pending {
    request: Value,
    turn: Option<TurnContext>,
}

/// A turn whose end the bridge's handler waits for.
enum Watch {
    /// Sends the turn's prompt, whose answer ends the turn.
    Prompt(TurnContext, Value),
    /// Reads the driver's receipt of a prompt another connection sent.
    Receipt(TurnContext),
}

/// How a watched turn ended: the turn, the sequence of the newest incoming
/// message before its end, and the agent's answer.
struct Ended(TurnContext, u64, Result<Value, JsonRpcSocketClientError>);

struct State {
    projection: Projection,
    active: Option<TurnContext>,
    /// Stop has cancelled the active turn.
    stopping: bool,
    /// The agent's ID of the newest message it wrote.
    message: Option<String>,
    /// The messages that joined the active turn since: the agent reads them
    /// before it writes the next one. Those a Stop cuts off it keeps, and
    /// reads with the next turn, whenever that comes (agy 1.6.4). A Stop still
    /// names them, so that a notice of Dure's among them starts that turn.
    joined: Vec<AgentClientMessageIdV1>,
    pending: BTreeMap<String, Pending>,
}

struct AcpTimelineBridge<S> {
    binding: AgentInteractionBindingV1,
    cwd: PathBuf,
    session: String,
    client: JsonRpcSocketClient,
    service: Arc<AgentConversationService<S>>,
    journal: ProviderTimelineJournal<S>,
    state: Mutex<State>,
    /// The turns the handler waits on, which end with it.
    watches: mpsc::UnboundedSender<Watch>,
    /// The turn the agent was running at this attach, which its
    /// `session/load` may have stopped.
    took_over: Option<TurnContext>,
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
    // An attach that only stops the agent gives it nothing.
    let tools = async {
        match login {
            // The CLI names no server for another agent.
            AttachLogin::Serves { .. } if binding.provider_id.as_str() == "antigravity" => {
                DureTools::installed("antigravity").await
            }
            AttachLogin::Serves { .. } | AttachLogin::StopsOnly { .. } => None,
        }
    };
    attach_inner(binding, endpoint, cwd, login, settings, service, tools)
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
    tools: impl Future<Output = Option<DureTools>> + Send,
) -> Result<AttachedProviderConnection, Error>
where
    S: AgentTimelineStore + 'static,
{
    let (client, incoming) = JsonRpcSocketClient::connect(endpoint, login.patience())
        .await
        .map_err(agent_error)?;
    let early = incoming.collect_early(&client, MAX_REPLAY_BYTES);
    let initialize = client.request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
            },
            "clientInfo": {"name": "dure", "version": env!("CARGO_PKG_VERSION")},
        }),
    );
    let (_, tools) = tokio::try_join!(async { initialize.await.map_err(agent_error) }, async {
        Ok(tools.await)
    },)?;
    let mut opening = json!({"cwd": cwd, "mcpServers": []});
    if let Some(tools) = tools {
        tools.give_to(&mut opening, &binding.agent_id, service.backend_home());
    }
    let (session, opened, replayed_through) = match &binding.provider_conversation_ref {
        Some(session) => {
            let mut load = opening;
            load["sessionId"] = json!(session);
            let reply = client
                .request_with_timeout("session/load", load, LOAD_PATIENCE)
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
    let (reported, options) = apply_settings(&client, &session, &opened, settings).await?;
    let journal = ProviderTimelineJournal::new(Arc::clone(&service), binding).await?;
    let existing = journal.existing_rows().await?;
    let active = existing.active_turn.as_ref();
    let active = active.filter(|turn| !history::is_replayed(&turn.turn_id));
    let active = active.map(|turn| TurnContext {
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
    let (watches, watched) = mpsc::unbounded_channel();
    let bridge = Arc::new(AcpTimelineBridge {
        binding: binding.clone(),
        cwd: cwd.to_path_buf(),
        session: session.clone(),
        client,
        service: Arc::clone(&service),
        journal,
        state: Mutex::new(State {
            projection: Projection::new(&session, &existing),
            active: active.clone(),
            stopping: false,
            message: None,
            joined: Vec::new(),
            pending: BTreeMap::new(),
        }),
        watches,
        took_over: active
            .clone()
            .filter(|_| matches!(receipt, Some(Receipt::Pending))),
        established: AtomicBool::new(binding.provider_conversation_ref.is_some()),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    });
    let mut projected = 0;
    {
        let mut state = bridge.state.lock().await;
        let (places, replay): (Vec<u64>, Vec<&Value>) = handed
            .early
            .iter()
            .filter(|event| event.sequence <= replayed_through && event.method == "session/update")
            .map(|event| (event.sequence, &event.params))
            .unzip();
        if active.is_none() {
            let rows = history::missing_rows(
                &session,
                &binding.timeline_epoch,
                replay.iter().copied(),
                &existing,
                now_ms()?,
            )?;
            bridge.journal.append_once(rows).await?;
        }
        // Only a turn that reached the agent ran while nobody listened.
        let newest = match receipt {
            Some(Receipt::Pending | Receipt::Answered(_)) => {
                history::newest_turn(&session, replay.iter().copied(), &existing, active.as_ref())
            }
            Some(Receipt::Missing) | None => None,
        };
        let newest = newest.map_or(u64::MAX, |newest| places[newest]);
        for event in handed.early {
            projected = event.sequence;
            let replayed = event.sequence <= replayed_through;
            if replayed && event.sequence <= newest && event.method == "session/update" {
                continue;
            }
            bridge.on_event(&mut state, event, replayed).await?;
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
        // A card shown before this attach that the agent no longer shows
        // closes in words. Its load stopped the turn it found running.
        let stopped = match &receipt {
            Some(Receipt::Pending) => true,
            Some(Receipt::Answered(Ok(answer))) => answer["stopReason"] == "cancelled",
            _ => false,
        };
        let at = now_ms()?;
        let rows = existing
            .pending_requests
            .iter()
            .filter(|card| !state.pending.contains_key(card.request.request_id.as_str()))
            .map(|card| {
                let id = &card.request.turn_id;
                let turn = active
                    .as_ref()
                    .filter(|turn| id.as_ref() == Some(&turn.turn_id));
                closed_card(&session, &card.request.request_id, turn, stopped, at)
            })
            .collect::<Result<_, _>>()?;
        bridge.journal.append_once(rows).await?;
    }
    bridge.journal.settle_history().await?;
    bridge.journal.start_session().await?;
    let evidence = |name: &str, kind: &str, value| {
        item(
            &session,
            &format!("{name}:{}", binding.runtime.runtime_generation),
            None,
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: format!("provider.{}", binding.provider_id.as_str()),
                kind: kind.into(),
                value,
            },
            now_ms()?,
        )
    };
    let initialized = evidence("initialized", "provider_session_initialized", reported)?;
    bridge.journal.append_once(vec![initialized]).await?;
    // Dure lists agy's thinking levels itself.
    if binding.provider_id.as_str() == "opencode"
        && let Some(catalog) = catalog(&options)
    {
        let row = evidence("catalog", "provider_catalog", catalog)?;
        let _ = bridge.journal.append_once(vec![row]).await;
    }
    if let Some(turn) = active {
        match receipt {
            Some(Receipt::Answered(answer)) => bridge.end_turn(&turn, answer).await?,
            Some(Receipt::Pending) => {
                let _ = bridge.watches.send(Watch::Receipt(turn));
            }
            // A previous backend can stop after claiming a queued start,
            // before sending it. Leave the durable claim for registration to
            // close as unconfirmed and retry once if it is Dure's own input.
            Some(Receipt::Missing)
                if service
                    .has_abandoned_queued_start(binding, &turn.client_message_id)
                    .await
                    .map_err(store_error)? =>
            {
                bridge.state.lock().await.active = None;
            }
            _ => bridge.end_turn(&turn, Err(lost())).await?,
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
        handler: bridge.spawn(handed.incoming, watched, projected),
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
) -> Result<(Value, Value), Error> {
    let mut options = opened["configOptions"].clone();
    let mut mode = opened
        .pointer("/modes/currentModeId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // OpenCode lists its modes as an option, without one per permission mode:
    // its driver answers what the person allowed. A conversation a terminal
    // left planning would refuse to edit in Chat.
    if mode.is_none()
        && set_option(client, session, &mut options, "mode", None)
            .await
            .as_deref()
            == Some("plan")
    {
        set_option(client, session, &mut options, "mode", Some("build")).await;
    }
    let chosen = match settings.permission_mode {
        ProviderPermissionModeV1::Plan => Some("plan"),
        ProviderPermissionModeV1::Default => Some("default"),
        ProviderPermissionModeV1::AutoEdit => Some("accept-edits"),
        // The launch's own flag skips every approval.
        ProviderPermissionModeV1::SkipPermissions => None,
    };
    if let Some(chosen) = chosen.filter(|_| mode.is_some()) {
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
    // Both name models as Dure does in their `model` option. An OpenCode
    // model brings its own thinking levels, so the model is set first.
    let model = settings.model.as_ref().map(|model| model.as_str());
    let model = set_option(client, session, &mut options, "model", model).await;
    let effort = settings.effort.as_ref().map(|effort| effort.as_str());
    let effort = set_option(client, session, &mut options, "thought_level", effort).await;
    let reported = json!({"model": model, "permissionMode": mode, "effort": effort});
    Ok((reported, options))
}

/// The models that OpenCode's session `options` list, as `provider_catalog`
/// has them. They tell the thinking levels of the current model alone.
fn catalog(options: &Value) -> Option<Value> {
    let of = |category: &str| {
        let mut options = options.as_array()?.iter();
        options.find(|option| option["category"] == category)
    };
    let models = of("model")?;
    let efforts = of("thought_level").and_then(|option| option["options"].as_array());
    let efforts: Vec<_> = efforts
        .into_iter()
        .flatten()
        .map(|effort| &effort["value"])
        .filter(|effort| *effort != "default")
        .collect();
    let listed = models["options"].as_array()?.iter().map(|model| {
        let name = model["name"].as_str().unwrap_or_default();
        let current = model["value"] == models["currentValue"];
        let efforts = if current { &efforts[..] } else { &[] };
        json!({
            "value": model["value"],
            // The provider, which the value names too, comes first.
            "displayName": name.split_once('/').map_or(name, |(_, name)| name),
            "supportsEffort": !efforts.is_empty(),
            "supportedEffortLevels": efforts,
        })
    });
    Some(json!({"models": listed.collect::<Vec<_>>()}))
}

/// Sets `session`'s option of `category` to `wanted`, and returns its value
/// then. The agent refuses a value it doesn't list. `options` are the
/// session's, and become those the agent lists after the change.
async fn set_option(
    client: &JsonRpcSocketClient,
    session: &str,
    options: &mut Value,
    category: &str,
    wanted: Option<&str>,
) -> Option<String> {
    let option = options
        .as_array()?
        .iter()
        .find(|option| option["category"] == category)?;
    let current = option["currentValue"].as_str().map(str::to_owned);
    let Some(wanted) = wanted else {
        return current;
    };
    let set = json!({"sessionId": session, "configId": option["id"], "value": wanted});
    match client.request("session/set_config_option", set).await {
        Ok(mut answer) => {
            if answer["configOptions"].is_array() {
                *options = answer["configOptions"].take();
            }
            Some(wanted.to_owned())
        }
        Err(_) => current,
    }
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

/// How a turn ends whose prompt the running agent doesn't know: it never got
/// there, or an agent that is gone had it.
fn lost() -> JsonRpcSocketClientError {
    JsonRpcSocketClientError {
        code: "prompt_lost".into(),
        detail: "The agent stopped before it answered this message. Send it again.".into(),
    }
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
                let message = event.params["update"]["messageId"].as_str();
                if message.is_some() && message != state.message.as_deref() {
                    state.message = message.map(str::to_owned);
                    state.joined.clear();
                }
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
                if state.stopping {
                    let _ = self.client.respond(id, Ok(projection::dismissed())).await;
                    return Ok(());
                }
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
        // OpenCode ends a turn that is stopped while it waits to ask the model
        // again as if it had finished.
        let answer = match answer {
            Ok(result)
                if state.stopping
                    && self.binding.provider_id.as_str() == "opencode"
                    && result["stopReason"] == "end_turn" =>
            {
                Ok(json!({"stopReason": "cancelled"}))
            }
            answer => answer,
        };
        let finished = matches!(&answer, Ok(result) if result["stopReason"] == "end_turn");
        if finished && self.binding.provider_id.as_str() == "opencode" {
            let ended = state.projection.end_tools(turn, at)?;
            self.apply(ended).await?;
        }
        let (changes, failure) = state.projection.end_turn(finished, at)?;
        self.apply(changes).await?;
        // What the agent asked in the turn ends with it, in words when the
        // person didn't answer it.
        let stopped = self.took_over.as_ref() == Some(turn)
            && matches!(&answer, Ok(result) if result["stopReason"] == "cancelled");
        let closed = state
            .pending
            .iter()
            .filter(|(_, pending)| pending.turn.as_ref() == Some(turn))
            .map(|(key, _)| closed_card(&self.session, key, Some(turn), stopped, at))
            .collect::<Result<_, _>>()?;
        self.journal.append_once(closed).await?;
        // The conversation itself ends a turn whose start failed.
        if self.journal.runs_turn(&turn.client_message_id).await? {
            let (boundary, bodies) = turn_end(&answer, failure);
            let mut rows = Vec::new();
            for (name, body) in bodies {
                rows.push(item(
                    &self.session,
                    &format!("{name}:{}", turn.turn_id),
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
        state.stopping = false;
        state.joined.clear();
        state
            .pending
            .retain(|_, pending| pending.turn.as_ref() != Some(turn));
        self.reconcile(&mut state).await
    }

    /// What waits for `watch`'s turn to end, while the handler runs. A
    /// connection that ends or lets go first leaves the turn to the next
    /// attach.
    fn watch(&self, watch: Watch) -> BoxFuture<'static, Option<Ended>> {
        let client = self.client.clone();
        match watch {
            Watch::Prompt(turn, prompt) => Box::pin(async move {
                let reply = client
                    .request_with_timeout("session/prompt", prompt, TURN_PATIENCE)
                    .await;
                let (through, answer) = match reply {
                    Ok(reply) => (reply.incoming_before, Ok(reply.result)),
                    // An error's place among the updates is unknown: it
                    // waits for every update delivered so far.
                    Err(error) if error.code.starts_with("request_failed_") => {
                        (client.delivered(), Err(error))
                    }
                    Err(_) => return None,
                };
                Some(Ended(turn, through, answer))
            }),
            Watch::Receipt(turn) => Box::pin(async move {
                let mut pause = RECEIPT_INTERVAL;
                tokio::time::sleep(RECEIPT_INTERVAL).await;
                loop {
                    let reply = match client
                        .request_ordered(
                            PROMPT_STATUS_METHOD,
                            json!({"clientMessageId": turn.client_message_id}),
                        )
                        .await
                    {
                        Ok(reply) => reply,
                        Err(e) if client.retry_read(&e.code, &mut pause).await => continue,
                        Err(_) => return None,
                    };
                    pause = RECEIPT_INTERVAL;

                    let answer = match reply.result["status"].as_str() {
                        Some("answered") => receipt_answer(&reply.result["answer"]),
                        Some("pending") => {
                            tokio::time::sleep(RECEIPT_INTERVAL).await;
                            continue;
                        }
                        _ => Err(lost()),
                    };
                    return Some(Ended(turn, reply.incoming_before, answer));
                }
            }),
        }
    }

    /// Projects what the agent sends, and ends each watched turn once every
    /// update the agent sent before its end is projected. The connection
    /// ending, or an update or a turn end the timeline doesn't take, ends the
    /// handler, and the turns it waits on with it.
    fn spawn(
        self: &Arc<Self>,
        mut incoming: JsonRpcSocketIncoming,
        mut watched: mpsc::UnboundedReceiver<Watch>,
        mut projected: u64,
    ) -> tokio::task::JoinHandle<()> {
        let bridge = Arc::clone(self);
        tokio::spawn(async move {
            let mut running = FuturesUnordered::new();
            let mut waiting: Vec<Ended> = Vec::new();
            'handler: loop {
                tokio::select! {
                    event = incoming.recv() => {
                        let Some(event) = event else { break 'handler };
                        let sequence = event.sequence;
                        let mut state = bridge.state.lock().await;
                        if bridge.on_event(&mut state, event, false).await.is_err() {
                            break 'handler;
                        }
                        projected = sequence;
                    }
                    Some(watch) = watched.recv() => running.push(bridge.watch(watch)),
                    Some(ended) = running.next(), if !running.is_empty() => waiting.extend(ended),
                }
                let (ready, later): (Vec<_>, Vec<_>) = std::mem::take(&mut waiting)
                    .into_iter()
                    .partition(|Ended(_, through, _)| *through <= projected);
                waiting = later;
                for Ended(turn, _, answer) in ready {
                    if bridge.end_turn(&turn, answer).await.is_err() {
                        break 'handler;
                    }
                }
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
    fn attached_idle(&self) -> bool {
        self.state
            .try_lock()
            .is_ok_and(|state| state.active.is_none())
    }

    fn connection_open(&self) -> bool {
        self.is_connected()
    }

    fn queue_ready<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> futures_util::future::BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            Ok(self.is_connected() && self.accepting.load(Ordering::SeqCst))
        })
    }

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
            let prompt = json!({
                "sessionId": self.session,
                "prompt": [{"type": "text", "text": intent.input}],
                "clientMessageId": intent.client_message_id,
            });
            self.watches
                .send(Watch::Prompt(turn.clone(), prompt))
                .map_err(|_| protocol_error("the agent's connection has ended"))?;
            state.active = Some(turn);
            Ok(receipt)
        })
    }

    /// OpenCode's answer to a second prompt during a turn isn't known.
    fn steers(&self) -> bool {
        self.binding.provider_id.as_str() == "antigravity"
    }

    fn steer_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let turn = {
                let mut state = self.state.lock().await;
                let active = state
                    .active
                    .clone()
                    .ok_or_else(|| Error::new("turn_not_active", "The agent runs no Dure turn"))?;
                if active.turn_id != intent.turn_id {
                    return Err(Error::new(
                        "stale_turn",
                        "The agent's running turn is not the one the message joins",
                    ));
                }
                state.joined.push(intent.client_message_id.clone());
                active.client_message_id
            };
            // The agent refuses it while it waits for an approval.
            let steer = json!({
                "sessionId": self.session,
                "prompt": [{"type": "text", "text": intent.input}],
                "joinsClientMessageId": turn,
            });
            let lost = match self.client.request_once(STEER_METHOD, steer).await {
                Ok(taken) => return Ok(taken),
                Err(lost) => lost,
            };
            let mut state = self.state.lock().await;
            state.joined.retain(|id| *id != intent.client_message_id);
            Err(if lost.unanswered {
                steer_unanswered("The agent")
            } else {
                agent_error(lost.error)
            })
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
            let mut state = self.state.lock().await;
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
            // A client that cancels answers each approval it holds as cancelled.
            state.stopping = true;
            for pending in std::mem::take(&mut state.pending).into_values() {
                let reply = Ok(projection::dismissed());
                let _ = self
                    .client
                    .respond(pending.request["id"].clone(), reply)
                    .await;
            }
            self.reconcile(&mut state).await?;
            Ok(json!({"cancelledClientMessageIds": state.joined}))
        })
    }
}
