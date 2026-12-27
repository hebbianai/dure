use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dure_team::redact::redact;
use hmux_runtime_contract::leave_provider_exit_diagnostic;
use hmux_session_protocol::exit::ProviderExitDiagnostic;
use hmux_session_protocol::provider_exit_diagnostic::PROVIDER_EXIT_STDERR_MAX_BYTES;
use serde::Deserialize;
use serde_json::{Map, Value, json};

const MAGIC: &[u8; 4] = b"DCR1";
const PREFIX_BYTES: usize = 20;
const MAX_FRAME_BYTES: usize = 256 * 1024;
const MAX_METADATA_BYTES: usize = 16 * 1024;
const MAX_STREAM_BYTES: usize = 64 * 1024;
/// How much of Claude's stderr the relay keeps: twice what its exit
/// diagnostic shows, so a secret is taken out whole before that is cut.
const STDERR_TAIL_BYTES: usize = 2 * PROVIDER_EXIT_STDERR_MAX_BYTES;
const HOST_EVENT_CAPACITY: usize = 16;
const CHILD_EXIT_GRACE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// The relay's exit status when Claude exited cleanly although its host never
/// asked it to stop (EX_UNAVAILABLE). Claude ends a host-driven session at
/// stdin EOF or on a host signal, so a clean exit with its input still open is
/// not a normal end of the session.
const UNREQUESTED_CLEAN_EXIT_STATUS: i32 = 69;
/// The relay's exit status when its host ended Claude on its own failure, for
/// example when its Claude driver failed on Claude's stream (EX_PROTOCOL). The
/// host asked for that stop but did not plan it, so Hmux records it as the
/// session's provider failure, and the completion line names the failure.
const HOST_FAILURE_EXIT_STATUS: i32 = 76;
const MAX_HOST_FAILURE_BYTES: usize = 128;

#[derive(Debug)]
pub struct RelayError {
    reason: String,
}

impl RelayError {
    fn contract(reason: impl Into<String>) -> Self {
        Self {
            reason: format!("dure_claude_process_relay_{}", reason.into()),
        }
    }
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.reason)
    }
}

impl std::error::Error for RelayError {}

impl From<io::Error> for RelayError {
    fn from(_: io::Error) -> Self {
        Self::contract("io_failed")
    }
}

/// The first way the host asked the relayed child to end, while it still ran.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopRequest {
    InputClosed,
    Signal(libc::c_int),
    Abort,
}

/// How the host asked the relayed child to end while it still ran: its first
/// request, and the host failure that made it end the session, when one did.
/// Any stop frame may name the failure, since the host can learn of it after
/// it already asked.
#[derive(Clone, Debug, Eq, PartialEq)]
struct HostStop {
    request: StopRequest,
    failure: Option<String>,
}

/// How the relayed Claude process ended. The relay is the provider process its
/// Hmux session supervises, so the relay's own exit status is all Hmux records
/// of that end.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelayCompletion {
    status: ExitStatus,
    stop: Option<HostStop>,
    stderr: StderrTail,
}

impl RelayCompletion {
    /// A stop the host planned is a normal end: the host receives Claude's
    /// exact status in the Exit frame and owns why it stopped the session. A
    /// stop on a host failure, and an end nobody asked for, leave a failing
    /// status, so Hmux records a provider failure rather than a normal exit
    /// with code 0. An unrequested end carries Claude's own status (128 +
    /// signal when a signal ended it).
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match &self.stop {
            Some(HostStop {
                failure: Some(_), ..
            }) => return HOST_FAILURE_EXIT_STATUS,
            Some(_) => return 0,
            None => {}
        }
        match (self.status.code(), self.status.signal()) {
            (Some(code), _) if code != 0 => code,
            (_, Some(signal)) => 128 + signal,
            _ => UNREQUESTED_CLEAN_EXIT_STATUS,
        }
    }

    /// What Hmux keeps with the session's failure: Claude's own status or
    /// signal and the last lines of its stderr, with what looks like a
    /// credential taken out.
    #[must_use]
    pub fn exit_diagnostic(&self) -> ProviderExitDiagnostic {
        ProviderExitDiagnostic::from_stderr_tail(
            self.status.code(),
            signal_name(self.status.signal()).ok().flatten(),
            &String::from_utf8_lossy(&self.stderr.bytes),
            self.stderr.truncated,
            |text| redact(text).text,
        )
    }
}

impl std::fmt::Display for RelayCompletion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.status.code(), self.status.signal()) {
            (Some(code), _) => write!(formatter, "Claude exited with code {code}")?,
            (None, Some(signal)) => {
                write!(formatter, "Claude was ended by {}", signal_label(signal))?
            }
            (None, None) => formatter.write_str("Claude ended")?,
        }
        let Some(stop) = &self.stop else {
            return formatter.write_str(" without a stop request from its host");
        };
        match stop.request {
            StopRequest::InputClosed => formatter.write_str(" after its host closed its input")?,
            StopRequest::Signal(signal) => {
                write!(formatter, " after its host sent {}", signal_label(signal))?
            }
            StopRequest::Abort => formatter.write_str(" after its host aborted the session")?,
        }
        match &stop.failure {
            Some(failure) => write!(formatter, " on a host failure: {failure}"),
            None => Ok(()),
        }
    }
}

fn signal_label(signal: libc::c_int) -> String {
    match signal_name(Some(signal)) {
        Ok(Some(name)) => name.to_owned(),
        _ => format!("signal {signal}"),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RelayIdentity {
    runtime_generation: String,
    query_epoch: String,
    relay_id: String,
}

impl RelayIdentity {
    fn new(
        runtime_generation: String,
        query_epoch: String,
        relay_id: String,
    ) -> Result<Self, RelayError> {
        for (label, value) in [
            ("runtime_generation", &runtime_generation),
            ("query_epoch", &query_epoch),
            ("relay_id", &relay_id),
        ] {
            if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
                return Err(RelayError::contract(format!("{label}_invalid")));
            }
        }
        Ok(Self {
            runtime_generation,
            query_epoch,
            relay_id,
        })
    }

    fn from_metadata(metadata: &Map<String, Value>) -> Result<Self, RelayError> {
        Self::new(
            metadata_string(metadata, "runtimeGeneration")?.to_owned(),
            metadata_string(metadata, "queryEpoch")?.to_owned(),
            metadata_string(metadata, "relayId")?.to_owned(),
        )
    }

    fn insert_into(&self, metadata: &mut Map<String, Value>) {
        metadata.insert(
            "runtimeGeneration".into(),
            Value::String(self.runtime_generation.clone()),
        );
        metadata.insert("queryEpoch".into(), Value::String(self.query_epoch.clone()));
        metadata.insert("relayId".into(), Value::String(self.relay_id.clone()));
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum FrameKind {
    Hello = 1,
    Ready = 2,
    Stdin = 3,
    StdinAck = 4,
    StdinEof = 5,
    StdinEofAck = 6,
    Stdout = 7,
    StdoutAck = 8,
    StdoutEof = 9,
    Signal = 10,
    SignalAck = 11,
    Exit = 12,
    Error = 13,
    Abort = 14,
    AbortAck = 15,
}

impl TryFrom<u8> for FrameKind {
    type Error = RelayError;

    fn try_from(value: u8) -> Result<Self, RelayError> {
        match value {
            1 => Ok(Self::Hello),
            2 => Ok(Self::Ready),
            3 => Ok(Self::Stdin),
            4 => Ok(Self::StdinAck),
            5 => Ok(Self::StdinEof),
            6 => Ok(Self::StdinEofAck),
            7 => Ok(Self::Stdout),
            8 => Ok(Self::StdoutAck),
            9 => Ok(Self::StdoutEof),
            10 => Ok(Self::Signal),
            11 => Ok(Self::SignalAck),
            12 => Ok(Self::Exit),
            13 => Ok(Self::Error),
            14 => Ok(Self::Abort),
            15 => Ok(Self::AbortAck),
            _ => Err(RelayError::contract("frame_kind_invalid")),
        }
    }
}

#[derive(Debug)]
struct Frame {
    kind: FrameKind,
    sequence: u64,
    identity: RelayIdentity,
    metadata: Map<String, Value>,
    payload: Vec<u8>,
}

impl Frame {
    fn encode(
        kind: FrameKind,
        sequence: u64,
        identity: &RelayIdentity,
        mut metadata: Map<String, Value>,
        payload: &[u8],
    ) -> Result<Vec<u8>, RelayError> {
        if sequence == 0 {
            return Err(RelayError::contract("sequence_invalid"));
        }
        if matches!(kind, FrameKind::Stdin | FrameKind::Stdout) && payload.len() > MAX_STREAM_BYTES
        {
            return Err(RelayError::contract("stream_payload_too_large"));
        }
        identity.insert_into(&mut metadata);
        let metadata = serde_json::to_vec(&metadata)
            .map_err(|_| RelayError::contract("metadata_json_invalid"))?;
        if metadata.len() > MAX_METADATA_BYTES {
            return Err(RelayError::contract("metadata_too_large"));
        }
        let total_bytes = PREFIX_BYTES
            .checked_add(metadata.len())
            .and_then(|value| value.checked_add(payload.len()))
            .ok_or_else(|| RelayError::contract("frame_too_large"))?;
        if total_bytes > MAX_FRAME_BYTES {
            return Err(RelayError::contract("frame_too_large"));
        }
        let body_bytes =
            u32::try_from(total_bytes - 8).map_err(|_| RelayError::contract("frame_too_large"))?;
        let metadata_bytes = u16::try_from(metadata.len())
            .map_err(|_| RelayError::contract("metadata_too_large"))?;
        let mut encoded = Vec::with_capacity(total_bytes);
        encoded.extend_from_slice(MAGIC);
        encoded.extend_from_slice(&body_bytes.to_be_bytes());
        encoded.push(kind as u8);
        encoded.push(0);
        encoded.extend_from_slice(&metadata_bytes.to_be_bytes());
        encoded.extend_from_slice(&sequence.to_be_bytes());
        encoded.extend_from_slice(&metadata);
        encoded.extend_from_slice(payload);
        Ok(encoded)
    }
}

enum ReadFrame {
    Frame(Frame),
    Closed,
}

fn read_frame(stream: &mut UnixStream) -> Result<ReadFrame, RelayError> {
    let mut prefix = [0_u8; PREFIX_BYTES];
    let read = stream.read(&mut prefix[..1])?;
    if read == 0 {
        return Ok(ReadFrame::Closed);
    }
    stream
        .read_exact(&mut prefix[1..])
        .map_err(|_| RelayError::contract("truncated_frame"))?;
    if &prefix[..4] != MAGIC {
        return Err(RelayError::contract("frame_magic_invalid"));
    }
    let body_bytes = u32::from_be_bytes(prefix[4..8].try_into().unwrap()) as usize;
    let total_bytes = body_bytes
        .checked_add(8)
        .ok_or_else(|| RelayError::contract("frame_length_invalid"))?;
    if !(PREFIX_BYTES..=MAX_FRAME_BYTES).contains(&total_bytes) {
        return Err(RelayError::contract("frame_length_invalid"));
    }
    let kind = FrameKind::try_from(prefix[8])?;
    if prefix[9] != 0 {
        return Err(RelayError::contract("frame_flags_invalid"));
    }
    let metadata_bytes = u16::from_be_bytes(prefix[10..12].try_into().unwrap()) as usize;
    if metadata_bytes > MAX_METADATA_BYTES || PREFIX_BYTES + metadata_bytes > total_bytes {
        return Err(RelayError::contract("metadata_length_invalid"));
    }
    let sequence = u64::from_be_bytes(prefix[12..20].try_into().unwrap());
    if sequence == 0 || sequence > (1_u64 << 53) - 1 {
        return Err(RelayError::contract("sequence_invalid"));
    }
    let remainder_bytes = total_bytes - PREFIX_BYTES;
    let mut remainder = vec![0_u8; remainder_bytes];
    stream
        .read_exact(&mut remainder)
        .map_err(|_| RelayError::contract("truncated_frame"))?;
    let metadata_value = serde_json::from_slice::<Value>(&remainder[..metadata_bytes])
        .map_err(|_| RelayError::contract("metadata_json_invalid"))?;
    let metadata = metadata_value
        .as_object()
        .cloned()
        .ok_or_else(|| RelayError::contract("metadata_json_invalid"))?;
    let identity = RelayIdentity::from_metadata(&metadata)?;
    let payload = remainder[metadata_bytes..].to_vec();
    if matches!(kind, FrameKind::Stdin | FrameKind::Stdout) && payload.len() > MAX_STREAM_BYTES {
        return Err(RelayError::contract("stream_payload_too_large"));
    }
    Ok(ReadFrame::Frame(Frame {
        kind,
        sequence,
        identity,
        metadata,
        payload,
    }))
}

fn write_frame(
    stream: &mut UnixStream,
    kind: FrameKind,
    sequence: u64,
    identity: &RelayIdentity,
    metadata: Map<String, Value>,
    payload: &[u8],
) -> Result<(), RelayError> {
    stream.write_all(&Frame::encode(kind, sequence, identity, metadata, payload)?)?;
    Ok(())
}

#[derive(Debug)]
struct RelayOptions {
    endpoint: PathBuf,
    capability_file: PathBuf,
    identity: RelayIdentity,
}

impl RelayOptions {
    fn parse(arguments: impl Iterator<Item = OsString>) -> Result<Self, RelayError> {
        let mut endpoint = None;
        let mut capability_file = None;
        let mut runtime_generation = None;
        let mut query_epoch = None;
        let mut relay_id = None;
        let mut arguments = arguments;
        while let Some(argument) = arguments.next() {
            let value = arguments
                .next()
                .ok_or_else(|| RelayError::contract("arguments_invalid"))?;
            match argument.to_str() {
                Some("--endpoint") if endpoint.is_none() => endpoint = Some(PathBuf::from(value)),
                Some("--capability-file") if capability_file.is_none() => {
                    capability_file = Some(PathBuf::from(value))
                }
                Some("--runtime-generation") if runtime_generation.is_none() => {
                    runtime_generation = value.into_string().ok()
                }
                Some("--query-epoch") if query_epoch.is_none() => {
                    query_epoch = value.into_string().ok()
                }
                Some("--relay-id") if relay_id.is_none() => relay_id = value.into_string().ok(),
                _ => return Err(RelayError::contract("arguments_invalid")),
            }
        }
        let identity = RelayIdentity::new(
            runtime_generation.ok_or_else(|| RelayError::contract("arguments_invalid"))?,
            query_epoch.ok_or_else(|| RelayError::contract("arguments_invalid"))?,
            relay_id.ok_or_else(|| RelayError::contract("arguments_invalid"))?,
        )?;
        Ok(Self {
            endpoint: endpoint.ok_or_else(|| RelayError::contract("arguments_invalid"))?,
            capability_file: capability_file
                .ok_or_else(|| RelayError::contract("arguments_invalid"))?,
            identity,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExecutableIdentity {
    changed_nanoseconds: String,
    changed_seconds: String,
    device: String,
    inode: String,
    modified_nanoseconds: String,
    modified_seconds: String,
    sha256: String,
    size: String,
}

impl ExecutableIdentity {
    fn decimal(value: &str) -> Result<u64, RelayError> {
        if value.is_empty()
            || value.len() > 20
            || value.len() > 1 && value.starts_with('0')
            || !value.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(RelayError::contract("launch_command_identity_invalid"));
        }
        value
            .parse()
            .map_err(|_| RelayError::contract("launch_command_identity_invalid"))
    }

    fn validate(&self, path: &Path) -> Result<(), RelayError> {
        if self.sha256.len() != 71
            || !self.sha256.starts_with("sha256:")
            || !self.sha256[7..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(RelayError::contract("launch_command_identity_invalid"));
        }
        let metadata = fs::symlink_metadata(path)
            .map_err(|_| RelayError::contract("launch_command_invalid"))?;
        let changed_seconds = u64::try_from(metadata.ctime())
            .map_err(|_| RelayError::contract("launch_command_identity_invalid"))?;
        let changed_nanoseconds = u64::try_from(metadata.ctime_nsec())
            .map_err(|_| RelayError::contract("launch_command_identity_invalid"))?;
        let modified_seconds = u64::try_from(metadata.mtime())
            .map_err(|_| RelayError::contract("launch_command_identity_invalid"))?;
        let modified_nanoseconds = u64::try_from(metadata.mtime_nsec())
            .map_err(|_| RelayError::contract("launch_command_identity_invalid"))?;
        // SAFETY: geteuid is a side-effect-free query of the current process identity.
        let effective_user_id = unsafe { libc::geteuid() };
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.permissions().mode() & 0o111 == 0
            || metadata.permissions().mode() & 0o022 != 0
            || metadata.uid() != 0 && metadata.uid() != effective_user_id
            || metadata.nlink() != 1
            || changed_seconds != Self::decimal(&self.changed_seconds)?
            || changed_nanoseconds != Self::decimal(&self.changed_nanoseconds)?
            || metadata.dev() != Self::decimal(&self.device)?
            || metadata.ino() != Self::decimal(&self.inode)?
            || metadata.len() != Self::decimal(&self.size)?
            || modified_seconds != Self::decimal(&self.modified_seconds)?
            || modified_nanoseconds != Self::decimal(&self.modified_nanoseconds)?
        {
            return Err(RelayError::contract("launch_command_replaced"));
        }
        Ok(())
    }
}

/// The environment Claude Code is launched with can hold its login, so it
/// is shown by name alone.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LaunchSpecification {
    command: PathBuf,
    command_identity: ExecutableIdentity,
    args: Vec<String>,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
}

impl std::fmt::Debug for LaunchSpecification {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LaunchSpecification")
            .field("command", &self.command)
            .field("command_identity", &self.command_identity)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl LaunchSpecification {
    fn parse(payload: &[u8]) -> Result<Self, RelayError> {
        let mut specification: Self =
            serde_json::from_slice(payload).map_err(|_| RelayError::contract("launch_invalid"))?;
        if specification.args.len() > 4096 || specification.env.len() > 4096 {
            return Err(RelayError::contract("launch_too_large"));
        }
        if !specification.command.is_absolute() || !specification.cwd.is_absolute() {
            return Err(RelayError::contract("launch_path_not_absolute"));
        }
        specification
            .command_identity
            .validate(&specification.command)?;
        specification.command = specification
            .command
            .canonicalize()
            .map_err(|_| RelayError::contract("launch_command_invalid"))?;
        specification.cwd = specification
            .cwd
            .canonicalize()
            .map_err(|_| RelayError::contract("launch_cwd_invalid"))?;
        if !specification.command.is_file() || !specification.cwd.is_dir() {
            return Err(RelayError::contract("launch_path_invalid"));
        }
        if specification
            .args
            .iter()
            .any(|value| value.as_bytes().contains(&0))
            || specification.env.iter().any(|(key, value)| {
                key.is_empty()
                    || key.contains('=')
                    || key.as_bytes().contains(&0)
                    || value.as_bytes().contains(&0)
            })
        {
            return Err(RelayError::contract("launch_value_invalid"));
        }
        Ok(specification)
    }

    fn spawn(self) -> Result<Child, RelayError> {
        self.command_identity.validate(&self.command)?;
        Command::new(self.command)
            .args(self.args)
            .current_dir(self.cwd)
            .env_clear()
            .envs(self.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| RelayError::contract("child_spawn_failed"))
    }
}

enum HostEvent {
    Frame(Frame),
    Closed,
    Failed(RelayError),
}

enum StdoutEvent {
    Chunk {
        bytes: Vec<u8>,
        release: SyncSender<()>,
    },
    Eof,
    Failed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct StderrTail {
    bytes: Vec<u8>,
    truncated: bool,
}

struct OutputPipe {
    file: File,
    /// How many of Claude's bytes the pipe still holds, known once it ended.
    claude_left: Option<usize>,
}

type SharedOutputPipe = Arc<Mutex<OutputPipe>>;

fn lock_output(pipe: &SharedOutputPipe) -> MutexGuard<'_, OutputPipe> {
    pipe.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Claude's stdout or stderr. It reads as ended after the last byte Claude
/// wrote, also while a process Claude started still holds the pipe open.
struct ClaudeOutput {
    pipe: SharedOutputPipe,
    /// Hangs up once Claude's end is noted, which wakes a waiting read.
    claude_ended: UnixStream,
}

impl ClaudeOutput {
    fn wait_until_readable(&self) -> io::Result<()> {
        let watch = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut watched = [
            watch(lock_output(&self.pipe).file.as_raw_fd()),
            watch(self.claude_ended.as_raw_fd()),
        ];
        loop {
            // SAFETY: `watched` holds two descriptors that `self` keeps open.
            if unsafe { libc::poll(watched.as_mut_ptr(), 2, -1) } >= 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    /// Reads and drops what other processes write after Claude's own output,
    /// until the last of them closes it. Closing it on them would end them at
    /// their next write, and leaving it unread would block them.
    fn discard_the_rest(self) {
        let mut pipe = lock_output(&self.pipe);
        // Before Claude's end is noted, only a pipe everyone closed gets here.
        if pipe.claude_left.is_some() {
            let _ = io::copy(&mut pipe.file, &mut io::sink());
        }
    }
}

impl Read for ClaudeOutput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait_until_readable()?;
        let mut pipe = lock_output(&self.pipe);
        let length = pipe
            .claude_left
            .map_or(buffer.len(), |left| left.min(buffer.len()));
        if length == 0 {
            return Ok(0);
        }
        let read = pipe.file.read(&mut buffer[..length])?;
        if let Some(left) = &mut pipe.claude_left {
            *left -= read;
        }
        Ok(read)
    }
}

/// The one owner of where Claude's output ends. All Claude wrote is in its
/// pipes by the time it is reaped, so what they hold then is the bound: at
/// most one pipe's capacity each, however long another process keeps them
/// open or writes to them. What such a process wrote before that moment
/// cannot be told from Claude's bytes and goes with them.
struct ClaudeEnd {
    pipes: [SharedOutputPipe; 2],
    _hangs_up: UnixStream,
}

impl ClaudeEnd {
    fn watch(stdout: OwnedFd, stderr: OwnedFd) -> io::Result<(ClaudeOutput, ClaudeOutput, Self)> {
        let (hangs_up, claude_ended) = UnixStream::pair()?;
        let pipes = [stdout, stderr].map(|pipe| {
            Arc::new(Mutex::new(OutputPipe {
                file: File::from(pipe),
                claude_left: None,
            }))
        });
        let stdout = ClaudeOutput {
            pipe: Arc::clone(&pipes[0]),
            claude_ended: claude_ended.try_clone()?,
        };
        let stderr = ClaudeOutput {
            pipe: Arc::clone(&pipes[1]),
            claude_ended,
        };
        Ok((
            stdout,
            stderr,
            Self {
                pipes,
                _hangs_up: hangs_up,
            },
        ))
    }

    /// Called as soon as Claude is reaped.
    fn note(self) -> io::Result<()> {
        for pipe in &self.pipes {
            let mut pipe = lock_output(pipe);
            let mut held: libc::c_int = 0;
            // SAFETY: FIONREAD writes one c_int for a descriptor `pipe` owns.
            if unsafe { libc::ioctl(pipe.file.as_raw_fd(), libc::FIONREAD, &mut held) } != 0 {
                return Err(io::Error::last_os_error());
            }
            pipe.claude_left = Some(usize::try_from(held).unwrap_or(0));
        }
        Ok(())
    }
}

struct ChildGuard {
    child: Child,
    process_id: u32,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        let process_id = child.id();
        Self { child, process_id }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        terminate_child(&mut self.child, self.process_id);
    }
}

fn read_capability(path: &Path) -> Result<String, RelayError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| RelayError::contract("capability_file_invalid"))?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.mode() & 0o077 != 0
        // SAFETY: geteuid is a side-effect-free query of the current process identity.
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.len() > 512
    {
        return Err(RelayError::contract("capability_file_unsafe"));
    }
    let capability =
        fs::read_to_string(path).map_err(|_| RelayError::contract("capability_file_invalid"))?;
    if capability.len() < 16 || capability.len() > 256 || capability.chars().any(char::is_control) {
        return Err(RelayError::contract("capability_invalid"));
    }
    Ok(capability)
}

fn consume_capability(path: &Path) -> Result<(), RelayError> {
    fs::remove_file(path).map_err(|_| RelayError::contract("capability_consume_failed"))
}

fn bind_endpoint(path: &Path) -> Result<UnixListener, RelayError> {
    if !path.is_absolute() || fs::symlink_metadata(path).is_ok() {
        return Err(RelayError::contract("endpoint_invalid"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| RelayError::contract("endpoint_parent_invalid"))?;
    let metadata = fs::symlink_metadata(parent)
        .map_err(|_| RelayError::contract("endpoint_parent_invalid"))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.mode() & 0o077 != 0
        // SAFETY: geteuid is a side-effect-free query of the current process identity.
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(RelayError::contract("endpoint_parent_unsafe"));
    }
    let listener =
        UnixListener::bind(path).map_err(|_| RelayError::contract("endpoint_bind_failed"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| RelayError::contract("endpoint_permissions_failed"))?;
    Ok(listener)
}

fn spawn_host_reader(mut stream: UnixStream) -> Receiver<HostEvent> {
    let (sender, receiver) = sync_channel(HOST_EVENT_CAPACITY);
    thread::spawn(move || {
        loop {
            let event = match read_frame(&mut stream) {
                Ok(ReadFrame::Frame(frame)) => HostEvent::Frame(frame),
                Ok(ReadFrame::Closed) => HostEvent::Closed,
                Err(error) => HostEvent::Failed(error),
            };
            let terminal = !matches!(event, HostEvent::Frame(_));
            if sender.send(event).is_err() || terminal {
                break;
            }
        }
    });
    receiver
}

/// The channel closes once no process holds Claude's stdout open.
fn spawn_stdout_reader(mut stdout: ClaudeOutput) -> Receiver<StdoutEvent> {
    let (sender, receiver) = sync_channel(1);
    thread::spawn(move || {
        let mut buffer = vec![0_u8; MAX_STREAM_BYTES];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => {
                    let _ = sender.send(StdoutEvent::Eof);
                    stdout.discard_the_rest();
                    break;
                }
                Ok(length) => {
                    let (release, released) = sync_channel(0);
                    if sender
                        .send(StdoutEvent::Chunk {
                            bytes: buffer[..length].to_vec(),
                            release,
                        })
                        .is_err()
                        || released.recv().is_err()
                    {
                        break;
                    }
                }
                Err(_) => {
                    let _ = sender.send(StdoutEvent::Failed);
                    break;
                }
            }
        }
    });
    receiver
}

/// The channel closes once no process holds Claude's stderr open.
fn spawn_stderr_reader(mut stderr: ClaudeOutput) -> Receiver<StderrTail> {
    let (sender, receiver) = sync_channel(1);
    thread::spawn(move || {
        let mut tail = Vec::with_capacity(STDERR_TAIL_BYTES);
        let mut truncated = false;
        let mut buffer = [0_u8; 4096];
        loop {
            let length = match stderr.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(length) => length,
            };
            append_stderr(&mut tail, &buffer[..length], &mut truncated);
        }
        let _ = sender.send(StderrTail {
            bytes: tail,
            truncated,
        });
        stderr.discard_the_rest();
    });
    receiver
}

fn append_stderr(tail: &mut Vec<u8>, bytes: &[u8], truncated: &mut bool) {
    if bytes.len() >= STDERR_TAIL_BYTES {
        tail.clear();
        tail.extend_from_slice(&bytes[bytes.len() - STDERR_TAIL_BYTES..]);
        *truncated = true;
        return;
    }
    let overflow = tail
        .len()
        .saturating_add(bytes.len())
        .saturating_sub(STDERR_TAIL_BYTES);
    if overflow > 0 {
        tail.drain(..overflow);
        *truncated = true;
    }
    tail.extend_from_slice(bytes);
}

fn metadata_string<'a>(metadata: &'a Map<String, Value>, key: &str) -> Result<&'a str, RelayError> {
    metadata
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RelayError::contract(format!("metadata_{key}_invalid")))
}

/// The host failure a stop frame names, if it names one.
fn metadata_host_failure(metadata: &Map<String, Value>) -> Result<Option<String>, RelayError> {
    let Some(value) = metadata.get("failure") else {
        return Ok(None);
    };
    let failure = value
        .as_str()
        .filter(|failure| {
            let mut characters = failure.chars();
            failure.len() <= MAX_HOST_FAILURE_BYTES
                && characters
                    .next()
                    .is_some_and(|first| first.is_ascii_alphanumeric())
                && characters.all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '-')
                })
        })
        .ok_or_else(|| RelayError::contract("metadata_failure_invalid"))?;
    Ok(Some(failure.to_owned()))
}

fn metadata_sequence(metadata: &Map<String, Value>, key: &str) -> Result<u64, RelayError> {
    metadata
        .get(key)
        .and_then(Value::as_u64)
        .filter(|value| *value > 0 && *value < (1_u64 << 53))
        .ok_or_else(|| RelayError::contract(format!("metadata_{key}_invalid")))
}

fn metadata_map(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn next_sequence(sequence: &mut u64) -> Result<u64, RelayError> {
    *sequence = sequence
        .checked_add(1)
        .filter(|value| *value < (1_u64 << 53))
        .ok_or_else(|| RelayError::contract("sequence_exhausted"))?;
    Ok(*sequence)
}

fn unix_signal(name: &str) -> Option<libc::c_int> {
    match name {
        "SIGHUP" => Some(libc::SIGHUP),
        "SIGINT" => Some(libc::SIGINT),
        "SIGKILL" => Some(libc::SIGKILL),
        "SIGTERM" => Some(libc::SIGTERM),
        _ => None,
    }
}

fn signal_name(signal: Option<i32>) -> Result<Option<&'static str>, RelayError> {
    match signal {
        Some(value) if value == libc::SIGABRT => Ok(Some("SIGABRT")),
        Some(value) if value == libc::SIGALRM => Ok(Some("SIGALRM")),
        Some(value) if value == libc::SIGBUS => Ok(Some("SIGBUS")),
        Some(value) if value == libc::SIGCHLD => Ok(Some("SIGCHLD")),
        Some(value) if value == libc::SIGCONT => Ok(Some("SIGCONT")),
        Some(value) if value == libc::SIGFPE => Ok(Some("SIGFPE")),
        Some(value) if value == libc::SIGHUP => Ok(Some("SIGHUP")),
        Some(value) if value == libc::SIGILL => Ok(Some("SIGILL")),
        Some(value) if value == libc::SIGINT => Ok(Some("SIGINT")),
        Some(value) if value == libc::SIGIO => Ok(Some("SIGIO")),
        Some(value) if value == libc::SIGKILL => Ok(Some("SIGKILL")),
        Some(value) if value == libc::SIGPIPE => Ok(Some("SIGPIPE")),
        Some(value) if value == libc::SIGPROF => Ok(Some("SIGPROF")),
        Some(value) if value == libc::SIGQUIT => Ok(Some("SIGQUIT")),
        Some(value) if value == libc::SIGSEGV => Ok(Some("SIGSEGV")),
        Some(value) if value == libc::SIGSTOP => Ok(Some("SIGSTOP")),
        Some(value) if value == libc::SIGSYS => Ok(Some("SIGSYS")),
        Some(value) if value == libc::SIGTERM => Ok(Some("SIGTERM")),
        Some(value) if value == libc::SIGTRAP => Ok(Some("SIGTRAP")),
        Some(value) if value == libc::SIGTSTP => Ok(Some("SIGTSTP")),
        Some(value) if value == libc::SIGTTIN => Ok(Some("SIGTTIN")),
        Some(value) if value == libc::SIGTTOU => Ok(Some("SIGTTOU")),
        Some(value) if value == libc::SIGURG => Ok(Some("SIGURG")),
        Some(value) if value == libc::SIGUSR1 => Ok(Some("SIGUSR1")),
        Some(value) if value == libc::SIGUSR2 => Ok(Some("SIGUSR2")),
        Some(value) if value == libc::SIGVTALRM => Ok(Some("SIGVTALRM")),
        Some(value) if value == libc::SIGWINCH => Ok(Some("SIGWINCH")),
        Some(value) if value == libc::SIGXCPU => Ok(Some("SIGXCPU")),
        Some(value) if value == libc::SIGXFSZ => Ok(Some("SIGXFSZ")),
        Some(_) => Err(RelayError::contract("child_signal_unknown")),
        None => Ok(None),
    }
}

fn send_signal(process_id: u32, signal: libc::c_int) -> Result<(), RelayError> {
    // SAFETY: process_id is the exact direct child retained by this relay and
    // signal is selected from the bounded v1 signal vocabulary.
    let result = unsafe { libc::kill(process_id as libc::pid_t, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(RelayError::contract("child_signal_failed"))
    }
}

fn terminate_child(child: &mut Child, process_id: u32) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let _ = send_signal(process_id, libc::SIGTERM);
    let deadline = Instant::now() + CHILD_EXIT_GRACE;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(POLL_INTERVAL);
    }
    let _ = send_signal(process_id, libc::SIGKILL);
    let _ = child.wait();
}

fn send_error(stream: &mut UnixStream, sequence: &mut u64, identity: &RelayIdentity, reason: &str) {
    let Ok(sequence) = next_sequence(sequence) else {
        return;
    };
    let _ = write_frame(
        stream,
        FrameKind::Error,
        sequence,
        identity,
        metadata_map(json!({ "reason": reason })),
        &[],
    );
}

struct RelaySessionState {
    expected_host_sequence: u64,
    relay_sequence: u64,
    child_stdin: Option<ChildStdin>,
    pending_stdout: Option<(u64, SyncSender<()>)>,
    child_exited: bool,
    stop: Option<HostStop>,
}

impl RelaySessionState {
    /// A request that reaches a child which already exited did not end it.
    /// The first request stays, and the first host failure a stop frame names
    /// is added to it.
    fn record_stop_request(&mut self, request: StopRequest, failure: Option<String>) {
        if self.child_exited {
            return;
        }
        let stop = self.stop.get_or_insert(HostStop {
            request,
            failure: None,
        });
        if stop.failure.is_none() {
            stop.failure = failure;
        }
    }
}

fn process_host_frame(
    frame: Frame,
    state: &mut RelaySessionState,
    identity: &RelayIdentity,
    writer: &mut UnixStream,
    process_id: u32,
) -> Result<(), RelayError> {
    if frame.identity != *identity
        || frame.sequence != state.expected_host_sequence.saturating_add(1)
    {
        return Err(RelayError::contract("stale_or_gapped_host_frame"));
    }
    state.expected_host_sequence = frame.sequence;
    match frame.kind {
        FrameKind::Stdin => {
            let child_stdin = state
                .child_stdin
                .as_mut()
                .ok_or_else(|| RelayError::contract("stdin_after_eof"))?;
            child_stdin
                .write_all(&frame.payload)
                .map_err(|_| RelayError::contract("child_stdin_failed"))?;
            write_frame(
                writer,
                FrameKind::StdinAck,
                next_sequence(&mut state.relay_sequence)?,
                identity,
                metadata_map(json!({ "ackSequence": frame.sequence })),
                &[],
            )?;
        }
        FrameKind::StdinEof => {
            if !frame.payload.is_empty() || state.child_stdin.take().is_none() {
                return Err(RelayError::contract("stdin_eof_invalid"));
            }
            let failure = metadata_host_failure(&frame.metadata)?;
            state.record_stop_request(StopRequest::InputClosed, failure);
            write_frame(
                writer,
                FrameKind::StdinEofAck,
                next_sequence(&mut state.relay_sequence)?,
                identity,
                metadata_map(json!({ "ackSequence": frame.sequence })),
                &[],
            )?;
        }
        FrameKind::StdoutAck => {
            let ack_sequence = metadata_sequence(&frame.metadata, "ackSequence")?;
            let (expected, release) = state
                .pending_stdout
                .take()
                .ok_or_else(|| RelayError::contract("stdout_ack_without_chunk"))?;
            if ack_sequence != expected {
                return Err(RelayError::contract("stdout_ack_invalid"));
            }
            release
                .send(())
                .map_err(|_| RelayError::contract("stdout_release_failed"))?;
        }
        FrameKind::Signal => {
            if !frame.payload.is_empty() {
                return Err(RelayError::contract("signal_payload_invalid"));
            }
            let signal_name = metadata_string(&frame.metadata, "signal")?;
            let signal =
                unix_signal(signal_name).ok_or_else(|| RelayError::contract("signal_invalid"))?;
            let failure = metadata_host_failure(&frame.metadata)?;
            if !state.child_exited {
                send_signal(process_id, signal)?;
                state.record_stop_request(StopRequest::Signal(signal), failure);
            }
            write_frame(
                writer,
                FrameKind::SignalAck,
                next_sequence(&mut state.relay_sequence)?,
                identity,
                metadata_map(json!({ "ackSequence": frame.sequence })),
                &[],
            )?;
        }
        FrameKind::Abort => {
            if !frame.payload.is_empty() {
                return Err(RelayError::contract("abort_payload_invalid"));
            }
            let failure = metadata_host_failure(&frame.metadata)?;
            if !state.child_exited {
                send_signal(process_id, libc::SIGTERM)?;
                state.record_stop_request(StopRequest::Abort, failure);
            }
            write_frame(
                writer,
                FrameKind::AbortAck,
                next_sequence(&mut state.relay_sequence)?,
                identity,
                metadata_map(json!({ "ackSequence": frame.sequence })),
                &[],
            )?;
        }
        _ => return Err(RelayError::contract("unexpected_host_frame")),
    }
    Ok(())
}

fn run_session(
    mut stream: UnixStream,
    identity: &RelayIdentity,
    capability: &str,
    capability_file: &Path,
) -> Result<RelayCompletion, RelayError> {
    let hello = match read_frame(&mut stream)? {
        ReadFrame::Frame(frame) => frame,
        ReadFrame::Closed => return Err(RelayError::contract("hello_missing")),
    };
    if hello.kind != FrameKind::Hello
        || hello.sequence != 1
        || hello.identity != *identity
        || metadata_string(&hello.metadata, "launchCapability")? != capability
    {
        let mut sequence = 0;
        send_error(&mut stream, &mut sequence, identity, "hello_rejected");
        return Err(RelayError::contract("hello_invalid"));
    }
    consume_capability(capability_file)?;
    let launch = match LaunchSpecification::parse(&hello.payload) {
        Ok(launch) => launch,
        Err(error) => {
            let mut sequence = 0;
            send_error(&mut stream, &mut sequence, identity, "launch_rejected");
            return Err(error);
        }
    };
    let mut child = ChildGuard::new(launch.spawn()?);
    let process_id = child.process_id;
    let child_stdin = child.child.stdin.take();
    let stdout = child
        .child
        .stdout
        .take()
        .ok_or_else(|| RelayError::contract("child_stdout_missing"))?;
    let stderr = child
        .child
        .stderr
        .take()
        .ok_or_else(|| RelayError::contract("child_stderr_missing"))?;
    let (stdout, stderr, claude_end) = ClaudeEnd::watch(stdout.into(), stderr.into())?;
    let mut claude_end = Some(claude_end);
    let stdout_events = spawn_stdout_reader(stdout);
    let stderr_events = spawn_stderr_reader(stderr);
    let reader = stream.try_clone()?;
    let host_events = spawn_host_reader(reader);
    let mut state = RelaySessionState {
        expected_host_sequence: hello.sequence,
        relay_sequence: 0,
        child_stdin,
        pending_stdout: None,
        child_exited: false,
        stop: None,
    };
    write_frame(
        &mut stream,
        FrameKind::Ready,
        next_sequence(&mut state.relay_sequence)?,
        identity,
        metadata_map(json!({ "helloSequence": hello.sequence, "pid": process_id })),
        &[],
    )?;
    let mut stdout_eof = false;
    let mut stderr_tail = None;
    let mut exit_status: Option<ExitStatus> = None;

    loop {
        if exit_status.is_none() {
            exit_status = child
                .child
                .try_wait()
                .map_err(|_| RelayError::contract("child_wait_failed"))?;
            if exit_status.is_some()
                && let Some(claude_end) = claude_end.take()
            {
                claude_end.note()?;
            }
        }
        state.child_exited = exit_status.is_some();
        if state.pending_stdout.is_none() && !stdout_eof {
            match stdout_events.try_recv() {
                Ok(StdoutEvent::Chunk { bytes, release }) => {
                    let sequence = next_sequence(&mut state.relay_sequence)?;
                    write_frame(
                        &mut stream,
                        FrameKind::Stdout,
                        sequence,
                        identity,
                        Map::new(),
                        &bytes,
                    )?;
                    state.pending_stdout = Some((sequence, release));
                }
                Ok(StdoutEvent::Eof) => {
                    write_frame(
                        &mut stream,
                        FrameKind::StdoutEof,
                        next_sequence(&mut state.relay_sequence)?,
                        identity,
                        Map::new(),
                        &[],
                    )?;
                    stdout_eof = true;
                }
                Ok(StdoutEvent::Failed) => {
                    terminate_child(&mut child.child, process_id);
                    return Err(RelayError::contract("child_stdout_failed"));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return Err(RelayError::contract("stdout_reader_lost"));
                }
            }
        }
        if stderr_tail.is_none() {
            match stderr_events.try_recv() {
                Ok(tail) => stderr_tail = Some(tail),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return Err(RelayError::contract("stderr_reader_lost"));
                }
            }
        }
        // Claude's stderr is kept for Hmux's record of the session's
        // failure (`RelayCompletion::exit_diagnostic`), never sent to the host.
        if let (Some(status), true, Some(tail), None) = (
            exit_status,
            stdout_eof,
            stderr_tail.as_ref(),
            state.pending_stdout.as_ref(),
        ) {
            let signal = signal_name(status.signal())?;
            write_frame(
                &mut stream,
                FrameKind::Exit,
                next_sequence(&mut state.relay_sequence)?,
                identity,
                metadata_map(json!({ "code": status.code(), "signal": signal })),
                &[],
            )?;
            // The host has all it needs. The relay itself stays until no
            // process holds Claude's output open: Hmux ends every process
            // left in the relay's session once the relay ends.
            let _ = stream.shutdown(Shutdown::Both);
            let _ = stdout_events.recv();
            let _ = stderr_events.recv();
            return Ok(RelayCompletion {
                status,
                stop: state.stop,
                stderr: tail.clone(),
            });
        }

        match host_events.recv_timeout(POLL_INTERVAL) {
            Ok(HostEvent::Frame(frame)) => {
                if let Err(error) =
                    process_host_frame(frame, &mut state, identity, &mut stream, process_id)
                {
                    send_error(
                        &mut stream,
                        &mut state.relay_sequence,
                        identity,
                        "protocol_violation",
                    );
                    terminate_child(&mut child.child, process_id);
                    return Err(error);
                }
            }
            Ok(HostEvent::Closed) => {
                terminate_child(&mut child.child, process_id);
                return Err(RelayError::contract("host_disconnected"));
            }
            Ok(HostEvent::Failed(error)) => {
                terminate_child(&mut child.child, process_id);
                return Err(error);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                terminate_child(&mut child.child, process_id);
                return Err(RelayError::contract("host_reader_lost"));
            }
        }
    }
}

pub fn run_from_arguments(
    arguments: impl Iterator<Item = OsString>,
) -> Result<RelayCompletion, RelayError> {
    let options = RelayOptions::parse(arguments)?;
    let capability = read_capability(&options.capability_file)?;
    let listener = bind_endpoint(&options.endpoint)?;
    let result = listener
        .accept()
        .map_err(|_| RelayError::contract("endpoint_accept_failed"));
    let _ = fs::remove_file(&options.endpoint);
    let (stream, _) = result?;
    let completion = run_session(
        stream,
        &options.identity,
        &capability,
        &options.capability_file,
    )?;
    // Without it, Hmux records the session's failure all the same.
    let _ = leave_provider_exit_diagnostic(&completion.exit_diagnostic());
    Ok(completion)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;

    fn identity() -> RelayIdentity {
        RelayIdentity::new("runtime-1".into(), "query-1".into(), "relay-1".into()).unwrap()
    }

    #[test]
    fn a_launch_shows_its_environment_by_name_alone() {
        let launch: LaunchSpecification = serde_json::from_value(json!({
            "command": "/opt/claude/bin/claude",
            "commandIdentity": {
                "changedNanoseconds": "0",
                "changedSeconds": "0",
                "device": "0",
                "inode": "0",
                "modifiedNanoseconds": "0",
                "modifiedSeconds": "0",
                "sha256": format!("sha256:{}", "0".repeat(64)),
                "size": "0",
            },
            "args": [],
            "cwd": "/",
            "env": { "CLAUDE_CODE_OAUTH_TOKEN": "fixture-secret-token" },
        }))
        .unwrap();
        for shown in [format!("{launch:?}"), format!("{launch:#?}")] {
            assert!(shown.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{shown}");
            assert!(!shown.contains("fixture-secret-token"), "{shown}");
        }
    }

    #[test]
    fn frame_round_trip_preserves_binary_payload_and_authoritative_identity() {
        let mut metadata = metadata_map(json!({
            "runtimeGeneration": "stale",
            "ackSequence": 7,
        }));
        let bytes = Frame::encode(
            FrameKind::Stdout,
            9,
            &identity(),
            std::mem::take(&mut metadata),
            &[0, 1, 2, 255],
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("pair.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let writer = UnixStream::connect(&socket).unwrap();
        let (mut reader, _) = listener.accept().unwrap();
        (&writer).write_all(&bytes).unwrap();
        let ReadFrame::Frame(frame) = read_frame(&mut reader).unwrap() else {
            panic!("frame unexpectedly closed");
        };
        assert_eq!(frame.kind, FrameKind::Stdout);
        assert_eq!(frame.sequence, 9);
        assert_eq!(frame.identity, identity());
        assert_eq!(frame.payload, [0, 1, 2, 255]);
        assert_eq!(
            metadata_sequence(&frame.metadata, "ackSequence").unwrap(),
            7
        );
    }

    #[test]
    fn stderr_tail_is_bounded_to_the_latest_bytes() {
        let mut tail = Vec::new();
        let mut truncated = false;
        append_stderr(&mut tail, &[b'a'; STDERR_TAIL_BYTES], &mut truncated);
        append_stderr(&mut tail, &[b'b'; 16], &mut truncated);
        assert_eq!(tail.len(), STDERR_TAIL_BYTES);
        assert!(truncated);
        assert!(
            tail[..STDERR_TAIL_BYTES - 16]
                .iter()
                .all(|byte| *byte == b'a')
        );
        assert!(
            tail[STDERR_TAIL_BYTES - 16..]
                .iter()
                .all(|byte| *byte == b'b')
        );
    }

    #[test]
    fn post_exit_signal_is_acknowledged_without_retargeting_a_pid() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        let identity = identity();
        let mut state = RelaySessionState {
            expected_host_sequence: 1,
            relay_sequence: 1,
            child_stdin: None,
            pending_stdout: None,
            child_exited: true,
            stop: None,
        };
        let frame = Frame {
            kind: FrameKind::Signal,
            sequence: 2,
            identity: identity.clone(),
            metadata: metadata_map(json!({ "signal": "SIGTERM" })),
            payload: Vec::new(),
        };

        process_host_frame(frame, &mut state, &identity, &mut writer, 1_000_000_000).unwrap();

        let ReadFrame::Frame(ack) = read_frame(&mut reader).unwrap() else {
            panic!("signal acknowledgement unexpectedly closed");
        };
        assert_eq!(ack.kind, FrameKind::SignalAck);
        assert_eq!(metadata_sequence(&ack.metadata, "ackSequence").unwrap(), 2);
        assert_eq!(
            state.stop, None,
            "a signal that reaches an exited child did not end it"
        );
    }

    fn live_session_state() -> RelaySessionState {
        RelaySessionState {
            expected_host_sequence: 1,
            relay_sequence: 1,
            child_stdin: None,
            pending_stdout: None,
            child_exited: false,
            stop: None,
        }
    }

    #[test]
    fn a_later_stop_frame_can_name_the_host_failure_while_the_child_runs() {
        let mut state = live_session_state();
        state.record_stop_request(StopRequest::InputClosed, None);
        state.record_stop_request(StopRequest::Abort, Some("host_server_closed".into()));
        assert_eq!(
            state.stop,
            failed(StopRequest::InputClosed, "host_server_closed"),
            "the first request stays; the failure is added"
        );
        state.record_stop_request(StopRequest::Abort, Some("sdk_stream_failed:other".into()));
        assert_eq!(
            state.stop,
            failed(StopRequest::InputClosed, "host_server_closed"),
            "the first failure named stays"
        );

        let mut exited = live_session_state();
        exited.record_stop_request(StopRequest::InputClosed, None);
        exited.child_exited = true;
        exited.record_stop_request(StopRequest::Abort, Some("host_server_closed".into()));
        assert_eq!(
            exited.stop,
            requested(StopRequest::InputClosed),
            "a failure named after the child exited did not end it"
        );
    }

    #[test]
    fn a_stop_frame_naming_a_malformed_host_failure_is_refused() {
        for failure in [
            json!(""),
            json!("has space"),
            json!(7),
            json!("x".repeat(129)),
        ] {
            let (_reader, mut writer) = UnixStream::pair().unwrap();
            let identity = identity();
            let mut state = live_session_state();
            let frame = Frame {
                kind: FrameKind::Abort,
                sequence: 2,
                identity: identity.clone(),
                metadata: metadata_map(json!({ "failure": failure })),
                payload: Vec::new(),
            };
            let error =
                process_host_frame(frame, &mut state, &identity, &mut writer, 1_000_000_000)
                    .unwrap_err();
            assert_eq!(
                error.to_string(),
                "dure_claude_process_relay_metadata_failure_invalid"
            );
            assert_eq!(state.stop, None);
        }
    }

    fn exited(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    fn signaled(signal: libc::c_int) -> ExitStatus {
        ExitStatus::from_raw(signal)
    }

    fn requested(request: StopRequest) -> Option<HostStop> {
        Some(HostStop {
            request,
            failure: None,
        })
    }

    fn failed(request: StopRequest, failure: &str) -> Option<HostStop> {
        Some(HostStop {
            request,
            failure: Some(failure.into()),
        })
    }

    #[test]
    fn only_a_stop_the_host_planned_leaves_a_normal_relay_status() {
        for (status, stop, exit_code) in [
            (exited(0), requested(StopRequest::InputClosed), 0),
            (exited(23), requested(StopRequest::InputClosed), 0),
            (signaled(libc::SIGTERM), requested(StopRequest::Abort), 0),
            (
                signaled(libc::SIGINT),
                requested(StopRequest::Signal(libc::SIGINT)),
                0,
            ),
            (
                exited(0),
                failed(
                    StopRequest::InputClosed,
                    "sdk_stream_failed:result_without_turn",
                ),
                HOST_FAILURE_EXIT_STATUS,
            ),
            (
                signaled(libc::SIGTERM),
                failed(StopRequest::Abort, "host_server_closed"),
                HOST_FAILURE_EXIT_STATUS,
            ),
            (exited(0), None, UNREQUESTED_CLEAN_EXIT_STATUS),
            (exited(23), None, 23),
            (signaled(libc::SIGKILL), None, 128 + libc::SIGKILL),
            (signaled(libc::SIGHUP), None, 128 + libc::SIGHUP),
        ] {
            let completion = RelayCompletion {
                status,
                stop,
                stderr: StderrTail::default(),
            };
            assert_eq!(completion.exit_code(), exit_code, "{completion}");
        }
    }

    #[test]
    fn the_completion_line_names_how_claude_ended_and_who_asked() {
        let line = |status, stop| {
            RelayCompletion {
                status,
                stop,
                stderr: StderrTail::default(),
            }
            .to_string()
        };
        assert_eq!(
            line(exited(0), None),
            "Claude exited with code 0 without a stop request from its host"
        );
        assert_eq!(
            line(signaled(libc::SIGKILL), None),
            "Claude was ended by SIGKILL without a stop request from its host"
        );
        assert_eq!(
            line(exited(0), requested(StopRequest::InputClosed)),
            "Claude exited with code 0 after its host closed its input"
        );
        assert_eq!(
            line(signaled(libc::SIGTERM), requested(StopRequest::Abort)),
            "Claude was ended by SIGTERM after its host aborted the session"
        );
        assert_eq!(
            line(
                signaled(libc::SIGTERM),
                requested(StopRequest::Signal(libc::SIGTERM))
            ),
            "Claude was ended by SIGTERM after its host sent SIGTERM"
        );
        assert_eq!(
            line(
                exited(0),
                failed(
                    StopRequest::InputClosed,
                    "sdk_stream_failed:result_without_turn"
                )
            ),
            "Claude exited with code 0 after its host closed its input on a host failure: \
             sdk_stream_failed:result_without_turn"
        );
    }

    /// How long a test waits for something it expects before it fails.
    const EXPECTED_WITHIN: Duration = Duration::from_secs(10);

    fn wait_until(what: &str, mut reached: impl FnMut() -> bool) {
        let deadline = Instant::now() + EXPECTED_WITHIN;
        while !reached() {
            assert!(Instant::now() < deadline, "{what} never happened");
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn process_exists(process_id: libc::pid_t) -> bool {
        // SAFETY: signal 0 only asks whether the process exists.
        unsafe { libc::kill(process_id, 0) == 0 }
    }

    /// One relay session against a real `/bin/sh` child, whose test acts for
    /// the SDK host after Ready. The child runs in `root`.
    struct LiveSession {
        host: UnixStream,
        from_relay: Receiver<HostEvent>,
        host_sequence: u64,
        claude: libc::pid_t,
        relay: thread::JoinHandle<Result<RelayCompletion, RelayError>>,
        root: tempfile::TempDir,
    }

    impl LiveSession {
        fn start(child_script: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            let command = root.path().join("claude");
            write_fixture_executable(&command, format!("#!/bin/sh\n{child_script}\n"));
            let metadata = fs::symlink_metadata(&command).unwrap();
            let launch = serde_json::to_vec(&json!({
                "command": command,
                "commandIdentity": {
                    "changedNanoseconds": metadata.ctime_nsec().to_string(),
                    "changedSeconds": metadata.ctime().to_string(),
                    "device": metadata.dev().to_string(),
                    "inode": metadata.ino().to_string(),
                    "modifiedNanoseconds": metadata.mtime_nsec().to_string(),
                    "modifiedSeconds": metadata.mtime().to_string(),
                    "sha256": format!("sha256:{}", "0".repeat(64)),
                    "size": metadata.len().to_string(),
                },
                "args": [],
                "cwd": root.path(),
                "env": {},
            }))
            .unwrap();
            let capability = "relay-session-capability-0123456789";
            let capability_file = root.path().join("relay-capability");
            fs::write(&capability_file, capability).unwrap();
            let (relay_stream, mut host) = UnixStream::pair().unwrap();
            let relay = thread::spawn(move || {
                run_session(relay_stream, &identity(), capability, &capability_file)
            });
            host.write_all(
                &Frame::encode(
                    FrameKind::Hello,
                    1,
                    &identity(),
                    metadata_map(json!({ "launchCapability": capability })),
                    &launch,
                )
                .unwrap(),
            )
            .unwrap();
            let from_relay = spawn_host_reader(host.try_clone().unwrap());
            let mut session = Self {
                host,
                from_relay,
                host_sequence: 1,
                claude: 0,
                relay,
                root,
            };
            let ready = session.frame();
            assert_eq!(ready.kind, FrameKind::Ready);
            let claude = ready.metadata["pid"].as_i64().unwrap();
            session.claude = claude.try_into().unwrap();
            session
        }

        fn send(&mut self, kind: FrameKind, metadata: Value) {
            self.host_sequence += 1;
            let frame = Frame::encode(
                kind,
                self.host_sequence,
                &identity(),
                metadata_map(metadata),
                &[],
            );
            self.host.write_all(&frame.unwrap()).unwrap();
        }

        fn frame(&mut self) -> Frame {
            match self.from_relay.recv_timeout(EXPECTED_WITHIN) {
                Ok(HostEvent::Frame(frame)) => frame,
                Ok(HostEvent::Closed) => panic!("relay closed before Exit"),
                Ok(HostEvent::Failed(error)) => panic!("{error}"),
                Err(_) => panic!("the relay sent nothing more"),
            }
        }

        /// Takes Claude's output into `output` until Exit, which it returns.
        /// `before_ack` runs with what has arrived before each chunk is
        /// acknowledged.
        fn output_until_exit(
            &mut self,
            output: &mut Vec<u8>,
            mut before_ack: impl FnMut(&mut Self, &[u8]),
        ) -> Frame {
            let deadline = Instant::now() + EXPECTED_WITHIN;
            loop {
                let frame = self.frame();
                assert!(Instant::now() < deadline, "the exit never came");
                match frame.kind {
                    FrameKind::Stdout => {
                        output.extend_from_slice(&frame.payload);
                        before_ack(self, output);
                        self.send(
                            FrameKind::StdoutAck,
                            json!({ "ackSequence": frame.sequence }),
                        );
                    }
                    FrameKind::Exit => {
                        assert!(frame.payload.is_empty(), "Claude's stderr reached its host");
                        return frame;
                    }
                    _ => {}
                }
            }
        }

        /// Waits until the relay has reaped Claude.
        fn wait_for_claudes_end(&self) {
            wait_until("Claude's end", || !process_exists(self.claude));
        }

        fn completion(self) -> RelayCompletion {
            self.relay.join().unwrap().unwrap()
        }
    }

    /// A process Claude started that outlives it. It ends with its test.
    struct Leftover(libc::pid_t);

    impl Leftover {
        /// The process a child script started last, once `LEFTOVER_STARTED`
        /// has named it.
        fn of(session: &LiveSession) -> Self {
            let named = session.root.path().join("leftover");
            wait_until("the leftover process", || named.exists());
            Self(fs::read_to_string(named).unwrap().trim().parse().unwrap())
        }
    }

    impl Drop for Leftover {
        fn drop(&mut self) {
            // SAFETY: the test started this process, and it runs until here.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }

    const LEFTOVER_STARTED: &str = "echo $! >leftover.new; mv leftover.new leftover";

    /// Runs one relay session against a real `/bin/sh` child. `host` acts for
    /// the SDK host after Ready; the session's completion is returned once
    /// the relay reports Exit.
    fn relay_session(child_script: &str, host: impl FnOnce(&mut UnixStream)) -> RelayCompletion {
        let mut session = LiveSession::start(child_script);
        host(&mut session.host);
        session.output_until_exit(&mut Vec::new(), |_, _| {});
        session.completion()
    }

    #[test]
    fn the_exit_diagnostic_keeps_claudes_status_and_last_stderr_lines_without_secrets() {
        let completion = relay_session(
            "printf 'starting\\nAuthorization: Bearer a1b2c3d4e5f6g7h8\\nANTHROPIC_API_KEY=sk-ant-a1B2c3D4e5F6g7H8i9J0k1L2\\nkey \\033[1msk-ant-b1C2d3E4f5G6h7I8j9K0l1M2\\033[0m\\nfatal: \\033[31mgone\\033[0m\\n' >&2\nexit 0",
            |_| {},
        );
        let diagnostic = completion.exit_diagnostic();
        assert_eq!(diagnostic.exit_code, Some(0));
        assert_eq!(diagnostic.signal, None);
        assert_eq!(
            diagnostic.stderr_tail,
            "starting\nAuthorization: Bearer [redacted]\nANTHROPIC_API_KEY=[redacted]\nkey [redacted]\nfatal: gone"
        );
        assert!(!diagnostic.stderr_truncated);
    }

    #[test]
    fn the_exit_diagnostic_names_the_signal_and_keeps_only_whole_lines_of_a_cut_tail() {
        let completion = relay_session(
            "awk 'BEGIN { for (i = 1; i <= 2000; i++) printf \"line %d of a long stderr\\n\", i > \"/dev/stderr\" }'\nkill -9 $$",
            |_| {},
        );
        let diagnostic = completion.exit_diagnostic();
        assert_eq!(diagnostic.exit_code, None);
        assert_eq!(diagnostic.signal.as_deref(), Some("SIGKILL"));
        assert!(diagnostic.stderr_truncated);
        let lines = diagnostic.stderr_tail.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 32);
        assert_eq!(lines[0], "line 1969 of a long stderr");
        assert_eq!(lines[31], "line 2000 of a long stderr");
    }

    #[test]
    fn a_child_that_exits_cleanly_on_its_own_is_not_a_normal_relay_end() {
        let completion = relay_session("exit 0", |_| {});
        assert_eq!(completion.stop, None);
        assert_eq!(completion.exit_code(), UNREQUESTED_CLEAN_EXIT_STATUS);
    }

    #[test]
    fn a_child_killed_outside_the_host_reports_its_signal() {
        let completion = relay_session("kill -9 $$", |_| {});
        assert_eq!(completion.stop, None);
        assert_eq!(completion.exit_code(), 128 + libc::SIGKILL);
    }

    #[test]
    fn a_child_that_ends_after_its_host_closes_input_is_a_normal_relay_end() {
        let completion = relay_session("read line\nexit 3", |host| {
            host.write_all(
                &Frame::encode(FrameKind::StdinEof, 2, &identity(), Map::new(), &[]).unwrap(),
            )
            .unwrap();
        });
        assert_eq!(completion.stop, requested(StopRequest::InputClosed));
        assert_eq!(completion.status.code(), Some(3));
        assert_eq!(completion.exit_code(), 0);
    }

    #[test]
    fn a_child_its_host_stops_on_a_host_failure_leaves_the_failure_status() {
        let completion = relay_session("read line\nexit 0", |host| {
            host.write_all(
                &Frame::encode(
                    FrameKind::StdinEof,
                    2,
                    &identity(),
                    metadata_map(json!({ "failure": "sdk_stream_failed:result_without_turn" })),
                    &[],
                )
                .unwrap(),
            )
            .unwrap();
        });
        assert_eq!(
            completion.stop,
            failed(
                StopRequest::InputClosed,
                "sdk_stream_failed:result_without_turn"
            )
        );
        assert_eq!(completion.status.code(), Some(0));
        assert_eq!(completion.exit_code(), HOST_FAILURE_EXIT_STATUS);
    }

    #[test]
    fn the_host_hears_of_claudes_exit_while_a_process_it_started_keeps_its_output_open() {
        for (shared, elsewhere, write_to) in [
            ("stdout", "2>/dev/null", ""),
            ("stderr", ">/dev/null", ">&2"),
        ] {
            // The leftover writes more than a pipe holds, and says so only if
            // every byte was taken.
            let mut session = LiveSession::start(&format!(
                "mkfifo gate\n\
                 sh -c 'read go <gate; head -c 200000 /dev/zero {write_to} && : >written; \
                 exec sleep 600' </dev/null {elsewhere} &\n\
                 {LEFTOVER_STARTED}\n\
                 printf 'last words'\nprintf 'last error' >&2\nexit 3"
            ));
            let leftover = Leftover::of(&session);
            let mut output = Vec::new();
            let exit = session.output_until_exit(&mut output, |_, _| {});
            assert_eq!(output, b"last words", "shared {shared}");
            assert_eq!(exit.metadata["code"], 3, "shared {shared}");
            assert!(
                matches!(
                    session.from_relay.recv_timeout(EXPECTED_WITHIN),
                    Ok(HostEvent::Closed)
                ),
                "the relay is done with its host after Exit"
            );

            assert!(process_exists(leftover.0), "shared {shared}");
            fs::write(session.root.path().join("gate"), "go\n").unwrap();
            let written = session.root.path().join("written");
            wait_until("the leftover's whole write", || written.exists());
            assert!(process_exists(leftover.0), "shared {shared}");
            assert!(
                !session.relay.is_finished(),
                "the relay's end would end what runs in its Hmux session"
            );

            drop(leftover);
            let completion = session.completion();
            assert_eq!(completion.status.code(), Some(3));
            assert_eq!(
                completion.stderr.bytes, b"last error",
                "what the leftover wrote is not Claude's last error"
            );
        }
    }

    #[test]
    fn a_process_that_never_stops_writing_does_not_hold_claudes_exit_back() {
        for to in ["2>/dev/null", ">&2"] {
            let mut session = LiveSession::start(&format!(
                "yes leftover </dev/null {to} &\n{LEFTOVER_STARTED}\nprintf 'last words'\nexit 0"
            ));
            let leftover = Leftover::of(&session);
            let mut output = Vec::new();
            session.output_until_exit(&mut output, |_, _| {});
            assert!(
                output.windows(10).any(|bytes| bytes == b"last words"),
                "yes {to}"
            );
            assert!(process_exists(leftover.0), "yes {to}");
            drop(leftover);
            session.completion();
        }
    }

    #[test]
    fn a_slow_host_gets_every_byte_claude_wrote_and_none_written_after_its_exit() {
        let mut session = LiveSession::start(&format!(
            "mkfifo gate\n\
             sh -c 'read go <gate; echo leftover && : >written; exec sleep 600' \
             </dev/null 2>/dev/null &\n\
             {LEFTOVER_STARTED}\n\
             printf 'first'\nhead -c 12000 /dev/zero\nprintf 'last'"
        ));
        let leftover = Leftover::of(&session);
        let mut output = Vec::new();
        let mut held = false;
        session.output_until_exit(&mut output, |session, _| {
            if std::mem::replace(&mut held, true) {
                return;
            }
            session.wait_for_claudes_end();
            // The relay answers this only after it took note of the exit it
            // reaped, and signals nobody.
            session.send(FrameKind::Signal, json!({ "signal": "SIGTERM" }));
            assert_eq!(session.frame().kind, FrameKind::SignalAck);
            fs::write(session.root.path().join("gate"), "go\n").unwrap();
            let written = session.root.path().join("written");
            wait_until("the leftover's write", || written.exists());
        });
        let expected = [&b"first"[..], &[0; 12000], b"last"].concat();
        assert!(output == expected, "{} bytes arrived", output.len());
        drop(leftover);
        assert_eq!(session.completion().stop, None);
    }

    #[test]
    fn a_claude_that_writes_a_lot_and_exits_at_once_reaches_a_slow_host_whole() {
        const LINES: usize = 125_000;
        let mut session = LiveSession::start(&format!(
            "awk 'BEGIN {{ for (i = 1; i <= {LINES}; i++) printf \"%07d\\n\", i }}'"
        ));
        let mut output = Vec::new();
        session.output_until_exit(&mut output, |session, arrived| {
            // What is left fits in the pipe, so Claude ends before its host
            // takes any of it.
            if LINES * 8 - arrived.len() <= 8 * 1024 {
                session.wait_for_claudes_end();
            }
        });
        let expected = (1..=LINES).fold(String::new(), |mut lines, line| {
            use std::fmt::Write;
            writeln!(lines, "{line:07}").unwrap();
            lines
        });
        assert!(
            output == expected.as_bytes(),
            "{} bytes arrived",
            output.len()
        );
        session.completion();
    }
}
