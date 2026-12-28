//! Connection-bound FIFO turn queue for heavy commands (`dure turn`, #4860).
//!
//! Each heavy command holds an open persistent connection to this backend until
//! its process exits. On exit, crash or kill the kernel closes the connection
//! and the drop guard frees the turn and wakes the next FIFO waiter; no lock
//! files exist on disk.
//!
//! Automatic concurrency uses the same host readings as #4858 and Hmux
//! (`hmux-cli/src/runtime_status.rs` / #4841): logical cores, physical memory,
//! and Hmux's `critical` busy threshold (> 2.0 waiting processes per core).

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dure_app::AgentIdV1;
use dure_backend_client::local_stream::LocalStream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

use crate::agent_conversation_api::{serve_persistent_with_slots, write_subscription_event};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::service_lifecycle::with_descriptor_transition;
use crate::{
    BackendDispatchError, BackendRequest, ServiceState, agent_name, assert_owner_directory, now_ms,
    private_record,
};

pub(crate) const ACQUIRE_OPERATION: &str = "heavy_turn.acquire";
pub(crate) const LIST_OPERATION: &str = "heavy_turn.list";
pub(crate) const CONFIGURE_OPERATION: &str = "heavy_turn.configure";

pub(crate) const MAX_CONCURRENT_LIMIT: usize = 64;
pub(crate) const MAX_ACTIVE_TURNS: usize = 128;

const POLICY_FILE_NAME: &str = "heavy-turn-policy-v1.json";
const MAX_COMMAND_BYTES: usize = 256;
const MAX_HOLDER_BYTES: usize = 128;
const MAX_CWD_BYTES: usize = 512;
const MAX_TURN_ID_BYTES: usize = 128;
const CORES_PER_TURN: usize = 6;
const GIB: u64 = 1024 * 1024 * 1024;
const MEMORY_GIB_PER_TURN: u64 = 12;
const BUSY_RECHECK_INTERVAL: Duration = Duration::from_secs(5);

type LoadReader = Arc<dyn Fn() -> Option<f64> + Send + Sync>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HardwareProfile {
    pub(crate) logical_cores: Option<usize>,
    pub(crate) physical_memory_bytes: Option<u64>,
}

impl HardwareProfile {
    pub(crate) fn current() -> Self {
        Self {
            logical_cores: std::thread::available_parallelism()
                .ok()
                .map(std::num::NonZeroUsize::get),
            physical_memory_bytes: physical_memory_bytes(),
        }
    }

    /// Hmux's load level (`hmux-cli/src/runtime_status.rs` / #4841):
    /// `<= 1.0` per core is `normal`, `<= 2.0` is `elevated`, `> 2.0` is
    /// `critical`, and `None` is `unknown`.
    pub(crate) fn load_level(self, one_minute_load: Option<f64>) -> &'static str {
        let per_core = one_minute_load
            .zip(self.logical_cores)
            .filter(|&(_, cores)| cores > 0)
            .map(|(load, cores)| load / cores as f64);
        match per_core {
            Some(value) if value <= 1.0 => "normal",
            Some(value) if value <= 2.0 => "elevated",
            Some(_) => "critical",
            None => "unknown",
        }
    }
}

#[cfg(unix)]
fn one_minute_load() -> Option<f64> {
    let mut load = [0.0_f64; 1];
    // SAFETY: `getloadavg` writes at most one f64 into `load`.
    let count = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    (count == 1 && load[0].is_finite() && load[0] >= 0.0).then_some(load[0])
}

#[cfg(not(unix))]
fn one_minute_load() -> Option<f64> {
    None
}

#[cfg(target_os = "macos")]
fn physical_memory_bytes() -> Option<u64> {
    let (mut bytes, mut size) = (0_u64, std::mem::size_of::<u64>());
    // SAFETY: `hw.memsize` writes one u64 into `bytes` with no input buffer.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<u64>() && bytes > 0).then_some(bytes)
}

#[cfg(target_os = "linux")]
fn physical_memory_bytes() -> Option<u64> {
    // SAFETY: sysconf reads immutable host configuration values.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let total = u64::try_from(pages)
        .ok()?
        .checked_mul(u64::try_from(page_size).ok()?)?;
    (total > 0).then_some(total)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn physical_memory_bytes() -> Option<u64> {
    None
}

/// Default concurrency from logical processors and physical memory: one heavy
/// command per 6 logical cores and per 12 GiB of RAM, at least 1.
pub(crate) fn default_limit_for(hardware: HardwareProfile) -> usize {
    let cpu = hardware.logical_cores.map(|cores| cores / CORES_PER_TURN);
    let mem = hardware.physical_memory_bytes.map(|bytes| {
        usize::try_from(bytes / (MEMORY_GIB_PER_TURN * GIB)).unwrap_or(MAX_CONCURRENT_LIMIT)
    });
    match (cpu, mem) {
        (Some(cpu), Some(mem)) => cpu.min(mem),
        (Some(cpu), None) => cpu,
        (None, Some(mem)) => mem,
        (None, None) => 1,
    }
    .clamp(1, MAX_CONCURRENT_LIMIT)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyRecord {
    schema_version: u16,
    limit: Option<usize>,
}

fn read_policy(root: &Path) -> Option<usize> {
    assert_owner_directory(root).ok()?;
    let bytes = private_record::read(&root.join(POLICY_FILE_NAME)).ok()??;
    let record: PolicyRecord = serde_json::from_slice(&bytes).ok()?;
    (record.schema_version == 1)
        .then_some(record.limit?)
        .filter(|limit| (1..=MAX_CONCURRENT_LIMIT).contains(limit))
}

fn write_policy(state: &ServiceState, limit: Option<usize>) -> Result<(), BackendDispatchError> {
    let root = state
        .canonical_descriptor_path
        .parent()
        .ok_or_else(|| BackendDispatchError::from("backend_operation_failed"))?;
    with_descriptor_transition(root, |_| {
        if !state.is_mutation_authority() {
            return Err(crate::ControlPlaneError::Invalid(
                "backend authority is switching generations",
            ));
        }
        let record = PolicyRecord {
            schema_version: 1,
            limit,
        };
        private_record::write(&root.join(POLICY_FILE_NAME), &record)
    })
    .map_err(|_| {
        if !state.is_mutation_authority() {
            state.waits_for_authority()
        } else {
            BackendDispatchError::from("backend_operation_failed")
        }
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TurnInfo {
    turn_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_id: Option<AgentIdV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    holder: Option<String>,
    command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    enqueued_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<usize>,
}

struct QueuedTurn {
    info: TurnInfo,
    grant: oneshot::Sender<()>,
}

struct QueueState {
    next_seq: u64,
    configured_limit: Option<usize>,
    running: Vec<TurnInfo>,
    waiting: VecDeque<QueuedTurn>,
}

impl QueueState {
    /// Under Auto (`configured_limit == None`), a critically busy host caps
    /// new concurrent heavy commands to 1 so one command still makes progress
    /// without piling onto an overloaded computer. An explicit setting wins.
    fn effective_limit(&self, default_limit: usize, host_busy: bool) -> usize {
        match self.configured_limit {
            Some(limit) => limit,
            None if host_busy => 1,
            None => default_limit,
        }
    }

    fn promote_waiting(&mut self, limit: usize, now: i64) {
        while self.running.len() < limit {
            let Some(mut next) = self.waiting.pop_front() else {
                break;
            };
            if next.grant.send(()).is_ok() {
                next.info.started_at_ms = Some(now);
                next.info.position = None;
                self.running.push(next.info);
            }
        }
    }
}

pub(crate) struct HeavyTurns {
    hardware: HardwareProfile,
    default_limit: usize,
    read_load: LoadReader,
    state: Mutex<QueueState>,
}

impl Default for HeavyTurns {
    fn default() -> Self {
        Self::with_hardware(HardwareProfile::current(), None)
    }
}

impl HeavyTurns {
    pub(crate) fn load(root: &Path) -> Self {
        Self::with_hardware(HardwareProfile::current(), read_policy(root))
    }

    pub(crate) fn with_hardware(
        hardware: HardwareProfile,
        configured_limit: Option<usize>,
    ) -> Self {
        Self::with_hardware_and_load(hardware, configured_limit, Arc::new(one_minute_load))
    }

    #[cfg(test)]
    pub(crate) fn with_hardware_and_load_for_test(
        hardware: HardwareProfile,
        configured_limit: Option<usize>,
        read_load: LoadReader,
    ) -> Self {
        Self::with_hardware_and_load(hardware, configured_limit, read_load)
    }

    fn with_hardware_and_load(
        hardware: HardwareProfile,
        configured_limit: Option<usize>,
        read_load: LoadReader,
    ) -> Self {
        Self {
            hardware,
            default_limit: default_limit_for(hardware),
            read_load,
            state: Mutex::new(QueueState {
                next_seq: 0,
                configured_limit: configured_limit
                    .filter(|limit| (1..=MAX_CONCURRENT_LIMIT).contains(limit)),
                running: Vec::new(),
                waiting: VecDeque::new(),
            }),
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn load_reading(&self) -> (&'static str, bool) {
        let level = self.hardware.load_level((self.read_load)());
        (level, level == "critical")
    }

    fn enter(
        self: &Arc<Self>,
        mut info: TurnInfo,
        parent_turn_id: Option<&str>,
    ) -> (Value, TurnSession) {
        let (load_level, host_busy) = self.load_reading();
        let mut state = self.lock_state();
        if let Some(parent) = parent_turn_id
            && state.running.iter().any(|entry| entry.turn_id == parent)
        {
            return (
                json!({ "schemaVersion": 1, "state": "inherited", "turnId": parent }),
                TurnSession::Inherited,
            );
        }
        state.next_seq = state.next_seq.saturating_add(1);
        info.turn_id = make_turn_id(state.next_seq);
        let turn_id = info.turn_id.clone();
        let limit = state.effective_limit(self.default_limit, host_busy);
        let guard = TurnGuard {
            turns: Arc::clone(self),
            turn_id: turn_id.clone(),
        };
        if state.waiting.is_empty() && state.running.len() < limit {
            info.started_at_ms = Some(info.enqueued_at_ms);
            state.running.push(info);
            return (
                json!({ "schemaVersion": 1, "state": "granted", "turnId": turn_id, "limit": limit }),
                TurnSession::Held(guard),
            );
        }
        let running = state.running.clone();
        let waiting_ahead = state.waiting.len();
        let (grant_tx, grant_rx) = oneshot::channel();
        state.waiting.push_back(QueuedTurn {
            info,
            grant: grant_tx,
        });
        let reply = json!({
            "schemaVersion": 1,
            "state": "waiting",
            "turnId": turn_id,
            "position": waiting_ahead + 1,
            "ahead": running.len() + waiting_ahead,
            "limit": limit,
            "hostBusy": host_busy,
            "loadLevel": load_level,
            "running": running,
            "waitingCount": state.waiting.len(),
        });
        (
            reply,
            TurnSession::Waiting {
                turn_id,
                grant_rx,
                _guard: guard,
            },
        )
    }

    fn release(&self, turn_id: &str) {
        let now = now_ms().unwrap_or(0);
        let (_, host_busy) = self.load_reading();
        let mut state = self.lock_state();
        if let Some(index) = state
            .running
            .iter()
            .position(|entry| entry.turn_id == turn_id)
        {
            state.running.remove(index);
        } else if let Some(index) = state
            .waiting
            .iter()
            .position(|entry| entry.info.turn_id == turn_id)
        {
            state.waiting.remove(index);
        }
        let limit = state.effective_limit(self.default_limit, host_busy);
        state.promote_waiting(limit, now);
    }

    /// Re-checks host busyness while waiters exist so a turn held back only by
    /// critical load starts once load drops, without an always-on loop.
    pub(crate) fn poll_busy_promotion(&self) {
        let now = now_ms().unwrap_or(0);
        let (_, host_busy) = self.load_reading();
        let mut state = self.lock_state();
        if state.waiting.is_empty() {
            return;
        }
        let limit = state.effective_limit(self.default_limit, host_busy);
        state.promote_waiting(limit, now);
    }

    pub(crate) fn snapshot(&self) -> Value {
        let (load_level, host_busy) = self.load_reading();
        let state = self.lock_state();
        let limit = state.effective_limit(self.default_limit, host_busy);
        let waiting: Vec<TurnInfo> = state
            .waiting
            .iter()
            .enumerate()
            .map(|(index, entry)| TurnInfo {
                position: Some(index + 1),
                ..entry.info.clone()
            })
            .collect();
        json!({
            "schemaVersion": 1,
            "limit": limit,
            "defaultLimit": self.default_limit,
            "configuredLimit": state.configured_limit,
            "hostBusy": host_busy,
            "loadLevel": load_level,
            "hardware": self.hardware,
            "running": state.running,
            "waiting": waiting,
        })
    }

    fn set_configured_limit(&self, configured_limit: Option<usize>, now: i64) -> Value {
        let (load_level, host_busy) = self.load_reading();
        let mut state = self.lock_state();
        state.configured_limit = configured_limit;
        let limit = state.effective_limit(self.default_limit, host_busy);
        state.promote_waiting(limit, now);
        json!({
            "schemaVersion": 1,
            "limit": limit,
            "defaultLimit": self.default_limit,
            "configuredLimit": state.configured_limit,
            "hostBusy": host_busy,
            "loadLevel": load_level,
            "hardware": self.hardware,
            "runningCount": state.running.len(),
            "waitingCount": state.waiting.len(),
        })
    }
}

struct TurnGuard {
    turns: Arc<HeavyTurns>,
    turn_id: String,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.turns.release(&self.turn_id);
    }
}

enum TurnSession {
    Inherited,
    Held(TurnGuard),
    Waiting {
        turn_id: String,
        grant_rx: oneshot::Receiver<()>,
        _guard: TurnGuard,
    },
}

fn make_turn_id(seq: u64) -> String {
    let mut random = [0_u8; 8];
    let _ = getrandom::fill(&mut random);
    format!("turn-{seq}-{:016x}", u64::from_be_bytes(random))
}

fn sanitize_label(value: &str, max_bytes: usize) -> Option<String> {
    let cleaned: String = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(max_bytes);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = trimmed[..end].trim_end();
    (!prefix.is_empty()).then(|| prefix.to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcquireBodyV1 {
    schema_version: u16,
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
    #[serde(default)]
    holder: Option<String>,
    #[serde(default)]
    parent_turn_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigureBodyV1 {
    schema_version: u16,
    #[serde(deserialize_with = "Option::deserialize")]
    limit: Option<usize>,
}

fn request_invalid(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("backend_request_invalid").with_message(detail)
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        LIST_OPERATION => {
            let parsed: ListBodyV1 = serde_json::from_value(body.clone())
                .map_err(|_| request_invalid("heavy_turn.list request is invalid"))?;
            if parsed.schema_version != 1 {
                return Err(request_invalid("heavy_turn.list schemaVersion must be 1"));
            }
            Ok(state.heavy_turns.snapshot())
        }
        CONFIGURE_OPERATION => {
            let parsed: ConfigureBodyV1 = serde_json::from_value(body.clone())
                .map_err(|_| request_invalid("heavy_turn.configure request is invalid"))?;
            if parsed.schema_version != 1
                || parsed
                    .limit
                    .is_some_and(|limit| !(1..=MAX_CONCURRENT_LIMIT).contains(&limit))
            {
                return Err(request_invalid("heavy_turn.configure request is invalid"));
            }
            write_policy(state, parsed.limit)?;
            Ok(state
                .heavy_turns
                .set_configured_limit(parsed.limit, now_ms().unwrap_or(0)))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn open_acquire(
    state: Arc<ServiceState>,
    body: Value,
) -> Result<(Value, TurnSession), BackendDispatchError> {
    if !state.is_mutation_authority() {
        return Err(state.waits_for_authority());
    }
    let parsed: AcquireBodyV1 = serde_json::from_value(body)
        .map_err(|_| request_invalid("heavy_turn.acquire request is invalid"))?;
    if parsed.schema_version != 1
        || parsed
            .caller
            .as_ref()
            .is_some_and(|caller| !caller.is_valid())
    {
        return Err(request_invalid("heavy_turn.acquire request is invalid"));
    }
    let command = sanitize_label(&parsed.command, MAX_COMMAND_BYTES)
        .ok_or_else(|| request_invalid("heavy_turn.acquire command must not be empty"))?;
    let agent_id = match &parsed.caller {
        Some(caller) => caller.agent(&state).await,
        None => None,
    };
    let resolved_name = match &agent_id {
        Some(id) => agent_name::called_now(&state.store, id)
            .await
            .ok()
            .flatten()
            .and_then(|name| sanitize_label(&name, MAX_HOLDER_BYTES)),
        None => None,
    };
    let info = TurnInfo {
        turn_id: String::new(),
        agent_id,
        holder: resolved_name.or_else(|| {
            parsed
                .holder
                .as_deref()
                .and_then(|holder| sanitize_label(holder, MAX_HOLDER_BYTES))
        }),
        command,
        cwd: parsed
            .cwd
            .as_deref()
            .and_then(|cwd| sanitize_label(cwd, MAX_CWD_BYTES)),
        enqueued_at_ms: now_ms().unwrap_or(0),
        started_at_ms: None,
        position: None,
    };
    let parent = parsed
        .parent_turn_id
        .filter(|id| !id.is_empty() && id.len() <= MAX_TURN_ID_BYTES);
    Ok(state.heavy_turns.enter(info, parent.as_deref()))
}

async fn stream_acquire(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    session: TurnSession,
    _turn_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    match session {
        TurnSession::Inherited => Ok(()),
        TurnSession::Held(_guard) => {
            let (mut read_half, _write_half) = stream.into_split();
            let _ = read_half.read_u8().await;
            Ok(())
        }
        TurnSession::Waiting {
            turn_id,
            mut grant_rx,
            _guard,
        } => {
            let (mut read_half, mut write_half) = stream.into_split();
            let mut recheck = tokio::time::interval(BUSY_RECHECK_INTERVAL);
            recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip immediate first tick; enter() just read load.
            recheck.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = read_half.read_u8() => return Ok(()),
                    granted = &mut grant_rx => {
                        if granted.is_err() {
                            return Ok(());
                        }
                        break;
                    }
                    _ = recheck.tick() => {
                        state.heavy_turns.poll_busy_promotion();
                    }
                }
            }
            write_subscription_event(
                &mut write_half,
                &state,
                json!({
                    "schemaVersion": 1,
                    "topic": "heavy_turn.granted",
                    "subscriptionRequestId": request_id,
                    "turnId": turn_id,
                }),
            )
            .await?;
            let _ = read_half.read_u8().await;
            Ok(())
        }
    }
}

pub(crate) async fn handle_acquire(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    let slots = Arc::clone(&state.turn_slots);
    serve_persistent_with_slots(state, reader, request, slots, open_acquire, stream_acquire).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn default_limit_follows_logical_cores_and_physical_memory() {
        let profile = |cores, mem_gib: Option<u64>| HardwareProfile {
            logical_cores: cores,
            physical_memory_bytes: mem_gib.map(|gib| gib * GIB),
        };
        assert_eq!(default_limit_for(profile(Some(4), Some(8))), 1);
        assert_eq!(default_limit_for(profile(Some(8), Some(16))), 1);
        assert_eq!(default_limit_for(profile(Some(12), Some(24))), 2);
        assert_eq!(default_limit_for(profile(Some(14), Some(36))), 2);
        assert_eq!(default_limit_for(profile(Some(16), Some(32))), 2);
        assert_eq!(default_limit_for(profile(Some(24), Some(64))), 4);
        assert_eq!(default_limit_for(profile(Some(32), Some(64))), 5);
        assert_eq!(default_limit_for(profile(Some(64), Some(128))), 10);
        assert_eq!(default_limit_for(profile(Some(32), Some(16))), 1);
        assert_eq!(default_limit_for(profile(Some(18), None)), 3);
        assert_eq!(default_limit_for(profile(None, Some(36))), 3);
        assert_eq!(default_limit_for(profile(None, None)), 1);
    }

    #[test]
    fn critical_host_load_caps_auto_limit_to_one_until_load_eases() {
        let hardware = HardwareProfile {
            logical_cores: Some(12),
            physical_memory_bytes: Some(24 * GIB),
        };
        assert_eq!(hardware.load_level(Some(12.0)), "normal");
        assert_eq!(hardware.load_level(Some(24.0)), "elevated");
        assert_eq!(hardware.load_level(Some(24.1)), "critical");
        assert_eq!(hardware.load_level(None), "unknown");

        let busy = Arc::new(AtomicBool::new(true));
        let reader_flag = Arc::clone(&busy);
        let turns = Arc::new(HeavyTurns::with_hardware_and_load_for_test(
            hardware,
            None,
            Arc::new(move || {
                Some(if reader_flag.load(Ordering::Relaxed) {
                    30.0
                } else {
                    6.0
                })
            }),
        ));
        let info = |cmd: &str, now: i64| TurnInfo {
            turn_id: String::new(),
            agent_id: None,
            holder: None,
            command: cmd.into(),
            cwd: None,
            enqueued_at_ms: now,
            started_at_ms: None,
            position: None,
        };
        // First turn runs even while critically busy.
        let (first, _first_session) = turns.enter(info("cargo test", 100), None);
        assert_eq!(first["state"], "granted");
        assert_eq!(first["limit"], 1);

        // Second turn waits while load is critical, even though defaultLimit is 2.
        let (second, second_session) = turns.enter(info("pnpm test", 101), None);
        assert_eq!(second["state"], "waiting");
        assert_eq!(second["hostBusy"], true);
        assert_eq!(second["loadLevel"], "critical");
        let TurnSession::Waiting { mut grant_rx, .. } = second_session else {
            panic!("second turn must wait under critical load");
        };
        assert!(grant_rx.try_recv().is_err());

        // Once host load drops below critical, poll_busy_promotion wakes it.
        busy.store(false, Ordering::Relaxed);
        turns.poll_busy_promotion();
        assert!(grant_rx.try_recv().is_ok());
    }

    #[test]
    fn nested_turn_inherits_active_turn_and_stale_parent_does_not() {
        let turns = Arc::new(HeavyTurns::with_hardware(
            HardwareProfile {
                logical_cores: Some(4),
                physical_memory_bytes: Some(8 * GIB),
            },
            Some(1),
        ));
        let info = |command: &str, now: i64| TurnInfo {
            turn_id: String::new(),
            agent_id: None,
            holder: None,
            command: command.into(),
            cwd: None,
            enqueued_at_ms: now,
            started_at_ms: None,
            position: None,
        };
        let (reply, outer_session) = turns.enter(info("cargo test", 100), None);
        let outer_id = reply["turnId"].as_str().unwrap().to_owned();
        assert_eq!(reply["state"], "granted");

        let (nested, _) = turns.enter(info("inner", 101), Some(&outer_id));
        assert_eq!(nested["state"], "inherited");
        assert_eq!(nested["turnId"], outer_id);

        let (stale, stale_session) = turns.enter(info("other", 102), Some("turn-stale"));
        assert_eq!(stale["state"], "waiting");
        drop(stale_session);
        drop(outer_session);

        let (fresh, _) = turns.enter(info("later", 200), Some(&outer_id));
        assert_eq!(fresh["state"], "granted");
        assert_ne!(fresh["turnId"], outer_id);
    }
}
