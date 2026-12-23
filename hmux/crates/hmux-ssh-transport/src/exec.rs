//! One command on a Host, without a PTY, within a time and an output budget.
//!
//! It is a channel on the Host's shared SSH connection (`dialer.rs`), beside
//! its terminals. It takes no login of its own and never a terminal's place:
//! a server that takes no more sessions there is asked on another connection.
//! Its channel is closed when it ends and when its budget runs out. The server
//! may count a silent command that goes on after that until it ends by itself.

use crate::channel::ChannelEvent;
use crate::dialer::{OpenDeadline, OpenFailure, run_on_shared_connection};
use crate::error::SshTransportError;
use crate::halt::Halt;
use crate::session::{
    AuthenticatedSession, OpenExecError, SshExecConfig, classify, open_exec_channel, start_exec,
};
use russh::client::Msg;
use russh::{ChannelReadHalf, ChannelWriteHalf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

/// What a command prints at most where its caller names no other limit.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// How long a connection may take to open a command's channel before the
/// command goes to another one: a server that went away silently says nothing.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// The phase a [`SshTransportError::Timeout`] names when a command that was
/// sent did not end within its budget.
pub const REMOTE_COMMAND: &str = "the remote command";

/// How long one command may take and how much it may print, stdout and stderr
/// together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecBudget {
    pub timeout: Duration,
    pub output_limit: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SshExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_status: u32,
}

/// Runs [`SshExecConfig::command`] within `timeout`, with nothing on its stdin.
/// Connecting takes no longer than that either.
pub fn execute_bounded_over_ssh(
    mut config: SshExecConfig,
    timeout: Duration,
) -> Result<SshExecOutput, SshTransportError> {
    config.connect_timeout = config.connect_timeout.min(timeout);
    execute_bounded_with_input_over_ssh(config, &[], ExecBudget::lasting(timeout))
}

impl ExecBudget {
    /// `timeout`, and the output of a command that prints a few facts.
    #[must_use]
    pub const fn lasting(timeout: Duration) -> Self {
        Self {
            timeout,
            output_limit: MAX_OUTPUT_BYTES,
        }
    }
}

/// [`execute_bounded_over_ssh`] with `input` written to the command's stdin
/// before EOF. A script travels this way (`sh -s`) rather than inside the
/// command line, where the Host user's login shell would parse it first and
/// a shell that is not POSIX would read it differently.
///
/// Connecting, where there is no connection yet, takes
/// [`SshExecConfig::connect_timeout`] at most; the budget is the command's.
pub fn execute_bounded_with_input_over_ssh(
    config: SshExecConfig,
    input: &[u8],
    budget: ExecBudget,
) -> Result<SshExecOutput, SshTransportError> {
    run_on_shared_connection(&config, &Arc::from(input), budget)
}

/// A command for the connection's thread to run.
pub(crate) struct CommandRequest {
    pub(crate) config: SshExecConfig,
    pub(crate) input: Arc<[u8]>,
    pub(crate) output_limit: usize,
    pub(crate) sending: Arc<Claim>,
    pub(crate) report: SyncSender<Result<SshExecOutput, OpenFailure>>,
}

/// Whether a command is sent, or given up before that: whichever comes first
/// claims it, so that whoever gave it up knows that it never runs.
#[derive(Default)]
pub(crate) struct Claim(AtomicBool);

impl Claim {
    pub(crate) fn take(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

/// Runs one command on `session` and reports how it went. Answers whether the
/// connection is still usable.
pub(crate) async fn serve_command(
    session: &AuthenticatedSession,
    request: CommandRequest,
    deadline: OpenDeadline,
    connection: &Halt,
) -> bool {
    let opening = open_exec_channel(session, &request.config);
    tokio::pin!(opening);
    let give_up = deadline.at.min(Instant::now() + OPEN_TIMEOUT);
    let opened = tokio::select! {
        () = connection.halted() => {
            let _ = request.report.send(Err(OpenFailure::connection_gone(
                "the shared SSH connection closed before the command started",
            )));
            return false;
        }
        opened = tokio::time::timeout_at(give_up.into(), &mut opening) => opened,
    };
    let (mut read, write) = match opened {
        Ok(Ok(halves)) => halves,
        Ok(Err(OpenExecError::Full(error))) => {
            let _ = request.report.send(Err(OpenFailure::Full(error)));
            return true;
        }
        Ok(Err(OpenExecError::ChannelOpen(error) | OpenExecError::Exec(error))) => {
            let _ = request.report.send(Err(OpenFailure::ConnectionGone(error)));
            return false;
        }
        Err(_) => {
            let late = deadline.expired("opening the SSH exec channel");
            let _ = request.report.send(Err(if Instant::now() < deadline.at {
                OpenFailure::Silent(late)
            } else {
                OpenFailure::Refused(late)
            }));
            // One the server still opens is closed again.
            tokio::select! {
                () = connection.halted() => {}
                late = &mut opening => {
                    if let Ok((_, write)) = late {
                        let _ = write.close().await;
                    }
                }
            }
            return true;
        }
    };
    if !request.sending.take() {
        let _ = write.close().await;
        return true;
    }
    let ran = tokio::select! {
        () = connection.halted() => Err(lost("the SSH connection closed")),
        ran = tokio::time::timeout_at(deadline.at.into(), run(&mut read, &write, &request)) => {
            ran.unwrap_or_else(|_| Err(deadline.expired(REMOTE_COMMAND)))
        }
    };
    let _ = request.report.send(ran.map_err(OpenFailure::Refused));
    let _ = write.close().await;
    !session.is_closed()
}

fn lost(detail: &str) -> SshTransportError {
    SshTransportError::CommandLost {
        detail: detail.to_string(),
    }
}

/// Once the command is sent, nothing it does or fails to do makes it run again.
async fn run(
    read: &mut ChannelReadHalf,
    write: &ChannelWriteHalf<Msg>,
    request: &CommandRequest,
) -> Result<SshExecOutput, SshTransportError> {
    let mut output = Collected {
        limit: request.output_limit,
        ..Collected::default()
    };
    for event in start_exec(read, write, &request.config).await? {
        output.take(event)?;
    }
    // Fed while the output is read: a command that prints before it has read
    // everything would otherwise wait for this side, and this side for it. A
    // command may end without reading it all, so only its end counts.
    let feed = async {
        if !request.input.is_empty() {
            let _ = write.data_bytes(request.input.to_vec()).await;
        }
        let _ = write.eof().await;
        std::future::pending::<()>().await;
    };
    let collect = async {
        while let Some(message) = read.wait().await {
            let Some(event) = classify(message) else {
                continue;
            };
            if matches!(event, ChannelEvent::Ended) {
                break;
            }
            output.take(event)?;
        }
        output.finish()
    };
    tokio::select! {
        () = feed => unreachable!("feeding a command never ends by itself"),
        collected = collect => collected,
    }
}

#[derive(Default)]
struct Collected {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit_status: Option<u32>,
    signal: Option<String>,
    limit: usize,
}

impl Collected {
    fn take(&mut self, event: ChannelEvent) -> Result<(), SshTransportError> {
        let (bytes, into_stderr) = match event {
            ChannelEvent::Data(bytes) => (bytes, false),
            ChannelEvent::Diagnostic(bytes) => (bytes, true),
            ChannelEvent::Signalled(why) => {
                self.signal = Some(String::from_utf8_lossy(&why).into_owned());
                return Ok(());
            }
            ChannelEvent::Exited(status) => {
                self.exit_status = Some(status);
                return Ok(());
            }
            ChannelEvent::EndOfData | ChannelEvent::Ended => return Ok(()),
        };
        if self.stdout.len() + self.stderr.len() + bytes.len() > self.limit {
            return Err(SshTransportError::OutputLimit {
                maximum_bytes: self.limit,
            });
        }
        let stream = if into_stderr {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        stream.extend_from_slice(&bytes);
        Ok(())
    }

    fn finish(&mut self) -> Result<SshExecOutput, SshTransportError> {
        let Some(exit_status) = self.exit_status else {
            let why = self.signal.take();
            return Err(lost(
                why.as_deref()
                    .unwrap_or("the SSH channel closed without an exit status"),
            ));
        };
        Ok(SshExecOutput {
            stdout: std::mem::take(&mut self.stdout),
            stderr: std::mem::take(&mut self.stderr),
            exit_status,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_streams_count_against_one_limit() {
        let mut output = Collected {
            limit: 5,
            ..Collected::default()
        };
        output.take(ChannelEvent::Data(b"abc".to_vec())).unwrap();
        output
            .take(ChannelEvent::Diagnostic(b"de".to_vec()))
            .unwrap();
        let error = output.take(ChannelEvent::Data(b"f".to_vec())).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_output_too_large");
    }

    #[test]
    fn a_command_that_a_signal_ended_has_no_result() {
        let mut output = Collected::default();
        output
            .take(ChannelEvent::Signalled(b"died on KILL".to_vec()))
            .unwrap();
        let error = output.finish().unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_command_lost");
        assert!(error.to_string().contains("died on KILL"), "{error}");
    }
}
