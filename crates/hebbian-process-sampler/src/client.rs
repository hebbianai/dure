//! The client: asks the socket peer, starts a daemon when nobody serves the
//! socket, and falls back to a private census when the peer cannot serve this
//! build.

use crate::census::{
    LiveProcessSource, MAX_OBSERVATION_STALENESS, ProcessSource, SharedSamplerState,
    complete_snapshot_max_age_ms,
};
use crate::os::process_start_time;
use crate::server::serve;
use crate::wire::{
    IO_TIMEOUT, PROTOCOL_VERSION, RESPONSE_HEADER_BYTES, SamplerRequest, SamplerResponse,
    declared_response_payload_bytes, decode_response, encode_request, read_exact_before,
    verify_peer_attestation, write_all_before,
};
use crate::{AgentProcess, ForegroundProcess, ProcessSnapshot, ProcessTreeUsage};
use fs2::FileExt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How old a cached process table may be when the host-default sampler
/// answers from it.
pub const DEFAULT_FRESHNESS: Duration = Duration::from_millis(500);
/// Bound consecutive timeouts or unavailable replies before deferring peer probes.
const MAX_UNRESPONSIVE_ATTEMPTS: u32 = 3;
pub(crate) const PEER_RECOVERY_INTERVAL: Duration = MAX_OBSERVATION_STALENESS;
/// How often one sampler may repeat a private census for ordinary observation.
///
/// Peers stop serving together when a machine is busy, so every Host falls back
/// at once. Sampling privately at the shared freshness turned that into one
/// full census per Host per poll, which kept the machine busy. A sampler's first
/// private census is immediate, so one-shot callers are still answered.
const LOCAL_FALLBACK_FRESHNESS: Duration = PEER_RECOVERY_INTERVAL;

/// Announced at most once per process — see `announce_local_fallback`.
static LOCAL_FALLBACK_ANNOUNCED: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct SharedProcessSampler {
    paths: SamplerPaths,
    freshness: Duration,
    source: Arc<dyn ProcessSource>,
    fallback: Arc<LocalFallback>,
}

/// The private sampler this process falls back to when the socket peer will
/// not serve it.
///
/// The shared daemon is a *performance* optimisation — one census shared
/// between processes — and `SharedSamplerState` already does the whole job
/// in-process. Correctness must therefore never depend on winning the socket:
/// the peer holding it may be another checkout's live session, which we are
/// not entitled to evict.
#[derive(Default)]
struct LocalFallback {
    state: Mutex<Option<Arc<SharedSamplerState>>>,
    reason: Mutex<Option<String>>,
    retry_after: Mutex<Option<Instant>>,
    unresponsive_attempts: AtomicU32,
}

impl std::fmt::Debug for SharedProcessSampler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedProcessSampler")
            .field("runtime_dir", &self.paths.runtime_dir)
            .field("freshness", &self.freshness)
            .finish_non_exhaustive()
    }
}

impl SharedProcessSampler {
    pub fn host_default() -> io::Result<Self> {
        Self::with_runtime_dir(default_runtime_dir()?)
    }

    pub fn with_runtime_dir(runtime_dir: PathBuf) -> io::Result<Self> {
        Self::with_source(runtime_dir, DEFAULT_FRESHNESS, Arc::new(LiveProcessSource))
    }

    fn with_source(
        runtime_dir: PathBuf,
        freshness: Duration,
        source: Arc<dyn ProcessSource>,
    ) -> io::Result<Self> {
        let paths = SamplerPaths::prepare(runtime_dir)?;
        Ok(Self {
            paths,
            freshness,
            source,
            fallback: Arc::new(LocalFallback::default()),
        })
    }

    pub fn agent_process(&self, root_pid: u32) -> io::Result<Option<AgentProcess>> {
        if root_pid == 0 {
            return Ok(None);
        }
        match self.exchange(SamplerRequest::Agent(root_pid))? {
            PeerOutcome::Answered(response) => self.validate_agent_response(response),
            PeerOutcome::Unusable(state) => state.agent_process(root_pid),
        }
    }

    pub fn process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        match self.exchange(SamplerRequest::Snapshot)? {
            PeerOutcome::Answered(response) => self.validate_snapshot_response(response),
            PeerOutcome::Unusable(state) => state.process_snapshot(),
        }
    }

    /// Performs a new, bounded OS process census and returns only that census.
    ///
    /// Unlike [`Self::process_snapshot`], this request is never satisfied from
    /// the normal freshness cache. A concurrent census, a source failure, or
    /// an internally truncated record set returns an error so destructive
    /// callers can fail closed.
    pub fn fresh_process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        match self.exchange(SamplerRequest::FreshSnapshot)? {
            PeerOutcome::Answered(response) => self.validate_snapshot_response(response),
            PeerOutcome::Unusable(state) => state.fresh_process_snapshot(),
        }
    }

    /// Returns a recent, complete census while coalescing concurrent callers.
    ///
    /// This is for destructive callers that perform their own stronger
    /// linearization check immediately before mutation. A cached result is
    /// returned only when it is no older than `max_age`, contains
    /// `required_pid`, came from a successful complete census, and no later
    /// sampling failure invalidated it. Waiters are bounded and fail closed.
    pub fn complete_process_snapshot_containing(
        &self,
        required_pid: u32,
        max_age: Duration,
    ) -> io::Result<ProcessSnapshot> {
        if required_pid == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "complete process snapshot requires a nonzero process id",
            ));
        }
        let max_age_ms = complete_snapshot_max_age_ms(max_age)?;
        match self.exchange(SamplerRequest::CompleteSnapshot {
            required_pid,
            max_age_ms,
        })? {
            PeerOutcome::Answered(response) => self.validate_snapshot_response(response),
            PeerOutcome::Unusable(state) => {
                state.complete_process_snapshot_containing(required_pid, max_age)
            }
        }
    }

    pub fn foreground_process(&self, root_pid: u32) -> io::Result<Option<ForegroundProcess>> {
        if root_pid == 0 {
            return Ok(None);
        }
        match self.exchange(SamplerRequest::Foreground(root_pid))? {
            PeerOutcome::Answered(response) => self.validate_foreground_response(response),
            PeerOutcome::Unusable(state) => state.foreground_process(root_pid),
        }
    }

    /// The size and CPU time of the process tree under `root_pid`, from the
    /// shared census's parent links and each member's own counters. `None`
    /// when the root is no longer running.
    pub fn process_tree_usage(&self, root_pid: u32) -> io::Result<Option<ProcessTreeUsage>> {
        if root_pid == 0 {
            return Ok(None);
        }
        match self.exchange(SamplerRequest::TreeUsage(root_pid))? {
            PeerOutcome::Answered(response) => Self::validate_tree_usage_response(response),
            PeerOutcome::Unusable(state) => state.process_tree_usage(root_pid),
        }
    }

    /// Why this peer, if any, is not being used.
    ///
    /// Callers and tests need the *reason* a shared sampler stopped being
    /// shared; the old code turned it into an `Err` that every caller flattened
    /// away, which is how a permanent protocol mismatch came to look exactly
    /// like "this pid is not an agent".
    #[must_use]
    pub fn degraded_peer_reason(&self) -> Option<String> {
        self.fallback.reason.lock().ok()?.clone()
    }

    /// One round trip, classified.
    ///
    /// Three outcomes have to stay distinguishable: the peer answered, the peer
    /// will not serve this build (fall back locally), or something transient
    /// went wrong (report it). Collapsing the middle one into either of the
    /// others is the defect this function exists to prevent.
    fn exchange(&self, request: SamplerRequest) -> io::Result<PeerOutcome> {
        if let Some(state) = self.cooling_down_fallback()? {
            return Ok(PeerOutcome::Unusable(state));
        }
        let first = match self.request(request) {
            Ok(response) => return self.peer_response(response),
            Err(error) => error,
        };
        if is_peer_unusable(&first) {
            return self.degrade(&first).map(PeerOutcome::Unusable);
        }
        if !is_owner_recovery_error(&first) {
            return Err(first);
        }
        self.ensure_server()?;
        match self.request(request) {
            Ok(response) => self.peer_response(response),
            // Ownership recovery already ran and the peer still will not
            // answer, so retrying on the caller's next poll would only repeat
            // this. `ensure_server` cannot dislodge a live peer by design —
            // it may belong to another checkout's session — so serve locally.
            Err(second) if is_peer_unusable(&second) || is_owner_recovery_error(&second) => {
                self.degrade(&second).map(PeerOutcome::Unusable)
            }
            Err(second) => Err(second),
        }
    }

    fn peer_response(&self, response: SamplerResponse) -> io::Result<PeerOutcome> {
        if matches!(response, SamplerResponse::Unavailable) {
            // A compatible, live owner can still be unable to observe processes.
            // Treating its refusal as recovery strands one-shot callers (such as
            // file routing) behind that owner indefinitely. Use our bounded local
            // source with the same fresh/complete validation, without evicting the
            // peer or interpreting unavailability as an empty process table.
            return self
                .degrade(&io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "shared process sampler is temporarily unavailable",
                ))
                .map(PeerOutcome::Unusable);
        }
        self.peer_responded()?;
        Ok(PeerOutcome::Answered(response))
    }

    fn cooling_down_fallback(&self) -> io::Result<Option<Arc<SharedSamplerState>>> {
        let mut retry_after = self
            .fallback
            .retry_after
            .lock()
            .map_err(|_| io::Error::other("process sampler recovery lock is poisoned"))?;
        let Some(deadline) = *retry_after else {
            return Ok(None);
        };
        let now = Instant::now();
        if now >= deadline {
            // The next ordinary request owns the probe. Concurrent callers
            // keep using local observation until it answers; no timer or
            // extra request is needed to return to shared sampling.
            *retry_after = Some(now + PEER_RECOVERY_INTERVAL);
            return Ok(None);
        }
        self.local_state().map(Some)
    }

    fn peer_responded(&self) -> io::Result<()> {
        self.fallback
            .unresponsive_attempts
            .store(0, Ordering::SeqCst);
        let mut retry_after = self
            .fallback
            .retry_after
            .lock()
            .map_err(|_| io::Error::other("process sampler recovery lock is poisoned"))?;
        if retry_after.take().is_some() {
            *self.fallback.reason.lock().map_err(|_| {
                io::Error::other("process sampler fallback reason lock is poisoned")
            })? = None;
            *self.fallback.state.lock().map_err(|_| {
                io::Error::other("process sampler fallback state lock is poisoned")
            })? = None;
        }
        Ok(())
    }

    fn local_state(&self) -> io::Result<Arc<SharedSamplerState>> {
        let mut state = self
            .fallback
            .state
            .lock()
            .map_err(|_| io::Error::other("process sampler fallback state lock is poisoned"))?;
        Ok(Arc::clone(state.get_or_insert_with(|| {
            Arc::new(SharedSamplerState::new(
                self.freshness.max(LOCAL_FALLBACK_FRESHNESS),
                Arc::clone(&self.source),
            ))
        })))
    }

    fn degrade(&self, error: &io::Error) -> io::Result<Arc<SharedSamplerState>> {
        let defer_peer = error.kind() == io::ErrorKind::Unsupported
            || self
                .fallback
                .unresponsive_attempts
                .fetch_add(1, Ordering::SeqCst)
                + 1
                >= MAX_UNRESPONSIVE_ATTEMPTS;
        if defer_peer {
            *self
                .fallback
                .retry_after
                .lock()
                .map_err(|_| io::Error::other("process sampler recovery lock is poisoned"))? =
                Some(Instant::now() + PEER_RECOVERY_INTERVAL);
            let reason = format!(
                "{} is served by a peer this build cannot use: {error}",
                self.paths.socket.display()
            );
            if let Ok(mut slot) = self.fallback.reason.lock() {
                *slot = Some(reason.clone());
            }
            announce_local_fallback(&reason);
        }
        self.local_state()
    }

    fn request(&self, request: SamplerRequest) -> io::Result<SamplerResponse> {
        let mut stream = UnixStream::connect(&self.paths.socket)?;
        let deadline = Instant::now() + IO_TIMEOUT;
        write_all_before(&mut stream, &encode_request(request), deadline).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("failed to write process sampler request: {error}"),
            )
        })?;
        verify_peer_attestation(&mut stream, deadline)?;

        let deadline = Instant::now() + request.response_budget();
        let mut header = [0_u8; RESPONSE_HEADER_BYTES];
        read_exact_before(&mut stream, &mut header, deadline).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("failed to read process sampler response header: {error}"),
            )
        })?;
        let payload_bytes = declared_response_payload_bytes(header)?;
        let mut payload = vec![0_u8; payload_bytes];
        read_exact_before(&mut stream, &mut payload, deadline).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("failed to read process sampler response payload: {error}"),
            )
        })?;
        decode_response(header, &payload)
    }

    fn validate_agent_response(
        &self,
        response: SamplerResponse,
    ) -> io::Result<Option<AgentProcess>> {
        match response {
            SamplerResponse::None => Ok(None),
            SamplerResponse::Unavailable => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "shared process sampler is temporarily unavailable",
            )),
            SamplerResponse::Agent(process) => {
                if process_start_time(process.pid) != Some(process.start_time) {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "shared process sampler returned a stale process instance",
                    ));
                }
                Ok(Some(process))
            }
            SamplerResponse::Snapshot(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared process sampler returned a snapshot for an agent request",
            )),
            SamplerResponse::Foreground(_) | SamplerResponse::TreeUsage(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared process sampler returned the wrong result for an agent request",
            )),
        }
    }

    fn validate_snapshot_response(&self, response: SamplerResponse) -> io::Result<ProcessSnapshot> {
        match response {
            SamplerResponse::Snapshot(snapshot) => Ok(snapshot),
            SamplerResponse::Unavailable => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "shared process sampler is temporarily unavailable",
            )),
            SamplerResponse::None
            | SamplerResponse::Agent(_)
            | SamplerResponse::Foreground(_)
            | SamplerResponse::TreeUsage(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared process sampler returned the wrong result for a snapshot request",
            )),
        }
    }

    fn validate_foreground_response(
        &self,
        response: SamplerResponse,
    ) -> io::Result<Option<ForegroundProcess>> {
        match response {
            SamplerResponse::None => Ok(None),
            SamplerResponse::Unavailable => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "shared process sampler is temporarily unavailable",
            )),
            SamplerResponse::Foreground(process) => {
                if process_start_time(process.pid) != Some(process.start_time) {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "shared process sampler returned a stale foreground process",
                    ));
                }
                Ok(Some(process))
            }
            SamplerResponse::Agent(_)
            | SamplerResponse::Snapshot(_)
            | SamplerResponse::TreeUsage(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared process sampler returned the wrong result for a foreground request",
            )),
        }
    }

    fn validate_tree_usage_response(
        response: SamplerResponse,
    ) -> io::Result<Option<ProcessTreeUsage>> {
        match response {
            SamplerResponse::None => Ok(None),
            SamplerResponse::TreeUsage(usage) => Ok(Some(usage)),
            SamplerResponse::Unavailable => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "shared process sampler is temporarily unavailable",
            )),
            SamplerResponse::Agent(_)
            | SamplerResponse::Foreground(_)
            | SamplerResponse::Snapshot(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared process sampler returned the wrong result for a tree usage request",
            )),
        }
    }

    fn ensure_server(&self) -> io::Result<()> {
        let lock = self.paths.open_lock()?;
        FileExt::lock_exclusive(&lock)?;

        if UnixStream::connect(&self.paths.socket).is_ok() {
            FileExt::unlock(&lock)?;
            return Ok(());
        }
        self.paths.remove_stale_socket()?;
        let listener = UnixListener::bind(&self.paths.socket)?;
        fs::set_permissions(&self.paths.socket, fs::Permissions::from_mode(0o600))?;

        let expected_uid = effective_uid();
        let freshness = self.freshness;
        let source = Arc::clone(&self.source);
        thread::Builder::new()
            .name("hebbian-process-sampler".into())
            .spawn(move || serve(listener, expected_uid, freshness, source))
            .inspect_err(|_| {
                let _ = fs::remove_file(&self.paths.socket);
            })?;
        FileExt::unlock(&lock)
    }
}

#[derive(Clone, Debug)]
struct SamplerPaths {
    runtime_dir: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
}

impl SamplerPaths {
    fn prepare(runtime_dir: PathBuf) -> io::Result<Self> {
        if !runtime_dir.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process sampler runtime directory must be absolute",
            ));
        }
        fs::create_dir_all(&runtime_dir)?;
        let metadata = fs::symlink_metadata(&runtime_dir)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != effective_uid()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "process sampler runtime directory is not owned by the current user",
            ));
        }
        if metadata.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700))?;
        }
        // Derived, never spelled out: a hand-written "v2" here is exactly how
        // the path drifted away from the framing it is supposed to describe.
        Ok(Self {
            socket: runtime_dir.join(format!("process-sampler-v{PROTOCOL_VERSION}.sock")),
            lock: runtime_dir.join(format!("process-sampler-v{PROTOCOL_VERSION}.lock")),
            runtime_dir,
        })
    }

    fn open_lock(&self) -> io::Result<File> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.lock)?;
        let metadata = lock.metadata()?;
        if !metadata.is_file() || metadata.uid() != effective_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "process sampler startup lock is not owned by the current user",
            ));
        }
        Ok(lock)
    }

    fn remove_stale_socket(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.socket) {
            Ok(metadata)
                if metadata.file_type().is_socket() && metadata.uid() == effective_uid() =>
            {
                fs::remove_file(&self.socket)
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to replace an unsafe process sampler socket path",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn default_runtime_dir() -> io::Result<PathBuf> {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let runtime_dir = PathBuf::from(runtime_dir);
        if runtime_dir.is_absolute() {
            return Ok(runtime_dir.join("hebbian"));
        }
    }
    Ok(std::env::temp_dir().join(format!("hebbian-runtime-{}", effective_uid())))
}

fn effective_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// A peer that answered the connect but will not produce answers for us.
///
/// `Unsupported` is a proven protocol mismatch; `TimedOut` is a peer that
/// accepted and then went silent. Both used to reach the caller as an opaque
/// `Err` that every call site flattened into "no agent here", which is how a
/// sub-millisecond, permanent failure surfaced fifteen seconds later as an
/// unrelated deadline.
fn is_peer_unusable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::TimedOut
    )
}

/// Say it once, name the socket, then stop.
///
/// Silence here cost a red `main` and a misattributed commit: the detection
/// loop retried every 750 ms forever and never told anyone why nothing came
/// back. Once is enough — repeating it every poll would be its own noise.
fn announce_local_fallback(reason: &str) {
    if !LOCAL_FALLBACK_ANNOUNCED.swap(true, Ordering::SeqCst) {
        eprintln!(
            "hebbian-process-sampler: {reason}; using a private process sample for this process"
        );
    }
}

fn is_owner_recovery_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
    ) || matches!(
        error.raw_os_error(),
        Some(libc::ENOTSOCK | libc::EPROTOTYPE)
    )
}

/// What one round trip with the socket peer produced.
enum PeerOutcome {
    Answered(SamplerResponse),
    Unusable(Arc<SharedSamplerState>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::census::{MAX_COMPLETE_SNAPSHOT_AGE, ProcessTable, TerminalProcessGroups};
    use crate::os::process_cpu_time;
    use crate::server::MAX_SAMPLER_WORKERS;
    use crate::test_sources::*;
    use crate::wire::{
        ATTESTATION_BYTES, REQUEST_BYTES, decode_request, encode_attestation, encode_response,
    };
    use crate::{AgentProvider, ProcessRecord};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::sync::atomic::AtomicUsize;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn shared_sampler_reports_the_live_members_of_a_process_tree() {
        let runtime = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        // The census also lists a member that has already exited; it must
        // drop out rather than count.
        let exited = std::process::Command::new("true")
            .spawn()
            .and_then(|mut process| {
                let id = process.id();
                process.wait().map(|_| id)
            })
            .unwrap();
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                children: HashMap::from([(pid, vec![child.id(), exited])]),
                ..ProcessTable::default()
            },
        });
        let sampler = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source,
        )
        .unwrap();

        let usage = sampler.process_tree_usage(pid).unwrap().unwrap();
        assert_eq!(usage.process_count, 2);
        assert!(usage.cpu_time >= process_cpu_time(child.id()).unwrap());
        assert_eq!(sampler.process_tree_usage(exited).unwrap(), None);
        assert_eq!(sampler.process_tree_usage(0).unwrap(), None);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn clients_share_one_fresh_process_sample() {
        let runtime = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                children: HashMap::new(),
                agents: HashMap::from([(pid, AgentProvider::Codex)]),
                terminal_groups: HashMap::new(),
                records: vec![ProcessRecord {
                    pid,
                    parent_pid: 1,
                    session_id: pid,
                    command: "/opt/agents/codex".into(),
                }],
                records_truncated: false,
                session_ids_incomplete: false,
                ..ProcessTable::default()
            },
        });
        let first = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();
        let second = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();

        assert_eq!(
            first.agent_process(pid).unwrap().unwrap().provider,
            AgentProvider::Codex
        );
        assert_eq!(
            second.agent_process(pid).unwrap().unwrap().provider,
            AgentProvider::Codex
        );
        let snapshot = second.process_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.processes.len(), 1);
        assert_eq!(snapshot.processes[0].pid, pid);
        assert_eq!(snapshot.processes[0].session_id, pid);
        assert_eq!(source.samples.load(Ordering::SeqCst), 1);

        let fresh = second.fresh_process_snapshot().unwrap();
        assert_eq!(fresh.revision, 2);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn recovered_peer_reunites_previously_private_clients() {
        let runtime = tempfile::tempdir().unwrap();
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::parse(""),
        });
        let clients: Vec<_> = (0..MAX_SAMPLER_WORKERS * 2)
            .map(|_| {
                SharedProcessSampler::with_source(
                    runtime.path().to_path_buf(),
                    Duration::from_secs(30),
                    source.clone(),
                )
                .unwrap()
            })
            .collect();
        for client in &clients {
            // Inject the transport's classified timeout, not an unavailable
            // process result. All subsequent requests use the real client.
            for _ in 0..MAX_UNRESPONSIVE_ATTEMPTS {
                client
                    .degrade(&io::Error::new(io::ErrorKind::TimedOut, "peer outage"))
                    .unwrap();
            }
            assert!(client.process_snapshot().is_ok());
            assert!(client.degraded_peer_reason().is_some());
        }
        assert_eq!(source.samples.load(Ordering::SeqCst), clients.len());

        // A new, healthy client takes ownership normally; old clients must
        // rejoin it without a restart or replacement of its live socket.
        let healthy = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();
        assert!(healthy.process_snapshot().is_ok());
        // Half a minute later, their own observations are too old to answer.
        for client in &clients {
            let now = Instant::now();
            let retry_after = client.fallback.retry_after.lock().unwrap().replace(now);
            assert!(retry_after.unwrap() <= now + Duration::from_secs(30));
            *client.fallback.state.lock().unwrap() = None;
        }
        let samples_before_recovery = source.samples.load(Ordering::SeqCst);
        for client in &clients {
            assert!(client.process_snapshot().is_ok());
        }
        assert_eq!(
            source.samples.load(Ordering::SeqCst),
            samples_before_recovery,
            "recovered clients must reuse the shared census, not each sample privately",
        );
        for client in &clients {
            assert!(client.degraded_peer_reason().is_none());
        }
    }

    #[test]
    fn more_than_one_worker_batch_shares_one_recent_complete_census() {
        const CALLERS: usize = MAX_SAMPLER_WORKERS * 4;

        let runtime = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(BlockingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records: vec![ProcessRecord {
                    pid,
                    parent_pid: 1,
                    session_id: pid,
                    command: "/bin/sh".into(),
                }],
                ..ProcessTable::default()
            },
            fail_refresh: false,
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let sampler = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();
        assert_eq!(sampler.process_snapshot().unwrap().revision, 1);
        thread::sleep(Duration::from_millis(300));

        let barrier = Arc::new(std::sync::Barrier::new(CALLERS + 1));
        let callers = (0..CALLERS)
            .map(|_| {
                let sampler = sampler.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    sampler.complete_process_snapshot_containing(pid, Duration::from_millis(250))
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        thread::sleep(Duration::from_millis(50));
        release_refresh_tx.send(()).unwrap();

        for caller in callers {
            assert_eq!(caller.join().unwrap().unwrap().revision, 2);
        }
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn non_reading_snapshot_client_does_not_block_agent_requests() {
        let runtime = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let mut records = (0..4_096)
            .map(|index| ProcessRecord {
                pid: 100_000 + index,
                parent_pid: 1,
                session_id: 100_000,
                command: format!("/opt/unrelated {}", "x".repeat(1_024)),
            })
            .collect::<Vec<_>>();
        records.push(ProcessRecord {
            pid,
            parent_pid: 1,
            session_id: pid,
            command: "/opt/agents/codex".into(),
        });
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                children: HashMap::new(),
                agents: HashMap::from([(pid, AgentProvider::Codex)]),
                terminal_groups: HashMap::new(),
                records,
                records_truncated: false,
                session_ids_incomplete: false,
                ..ProcessTable::default()
            },
        });
        let first = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();
        let second = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source,
        )
        .unwrap();
        assert!(first.agent_process(pid).unwrap().is_some());

        let mut slow_client = UnixStream::connect(&first.paths.socket).unwrap();
        slow_client
            .write_all(&encode_request(SamplerRequest::Snapshot))
            .unwrap();
        slow_client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut attestation = [0_u8; ATTESTATION_BYTES];
        slow_client.read_exact(&mut attestation).unwrap();
        assert_eq!(attestation, encode_attestation());
        let mut header = [0_u8; RESPONSE_HEADER_BYTES];
        slow_client.read_exact(&mut header).unwrap();
        assert!(declared_response_payload_bytes(header).unwrap() > 1_000_000);

        let started = Instant::now();
        assert!(second.agent_process(pid).unwrap().is_some());
        assert!(started.elapsed() < Duration::from_millis(1_500));
    }

    /// A sampler whose peer is whatever `answer` writes back.
    ///
    /// Both shapes this simulates are live on this machine right now: a daemon
    /// from an older build that reads the frame, cannot decode it and closes,
    /// and a peer that accepts and then never speaks.
    fn sampler_behind_peer(
        runtime: &tempfile::TempDir,
        answer: impl Fn(UnixStream) + Send + 'static,
    ) -> SharedProcessSampler {
        let pid = std::process::id();
        let paths = SamplerPaths::prepare(runtime.path().to_path_buf()).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                // Consume the request exactly as an older daemon does, so the
                // client's write always succeeds and the failure lands where
                // this test aims it: on the missing attestation.
                let mut request = [0_u8; REQUEST_BYTES];
                let _ = read_exact_before(&mut stream, &mut request, Instant::now() + IO_TIMEOUT);
                answer(stream);
            }
        });
        SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            Arc::new(CountingSource {
                samples: AtomicUsize::new(0),
                table: ProcessTable {
                    children: HashMap::new(),
                    agents: HashMap::from([(pid, AgentProvider::Codex)]),
                    terminal_groups: HashMap::from([(
                        pid,
                        TerminalProcessGroups {
                            process_group: pid as i32,
                            foreground_process_group: pid as i32,
                        },
                    )]),
                    records: vec![ProcessRecord {
                        pid,
                        parent_pid: 1,
                        session_id: pid,
                        command: "/opt/agents/codex".into(),
                    }],
                    records_truncated: false,
                    session_ids_incomplete: false,
                    ..ProcessTable::default()
                },
            }),
        )
        .unwrap()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_live_v10_sampler_is_left_to_hosts_that_compare_only_pids_and_start_times() {
        let runtime = tempfile::tempdir().unwrap();
        let previous = UnixListener::bind(runtime.path().join("process-sampler-v10.sock")).unwrap();
        previous.set_nonblocking(true).unwrap();

        let sampler = SharedProcessSampler::with_runtime_dir(runtime.path().to_owned()).unwrap();
        let usage = sampler.process_tree_usage(std::process::id()).unwrap();
        assert!(usage.is_some());
        assert!(sampler.degraded_peer_reason().is_none());
        assert_eq!(
            previous.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn socket_path_and_frames_agree_on_one_protocol_version() {
        let runtime = tempfile::tempdir().unwrap();
        let paths = SamplerPaths::prepare(runtime.path().to_path_buf()).unwrap();

        // The whole failure began with a path that said v2 over framing that
        // said v1. Nothing may be able to move one without the other again.
        assert_eq!(
            paths.socket.file_name().unwrap(),
            format!("process-sampler-v{PROTOCOL_VERSION}.sock").as_str()
        );
        assert_eq!(
            paths.lock.file_name().unwrap(),
            format!("process-sampler-v{PROTOCOL_VERSION}.lock").as_str()
        );
        let request = encode_request(SamplerRequest::Agent(std::process::id()));
        assert_eq!(&request[4..8], PROTOCOL_VERSION.to_be_bytes());
        assert_eq!(&encode_attestation()[4..8], PROTOCOL_VERSION.to_be_bytes());
        assert_eq!(
            decode_request(encode_request(SamplerRequest::FreshSnapshot)).unwrap(),
            SamplerRequest::FreshSnapshot,
        );
        assert_eq!(
            decode_request(encode_request(SamplerRequest::CompleteSnapshot {
                required_pid: 42,
                max_age_ms: 250,
            }))
            .unwrap(),
            SamplerRequest::CompleteSnapshot {
                required_pid: 42,
                max_age_ms: 250,
            },
        );
        assert_eq!(
            complete_snapshot_max_age_ms(Duration::from_nanos(1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput,
        );

        let mut foreign = request;
        foreign[4..8].copy_from_slice(&(PROTOCOL_VERSION + 1).to_be_bytes());
        assert_eq!(
            decode_request(foreign).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn peer_that_cannot_attest_is_named_and_never_starves_the_caller() {
        let runtime = tempfile::tempdir().unwrap();
        let sampler = sampler_behind_peer(&runtime, drop);
        let started = Instant::now();

        assert_eq!(
            sampler
                .agent_process(std::process::id())
                .unwrap()
                .unwrap()
                .provider,
            AgentProvider::Codex
        );
        // Instant, not "eventually": the old code returned UnexpectedEof here,
        // callers flattened it to None, and the caller polled forever.
        assert!(started.elapsed() < IO_TIMEOUT);
        let reason = sampler.degraded_peer_reason().unwrap();
        assert!(reason.contains(&sampler.paths.socket.display().to_string()));
        assert!(reason.contains("without attesting a protocol version"));
        assert!(sampler.process_snapshot().unwrap().revision > 0);
    }

    #[test]
    fn peer_serving_another_protocol_version_says_which() {
        let runtime = tempfile::tempdir().unwrap();
        let sampler = sampler_behind_peer(&runtime, |mut stream| {
            let mut attestation = encode_attestation();
            attestation[4..8].copy_from_slice(&(PROTOCOL_VERSION + 1).to_be_bytes());
            let _ = stream.write_all(&attestation);
        });

        assert!(sampler.agent_process(std::process::id()).unwrap().is_some());
        let reason = sampler.degraded_peer_reason().unwrap();
        assert!(
            reason.contains(&format!("serves protocol v{}", PROTOCOL_VERSION + 1)),
            "{reason}"
        );
    }

    fn reply_unavailable(mut stream: UnixStream) {
        stream.write_all(&encode_attestation()).unwrap();
        stream
            .write_all(&encode_response(SamplerResponse::Unavailable).unwrap())
            .unwrap();
    }

    #[test]
    fn unavailable_peer_uses_local_observation_for_every_request_kind() {
        let pid = std::process::id();
        for request in [
            SamplerRequest::Agent(pid),
            SamplerRequest::Foreground(pid),
            SamplerRequest::TreeUsage(pid),
            SamplerRequest::Snapshot,
            SamplerRequest::FreshSnapshot,
            SamplerRequest::CompleteSnapshot {
                required_pid: pid,
                max_age_ms: 500,
            },
        ] {
            let runtime = tempfile::tempdir().unwrap();
            let sampler = sampler_behind_peer(&runtime, reply_unavailable);
            match request {
                SamplerRequest::Agent(pid) => {
                    assert!(sampler.agent_process(pid).unwrap().is_some());
                }
                SamplerRequest::Foreground(pid) => {
                    assert_eq!(
                        sampler.foreground_process(pid).unwrap(),
                        Some(ForegroundProcess {
                            pid,
                            start_time: process_start_time(pid).unwrap(),
                        })
                    );
                }
                SamplerRequest::TreeUsage(pid) => {
                    assert_eq!(
                        sampler
                            .process_tree_usage(pid)
                            .unwrap()
                            .unwrap()
                            .process_count,
                        1
                    );
                }
                SamplerRequest::Snapshot => {
                    assert_eq!(sampler.process_snapshot().unwrap().processes[0].pid, pid);
                }
                SamplerRequest::FreshSnapshot => {
                    assert_eq!(
                        sampler.fresh_process_snapshot().unwrap().processes[0].pid,
                        pid
                    );
                }
                SamplerRequest::CompleteSnapshot { required_pid, .. } => {
                    assert_eq!(
                        sampler
                            .complete_process_snapshot_containing(
                                required_pid,
                                MAX_COMPLETE_SNAPSHOT_AGE,
                            )
                            .unwrap()
                            .processes[0]
                            .pid,
                        pid
                    );
                }
            }
        }
    }

    #[test]
    fn unavailable_peer_cools_down_and_recovers_only_after_a_usable_response() {
        let runtime = tempfile::tempdir().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let peer_requests = Arc::clone(&requests);
        let available = Arc::new(AtomicBool::new(false));
        let peer_available = Arc::clone(&available);
        let sampler = sampler_behind_peer(&runtime, move |mut stream| {
            peer_requests.fetch_add(1, Ordering::SeqCst);
            if !peer_available.load(Ordering::SeqCst) {
                reply_unavailable(stream);
                return;
            }
            stream.write_all(&encode_attestation()).unwrap();
            stream
                .write_all(
                    &encode_response(SamplerResponse::Snapshot(ProcessSnapshot {
                        revision: 99,
                        processes: vec![],
                    }))
                    .unwrap(),
                )
                .unwrap();
        });
        for _ in 0..MAX_UNRESPONSIVE_ATTEMPTS + 2 {
            assert_eq!(sampler.clone().process_snapshot().unwrap().revision, 1);
        }
        assert_eq!(
            requests.load(Ordering::SeqCst),
            MAX_UNRESPONSIVE_ATTEMPTS as usize
        );
        assert!(
            sampler
                .degraded_peer_reason()
                .unwrap()
                .contains("unavailable")
        );

        *sampler.fallback.retry_after.lock().unwrap() = Some(Instant::now());
        assert_eq!(sampler.process_snapshot().unwrap().revision, 1);
        assert!(sampler.degraded_peer_reason().is_some());
        available.store(true, Ordering::SeqCst);
        // A refused recovery probe must retain the cooldown and local cache.
        assert_eq!(sampler.process_snapshot().unwrap().revision, 1);
        assert_eq!(
            requests.load(Ordering::SeqCst),
            MAX_UNRESPONSIVE_ATTEMPTS as usize + 1
        );
        *sampler.fallback.retry_after.lock().unwrap() = Some(Instant::now());
        assert_eq!(sampler.process_snapshot().unwrap().revision, 99);
        assert!(sampler.degraded_peer_reason().is_none());
        assert!(sampler.fallback.state.lock().unwrap().is_none());
    }

    #[test]
    fn unavailable_peer_still_fails_closed_when_local_census_is_unusable() {
        let runtime = tempfile::tempdir().unwrap();
        let mut sampler = sampler_behind_peer(&runtime, reply_unavailable);
        sampler.source = Arc::new(FailingSource {
            samples: AtomicUsize::new(0),
        });
        assert!(sampler.process_snapshot().is_err());
        assert!(sampler.fresh_process_snapshot().is_err());
        assert!(sampler.complete_process_snapshot_containing(
            std::process::id(), MAX_COMPLETE_SNAPSHOT_AGE,
        ).is_err());

        let runtime = tempfile::tempdir().unwrap();
        let mut sampler = sampler_behind_peer(&runtime, reply_unavailable);
        sampler.source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records_truncated: true,
                ..ProcessTable::default()
            },
        });
        assert!(sampler.fresh_process_snapshot().is_err());
        assert!(sampler.complete_process_snapshot_containing(
            std::process::id(), MAX_COMPLETE_SNAPSHOT_AGE,
        ).is_err());
    }

    #[test]
    fn unavailable_peer_uses_a_complete_native_census() {
        let runtime = tempfile::tempdir().unwrap();
        let mut sampler = sampler_behind_peer(&runtime, reply_unavailable);
        sampler.source = Arc::new(LiveProcessSource);
        let pid = std::process::id();
        let snapshot = sampler
            .complete_process_snapshot_containing(pid, MAX_COMPLETE_SNAPSHOT_AGE)
            .unwrap();
        assert!(snapshot.processes.iter().any(|process| process.pid == pid));
        assert!(sampler.fresh_process_snapshot().unwrap().revision > snapshot.revision);
    }

    #[test]
    fn wedged_peer_is_retried_then_demoted_instead_of_stalling_every_call() {
        let runtime = tempfile::tempdir().unwrap();
        let sampler = sampler_behind_peer(&runtime, |stream| {
            // Accept, hold the connection open, and never answer.
            thread::spawn(move || thread::sleep(Duration::from_secs(30) * 2 + IO_TIMEOUT * 2));
            std::mem::forget(stream);
        });

        for attempt in 1..=MAX_UNRESPONSIVE_ATTEMPTS {
            assert!(
                sampler.agent_process(std::process::id()).unwrap().is_some(),
                "attempt {attempt} starved the caller"
            );
        }
        // A wedged peer gets its retries, but not an unbounded supply of them:
        // each one costs IO_TIMEOUT and produces nothing.
        let reason = sampler.degraded_peer_reason().unwrap();
        assert!(reason.contains("frame deadline expired"), "{reason}");
        let started = Instant::now();
        assert!(sampler.agent_process(std::process::id()).unwrap().is_some());
        assert!(started.elapsed() < IO_TIMEOUT);
    }

    #[test]
    fn one_recovery_probe_serves_clones_locally_until_the_peer_answers() {
        let runtime = tempfile::tempdir().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let peer_requests = Arc::clone(&requests);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let sampler = sampler_behind_peer(&runtime, move |mut stream| {
            if peer_requests.fetch_add(1, Ordering::SeqCst) == 0 {
                return;
            }
            started_tx.send(()).unwrap();
            if release_rx.recv_timeout(IO_TIMEOUT).is_err() {
                return;
            }
            stream.write_all(&encode_attestation()).unwrap();
            stream
                .write_all(
                    &encode_response(SamplerResponse::Snapshot(ProcessSnapshot {
                        revision: 99,
                        processes: vec![],
                    }))
                    .unwrap(),
                )
                .unwrap();
        });
        assert_eq!(sampler.process_snapshot().unwrap().revision, 1);
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        *sampler.fallback.retry_after.lock().unwrap() = Some(Instant::now());

        thread::scope(|scope| {
            let probe = scope.spawn(|| sampler.process_snapshot().unwrap());
            started_rx.recv_timeout(IO_TIMEOUT).unwrap();
            for _ in 0..MAX_SAMPLER_WORKERS * 2 {
                assert_eq!(sampler.clone().process_snapshot().unwrap().revision, 1);
            }
            assert_eq!(requests.load(Ordering::SeqCst), 2);
            assert!(sampler.degraded_peer_reason().is_some());
            release_tx.send(()).unwrap();
            assert_eq!(probe.join().unwrap().revision, 99);
        });
        assert!(sampler.degraded_peer_reason().is_none());
        assert!(sampler.fallback.state.lock().unwrap().is_none());
    }

    #[test]
    fn unsuccessful_recovery_probe_renews_the_local_observation_window() {
        let runtime = tempfile::tempdir().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let peer_requests = Arc::clone(&requests);
        let sampler = sampler_behind_peer(&runtime, move |_| {
            peer_requests.fetch_add(1, Ordering::SeqCst);
        });
        assert!(sampler.process_snapshot().is_ok());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        *sampler.fallback.retry_after.lock().unwrap() = Some(Instant::now());
        assert!(sampler.process_snapshot().is_ok());
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        for _ in 0..MAX_SAMPLER_WORKERS * 2 {
            assert!(sampler.process_snapshot().is_ok());
        }
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        assert!(sampler.degraded_peer_reason().is_some());
    }

    #[test]
    fn stale_socket_is_replaced_under_the_startup_lock() {
        let runtime = tempfile::tempdir().unwrap();
        let paths = SamplerPaths::prepare(runtime.path().to_path_buf()).unwrap();
        drop(UnixListener::bind(&paths.socket).unwrap());

        let sampler = SharedProcessSampler::with_runtime_dir(runtime.path().to_path_buf()).unwrap();
        assert_eq!(sampler.agent_process(std::process::id()).unwrap(), None);
    }

    #[test]
    fn polling_behind_an_unavailable_peer_runs_one_private_census_per_window() {
        let runtime = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::default(),
        });
        let mut poller = sampler_behind_peer(&runtime, reply_unavailable);
        poller.source = source.clone();
        poller.freshness = Duration::from_millis(1);

        // Every host polls like this. Each poll past the peer's freshness used
        // to spawn another full `ps`, once per host.
        for _ in 0..MAX_UNRESPONSIVE_ATTEMPTS * 3 {
            poller.agent_process(pid).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(source.samples.load(Ordering::SeqCst), 1);

        // A one-shot caller builds its own sampler and still gets an answer.
        let one_shot = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_millis(1),
            source.clone(),
        )
        .unwrap();
        one_shot.agent_process(pid).unwrap();
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn slow_census_is_awaited_instead_of_demoting_the_peer() {
        let runtime = tempfile::tempdir().unwrap();
        let source = Arc::new(SlowSource {
            samples: AtomicUsize::new(0),
            delay: IO_TIMEOUT + Duration::from_millis(400),
        });
        let sampler = SharedProcessSampler::with_source(
            runtime.path().to_path_buf(),
            Duration::from_secs(30),
            source.clone(),
        )
        .unwrap();

        assert_eq!(sampler.process_snapshot().unwrap().revision, 1);
        assert_eq!(source.samples.load(Ordering::SeqCst), 1);
        assert_eq!(
            sampler
                .fallback
                .unresponsive_attempts
                .load(Ordering::SeqCst),
            0
        );
        assert!(sampler.fallback.state.lock().unwrap().is_none());
    }

    #[test]
    fn unsafe_socket_paths_are_never_replaced() {
        let runtime = tempfile::tempdir().unwrap();
        let paths = SamplerPaths::prepare(runtime.path().to_path_buf()).unwrap();
        File::create(&paths.socket).unwrap();
        let sampler = SharedProcessSampler::with_runtime_dir(runtime.path().to_path_buf()).unwrap();

        let error = sampler.agent_process(std::process::id()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(paths.socket.is_file());
    }

    #[test]
    fn symlink_runtime_directory_is_rejected() {
        let parent = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let link = parent.path().join("runtime-link");
        std::os::unix::fs::symlink(target.path(), &link).unwrap();

        let error = SharedProcessSampler::with_runtime_dir(link).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}
