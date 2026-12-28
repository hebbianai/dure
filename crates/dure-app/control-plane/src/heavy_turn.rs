//! Connection-bound heavy-command turn adapter (`dure turn`, #4860).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use dure_app::{
    HEAVY_TURN_ACQUIRE_OPERATION, HEAVY_TURN_CONFIGURE_OPERATION, HEAVY_TURN_LIST_OPERATION,
    HEAVY_TURN_MAX_ACTIVE_TURNS, HEAVY_TURN_MAX_CONCURRENT_LIMIT, HeavyTurnAdmission,
    HeavyTurnConfigureBodyV1, HeavyTurnHardwareProfileV1, HeavyTurnInfoV1, HeavyTurnListBodyV1,
    HeavyTurnPolicyRecordV1, HeavyTurnQueue, default_heavy_turn_limit, effective_heavy_turn_limit,
    sanitize_heavy_turn_label,
};
use dure_backend_client::local_stream::LocalStream;
use hmux_local_platform::processor_load::{ProcessorLoad, physical_memory_bytes};
use serde::Deserialize;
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

pub(crate) const ACQUIRE_OPERATION: &str = HEAVY_TURN_ACQUIRE_OPERATION;
pub(crate) const LIST_OPERATION: &str = HEAVY_TURN_LIST_OPERATION;
pub(crate) const CONFIGURE_OPERATION: &str = HEAVY_TURN_CONFIGURE_OPERATION;
pub(crate) const MAX_ACTIVE_TURNS: usize = HEAVY_TURN_MAX_ACTIVE_TURNS;

pub(crate) type HardwareProfile = HeavyTurnHardwareProfileV1;
pub(crate) type TurnInfo = HeavyTurnInfoV1;

const POLICY_FILE: &str = "heavy-turn-policy-v1.json";
const BUSY_RECHECK: Duration = Duration::from_secs(5);
type LoadReader = Arc<dyn Fn() -> Option<f64> + Send + Sync>;

fn wake(tx: oneshot::Sender<()>) -> bool {
    tx.send(()).is_ok()
}

fn current_hardware() -> HardwareProfile {
    HardwareProfile {
        logical_cores: ProcessorLoad::read().logical_cores,
        physical_memory_bytes: physical_memory_bytes(),
    }
}

pub(crate) fn load_level_for(hw: HardwareProfile, one_minute: Option<f64>) -> &'static str {
    ProcessorLoad {
        one_minute,
        logical_cores: hw.logical_cores,
    }
    .level()
}

fn read_policy(root: &Path) -> Option<usize> {
    assert_owner_directory(root).ok()?;
    let bytes = private_record::read(&root.join(POLICY_FILE)).ok()??;
    let rec: HeavyTurnPolicyRecordV1 = serde_json::from_slice(&bytes).ok()?;
    (rec.schema_version == 1)
        .then_some(rec.limit?)
        .filter(|l| (1..=HEAVY_TURN_MAX_CONCURRENT_LIMIT).contains(l))
}

pub(crate) struct HeavyTurns {
    hardware: HardwareProfile,
    default_limit: usize,
    policy_root: Option<PathBuf>,
    read_load: LoadReader,
    queue: Mutex<HeavyTurnQueue<oneshot::Sender<()>>>,
}

impl Default for HeavyTurns {
    fn default() -> Self {
        Self::with_hardware(current_hardware(), None)
    }
}

impl HeavyTurns {
    pub(crate) fn load(root: &Path) -> Self {
        Self::build(
            current_hardware(),
            read_policy(root),
            Some(root.to_path_buf()),
            false,
            Arc::new(|| ProcessorLoad::read().one_minute),
        )
    }

    pub(crate) fn with_hardware(hw: HardwareProfile, configured_limit: Option<usize>) -> Self {
        Self::build(
            hw,
            configured_limit,
            None,
            true,
            Arc::new(|| ProcessorLoad::read().one_minute),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_hardware_and_load_for_test(
        hw: HardwareProfile,
        configured_limit: Option<usize>,
        read_load: LoadReader,
    ) -> Self {
        Self::build(hw, configured_limit, None, true, read_load)
    }

    fn build(
        hardware: HardwareProfile,
        configured_limit: Option<usize>,
        policy_root: Option<PathBuf>,
        synced_with_authority: bool,
        read_load: LoadReader,
    ) -> Self {
        Self {
            hardware,
            default_limit: default_heavy_turn_limit(hardware),
            policy_root,
            read_load,
            queue: Mutex::new(HeavyTurnQueue::new(configured_limit, synced_with_authority)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HeavyTurnQueue<oneshot::Sender<()>>> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn load_reading(&self) -> (&'static str, bool) {
        let level = load_level_for(self.hardware, (self.read_load)());
        (level, level == "critical")
    }

    fn effective(&self, queue: &HeavyTurnQueue<oneshot::Sender<()>>, host_busy: bool) -> usize {
        effective_heavy_turn_limit(queue.configured_limit(), self.default_limit, host_busy)
    }

    pub(crate) fn sync_policy_if_authority(&self, service: &ServiceState) {
        let Some(root) = self.policy_root.as_deref() else {
            return;
        };
        if !service.is_mutation_authority() || self.lock().synced_with_authority() {
            return;
        }
        let disk_limit = read_policy(root);
        let mut queue = self.lock();
        if !queue.synced_with_authority() {
            queue.sync_limit(disk_limit);
        }
    }

    pub(crate) fn enter(
        self: &Arc<Self>,
        info: TurnInfo,
        parent_turn_id: Option<&str>,
    ) -> (Value, Option<TurnSession>) {
        let (load_level, host_busy) = self.load_reading();
        let mut queue = self.lock();
        let limit = self.effective(&queue, host_busy);
        let mut grant_rx = None;
        let admission = queue.enter(info, parent_turn_id, limit, make_turn_id, wake, || {
            let (tx, rx) = oneshot::channel();
            grant_rx = Some(rx);
            tx
        });
        let reply = admission.to_reply_json(load_level, host_busy);
        let session = match admission {
            HeavyTurnAdmission::Inherited(_) => None,
            HeavyTurnAdmission::Granted { turn_id, .. } => Some(TurnSession::Held(TurnGuard {
                turns: Arc::clone(self),
                turn_id,
            })),
            HeavyTurnAdmission::Waiting { turn_id, .. } => Some(TurnSession::Waiting {
                grant_rx: grant_rx.expect("waiter channel created"),
                _guard: TurnGuard {
                    turns: Arc::clone(self),
                    turn_id: turn_id.clone(),
                },
                turn_id,
            }),
        };
        (reply, session)
    }

    fn release(&self, turn_id: &str) {
        let (_, host_busy) = self.load_reading();
        let mut queue = self.lock();
        let limit = self.effective(&queue, host_busy);
        queue.release(turn_id, limit, now_ms().unwrap_or(0), wake);
    }

    pub(crate) fn poll_busy_promotion(&self) {
        let (_, host_busy) = self.load_reading();
        let mut queue = self.lock();
        if queue.waiting_len() > 0 {
            let limit = self.effective(&queue, host_busy);
            queue.promote(limit, now_ms().unwrap_or(0), wake);
        }
    }

    pub(crate) fn snapshot(&self) -> Value {
        let (load_level, host_busy) = self.load_reading();
        self.lock()
            .snapshot_json(self.hardware, self.default_limit, load_level, host_busy)
    }

    pub(crate) fn waiting_by_agent(&self) -> HashMap<String, dure_app::HeavyTurnWaitSummaryV1> {
        self.lock().waiting_by_agent()
    }

    fn configure(
        &self,
        service: &ServiceState,
        configured_limit: Option<usize>,
        now: i64,
    ) -> Result<Value, BackendDispatchError> {
        let root = service
            .canonical_descriptor_path
            .parent()
            .ok_or_else(|| BackendDispatchError::from("backend_operation_failed"))?;
        with_descriptor_transition(root, |_| {
            if !service.is_mutation_authority() {
                return Err(crate::ControlPlaneError::Invalid(
                    "backend authority is switching generations",
                ));
            }
            let record = HeavyTurnPolicyRecordV1 {
                schema_version: 1,
                limit: configured_limit,
            };
            private_record::write(&root.join(POLICY_FILE), &record)?;
            let (load_level, host_busy) = self.load_reading();
            let mut queue = self.lock();
            queue.sync_limit(configured_limit);
            let limit = self.effective(&queue, host_busy);
            queue.promote(limit, now, wake);
            Ok(queue.configured_json(self.hardware, self.default_limit, load_level, host_busy))
        })
        .map_err(|_| {
            if !service.is_mutation_authority() {
                service.waits_for_authority()
            } else {
                BackendDispatchError::from("backend_operation_failed")
            }
        })
    }
}

pub(crate) struct TurnGuard {
    turns: Arc<HeavyTurns>,
    turn_id: String,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.turns.release(&self.turn_id);
    }
}

pub(crate) enum TurnSession {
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

fn invalid(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("backend_request_invalid").with_message(detail)
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        LIST_OPERATION => {
            let parsed: HeavyTurnListBodyV1 = serde_json::from_value(body.clone())
                .map_err(|_| invalid("heavy_turn.list request is invalid"))?;
            if parsed.schema_version != 1 {
                return Err(invalid("heavy_turn.list schemaVersion must be 1"));
            }
            state.heavy_turns.sync_policy_if_authority(state);
            Ok(state.heavy_turns.snapshot())
        }
        CONFIGURE_OPERATION => {
            let parsed: HeavyTurnConfigureBodyV1 = serde_json::from_value(body.clone())
                .map_err(|_| invalid("heavy_turn.configure request is invalid"))?;
            if parsed.schema_version != 1
                || parsed
                    .limit
                    .is_some_and(|l| !(1..=HEAVY_TURN_MAX_CONCURRENT_LIMIT).contains(&l))
            {
                return Err(invalid("heavy_turn.configure request is invalid"));
            }
            state
                .heavy_turns
                .configure(state, parsed.limit, now_ms().unwrap_or(0))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn open_acquire(
    state: Arc<ServiceState>,
    body: Value,
) -> Result<(Value, Option<TurnSession>), BackendDispatchError> {
    if !state.is_mutation_authority() {
        return Err(state.waits_for_authority());
    }
    state.heavy_turns.sync_policy_if_authority(&state);
    let parsed: AcquireBodyV1 = serde_json::from_value(body)
        .map_err(|_| invalid("heavy_turn.acquire request is invalid"))?;
    if parsed.schema_version != 1 || parsed.caller.as_ref().is_some_and(|c| !c.is_valid()) {
        return Err(invalid("heavy_turn.acquire request is invalid"));
    }
    let command = sanitize_heavy_turn_label(&parsed.command, 256)
        .ok_or_else(|| invalid("heavy_turn.acquire command must not be empty"))?;
    let agent_id = match &parsed.caller {
        Some(caller) => caller.agent(&state).await,
        None => None,
    };
    let resolved_name = match &agent_id {
        Some(id) => agent_name::called_now(&state.store, id)
            .await
            .ok()
            .flatten()
            .and_then(|n| sanitize_heavy_turn_label(&n, 128)),
        None => None,
    };
    let info = TurnInfo {
        turn_id: String::new(),
        agent_id,
        holder: resolved_name.or_else(|| {
            parsed
                .holder
                .as_deref()
                .and_then(|h| sanitize_heavy_turn_label(h, 128))
        }),
        command,
        cwd: parsed
            .cwd
            .as_deref()
            .and_then(|c| sanitize_heavy_turn_label(c, 512)),
        enqueued_at_ms: now_ms().unwrap_or(0),
        started_at_ms: None,
        position: None,
    };
    let parent = parsed
        .parent_turn_id
        .filter(|id| !id.is_empty() && id.len() <= 128);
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
            let mut recheck = tokio::time::interval(BUSY_RECHECK);
            recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            recheck.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = read_half.read_u8() => return Ok(()),
                    granted = &mut grant_rx => {
                        if granted.is_err() { return Ok(()); }
                        break;
                    }
                    _ = recheck.tick() => state.heavy_turns.poll_busy_promotion(),
                }
            }
            write_subscription_event(
                &mut write_half,
                &state,
                json!({
                    "schemaVersion": 1, "topic": "heavy_turn.granted",
                    "subscriptionRequestId": request_id, "turnId": turn_id,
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
