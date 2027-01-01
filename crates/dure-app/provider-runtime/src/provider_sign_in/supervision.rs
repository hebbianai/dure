//! One running provider sign-in: the provider's process, read until it ends.
//!
//! A supervisor owns the process, reads both of its pipes the whole time,
//! publishes what it asks of the person, writes the answers it is sent, and
//! ends it on exit, cancel, expiry, or once no client asked about it for its
//! caller lease. Dropping the supervisor, also when its
//! task is aborted at shutdown, kills the provider's process group.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use dure_provider_adapter::program_files;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{Notify, mpsc, watch};

use super::prompt::{SignInProgram, plain_text};
use super::staging::Stage;
use super::{Control, ProviderSignInV1, SignInFailureV1, SignInLaunch, SignInStageV1};
use crate::owned_process_group::OwnedProcessGroup;

pub(super) const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// How long the provider is quiet after an answer before what it said shows.
const ANSWER_SETTLE: Duration = Duration::from_millis(500);
/// How long a finished provider's last output is still read.
const OUTPUT_DRAIN: Duration = Duration::from_millis(500);

/// One running provider sign-in. Dropping it, also when its task is aborted,
/// stops the provider and everything it started.
pub(super) struct Supervision {
    program: &'static SignInProgram,
    /// The account folder of a provider whose accounts need an invocation.
    #[cfg(unix)]
    account: Option<super::SignInAccount>,
    child: Child,
    group: Option<OwnedProcessGroup>,
    stage: Option<Stage>,
    _workspace: tempfile::TempDir,
    lifetime: Duration,
    caller_lease: Duration,
    /// Notified whenever a client asks about the sign-in.
    pub(super) attended: Arc<Notify>,
    pub(super) state: watch::Sender<ProviderSignInV1>,
    pub(super) control: mpsc::Sender<Control>,
    controls: mpsc::Receiver<Control>,
}

enum Ending {
    Exited(Option<std::process::ExitStatus>),
    Expired,
    Canceled,
    /// No client asked about it for the caller lease.
    Abandoned,
}

impl Supervision {
    pub(super) fn spawn(
        launch: SignInLaunch,
        initial: ProviderSignInV1,
        lifetime: Duration,
        caller_lease: Duration,
    ) -> Result<Self, SignInFailureV1> {
        let unavailable = || SignInFailureV1::new("provider_sign_in_unavailable", None);
        // Nothing there checks yet that only the person can read such a login.
        #[cfg(windows)]
        if launch.account.is_some() {
            return Err(SignInFailureV1::new(
                "provider_sign_in_unavailable",
                Some("More than one account of this provider doesn't work on Windows yet.".into()),
            ));
        }
        // The provider starts in a folder of its own, so nothing it writes
        // beside its login lands in a person's folder.
        let workspace = tempfile::tempdir().map_err(|_| unavailable())?;
        let path = hebbian_bounded_process::person_launch::search_path();
        let mut command = tokio::process::Command::from(
            program_files::command(&launch.executable, path.as_deref())
                .map_err(|_| unavailable())?,
        );
        crate::provider_executable::apply_provider_environment(&mut command, &launch.environment);
        if let Some(account) = &launch.account {
            command.args(account.invocation.arguments(&account.directory));
            command.envs(account.invocation.environment().iter().copied());
        }
        let stage = if launch.program.provider == "codex" {
            let id = initial.sign_in_id.as_deref().ok_or_else(unavailable)?;
            Stage::prepare(&launch.environment, id, &mut command)?
        } else {
            None
        };
        command
            .args(launch.program.arguments)
            .current_dir(workspace.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        OwnedProcessGroup::lead(&mut command);
        let child = command.spawn().map_err(|_| unavailable())?;
        let group = OwnedProcessGroup::of(&child).ok_or_else(unavailable)?;
        let (control, controls) = mpsc::channel(4);
        Ok(Self {
            program: launch.program,
            #[cfg(unix)]
            account: launch.account,
            stage,
            child,
            group: Some(group),
            _workspace: workspace,
            lifetime,
            caller_lease,
            attended: Arc::new(Notify::new()),
            state: watch::channel(initial).0,
            control,
            controls,
        })
    }

    pub(super) async fn run(mut self) {
        let mut stdout = self.child.stdout.take();
        let mut stderr = self.child.stderr.take();
        let mut input = self.child.stdin.take();
        let (mut stdout_chunk, mut stderr_chunk) = ([0u8; 4096], [0u8; 4096]);
        let mut output = Vec::new();
        let mut answered_at = None;
        let expiry = tokio::time::sleep(self.lifetime);
        tokio::pin!(expiry);
        let lease = tokio::time::sleep(self.caller_lease);
        tokio::pin!(lease);
        let attended = Arc::clone(&self.attended);
        // What the provider says after an answer is shown once it has been
        // quiet for a moment, so its last word before it exits is not.
        let mut settling: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
        let mut ending = loop {
            tokio::select! {
                read = next_chunk(&mut stdout, &mut stdout_chunk) => {
                    append(&mut output, &stdout_chunk[..read]);
                    self.heard(&output, answered_at, &mut settling);
                }
                read = next_chunk(&mut stderr, &mut stderr_chunk) => {
                    append(&mut output, &stderr_chunk[..read]);
                    self.heard(&output, answered_at, &mut settling);
                }
                () = async { settling.as_mut().unwrap().await }, if settling.is_some() => {
                    settling = None;
                    self.publish(&output, answered_at);
                }
                status = self.child.wait() => break Ending::Exited(status.ok()),
                () = &mut expiry => break Ending::Expired,
                () = attended.notified() => {
                    lease.as_mut().reset(tokio::time::Instant::now() + self.caller_lease);
                }
                () = &mut lease => break Ending::Abandoned,
                control = self.controls.recv() => match control {
                    Some(Control::Answer { text, written }) => {
                        if let Some(writer) = input.as_mut() {
                            write_answer(writer, &text).await;
                        }
                        answered_at = Some(plain_text(&output).len());
                        self.publish(&output, answered_at);
                        let _ = written.send(());
                    }
                    Some(Control::Cancel) | None => break Ending::Canceled,
                },
            }
        };
        // Nothing the provider started outlives it, and its pipes close.
        let _ = self.child.start_kill();
        drop(self.group.take());
        if let Ending::Exited(_) = ending {
            // What the provider printed last says why it stopped.
            let _ = tokio::time::timeout(OUTPUT_DRAIN, async {
                append(&mut output, &rest_of(stdout).await);
                append(&mut output, &rest_of(stderr).await);
            })
            .await;
        }
        let _ = self.child.wait().await;
        // A cancel or deadline may have raced a successful process exit.
        if self.stage.is_some() && matches!(ending, Ending::Exited(_)) {
            if expiry.is_elapsed() {
                ending = Ending::Expired;
            } else if lease.is_elapsed() {
                ending = Ending::Abandoned;
            }
            while let Ok(control) = self.controls.try_recv() {
                if matches!(control, Control::Cancel) {
                    ending = Ending::Canceled;
                    break;
                }
            }
        }
        let (stage, failure) = match (ending, &self.stage) {
            (Ending::Exited(Some(status)), Some(stage)) if status.success() => {
                match stage.publish() {
                    Err(_) => (
                        SignInStageV1::Failed,
                        Some(SignInFailureV1::new(
                            "provider_sign_in_refused",
                            Some(
                                "Dure couldn't put the new login in place. An earlier login, if there was one, is unchanged. Sign in again."
                                    .into(),
                            ),
                        )),
                    ),
                    Ok(()) => (SignInStageV1::SignedIn, None),
                }
            }
            (Ending::Exited(Some(status)), None) if status.success() => {
                // A login kept in the account's folder is left owner-only. On
                // Windows it has the access list of that folder.
                #[cfg(unix)]
                let refused = self.account.as_ref().and_then(|account| {
                    let refusal = account.invocation.secure_login(&account.directory).err()?;
                    Some(SignInFailureV1::new(
                        refusal.code(),
                        Some(refusal.message().to_owned()),
                    ))
                });
                #[cfg(windows)]
                let refused = None;
                match refused {
                    Some(refused) => (SignInStageV1::Failed, Some(refused)),
                    None => (SignInStageV1::SignedIn, None),
                }
            }
            (Ending::Exited(_), _) => {
                let plain = plain_text(&output);
                let said = answered_at
                    .and_then(|offset| plain.get(offset..))
                    .and_then(|answered| self.program.last_line(answered))
                    .or_else(|| self.program.last_line(&plain));
                (
                    SignInStageV1::Failed,
                    Some(SignInFailureV1::new("provider_sign_in_refused", said)),
                )
            }
            (Ending::Expired, _) => (
                SignInStageV1::Failed,
                Some(SignInFailureV1::new("provider_sign_in_expired", None)),
            ),
            (Ending::Canceled, _) => (
                SignInStageV1::Failed,
                Some(SignInFailureV1::new("provider_sign_in_canceled", None)),
            ),
            (Ending::Abandoned, _) => (
                SignInStageV1::Failed,
                Some(SignInFailureV1::new("provider_sign_in_abandoned", None)),
            ),
        };
        drop(self.stage.take());
        self.state
            .send_if_modified(|state| state.end(stage, failure));
    }

    /// Publishes new output at once before an answer, and once it settles
    /// after one.
    fn heard(
        &self,
        output: &[u8],
        answered_at: Option<usize>,
        settling: &mut Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
    ) {
        if answered_at.is_some() {
            *settling = Some(Box::pin(tokio::time::sleep(ANSWER_SETTLE)));
        } else {
            self.publish(output, answered_at);
        }
    }

    fn publish(&self, output: &[u8], answered_at: Option<usize>) {
        let asked = self.program.read(&plain_text(output), answered_at);
        let stage = if asked.url.is_some() {
            SignInStageV1::WaitingForPerson
        } else {
            SignInStageV1::Starting
        };
        self.state
            .send_if_modified(|state| state.advance(stage, asked));
    }
}

/// How many bytes `pipe` put in `chunk` next. A pipe that closes is let go
/// and reads nothing ever after.
async fn next_chunk(pipe: &mut Option<impl AsyncRead + Unpin>, chunk: &mut [u8]) -> usize {
    if let Some(reader) = pipe.as_mut() {
        match reader.read(chunk).await {
            Ok(read) if read > 0 => return read,
            _ => *pipe = None,
        }
    }
    std::future::pending().await
}

/// What a closed provider's `pipe` still holds, up to the output's bound.
async fn rest_of(pipe: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut rest = Vec::new();
    if let Some(reader) = pipe {
        let _ = reader
            .take(MAX_OUTPUT_BYTES as u64)
            .read_to_end(&mut rest)
            .await;
    }
    rest
}

/// Keeps the provider's output up to its bound.
fn append(output: &mut Vec<u8>, bytes: &[u8]) {
    let room = MAX_OUTPUT_BYTES.saturating_sub(output.len());
    output.extend_from_slice(&bytes[..bytes.len().min(room)]);
}

async fn write_answer(input: &mut ChildStdin, text: &str) {
    let _ = input.write_all(format!("{text}\n").as_bytes()).await;
    let _ = input.flush().await;
}
