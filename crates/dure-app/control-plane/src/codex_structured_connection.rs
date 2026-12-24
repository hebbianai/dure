use std::path::Path;
use std::sync::Arc;

use crate::agent_conversation::AgentConversationService;
use crate::attach_progress;
use crate::backend_log::event::AttachStep;
use crate::codex_app_server_protocol::{
    has_nothing_to_resume, refuses_turn_pages, whole_thread_params,
};
use crate::codex_connection_driver_protocol::{
    THREAD_ATTACH_METHOD, supports_thread_attach, thread_attach_params,
};
use crate::codex_timeline_bridge::{CodexThreadSettings, CodexTimelineBridge};
use crate::json_rpc_socket_client::{
    JsonRpcSocketClient, JsonRpcSocketClientError, MAX_MESSAGE_BYTES, OrderedReply,
};
use crate::managed_provider_connection::{
    ActivityFuture, AttachLogin, AttachedProviderConnection, ManagedProviderConnection,
};
use crate::managed_structured_runtime::{conflict, error, launch_failed, safe_token, unavailable};
use crate::provider_credential_profile::provider_state_directory;
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1 as ErrorKind, StructuredProviderRuntimeErrorV1 as Error,
};
use dure_app::{AgentIdV1, AgentInteractionBindingV1, AgentTimelineStore};

/// The most an attach holds of what arrives before its replies: four of the
/// largest messages a connection accepts.
const MAX_ATTACH_INCOMING_BYTES: usize = 4 * MAX_MESSAGE_BYTES;

#[derive(serde::Deserialize)]
struct InstructionConfiguration {
    config: DeveloperInstructions,
}

#[derive(serde::Deserialize)]
struct DeveloperInstructions {
    developer_instructions: Option<String>,
    #[serde(default)]
    mcp_servers: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Per-thread configuration overrides. Codex passes its own process
/// environment to MCP servers and tool shells only through configuration, so
/// the Agent identity reaches tool shells through the shell environment
/// policy, and the orchestration home reaches the installed Dure MCP server.
fn thread_config(agent_id: &AgentIdV1, orchestration_home: Option<&Path>) -> serde_json::Value {
    let mut config = serde_json::Map::new();
    config.insert(
        format!(
            "shell_environment_policy.set.{}",
            crate::structured_provider_runtime::AGENT_ID_ENVIRONMENT_KEY
        ),
        serde_json::Value::String(agent_id.to_string()),
    );
    if let Some(home) = orchestration_home {
        config.insert(
            "mcp_servers.dure-orchestration.env.DURE_ORCHESTRATION_HOME".into(),
            serde_json::json!(home),
        );
    }
    serde_json::Value::Object(config)
}

/// A launch that failed at `step`, with what the app-server or its connection
/// said: a Codex that no longer takes something names it there (#2569).
fn failed_at(step: &'static str) -> impl Fn(JsonRpcSocketClientError) -> Error {
    move |error| launch_failed().with_detail(Some(format!("{step}: {}", error.detail)))
}

pub(crate) async fn attach<S: AgentTimelineStore + 'static>(
    binding: &AgentInteractionBindingV1,
    endpoint: &Path,
    cwd: &Path,
    login: AttachLogin<'_>,
    settings: &ProviderTurnSettings,
    conversation_service: Arc<AgentConversationService<S>>,
) -> Result<AttachedProviderConnection, Error> {
    attach_progress::reached(AttachStep::Connect);
    let (client, incoming) = JsonRpcSocketClient::connect(endpoint, login.patience())
        .await
        .map_err(failed_at("connect"))?;
    // What arrives before the replies, as a busy turn's notifications and
    // those the connection driver kept while no backend was attached, is
    // taken out while the attach waits: a full incoming channel stops the
    // client reading, so the replies would never come (#2501). The bridge
    // handles it first, in order, once it runs.
    let early = incoming.collect_early(&client, MAX_ATTACH_INCOMING_BYTES);
    let opened = async {
        attach_progress::reached(AttachStep::Initialize);
        let initialized = client
            .initialize_codex()
            .await
            .map_err(failed_at("initialize"))?;
        let driver_thread_attach = supports_thread_attach(&initialized);
        if let AttachLogin::Serves { home, .. } = login {
            attach_progress::reached(AttachStep::Login);
            confirm_login(&client, &initialized, home).await?;
        }
        attach_progress::reached(AttachStep::Config);
        let configuration = client
            .request(
                "config/read",
                serde_json::json!({ "cwd": cwd, "includeLayers": false }),
            )
            .await
            .map_err(failed_at("config/read"))?;
        let configuration: InstructionConfiguration =
            serde_json::from_value(configuration).map_err(|_| launch_failed())?;
        let context = crate::agent_goal::tool_instructions(&binding.agent_id);
        let instructions = match configuration.config.developer_instructions {
            Some(existing) => format!("{existing}\n\n{context}"),
            None => context,
        };
        let (thread_method, mut thread_params) = match binding.provider_conversation_ref.as_deref()
        {
            Some(thread_id) => (
                "thread/resume",
                settings.thread_resume_params(thread_id, cwd),
            ),
            None => ("thread/start", settings.thread_start_params(cwd)),
        };
        thread_params["developerInstructions"] = serde_json::Value::String(instructions);
        let orchestration_home = conversation_service.backend_home().filter(|_| {
            configuration
                .config
                .mcp_servers
                .get("dure-orchestration")
                .and_then(|server| server.get("command"))
                .and_then(serde_json::Value::as_str)
                .is_some()
        });
        thread_params["config"] = thread_config(&binding.agent_id, orchestration_home);
        attach_progress::reached(AttachStep::Thread);
        let reply = if thread_method == "thread/resume" {
            resume_thread(&client, driver_thread_attach, thread_params).await
        } else {
            open_thread(&client, driver_thread_attach, thread_method, thread_params).await
        }
        .map_err(failed_at(thread_method))?;
        let response = reply.result;
        if response
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(Path::new)
            != Some(cwd)
        {
            return Err(conflict());
        }
        let thread_id = response
            .pointer("/thread/id")
            .and_then(serde_json::Value::as_str)
            .filter(|thread_id| safe_token(thread_id))
            .ok_or_else(launch_failed)?
            .to_owned();
        if binding
            .provider_conversation_ref
            .as_ref()
            .is_some_and(|expected| expected != &thread_id)
        {
            return Err(conflict());
        }
        // The backend pages this thread's older history from the same home: the
        // credential profile's, or the provider's default. A stop of a login
        // left behind reads its own folder only: the default home is another
        // login's.
        let provider_home = match login {
            AttachLogin::Serves { home, .. } => home
                .map(Path::to_path_buf)
                .or_else(|| provider_state_directory(&binding.provider_id, None)),
            AttachLogin::StopsOnly { home } => Some(home.to_path_buf()),
        };
        let bridge = Arc::new(
            CodexTimelineBridge::new(
                binding.clone(),
                client,
                thread_id,
                cwd.to_path_buf(),
                provider_home,
                settings.clone(),
                Arc::clone(&conversation_service),
            )
            .await
            .map_err(|_| unavailable())?,
        );
        let thread_settings = CodexThreadSettings::from_thread_answer(&response);
        attach_progress::reached(AttachStep::History);
        let history = bridge
            .reconcile_history(response, reply.incoming_before)
            .await
            .map_err(|error| {
                // A hung or failing app-server RPC during history paging counts
                // as a failed launch so an unresponsive Codex is stopped and
                // replaced instead of retried forever (#2977). A local store or
                // projection failure keeps the running provider.
                if error.code.starts_with("codex_app_server_") {
                    launch_failed()
                        .with_detail(Some(format!("reconcile_history: {}", error.detail)))
                } else {
                    unavailable()
                }
            })?;
        attach_progress::reached(AttachStep::ActiveTurn);
        bridge
            .hydrate_active_turn(history.newest_turn())
            .await
            .map_err(|_| unavailable())?;
        if let AttachLogin::Serves { .. } = login {
            attach_progress::reached(AttachStep::Ready);
            bridge
                .record_session_ready(thread_settings)
                .await
                .map_err(|_| unavailable())?;
        }
        let binding = conversation_service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        Ok((bridge, binding))
    }
    .await;
    let (bridge, binding) = match opened {
        Ok(opened) => opened,
        Err(_) if early.overflowed() => return Err(attach_backlog_exceeded(binding)),
        Err(error) => return Err(error),
    };
    let incoming = early
        .hand_over()
        .await
        .map_err(|_| attach_backlog_exceeded(&binding))?;
    Ok(AttachedProviderConnection {
        binding,
        connection: bridge.clone(),
        commands: bridge.clone(),
        handler: bridge.spawn(incoming),
    })
}

/// Opens a Chat's thread that Codex has saved, its history left to pages.
/// Asked as it is, even of a connection driver that already runs the thread:
/// Codex rejoins a running thread and answers without its turns, idle or in
/// the middle of one. The driver's attach refreshes a thread its Codex
/// started with every turn in one message, and a long thread carries that
/// past what the driver reads: the driver ended, and its Codex with it,
/// cutting the turn of a Chat a backend update reattached (#3099). The
/// attach still opens:
/// - the whole thread for Codex 0.129.0 to 0.150, which refuse
///   `excludeTurns` ([`refuses_turn_pages`]);
/// - a thread without a saved turn yet: Codex finds nothing to resume
///   ([`has_nothing_to_resume`]), and the driver answers with the start it
///   holds.
///
/// Any other refusal is the attach's failure: asked again through the
/// driver, a long thread would be read whole.
async fn resume_thread(
    client: &JsonRpcSocketClient,
    through_driver: bool,
    params: serde_json::Value,
) -> Result<OrderedReply, JsonRpcSocketClientError> {
    match client
        .request_ordered("thread/resume", params.clone())
        .await
    {
        Err(error) if refuses_turn_pages(&error) => {
            let whole = whole_thread_params(params);
            open_thread(client, through_driver, "thread/resume", whole).await
        }
        Err(error) if through_driver && has_nothing_to_resume(&error) => {
            open_thread(client, through_driver, "thread/resume", params).await
        }
        reply => reply,
    }
}

/// Asks for the Chat's thread with `method`: through the connection driver's
/// attach when it has one, which serves a thread it already runs as it is.
async fn open_thread(
    client: &JsonRpcSocketClient,
    through_driver: bool,
    method: &'static str,
    params: serde_json::Value,
) -> Result<OrderedReply, JsonRpcSocketClientError> {
    if through_driver {
        client
            .request_ordered(THREAD_ATTACH_METHOD, thread_attach_params(method, params))
            .await
    } else {
        client.request_ordered(method, params).await
    }
}

/// Whether the app-server runs on the login a Chat that it serves names: in
/// `home`, when the login has its own, and signed in.
async fn confirm_login(
    client: &JsonRpcSocketClient,
    initialized: &serde_json::Value,
    home: Option<&Path>,
) -> Result<(), Error> {
    if home.is_some_and(|expected| {
        initialized
            .get("codexHome")
            .and_then(serde_json::Value::as_str)
            .map(Path::new)
            != Some(expected)
    }) {
        return Err(runs_on_another_home());
    }
    let account = client
        .request("account/read", serde_json::json!({ "refreshToken": false }))
        .await
        .map_err(failed_at("account/read"))?;
    if !dure_provider_adapter::codex_account_confirmed(&account) {
        return Err(signed_out());
    }
    Ok(())
}

/// Codex runs on another home than the account's folder. Its code is one of
/// the clients' login failures (`cli/lib/contracts/agent-login-failures.mjs`).
pub(crate) fn runs_on_another_home() -> Error {
    error(
        ErrorKind::CredentialStale,
        "codex_app_server_credential_stale",
    )
}

/// Codex says nobody is signed in to the account; a login failure too.
pub(crate) fn signed_out() -> Error {
    error(
        ErrorKind::CredentialUnavailable,
        "codex_app_server_credential_unavailable",
    )
}

/// How long a switch waits for Codex's answer about its target login.
pub(crate) const SWITCH_LOGIN_PROBE: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_TARGET_LOGIN_PROBE_BYTES: u64 = 1024 * 1024;

/// Runs Codex App Server's own `account/read` login check against the
/// credential environment a start or a switch would use, before the start is
/// recorded (#3532) or the running Chat is stopped (#2816).
/// Refuses (retaining the source) when Codex confirms the target is signed out
/// or running on a different home; inconclusive probe errors fall through to
/// the normal target launch path.
/// Returns true only for a positive answer. An inconclusive probe still
/// allows a named login, but cannot nominate a different one.
pub(crate) async fn confirm_target_login(
    executable: &Path,
    environment: &hmux_client::ProviderStateEnvironment,
    expected_home: Option<&Path>,
    within: std::time::Duration,
) -> Result<bool, Error> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let mut command = tokio::process::Command::new(executable);
    command
        .args(["app-server", "-c", "features.plugins=false"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::provider_executable::apply_provider_environment(&mut command, environment);
    let Ok(mut child) = command.spawn() else {
        return Ok(false);
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Ok(false);
    };

    let probe = async {
        let mut reader = BufReader::new(stdout.take(MAX_TARGET_LOGIN_PROBE_BYTES + 1));
        let mut remaining = MAX_TARGET_LOGIN_PROBE_BYTES;
        let init = serde_json::json!({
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
        });
        let mut payload = init.to_string();
        payload.push('\n');
        if stdin.write_all(payload.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            return Ok(false);
        }
        let mut initialized_seen = false;
        loop {
            let mut line = Vec::new();
            let Ok(size) = reader.read_until(b'\n', &mut line).await else {
                return Ok(false);
            };
            if size == 0 {
                return Ok(false);
            }
            let Some(next_remaining) = remaining.checked_sub(size as u64) else {
                return Ok(false);
            };
            remaining = next_remaining;
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line) else {
                continue;
            };
            if !initialized_seen && message.get("id") == Some(&serde_json::json!(1)) {
                let Some(result) = message.get("result") else {
                    return Ok(false);
                };
                if expected_home.is_some_and(|expected| {
                    result
                        .get("codexHome")
                        .and_then(serde_json::Value::as_str)
                        .map(Path::new)
                        != Some(expected)
                }) {
                    return Err(runs_on_another_home().retaining_source());
                }
                initialized_seen = true;
                let follow_up = format!(
                    "{}\n{}\n",
                    serde_json::json!({ "method": "initialized", "params": {} }),
                    serde_json::json!({
                        "id": 2,
                        "method": "account/read",
                        "params": { "refreshToken": false },
                    }),
                );
                if stdin.write_all(follow_up.as_bytes()).await.is_err()
                    || stdin.flush().await.is_err()
                {
                    return Ok(false);
                }
            } else if initialized_seen && message.get("id") == Some(&serde_json::json!(2)) {
                let Some(account) = message.get("result") else {
                    return Ok(false);
                };
                if !dure_provider_adapter::codex_account_confirmed(account) {
                    return Err(signed_out().retaining_source());
                }
                return Ok(true);
            }
        }
    };

    let result = tokio::time::timeout(within, probe)
        .await
        .unwrap_or(Ok(false));
    drop(stdin);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

/// An attach whose app-server sent more before its replies than it holds
/// ([`MAX_ATTACH_INCOMING_BYTES`]). Not a launch failure: a provider that is
/// already running keeps running, as one the attach could not reach.
fn attach_backlog_exceeded(binding: &AgentInteractionBindingV1) -> Error {
    crate::backend_log::record(crate::backend_log::event::codex_attach_given_up(
        crate::backend_log::event::ConversationId::of(&binding.interaction_session_id),
        crate::backend_log::event::Count::of(MAX_ATTACH_INCOMING_BYTES),
    ));
    error(
        ErrorKind::RuntimeUnavailable,
        "codex_app_server_attach_backlog_exceeded",
    )
}

impl<S: AgentTimelineStore + 'static> ManagedProviderConnection for CodexTimelineBridge<S> {
    fn is_connected(&self) -> bool {
        self.is_connected()
    }
    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(self.begin_idle_drain())
    }
    fn cancel_drain(&self) {
        self.cancel_drain();
    }
    fn activity(&self) -> ActivityFuture<'_> {
        Box::pin(async move { Some(self.activity().await) })
    }
    fn provider_started(self: Arc<Self>) {
        tokio::spawn(async move { self.record_skipped_hooks().await });
    }
    fn takes_turn_settings(&self) -> bool {
        true
    }
    fn take_turn_settings(&self, settings: &ProviderTurnSettings) -> bool {
        self.set_turn_settings(settings);
        true
    }
    fn detach(
        &self,
    ) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>> {
        Some(Box::pin(self.detach()))
    }
    fn detached(&self) -> bool {
        self.detached()
    }
    fn unhandled(&self) -> u64 {
        self.unhandled()
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, ProviderPermissionModeV1};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::net::UnixListener;
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    use super::*;
    use crate::timeline_bridge_test_support::{conversation_fixture, newest_page};

    /// The answer a fake app-server streams besides its replies, as deltas of
    /// the words `w1`, `w2`, …: `kept` of them once a client is
    /// `initialized`, as the connection driver replays what it kept while no
    /// backend was attached, and `per_reply` more before each reply, as a
    /// turn that goes on during the attach. `sent` counts them. Besides
    /// them it sends `retained` once a client is `initialized`, `between`
    /// after its `thread/resume` reply and `later` after the launch's last
    /// question (`model/list`). With `whole`, the `thread/resume` reply
    /// holds the thread's turns rather than leaving them to pages. With
    /// `pages_experimental`, it answers as Codex 0.129.0 to 0.150 answer a
    /// client without the experimental API: it refuses `excludeTurns` and
    /// `thread/turns/list`, and holds the turns in a reply without them.
    #[derive(Clone, Default)]
    struct Streaming {
        kept: usize,
        per_reply: usize,
        sent: Arc<std::sync::atomic::AtomicUsize>,
        retained: Vec<Value>,
        between: Vec<Value>,
        later: Vec<Value>,
        whole: bool,
        pages_experimental: bool,
    }

    fn answer_event(method: &str, mut params: Value) -> Value {
        params["threadId"] = json!("thread-history");
        params["turnId"] = json!("provider-turn-1");
        json!({ "method": method, "params": params })
    }

    /// A Codex app-server that answers what a Chat launch asks, for each
    /// connection: thread `thread-history` resumes in `cwd` and pages its
    /// `turns` back in one page.
    fn app_server(
        socket_path: &Path,
        cwd: &Path,
        turns: Value,
        streaming: Streaming,
    ) -> tokio::task::JoinHandle<()> {
        let listener = UnixListener::bind(socket_path).unwrap();
        let cwd = cwd.to_string_lossy().into_owned();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (cwd, turns, streaming) = (cwd.clone(), turns.clone(), streaming.clone());
                tokio::spawn(async move {
                    let mut socket = accept_async(stream).await.unwrap();
                    let words = |count: usize| {
                        (0..count)
                            .map(|_| {
                                let sent = streaming
                                    .sent
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                                    + 1;
                                let delta = if sent == 1 {
                                    "w1".to_owned()
                                } else {
                                    format!(" w{sent}")
                                };
                                answer_event(
                                    "item/agentMessage/delta",
                                    json!({ "itemId": "history-answer-1", "delta": delta }),
                                )
                            })
                            .collect::<Vec<_>>()
                    };
                    while let Some(Ok(Message::Text(source))) = socket.next().await {
                        let request: Value = serde_json::from_str(&source).unwrap();
                        let method = request["method"].as_str();
                        let Some(id) = request.get("id") else {
                            if method == Some("initialized") {
                                let retained = streaming.retained.iter().cloned();
                                for event in retained.chain(words(streaming.kept)) {
                                    socket
                                        .send(Message::Text(event.to_string().into()))
                                        .await
                                        .unwrap();
                                }
                            }
                            continue;
                        };
                        let reply = match method {
                            Some("initialize") => json!({ "id": id, "result": {} }),
                            Some("account/read") => {
                                json!({ "id": id, "result": { "account": { "type": "apiKey" } } })
                            }
                            Some("config/read") => json!({ "id": id, "result": { "config": {} } }),
                            Some(method @ ("thread/resume" | "thread/turns/list"))
                                if streaming.pages_experimental
                                    && (method == "thread/turns/list"
                                        || request["params"]["excludeTurns"] == true) =>
                            {
                                let field = if method == "thread/resume" {
                                    "thread/resume.excludeTurns"
                                } else {
                                    method
                                };
                                json!({ "id": id, "error": {
                                    "code": -32600,
                                    "message": format!("{field} requires experimentalApi capability"),
                                }})
                            }
                            Some("thread/resume")
                                if streaming.whole || streaming.pages_experimental =>
                            {
                                json!({ "id": id, "result": {
                                    "thread": { "id": "thread-history", "turns": turns },
                                    "cwd": cwd,
                                }})
                            }
                            Some("thread/resume") => json!({ "id": id, "result": {
                                "thread": { "id": "thread-history", "turns": [] },
                                "cwd": cwd,
                                "turnsBackwardsCursor": "provider-turn-1",
                            }}),
                            Some("thread/turns/list") => json!({ "id": id, "result": {
                                "data": turns, "nextCursor": null,
                            }}),
                            _ => {
                                json!({ "id": id, "error": { "code": -32601, "message": "unavailable" } })
                            }
                        };
                        let mut messages = if method == Some("initialize") {
                            Vec::new()
                        } else {
                            words(streaming.per_reply)
                        };
                        messages.push(reply);
                        messages.extend(match method {
                            Some("thread/resume") => streaming.between.clone(),
                            Some("model/list") => streaming.later.clone(),
                            _ => Vec::new(),
                        });
                        for message in messages {
                            socket
                                .send(Message::Text(message.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                });
            }
        })
    }

    /// Turn `provider-turn-1`: its prompt and, when given, its answer.
    fn turn(status: &str, answer: Option<&str>) -> Value {
        let mut items = vec![json!({
            "type": "userMessage",
            "id": "history-user-1",
            "content": [{ "text": "Prompt 1" }],
        })];
        items.extend(
            answer.map(
                |text| json!({ "type": "agentMessage", "id": "history-answer-1", "text": text }),
            ),
        );
        json!({
            "id": "provider-turn-1",
            "status": status,
            "startedAt": 1,
            "completedAt": (status == "completed").then_some(2),
            "items": items,
        })
    }

    /// Seeds `binding`'s timeline from `turns`, as an earlier launch did.
    async fn seed(
        socket_path: &Path,
        binding: &AgentInteractionBindingV1,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        turns: Value,
    ) {
        let (client, incoming) = JsonRpcSocketClient::connect(socket_path, Default::default())
            .await
            .unwrap();
        let earlier = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            std::path::PathBuf::new(),
            None,
            ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
            Arc::clone(service),
        )
        .await
        .unwrap();
        earlier
            .reconcile_history(
                json!({ "thread": { "id": "thread-history", "turns": turns } }),
                0,
            )
            .await
            .unwrap();
        drop((earlier, incoming));
    }

    /// The timeline's finished assistant answers, oldest first, and how many
    /// live texts it holds.
    async fn answers(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> (Vec<String>, usize) {
        let page = newest_page(service, binding).await;
        let finished = page
            .rows
            .into_iter()
            .filter_map(|row| match row.item.body {
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => Some(markdown),
                _ => None,
            })
            .collect();
        (finished, page.live_text.len())
    }

    /// Attaches to a running turn whose answer `streaming` sends. Returns the
    /// words sent, the live text the bridge stored from them once it handled
    /// as many, and the finished answers.
    async fn attach_to_a_streaming_turn(streaming: Streaming) -> (usize, Vec<String>, Vec<String>) {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = temporary.path().join("app.sock");
        let server = app_server(
            &socket_path,
            temporary.path(),
            json!([turn("inProgress", None)]),
            streaming.clone(),
        );
        seed(
            &socket_path,
            &binding,
            &service,
            json!([turn("inProgress", None)]),
        )
        .await;
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);

        // Before the fix the attach hung until its request deadline.
        let attached = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            attach(
                &binding,
                &socket_path,
                temporary.path(),
                AttachLogin::Serves {
                    home: None,
                    running: true,
                },
                &settings,
                Arc::clone(&service),
            ),
        )
        .await
        .expect("the attach answers before its replies' deadline")
        .unwrap();

        let sent = streaming.sent.load(std::sync::atomic::Ordering::SeqCst);
        let live = |page: &dure_app::AgentTimelinePageV1| {
            page.live_text
                .iter()
                .map(|live| live.text.clone())
                .collect::<Vec<_>>()
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut page = newest_page(&service, &binding).await;
        while live(&page)
            .first()
            .map_or(0, |text| text.split(' ').count())
            < sent
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            page = newest_page(&service, &binding).await;
        }
        let (answers, _) = answers(&service, &binding).await;
        attached.handler.abort();
        server.abort();
        (sent, live(&page), answers)
    }

    fn words(count: usize) -> String {
        (1..=count)
            .map(|word| format!("w{word}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A launch the app-server refuses says what it refused and why, rather
    /// than only that it failed (#2569).
    #[tokio::test]
    async fn a_refused_launch_names_its_reason() {
        let (temporary, service, mut binding) =
            conversation_fixture("codex", "thread-history").await;
        binding.provider_conversation_ref = None;
        let socket_path = temporary.path().join("app.sock");
        let server = app_server(
            &socket_path,
            temporary.path(),
            json!([]),
            Streaming::default(),
        );
        let refused = attach(
            &binding,
            &socket_path,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: true,
            },
            &ProviderTurnSettings::new(ProviderPermissionModeV1::AutoEdit, None, None),
            service,
        )
        .await
        .err()
        .unwrap();
        server.abort();
        assert_eq!(refused.code, "managed_provider_launch_failed");
        // What the server answered `thread/start`.
        assert_eq!(refused.detail.as_deref(), Some("thread/start: unavailable"));
    }

    /// Codex 0.129.0 to 0.150 refuse a `thread/resume` that leaves the turns
    /// to pages. The attach asks again for the whole thread, and the Chat
    /// goes on with the history it holds (#2653). Before, every launch after
    /// the Chat's app-server ended failed there.
    #[tokio::test]
    async fn a_codex_that_refuses_turn_pages_resumes_the_whole_thread() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = temporary.path().join("app.sock");
        let server = app_server(
            &socket_path,
            temporary.path(),
            json!([turn("completed", Some("Answer 1"))]),
            Streaming {
                pages_experimental: true,
                ..Streaming::default()
            },
        );

        let attached = attach(
            &binding,
            &socket_path,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: false,
            },
            &ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
            Arc::clone(&service),
        )
        .await
        .unwrap();

        let stored = answers(&service, &binding).await;
        attached.handler.abort();
        server.abort();
        assert_eq!(stored, (vec!["Answer 1".to_owned()], 0));
    }

    /// An app-server that says nothing gets longer when it was already
    /// running than when it was just started (#2512).
    #[tokio::test]
    async fn a_running_app_server_gets_longer_to_answer() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        tokio::time::pause();
        for (running, waits) in [(false, 30), (true, 90)] {
            let socket_path = temporary.path().join(format!("silent-{running}.sock"));
            let listener = UnixListener::bind(&socket_path).unwrap();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(stream).await.unwrap();
                while let Some(Ok(_)) = socket.next().await {}
            });
            let asked = tokio::time::Instant::now();

            let failed = attach(
                &binding,
                &socket_path,
                temporary.path(),
                AttachLogin::Serves {
                    home: None,
                    running,
                },
                &ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
                Arc::clone(&service),
            )
            .await
            .err()
            .unwrap();

            assert_eq!(failed.code, "managed_provider_launch_failed");
            assert_eq!(asked.elapsed().as_secs(), waits, "running: {running}");
            server.await.unwrap();
        }
    }

    /// An attach whose app-server sends far more than the client's incoming
    /// channel holds before its replies still gets them (#2501): what arrives
    /// first is taken out while it waits, and handled once, in order, after.
    /// Before, the full channel stopped the client reading, the attach timed
    /// out, and a running provider was replaced, losing its turn.
    #[tokio::test]
    async fn an_attach_gets_its_replies_behind_a_large_backlog() {
        let (sent, live, answers) = attach_to_a_streaming_turn(Streaming {
            kept: 1000,
            ..Streaming::default()
        })
        .await;
        assert_eq!(sent, 1000);
        assert_eq!((live, answers), (vec![words(1000)], Vec::new()));
    }

    /// The same when fewer were kept but the turn goes on during the attach,
    /// so more arrive before each reply.
    #[tokio::test]
    async fn an_attach_gets_its_replies_while_the_turn_goes_on() {
        let (sent, live, answers) = attach_to_a_streaming_turn(Streaming {
            kept: 100,
            per_reply: 100,
            ..Streaming::default()
        })
        .await;
        assert!(sent > 256, "only {sent} words arrived before the replies");
        assert_eq!((live, answers), (vec![words(sent)], Vec::new()));
    }

    fn answer_delta(text: &str) -> Value {
        answer_event(
            "item/agentMessage/delta",
            json!({ "itemId": "history-answer-1", "delta": text }),
        )
    }

    fn answer_completed(text: &str) -> Value {
        answer_event(
            "item/completed",
            json!({ "item": { "type": "agentMessage", "id": "history-answer-1", "text": text } }),
        )
    }

    /// Reattaches to a running turn whose answer the timeline holds as
    /// `stored` and Codex's snapshot as `snapshot`, while `streaming` sends
    /// what the connection driver kept and what follows. Returns the answers
    /// finished once the turn's notifications are handled, and how many live
    /// texts remain.
    async fn reattach_mid_answer(
        stored: Option<&str>,
        snapshot: &str,
        streaming: Streaming,
    ) -> (Vec<String>, usize) {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = temporary.path().join("app.sock");
        let server = app_server(
            &socket_path,
            temporary.path(),
            json!([turn("inProgress", Some(snapshot))]),
            streaming,
        );
        seed(
            &socket_path,
            &binding,
            &service,
            json!([turn("inProgress", stored)]),
        )
        .await;
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
        let attached = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            attach(
                &binding,
                &socket_path,
                temporary.path(),
                AttachLogin::Serves {
                    home: None,
                    running: true,
                },
                &settings,
                Arc::clone(&service),
            ),
        )
        .await
        .expect("the attach answers")
        .unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut stored = answers(&service, &binding).await;
        while stored.0.is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            stored = answers(&service, &binding).await;
        }
        attached.handler.abort();
        server.abort();
        stored
    }

    /// An answer that finished while no backend was attached is stored once
    /// (#2467). It comes back both in Codex's snapshot of the running turn
    /// and in the notifications the connection driver kept meanwhile, which
    /// arrive before the snapshot's reply; applied after the snapshot, they
    /// stored it twice.
    #[tokio::test]
    async fn an_answer_finished_while_no_backend_was_attached_is_stored_once() {
        let retained = vec![
            answer_delta("Answer "),
            answer_delta("1"),
            answer_completed("Answer 1"),
        ];
        let stored = reattach_mid_answer(
            None,
            "Answer 1",
            Streaming {
                retained,
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["Answer 1".to_owned()], 0));
    }

    /// The same when the timeline already held the start of the answer: only
    /// the rest is new.
    #[tokio::test]
    async fn an_answer_begun_before_the_backend_went_away_is_stored_once() {
        let retained = vec![
            answer_delta(" 1"),
            answer_delta(" 2"),
            answer_completed("Answer 1 2"),
        ];
        let stored = reattach_mid_answer(
            Some("Answer"),
            "Answer 1 2",
            Streaming {
                retained,
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["Answer 1 2".to_owned()], 0));
    }

    /// A delta the old backend took and never stored is missing before the
    /// kept ones, which then are no prefix of what the replay added; the
    /// snapshot still ends with them, so none is stored twice.
    #[tokio::test]
    async fn a_delta_the_old_backend_never_stored_leaves_no_repeat() {
        let retained = vec![answer_delta(" 2"), answer_completed("Answer 1 2")];
        let stored = reattach_mid_answer(
            Some("Answer"),
            "Answer 1 2",
            Streaming {
                retained,
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["Answer 1 2".to_owned()], 0));
    }

    /// A delta that arrives before the snapshot's reply but that the
    /// snapshot doesn't hold, as one Codex sent after it took the snapshot,
    /// is new text: no word is lost and none is stored twice. A delta after
    /// it shows a lost one, which the finished text would otherwise fill.
    #[tokio::test]
    async fn a_delta_before_the_reply_that_the_snapshot_lacks_is_kept_once() {
        let stored = reattach_mid_answer(
            None,
            "Answer 1",
            Streaming {
                retained: vec![
                    answer_delta("Answer "),
                    answer_delta("1"),
                    answer_delta(" more"),
                ],
                later: vec![answer_delta(" end"), answer_completed("Answer 1 more end")],
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["Answer 1 more end".to_owned()], 0));
    }

    /// Repeated words keep each delta once: of three kept deltas " go", the
    /// snapshot "go go go" holds two after the stored "go", and the third is
    /// new.
    #[tokio::test]
    async fn an_answer_of_repeated_words_keeps_each_once() {
        let stored = reattach_mid_answer(
            Some("go"),
            "go go go",
            Streaming {
                retained: vec![
                    answer_delta(" go"),
                    answer_delta(" go"),
                    answer_delta(" go"),
                ],
                later: vec![answer_delta(" end"), answer_completed("go go go go end")],
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["go go go go end".to_owned()], 0));
    }

    /// A delta that repeats the stored words is new when the snapshot
    /// added less than it: of two kept " go", the snapshot "go go go"
    /// holds only the first beyond the stored "go go", though it also ends
    /// with both.
    #[tokio::test]
    async fn a_repeat_of_the_stored_words_that_the_snapshot_lacks_is_kept() {
        let stored = reattach_mid_answer(
            Some("go go"),
            "go go go",
            Streaming {
                retained: vec![answer_delta(" go"), answer_delta(" go")],
                later: vec![answer_delta(" end"), answer_completed("go go go go end")],
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["go go go go end".to_owned()], 0));
    }

    /// A thread whose `thread/resume` reply holds its turns has that reply
    /// as its snapshot: a delta after it is new, though the snapshot ends
    /// with it too.
    #[tokio::test]
    async fn a_delta_after_a_whole_thread_reply_is_not_in_its_snapshot() {
        let stored = reattach_mid_answer(
            Some("go go"),
            "go go go go",
            Streaming {
                retained: vec![answer_delta(" go")],
                between: vec![answer_delta(" go")],
                later: vec![answer_delta(" end"), answer_completed("go go go go go end")],
                whole: true,
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["go go go go go end".to_owned()], 0));
    }

    /// A paged thread's snapshot is its turns page, which came after the
    /// `thread/resume` reply: a delta between the two is in it too.
    #[tokio::test]
    async fn a_delta_before_the_turns_page_is_in_the_snapshot() {
        let stored = reattach_mid_answer(
            None,
            "Answer 1",
            Streaming {
                retained: vec![answer_delta("Answer ")],
                between: vec![answer_delta("1")],
                later: vec![answer_completed("Answer 1")],
                ..Streaming::default()
            },
        )
        .await;
        assert_eq!(stored, (vec!["Answer 1".to_owned()], 0));
    }

    /// A Chat launch resumes a conversation whose stored answer differs from
    /// Codex's snapshot of it, as one a reattach in the middle of a turn
    /// stored twice (#2467). It keeps the answer as the timeline showed it;
    /// before, the launch failed on every attempt, so a restart parked the
    /// Agent for repair and each repair failed the same way.
    #[tokio::test]
    async fn a_launch_resumes_a_conversation_whose_stored_answer_differs_from_codex() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = temporary.path().join("app.sock");
        let server = app_server(
            &socket_path,
            temporary.path(),
            json!([turn("completed", Some("Answer 1"))]),
            Streaming::default(),
        );
        seed(
            &socket_path,
            &binding,
            &service,
            json!([turn("completed", Some("Answer 1Answer 1"))]),
        )
        .await;
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);

        let attached = attach(
            &binding,
            &socket_path,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: true,
            },
            &settings,
            Arc::clone(&service),
        )
        .await
        .unwrap();

        assert_eq!(
            attached.binding.provider_conversation_ref.as_deref(),
            Some("thread-history")
        );
        assert_eq!(
            answers(&service, &binding).await,
            (vec!["Answer 1Answer 1".to_owned()], 0)
        );
        attached.handler.abort();
        server.abort();
    }

    /// A Codex that answers `thread/resume` but never answers
    /// `thread/turns/list` fails the attach with `LaunchFailed`, so the
    /// manager stops and replaces it instead of retrying forever (#2977).
    #[tokio::test]
    async fn a_codex_that_never_answers_thread_turns_list_fails_launch() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = temporary.path().join("hung-turns-list.sock");
        let cwd = temporary.path().to_string_lossy().into_owned();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (turns_requested, turns_received) = tokio::sync::oneshot::channel::<()>();
        let mut turns_requested = Some(turns_requested);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                let Some(id) = request.get("id") else {
                    continue;
                };
                let reply = match request["method"].as_str() {
                    Some("initialize") => json!({ "id": id, "result": {} }),
                    Some("account/read") => {
                        json!({ "id": id, "result": { "account": { "type": "apiKey" } } })
                    }
                    Some("config/read") => json!({ "id": id, "result": { "config": {} } }),
                    Some("thread/resume") => json!({
                        "id": id,
                        "result": {
                            "thread": { "id": "thread-history", "turns": [] },
                            "cwd": cwd,
                            "turnsBackwardsCursor": "provider-turn-1",
                        },
                    }),
                    // Never answer thread/turns/list.
                    Some("thread/turns/list") => {
                        if let Some(notify) = turns_requested.take() {
                            let _ = notify.send(());
                        }
                        continue;
                    }
                    _ => json!({
                        "id": id,
                        "error": { "code": -32601, "message": "unavailable" },
                    }),
                };
                if socket
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let advance = async {
            turns_received.await.expect("thread/turns/list requested");
            tokio::time::pause();
            tokio::time::advance(std::time::Duration::from_secs(91)).await;
            tokio::time::resume();
        };
        let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
        let (failed, ()) = tokio::join!(
            attach(
                &binding,
                &socket_path,
                temporary.path(),
                AttachLogin::Serves {
                    home: None,
                    running: true,
                },
                &settings,
                Arc::clone(&service),
            ),
            advance,
        );
        let failed = failed.err().unwrap();
        server.abort();
        assert_eq!(failed.kind, ErrorKind::LaunchFailed, "{failed:?}");
        assert_eq!(failed.code, "managed_provider_launch_failed");
        assert!(
            failed
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("reconcile_history")),
            "{failed:?}"
        );
    }

    /// A target login probe refuses (retaining the source) when Codex says the
    /// target login is signed out or running on a different home, and passes
    /// when Codex confirms a usable login (#2816).
    #[cfg(unix)]
    #[tokio::test]
    async fn confirm_target_login_refuses_signed_out_and_wrong_home_retaining_source() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let write_probe = |name: &str, init_result: &str, account_result: &str| {
            let script_path = temp.path().join(name);
            let script = format!(
                "#!/bin/sh\n\
                 [ \"$1\" = \"app-server\" ] || exit 64\n\
                 IFS= read -r _init\n\
                 printf '{{\"id\":1,\"result\":{init_result}}}\\n'\n\
                 IFS= read -r _notif\n\
                 IFS= read -r _acct\n\
                 printf '{{\"id\":2,\"result\":{account_result}}}\\n'\n"
            );
            let tmp = temp.path().join(format!("{name}.tmp"));
            std::fs::write(&tmp, script).unwrap();
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(&tmp, &script_path).unwrap();
            script_path
        };

        let target_home = temp.path().join("codex-target");
        let env = hmux_client::ProviderStateEnvironment::new(std::collections::BTreeMap::from([(
            "CODEX_HOME".to_owned(),
            target_home.to_string_lossy().into_owned(),
        )]))
        .unwrap();

        let signed_out_exe = write_probe(
            "codex-signed-out",
            &format!(r#"{{"codexHome":"{}"}}"#, target_home.display()),
            r#"{"account":null,"requiresOpenaiAuth":true}"#,
        );
        let err = confirm_target_login(
            &signed_out_exe,
            &env,
            Some(&target_home),
            SWITCH_LOGIN_PROBE,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CredentialUnavailable);
        assert_eq!(err.code, "codex_app_server_credential_unavailable");
        assert!(err.retains_source());

        let wrong_home_exe = write_probe(
            "codex-wrong-home",
            r#"{"codexHome":"/other/home"}"#,
            r#"{"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}"#,
        );
        let err = confirm_target_login(
            &wrong_home_exe,
            &env,
            Some(&target_home),
            SWITCH_LOGIN_PROBE,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CredentialStale);
        assert_eq!(err.code, "codex_app_server_credential_stale");
        assert!(err.retains_source());

        let signed_in_exe = write_probe(
            "codex-signed-in",
            &format!(r#"{{"codexHome":"{}"}}"#, target_home.display()),
            r#"{"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}"#,
        );
        assert!(
            confirm_target_login(&signed_in_exe, &env, Some(&target_home), SWITCH_LOGIN_PROBE)
                .await
                .unwrap()
        );

        // A Codex that doesn't answer in time refuses nothing (#3532).
        let silent_exe = temp.path().join("codex-silent");
        crate::fixture_executable::write_fixture_executable(
            &silent_exe,
            "#!/bin/sh\nexec sleep 60\n",
        );
        let budget = std::time::Duration::from_millis(50);
        assert!(
            !confirm_target_login(&silent_exe, &env, Some(&target_home), budget)
                .await
                .unwrap()
        );
    }

    #[test]
    fn thread_config_gives_tool_shells_the_agent_id_and_the_mcp_server_its_home() {
        let agent_id = AgentIdV1::new("agent-coordinator").unwrap();
        assert_eq!(
            thread_config(&agent_id, None),
            serde_json::json!({
                "shell_environment_policy.set.DURE_AGENT_ID": "agent-coordinator",
            })
        );
        assert_eq!(
            thread_config(&agent_id, Some(Path::new("/home/dure"))),
            serde_json::json!({
                "shell_environment_policy.set.DURE_AGENT_ID": "agent-coordinator",
                "mcp_servers.dure-orchestration.env.DURE_ORCHESTRATION_HOME": "/home/dure",
            })
        );
    }

    #[test]
    fn attach_backlog_exceeded_records_conversation_and_byte_limit() {
        let _ = crate::backend_log::take_recorded();
        let binding = AgentInteractionBindingV1 {
            schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-0123456789abcdef0123456789abcdef").unwrap(),
            provider_id: dure_app::ProviderIdV1::new("codex").unwrap(),
            interaction_session_id: dure_app::AgentInteractionSessionIdV1::new(
                "codex-chat-0123456789abcdef01234567",
            )
            .unwrap(),
            binding_revision: 1,
            execution_profile: dure_app::AgentExecutionProfileV1::ProviderDefault,
            runtime: dure_app::AgentProviderRuntimeFenceV1 {
                runtime_generation: "codex-runtime-0123456789abcdef01234567".into(),
                provider_epoch: "epoch-1".into(),
            },
            provider_conversation_ref: None,
            timeline_epoch: dure_app::AgentTimelineEpochV1::new("epoch-1").unwrap(),
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let error = attach_backlog_exceeded(&binding);
        assert_eq!(error.code, "codex_app_server_attach_backlog_exceeded");
        let events = crate::backend_log::take_recorded();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "codex_attach_given_up");
        assert_eq!(
            events[0].field("conversation"),
            Some(&serde_json::json!("codex-chat-0123456789abcdef01234567"))
        );
        assert_eq!(
            events[0].field("limit"),
            Some(&serde_json::json!(MAX_ATTACH_INCOMING_BYTES))
        );
    }
}
