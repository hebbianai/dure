//! Durable FIFO waiting line for new-agent starts (#4858).
//!
//! One line per backend, owned alongside `agent_start::start` and driven by
//! `schedule_runtime::run_loop` (no second background loop). Starts go through
//! `agent_start::start` unchanged once computer and login room open.

mod room;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use dure_app::{
    AGENT_START_QUEUE_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1,
    AgentExecutionProfileV1, AgentIdV1, AgentLifecycleModeV1, AgentLifecycleStore,
    AgentRecoveryStore, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnRecoveryDirectiveV1, ChildResultNotifyV1,
    ChildResultPolicyV1, DomainStore, DomainStoreErrorV1, ProviderIdV1,
    ProviderLaunchPermissionOverrideV1, QueueItemIdV1, QueuedStartRecordV1, QueuedStartRequestV1,
    QueuedStartSourceV1, QueuedStartWaitReasonV1,
};
use dure_app_sqlite::NativeTerminalAgentV1;
use hmux_local_platform::processor_load::ProcessorLoad;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::agent_start::place;
use crate::host_pass::{HostReader, HostReading};
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState, agent_start, now_ms};

pub(crate) const CAPABILITY: &str = "agent_spawn.queue.v1";
pub(crate) const ENQUEUE_OPERATION: &str = "agent_spawn.queue.enqueue";
pub(crate) const LIST_OPERATION: &str = "agent_spawn.queue.list";
pub(crate) const GET_OPERATION: &str = "agent_spawn.queue.get";
pub(crate) const START_NOW_OPERATION: &str = "agent_spawn.queue.start_now";
pub(crate) const REORDER_OPERATION: &str = "agent_spawn.queue.reorder";
pub(crate) const REMOVE_OPERATION: &str = "agent_spawn.queue.remove";
pub(crate) const LIMIT_GET_OPERATION: &str = "agent_spawn.queue.limit.get";
pub(crate) const LIMIT_SET_OPERATION: &str = "agent_spawn.queue.limit.set";

const NOTE_PREVIEW_CHARS: usize = 240;

pub(crate) fn takes(operation: &str) -> bool {
    matches!(
        operation,
        ENQUEUE_OPERATION
            | LIST_OPERATION
            | GET_OPERATION
            | START_NOW_OPERATION
            | REORDER_OPERATION
            | REMOVE_OPERATION
            | LIMIT_GET_OPERATION
            | LIMIT_SET_OPERATION
    )
}

/// Shared runtime state for the waiting line on one backend.
pub(crate) struct StartQueue {
    wake: Notify,
    /// Bit 0 = waiting items may exist; upper 63 bits = monotonic enqueue epoch.
    /// Starts at `1` so a restarted backend checks any persisted rows once.
    wait_state: AtomicU64,
    host_pass_gen: AtomicU64,
    working_terminals: Mutex<BTreeSet<AgentIdV1>>,
    /// Terminal agents launched by the queue, held in the working count until
    /// two subsequent `HostPass` snapshots have observed them.
    recent_starts: Mutex<BTreeMap<AgentIdV1, u64>>,
    starting: Mutex<BTreeSet<QueueItemIdV1>>,
    #[cfg(test)]
    load_override: Mutex<Option<ProcessorLoad>>,
}

impl Default for StartQueue {
    fn default() -> Self {
        Self {
            wake: Notify::new(),
            wait_state: AtomicU64::new(1),
            host_pass_gen: AtomicU64::new(0),
            working_terminals: Mutex::new(BTreeSet::new()),
            recent_starts: Mutex::new(BTreeMap::new()),
            starting: Mutex::new(BTreeSet::new()),
            #[cfg(test)]
            load_override: Mutex::new(None),
        }
    }
}

impl StartQueue {
    /// Atomically bumps the epoch and marks the queue as having waiting items,
    /// preventing any concurrent empty-queue `tick` from clearing the bit.
    pub(crate) fn mark_waiting_and_wake(&self) {
        let mut current = self.wait_state.load(Ordering::Acquire);
        loop {
            let next = (current.wrapping_add(2)) | 1;
            match self.wait_state.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        self.wake.notify_one();
    }

    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) async fn notified(&self) {
        self.wake.notified().await;
    }

    pub(crate) fn has_waiting(&self) -> bool {
        (self.wait_state.load(Ordering::Acquire) & 1) != 0
    }

    fn wait_snapshot(&self) -> u64 {
        self.wait_state.load(Ordering::Acquire)
    }

    fn clear_waiting_if_unchanged(&self, snapshot: u64) {
        let _ = self.wait_state.compare_exchange(
            snapshot,
            snapshot & !1,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub(crate) fn working_terminals(&self) -> BTreeSet<AgentIdV1> {
        let mut working = self
            .working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let pass = self.host_pass_gen.load(Ordering::Acquire);
        let recent = self.recent_starts.lock().unwrap_or_else(|e| e.into_inner());
        for (agent_id, expires_pass) in recent.iter() {
            if pass < *expires_pass {
                working.insert(agent_id.clone());
            }
        }
        working
    }

    pub(crate) fn note_started_terminal(&self, agent_id: AgentIdV1) {
        let expires_pass = self.host_pass_gen.load(Ordering::Acquire).saturating_add(2);
        self.recent_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id, expires_pass);
    }

    fn replace_working_terminals(&self, next: BTreeSet<AgentIdV1>) {
        let pass = self.host_pass_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let expired_recent = {
            let mut recent = self.recent_starts.lock().unwrap_or_else(|e| e.into_inner());
            let before = recent.len();
            recent
                .retain(|agent_id, expires_pass| pass < *expires_pass && !next.contains(agent_id));
            recent.len() < before
        };
        let mut guard = self
            .working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dropped = next.len() < guard.len() || guard.iter().any(|id| !next.contains(id));
        *guard = next;
        drop(guard);
        if (dropped || expired_recent) && self.has_waiting() {
            self.wake();
        }
    }

    pub(crate) fn in_flight(&self) -> usize {
        self.starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    fn try_claim(self: &Arc<Self>, queue_id: &QueueItemIdV1) -> Option<StartClaim> {
        let mut guard = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(queue_id.clone()) {
            return None;
        }
        Some(StartClaim {
            queue: Arc::clone(self),
            queue_id: queue_id.clone(),
        })
    }

    pub(crate) fn read_processor_load(&self) -> ProcessorLoad {
        #[cfg(test)]
        if let Some(load) = *self.load_override.lock().unwrap_or_else(|e| e.into_inner()) {
            return load;
        }
        ProcessorLoad::read()
    }

    #[cfg(test)]
    pub(crate) fn set_load_override(&self, load: Option<ProcessorLoad>) {
        *self.load_override.lock().unwrap_or_else(|e| e.into_inner()) = load;
    }

    #[cfg(test)]
    pub(crate) fn set_working_terminals_for_test(&self, agents: BTreeSet<AgentIdV1>) {
        self.replace_working_terminals(agents);
    }

    /// HostPass reader that records which native terminal agents are currently
    /// working without issuing any extra probes.
    pub(crate) fn reader(self: &Arc<Self>) -> QueueTerminalReader {
        QueueTerminalReader {
            queue: Arc::clone(self),
            seen: BTreeSet::new(),
        }
    }
}

struct StartClaim {
    queue: Arc<StartQueue>,
    queue_id: QueueItemIdV1,
}

impl Drop for StartClaim {
    fn drop(&mut self) {
        self.queue
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.queue_id);
    }
}

pub(crate) struct QueueTerminalReader {
    queue: Arc<StartQueue>,
    seen: BTreeSet<AgentIdV1>,
}

impl HostReader for QueueTerminalReader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        !agent.unfinished_attempt && authority.is_some()
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        if reading.working() {
            self.seen.insert(reading.agent_id.clone());
        }
    }

    fn finish(&mut self, complete: bool) {
        let seen = std::mem::take(&mut self.seen);
        if complete {
            self.queue.replace_working_terminals(seen);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnqueueBody {
    schema_version: u16,
    idempotency_key: String,
    start: Value,
    #[serde(default)]
    source: QueuedStartSourceV1,
    #[serde(default)]
    notify: Option<String>,
    #[serde(default)]
    no_recovery: bool,
    #[serde(default)]
    ephemeral: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ItemIdBody {
    schema_version: u16,
    queue_id: QueueItemIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReorderBody {
    schema_version: u16,
    queue_id: QueueItemIdV1,
    #[serde(rename = "move")]
    direction: ReorderDirection,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReorderDirection {
    Up,
    First,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LimitSetBody {
    schema_version: u16,
    max_working: Option<u32>,
}

fn invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_spawn_request_invalid")
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::IdempotencyConflict { .. } => {
            BackendDispatchError::terminal("agent_spawn_idempotency_conflict")
        }
        DomainStoreErrorV1::NotFound { .. } => {
            BackendDispatchError::terminal("agent_start_queue_not_found")
        }
        DomainStoreErrorV1::InvalidRecord { reason, .. } => invalid().with_message(&reason),
        DomainStoreErrorV1::Storage { code, detail } if code == "agent_start_queue_full" => {
            BackendDispatchError::terminal("agent_start_queue_full").with_message(&detail)
        }
        _ => BackendDispatchError::from("agent_start_queue_store_failed"),
    }
}

fn queue_id_for(
    backend_id: &str,
    idempotency_key: &str,
) -> Result<QueueItemIdV1, BackendDispatchError> {
    let mut hash = Sha256::new();
    hash.update(b"dure.agent-start-queue.v1\0");
    hash.update(backend_id.as_bytes());
    hash.update(b"\0");
    hash.update(idempotency_key.as_bytes());
    let hex = format!("{:x}", hash.finalize());
    QueueItemIdV1::new(format!("queue-{}", &hex[..12])).map_err(|_| invalid())
}

fn start_source(source: QueuedStartSourceV1) -> agent_start::Source {
    match source {
        QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
        QueuedStartSourceV1::Phone => agent_start::Source::Phone,
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    operation: &str,
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    if !required_capabilities.iter().any(|cap| cap == CAPABILITY) {
        return Err(
            BackendDispatchError::terminal("backend_capability_required")
                .with_message("Update the backend to queue starts for when there is room."),
        );
    }
    match operation {
        ENQUEUE_OPERATION => enqueue(state, authority, body).await,
        LIST_OPERATION => list(state, body).await,
        GET_OPERATION => get(state, body).await,
        START_NOW_OPERATION => start_now(state, authority, body).await,
        REORDER_OPERATION => reorder(state, body).await,
        REMOVE_OPERATION => remove(state, body).await,
        LIMIT_GET_OPERATION => limit_get(state, body).await,
        LIMIT_SET_OPERATION => limit_set(state, body).await,
        _ => Err(invalid()),
    }
}

async fn enqueue(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let incoming: EnqueueBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1
        || !crate::valid_token(&incoming.idempotency_key)
    {
        return Err(invalid());
    }
    if let Some(notify) = &incoming.notify {
        parse_notify_mode(notify)?;
    }

    let parsed = room::QueuedStartBody::parse(&incoming.start)?;
    parsed.validate(state, incoming.source)?;
    let request = build_queued_request(state, &incoming, &parsed).await?;

    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    let queue_id = queue_id_for(&authority.backend_id, &incoming.idempotency_key)?;

    if let Some(existing_spawn) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&incoming.idempotency_key)
        .await
        .map_err(store_error)?
    {
        let same_provider = parsed.provider_id.as_str() == "auto"
            || existing_spawn.plan.request.provider_id == parsed.provider_id;
        let same_prompt = agent_start::prompt_matches_receipt(
            &parsed.note,
            &parsed.attachments,
            existing_spawn.plan.request.prompt_digest.as_ref(),
        );
        if !same_provider || !same_prompt {
            return Err(BackendDispatchError::terminal(
                "agent_spawn_idempotency_conflict",
            ));
        }
        if matches!(
            existing_spawn.state,
            AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain
        ) {
            return Ok(json!({
                "schemaVersion": 1,
                "alreadyStarted": true,
                "queueId": queue_id,
                "agentId": existing_spawn.plan.agent_id,
                "operationId": existing_spawn.operation_id,
            }));
        }
    }

    let preview_record = QueuedStartRecordV1 {
        queue_id: queue_id.clone(),
        idempotency_key: incoming.idempotency_key.clone(),
        position: 0,
        created_at_ms: now,
        updated_at_ms: now,
        request: request.clone(),
        wait_reason: None,
    };
    let current_room = room::computer_room(state).await;
    let eligibility = room::check_item_eligibility(state, &preview_record, now, None).await;
    let initial_wait = room::combine_wait_reason(eligibility, &current_room, None);

    let (record, ordinal) = state
        .store
        .enqueue_agent_start(
            &queue_id,
            &incoming.idempotency_key,
            &request,
            initial_wait.as_ref(),
            now,
        )
        .await
        .map_err(store_error)?;
    state.start_queue.mark_waiting_and_wake();

    Ok(json!({
        "schemaVersion": 1,
        "item": project_summary(&record, ordinal, record.wait_reason.as_ref()),
        "room": current_room,
    }))
}

async fn build_queued_request(
    state: &ServiceState,
    incoming: &EnqueueBody,
    parsed: &room::QueuedStartBody,
) -> Result<QueuedStartRequestV1, BackendDispatchError> {
    let resolved_place = place::lookup(state, &parsed.place).await?;
    let project_name = resolved_place
        .as_ref()
        .map(|resolved| resolved.project.projection().display_name.clone());

    let mut start_obj = incoming.start.as_object().cloned().ok_or_else(invalid)?;
    start_obj.insert("idempotencyKey".into(), json!(incoming.idempotency_key));
    start_obj.remove("prepareOnly");

    // Snapshot concrete permissions at enqueue time so nothing is loosened later.
    let permission_inherited = if parsed.permission_override.is_some() {
        false
    } else if parsed.provider_id.as_str() == "auto" {
        start_obj.insert("permissionOverride".into(), json!("require_approvals"));
        false
    } else {
        let defaults = state
            .store
            .provider_launch_defaults()
            .await
            .map_err(store_error)?;
        let concrete = defaults.resolve_permission_mode(&parsed.provider_id, None);
        let override_val = ProviderLaunchPermissionOverrideV1::from_concrete(&concrete);
        start_obj.insert("permissionOverride".into(), json!(override_val));
        true
    };

    let account_name = resolve_account_name(
        state,
        &parsed.provider_id,
        parsed.execution_profile.as_ref(),
    )
    .await;
    let title = agent_start::preview_title(parsed.name.as_deref(), &parsed.note);

    Ok(QueuedStartRequestV1 {
        schema_version: AGENT_START_QUEUE_SCHEMA_VERSION_V1,
        start_body: Value::Object(start_obj),
        permission_inherited,
        source: incoming.source,
        title,
        project_name,
        account_name,
        notify: incoming.notify.clone(),
        no_recovery: incoming.no_recovery,
        ephemeral: incoming.ephemeral,
    })
}

/// Strictly read-only observation: computes live wait reasons in memory without
/// writing to SQLite so non-authority readers can safely inspect the queue.
async fn list(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: ListBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    let items = state
        .store
        .queued_agent_starts()
        .await
        .map_err(store_error)?;
    let current_room = room::computer_room(state).await;
    let now = now_ms().unwrap_or(0);
    let mut auto_cache = room::AutoRoomCache::default();
    let mut projected = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let eligibility =
            room::check_item_eligibility(state, item, now, Some(&mut auto_cache)).await;
        let live_reason =
            room::combine_wait_reason(eligibility, &current_room, item.wait_reason.as_ref());
        projected.push(project_summary(item, index + 1, live_reason.as_ref()));
    }
    Ok(json!({
        "schemaVersion": 1,
        "items": projected,
        "room": current_room,
    }))
}

/// Strictly read-only detail lookup for one queued item (includes full `note`).
async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: ItemIdBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    let items = state
        .store
        .queued_agent_starts()
        .await
        .map_err(store_error)?;
    let Some((index, item)) = items
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.queue_id == incoming.queue_id)
    else {
        return Err(
            BackendDispatchError::terminal("agent_start_queue_not_found")
                .with_message("That queued item is no longer waiting in line."),
        );
    };
    let current_room = room::computer_room(state).await;
    let now = now_ms().unwrap_or(0);
    let eligibility = room::check_item_eligibility(state, item, now, None).await;
    let live_reason =
        room::combine_wait_reason(eligibility, &current_room, item.wait_reason.as_ref());
    Ok(json!({
        "schemaVersion": 1,
        "item": project_detail(item, index + 1, live_reason.as_ref()),
        "room": current_room,
    }))
}

async fn start_now(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let incoming: ItemIdBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    // Acquire the per-item claim before reading SQLite so a concurrent remove
    // can never race with start_now and launch an explicitly deleted item.
    let Some(_claim) = state.start_queue.try_claim(&incoming.queue_id) else {
        return Err(BackendDispatchError::retry_same(
            "agent_start_queue_starting",
            "That queued item is already starting.",
        ));
    };
    let Some(item) = state
        .store
        .queued_agent_start(&incoming.queue_id)
        .await
        .map_err(store_error)?
    else {
        return Err(
            BackendDispatchError::terminal("agent_start_queue_not_found")
                .with_message("That queued item is no longer waiting in line."),
        );
    };
    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    // Start now bypasses computer room only; login, account, model and
    // permissions are still checked and never loosened.
    if let Err(reason) = room::check_item_eligibility(state, &item, now, None).await {
        let _ = state
            .store
            .update_queued_agent_start_wait(&item.queue_id, Some(&reason), now)
            .await;
        return Err(start_blocked_error(&item.queue_id, &reason));
    }
    match execute_queued_start(state, authority, &item).await {
        Ok(QueuedStartOutcome::Launched {
            payload,
            agent_id,
            is_terminal,
        }) => {
            if is_terminal {
                state.start_queue.note_started_terminal(agent_id);
            }
            let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
            Ok(json!({
                "schemaVersion": 1,
                "queueId": item.queue_id,
                "started": payload,
            }))
        }
        Ok(QueuedStartOutcome::ParkedFolderTrust { payload }) => {
            let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
            Ok(json!({
                "schemaVersion": 1,
                "queueId": item.queue_id,
                "started": payload,
            }))
        }
        Ok(QueuedStartOutcome::StageFailed { code }) => {
            let reason = record_start_failure_code(state, &item, &code, None, now).await;
            Err(start_blocked_error(&item.queue_id, &reason))
        }
        Err(error) => {
            let reason =
                record_start_failure_code(state, &item, &error.code, error.details.as_ref(), now)
                    .await;
            Err(start_blocked_error(&item.queue_id, &reason))
        }
    }
}

fn start_blocked_error(
    queue_id: &QueueItemIdV1,
    reason: &QueuedStartWaitReasonV1,
) -> BackendDispatchError {
    BackendDispatchError::terminal("agent_start_queue_start_blocked")
        .with_message(
            "This queued start cannot launch now because its login or settings are unavailable.",
        )
        .with_details(json!({ "queueId": queue_id, "waitReason": reason }))
}

async fn reorder(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: ReorderBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    let items = state
        .store
        .reorder_queued_agent_start(
            &incoming.queue_id,
            matches!(incoming.direction, ReorderDirection::First),
            now,
        )
        .await
        .map_err(store_error)?;
    state.start_queue.mark_waiting_and_wake();
    let position = items
        .iter()
        .position(|item| item.queue_id == incoming.queue_id)
        .map_or(1, |i| i + 1);
    let projected: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(i, item)| project_summary(item, i + 1, item.wait_reason.as_ref()))
        .collect();
    Ok(json!({
        "schemaVersion": 1,
        "queueId": incoming.queue_id,
        "position": position,
        "items": projected,
    }))
}

async fn remove(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: ItemIdBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    let Some(_claim) = state.start_queue.try_claim(&incoming.queue_id) else {
        return Err(BackendDispatchError::retry_same(
            "agent_start_queue_starting",
            "That queued item is already starting.",
        ));
    };
    let Some(removed) = state
        .store
        .remove_queued_agent_start(&incoming.queue_id)
        .await
        .map_err(store_error)?
    else {
        return Err(
            BackendDispatchError::terminal("agent_start_queue_not_found")
                .with_message("That queued item is no longer waiting in line."),
        );
    };
    Ok(json!({
        "schemaVersion": 1,
        "queueId": removed.queue_id,
        "removed": project_summary(&removed, 0, removed.wait_reason.as_ref()),
    }))
}

async fn limit_get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: ListBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    Ok(json!({
        "schemaVersion": 1,
        "room": room::computer_room(state).await,
    }))
}

async fn limit_set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let incoming: LimitSetBody = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(invalid());
    }
    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    state
        .store
        .set_agent_start_queue_limit(incoming.max_working, now)
        .await
        .map_err(store_error)?;
    state.start_queue.mark_waiting_and_wake();
    Ok(json!({
        "schemaVersion": 1,
        "room": room::computer_room(state).await,
    }))
}

/// Evaluates the waiting line in FIFO order and starts ready items while room
/// permits. Called by `schedule_runtime::run_loop` on ticks and wakeups.
pub(crate) async fn tick(
    state: &ServiceState,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    if !state.is_mutation_authority() {
        return Ok(());
    }
    let wait_snapshot = state.start_queue.wait_snapshot();
    if (wait_snapshot & 1) == 0 {
        return Ok(());
    }
    let items = state
        .store
        .queued_agent_starts()
        .await
        .map_err(store_error)?;
    if items.is_empty() {
        state.start_queue.clear_waiting_if_unchanged(wait_snapshot);
        return Ok(());
    }
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let mut current_room = room::computer_room(state).await;
    for listed in items {
        // Acquire the claim first and re-read SQLite so an item removed right
        // before this iteration can never be launched.
        let Some(_claim) = state.start_queue.try_claim(&listed.queue_id) else {
            continue;
        };
        let Ok(Some(item)) = state.store.queued_agent_start(&listed.queue_id).await else {
            continue;
        };

        // Reconcile crash recovery: if this start already launched before
        // restart, remove its queue row without starting a duplicate.
        if let Ok(Some(existing)) = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&item.idempotency_key)
            .await
            && matches!(
                existing.state,
                AgentSpawnJournalStateV1::Succeeded
                    | AgentSpawnJournalStateV1::PromptDeliveryUncertain
            )
        {
            let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
            continue;
        }

        // Do not spin in a 30s failure loop on an item whose launch previously
        // failed with a non-transient error; the person can take it out or retry.
        if matches!(
            item.wait_reason,
            Some(QueuedStartWaitReasonV1::StartBlocked { .. })
        ) {
            continue;
        }

        let eligibility = room::check_item_eligibility(state, &item, observed_at_ms, None).await;
        if let Err(reason) = eligibility {
            if item.wait_reason.as_ref() != Some(&reason) {
                let _ = state
                    .store
                    .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
                    .await;
            }
            continue;
        }
        if !current_room.has_room() {
            let reason = current_room.busy_reason();
            if item.wait_reason.as_ref() != Some(&reason) {
                let _ = state
                    .store
                    .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
                    .await;
            }
            continue;
        }

        match execute_queued_start(state, &authority, &item).await {
            Ok(QueuedStartOutcome::Launched {
                agent_id,
                is_terminal,
                ..
            }) => {
                if is_terminal {
                    state.start_queue.note_started_terminal(agent_id);
                }
                let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
                current_room.working_agents = current_room.working_agents.saturating_add(1);
            }
            Ok(QueuedStartOutcome::ParkedFolderTrust { .. }) => {
                let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
            }
            Ok(QueuedStartOutcome::StageFailed { code }) => {
                let _ = record_start_failure_code(state, &item, &code, None, observed_at_ms).await;
            }
            Err(error) => {
                let _ = record_start_failure_code(
                    state,
                    &item,
                    &error.code,
                    error.details.as_ref(),
                    observed_at_ms,
                )
                .await;
            }
        }
    }
    Ok(())
}

enum QueuedStartOutcome {
    Launched {
        payload: Value,
        agent_id: AgentIdV1,
        is_terminal: bool,
    },
    ParkedFolderTrust {
        payload: Value,
    },
    StageFailed {
        code: String,
    },
}

/// Starts one queued item through `agent_start::start` (prepare -> optional
/// run policies -> apply), keeping one start path for Auto, accounts and notes.
async fn execute_queued_start(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    item: &QueuedStartRecordV1,
) -> Result<QueuedStartOutcome, BackendDispatchError> {
    let source = start_source(item.request.source);
    let mut prepare_body = item.request.start_body.clone();
    if let Some(obj) = prepare_body.as_object_mut() {
        obj.insert("prepareOnly".into(), json!(true));
    }
    let prepared = agent_start::start(state, authority, source, &prepare_body).await?;
    let receipt: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(prepared["receipt"].clone())
            .map_err(|_| BackendDispatchError::from("agent_spawn_plan_invalid"))?;

    let now = now_ms().unwrap_or(item.updated_at_ms);
    if let Some(notify) = &item.request.notify {
        let mode = parse_notify_mode(notify)?;
        let policy = ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: receipt.operation_id.clone(),
            notify: mode,
            updated_at_ms: now,
        };
        state
            .store
            .put_child_result_policy(&policy)
            .await
            .map_err(store_error)?;
    }
    if item.request.no_recovery {
        state
            .store
            .put_agent_recovery_pin(&receipt.plan.agent_id, true, now)
            .await
            .map_err(store_error)?;
    }
    if item.request.ephemeral {
        state
            .store
            .put_agent_lifecycle(
                &receipt.plan.agent_id,
                AgentLifecycleModeV1::Ephemeral,
                None,
                now,
            )
            .await
            .map_err(store_error)?;
    }

    // Keep the original `worktree` wire shape intact (`AgentSpawnPreviewWorktree`);
    // only fill in the concrete provider, executionProfile and model chosen in prepare.
    let mut apply_body = item.request.start_body.clone();
    if let Some(obj) = apply_body.as_object_mut() {
        obj.insert("prepareOnly".into(), json!(false));
        obj.remove("accountChoice");
        obj.insert("providerId".into(), json!(receipt.plan.request.provider_id));
        obj.insert(
            "executionProfile".into(),
            json!(receipt.plan.request.execution_profile),
        );
        match &receipt.plan.request.model {
            Some(model) => {
                obj.insert("model".into(), json!(model));
            }
            None => {
                obj.remove("model");
            }
        }
    }
    let applied = agent_start::start(
        state,
        authority,
        start_source(item.request.source),
        &apply_body,
    )
    .await?;
    let applied_receipt: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(applied["receipt"].clone())
            .map_err(|_| BackendDispatchError::from("agent_spawn_plan_invalid"))?;

    let is_terminal = applied_receipt.plan.launch.interaction_profile()
        == dure_app::AgentInteractionProfileV1::NativeCli;
    match applied_receipt.state {
        AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain => {
            Ok(QueuedStartOutcome::Launched {
                payload: applied,
                agent_id: applied_receipt.plan.agent_id,
                is_terminal,
            })
        }
        AgentSpawnJournalStateV1::RetryRequired
        | AgentSpawnJournalStateV1::Failed
        | AgentSpawnJournalStateV1::ManualInterventionRequired
        | AgentSpawnJournalStateV1::InspectBeforeRetry
        | AgentSpawnJournalStateV1::Applying
        | AgentSpawnJournalStateV1::ReadyToSucceed => {
            let code = match &applied_receipt.recovery {
                AgentSpawnRecoveryDirectiveV1::RetryRequired { error_code, .. } => {
                    error_code.clone()
                }
                AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { error_code, .. } => error_code
                    .clone()
                    .or_else(|| applied_receipt.terminal_code.clone())
                    .unwrap_or_else(|| "agent_spawn_failed".into()),
                _ => applied_receipt
                    .terminal_code
                    .clone()
                    .unwrap_or_else(|| "agent_spawn_failed".into()),
            };
            if code == crate::folder_questions::WAITING {
                return Ok(QueuedStartOutcome::ParkedFolderTrust { payload: applied });
            }
            Ok(QueuedStartOutcome::StageFailed { code })
        }
    }
}

async fn record_start_failure_code(
    state: &ServiceState,
    item: &QueuedStartRecordV1,
    code: &str,
    details: Option<&Value>,
    observed_at_ms: i64,
) -> QueuedStartWaitReasonV1 {
    let provider = item.request.start_body["providerId"]
        .as_str()
        .unwrap_or("unknown");
    let model = item.request.start_body["model"].as_str().map(str::to_owned);
    let reason = room::classify_start_error(
        provider,
        item.request.account_name.clone(),
        model,
        code,
        details,
    );
    let _ = state
        .store
        .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
        .await;
    reason
}

fn parse_notify_mode(value: &str) -> Result<ChildResultNotifyV1, BackendDispatchError> {
    match value {
        "all" => Ok(ChildResultNotifyV1::All),
        "attention" => Ok(ChildResultNotifyV1::Attention),
        "none" => Ok(ChildResultNotifyV1::None),
        _ => Err(invalid()),
    }
}

async fn resolve_account_name(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    profile: Option<&AgentExecutionProfileV1>,
) -> Option<String> {
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = profile?
    else {
        return None;
    };
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .unwrap_or_default();
    Some(
        agent_start::account_label(&names, reference_id, credential_generation.as_deref())
            .to_owned(),
    )
}

fn note_preview(note: &str) -> String {
    let trimmed = note.trim();
    let mut chars = trimmed.chars();
    let preview: String = chars.by_ref().take(NOTE_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

fn project_summary(
    record: &QueuedStartRecordV1,
    ordinal: usize,
    wait_reason: Option<&QueuedStartWaitReasonV1>,
) -> Value {
    let start = &record.request.start_body;
    let can_start_now = wait_reason.is_none_or(QueuedStartWaitReasonV1::allows_start_now);
    let note = start["note"].as_str().unwrap_or("");
    json!({
        "queueId": record.queue_id,
        "idempotencyKey": record.idempotency_key,
        "position": ordinal,
        "title": record.request.title,
        "projectName": record.request.project_name,
        "providerId": start["providerId"],
        "accountName": record.request.account_name,
        "model": start.get("model").cloned().unwrap_or(Value::Null),
        "effort": start.get("effort").cloned().unwrap_or(Value::Null),
        "permissionMode": start.get("permissionOverride").cloned().unwrap_or(Value::Null),
        "notePreview": note_preview(note),
        "createdAtMs": record.created_at_ms,
        "updatedAtMs": record.updated_at_ms,
        "waitReason": wait_reason,
        "canStartNow": can_start_now,
    })
}

fn project_detail(
    record: &QueuedStartRecordV1,
    ordinal: usize,
    wait_reason: Option<&QueuedStartWaitReasonV1>,
) -> Value {
    let mut value = project_summary(record, ordinal, wait_reason);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("note".into(), record.request.start_body["note"].clone());
    }
    value
}
