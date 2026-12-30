//! The host's pipe, Claude's output pipes and its end on Windows.

use std::io::{self, Read, Write};
use std::os::windows::io::{AsHandle as _, BorrowedHandle, OwnedHandle};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dure_backend_client::local_stream::{
    LocalListener, LocalReadHalf, LocalStream, LocalWriteHalf,
};
use hebbian_bounded_process::windows_job::WindowsJob;
use hmac::{Hmac, Mac as _};
use hmux_local_platform::transport::windows_named_pipe::unread_bytes;
use sha2::Sha256;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::runtime::Runtime;
use tokio::sync::watch;

use super::RelayError;

// The names the host uses, by their usual numbers. Windows has none of its own:
// each of them ends Claude, as Node does it there.
pub(super) const SIGHUP: i32 = 1;
pub(super) const SIGINT: i32 = 2;
pub(super) const SIGKILL: i32 = 9;
pub(super) const SIGTERM: i32 = 15;

/// How often a silent output is looked at. A read that waits can't be woken
/// when Claude ends while another process holds its output open.
const OUTPUT_POLL: Duration = Duration::from_millis(10);

pub(crate) struct HostReader {
    runtime: Arc<Runtime>,
    half: LocalReadHalf,
    hung_up: watch::Receiver<bool>,
}

pub(crate) struct HostWriter {
    runtime: Arc<Runtime>,
    half: Option<LocalWriteHalf>,
    hangs_up: watch::Sender<bool>,
}

/// How many bytes the host's challenge has, and the answer too: hex digits.
const PROOF_BYTES: usize = 64;

/// How long a program that connected has to send its challenge.
const CHALLENGE_WAIT: Duration = Duration::from_secs(10);

/// What the relay answers the host's challenge with before its first frame. The
/// host can't see who made a pipe, and it is about to send the launch with
/// Claude's whole environment. So the relay first shows that it has the
/// launch's secret. `relayProof` in `process-relay-protocol.mjs` is the other
/// half. The host speaks first, as Windows names no client that hasn't.
fn relay_proof(
    capability: &str,
    endpoint: &Path,
    challenge: &[u8; PROOF_BYTES],
) -> Result<String, RelayError> {
    let endpoint = endpoint
        .to_str()
        .ok_or_else(|| RelayError::contract("endpoint_invalid"))?;
    let mut proof = Hmac::<Sha256>::new_from_slice(capability.as_bytes())
        .map_err(|_| RelayError::contract("capability_invalid"))?;
    proof.update(format!("dure-claude-relay {endpoint} ").as_bytes());
    proof.update(challenge);
    Ok(format!("{:x}", proof.finalize().into_bytes()))
}

/// Waits for the host at `path`, which nobody else can reach afterwards, and
/// proves to it whose relay this is.
pub(super) fn accept_host(
    path: &Path,
    capability: &str,
) -> Result<(HostReader, HostWriter), RelayError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let stream = runtime.block_on(async {
        let listener =
            LocalListener::bind(path).map_err(|_| RelayError::contract("endpoint_bind_failed"))?;
        loop {
            let client = listener
                .accept()
                .await
                .map_err(|_| RelayError::contract("endpoint_accept_failed"))?;
            // Another account's program, or one that left, is not the host.
            let mut challenge = [0; PROOF_BYTES];
            let asked = tokio::time::timeout(CHALLENGE_WAIT, async {
                let mut stream = client.check().await?;
                stream.read_exact(&mut challenge).await?;
                io::Result::Ok(stream)
            });
            let Ok(Ok(mut stream)) = asked.await else {
                continue;
            };
            let hex = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
            if !challenge.iter().all(hex) {
                continue;
            }
            let proof = relay_proof(capability, path, &challenge)?;
            if stream.write_all(proof.as_bytes()).await.is_ok() {
                return Ok::<LocalStream, RelayError>(stream);
            }
        }
    })?;
    let runtime = Arc::new(runtime);
    let (read, write) = stream.into_split();
    let (hangs_up, hung_up) = watch::channel(false);
    Ok((
        HostReader {
            runtime: Arc::clone(&runtime),
            half: read,
            hung_up,
        },
        HostWriter {
            runtime,
            half: Some(write),
            hangs_up,
        },
    ))
}

impl Read for HostReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let (half, hung_up) = (&mut self.half, &mut self.hung_up);
        self.runtime.block_on(async {
            tokio::select! {
                read = half.read(buffer) => read,
                _ = hung_up.wait_for(|hung_up| *hung_up) => Ok(0),
            }
        })
    }
}

impl Write for HostWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let half = self
            .half
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        self.runtime.block_on(half.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How long the host has to take the last of what was written.
const LAST_WRITE: Duration = Duration::from_secs(5);

/// The host has all it needs, and sees the end once it read it.
pub(super) fn hang_up(writer: &mut HostWriter) {
    if let Some(mut half) = writer.half.take() {
        let _ = writer
            .runtime
            .block_on(async { tokio::time::timeout(LAST_WRITE, half.shutdown()).await });
    }
    // The pipe closes once the reader has let go of its half too.
    let _ = writer.hangs_up.send(true);
}

/// Claude and what it starts, which end together: with this process at the
/// latest. Only a backend that Claude's `dure` starts goes on.
pub(super) type ClaudeProcess = Arc<WindowsJob>;

pub(super) fn claude_process(child: &Child) -> Result<ClaudeProcess, RelayError> {
    let job = WindowsJob::create(None)?;
    job.let_leave_on_request()?;
    job.assign(child.as_handle())?;
    Ok(Arc::new(job))
}

pub(super) fn send_signal(claude: &ClaudeProcess, _signal: i32) -> Result<(), RelayError> {
    claude
        .terminate(1)
        .map_err(|_| RelayError::contract("child_signal_failed"))
}

pub(super) fn ended_by(_status: ExitStatus) -> Option<i32> {
    None
}

pub(super) fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        SIGHUP => "SIGHUP",
        SIGINT => "SIGINT",
        SIGKILL => "SIGKILL",
        SIGTERM => "SIGTERM",
        _ => return None,
    })
}

struct OutputPipe {
    file: std::fs::File,
    /// How many of Claude's bytes the pipe still holds, known once it ended.
    claude_left: Option<usize>,
}

type SharedOutputPipe = Arc<Mutex<OutputPipe>>;

fn lock_output(pipe: &SharedOutputPipe) -> MutexGuard<'_, OutputPipe> {
    pipe.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What `pipe` holds unread, or nothing any more once everyone closed it.
fn held(pipe: BorrowedHandle<'_>) -> io::Result<Option<usize>> {
    match unread_bytes(pipe) {
        Ok(held) => Ok(Some(held)),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(None),
        Err(error) => Err(error),
    }
}

/// Claude's stdout or stderr. It reads as ended after the last byte Claude
/// wrote, also while a process Claude started still holds the pipe open.
pub(super) struct ClaudeOutput {
    pipe: SharedOutputPipe,
}

impl ClaudeOutput {
    /// Reads and drops what other processes write after Claude's own output,
    /// until the last of them closes it. Closing it on them would end them at
    /// their next write, and leaving it unread would block them.
    pub(super) fn discard_the_rest(self) {
        let mut pipe = lock_output(&self.pipe);
        if pipe.claude_left.is_some() {
            let _ = io::copy(&mut pipe.file, &mut io::sink());
        }
    }
}

impl Read for ClaudeOutput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut pipe = lock_output(&self.pipe);
            let most = pipe
                .claude_left
                .map_or(buffer.len(), |left| left.min(buffer.len()));
            let Some(held) = held(pipe.file.as_handle())? else {
                return Ok(0);
            };
            if most == 0 {
                return Ok(0);
            }
            if held > 0 {
                let read = pipe.file.read(&mut buffer[..most.min(held)])?;
                if let Some(left) = &mut pipe.claude_left {
                    *left -= read;
                }
                return Ok(read);
            }
            drop(pipe);
            std::thread::sleep(OUTPUT_POLL);
        }
    }
}

/// The one owner of where Claude's output ends. All Claude wrote is in its
/// pipes by the time it ended, so what they hold then is the bound. What
/// another process wrote before that moment cannot be told from Claude's bytes
/// and goes with them.
pub(super) struct ClaudeEnd {
    pipes: [SharedOutputPipe; 2],
}

impl ClaudeEnd {
    pub(super) fn watch(
        stdout: ChildStdout,
        stderr: ChildStderr,
    ) -> io::Result<(ClaudeOutput, ClaudeOutput, Self)> {
        let pipes = [OwnedHandle::from(stdout), stderr.into()].map(|pipe| {
            Arc::new(Mutex::new(OutputPipe {
                file: pipe.into(),
                claude_left: None,
            }))
        });
        let output = |pipe: &SharedOutputPipe| ClaudeOutput {
            pipe: Arc::clone(pipe),
        };
        Ok((output(&pipes[0]), output(&pipes[1]), Self { pipes }))
    }

    /// Called as soon as Claude ended.
    pub(super) fn note(self) -> io::Result<()> {
        for pipe in &self.pipes {
            let mut pipe = lock_output(pipe);
            pipe.claude_left = Some(held(pipe.file.as_handle())?.unwrap_or(0));
        }
        Ok(())
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    /// The host's half has the same example in `relay-spawned-process.test.mjs`.
    #[test]
    fn the_host_expects_this_proof() {
        let endpoint = Path::new(r"\\.\pipe\dure-00112233445566778899aabbccddeeff");
        assert_eq!(
            relay_proof(
                "stand-in-capability-0123456789",
                endpoint,
                b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            )
            .unwrap(),
            "0a8b05ecdf0472e7dd11c53d9a5d60fc8dd0e5c9cdd5154a1c9b99fa7164e44c"
        );
    }
}
