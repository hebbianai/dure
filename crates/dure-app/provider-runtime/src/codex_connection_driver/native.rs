//! Keep the native TUI and its auxiliary clients on one official app-server.
//! Hmux still owns the provider process tree, terminal and admitted runtime state.

mod descendants;
pub(crate) mod diagnostics;
pub(crate) mod lifecycle;
pub(crate) mod progress;

use super::*;
use crate::codex_app_server_protocol::{
    ATTACHED_FILES, config_read_params, configured_developer_instructions,
    join_developer_instructions,
};
use hmux_client::{
    AgentStateReportOutcome, ManagedAgentStateReporter, ManagedAttachRequest, ReportWait,
    SessionFence,
};
use lifecycle::Lifecycle;
use std::sync::Arc;
use tokio::{sync::Mutex, task::JoinSet};

const CONFIG_READ_TIMEOUT: Duration = Duration::from_millis(500);
const CONFIG_READ_ID_PREFIX: &str = "dure/native-config/";

pub(crate) struct Options {
    runtime: PathBuf,
    executable: OsString,
    pub(crate) arguments: Vec<OsString>,
}

pub(crate) struct ManagedLifecycle {
    pub(crate) cwd: PathBuf,
    pub(crate) config_read_timeout: Duration,
    pub(crate) guidance: Option<String>,
    pub(crate) resume_permissions: Option<Value>,
    pub(crate) reporter: ManagedAgentStateReporter,
    pub(crate) request: ManagedAttachRequest,
    pub(crate) fence: SessionFence,
    pub(crate) diagnostics: Option<diagnostics::Diagnostics>,
    pub(crate) projection: Lifecycle,
    pub(crate) recovery: Option<Recovery>,
    pub(crate) recovery_changed: Arc<tokio::sync::Notify>,
}

pub(crate) struct Recovery {
    pub(crate) after: Instant,
    pub(crate) delay: Duration,
}

impl Options {
    pub(crate) fn parse(
        mut args: impl Iterator<Item = OsString>,
    ) -> Result<Self, CodexConnectionDriverError> {
        if args.next().as_deref() != Some(std::ffi::OsStr::new("--runtime")) {
            return Err(CodexConnectionDriverError::new("arguments_invalid"));
        }
        let runtime = args
            .next()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
        if args.next().as_deref() != Some(std::ffi::OsStr::new("--")) {
            return Err(CodexConnectionDriverError::new("arguments_invalid"));
        }
        let executable = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?;
        Ok(Self {
            runtime,
            executable,
            arguments: args.collect(),
        })
    }

    pub(crate) fn server_arguments(&self) -> Result<Vec<OsString>, CodexConnectionDriverError> {
        let mut result = Vec::new();
        let mut args = self.arguments.iter();
        while let Some(argument) = args.next() {
            match argument.to_str() {
                Some("-c" | "--config" | "--enable" | "--disable") => {
                    result.push(argument.clone());
                    result.push(
                        args.next()
                            .cloned()
                            .ok_or_else(|| CodexConnectionDriverError::new("arguments_invalid"))?,
                    );
                }
                Some(value)
                    if value.starts_with("--config=")
                        || value.starts_with("-c=")
                        || value.starts_with("--enable=")
                        || value.starts_with("--disable=") =>
                {
                    result.push(argument.clone());
                }
                Some("--remote" | "--remote-auth-token-env") => {
                    return Err(CodexConnectionDriverError::new("native_endpoint_owned"));
                }
                Some(value)
                    if value.starts_with("--remote=")
                        || value.starts_with("--remote-auth-token-env=") =>
                {
                    return Err(CodexConnectionDriverError::new("native_endpoint_owned"));
                }
                Some("--") => break,
                _ => {}
            }
        }
        Ok(result)
    }

    /// Codex rejects permission overrides on a `--remote` resume. For a
    /// `resume` launch, return the TUI arguments without them and the same
    /// permissions as `thread/resume` params for the relay to apply.
    pub(crate) fn tui_arguments(&self) -> (Vec<OsString>, Option<Value>) {
        const VALUE_FLAGS: &[&str] = &[
            "-c",
            "--config",
            "--enable",
            "--disable",
            "-m",
            "--model",
            "-p",
            "--profile",
            "-C",
            "--cd",
            "-i",
            "--image",
            "--add-dir",
            "--local-provider",
        ];
        let mut stripped = Vec::with_capacity(self.arguments.len());
        let mut permissions = serde_json::Map::new();
        let mut subcommand = None;
        let mut args = self.arguments.iter();
        while let Some(argument) = args.next() {
            let text = argument.to_str().unwrap_or_default();
            let (flag, inline) = match text.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
                _ => (text, None),
            };
            let key = match flag {
                "-a" | "--ask-for-approval" => Some("approvalPolicy"),
                "-s" | "--sandbox" => Some("sandbox"),
                _ => None,
            };
            if flag == "--dangerously-bypass-approvals-and-sandbox" {
                permissions.insert("approvalPolicy".into(), "never".into());
                permissions.insert("sandbox".into(), "danger-full-access".into());
            } else if let Some(key) = key {
                let value = inline.or_else(|| args.next().and_then(|value| value.to_str()));
                if let Some(value) = value {
                    permissions.insert(key.into(), value.into());
                }
            } else if text == "--" {
                stripped.push(argument.clone());
                stripped.extend(args.by_ref().cloned());
            } else {
                stripped.push(argument.clone());
                if VALUE_FLAGS.contains(&flag) && inline.is_none() {
                    stripped.extend(args.next().cloned());
                } else if !text.starts_with('-') && subcommand.is_none() {
                    subcommand = Some(text);
                }
            }
        }
        if subcommand != Some("resume") || permissions.is_empty() {
            return (self.arguments.clone(), None);
        }
        (stripped, Some(Value::Object(permissions)))
    }
}

/// Native clients also start or fork side threads, for example to generate titles.
fn is_side_thread(payload: &Value) -> bool {
    payload
        .pointer("/params/ephemeral")
        .and_then(Value::as_bool)
        == Some(true)
        || payload
            .pointer("/params/threadSource")
            .and_then(Value::as_str)
            == Some("system")
}

/// The params of the pane conversation's own thread request.
fn conversation_thread_params<'a>(
    payload: &'a mut Value,
    methods: &[&str],
) -> Option<&'a mut serde_json::Map<String, Value>> {
    let method = payload.get("method").and_then(Value::as_str);
    if !method.is_some_and(|method| methods.contains(&method)) || is_side_thread(payload) {
        return None;
    }
    payload.get_mut("params").and_then(Value::as_object_mut)
}

/// Merge Dure's guidance into a native `thread/start` or `thread/resume` request.
pub(crate) fn inject_thread_developer_guidance(payload: &mut Value, guidance: &str) -> bool {
    let Some(params) = conversation_thread_params(payload, &["thread/start", "thread/resume"])
    else {
        return false;
    };
    let existing = match params.get("developerInstructions") {
        Some(Value::String(text)) => Some(text.as_str()),
        None | Some(Value::Null) => None,
        _ => return false,
    };
    let merged = join_developer_instructions(existing, guidance);
    params.insert("developerInstructions".into(), Value::String(merged));
    true
}

/// Carry the launch's permissions, withheld from a `--remote` resume TUI, on
/// the pane conversation's `thread/resume` unless the client chose its own.
pub(crate) fn apply_resume_permissions(payload: &mut Value, permissions: &Value) -> bool {
    let (Some(params), Some(permissions)) = (
        conversation_thread_params(payload, &["thread/resume"]),
        permissions.as_object(),
    ) else {
        return false;
    };
    let mut changed = false;
    for (key, value) in permissions {
        let slot = params.entry(key.clone()).or_insert(Value::Null);
        if slot.is_null() {
            *slot = value.clone();
            changed = true;
        }
    }
    changed
}

fn fence() -> Result<SessionFence, CodexConnectionDriverError> {
    let read = |key: &str| {
        std::env::var(key).map_err(|_| CodexConnectionDriverError::new("native_fence_missing"))
    };
    Ok(SessionFence {
        session_id: read("HMUX_SESSION_ID")?,
        workspace_id: read("HMUX_WORKSPACE_ID")?,
        runner_principal: read("HMUX_RUNNER_PRINCIPAL")?,
        runner_instance: read("HMUX_RUNNER_INSTANCE")?,
        channel_epoch: read("HMUX_CHANNEL_EPOCH")?
            .parse()
            .map_err(|_| CodexConnectionDriverError::new("native_fence_invalid"))?,
        host_instance_id: read("HMUX_HOST_INSTANCE_ID")?,
        terminal_epoch: read("HMUX_TERMINAL_EPOCH")?,
    })
}

pub async fn run_from_arguments(
    args: impl Iterator<Item = OsString>,
) -> Result<(), CodexConnectionDriverError> {
    let options = Options::parse(args)?;
    let fence = fence()?;
    let request = ManagedAttachRequest::new(&fence.session_id, &fence.workspace_id)
        .map_err(|_| CodexConnectionDriverError::new("native_fence_invalid"))?;
    let cwd = std::env::current_dir()
        .map_err(|_| CodexConnectionDriverError::new("native_cwd_unavailable"))?;
    let guidance = crate::primary_checkout::primary_checkout_session_context(
        &cwd,
        crate::primary_checkout::PRIMARY_CHECKOUT_QUERY_TIMEOUT,
    )
    .await;
    let guidance = join_developer_instructions(guidance.as_deref(), ATTACHED_FILES);
    let guidance = (!guidance.is_empty()).then_some(guidance);
    // Every connection waits behind a report, and with them what the person
    // types, an interrupt included. So a report gets one try, and what a Host
    // did not take in time is for the recovery to tell it.
    let mut reporter = ManagedAgentStateReporter::new(&options.runtime, &cwd, ReportWait::OneTry);
    if let Some(root) = std::env::var_os("HMUX_DISCOVERY_ROOT") {
        reporter = reporter.with_discovery_root(root);
    }
    #[cfg(unix)]
    let directory = tempfile::Builder::new()
        .prefix("dure-codex-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| CodexConnectionDriverError::new("native_socket_directory_failed"))?;
    #[cfg(windows)]
    let directory = windows::SocketFolder::create()?;
    #[cfg(unix)]
    let endpoint = directory.path().join("client.sock");
    #[cfg(windows)]
    let endpoint = directory.clients();
    #[cfg(unix)]
    let listener = {
        validate_socket_target(&endpoint)?;
        bind_endpoint(&endpoint)?
    };
    #[cfg(windows)]
    let listener = directory.listen()?;
    let diagnostics = diagnostics::Diagnostics::open(directory.path()).ok();
    let mut server = codex(&options.executable)?;
    server
        .arg("app-server")
        .args(options.server_arguments()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    let (mut server, upstream_address) = {
        let path = directory.path().join("server.sock");
        validate_socket_target(&path)?;
        let server = server
            .arg("--listen")
            .arg(format!("unix://{}", path.display()))
            .spawn()
            .map_err(|_| CodexConnectionDriverError::new("upstream_launch_failed"))?;
        (server, path)
    };
    #[cfg(windows)]
    let (mut server, upstream_address) = directory.start_server(&mut server)?;
    let (tui_arguments, resume_permissions) = options.tui_arguments();
    let result = async {
        let upstream = connect_upstream(&upstream_address, &mut server, MAX_MESSAGE_BYTES).await?;
        let mut tui = codex(&options.executable)?
            .arg("--remote")
            .arg(format!("unix://{}", endpoint.display()))
            .args(&tui_arguments)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| CodexConnectionDriverError::new("native_tui_launch_failed"))?;
        let result = serve(
            listener,
            upstream_address,
            upstream,
            &mut server,
            &mut tui,
            ManagedLifecycle {
                cwd,
                config_read_timeout: CONFIG_READ_TIMEOUT,
                guidance,
                resume_permissions,
                reporter,
                request,
                fence,
                diagnostics,
                projection: Lifecycle::default(),
                recovery: None,
                recovery_changed: Arc::default(),
            },
        )
        .await;
        if tui.try_wait().ok().flatten().is_none() {
            let _ = tui.kill().await;
        }
        let _ = tui.wait().await;
        result
    }
    .await;
    if server.try_wait().ok().flatten().is_none() {
        let _ = server.kill().await;
    }
    let _ = server.wait().await;
    result
}

pub(crate) async fn serve(
    listener: LocalListener,
    upstream_address: UpstreamAddress,
    upstream: Socket,
    server: &mut Child,
    tui: &mut Child,
    lifecycle: ManagedLifecycle,
) -> Result<(), CodexConnectionDriverError> {
    let lifecycle = Arc::new(Mutex::new(lifecycle));
    let mut connections = JoinSet::new();
    let mut first_upstream = Some(upstream);
    let mut connection = 0;
    let result = async {
        loop {
            tokio::select! {
                status = server.wait() => return child_exited(status),
                status = tui.wait() => return tui_exited(status),
                accepted = listener.accept() => {
                    let client = accepted
                        .map_err(|_| CodexConnectionDriverError::new("endpoint_accept_failed"))?;
                    connection += 1;
                    let connection = connection;
                    let upstream = first_upstream.take();
                    let upstream_address = upstream_address.clone();
                    let lifecycle = Arc::clone(&lifecycle);
                    connections.spawn(async move {
                        // A picker handshake must not block the existing TUI.
                        let Some(downstream) = taken_client(client).await else {
                            return Ok(());
                        };
                        let upstream = match upstream {
                            Some(upstream) => upstream,
                            None => open_upstream(&upstream_address).await?,
                        };
                        let result = relay(upstream, downstream, connection, &lifecycle).await;
                        lifecycle.lock().await.projection.disconnected(connection);
                        result
                    });
                }
                finished = connections.join_next(), if !connections.is_empty() => {
                    finished.expect("a connection is present")
                        .map_err(|_| CodexConnectionDriverError::new("native_connection_worker_failed"))??;
                }
            }
        }
    }.await;
    // The provider processes own the lifetime, not a temporary picker socket.
    connections.shutdown().await;
    result
}

fn is_config_read_id(payload: &Value) -> bool {
    payload
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with(CONFIG_READ_ID_PREFIX))
}

/// Codex uses explicit thread instructions in place of its configuration.
/// Only look up the fallback when the client did not supply its own text.
fn thread_config_read(payload: &mut Value, cwd: &Path) -> Option<Value> {
    let params = conversation_thread_params(payload, &["thread/start", "thread/resume"])?;
    match params.get("developerInstructions") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) if text.is_empty() => {}
        _ => return None,
    }
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| cwd.to_str());
    Some(config_read_params(cwd))
}

struct PendingConfigRead<'a> {
    id: String,
    message: Message,
    payload: Value,
    guidance: &'a str,
    resume_permissions: Option<&'a Value>,
    deadline: Instant,
}

impl PendingConfigRead<'_> {
    fn finish(mut self, reply: Option<&Value>) -> Message {
        // An unavailable config leaves Codex in charge of the person's rules.
        let configured = reply
            .filter(|reply| reply.get("error").is_none())
            .and_then(|reply| reply.get("result"))
            .and_then(configured_developer_instructions);
        if let Some(existing) = configured {
            self.payload["params"]["developerInstructions"] =
                join_developer_instructions(existing, self.guidance).into();
        }
        client_message(
            self.message,
            self.payload,
            configured.is_some(),
            self.resume_permissions,
        )
    }
}

fn client_message(
    message: Message,
    mut payload: Value,
    guided: bool,
    resume_permissions: Option<&Value>,
) -> Message {
    let permitted = resume_permissions
        .is_some_and(|permissions| apply_resume_permissions(&mut payload, permissions));
    if !guided && !permitted {
        return message;
    }
    match message {
        Message::Binary(_) => Message::binary(payload.to_string().into_bytes()),
        _ => Message::text(payload.to_string()),
    }
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

pub(crate) async fn relay(
    mut upstream: Socket,
    mut downstream: Socket,
    connection: u64,
    lifecycle: &Mutex<ManagedLifecycle>,
) -> Result<(), CodexConnectionDriverError> {
    let mut downstream_open = true;
    let (recovery_changed, cwd, config_read_timeout, guidance, resume_permissions) = {
        let lifecycle = lifecycle.lock().await;
        (
            Arc::clone(&lifecycle.recovery_changed),
            lifecycle.cwd.clone(),
            lifecycle.config_read_timeout,
            lifecycle.guidance.clone(),
            lifecycle.resume_permissions.clone(),
        )
    };
    let mut config_sequence = 0_u64;
    let mut pending_config: Option<PendingConfigRead<'_>> = None;
    loop {
        // Register before reading the shared deadline so an auxiliary client's
        // report failure cannot leave the selected stream asleep indefinitely.
        let changed = recovery_changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let recover_at = {
            let lifecycle = lifecycle.lock().await;
            lifecycle.recovery_deadline(connection)
        };
        let config_deadline = pending_config.as_ref().map(|pending| pending.deadline);
        tokio::select! {
            () = &mut changed => {}
            // Hold later client requests in order while still draining Codex
            // and servicing recovery on this connection.
            message = downstream.next(), if downstream_open && pending_config.is_none() => {
                let message = match message {
                    Some(Ok(message)) if !message.is_close() => message,
                    _ => {
                        if !lifecycle.lock().await.projection.has_pending_tools(connection) {
                            return Ok(());
                        }
                        // The app-server owns the running call, not its helper
                        // socket. Keep the response stream until work settles.
                        downstream_open = false;
                        continue;
                    }
                };
                let mut message = message;
                if matches!(message, Message::Text(_) | Message::Binary(_)) {
                    let mut payload = message_json(message.clone())?;
                    if payload.get("method").is_some()
                        && (Lifecycle::owns_request_id(&payload) || is_config_read_id(&payload)) {
                        return Err(CodexConnectionDriverError::new("native_request_id_reserved"));
                    }
                    let admitted = matches!(
                        lifecycle.lock().await.client(connection, &payload).await, Ok(true)
                    );
                    if !admitted {
                        // A full pending-request budget or one helper's bad
                        // request must not terminate other clients' live work.
                        let rejection = json!({"id": payload["id"], "error": {
                            "code": -32000, "message": "Dure could not admit this request; it was not forwarded"
                        }});
                        if downstream.send(Message::Text(rejection.to_string().into())).await.is_err() {
                            return Ok(());
                        }
                        continue;
                    }
                    if let Some(guidance) = guidance.as_deref()
                        && let Some(params) = thread_config_read(&mut payload, &cwd)
                    {
                        config_sequence += 1;
                        let id = format!("{CONFIG_READ_ID_PREFIX}{config_sequence}");
                        let request = json!({"id": id, "method": "config/read", "params": params});
                        if upstream.send(Message::text(request.to_string())).await.is_err() {
                            return Ok(());
                        }
                        pending_config = Some(PendingConfigRead {
                            id, message, payload, guidance,
                            resume_permissions: resume_permissions.as_ref(),
                            deadline: Instant::now() + config_read_timeout,
                        });
                        continue;
                    }
                    let guided = guidance.as_deref().is_some_and(|guidance| {
                        inject_thread_developer_guidance(&mut payload, guidance)
                    });
                    message = client_message(message, payload, guided, resume_permissions.as_ref());
                }
                if upstream.send(message).await.is_err() { return Ok(()) }
            }
            message = upstream.next() => {
                let Some(Ok(message)) = message else { return Ok(()) };
                if message.is_close() { return Ok(()) }
                if matches!(message, Message::Text(_) | Message::Binary(_)) {
                    let payload = message_json(message.clone())?;
                    if payload.get("method").is_none() && is_config_read_id(&payload) {
                        if let Some(pending) = pending_config.take_if(|pending| payload["id"] == pending.id)
                            && upstream.send(pending.finish(Some(&payload))).await.is_err()
                        {
                            return Ok(());
                        }
                        // Timed-out reads are private too, even during another lookup.
                        continue;
                    }
                    let private = payload.get("method").is_none() && Lifecycle::owns_request_id(&payload);
                    lifecycle.lock().await.provider(connection, &payload).await?;
                    if private { continue; }
                }
                if downstream_open && downstream.send(message).await.is_err() {
                    downstream_open = false;
                }
                if !downstream_open && !lifecycle.lock().await.projection.has_pending_tools(connection) {
                    return Ok(());
                }
            }
            () = wait_until(config_deadline) => {
                if let Some(pending) = pending_config.take()
                    && upstream.send(pending.finish(None)).await.is_err()
                {
                    return Ok(());
                }
            }
            () = wait_until(recover_at) => {
                let request = {
                    let mut lifecycle = lifecycle.lock().await;
                    lifecycle.recover(connection).await?
                };
                if let Some(request) = request
                    && upstream.send(Message::Text(request.to_string().into())).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

pub(crate) fn tui_exited(
    status: std::io::Result<std::process::ExitStatus>,
) -> Result<(), CodexConnectionDriverError> {
    let status = status.map_err(|_| CodexConnectionDriverError::new("native_tui_wait_failed"))?;
    if status.success() {
        Ok(())
    } else {
        Err(CodexConnectionDriverError::new("native_tui_failed"))
    }
}

impl ManagedLifecycle {
    /// When `connection` recovers what the Host did not take. The selected one
    /// does, and any while only the driver can speak of Codex's question about
    /// hooks: no conversation is selected then.
    pub(crate) fn recovery_deadline(&self, connection: u64) -> Option<Instant> {
        let recovers = self.projection.is_selected_connection(connection)
            || self.projection.unsettled_hook_review(&self.fence).is_some();
        self.recovery
            .as_ref()
            .filter(|_| recovers)
            .map(|recovery| recovery.after)
    }

    /// Tells the Host again what it did not take, or returns the request that
    /// asks Codex where its conversation stands.
    pub(crate) async fn recover(
        &mut self,
        connection: u64,
    ) -> Result<Option<Value>, CodexConnectionDriverError> {
        // Another connection may have been here since this one's deadline.
        if self
            .recovery_deadline(connection)
            .is_none_or(|deadline| deadline > Instant::now())
        {
            return Ok(None);
        }
        let Some(recovery) = &mut self.recovery else {
            return Ok(None);
        };
        recovery.delay = (recovery.delay * 2).min(Duration::from_secs(5));
        recovery.after = Instant::now() + recovery.delay;
        if let Some(report) = self.projection.unsettled_hook_review(&self.fence) {
            self.publish(&json!({"method": "hooks/reconciled"}), report)
                .await?;
            return Ok(None);
        }
        Ok(self.projection.reconciliation_request(connection))
    }

    pub(crate) async fn client(
        &mut self,
        connection: u64,
        payload: &Value,
    ) -> Result<bool, CodexConnectionDriverError> {
        self.projection.client(connection, payload)?;
        let Some(report) = self
            .projection
            .tool_call_report(connection, payload, &self.fence)
        else {
            return Ok(true);
        };
        // Publish pending work before forwarding it. Failure to publish must
        // not start a tool which the Host still considers idle.
        let admitted = self.publish(payload, report).await.unwrap_or(false);
        if !admitted {
            self.projection.reject_unforwarded_tool(connection, payload);
        }
        Ok(admitted)
    }

    pub(crate) async fn provider(
        &mut self,
        connection: u64,
        payload: &Value,
    ) -> Result<(), CodexConnectionDriverError> {
        let report = self.projection.provider(connection, payload, &self.fence)?;
        let recovery_event;
        let evidence = if payload.get("method").is_none() && Lifecycle::owns_request_id(payload) {
            recovery_event = json!({"method": "thread/reconciled", "params": {
                "threadId": payload.pointer("/result/thread/id").and_then(lifecycle::identifier),
                "threadStatus": payload.pointer("/result/thread/status/type").and_then(Value::as_str),
                "requestErrorCode": payload.pointer("/error/code").and_then(Value::as_i64)
            }});
            &recovery_event
        } else {
            payload
        };
        let Some(report) = report else {
            if let Some(diagnostics) = &mut self.diagnostics {
                let _ = diagnostics.record(evidence, None, &self.fence, "ignored");
            }
            return Ok(());
        };
        // The sign-in screen is the person's to answer. A Host that cannot
        // record it must not take Codex, and that screen, down with the driver.
        let sign_in = payload.pointer("/result/requiresOpenaiAuth").is_some();
        match self.publish(evidence, report).await {
            Err(_) if sign_in => Ok(()),
            published => published.map(|_| ()),
        }
    }

    pub(crate) async fn publish(
        &mut self,
        evidence: &Value,
        report: hmux_client::AgentStateReport,
    ) -> Result<bool, CodexConnectionDriverError> {
        for report in self.projection.host_reports(report, &self.fence) {
            if !self.publish_one(evidence, report).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn publish_one(
        &mut self,
        evidence: &Value,
        report: hmux_client::AgentStateReport,
    ) -> Result<bool, CodexConnectionDriverError> {
        let reporter = self.reporter.clone();
        let request = self.request.clone();
        let fence = self.fence.clone();
        let admitted = report.clone();
        // Ordered admission cannot let a delayed old turn overwrite a newer
        // event. No backend request or second app-server participates.
        let (available, outcome) = match tokio::task::spawn_blocking(move || {
            reporter.report_agent_state_for_fence(request, admitted, fence)
        })
        .await
        {
            Ok(Ok(outcome)) => (
                matches!(
                    outcome,
                    AgentStateReportOutcome::Applied | AgentStateReportOutcome::NoOp
                ),
                format!("{outcome:?}"),
            ),
            Ok(Err(error)) => {
                if self.recovery.is_none() {
                    eprintln!(
                        "[codex native lifecycle] report unavailable: {}",
                        error.code()
                    );
                }
                (false, error.code().to_owned())
            }
            Err(_) => (false, "report_worker_unavailable".into()),
        };
        if let Some(diagnostics) = &mut self.diagnostics {
            let _ = diagnostics.record(evidence, Some(&report), &self.fence, &outcome);
        }
        if available {
            self.projection.admitted(&report);
            // A successful identity-only report did not repair runtime state.
            if !report.identity_only && self.recovery.take().is_some() {
                self.recovery_changed.notify_waiters();
            }
        } else if report.conversation_identity.is_none()
            && !self.projection.hook_review_is_unsettled()
        {
            // Do not forward fresh-server readiness when Host input tracking
            // could not be established. No native turn has been submitted yet.
            // A question about hooks is the person's to answer: it must not go
            // down with the driver, and recovery tells the Host about it.
            return Err(CodexConnectionDriverError::new(
                "native_readiness_unavailable",
            ));
        } else if self.recovery.is_none() {
            let delay = Duration::from_secs(1);
            self.recovery = Some(Recovery {
                after: Instant::now() + delay,
                delay,
            });
            self.recovery_changed.notify_waiters();
        }
        Ok(available)
    }
}
