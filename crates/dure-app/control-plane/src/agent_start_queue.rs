//! Durable FIFO waiting line for new-agent starts (#4858).
//!
//! One line per backend, owned alongside `agent_start::start` and driven by
//! `schedule_runtime::run_loop` (no second background loop). Starts go through
//! `agent_start::start` unchanged once computer and login room open.

mod room;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dure_app::{
    AGENT_START_QUEUE_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1,
    AgentExecutionProfileV1, AgentIdV1, AgentLifecycleModeV1, AgentLifecycleStore,
    AgentRecoveryStore, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, ChildResultNotifyV1, ChildResultPolicyV1, DomainStore,
    DomainStoreErrorV1, ProviderIdV1, ProviderLaunchPermissionOverrideV1, QueueItemIdV1,
    QueuedStartRecordV1, QueuedStartRequestV1, QueuedStartSourceV1, QueuedStartWaitReasonV1,
};
use dure_app_sqlite::NativeTerminalAgentV1;
use hmux_local_platform::processor_load::ProcessorLoad;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::agent_start::place::{self, Place};
use crate::host_pass::{HostReader, HostReading};
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState, agent_start, now_ms};

pub(crate) const CAPABILITY: &str = "agent_spawn.queue.v1";
pub(crate) const ENQUEUE_OPERATION: &str = "agent_spawn.queue.enqueue";
pub(crate) const LIST_OPERATION: &str = "agent_spawn.queue.list";
pub(crate) const START_NOW_OPERATION: &str = "agent_spawn.queue.start_now";
pub(crate) const REORDER_OPERATION: &str = "agent_spawn.queue.reorder";
pub(crate) const REMOVE_OPERATION: &str = "agent_spawn.queue.remove";
pub(crate) const LIMIT_GET_OPERATION: &str = "agent_spawn.queue.limit.get";
pub(crate) const LIMIT_SET_OPERATION: &str = "agent_spawn.queue.limit.set";

pub(crate) fn takes(operation: &str) -> bool {
    matches!(
        operation,
        ENQUEUE_OPERATION
            | LIST_OPERATION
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
    /// Starts `true` so a restarted backend checks any persisted items once.
    has_waiting: AtomicBool,
    working_terminals: Mutex<BTreeSet<AgentIdV1>>,
    starting: Mutex<BTreeSet<QueueItemIdV1>>,
    #[cfg(test)]
    load_override: Mutex<Option<ProcessorLoad>>,
}

impl Default for StartQueue {
    fn default() -> Self {
        Self {
            wake: Notify::new(),
            has_waiting: AtomicBool::new(true),
            working_terminals: Mutex::new(BTreeSet::new()),
            starting: Mutex::new(BTreeSet::new()),
            #[cfg(test)]
            load_override: Mutex::new(None),
        }
    }
}

impl StartQueue {
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) async fn notified(&self) {
        self.wake.notified().await;
    }

    pub(crate) fn has_waiting(&self) -> bool {
        self.has_waiting.load(Ordering::Acquire)
    }

    fn set_has_waiting(&self, waiting: bool) {
        self.has_waiting.store(waiting, Ordering::Release);
    }

    pub(crate) fn working_terminals(&self) -> BTreeSet<AgentIdV1> {
        self.working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn replace_working_terminals(&self, next: BTreeSet<AgentIdV1>) {
        let mut guard = self
            .working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dropped = next.len() < guard.len() || guard.iter().any(|id| !next.contains(id));
        *guard = next;
        drop(guard);
        if dropped && self.has_waiting() {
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
    let mut start_obj = incoming.start.as_object().cloned().ok_or_else(invalid)?;
    if start_obj.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(invalid());
    }
    if start_obj
        .get("worktree")
        .is_some_and(|worktree| worktree["kind"] == "cloud")
    {
        return Err(
            invalid().with_message("Cloud starts run remotely and cannot wait in line here.")
        );
    }
    if start_obj
        .get("providerConversationRef")
        .is_some_and(|v| !v.is_null())
    {
        return Err(invalid().with_message("Queued starts begin a new conversation."));
    }
    let note = start_obj
        .get("note")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if !dure_app::agent_provider_launch_prompt_is_valid(note) || note.len() > 16 * 1024 {
        return Err(invalid());
    }
    let place: Place = serde_json::from_value(start_obj.get("place").cloned().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let resolved_place = place::lookup(state, &place).await?;
    let project_name = resolved_place
        .as_ref()
        .map(|resolved| resolved.project.projection().display_name.clone());

    let provider_raw = start_obj
        .get("providerId")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid().with_message("Choose a provider before queueing the agent."))?;
    let provider_id = ProviderIdV1::new(provider_raw).map_err(|_| invalid())?;
    if provider_id.as_str() == "auto"
        && (start_obj.contains_key("executionProfile")
            || start_obj.contains_key("accountChoice")
            || start_obj
                .get("worktree")
                .is_some_and(|w| w["kind"] == "existing_workspace"))
    {
        return Err(invalid());
    }
    if let Some(words) = start_obj.get("name").and_then(Value::as_str)
        && !dure_app::valid_agent_name(words)
        && dure_app::AgentNameInputV1::new(words).is_err()
    {
        return Err(invalid().with_message("Give the agent a name with words."));
    }

    // Ensure the stored start body always carries the matching idempotency key.
    start_obj.insert("idempotencyKey".into(), json!(incoming.idempotency_key));
    start_obj.remove("prepareOnly");

    // Snapshot concrete permissions at enqueue time so nothing is loosened later.
    let permission_inherited =
        if let Some(explicit) = start_obj.get("permissionOverride").filter(|v| !v.is_null()) {
            let _: ProviderLaunchPermissionOverrideV1 =
                serde_json::from_value(explicit.clone()).map_err(|_| invalid())?;
            false
        } else if provider_id.as_str() == "auto" {
            start_obj.insert("permissionOverride".into(), json!("require_approvals"));
            false
        } else {
            let defaults = state
                .store
                .provider_launch_defaults()
                .await
                .map_err(store_error)?;
            let concrete = defaults.resolve_permission_mode(&provider_id, None);
            let override_val = ProviderLaunchPermissionOverrideV1::from_concrete(&concrete);
            start_obj.insert("permissionOverride".into(), json!(override_val));
            true
        };

    // Snapshot display name of an explicit account if one was chosen.
    let account_name = resolve_account_name(state, &provider_id, &start_obj).await;
    let title = agent_start::preview_title(start_obj.get("name").and_then(Value::as_str), note);

    let request = QueuedStartRequestV1 {
        schema_version: AGENT_START_QUEUE_SCHEMA_VERSION_V1,
        start_body: Value::Object(start_obj),
        permission_inherited,
        source: incoming.source,
        title,
        project_name,
        account_name,
        notify: incoming.notify,
        no_recovery: incoming.no_recovery,
        ephemeral: incoming.ephemeral,
    };

    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    let queue_id = queue_id_for(&authority.backend_id, &incoming.idempotency_key)?;

    // Check whether an agent was already started under this idempotency key.
    if let Some(existing_spawn) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&incoming.idempotency_key)
        .await
        .map_err(store_error)?
    {
        return Ok(json!({
            "schemaVersion": 1,
            "alreadyStarted": true,
            "queueId": queue_id,
            "agentId": existing_spawn.plan.agent_id,
            "operationId": existing_spawn.operation_id,
        }));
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
    let initial_wait = match room::check_item_eligibility(state, &preview_record, now).await {
        Err(reason) => Some(reason),
        Ok(()) if !current_room.has_room() => Some(current_room.busy_reason()),
        Ok(()) => None,
    };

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
    state.start_queue.set_has_waiting(true);
    state.start_queue.wake();

    Ok(json!({
        "schemaVersion": 1,
        "item": project_item(&record, ordinal),
        "room": current_room,
    }))
}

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
    let mut projected = Vec::with_capacity(items.len());
    for (index, mut item) in items.into_iter().enumerate() {
        let live_reason = match room::check_item_eligibility(state, &item, now).await {
            Err(reason) => Some(reason),
            Ok(()) if !current_room.has_room() => Some(current_room.busy_reason()),
            Ok(()) => None,
        };
        if live_reason != item.wait_reason {
            let _ = state
                .store
                .update_queued_agent_start_wait(&item.queue_id, live_reason.as_ref(), now)
                .await;
            item.wait_reason = live_reason;
        }
        projected.push(project_item(&item, index + 1));
    }
    Ok(json!({
        "schemaVersion": 1,
        "items": projected,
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
    let Some(_claim) = state.start_queue.try_claim(&item.queue_id) else {
        return Err(BackendDispatchError::retry_same(
            "agent_start_queue_starting",
            "That queued item is already starting.",
        ));
    };
    let now = now_ms().map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
    // Start now bypasses computer room only; login, account, model and
    // permissions are still checked and never loosened.
    if let Err(reason) = room::check_item_eligibility(state, &item, now).await {
        let _ = state
            .store
            .update_queued_agent_start_wait(&item.queue_id, Some(&reason), now)
            .await;
        return Err(
            BackendDispatchError::terminal("agent_start_queue_start_blocked")
                .with_message("This queued start cannot launch now because its login or settings are unavailable.")
                .with_details(json!({ "queueId": item.queue_id, "waitReason": reason })),
        );
    }
    let started = match execute_queued_start(state, authority, &item).await {
        Ok(started) => started,
        Err(error) => {
            record_start_error(state, &item, &error, now).await;
            return Err(error);
        }
    };
    let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
    Ok(json!({
        "schemaVersion": 1,
        "queueId": item.queue_id,
        "started": started,
    }))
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
    state.start_queue.wake();
    let position = items
        .iter()
        .position(|item| item.queue_id == incoming.queue_id)
        .map_or(1, |i| i + 1);
    let projected: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(i, item)| project_item(item, i + 1))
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
        "removed": project_item(&removed, 0),
        "request": removed.request,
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
    state.start_queue.wake();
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
    if !state.is_mutation_authority() || !state.start_queue.has_waiting() {
        return Ok(());
    }
    let items = state
        .store
        .queued_agent_starts()
        .await
        .map_err(store_error)?;
    if items.is_empty() {
        state.start_queue.set_has_waiting(false);
        return Ok(());
    }
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let mut current_room = room::computer_room(state).await;
    for item in items {
        // Reconcile crash recovery: if this start already completed before
        // restart, remove its queue row without starting a duplicate.
        if let Ok(Some(existing)) = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&item.idempotency_key)
            .await
            && existing.state == AgentSpawnJournalStateV1::Succeeded
        {
            let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
            continue;
        }
        if let Err(reason) = room::check_item_eligibility(state, &item, observed_at_ms).await {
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
        let Some(_claim) = state.start_queue.try_claim(&item.queue_id) else {
            continue;
        };
        match execute_queued_start(state, &authority, &item).await {
            Ok(_) => {
                let _ = state.store.remove_queued_agent_start(&item.queue_id).await;
                current_room.working_agents = current_room.working_agents.saturating_add(1);
            }
            Err(error) => {
                record_start_error(state, &item, &error, observed_at_ms).await;
            }
        }
    }
    Ok(())
}

async fn record_start_error(
    state: &ServiceState,
    item: &QueuedStartRecordV1,
    error: &BackendDispatchError,
    observed_at_ms: i64,
) {
    let provider = item.request.start_body["providerId"]
        .as_str()
        .unwrap_or("unknown");
    let model = item.request.start_body["model"].as_str().map(str::to_owned);
    let reason = room::classify_start_error(
        provider,
        item.request.account_name.clone(),
        model,
        &error.code,
        error.details.as_ref(),
    );
    let _ = state
        .store
        .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
        .await;
}

/// Starts one queued item through `agent_start::start` (prepare -> optional
/// run policies -> apply), keeping one start path for Auto, accounts and notes.
async fn execute_queued_start(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    item: &QueuedStartRecordV1,
) -> Result<Value, BackendDispatchError> {
    let source = match item.request.source {
        QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
        QueuedStartSourceV1::Phone => agent_start::Source::Phone,
    };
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
        let _ = state.store.put_child_result_policy(&policy).await;
    }
    if item.request.no_recovery {
        let _ = state
            .store
            .put_agent_recovery_pin(&receipt.plan.agent_id, true, now)
            .await;
    }
    if item.request.ephemeral {
        let _ = state
            .store
            .put_agent_lifecycle(
                &receipt.plan.agent_id,
                AgentLifecycleModeV1::Ephemeral,
                None,
                now,
            )
            .await;
    }

    let mut apply_body = item.request.start_body.clone();
    if let Some(obj) = apply_body.as_object_mut() {
        obj.insert("prepareOnly".into(), json!(false));
        obj.remove("accountChoice");
        obj.insert("providerId".into(), json!(receipt.plan.request.provider_id));
        obj.insert(
            "executionProfile".into(),
            json!(receipt.plan.request.execution_profile),
        );
        obj.insert(
            "worktree".into(),
            serde_json::to_value(&receipt.plan.request.worktree).map_err(|_| invalid())?,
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
    let apply_source = match item.request.source {
        QueuedStartSourceV1::DesktopOrCli => agent_start::Source::DesktopOrCli,
        QueuedStartSourceV1::Phone => agent_start::Source::Phone,
    };
    agent_start::start(state, authority, apply_source, &apply_body).await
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
    start: &Map<String, Value>,
) -> Option<String> {
    let profile: AgentExecutionProfileV1 = start
        .get("executionProfile")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok())?;
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = profile
    else {
        return None;
    };
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .unwrap_or_default();
    Some(
        agent_start::account_label(&names, &reference_id, credential_generation.as_deref())
            .to_owned(),
    )
}

fn project_item(record: &QueuedStartRecordV1, ordinal: usize) -> Value {
    let start = &record.request.start_body;
    let can_start_now = record
        .wait_reason
        .as_ref()
        .is_none_or(QueuedStartWaitReasonV1::allows_start_now);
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
        "note": start["note"],
        "createdAtMs": record.created_at_ms,
        "updatedAtMs": record.updated_at_ms,
        "waitReason": record.wait_reason,
        "canStartNow": can_start_now,
    })
}
