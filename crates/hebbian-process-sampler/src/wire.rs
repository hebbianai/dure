//! The frames between a sampler client and the daemon serving it: layout,
//! attestation, codecs, and stream IO bounded by a deadline.

use crate::census::{
    MAX_COMMAND_BYTES, MAX_COMMAND_TEXT_BYTES, MAX_PROCESS_RECORDS, OBSERVATION_SAMPLE_TIMEOUT,
    complete_snapshot_max_age_ms,
};
use crate::{
    AgentProcess, AgentProvider, ForegroundProcess, ProcessRecord, ProcessSnapshot,
    ProcessTreeUsage,
};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::prelude::AsRawFd;
use std::time::{Duration, Instant};

/// The one authority on which sampler wire protocol this build speaks.
///
/// The socket file name and the frame framing are both derived from it, and
/// they must never again be able to disagree. They already did: three
/// installed builds on this machine bind `process-sampler-v{1,2,3}.sock` while
/// all three still speak the original `HPS1` framing, because the path version
/// and the magic lived in two independent constants and were bumped
/// separately. A client then meets a daemon that answers the connect, cannot
/// decode the frame, and closes — a version mismatch wearing the costume of a
/// transport hiccup.
///
/// V11 keeps Hosts that compare program changes off a v10 peer, which
/// returns the same size quiet key but only compares pids and start times.
pub(crate) const PROTOCOL_VERSION: u32 = 11;
const REQUEST_MAGIC: &[u8; 4] = b"HPSQ";
const RESPONSE_MAGIC: &[u8; 4] = b"HPSP";
/// Sent by the server the moment it accepts, before it reads anything.
///
/// A versioned path cannot keep an incompatible peer away — it can only be
/// squatted, as it has been here. So the transport carries its own proof, the
/// same argument `hmux-host`'s `peer_attestation` makes for the session
/// transport: the peer states what it serves, and a client that cannot be
/// served learns *that*, instead of an anonymous EOF it will misread as
/// "not yet, ask again".
const ATTESTATION_MAGIC: &[u8; 4] = b"HPSA";
pub(crate) const ATTESTATION_BYTES: usize = 8;
pub(crate) const REQUEST_BYTES: usize = 20;
pub(crate) const RESPONSE_HEADER_BYTES: usize = 12;
const REQUEST_AGENT: u8 = 1;
const REQUEST_SNAPSHOT: u8 = 2;
const REQUEST_FOREGROUND: u8 = 3;
const REQUEST_FRESH_SNAPSHOT: u8 = 4;
const REQUEST_COMPLETE_SNAPSHOT: u8 = 5;
const REQUEST_TREE_USAGE: u8 = 6;
const STATUS_NONE: u8 = 0;
const STATUS_AGENT: u8 = 1;
const STATUS_UNAVAILABLE: u8 = 2;
const STATUS_SNAPSHOT: u8 = 3;
const STATUS_FOREGROUND: u8 = 4;
const STATUS_TREE_USAGE: u8 = 5;
const AGENT_PAYLOAD_BYTES: usize = 16;
const FOREGROUND_PAYLOAD_BYTES: usize = 16;
const TREE_USAGE_PAYLOAD_BYTES: usize = 20;
const MAX_RESPONSE_PAYLOAD_BYTES: usize =
    MAX_COMMAND_TEXT_BYTES * 3 + MAX_PROCESS_RECORDS * 16 + std::mem::size_of::<u64>() + 4;
pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// The provider's code in an agent frame. Codes are permanent: reusing one
/// makes an older client read a different provider, so a new provider always
/// takes the next free code.
fn provider_wire_code(provider: AgentProvider) -> u8 {
    match provider {
        AgentProvider::Claude => 1,
        AgentProvider::Codex => 2,
        AgentProvider::Kimi => 3,
        AgentProvider::Gemini => 4,
        AgentProvider::Cursor => 5,
        AgentProvider::Copilot => 6,
        AgentProvider::Opencode => 7,
        AgentProvider::Amp => 8,
        AgentProvider::Goose => 9,
        AgentProvider::Droid => 10,
        AgentProvider::Auggie => 11,
        AgentProvider::Grok => 12,
        AgentProvider::Hermes => 13,
        AgentProvider::QwenCode => 14,
        AgentProvider::Cline => 15,
        AgentProvider::Continue => 16,
        AgentProvider::Charm => 17,
        AgentProvider::Codebuff => 18,
        AgentProvider::Kilocode => 19,
        AgentProvider::Kiro => 20,
        AgentProvider::RovoDev => 21,
        AgentProvider::MistralVibe => 22,
        AgentProvider::Antigravity => 23,
        AgentProvider::Openclaude => 24,
        AgentProvider::Pi => 25,
        AgentProvider::OhMyPi => 26,
        AgentProvider::CommandCode => 27,
    }
}

/// An unknown code is `None`, so a daemon or client from another build never
/// reads a code as the wrong provider.
fn provider_from_wire_code(code: u8) -> Option<AgentProvider> {
    AgentProvider::ALL
        .iter()
        .copied()
        .find(|provider| provider_wire_code(*provider) == code)
}

/// Read the peer's protocol attestation before trusting anything it says.
pub(crate) fn verify_peer_attestation(
    stream: &mut UnixStream,
    deadline: Instant,
) -> io::Result<()> {
    let mut frame = [0_u8; ATTESTATION_BYTES];
    match read_exact_before(stream, &mut frame, deadline) {
        Ok(()) => {}
        // A peer that speaks this protocol always attests first, so a socket
        // that accepts and then closes is not a flaky connection — it is a
        // build that cannot decode our frames.
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "process sampler peer closed without attesting a protocol version; \
                     this build speaks v{PROTOCOL_VERSION}"
                ),
            ));
        }
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                format!("failed to read process sampler attestation: {error}"),
            ));
        }
    }
    if &frame[..4] != ATTESTATION_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "process sampler peer attested an unrecognised protocol; \
                 this build speaks v{PROTOCOL_VERSION}"
            ),
        ));
    }
    let peer_version = u32::from_be_bytes(frame[4..8].try_into().unwrap());
    if peer_version != PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "process sampler peer serves protocol v{peer_version}, \
                 this build speaks v{PROTOCOL_VERSION}"
            ),
        ));
    }
    Ok(())
}

pub(crate) fn encode_attestation() -> [u8; ATTESTATION_BYTES] {
    let mut bytes = [0_u8; ATTESTATION_BYTES];
    bytes[..4].copy_from_slice(ATTESTATION_MAGIC);
    bytes[4..8].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    bytes
}

pub(crate) fn read_exact_before(
    stream: &mut UnixStream,
    mut buffer: &mut [u8],
    deadline: Instant,
) -> io::Result<()> {
    stream.set_nonblocking(true)?;
    while !buffer.is_empty() {
        match stream.read(buffer) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "process sampler stream closed before the frame completed",
                ));
            }
            Ok(read) => {
                buffer = &mut buffer[read..];
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_for_io(stream, libc::POLLIN, deadline)?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(crate) fn write_all_before(
    stream: &mut UnixStream,
    mut buffer: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    stream.set_nonblocking(true)?;
    while !buffer.is_empty() {
        match stream.write(buffer) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "process sampler stream stopped accepting the frame",
                ));
            }
            Ok(written) => buffer = &buffer[written..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_for_io(stream, libc::POLLOUT, deadline)?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn wait_for_io(stream: &UnixStream, events: i16, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = remaining_timeout(deadline)?;
        let timeout_ms = i32::try_from(remaining.as_millis().max(1)).unwrap_or(i32::MAX);
        let mut descriptor = libc::pollfd {
            fd: stream.as_raw_fd(),
            events,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
        if result > 0 {
            if descriptor.revents & libc::POLLNVAL != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "process sampler stream descriptor became invalid",
                ));
            }
            return Ok(());
        }
        if result == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "process sampler frame deadline expired",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn remaining_timeout(deadline: Instant) -> io::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "process sampler frame deadline expired",
        ))
    } else {
        Ok(remaining)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SamplerRequest {
    Agent(u32),
    Foreground(u32),
    TreeUsage(u32),
    Snapshot,
    FreshSnapshot,
    CompleteSnapshot { required_pid: u32, max_age_ms: u32 },
}

impl SamplerRequest {
    /// How long a peer that has already attested may take to answer.
    ///
    /// Observation requests can wait on a census the peer is running. A slow
    /// census is not a wedged peer, and a peer that never attests still fails
    /// within `IO_TIMEOUT`.
    pub(crate) fn response_budget(self) -> Duration {
        match self {
            Self::Agent(_) | Self::Foreground(_) | Self::TreeUsage(_) | Self::Snapshot => {
                OBSERVATION_SAMPLE_TIMEOUT + IO_TIMEOUT
            }
            Self::FreshSnapshot | Self::CompleteSnapshot { .. } => IO_TIMEOUT,
        }
    }
}

pub(crate) fn encode_request(request: SamplerRequest) -> [u8; REQUEST_BYTES] {
    let mut bytes = [0_u8; REQUEST_BYTES];
    bytes[..4].copy_from_slice(REQUEST_MAGIC);
    bytes[4..8].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    match request {
        SamplerRequest::Agent(root_pid) => {
            bytes[8] = REQUEST_AGENT;
            bytes[12..16].copy_from_slice(&root_pid.to_be_bytes());
        }
        SamplerRequest::Foreground(root_pid) => {
            bytes[8] = REQUEST_FOREGROUND;
            bytes[12..16].copy_from_slice(&root_pid.to_be_bytes());
        }
        SamplerRequest::TreeUsage(root_pid) => {
            bytes[8] = REQUEST_TREE_USAGE;
            bytes[12..16].copy_from_slice(&root_pid.to_be_bytes());
        }
        SamplerRequest::Snapshot => bytes[8] = REQUEST_SNAPSHOT,
        SamplerRequest::FreshSnapshot => bytes[8] = REQUEST_FRESH_SNAPSHOT,
        SamplerRequest::CompleteSnapshot {
            required_pid,
            max_age_ms,
        } => {
            bytes[8] = REQUEST_COMPLETE_SNAPSHOT;
            bytes[12..16].copy_from_slice(&required_pid.to_be_bytes());
            bytes[16..20].copy_from_slice(&max_age_ms.to_be_bytes());
        }
    }
    bytes
}

pub(crate) fn decode_request(bytes: [u8; REQUEST_BYTES]) -> io::Result<SamplerRequest> {
    if &bytes[..4] != REQUEST_MAGIC
        || u32::from_be_bytes(bytes[4..8].try_into().unwrap()) != PROTOCOL_VERSION
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process sampler request magic",
        ));
    }
    match bytes[8] {
        REQUEST_AGENT | REQUEST_FOREGROUND | REQUEST_TREE_USAGE => {
            let root_pid = u32::from_be_bytes(bytes[12..16].try_into().unwrap());
            if root_pid == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler root pid",
                ));
            }
            Ok(match bytes[8] {
                REQUEST_AGENT => SamplerRequest::Agent(root_pid),
                REQUEST_FOREGROUND => SamplerRequest::Foreground(root_pid),
                _ => SamplerRequest::TreeUsage(root_pid),
            })
        }
        REQUEST_SNAPSHOT => Ok(SamplerRequest::Snapshot),
        REQUEST_FRESH_SNAPSHOT => Ok(SamplerRequest::FreshSnapshot),
        REQUEST_COMPLETE_SNAPSHOT => {
            let required_pid = u32::from_be_bytes(bytes[12..16].try_into().unwrap());
            if required_pid == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "complete process snapshot requires a nonzero process id",
                ));
            }
            let max_age_ms = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
            complete_snapshot_max_age_ms(Duration::from_millis(u64::from(max_age_ms)))?;
            Ok(SamplerRequest::CompleteSnapshot {
                required_pid,
                max_age_ms,
            })
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process sampler request operation",
        )),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SamplerResponse {
    None,
    Agent(AgentProcess),
    Foreground(ForegroundProcess),
    TreeUsage(ProcessTreeUsage),
    Snapshot(ProcessSnapshot),
    Unavailable,
}

pub(crate) fn encode_response(response: SamplerResponse) -> io::Result<Vec<u8>> {
    let (status, payload) = match response {
        SamplerResponse::None => (STATUS_NONE, Vec::new()),
        SamplerResponse::Unavailable => (STATUS_UNAVAILABLE, Vec::new()),
        SamplerResponse::Agent(process) => {
            let mut payload = vec![0_u8; AGENT_PAYLOAD_BYTES];
            payload[0] = provider_wire_code(process.provider);
            payload[4..8].copy_from_slice(&process.pid.to_be_bytes());
            payload[8..16].copy_from_slice(&process.start_time.to_be_bytes());
            (STATUS_AGENT, payload)
        }
        SamplerResponse::Foreground(process) => {
            let mut payload = vec![0_u8; FOREGROUND_PAYLOAD_BYTES];
            payload[4..8].copy_from_slice(&process.pid.to_be_bytes());
            payload[8..16].copy_from_slice(&process.start_time.to_be_bytes());
            (STATUS_FOREGROUND, payload)
        }
        SamplerResponse::TreeUsage(usage) => {
            let cpu_nanos = u64::try_from(usage.cpu_time.as_nanos()).unwrap_or(u64::MAX);
            let mut payload = vec![0_u8; TREE_USAGE_PAYLOAD_BYTES];
            payload[..4].copy_from_slice(&usage.process_count.to_be_bytes());
            payload[4..12].copy_from_slice(&cpu_nanos.to_be_bytes());
            payload[12..20].copy_from_slice(
                &usage
                    .quiet_key
                    .map_or(0, std::num::NonZeroU64::get)
                    .to_be_bytes(),
            );
            (STATUS_TREE_USAGE, payload)
        }
        SamplerResponse::Snapshot(snapshot) => {
            if snapshot.processes.len() > MAX_PROCESS_RECORDS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "process sampler snapshot has too many records",
                ));
            }
            let mut payload = Vec::new();
            payload.extend_from_slice(&snapshot.revision.to_be_bytes());
            payload.extend_from_slice(
                &u32::try_from(snapshot.processes.len())
                    .map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "process sampler snapshot record count overflow",
                        )
                    })?
                    .to_be_bytes(),
            );
            for process in snapshot.processes {
                let command = process.command.as_bytes();
                if process.pid == 0
                    || command.len() > MAX_COMMAND_BYTES
                    || payload
                        .len()
                        .checked_add(16 + command.len())
                        .is_none_or(|size| size > MAX_RESPONSE_PAYLOAD_BYTES)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid process sampler snapshot record",
                    ));
                }
                payload.extend_from_slice(&process.pid.to_be_bytes());
                payload.extend_from_slice(&process.parent_pid.to_be_bytes());
                payload.extend_from_slice(&process.session_id.to_be_bytes());
                payload.extend_from_slice(
                    &u32::try_from(command.len())
                        .map_err(|_| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "process sampler command length overflow",
                            )
                        })?
                        .to_be_bytes(),
                );
                payload.extend_from_slice(command);
            }
            (STATUS_SNAPSHOT, payload)
        }
    };
    let payload_bytes = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler response payload overflow",
        )
    })?;
    let mut bytes = Vec::with_capacity(RESPONSE_HEADER_BYTES + payload.len());
    bytes.extend_from_slice(RESPONSE_MAGIC);
    bytes.push(status);
    bytes.extend_from_slice(&[0_u8; 3]);
    bytes.extend_from_slice(&payload_bytes.to_be_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

pub(crate) fn declared_response_payload_bytes(
    header: [u8; RESPONSE_HEADER_BYTES],
) -> io::Result<usize> {
    if &header[..4] != RESPONSE_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process sampler response magic",
        ));
    }
    let payload_bytes = u32::from_be_bytes(header[8..12].try_into().unwrap()) as usize;
    if payload_bytes > MAX_RESPONSE_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler response payload is too large",
        ));
    }
    Ok(payload_bytes)
}

pub(crate) fn decode_response(
    header: [u8; RESPONSE_HEADER_BYTES],
    payload: &[u8],
) -> io::Result<SamplerResponse> {
    if declared_response_payload_bytes(header)? != payload.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler response payload length mismatch",
        ));
    }
    match header[4] {
        STATUS_NONE if payload.is_empty() => Ok(SamplerResponse::None),
        STATUS_UNAVAILABLE if payload.is_empty() => Ok(SamplerResponse::Unavailable),
        STATUS_AGENT => {
            if payload.len() != AGENT_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler agent payload length",
                ));
            }
            let provider = provider_from_wire_code(payload[0]).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler provider",
                )
            })?;
            let pid = u32::from_be_bytes(payload[4..8].try_into().unwrap());
            let start_time = u64::from_be_bytes(payload[8..16].try_into().unwrap());
            if pid == 0 || start_time == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler identity",
                ));
            }
            Ok(SamplerResponse::Agent(AgentProcess {
                pid,
                provider,
                start_time,
            }))
        }
        STATUS_FOREGROUND => {
            if payload.len() != FOREGROUND_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler foreground payload length",
                ));
            }
            let pid = u32::from_be_bytes(payload[4..8].try_into().unwrap());
            let start_time = u64::from_be_bytes(payload[8..16].try_into().unwrap());
            if pid == 0 || start_time == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler foreground identity",
                ));
            }
            Ok(SamplerResponse::Foreground(ForegroundProcess {
                pid,
                start_time,
            }))
        }
        STATUS_TREE_USAGE => {
            if payload.len() != TREE_USAGE_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler tree usage payload length",
                ));
            }
            let process_count = u32::from_be_bytes(payload[..4].try_into().unwrap());
            let cpu_nanos = u64::from_be_bytes(payload[4..12].try_into().unwrap());
            if process_count == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid process sampler tree usage without its root",
                ));
            }
            Ok(SamplerResponse::TreeUsage(ProcessTreeUsage {
                process_count,
                cpu_time: Duration::from_nanos(cpu_nanos),
                quiet_key: std::num::NonZeroU64::new(u64::from_be_bytes(
                    payload[12..20].try_into().unwrap(),
                )),
            }))
        }
        STATUS_SNAPSHOT => decode_process_snapshot(payload).map(SamplerResponse::Snapshot),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process sampler response status",
        )),
    }
}

fn decode_process_snapshot(payload: &[u8]) -> io::Result<ProcessSnapshot> {
    let mut offset = 0;
    let revision = read_u64(payload, &mut offset)?;
    let record_count = read_u32(payload, &mut offset)? as usize;
    if revision == 0 || record_count > MAX_PROCESS_RECORDS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process sampler snapshot header",
        ));
    }
    let mut processes = Vec::with_capacity(record_count);
    for _ in 0..record_count {
        let pid = read_u32(payload, &mut offset)?;
        let parent_pid = read_u32(payload, &mut offset)?;
        let session_id = read_u32(payload, &mut offset)?;
        let command_bytes = read_u32(payload, &mut offset)? as usize;
        if pid == 0 || command_bytes > MAX_COMMAND_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid process sampler snapshot record",
            ));
        }
        let command_end = offset.checked_add(command_bytes).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "process sampler snapshot command length overflow",
            )
        })?;
        let command = payload.get(offset..command_end).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated process sampler snapshot command",
            )
        })?;
        processes.push(ProcessRecord {
            pid,
            parent_pid,
            session_id,
            command: std::str::from_utf8(command)
                .map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "process sampler snapshot command is not UTF-8",
                    )
                })?
                .to_string(),
        });
        offset = command_end;
    }
    if offset != payload.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler snapshot has trailing bytes",
        ));
    }
    Ok(ProcessSnapshot {
        revision,
        processes,
    })
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> io::Result<u32> {
    let end = offset.checked_add(4).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler frame offset overflow",
        )
    })?;
    let value = u32::from_be_bytes(
        bytes
            .get(*offset..end)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated process sampler frame",
                )
            })?
            .try_into()
            .unwrap(),
    );
    *offset = end;
    Ok(value)
}

fn read_u64(bytes: &[u8], offset: &mut usize) -> io::Result<u64> {
    let end = offset.checked_add(8).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process sampler frame offset overflow",
        )
    })?;
    let value = u64::from_be_bytes(
        bytes
            .get(*offset..end)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated process sampler frame",
                )
            })?
            .try_into()
            .unwrap(),
    );
    *offset = end;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_provider_wire_code_is_unique_and_round_trips() {
        let mut wire_codes = HashSet::new();
        for provider in AgentProvider::ALL.iter().copied() {
            let code = provider_wire_code(provider);
            assert_ne!(code, 0, "{provider:?}");
            assert!(wire_codes.insert(code), "{provider:?} reuses code {code}");
            assert_eq!(provider_from_wire_code(code), Some(provider));
        }
        assert_eq!(provider_from_wire_code(0), None);
        assert_eq!(provider_from_wire_code(u8::MAX), None);
    }

    #[test]
    fn process_snapshot_wire_round_trips_bounded_records() {
        let response = SamplerResponse::Snapshot(ProcessSnapshot {
            revision: 42,
            processes: vec![
                ProcessRecord {
                    pid: 10,
                    parent_pid: 1,
                    session_id: 10,
                    command: "/bin/zsh -l".into(),
                },
                ProcessRecord {
                    pid: 11,
                    parent_pid: 10,
                    session_id: 10,
                    command: "/opt/hmux attach dev".into(),
                },
            ],
        });

        let encoded = encode_response(response.clone()).unwrap();
        let header: [u8; RESPONSE_HEADER_BYTES] =
            encoded[..RESPONSE_HEADER_BYTES].try_into().unwrap();
        assert_eq!(
            decode_response(header, &encoded[RESPONSE_HEADER_BYTES..]).unwrap(),
            response
        );
    }

    #[test]
    fn process_tree_usage_wire_round_trips() {
        assert_eq!(
            decode_request(encode_request(SamplerRequest::TreeUsage(4242))).unwrap(),
            SamplerRequest::TreeUsage(4242),
        );
        let response = SamplerResponse::TreeUsage(ProcessTreeUsage {
            process_count: 7,
            cpu_time: Duration::from_nanos(12_345_678_901),
            quiet_key: std::num::NonZeroU64::new(123),
        });
        let encoded = encode_response(response.clone()).unwrap();
        let header: [u8; RESPONSE_HEADER_BYTES] =
            encoded[..RESPONSE_HEADER_BYTES].try_into().unwrap();
        assert_eq!(
            decode_response(header, &encoded[RESPONSE_HEADER_BYTES..]).unwrap(),
            response,
        );

        let mut waiting = encoded.clone();
        waiting[RESPONSE_HEADER_BYTES + 12..].fill(0);
        assert!(matches!(
            decode_response(header, &waiting[RESPONSE_HEADER_BYTES..]).unwrap(),
            SamplerResponse::TreeUsage(ProcessTreeUsage {
                quiet_key: None,
                ..
            })
        ));

        // A tree always holds its root; an empty one is a corrupt answer.
        let mut empty = encoded.clone();
        empty[RESPONSE_HEADER_BYTES..RESPONSE_HEADER_BYTES + 4].fill(0);
        assert!(decode_response(header, &empty[RESPONSE_HEADER_BYTES..]).is_err());
    }

    #[test]
    fn foreground_process_wire_round_trips() {
        let response = SamplerResponse::Foreground(ForegroundProcess {
            pid: 26011,
            start_time: 42,
        });

        let encoded = encode_response(response.clone()).unwrap();
        let header: [u8; RESPONSE_HEADER_BYTES] =
            encoded[..RESPONSE_HEADER_BYTES].try_into().unwrap();
        assert_eq!(
            decode_response(header, &encoded[RESPONSE_HEADER_BYTES..]).unwrap(),
            response,
        );
    }

    #[test]
    fn oversized_snapshot_payload_is_rejected_before_allocation() {
        let mut header = [0_u8; RESPONSE_HEADER_BYTES];
        header[..4].copy_from_slice(RESPONSE_MAGIC);
        header[4] = STATUS_SNAPSHOT;
        header[8..12].copy_from_slice(
            &u32::try_from(MAX_RESPONSE_PAYLOAD_BYTES + 1)
                .unwrap()
                .to_be_bytes(),
        );

        let error = declared_response_payload_bytes(header).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
