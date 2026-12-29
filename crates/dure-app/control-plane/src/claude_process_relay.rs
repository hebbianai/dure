use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use dure_backend_client::FileState;
use dure_private_files::Entry;
use dure_team::redact::redact;
use hmux_runtime_contract::leave_provider_exit_diagnostic;
use hmux_session_protocol::exit::ProviderExitDiagnostic;
use hmux_session_protocol::provider_exit_diagnostic::PROVIDER_EXIT_STDERR_MAX_BYTES;
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[cfg(unix)]
#[path = "claude_process_relay/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "claude_process_relay/windows.rs"]
mod system;
use system::{
    ClaudeEnd, ClaudeOutput, ClaudeProcess, HostReader, HostWriter, SIGHUP, SIGINT, SIGKILL,
    SIGTERM, accept_host, claude_process, ended_by, hang_up, send_signal,
};

const MAGIC: &[u8; 4] = b"DCR1";
const PREFIX_BYTES: usize = 20;
const MAX_FRAME_BYTES: usize = 256 * 1024;
const MAX_METADATA_BYTES: usize = 16 * 1024;
const MAX_STREAM_BYTES: usize = 64 * 1024;
/// How much of Claude's stderr the relay keeps: twice what its exit
/// diagnostic shows, so a secret is taken out whole before that is cut.
pub(crate) const STDERR_TAIL_BYTES: usize = 2 * PROVIDER_EXIT_STDERR_MAX_BYTES;
const HOST_EVENT_CAPACITY: usize = 16;
const CHILD_EXIT_GRACE: Duration = Duration::from_secs(2);
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// The relay's exit status when Claude exited cleanly although its host never
/// asked it to stop (EX_UNAVAILABLE). Claude ends a host-driven session at
/// stdin EOF or on a host signal, so a clean exit with its input still open is
/// not a normal end of the session.
pub(crate) const UNREQUESTED_CLEAN_EXIT_STATUS: i32 = 69;
/// The relay's exit status when its host ended Claude on its own failure, for
/// example when its Claude driver failed on Claude's stream (EX_PROTOCOL). The
/// host asked for that stop but did not plan it, so Hmux records it as the
/// session's provider failure, and the completion line names the failure.
pub(crate) const HOST_FAILURE_EXIT_STATUS: i32 = 76;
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
pub(crate) enum StopRequest {
    InputClosed,
    Signal(i32),
    Abort,
}

/// How the host asked the relayed child to end while it still ran: its first
/// request, and the host failure that made it end the session, when one did.
/// Any stop frame may name the failure, since the host can learn of it after
/// it already asked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostStop {
    pub(crate) request: StopRequest,
    pub(crate) failure: Option<String>,
}

/// How the relayed Claude process ended. The relay is the provider process its
/// Hmux session supervises, so the relay's own exit status is all Hmux records
/// of that end.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelayCompletion {
    pub(crate) status: ExitStatus,
    pub(crate) stop: Option<HostStop>,
    pub(crate) stderr: StderrTail,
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
        match (self.status.code(), ended_by(self.status)) {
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
            signal_name(ended_by(self.status)).ok().flatten(),
            &String::from_utf8_lossy(&self.stderr.bytes),
            self.stderr.truncated,
            |text| redact(text).text,
        )
    }
}

impl std::fmt::Display for RelayCompletion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.status.code(), ended_by(self.status)) {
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

fn signal_label(signal: i32) -> String {
    match signal_name(Some(signal)) {
        Ok(Some(name)) => name.to_owned(),
        _ => format!("signal {signal}"),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RelayIdentity {
    runtime_generation: String,
    query_epoch: String,
    relay_id: String,
}

impl RelayIdentity {
    pub(crate) fn new(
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
pub(crate) enum FrameKind {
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
pub(crate) struct Frame {
    pub(crate) kind: FrameKind,
    pub(crate) sequence: u64,
    pub(crate) identity: RelayIdentity,
    pub(crate) metadata: Map<String, Value>,
    pub(crate) payload: Vec<u8>,
}

impl Frame {
    pub(crate) fn encode(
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

pub(crate) enum ReadFrame {
    Frame(Frame),
    Closed,
}

pub(crate) fn read_frame(stream: &mut impl Read) -> Result<ReadFrame, RelayError> {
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
    stream: &mut impl Write,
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
        let entry = Entry::at(path).map_err(|_| RelayError::contract("launch_command_invalid"))?;
        let state = FileState::of(&entry);
        let counted = |value: i64| {
            u64::try_from(value)
                .map_err(|_| RelayError::contract("launch_command_identity_invalid"))
        };
        // Node wrote the identity down. On Windows it gives the lower half of
        // the drive's number, as `state` does; another one may give all of it.
        let device = Self::decimal(&self.device)?;
        let device = if cfg!(windows) {
            device & u64::from(u32::MAX)
        } else {
            device
        };
        if !entry.metadata().is_file()
            || entry.is_link()
            || !crate::may_run(entry.metadata())
            || entry.others_may_write()
            || !entry.is_the_systems() && !entry.is_this_accounts()
            || entry.links() != 1
            || state.device != device
            || state.inode != Self::decimal(&self.inode)?
            || state.size != Self::decimal(&self.size)?
            || counted(state.changed_seconds)? != Self::decimal(&self.changed_seconds)?
            || counted(state.changed_nanoseconds)? != Self::decimal(&self.changed_nanoseconds)?
            || counted(state.modified_seconds)? != Self::decimal(&self.modified_seconds)?
            || counted(state.modified_nanoseconds)? != Self::decimal(&self.modified_nanoseconds)?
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
pub(crate) struct LaunchSpecification {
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
        specification.command = dunce::canonicalize(&specification.command)
            .map_err(|_| RelayError::contract("launch_command_invalid"))?;
        specification.cwd = dunce::canonicalize(&specification.cwd)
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
        #[cfg(unix)]
        let host_launch_socket =
            std::env::var_os(hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV);
        self.build_command(
            #[cfg(unix)]
            host_launch_socket.as_deref(),
        )
        .spawn()
        .map_err(|_| RelayError::contract("child_spawn_failed"))
    }

    pub(crate) fn build_command(
        self,
        #[cfg(unix)] host_launch_socket: Option<&std::ffi::OsStr>,
    ) -> Command {
        let mut command = Command::new(self.command);
        command.args(self.args).current_dir(self.cwd).env_clear();
        // Windows' own libraries need these, and Node, which starts Claude
        // where there is no relay, adds them to a launch that names none.
        #[cfg(windows)]
        command.envs(
            ["SystemRoot", "SystemDrive", "windir"]
                .into_iter()
                .filter_map(|name| Some((name, std::env::var_os(name)?))),
        );
        command
            .envs(self.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // On Unix, a managed Host exposes its own normal-priority backend
        // launcher socket to this relay; pass it through to Claude after
        // `self.env` so `dure` commands run by the agent start the local
        // backend at normal priority too (#4860), and `self.env` cannot supply
        // a foreign socket.
        #[cfg(unix)]
        match host_launch_socket {
            Some(socket) => {
                command.env(
                    hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV,
                    socket,
                );
            }
            None => {
                command.env_remove(hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV);
            }
        }
        command
    }
}

pub(crate) enum HostEvent {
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
pub(crate) struct StderrTail {
    pub(crate) bytes: Vec<u8>,
    truncated: bool,
}

struct ChildGuard {
    child: Child,
    process: ClaudeProcess,
}

impl ChildGuard {
    fn new(mut child: Child) -> Result<Self, RelayError> {
        match claude_process(&child) {
            Ok(process) => Ok(Self { child, process }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        terminate_child(&mut self.child, &self.process);
    }
}

fn read_capability(path: &Path) -> Result<String, RelayError> {
    let entry = Entry::at(path).map_err(|_| RelayError::contract("capability_file_invalid"))?;
    let metadata = entry.metadata();
    if !metadata.is_file() || !entry.owner_only() || metadata.len() > 512 {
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

pub(crate) fn spawn_host_reader(mut stream: HostReader) -> Receiver<HostEvent> {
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

pub(crate) fn append_stderr(tail: &mut Vec<u8>, bytes: &[u8], truncated: &mut bool) {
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

pub(crate) fn metadata_sequence(
    metadata: &Map<String, Value>,
    key: &str,
) -> Result<u64, RelayError> {
    metadata
        .get(key)
        .and_then(Value::as_u64)
        .filter(|value| *value > 0 && *value < (1_u64 << 53))
        .ok_or_else(|| RelayError::contract(format!("metadata_{key}_invalid")))
}

pub(crate) fn metadata_map(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn next_sequence(sequence: &mut u64) -> Result<u64, RelayError> {
    *sequence = sequence
        .checked_add(1)
        .filter(|value| *value < (1_u64 << 53))
        .ok_or_else(|| RelayError::contract("sequence_exhausted"))?;
    Ok(*sequence)
}

fn unix_signal(name: &str) -> Option<i32> {
    match name {
        "SIGHUP" => Some(SIGHUP),
        "SIGINT" => Some(SIGINT),
        "SIGKILL" => Some(SIGKILL),
        "SIGTERM" => Some(SIGTERM),
        _ => None,
    }
}

/// The name the host reads, which knows no other.
fn signal_name(signal: Option<i32>) -> Result<Option<&'static str>, RelayError> {
    signal
        .map(|signal| {
            system::signal_name(signal).ok_or_else(|| RelayError::contract("child_signal_unknown"))
        })
        .transpose()
}

fn terminate_child(child: &mut Child, process: &ClaudeProcess) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let _ = send_signal(process, SIGTERM);
    let deadline = Instant::now() + CHILD_EXIT_GRACE;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(POLL_INTERVAL);
    }
    let _ = send_signal(process, SIGKILL);
    let _ = child.wait();
}

fn send_error(stream: &mut impl Write, sequence: &mut u64, identity: &RelayIdentity, reason: &str) {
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

pub(crate) struct RelaySessionState {
    pub(crate) expected_host_sequence: u64,
    pub(crate) relay_sequence: u64,
    pub(crate) child_stdin: Option<ChildStdin>,
    pub(crate) pending_stdout: Option<(u64, SyncSender<()>)>,
    pub(crate) child_exited: bool,
    pub(crate) stop: Option<HostStop>,
}

impl RelaySessionState {
    /// A request that reaches a child which already exited did not end it.
    /// The first request stays, and the first host failure a stop frame names
    /// is added to it.
    pub(crate) fn record_stop_request(&mut self, request: StopRequest, failure: Option<String>) {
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

pub(crate) fn process_host_frame(
    frame: Frame,
    state: &mut RelaySessionState,
    identity: &RelayIdentity,
    writer: &mut impl Write,
    process: &ClaudeProcess,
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
                send_signal(process, signal)?;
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
                send_signal(process, SIGTERM)?;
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

pub(crate) fn run_session(
    mut reader: HostReader,
    mut stream: HostWriter,
    identity: &RelayIdentity,
    capability: &str,
    capability_file: &Path,
) -> Result<RelayCompletion, RelayError> {
    let hello = match read_frame(&mut reader)? {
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
    let mut child = ChildGuard::new(launch.spawn()?)?;
    let process = ClaudeProcess::clone(&child.process);
    let process_id = child.child.id();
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
    let (stdout, stderr, claude_end) = ClaudeEnd::watch(stdout, stderr)?;
    let mut claude_end = Some(claude_end);
    let stdout_events = spawn_stdout_reader(stdout);
    let stderr_events = spawn_stderr_reader(stderr);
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
                    terminate_child(&mut child.child, &process);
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
            let signal = signal_name(ended_by(status))?;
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
            hang_up(&mut stream);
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
                    process_host_frame(frame, &mut state, identity, &mut stream, &process)
                {
                    send_error(
                        &mut stream,
                        &mut state.relay_sequence,
                        identity,
                        "protocol_violation",
                    );
                    terminate_child(&mut child.child, &process);
                    return Err(error);
                }
            }
            Ok(HostEvent::Closed) => {
                terminate_child(&mut child.child, &process);
                return Err(RelayError::contract("host_disconnected"));
            }
            Ok(HostEvent::Failed(error)) => {
                terminate_child(&mut child.child, &process);
                return Err(error);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                terminate_child(&mut child.child, &process);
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
    let (reader, writer) = accept_host(&options.endpoint, &capability)?;
    let completion = run_session(
        reader,
        writer,
        &options.identity,
        &capability,
        &options.capability_file,
    )?;
    // Without it, Hmux records the session's failure all the same.
    let _ = leave_provider_exit_diagnostic(&completion.exit_diagnostic());
    Ok(completion)
}
