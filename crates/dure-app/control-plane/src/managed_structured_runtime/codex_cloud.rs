//! One local exec client per cloud turn. The binding owns the thread, so a
//! reconnect never depends on CLI history, a local server or a live process.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use crate::provider_credential_profile::{
    ProviderCredentialProfileRegistry, native_provider_state_environment,
};
use dure_app::*;
use dure_app_sqlite::SqliteDomainStore;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, oneshot};
use tokio::time::timeout;

use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1 as CommandError,
    AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::provider_timeline_journal::{ProviderTimelineJournal, digest, now_ms, protocol_error};
use crate::provider_turn_boundary::TurnBoundary;

pub(super) mod catalog;
mod events;
use events::{Event, Failure};

type Journal = ProviderTimelineJournal<SqliteDomainStore>;
type Acknowledgment = oneshot::Sender<Result<Value, CommandError>>;

pub(super) fn valid_environment(id: &str) -> bool {
    let valid = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    let (scope, config) = id.split_once('~').map_or((None, id), |(s, c)| (Some(s), c));
    id.len() <= 256
        && scope.is_none_or(valid)
        && config != "asenvcfg_base"
        && config.strip_prefix("asenvcfg_").is_some_and(valid)
}

pub(super) fn diagnostic(code: &str) -> Option<&'static str> {
    match code {
        "cloud_cli_missing" => Some("Install Codex CLI 0.179.0 or later to run on Codex Cloud."),
        "cloud_cli_old" => Some("Update Codex CLI to 0.179.0 or later to run on Codex Cloud."),
        _ => None,
    }
}

pub(super) async fn check(program: &Path) -> Result<(), CommandError> {
    let version = timeout(
        Duration::from_secs(5),
        Command::new(program)
            .arg("--version")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .filter(|out| out.status.success())
    .ok_or_else(|| {
        CommandError::new(
            "cloud_cli_missing",
            diagnostic("cloud_cli_missing").unwrap(),
        )
    })?;
    let output = String::from_utf8_lossy(&version.stdout);
    let raw = output.trim().strip_prefix("codex-cli ").unwrap_or_default();
    let parts: Option<Vec<u32>> = raw
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|v| v.parse().ok())
        .collect();
    if !parts.is_some_and(|v| {
        v.len() == 3
            && (v.as_slice() > &[0, 179, 0][..] || (v == [0, 179, 0] && !raw.contains('-')))
    }) {
        return Err(CommandError::new(
            "cloud_cli_old",
            diagnostic("cloud_cli_old").unwrap(),
        ));
    }
    Ok(())
}

struct Running {
    turn: AgentTimelineActiveTurnV1,
    child: Child,
    interrupted: bool,
}

pub(super) struct CodexCloud {
    program: PathBuf,
    cwd: PathBuf,
    profiles: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    environment_id: Option<String>,
    first_message: AgentClientMessageIdV1,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    active: Arc<Mutex<Option<Running>>>,
}

impl CodexCloud {
    pub(super) fn new(
        program: PathBuf,
        cwd: PathBuf,
        profiles: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
        environment_id: Option<String>,
        first_message: AgentClientMessageIdV1,
        service: Arc<AgentConversationService<SqliteDomainStore>>,
    ) -> Self {
        Self {
            program,
            cwd,
            profiles,
            environment_id,
            first_message,
            service,
            active: Arc::default(),
        }
    }

    async fn command(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Command, CommandError> {
        // Recheck the exact generation at every exec, without running local
        // profile setup or installing the desktop's hooks in this login. A
        // turn is the Agent's own, so a forgotten account keeps serving it.
        let login = self
            .profiles
            .resolve_bound(&binding.provider_id, &binding.execution_profile)
            .await
            .and_then(|profile| {
                native_provider_state_environment(&binding.provider_id, profile.as_ref())
            })
            .map_err(|error| {
                CommandError::new(
                    error.code(),
                    "This agent needs its original Codex login. Sign back in to continue.",
                )
            })?;
        let mut command = Command::new(&self.program);
        command.current_dir(&self.cwd).envs(login.values());
        for key in login.removals() {
            command.env_remove(key);
        }
        command.args(["exec", "--cloud", "--json"]);
        match &binding.provider_conversation_ref {
            Some(id) if dure_provider_adapter::exact_uuid_identity(id) => {
                command.args(["resume", id]);
            }
            None if self.first_message == intent.client_message_id => {
                if let Some(id) = &self.environment_id {
                    command.args(["--env", id]);
                }
            }
            _ => return Err(Failure::lost_thread().error),
        }
        command
            .arg("-")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        check(&self.program).await?;
        Ok(command)
    }

    async fn start(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Value, CommandError> {
        let mut slot = self.active.lock().await;
        if slot.is_some() {
            return Err(protocol_error("A cloud turn is already running."));
        }
        let journal = Journal::new(self.service.clone(), binding).await?;
        let turn = AgentTimelineActiveTurnV1 {
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
        };
        let mut command = match self.command(binding, intent).await {
            Err(error) if error.code.starts_with("cloud_") => {
                // No exec stream will report a missing thread or unusable CLI.
                let failure = Failure {
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    error,
                };
                // Preserve the refusal even if recording it fails, as finish does.
                let _ = failure.record(&journal, &turn).await;
                return Err(failure.error);
            }
            command => command?,
        };
        let mut child = command
            .spawn()
            .map_err(|_| protocol_error("Could not launch Codex CLI."))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| protocol_error("No Codex input pipe."))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol_error("No Codex output pipe."))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| protocol_error("No Codex diagnostics pipe."))?;
        *slot = Some(Running {
            turn: turn.clone(),
            child,
            interrupted: false,
        });
        drop(slot);
        let active = self.active.clone();
        let input = intent.input.clone();
        let (ack, receipt) = oneshot::channel();
        let mut stream = Turn {
            turn,
            journal,
            thread: binding.provider_conversation_ref.clone(),
            ack: Some(ack),
        };
        tokio::spawn(async move {
            let diagnostics = tokio::spawn(async move {
                let mut errors = Vec::new();
                let mut reader = BufReader::new(stderr);
                let _ = (&mut reader).take(8192).read_to_end(&mut errors).await;
                let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                errors
            });
            let write = tokio::spawn(async move { stdin.write_all(input.as_bytes()).await });
            let result = stream.read(stdout).await;
            let Some(mut running) = active.lock().await.take() else {
                return;
            };
            let status = match timeout(Duration::from_secs(3), running.child.wait()).await {
                Ok(Ok(status)) => format!("Codex CLI ended with {status}."),
                Ok(Err(_)) => "The exit status of Codex CLI is unavailable.".into(),
                Err(_) => {
                    let _ = running.child.kill().await;
                    "Codex CLI did not exit after its output ended.".into()
                }
            };
            write.abort();
            let errors = diagnostics.await.unwrap_or_default();
            let end = match result {
                Ok(end) => end,
                // Internal store errors can contain paths. Only the adapter's
                // own diagnostics are safe to put in a conversation.
                Err(error)
                    if stream.ack.is_none()
                        && !matches!(
                            error.code.as_str(),
                            "provider_protocol_invalid" | "cloud_not_resumable"
                        ) =>
                {
                    End::Unrecorded
                }
                Err(error) => End::Disconnected(Some(Failure {
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    error,
                })),
            };
            let _ = stream
                .finish(end, running.interrupted, &errors, &status)
                .await;
        });
        receipt
            .await
            .map_err(|_| protocol_error("Codex Cloud did not confirm the turn."))?
    }

    pub(super) async fn interrupt(
        &self,
        request: Option<&AgentInterruptTurnRequestV1>,
    ) -> Result<(), CommandError> {
        let mut slot = self.active.lock().await;
        let Some(running) = slot.as_mut() else {
            return if request.is_none() {
                Ok(())
            } else {
                Err(protocol_error("No active cloud turn."))
            };
        };
        if request.is_some_and(|r| {
            r.turn_id != running.turn.turn_id
                || r.client_message_id != running.turn.client_message_id
        }) {
            return Err(protocol_error("The active cloud turn changed."));
        }
        if !running.interrupted {
            let pid = running
                .child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .ok_or_else(|| protocol_error("Codex CLI has exited."))?;
            // SAFETY: the slot owns this unreaped child and excludes wait until
            // the signal is sent. Never signal a process discovered by name.
            if unsafe { libc::kill(pid, libc::SIGINT) } != 0 {
                return Err(protocol_error("Codex CLI did not receive the interrupt."));
            }
            running.interrupted = true;
        }
        Ok(())
    }
}

enum End {
    Completed,
    Failed(Failure),
    Disconnected(Option<Failure>),
    /// Dure stopped reading: it could not record what a started turn said.
    Unrecorded,
}

struct Turn {
    journal: Journal,
    turn: AgentTimelineActiveTurnV1,
    thread: Option<String>,
    ack: Option<Acknowledgment>,
}

async fn append<const N: usize>(
    journal: &Journal,
    turn: &AgentTimelineActiveTurnV1,
    bodies: [AgentTimelineItemBodyV1; N],
) -> Result<(), CommandError> {
    let sequence = journal.sequence().await;
    let mut items = Vec::with_capacity(N);
    for (index, body) in bodies.into_iter().enumerate() {
        let key = format!("cloud-{}-{sequence}-{index}", turn.turn_id);
        items.push(AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(digest(&key))
                .map_err(|_| protocol_error("Invalid cloud item ID."))?,
            turn_id: Some(turn.turn_id.clone()),
            client_message_id: Some(turn.client_message_id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: now_ms()?,
        });
    }
    journal.append_once(items).await
}

/// Only this turn's exec session ended. Release the local turn and keep the
/// binding ready for an explicit resume in the same commit.
pub(super) async fn lost_client(
    journal: &Journal,
    turn: &AgentTimelineActiveTurnV1,
    cause: &str,
    resumable: bool,
) -> Result<(), CommandError> {
    let lost = CodexCloudContactLostV1::new(cause, resumable);
    let detail = serde_json::to_string(&lost)
        .map_err(|_| protocol_error("Could not record the lost cloud client."))?;
    append(
        journal,
        turn,
        [
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(detail),
            },
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionReady,
                detail: None,
            },
        ],
    )
    .await
}

impl Failure {
    async fn record(
        &self,
        journal: &Journal,
        turn: &AgentTimelineActiveTurnV1,
    ) -> Result<(), CommandError> {
        let boundary = TurnBoundary::Failed(self.reason).body();
        let code = match self.error.code.as_str() {
            // Local providers use the bare limit codes for their own words.
            "usage_limit" => "cloud_usage_limit",
            "rate_limit" => "cloud_rate_limit",
            code if code.starts_with("cloud_") => code,
            // Internal errors before acknowledgment can carry private paths.
            _ => return append(journal, turn, [boundary]).await,
        };
        append(
            journal,
            turn,
            [
                AgentTimelineItemBodyV1::Error {
                    code: code.into(),
                    message: self.error.detail.clone(),
                },
                boundary,
            ],
        )
        .await
    }
}

impl Turn {
    async fn append<const N: usize>(
        &self,
        bodies: [AgentTimelineItemBodyV1; N],
    ) -> Result<(), CommandError> {
        append(&self.journal, &self.turn, bodies).await
    }

    async fn lost_client(&self, reason: &str) -> Result<(), CommandError> {
        lost_client(&self.journal, &self.turn, reason, self.thread.is_some()).await
    }

    async fn finish(
        &mut self,
        end: End,
        interrupted: bool,
        stderr: &[u8],
        status: &str,
    ) -> Result<(), CommandError> {
        let diagnostic = || Failure::from_message(&String::from_utf8_lossy(stderr));
        let failure = match end {
            End::Completed => return self.append([TurnBoundary::Completed.body()]).await,
            _ if interrupted => return self.append([TurnBoundary::Canceled.body()]).await,
            End::Failed(failure) => failure,
            End::Unrecorded => {
                let reason = "Dure could not record the output of Codex CLI.";
                return self.lost_client(reason).await;
            }
            End::Disconnected(error) if self.ack.is_some() => error.unwrap_or_else(diagnostic),
            End::Disconnected(error) => {
                let reason = error.or_else(|| diagnostic().classified()).map_or_else(
                    || status.to_owned(),
                    |f| format!("Codex CLI reported {}: {}", f.error.code, f.error.detail),
                );
                return self.lost_client(&reason).await;
            }
        };
        let result = failure.record(&self.journal, &self.turn).await;
        if let Some(ack) = self.ack.take() {
            let _ = ack.send(Err(failure.error));
        }
        result
    }

    async fn message(&self, markdown: String) -> Result<(), CommandError> {
        self.append([AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown,
        }])
        .await
    }

    async fn read(&mut self, stdout: tokio::process::ChildStdout) -> Result<End, CommandError> {
        let mut reported = None;
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines
            .next_line()
            .await
            .map_err(|_| protocol_error("Codex output was interrupted."))?
        {
            let value: Value = serde_json::from_str(&line)
                .map_err(|_| protocol_error("Invalid Codex JSON event."))?;
            let event = events::event(&value);
            if !matches!(event, Some(Event::Failed(_) | Event::Error(_))) {
                for link in events::links(&value) {
                    self.message(link).await?;
                }
            }
            match event {
                Some(Event::Thread(None)) => return Err(Failure::lost_thread().error),
                Some(Event::Thread(Some(id))) => match self.thread.as_deref() {
                    None => {
                        self.journal
                            .commit(vec![
                                AgentTimelineMutationV1::EstablishProviderConversation {
                                    provider_conversation_ref: id.into(),
                                    established_at_ms: now_ms()?,
                                },
                            ])
                            .await?;
                        self.thread = Some(id.into());
                    }
                    Some(expected) if expected != id => {
                        return Err(Failure::lost_thread().error);
                    }
                    _ => {}
                },
                Some(Event::Started) => {
                    if self.thread.is_none() {
                        return Err(Failure::lost_thread().error);
                    }
                    // The store already appended TurnStarted with the user input.
                    // Only the provider acknowledgment remains outstanding.
                    if let Some(ack) = self.ack.take() {
                        let _ = ack.send(Ok(json!({"started":true})));
                    }
                }
                Some(Event::Commentary(text)) => {
                    self.append([AgentTimelineItemBodyV1::Reasoning { text: text.into() }])
                        .await?
                }
                Some(Event::Answer(text)) => self.message(text.into()).await?,
                Some(Event::Completed) if self.ack.is_none() => return Ok(End::Completed),
                Some(Event::Error(failure)) if self.ack.is_none() => {
                    // A reconnect can still bring an answer or a definitive failure.
                    reported = failure.classified().or(reported);
                }
                Some(Event::Failed(failure) | Event::Error(failure)) => {
                    return Ok(End::Failed(if failure.error.code == "cloud_turn_failed" {
                        reported.unwrap_or(failure)
                    } else {
                        failure
                    }));
                }
                _ => {}
            }
        }
        Ok(End::Disconnected(reported))
    }
}

impl AgentProviderCommands for CodexCloud {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.start(binding, intent))
    }

    fn stop_client(&self) -> AgentProviderCommandFuture<'_> {
        Box::pin(async move {
            self.interrupt(None).await?;
            Ok(Value::Null)
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentPendingAnswerIntentV1,
        _: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Err(protocol_error("Open Codex to answer a cloud approval.")) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.interrupt(Some(request)).await?;
            Ok(json!({"interruptRequested":true}))
        })
    }
}

#[cfg(test)]
mod tests;
