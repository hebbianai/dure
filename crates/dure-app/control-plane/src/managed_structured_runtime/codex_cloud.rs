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
    Admission, AgentConversationService, AgentProviderCommandErrorV1 as CommandError,
    AgentProviderCommandFuture, AgentProviderCommands, ReservedInput,
};
use crate::provider_timeline_journal::{ProviderTimelineJournal, digest, now_ms, protocol_error};
use crate::provider_turn_boundary::TurnBoundary;

pub(super) mod catalog;
mod events;
mod result;
use super::cloud::{self, valid_environment};
use dure_source_control::forge::Forge;
use events::{Event, Failure};

// Allow a cold resume to start without letting a silent client hold the queue indefinitely.
const QUEUED_START_TIMEOUT: Duration = Duration::from_secs(10 * 60);
// How long Codex may take to say its version. The first start through Node on
// Windows took 8 seconds on a busy computer, and a later one a tenth of one.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);
// How long the client of the turn before may still deliver its last answer. A
// slow network or a busy computer needs more than a moment, and what it did not
// deliver is missing from the conversation.
const LAST_ANSWER_GRACE: Duration = Duration::from_secs(2);
// How much longer it may bring that turn's branch into the project.
const RESULT_GRACE: Duration = Duration::from_secs(20);

type Journal = ProviderTimelineJournal<SqliteDomainStore>;
type Acknowledgment = oneshot::Sender<Result<Value, CommandError>>;

pub(super) fn diagnostic(code: &str) -> Option<&'static str> {
    match code {
        "cloud_cli_missing" => Some("Install Codex CLI 0.179.0 or later to run on Codex Cloud."),
        "cloud_cli_old" => Some("Update Codex CLI to 0.179.0 or later to run on Codex Cloud."),
        _ => None,
    }
}

/// Starts `program` with the PATH a new program gets now.
fn cli(program: &Path) -> Result<Command, CommandError> {
    let path = hebbian_bounded_process::person_launch::search_path();
    let mut command = dure_provider_adapter::program_files::command(program, path.as_deref())
        .map_err(|_| missing())?;
    command.envs(hebbian_bounded_process::person_launch::path_override());
    Ok(command.into())
}

fn missing() -> CommandError {
    CommandError::new(
        "cloud_cli_missing",
        diagnostic("cloud_cli_missing").unwrap(),
    )
}

pub(super) async fn check(program: &Path) -> Result<(), CommandError> {
    let version = timeout(
        VERSION_TIMEOUT,
        cli(program)?.arg("--version").kill_on_drop(true).output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .filter(|out| out.status.success())
    .ok_or_else(missing)?;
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
    awaiting_start: bool,
    /// The turn is over, and its branch is on the way into the project.
    bringing: bool,
    /// Somebody waits for this client to end: it stops bringing the branch.
    hurried: bool,
    drained: Option<oneshot::Receiver<()>>,
    journal: Arc<Journal>,
}

#[derive(Default)]
struct Clients {
    running: Option<Running>,
    probe: Option<Running>,
    checked: Option<(std::time::SystemTime, u64)>,
    /// Every message so far, while Codex surely has none of them: the next one
    /// may begin the thread. Not known after a restart.
    unsent: Option<Vec<String>>,
}

impl Clients {
    fn client(&mut self, turn: &AgentTimelineActiveTurnV1) -> Option<&mut Running> {
        self.probe
            .iter_mut()
            .chain(self.running.iter_mut())
            .find(|client| client.turn == *turn)
    }

    fn take(&mut self, turn: &AgentTimelineActiveTurnV1) -> Option<Running> {
        self.probe
            .take_if(|probe| probe.turn == *turn)
            .or_else(|| self.running.take_if(|running| running.turn == *turn))
    }
}

pub(super) struct CodexCloud {
    program: PathBuf,
    cwd: PathBuf,
    profiles: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    environment_id: Option<String>,
    first_message: AgentClientMessageIdV1,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    forge: Forge,
    active: Arc<Mutex<Clients>>,
    admission: Arc<Admission>,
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
            forge: Forge::on_path(),
            active: Arc::default(),
            admission: Arc::default(),
        }
    }

    async fn command(
        &self,
        binding: &AgentInteractionBindingV1,
        begins: bool,
        clients: &mut Clients,
    ) -> Result<Command, CommandError> {
        // Recheck the exact generation at every exec, without running local
        // profile setup or installing the desktop's hooks in this login. A
        // turn is the Agent's own, so a forgotten account keeps serving it.
        let login = self
            .profiles
            .resolve_bound_to_start(&binding.provider_id, &binding.execution_profile)
            .await
            .and_then(|profile| {
                native_provider_state_environment(&binding.provider_id, profile.as_ref())
                    .map_err(Into::into)
            })
            .map_err(|failure| {
                CommandError::new(
                    failure.error.code(),
                    failure.changeable_by_others().unwrap_or(
                        "This agent needs its original Codex login. Sign back in to continue.",
                    ),
                )
            })?;
        let mut command = cli(&self.program)?;
        command.current_dir(&self.cwd).envs(login.values());
        for key in login.removals() {
            command.env_remove(key);
        }
        command.args(["exec", "--cloud", "--json"]);
        match &binding.provider_conversation_ref {
            Some(id) if dure_provider_adapter::exact_uuid_identity(id) => {
                command.args(["resume", id]);
            }
            None if begins => {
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
        // One exec per retry. Recheck the version if the CLI changes or
        // disappears between attempts, preserving its specific diagnostic.
        let version = std::fs::metadata(&self.program)
            .ok()
            .and_then(|file| Some((file.modified().ok()?, file.len())));
        if version.is_none() || version != clients.checked {
            check(&self.program).await?;
            clients.checked = version;
        }
        Ok(command)
    }

    async fn start(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Value, CommandError> {
        self.launch(binding, intent, None).await
    }

    async fn launch(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
        reservation: Option<(ReservedInput, oneshot::Receiver<()>)>,
    ) -> Result<Value, CommandError> {
        let (source, committed) = reservation.unzip();
        let mut slot = self.active.lock().await;
        let probing = slot.running.is_some();
        if slot.probe.is_some() || (probing && committed.is_none()) {
            return Err(protocol_error("A cloud turn is already running."));
        }
        let journal = match &slot.running {
            Some(old) => old.journal.clone(),
            None => Arc::new(Journal::new(self.service.clone(), binding).await?),
        };
        let turn = AgentTimelineActiveTurnV1 {
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
        };
        let begins = binding.provider_conversation_ref.is_none()
            && (slot.unsent.is_some() || self.first_message == intent.client_message_id);
        // The task is in what Codex never got, not always in what follows it.
        let mut inputs = slot.unsent.take().unwrap_or_default();
        inputs.retain(|input| *input != intent.input);
        inputs.push(intent.input.clone());
        let command = self.command(binding, begins, &mut slot).await;
        if begins && command.is_err() {
            slot.unsent = Some(inputs.clone());
        }
        let mut command = match command {
            Err(error) if committed.is_none() && error.code.starts_with("cloud_") => {
                // No exec stream will report a missing thread or unusable CLI.
                let failure = Failure {
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    error,
                };
                // Preserve the refusal even if recording it fails, as finish does.
                let _ = failure.record(&journal, &turn).await;
                return Err(match begins {
                    true => failure.error.never_sent(),
                    false => failure.error,
                });
            }
            command => command?,
        };
        let branch = cloud::result_branch(binding);
        // The thread remembers what its first message says for every later one.
        let (input, added) = if binding.provider_conversation_ref.is_none() {
            let repository =
                cloud::repository::read(&self.cwd, &self.forge, cloud::repository::Purpose::Launch)
                    .await;
            let home = self.profiles.dure_home();
            let allowed = repository.name.as_ref().is_some_and(|name| {
                repository.seen_by != AgentCloudRepositoryV1::Private
                    && dure_provider_profile::cloud_push_allowed(home, name, repository.seen_by)
            });
            let asked = cloud::push_request::push_request(
                &branch,
                &repository,
                allowed,
                &binding.provider_id,
            );
            let request = result::request(&branch, &asked);
            (
                format!("{}\n\n{request}", inputs.join("\n\n")),
                Some(asked.added),
            )
        } else {
            (intent.input.clone(), None)
        };
        #[cfg(unix)]
        let started = command.spawn();
        #[cfg(windows)]
        let started = hebbian_bounded_process::console_interrupt::spawn_receiving_ctrl_c(|flags| {
            command.creation_flags(flags).spawn()
        });
        let mut child = match started {
            Ok(child) => child,
            Err(_) => {
                if begins {
                    slot.unsent = Some(inputs);
                }
                return Err(protocol_error("Could not launch Codex CLI."));
            }
        };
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
        let (finished, drained) = oneshot::channel();
        let client = Some(Running {
            turn: turn.clone(),
            child,
            interrupted: false,
            awaiting_start: committed.is_some(),
            bringing: false,
            hurried: false,
            drained: Some(drained),
            journal: journal.clone(),
        });
        if probing {
            slot.probe = client;
        } else {
            slot.running = client;
        }
        drop(slot);
        let active = self.active.clone();
        let (ack, receipt) = oneshot::channel();
        let mut stream = Turn {
            turn,
            journal,
            thread: binding.provider_conversation_ref.clone(),
            ack: Some(ack),
            active: active.clone(),
            admission: self.admission.clone(),
            committed,
            begins,
            never_sent: false,
            cwd: self.cwd.clone(),
            branch,
            added,
            pushed: None,
            unpushed: false,
            forge: self.forge.clone(),
        };
        tokio::spawn(async move {
            let _finished = finished;
            let activity = stream.admission.clone();
            let id = stream.turn.clone();
            let diagnostics = tokio::spawn(async move {
                let mut errors = events::Diagnostics::default();
                let mut stderr = stderr;
                let mut buf = [0; 4096];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    activity.output(&id);
                    errors.push(&buf[..n]);
                }
                errors
            });
            let write = tokio::spawn(async move { stdin.write_all(input.as_bytes()).await });
            let result = stream.read(stdout, source).await;
            let mut clients = active.lock().await;
            let Some(mut running) = clients.take(&stream.turn) else {
                return; // A confirmed resume already closed this client.
            };
            stream.admission.ended(&stream.turn);
            if matches!(&result, Err(e) if e.code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE) {
                let _ = running.child.start_kill();
            }
            // Codex emits thread.started before submitting the prompt (#4577).
            // Only a natural nonzero exit before that event proves non-delivery
            // here. Exit zero, a signal or a known thread leaves it unproven.
            let silent = matches!(result, Ok(End::Disconnected(None)))
                && stream.thread.is_none()
                && !running.interrupted;
            let status = match timeout(Duration::from_secs(3), running.child.wait()).await {
                Ok(Ok(status)) if silent && status.code().is_some_and(|code| code != 0) => {
                    clients.unsent = Some(inputs);
                    stream.never_sent = begins;
                    format!("Codex CLI ended with {status}.")
                }
                Ok(Ok(status)) => format!("Codex CLI ended with {status}."),
                Ok(Err(_)) => "The exit status of Codex CLI is unavailable.".into(),
                Err(_) => {
                    let _ = running.child.kill().await;
                    "Codex CLI did not exit after its output ended.".into()
                }
            };
            write.abort();
            let errors = timeout(Duration::from_secs(1), diagnostics)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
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
            let _ = stream.finish(end, &running, &errors, &status).await;
        });
        let mut result = receipt.await.map_err(|_| unconfirmed())?;
        if let Err(error) = &mut result
            && error.code == "cloud_task_limit"
        {
            let (_, message) = self
                .profiles
                .cloud_task_advice(&binding.provider_id, &binding.execution_profile)
                .await;
            error.detail = message;
        }
        result
    }

    pub(super) async fn interrupt(
        &self,
        request: Option<&AgentInterruptTurnRequestV1>,
    ) -> Result<(), CommandError> {
        let mut slot = self.active.lock().await;
        if let Some(request) = request
            && slot.running.as_ref().is_none_or(|running| {
                request.turn_id != running.turn.turn_id
                    || request.client_message_id != running.turn.client_message_id
            })
        {
            return Err(protocol_error("The active cloud turn changed."));
        }
        if let Some(probe) = slot.probe.as_mut() {
            probe.interrupted = true;
            let _ = probe.child.start_kill();
        }
        let Some(running) = slot.running.as_mut() else {
            return Ok(());
        };
        if running.awaiting_start {
            running.interrupted = true;
            let _ = running.child.start_kill();
            return Ok(());
        }
        if !running.interrupted {
            let pid = running
                .child
                .id()
                .ok_or_else(|| protocol_error("Codex CLI has exited."))?;
            // The slot owns this unreaped child and excludes wait until the
            // signal is sent. Never signal a process discovered by name.
            // A client that has ended takes no Ctrl+C on Windows. Its turn goes
            // on until the branch is here, and that is stopped as well.
            if !send_ctrl_c(pid).await && !matches!(running.child.try_wait(), Ok(Some(_))) {
                return Err(protocol_error("Codex CLI did not receive the interrupt."));
            }
            running.interrupted = true;
        }
        Ok(())
    }
}

/// Asks the client to cancel its turn, which it answers with the turn's end.
/// `process` is a child whose end nobody has read yet.
#[cfg(unix)]
async fn send_ctrl_c(process: u32) -> bool {
    let Ok(process) = i32::try_from(process) else {
        return false;
    };
    // SAFETY: the ID stays this child's own until its end is read.
    unsafe { libc::kill(process, libc::SIGINT) == 0 }
}

#[cfg(windows)]
async fn send_ctrl_c(process: u32) -> bool {
    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    let mut sender = Command::new(program);
    #[cfg(not(test))]
    sender.args([crate::SEND_CTRL_C, &process.to_string()]);
    #[cfg(test)]
    tests::send_ctrl_c_with(&mut sender, process);
    hebbian_bounded_process::console_interrupt::sends_ctrl_c(sender.as_std_mut());
    sender
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    matches!(
        timeout(Duration::from_secs(10), sender.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

fn unconfirmed() -> CommandError {
    CommandError::new(
        AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
        "Codex Cloud did not confirm the turn.",
    )
}

enum End {
    Completed,
    Failed(Failure),
    Disconnected(Option<Failure>),
    /// Dure stopped reading: it could not record what a started turn said.
    Unrecorded,
}

type Output = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

struct Turn {
    journal: Arc<Journal>,
    active: Arc<Mutex<Clients>>,
    admission: Arc<Admission>,
    committed: Option<oneshot::Receiver<()>>,
    /// This message begins the thread.
    begins: bool,
    /// Codex surely has nothing of the message that would begin the thread.
    never_sent: bool,
    turn: AgentTimelineActiveTurnV1,
    thread: Option<String>,
    ack: Option<Acknowledgment>,
    cwd: PathBuf,
    /// Where the agent was asked to push its changes.
    branch: String,
    /// What Dure added to this message, until the conversation says so.
    added: Option<AgentCloudPushRequestV1>,
    /// The commit its answer says that it pushed there.
    pushed: Option<String>,
    /// Whether its last answer says that it left changes in the cloud.
    unpushed: bool,
    forge: Forge,
}

async fn append(
    journal: &Journal,
    turn: &AgentTimelineActiveTurnV1,
    bodies: impl IntoIterator<Item = AgentTimelineItemBodyV1>,
) -> Result<(), CommandError> {
    let sequence = journal.sequence().await;
    let mut items = Vec::new();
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

/// Ends the turn that a stopped backend left running. Codex says nothing more
/// after an answer that names its pushed commit, so that turn had finished: it
/// was only stopped before its branch was in the project.
pub(super) async fn close_interrupted(
    journal: &Journal,
    binding: &AgentInteractionBindingV1,
    turn: &AgentTimelineActiveTurnV1,
    input: Option<AgentTimelineItemBodyV1>,
    cause: &str,
    follow: bool,
) -> Result<(), CommandError> {
    let branch = cloud::result_branch(binding);
    let snapshot = journal.existing_rows().await?;
    let mut answers = snapshot
        .rows
        .iter()
        .filter(|row| row.item.turn_id.as_ref() == Some(&turn.turn_id))
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => Some((row.cursor.sequence, markdown)),
            _ => None,
        });
    let pushed = answers
        .clone()
        .filter_map(|(sequence, text)| Some((sequence, result::named_commit(text, &branch)?)))
        .max_by_key(|(sequence, _)| *sequence);
    let Some((_, commit)) = pushed else {
        let resumable = binding.provider_conversation_ref.is_some();
        let follow = if follow && input.is_none() && asks_for_lost_answer(turn) {
            // A question only asks for the answer. Once it is recorded, a
            // restart before turn.completed must not ask for a second copy.
            // The provider's links are also stored as assistant messages.
            if answers.any(|(_, text)| !(text.starts_with("<https://") && text.ends_with('>'))) {
                return append(journal, turn, [TurnBoundary::Completed.body()]).await;
            }
            let now = now_ms()?;
            CodexCloudContactLostV1::answer_deadline(
                &binding.provider_id,
                &snapshot.rows,
                turn.client_message_id.as_str(),
            )
            .is_some_and(|until| now < until)
        } else {
            follow
        };
        return lost_client(journal, turn, input, cause, resumable, follow).await;
    };
    let told = snapshot.rows.iter().any(|row| {
        row.item.turn_id.as_ref() == Some(&turn.turn_id)
            && AgentCloudResultV1::read(&row.item.body).is_some()
    });
    let result = (!told).then(|| {
        AgentCloudResultV1 {
            branch: branch.clone(),
            commit: commit.to_owned(),
            state: AgentCloudResultStateV1::NotFetched,
            address_warning: None,
        }
        .into_body()
    });
    let end = result.into_iter().chain([TurnBoundary::Completed.body()]);
    append(journal, turn, input.into_iter().chain(end)).await
}

/// Whether `turn` is Dure's own question for the answer of a turn it lost.
fn asks_for_lost_answer(turn: &AgentTimelineActiveTurnV1) -> bool {
    let id = turn.client_message_id.as_str();
    id.starts_with(CODEX_CLOUD_ANSWER_INPUT_PREFIX)
}

/// Only this turn's exec session ended. Release the local turn and keep the
/// binding ready for an explicit resume in the same commit.
pub(super) async fn lost_client(
    journal: &Journal,
    turn: &AgentTimelineActiveTurnV1,
    input: Option<AgentTimelineItemBodyV1>,
    cause: &str,
    resumable: bool,
    follow: bool,
) -> Result<(), CommandError> {
    // Without an answer to its input nobody knows whether the cloud took it.
    let follow = follow && resumable && input.is_none();
    let lost = if follow {
        CodexCloudContactLostV1::followed(cause)
    } else {
        CodexCloudContactLostV1::new(cause, resumable)
    };
    let detail = serde_json::to_string(&lost)
        .map_err(|_| protocol_error("Could not record the lost cloud client."))?;
    append(
        journal,
        turn,
        input.into_iter().chain([
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(detail),
            },
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionReady,
                detail: None,
            },
        ]),
    )
    .await
}

impl Failure {
    async fn record(
        &self,
        journal: &Journal,
        turn: &AgentTimelineActiveTurnV1,
    ) -> Result<(), CommandError> {
        append(journal, turn, self.rows()).await
    }

    fn rows(&self) -> Vec<AgentTimelineItemBodyV1> {
        let boundary = TurnBoundary::Failed(self.reason).body();
        let code = match cloud::named(&self.error.code) {
            code if code.starts_with("cloud_") => code,
            // Internal errors before acknowledgment can carry private paths.
            _ => return vec![boundary],
        };
        vec![
            AgentTimelineItemBodyV1::Error {
                code: code.into(),
                message: self.error.detail.clone(),
            },
            boundary,
        ]
    }
}

impl Turn {
    async fn append<const N: usize>(
        &self,
        bodies: [AgentTimelineItemBodyV1; N],
    ) -> Result<(), CommandError> {
        append(&self.journal, &self.turn, bodies).await
    }

    async fn say_added(&mut self) -> Result<(), CommandError> {
        match self.added.take() {
            Some(added) => self.append([added.into_body()]).await,
            None => Ok(()),
        }
    }

    /// Dure's question for a lost answer, refused before it began, waits for
    /// the network and for a rate limit as it does for a busy thread. A
    /// failure without a reason of its own is here one to connect: any other
    /// may follow the submission, and is unconfirmed.
    fn or_wait(&self, failure: Failure) -> Failure {
        let waits = matches!(
            failure.error.code.as_str(),
            "cloud_turn_failed" | "rate_limit"
        );
        if waits && self.ack.is_some() && asks_for_lost_answer(&self.turn) {
            Failure::busy()
        } else {
            failure
        }
    }

    async fn lost_client(&self, client: &Running, reason: &str) -> Result<(), CommandError> {
        lost_client(
            &self.journal,
            &self.turn,
            None,
            reason,
            self.thread.is_some(),
            // Only backend restart can renew a question. Never follow a
            // client Dure hurried for the next message, which starts now.
            !client.hurried && !asks_for_lost_answer(&self.turn),
        )
        .await
    }

    async fn finish(
        &mut self,
        end: End,
        client: &Running,
        stderr: &events::Diagnostics,
        status: &str,
    ) -> Result<(), CommandError> {
        let interrupted = client.interrupted;
        let before_start = self.committed.is_some() && self.thread.is_some();
        let diagnostic = || {
            // The diagnostic explains the limit. Only the existing exit and
            // stream evidence above can prove the task was never submitted.
            if self.begins && self.thread.is_none() && self.ack.is_some() && stderr.task_limit() {
                Failure {
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    error: CommandError::new("cloud_task_limit", cloud::TASK_LIMIT),
                }
            } else {
                stderr.failure(before_start, self.never_sent)
            }
        };
        // A dropped stream, a Stop, or malformed output cannot prove
        // rejection. Never turn an ambiguous submission into a retry.
        let unknown = match &end {
            End::Disconnected(None) => match diagnostic().error.code.as_str() {
                "cloud_task_limit" => !self.never_sent,
                "cloud_turn_failed" => stderr.is_ambiguous(),
                _ => false,
            },
            End::Disconnected(Some(failure)) => failure.error.code == "provider_protocol_invalid",
            _ => false,
        };
        if (interrupted || unknown) && self.committed.is_some() {
            if let Some(ack) = self.ack.take() {
                let _ = ack.send(Err(unconfirmed()));
            }
            return Ok(());
        }
        let failure = match end {
            End::Completed => return self.append([TurnBoundary::Completed.body()]).await,
            _ if interrupted => return self.append([TurnBoundary::Canceled.body()]).await,
            End::Failed(failure) => failure,
            End::Unrecorded => {
                let cause = CodexCloudContactLostV1::UNRECORDED;
                return self.lost_client(client, cause).await;
            }
            End::Disconnected(error) if self.ack.is_some() => {
                self.or_wait(error.unwrap_or_else(diagnostic))
            }
            End::Disconnected(error) => {
                let reason = error.or_else(|| diagnostic().classified()).map_or_else(
                    || status.to_owned(),
                    |f| format!("Codex CLI reported {}: {}", f.error.code, f.error.detail),
                );
                return self.lost_client(client, &reason).await;
            }
        };
        let result = if self.committed.is_some() {
            Ok(())
        } else {
            failure.record(&self.journal, &self.turn).await
        };
        if let Some(ack) = self.ack.take() {
            let _ = ack.send(Err(match self.never_sent {
                true => failure.error.never_sent(),
                false => failure.error,
            }));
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

    /// What `work` finds after the turn's last answer. A Stop, or a next
    /// message that waited long enough, ends it with nothing.
    async fn unless_hurried<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        if let Some(client) = self.active.lock().await.client(&self.turn) {
            client.bringing = true;
        }
        let hurried = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let mut clients = self.active.lock().await;
                if clients
                    .client(&self.turn)
                    .is_none_or(|client| client.hurried || client.interrupted)
                {
                    return;
                }
            }
        };
        tokio::select! {
            found = work => Some(found),
            () = hurried => None,
        }
    }

    /// Whoever hears that the turn ended finds its branch in the project.
    async fn bring_result(&self, commit: String) -> Result<(), CommandError> {
        let brought =
            cloud::bring_result(&self.cwd, &self.branch, &commit, &self.forge, &self.journal);
        let result = self.unless_hurried(brought).await;
        let result = result.unwrap_or_else(|| AgentCloudResultV1 {
            branch: self.branch.clone(),
            commit: commit.clone(),
            state: AgentCloudResultStateV1::NotFetched,
            address_warning: None,
        });
        self.append([result.into_body()]).await
    }

    /// Who sees the repository is read again: it may have changed since the
    /// first message.
    async fn say_waiting(&self) -> Result<(), CommandError> {
        let read = cloud::repository::read(
            &self.cwd,
            &self.forge,
            cloud::repository::Purpose::Visibility,
        );
        let (repository, name) = match self.unless_hurried(read).await {
            Some(found) => (found.seen_by, found.name),
            None => (AgentCloudRepositoryV1::Unknown, None),
        };
        let waiting = AgentCloudChangesWaitingV1 {
            branch: self.branch.clone(),
            repository,
            name,
        };
        self.append([waiting.into_body()]).await
    }

    /// A successful probe proves the cloud is free. Give the previous
    /// reader time to finish, then close just its local client and drain
    /// the pipe before publishing the next start. Never wait with its lock.
    async fn take_over(&self) -> Result<(), CommandError> {
        let drained = {
            let mut clients = self.active.lock().await;
            if clients.probe.as_ref().is_none_or(|p| p.turn != self.turn) {
                if let Some(client) = clients.running.as_mut() {
                    client.awaiting_start = false;
                    if client.interrupted && self.committed.is_some() {
                        return Err(unconfirmed());
                    }
                }
                return Ok(());
            }
            clients.running.as_mut().and_then(|old| old.drained.take())
        };
        if let Some(mut drained) = drained
            && timeout(LAST_ANSWER_GRACE, &mut drained).await.is_err()
        {
            let bringing = {
                let clients = self.active.lock().await;
                clients.running.as_ref().is_some_and(|old| old.bringing)
            };
            if !bringing || timeout(RESULT_GRACE, &mut drained).await.is_err() {
                if let Some(old) = self.active.lock().await.running.as_mut() {
                    old.hurried = true;
                    let _ = old.child.start_kill();
                }
                if timeout(Duration::from_secs(4), drained).await.is_err() {
                    return Err(unconfirmed());
                }
            }
        }
        let mut clients = self.active.lock().await;
        let mut client = clients.probe.take().ok_or_else(unconfirmed)?;
        if client.interrupted {
            clients.probe = Some(client);
            return Err(unconfirmed());
        }
        client.awaiting_start = false;
        clients.running = Some(client);
        Ok(())
    }

    /// Whether a failure that Codex reported before the turn began is its last
    /// word, about a message it never took. It says the thread before it
    /// submits the message, and only a limit is an answer to the submission.
    async fn turned_away(&self, failure: &Failure, lines: &mut Output) -> bool {
        let refused = match failure.error.code.as_str() {
            "cloud_turn_failed" => false,
            "usage_limit" => true,
            _ => self.thread.is_none(),
        };
        if !refused || !self.begins || self.committed.is_some() || self.ack.is_none() {
            return false;
        }
        let ends = async {
            while let Ok(line) = lines.next_line().await {
                let Some(line) = line else { return true };
                let value: Value = serde_json::from_str(&line).unwrap_or_default();
                if !matches!(value["type"].as_str(), Some("error" | "turn.failed")) {
                    return false;
                }
            }
            false
        };
        timeout(Duration::from_secs(3), ends).await.unwrap_or(false)
    }

    async fn read(
        &mut self,
        stdout: tokio::process::ChildStdout,
        source: Option<ReservedInput>,
    ) -> Result<End, CommandError> {
        let mut reported = None;
        let mut first = true;
        let mut reconnecting = false;
        let mut links = Vec::new();
        let mut lines = BufReader::new(stdout).lines();
        let deadline = matches!(source, Some(ReservedInput::Queued))
            .then(|| tokio::time::Instant::now() + QUEUED_START_TIMEOUT);
        loop {
            let line = if self.committed.is_some()
                && let Some(deadline) = deadline
            {
                tokio::time::timeout_at(deadline, lines.next_line())
                    .await
                    .map_err(|_| unconfirmed())?
            } else {
                lines.next_line().await
            }
            .map_err(|_| protocol_error("Codex output was interrupted."))?;
            let Some(line) = line else { break };
            let value: Value = serde_json::from_str(&line)
                .map_err(|_| protocol_error("Invalid Codex JSON event."))?;
            self.admission.output(&self.turn);
            let before_start = self.committed.is_some() && self.thread.is_some();
            let event = events::event(&value, before_start);
            if !matches!(event, Some(Event::Failed(_) | Event::Error(_))) {
                for link in events::links(&value) {
                    if self.committed.is_some() {
                        links.push(link);
                    } else {
                        self.message(link).await?;
                    }
                }
            }
            match event {
                Some(Event::Thread(None)) => return Err(Failure::lost_thread().error),
                Some(Event::Thread(Some(id))) => match self.thread.as_deref() {
                    None => {
                        // Before the thread can be resumed: it remembers what
                        // Dure added, so the conversation has to say it too.
                        if self.committed.is_none() {
                            self.say_added().await?;
                        }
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
                    if self.ack.is_some() {
                        self.take_over().await?;
                        self.admission.started(self.turn.clone());
                        if let Some(ack) = self.ack.take() {
                            let _ = ack.send(Ok(json!({"started":true})));
                        }
                        if let Some(committed) = self.committed.take() {
                            committed.await.map_err(|_| {
                                CommandError::new("store_failed", "Turn not recorded.")
                            })?;
                        }
                        self.say_added().await?;
                        for link in links.drain(..) {
                            self.message(link).await?;
                        }
                    }
                }
                Some(Event::Commentary(text)) => {
                    self.append([AgentTimelineItemBodyV1::Reasoning { text: text.into() }])
                        .await?
                }
                Some(Event::Answer(text)) => {
                    if let Some(commit) = result::named_commit(text, &self.branch) {
                        self.pushed = Some(commit.to_owned());
                    }
                    self.unpushed = result::says_unpushed(text);
                    self.message(text.into()).await?
                }
                Some(Event::Completed) if self.ack.is_none() => {
                    if let Some(commit) = self.pushed.take() {
                        self.bring_result(commit).await?;
                    } else if self.unpushed {
                        self.say_waiting().await?;
                    }
                    return Ok(End::Completed);
                }
                Some(Event::Error(message)) => {
                    let failure = Failure::from_message(message, before_start);
                    if self.ack.is_none() {
                        reported = failure.classified().or(reported);
                    } else if reconnecting && failure.error.code != "cloud_turn_failed" {
                        // A reason given after a reconnect, "busy" included, can be
                        // about the reconnect, or about the turn this input started.
                        return Err(unconfirmed());
                    } else if before_start
                        && failure.error.code == "cloud_turn_failed"
                        && !(first && events::connection_failed(message))
                    {
                        // The cloud may already have taken the input. Keep reading
                        // for a start, even across reconnects.
                        reconnecting = true;
                    } else {
                        self.never_sent = self.turned_away(&failure, &mut lines).await;
                        return Ok(End::Failed(self.or_wait(failure)));
                    }
                }
                Some(Event::Failed(failure)) => {
                    if reconnecting && self.ack.is_some() {
                        return Err(unconfirmed());
                    }
                    self.never_sent = self.turned_away(&failure, &mut lines).await;
                    return Ok(End::Failed(if failure.error.code == "cloud_turn_failed" {
                        reported.unwrap_or(failure)
                    } else {
                        self.or_wait(failure)
                    }));
                }
                _ => {}
            }
            first = false;
        }
        // A failure to reconnect on stderr says nothing about the original send.
        if reconnecting && self.ack.is_some() {
            return Err(unconfirmed());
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

    fn admission(&self, id: Option<&AgentClientMessageIdV1>) -> Option<&Admission> {
        (id != Some(&self.first_message)).then_some(&self.admission)
    }

    fn start_reserved<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
        source: ReservedInput,
        committed: oneshot::Receiver<()>,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.launch(binding, intent, Some((source, committed))))
    }

    fn refusal_rows(&self, error: &CommandError) -> Vec<AgentTimelineItemBodyV1> {
        if error.code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE {
            return vec![AgentTimelineItemBodyV1::Error {
                code: error.code.clone(),
                message: error.detail.clone(),
            }];
        }
        let reason = match error.code.as_str() {
            "usage_limit" => AgentTurnFailureReasonV1::UsageLimit,
            "rate_limit" => AgentTurnFailureReasonV1::RateLimit,
            "cloud_sign_in" => AgentTurnFailureReasonV1::AuthenticationFailed,
            _ => AgentTurnFailureReasonV1::ProviderError,
        };
        Failure {
            reason,
            error: error.clone(),
        }
        .rows()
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
