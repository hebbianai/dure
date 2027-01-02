use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AGENT_START_QUEUE_SCHEMA_VERSION_V1, AgentExecutionProfileV1,
    AgentIdV1, AgentInteractionProfileV1, AgentLifecycleModeV1, AgentLifecycleStore,
    AgentNameInputV1, AgentProviderConversationPlanV1, AgentRecoveryStore,
    AgentSpawnEffortSelectionV1, AgentSpawnInteractionPreferenceV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnModelSelectionV1,
    AgentSpawnParentAgentV1, AgentSpawnParentClientV1, AgentSpawnParentV1,
    AgentSpawnPreviewIntentV1, AgentSpawnPromptDigestV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnSendDeliveryV1, AgentSpawnWorktreePolicyV1, AgentTimelineStore, ChildResultPolicyV1,
    ComputerRoomV1, DomainStore, DomainStoreErrorV1, DomainStoreFuture, ProjectIdV1,
    ProviderAccountNameV1, ProviderCredentialProfileStore, ProviderIdV1, ProviderLaunchDefaultsV1,
    ProviderLaunchPermissionOverrideV1, ProviderRecoveryPolicyV1, ProviderRecoveryStore,
    QueueItemIdV1, QueueLimitSettingV1, QueuedHandOffV1, QueuedStartEntryV1, QueuedStartRecordV1,
    QueuedStartRequestV1, QueuedStartSourceV1, QueuedStartWaitReasonV1, RestingDirectReportV1,
    WorkflowSessionPrelaunchCommandV1, agent_preview_title, classify_queued_start_error,
    combine_queue_wait_reason_for_item, parse_child_result_notify, project_queued_start_detail,
    project_queued_start_restore, project_queued_start_summary,
    project_unreadable_queued_start_detail, project_unreadable_queued_start_summary,
    provider_account_label, queue_id_for_key, unreadable_wait_reason, valid_agent_name,
};

/// Shared minimum gap for event-driven queue ticks, with a single coalesced
/// trailing wake when events arrive during the gap.
pub struct QueueEventWakeGate {
    min_gap: Duration,
    last_wake: Instant,
    pending: Option<Instant>,
}

impl QueueEventWakeGate {
    #[must_use]
    pub fn new(min_gap: Duration) -> Self {
        let now = Instant::now();
        Self {
            min_gap,
            last_wake: now.checked_sub(min_gap).unwrap_or(now),
            pending: None,
        }
    }

    pub fn clear_pending(&mut self) {
        self.pending = None;
    }

    pub fn complete_pending(&mut self) {
        self.pending = None;
        self.last_wake = Instant::now();
    }

    #[must_use]
    pub fn pending_deadline(&self) -> Option<Instant> {
        self.pending
    }

    /// Returns `true` when the caller should tick immediately; `false` when
    /// coalesced into [`Self::pending_deadline`].
    pub fn on_event(&mut self) -> bool {
        if self.last_wake.elapsed() < self.min_gap {
            self.pending.get_or_insert(self.last_wake + self.min_gap);
            false
        } else {
            self.last_wake = Instant::now();
            true
        }
    }
}

fn valid_queue_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
}

fn current_now_ms() -> Result<i64, QueueError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| QueueError::ClockUnavailable)?
        .as_millis();
    i64::try_from(millis).map_err(|_| QueueError::ClockUnavailable)
}

/// Durable store port for the new-agent start queue and its working limit.
pub trait AgentStartQueueStore: Send + Sync {
    fn recorded_work_level<'a>(
        &'a self,
        operation: &'a crate::OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<crate::WorkLevelStartV1>>;
    fn enqueue_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        idempotency_key: &'a str,
        request: &'a QueuedStartRequestV1,
        wait_reason: Option<&'a QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, (QueuedStartRecordV1, usize)>;

    fn queued_agent_starts(&self) -> DomainStoreFuture<'_, Vec<QueuedStartEntryV1>>;

    fn queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
    ) -> DomainStoreFuture<'a, Option<QueuedStartEntryV1>>;

    fn update_queued_agent_start_wait<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        wait_reason: Option<&'a QueuedStartWaitReasonV1>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, bool>;

    fn reorder_queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
        to_front: bool,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Vec<QueuedStartEntryV1>>;

    fn finish_queued_agent_start<'a>(
        &'a self,
        item: &'a QueuedStartRecordV1,
        receipt: &'a AgentSpawnJournalReceiptV1,
    ) -> DomainStoreFuture<'a, ()>;

    fn remove_queued_agent_start<'a>(
        &'a self,
        queue_id: &'a QueueItemIdV1,
    ) -> DomainStoreFuture<'a, Option<QueuedStartEntryV1>>;

    fn agent_start_queue_limit(&self) -> DomainStoreFuture<'_, Option<QueueLimitSettingV1>>;

    fn set_agent_start_queue_limit(
        &self,
        max_working: Option<u32>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'_, QueueLimitSettingV1>;

    fn put_queued_child_result_policy<'a>(
        &'a self,
        policy: &'a ChildResultPolicyV1,
    ) -> DomainStoreFuture<'a, ()>;

    fn queued_provider_account_names<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<ProviderAccountNameV1>>;
}

pub const QUEUED_WORK_LEVEL_CAPABILITY: &str = "agent_spawn.queue.work_level.v1";
pub const AGENT_SPAWN_WORK_LEVEL_CAPABILITY: &str = "agent_spawn.work_level.v1";
pub const AGENT_START_QUEUE_CAPABILITY: &str = "agent_spawn.queue.v1";
pub const AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY: &str = "agent_spawn.queue.memory_guard.v1";
pub const AGENT_SPAWN_PROVIDER_CHOICE_CAPABILITY: &str = "agent_spawn.provider_choice.v1";
pub const AGENT_START_QUEUE_ENQUEUE_OPERATION: &str = "agent_spawn.queue.enqueue";
pub const AGENT_START_QUEUE_LIST_OPERATION: &str = "agent_spawn.queue.list";
pub const AGENT_START_QUEUE_GET_OPERATION: &str = "agent_spawn.queue.get";
pub const AGENT_START_QUEUE_START_NOW_OPERATION: &str = "agent_spawn.queue.start_now";
pub const AGENT_START_QUEUE_REORDER_OPERATION: &str = "agent_spawn.queue.reorder";
pub const AGENT_START_QUEUE_REMOVE_OPERATION: &str = "agent_spawn.queue.remove";
pub const AGENT_START_QUEUE_LIMIT_GET_OPERATION: &str = "agent_spawn.queue.limit.get";
pub const AGENT_START_QUEUE_LIMIT_SET_OPERATION: &str = "agent_spawn.queue.limit.set";

pub const MAX_QUEUED_START_BODY_BYTES: usize = 32 * 1024;
pub const PROBE_CACHE_TTL_MS: i64 = 60_000;
const MAX_PROBE_CACHE_ENTRIES: usize = 64;

/// Controls whether provider-probing checks (`auto` provider room and
/// alternative login lookup) reuse the tracker's 1-minute cache, skip probing
/// on a miss, or probe afresh.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbePolicy {
    Fresh,
    Cached,
    CachedOnly,
}

#[derive(Clone, Eq, PartialEq)]
pub struct AlternativeRoomKey {
    pub project_id: ProjectIdV1,
    pub parent_agent: Option<AgentSpawnParentAgentV1>,
    pub parent: Option<AgentSpawnParentV1>,
    pub provider_id: ProviderIdV1,
    pub execution_profile: AgentExecutionProfileV1,
    pub model: Option<String>,
    pub interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    pub root: PathBuf,
}

struct TimedProbeEntry<K, V> {
    key: K,
    value: V,
    cached_at_ms: i64,
    expires_at_ms: i64,
}

struct TimedProbeCache<K, V> {
    entries: Vec<TimedProbeEntry<K, V>>,
}

impl<K, V> Default for TimedProbeCache<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<K: PartialEq, V: Clone> TimedProbeCache<K, V> {
    fn get(&self, key: &K, now_ms: i64) -> Option<V> {
        self.entries
            .iter()
            .find(|e| e.key == *key && now_ms >= e.cached_at_ms && now_ms < e.expires_at_ms)
            .map(|e| e.value.clone())
    }

    fn put(&mut self, key: K, value: V, now_ms: i64, expires_at_ms: i64) {
        self.entries
            .retain(|e| e.key != key && e.expires_at_ms > now_ms && e.cached_at_ms <= now_ms);
        if self.entries.len() >= MAX_PROBE_CACHE_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push(TimedProbeEntry {
            key,
            value,
            cached_at_ms: now_ms,
            expires_at_ms,
        });
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

#[must_use]
pub fn takes_agent_start_queue_operation(operation: &str) -> bool {
    matches!(
        operation,
        AGENT_START_QUEUE_ENQUEUE_OPERATION
            | AGENT_START_QUEUE_LIST_OPERATION
            | AGENT_START_QUEUE_GET_OPERATION
            | AGENT_START_QUEUE_START_NOW_OPERATION
            | AGENT_START_QUEUE_REORDER_OPERATION
            | AGENT_START_QUEUE_REMOVE_OPERATION
            | AGENT_START_QUEUE_LIMIT_GET_OPERATION
            | AGENT_START_QUEUE_LIMIT_SET_OPERATION
    )
}

const ALLOWED_QUEUED_START_FIELDS: &[&str] = &[
    "schemaVersion",
    "idempotencyKey",
    "note",
    "attachments",
    "place",
    "name",
    "prepareOnly",
    "unattended",
    "providerId",
    "executionProfile",
    "accountChoice",
    "worktree",
    "baseCommitSha",
    "providerConversationRef",
    "permissionOverride",
    "setupCommand",
    "model",
    "workLevel",
    "effort",
    "interactionPreference",
    "parent",
    "parentAgent",
    "parentClient",
    "parentClaim",
    "startedByAgent",
    "sendDelivery",
    "notifyBatchMs",
    "includePresentationProject",
];

pub type QueueFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Concurrency, wakeup epoch, active-terminal, and probe-cache tracking for the start queue.
pub struct StartQueueTracker {
    /// Bit 0 = waiting items may exist; upper 63 bits = monotonic enqueue epoch.
    wait_state: AtomicU64,
    host_pass_gen: AtomicU64,
    working_terminals: Mutex<BTreeSet<AgentIdV1>>,
    recent_starts: Mutex<BTreeMap<AgentIdV1, u64>>,
    starting: Mutex<BTreeSet<QueueItemIdV1>>,
    load_override: Mutex<Option<ObservedComputerLoad>>,
    level_epoch: AtomicU64,
    auto_room_cache: Mutex<TimedProbeCache<AutoRoomKey, Result<(), QueuedStartWaitReasonV1>>>,
    alternative_room_cache: Mutex<TimedProbeCache<AlternativeRoomKey, ObservedLoginRoom>>,
}

impl Default for StartQueueTracker {
    fn default() -> Self {
        Self {
            wait_state: AtomicU64::new(1),
            host_pass_gen: AtomicU64::new(0),
            working_terminals: Mutex::new(BTreeSet::new()),
            recent_starts: Mutex::new(BTreeMap::new()),
            starting: Mutex::new(BTreeSet::new()),
            load_override: Mutex::new(None),
            level_epoch: AtomicU64::new(0),
            auto_room_cache: Mutex::new(TimedProbeCache::default()),
            alternative_room_cache: Mutex::new(TimedProbeCache::default()),
        }
    }
}

impl StartQueueTracker {
    pub fn set_load_override(&self, value: Option<ObservedComputerLoad>) {
        *self.load_override.lock().unwrap_or_else(|e| e.into_inner()) = value;
    }

    #[must_use]
    pub fn load_override(&self) -> Option<ObservedComputerLoad> {
        *self.load_override.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cached_auto_room(
        &self,
        key: &AutoRoomKey,
        now_ms: i64,
    ) -> Option<Result<(), QueuedStartWaitReasonV1>> {
        self.auto_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key, now_ms)
    }

    fn cache_auto_room(
        &self,
        key: AutoRoomKey,
        outcome: Result<(), QueuedStartWaitReasonV1>,
        now_ms: i64,
        expires_at_ms: i64,
    ) {
        self.auto_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(key, outcome, now_ms, expires_at_ms);
    }

    #[must_use]
    pub fn cached_alternative_room(
        &self,
        key: &AlternativeRoomKey,
        now_ms: i64,
    ) -> Option<ObservedLoginRoom> {
        self.alternative_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key, now_ms)
    }

    pub fn cache_alternative_room(
        &self,
        key: AlternativeRoomKey,
        outcome: ObservedLoginRoom,
        now_ms: i64,
        expires_at_ms: i64,
    ) {
        self.alternative_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(key, outcome, now_ms, expires_at_ms);
    }

    fn level_epoch(&self) -> u64 {
        self.level_epoch.load(Ordering::Acquire)
    }

    pub fn clear_probe_caches(&self) {
        // A room check already in flight must not refill a changed level's cache.
        self.level_epoch.fetch_add(1, Ordering::AcqRel);
        self.auto_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.alternative_room_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
    pub fn mark_waiting(&self) {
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
    }

    pub fn has_waiting(&self) -> bool {
        (self.wait_state.load(Ordering::Acquire) & 1) != 0
    }

    pub fn wait_snapshot(&self) -> u64 {
        self.wait_state.load(Ordering::Acquire)
    }

    pub fn clear_waiting_if_unchanged(&self, snapshot: u64) {
        let _ = self.wait_state.compare_exchange(
            snapshot,
            snapshot & !1,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn working_terminals(&self) -> BTreeSet<AgentIdV1> {
        let mut working = self
            .working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let pass = self.host_pass_gen.load(Ordering::Acquire);
        for (agent_id, expires) in self
            .recent_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            if pass < *expires {
                working.insert(agent_id.clone());
            }
        }
        working
    }

    pub fn note_started_terminal(&self, agent_id: AgentIdV1) {
        let expires = self.host_pass_gen.load(Ordering::Acquire).saturating_add(2);
        self.recent_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id, expires);
    }

    /// Replaces the latest Host pass snapshot and returns `true` when working
    /// capacity freed up while items are waiting.
    pub fn replace_working_terminals(&self, next: BTreeSet<AgentIdV1>) -> bool {
        let pass = self.host_pass_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let expired_recent = {
            let mut recent = self.recent_starts.lock().unwrap_or_else(|e| e.into_inner());
            let before = recent.len();
            recent.retain(|id, expires| pass < *expires && !next.contains(id));
            recent.len() < before
        };
        let mut guard = self
            .working_terminals
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dropped = next.len() < guard.len() || guard.iter().any(|id| !next.contains(id));
        *guard = next;
        drop(guard);
        (dropped || expired_recent) && self.has_waiting()
    }

    pub fn in_flight(&self) -> usize {
        self.starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn try_claim(self: &Arc<Self>, queue_id: &QueueItemIdV1) -> Option<StartQueueClaim> {
        let mut guard = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(queue_id.clone()).then(|| StartQueueClaim {
            tracker: Arc::clone(self),
            queue_id: queue_id.clone(),
        })
    }
}

pub struct StartQueueClaim {
    tracker: Arc<StartQueueTracker>,
    queue_id: QueueItemIdV1,
}

impl Drop for StartQueueClaim {
    fn drop(&mut self) {
        self.tracker
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.queue_id);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueEnqueueBodyV1 {
    pub issue: Option<String>,
    pub schema_version: u16,
    pub idempotency_key: String,
    pub start: Value,
    #[serde(default)]
    pub permission_inherited: bool,
    #[serde(default)]
    pub source: QueuedStartSourceV1,
    #[serde(default)]
    pub notify: Option<String>,
    #[serde(default)]
    pub no_recovery: bool,
    #[serde(default)]
    pub ephemeral: bool,
    /// When true, enqueue only if this computer is critically short on memory
    /// (or if `idempotency_key` is already waiting in line); otherwise answer
    /// `{ "schemaVersion": 1, "queued": false }` without writing to the store.
    #[serde(default)]
    pub only_when_memory_short: bool,
    /// Calling agent claim used strictly to list the caller's own resting
    /// direct reports without recording a parent link (e.g. under `--no-parent`).
    #[serde(default)]
    pub caller_claim: Option<QueuedStartParentClaimV1>,
    /// Direct reports to notify when a queued `--hand-off` starts later.
    #[serde(default)]
    pub hand_off_reporters: Vec<AgentIdV1>,
    #[serde(default)]
    pub hand_off_workers: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueListBodyV1 {
    pub schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueItemIdBodyV1 {
    pub schema_version: u16,
    pub queue_id: QueueItemIdV1,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueReorderDirectionV1 {
    Up,
    First,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReorderBodyV1 {
    pub schema_version: u16,
    pub queue_id: QueueItemIdV1,
    #[serde(rename = "move")]
    pub direction: QueueReorderDirectionV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueLimitSetBodyV1 {
    pub schema_version: u16,
    pub max_working: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedStartParentClaimV1 {
    #[serde(default)]
    pub agent_id: Option<AgentIdV1>,
    #[serde(default)]
    pub session: Option<AgentSpawnParentV1>,
}

/// Domain fields of a queued `agent_spawn.start` body. Control-plane-specific
/// fields (`place`, `accountChoice`, `worktree`, `parentClaim`) are validated
/// by the control plane alongside the allowlist enforced in [`Self::parse`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedStartCoreV1 {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub note: String,
    #[serde(default)]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prepare_only: Option<bool>,
    #[serde(default)]
    pub unattended: bool,
    pub provider_id: ProviderIdV1,
    #[serde(default)]
    pub execution_profile: Option<AgentExecutionProfileV1>,
    #[serde(default)]
    pub provider_conversation_ref: Option<Value>,
    #[serde(default)]
    pub permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    #[serde(default)]
    pub setup_command: Option<WorkflowSessionPrelaunchCommandV1>,
    #[serde(default)]
    pub model: Option<AgentSpawnModelSelectionV1>,
    pub work_level: Option<crate::WorkLevelRequestV1>,
    #[serde(default)]
    pub effort: Option<AgentSpawnEffortSelectionV1>,
    #[serde(default)]
    pub interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    #[serde(default)]
    pub parent: Option<AgentSpawnParentV1>,
    #[serde(default)]
    pub parent_agent: Option<AgentSpawnParentAgentV1>,
    #[serde(default)]
    pub parent_claim: Option<QueuedStartParentClaimV1>,
    #[serde(default)]
    pub parent_client: Option<AgentSpawnParentClientV1>,
    #[serde(default)]
    pub send_delivery: Option<AgentSpawnSendDeliveryV1>,
    #[serde(default)]
    pub include_presentation_project: Option<bool>,
}

pub struct QueuedStartEnqueueFlags {
    pub source: QueuedStartSourceV1,
    pub has_cloud_worktree: bool,
    pub has_existing_workspace: bool,
    pub has_account_choice: bool,
    pub has_parent_claim: bool,
    pub known_provider: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub enum QueuedStartParseError {
    Invalid,
    TooLarge,
    UnknownField(String),
}

impl QueuedStartParseError {
    #[must_use]
    pub fn refusal_message(&self) -> Option<String> {
        match self {
            Self::UnknownField(field) => {
                let clean: String = field.chars().filter(|c| !c.is_control()).take(64).collect();
                Some(format!(
                    "Queued starts do not support `{clean}` yet; you can still start this work now without waiting in line."
                ))
            }
            Self::Invalid | Self::TooLarge => None,
        }
    }
}

impl QueuedStartCoreV1 {
    pub fn parse(value: &Value) -> Result<Self, QueuedStartParseError> {
        let obj = value.as_object().ok_or(QueuedStartParseError::Invalid)?;
        if serde_json::to_vec(value)
            .map_err(|_| QueuedStartParseError::Invalid)?
            .len()
            > MAX_QUEUED_START_BODY_BYTES
        {
            return Err(QueuedStartParseError::TooLarge);
        }
        if let Some(unknown) = obj
            .keys()
            .find(|key| !ALLOWED_QUEUED_START_FIELDS.contains(&key.as_str()))
        {
            return Err(QueuedStartParseError::UnknownField(unknown.clone()));
        }
        let core: Self =
            serde_json::from_value(value.clone()).map_err(|_| QueuedStartParseError::Invalid)?;
        // Preparation checks for the keys themselves, including null values.
        let automatic = core.provider_id.as_str() == "auto";
        if automatic && (obj.contains_key("executionProfile") || obj.contains_key("accountChoice"))
        {
            return Err(QueuedStartParseError::Invalid);
        }
        if obj.contains_key("workLevel")
            && (!automatic
                || obj.contains_key("model")
                || !core
                    .work_level
                    .as_ref()
                    .is_some_and(crate::WorkLevelRequestV1::valid))
        {
            return Err(QueuedStartParseError::Invalid);
        }
        Ok(core)
    }

    pub fn validate_for_enqueue(
        &self,
        flags: QueuedStartEnqueueFlags,
    ) -> Result<(), Option<&'static str>> {
        if self.schema_version != AGENT_SPAWN_SCHEMA_VERSION_V1 {
            return Err(None);
        }
        if flags.has_cloud_worktree {
            return Err(Some(
                "Cloud starts run remotely and cannot wait in line here.",
            ));
        }
        if self
            .provider_conversation_ref
            .as_ref()
            .is_some_and(|v| !v.is_null())
        {
            return Err(Some("Queued starts begin a new conversation."));
        }
        if let Some(words) = &self.name
            && !valid_agent_name(words)
            && AgentNameInputV1::new(words).is_err()
        {
            return Err(Some("Give the agent a name with words."));
        }
        if flags.has_parent_claim && (self.parent.is_some() || self.parent_agent.is_some()) {
            return Err(None);
        }
        if self.provider_id.as_str() == "auto" {
            if matches!(flags.source, QueuedStartSourceV1::Phone)
                || self.execution_profile.is_some()
                || flags.has_account_choice
                || flags.has_existing_workspace
            {
                return Err(None);
            }
        } else if !flags.known_provider {
            return Err(Some("Unknown provider."));
        }
        if flags.has_account_choice
            && matches!(
                self.execution_profile,
                Some(AgentExecutionProfileV1::CredentialReference {
                    credential_generation: None,
                    ..
                })
            )
        {
            return Err(None);
        }
        Ok(())
    }

    #[must_use]
    pub fn effective_parent_agent(&self) -> Option<AgentSpawnParentAgentV1> {
        self.parent_agent.clone().or_else(|| {
            self.parent_claim
                .as_ref()
                .and_then(|c| c.agent_id.clone())
                .map(|agent_id| AgentSpawnParentAgentV1 { agent_id })
        })
    }

    #[must_use]
    pub fn effective_parent(&self) -> Option<AgentSpawnParentV1> {
        self.parent
            .clone()
            .or_else(|| self.parent_claim.as_ref().and_then(|c| c.session.clone()))
    }

    pub fn preview_intent(
        &self,
        project_id: ProjectIdV1,
        provider_id: ProviderIdV1,
        execution_profile: AgentExecutionProfileV1,
    ) -> AgentSpawnPreviewIntentV1 {
        AgentSpawnPreviewIntentV1 {
            schema_version: self.schema_version,
            idempotency_key: self.idempotency_key.clone(),
            project_id,
            provider_id,
            execution_profile,
            agent_name: "queued".into(),
            agent_name_supplied: self.name.is_some(),
            worktree: AgentSpawnWorktreePolicyV1::ProjectRoot,
            provider_conversation_fork: None,
            provider_conversation_ref: AgentProviderConversationPlanV1::default(),
            permission_override: self.permission_override,
            prompt_digest: None,
            setup_command: self.setup_command.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            interaction_preference: self.interaction_preference,
            parent: self.effective_parent(),
            parent_agent: self.effective_parent_agent(),
            parent_client: self.parent_client.clone(),
            send_delivery: self.send_delivery,
        }
    }
}

impl QueuedStartRequestV1 {
    /// The preview revision is neither caller intent nor part of the stored request.
    pub fn take_level_preview(
        &mut self,
    ) -> Result<Option<(crate::WorkLevelV1, u64)>, DomainStoreErrorV1> {
        let Some(value) = self.start_body.get_mut("workLevel") else {
            return Ok(None);
        };
        let mut level: crate::WorkLevelRequestV1 =
            serde_json::from_value(value.clone()).map_err(|_| {
                DomainStoreErrorV1::InvalidRecord {
                    field: "workLevel",
                    reason: "Invalid work level.".into(),
                }
            })?;
        let revision = level.level_revision.take();
        *value = json!(level);
        Ok(revision.map(|revision| (level.kind, revision)))
    }
}

pub struct ObservedPlace {
    pub project_id: String,
    pub display_name: String,
    pub root: PathBuf,
}

pub enum HostPlaceError<E> {
    InvalidBody,
    Lookup(E),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedLoginRoom {
    Ready,
    SignedOut,
    Limited {
        resets_at_ms: i64,
        shared_pool: bool,
    },
}

#[derive(Clone, Copy)]
pub struct ObservedComputerLoad {
    pub logical_cores: Option<usize>,
    pub physical_memory_bytes: Option<u64>,
    pub load_level: &'static str,
    pub memory_level: &'static str,
    pub is_busy: bool,
}

#[derive(Clone, PartialEq)]
struct AutoRoomKey {
    level: Option<(crate::WorkLevelRequestV1, u64)>,
    project_id: Option<ProjectIdV1>,
    parent_agent: Option<AgentSpawnParentAgentV1>,
    parent: Option<AgentSpawnParentV1>,
    model: Option<AgentSpawnModelSelectionV1>,
    effort: Option<AgentSpawnEffortSelectionV1>,
    interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    send_delivery: Option<AgentSpawnSendDeliveryV1>,
    permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    has_setup_command: bool,
}

impl AutoRoomKey {
    fn from_core(
        core: &QueuedStartCoreV1,
        project_id: Option<ProjectIdV1>,
        level_epoch: u64,
    ) -> Self {
        Self {
            level: core.work_level.clone().map(|level| (level, level_epoch)),
            project_id,
            parent_agent: core.effective_parent_agent(),
            parent: core.effective_parent(),
            model: core.model.clone(),
            effort: core.effort.clone(),
            interaction_preference: core.interaction_preference,
            send_delivery: core.send_delivery,
            permission_override: core.permission_override,
            has_setup_command: core.setup_command.is_some(),
        }
    }
}

fn auto_room_cache_expiry(outcome: &Result<(), QueuedStartWaitReasonV1>, now_ms: i64) -> i64 {
    let default_expiry = now_ms.saturating_add(PROBE_CACHE_TTL_MS);
    match outcome {
        // Events can wake the queue every two seconds. Keep the answer
        // through those wakes, but let the next normal tick try again.
        Err(QueuedStartWaitReasonV1::StartBlocked {
            code,
            from_launch: false,
        }) if code == crate::PROVIDER_CHECKING_CODE => now_ms.saturating_add(10_000),
        Err(QueuedStartWaitReasonV1::UsageLimit {
            resets_at_ms: Some(reset),
            ..
        }) if *reset > now_ms => default_expiry.min(*reset),
        _ => default_expiry,
    }
}

pub enum QueueError {
    CapabilityRequired,
    Invalid(Option<String>),
    NotFound,
    AlreadyStarting,
    StartBlocked(QueueItemIdV1, QueuedStartWaitReasonV1),
    IdempotencyConflict,
    QueueFull(String),
    StoreFailed,
    ClockUnavailable,
}

pub struct QueueErrorSpec {
    pub code: &'static str,
    pub message: Option<String>,
    pub details: Option<Value>,
    pub retry_same: bool,
    pub terminal: bool,
}

impl QueueError {
    pub fn from_store(error: DomainStoreErrorV1) -> Self {
        match error {
            DomainStoreErrorV1::IdempotencyConflict { .. } => Self::IdempotencyConflict,
            DomainStoreErrorV1::NotFound { .. } => Self::NotFound,
            DomainStoreErrorV1::InvalidRecord { reason, .. } => Self::Invalid(Some(reason)),
            DomainStoreErrorV1::IdentityConflict {
                entity: "work_levels",
                ..
            } => Self::Invalid(Some(
                "These work choices changed. Review the list before starting.".into(),
            )),
            DomainStoreErrorV1::Storage {
                code: "agent_start_queue_full",
                detail,
            } => Self::QueueFull(detail),
            _ => Self::StoreFailed,
        }
    }

    #[must_use]
    pub fn wire_spec(self) -> QueueErrorSpec {
        match self {
            Self::CapabilityRequired => QueueErrorSpec {
                code: "backend_capability_required",
                message: Some("Update the backend to queue starts for when there is room.".into()),
                details: None,
                retry_same: false,
                terminal: true,
            },
            Self::Invalid(message) => QueueErrorSpec {
                code: "agent_spawn_request_invalid",
                message,
                details: None,
                retry_same: false,
                terminal: true,
            },
            Self::NotFound => QueueErrorSpec {
                code: "agent_start_queue_not_found",
                message: Some("That queued item is no longer waiting in line.".into()),
                details: None,
                retry_same: false,
                terminal: true,
            },
            Self::AlreadyStarting => QueueErrorSpec {
                code: "agent_start_queue_starting",
                message: Some("That queued item is already starting.".into()),
                details: None,
                retry_same: true,
                terminal: false,
            },
            Self::StartBlocked(queue_id, reason) => QueueErrorSpec {
                code: "agent_start_queue_start_blocked",
                message: Some(
                    "This queued start cannot launch now because its login or settings are unavailable."
                        .into(),
                ),
                details: Some(json!({ "queueId": queue_id, "waitReason": reason })),
                retry_same: false,
                terminal: true,
            },
            Self::IdempotencyConflict => QueueErrorSpec {
                code: "agent_spawn_idempotency_conflict",
                message: None,
                details: None,
                retry_same: false,
                terminal: true,
            },
            Self::QueueFull(detail) => QueueErrorSpec {
                code: "agent_start_queue_full",
                message: Some(detail),
                details: None,
                retry_same: false,
                terminal: true,
            },
            Self::StoreFailed => QueueErrorSpec {
                code: "agent_start_queue_store_failed",
                message: None,
                details: None,
                retry_same: false,
                terminal: false,
            },
            Self::ClockUnavailable => QueueErrorSpec {
                code: "agent_spawn_clock_unavailable",
                message: None,
                details: None,
                retry_same: false,
                terminal: false,
            },
        }
    }
}

fn unsupported_plan_wait_reason(
    core: &QueuedStartCoreV1,
    permission_caused: bool,
) -> QueuedStartWaitReasonV1 {
    if core.model.is_some() || core.effort.is_some() {
        QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: core.provider_id.as_str().to_owned(),
            model: core.model.as_ref().map(|m| m.as_str().to_owned()),
            from_launch: false,
        }
    } else if permission_caused {
        QueuedStartWaitReasonV1::PermissionRemoved {
            provider_id: core.provider_id.as_str().to_owned(),
        }
    } else {
        QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_plan_unsupported".into(),
            from_launch: false,
        }
    }
}

async fn build_prepared_queued_start<S: DomainStore + AgentStartQueueStore>(
    store: &S,
    incoming: &QueueEnqueueBodyV1,
    core: &QueuedStartCoreV1,
    title: String,
    project_name: Option<String>,
    hand_off: Option<QueuedHandOffV1>,
) -> Result<QueuedStartRequestV1, QueueError> {
    let account_name = match core.execution_profile.as_ref() {
        Some(AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation,
        }) => {
            let names = store
                .queued_provider_account_names(&core.provider_id)
                .await
                .unwrap_or_default();
            Some(
                provider_account_label(&names, reference_id, credential_generation.as_deref())
                    .to_owned(),
            )
        }
        _ => None,
    };
    let defaults = if core.permission_override.is_none() && core.provider_id.as_str() != "auto" {
        Some(
            store
                .provider_launch_defaults()
                .await
                .map_err(QueueError::from_store)?,
        )
    } else {
        None
    };
    let (start_body, permission_inherited) = build_queued_start_body_with_permission(
        &incoming.start,
        &incoming.idempotency_key,
        &core.provider_id,
        core.permission_override,
        incoming.permission_inherited,
        defaults.as_ref(),
    )
    .map_err(|_| QueueError::Invalid(None))?;
    Ok(QueuedStartRequestV1 {
        schema_version: AGENT_START_QUEUE_SCHEMA_VERSION_V1,
        start_body,
        permission_inherited,
        source: incoming.source,
        title,
        project_name,
        account_name,
        notify: incoming.notify.clone(),
        no_recovery: incoming.no_recovery,
        ephemeral: incoming.ephemeral,
        memory_only: incoming.only_when_memory_short,
        hand_off,
        schedule: false,
        issue: None,
    })
}

async fn build_computer_room<S>(
    store: &S,
    tracker: &StartQueueTracker,
    load: ObservedComputerLoad,
    working_chats: Vec<AgentIdV1>,
) -> ComputerRoomV1
where
    S: DomainStore + AgentTimelineStore + AgentStartQueueStore,
{
    let auto_max =
        crate::default_max_working_agents(load.logical_cores, load.physical_memory_bytes);
    let configured = store
        .agent_start_queue_limit()
        .await
        .ok()
        .flatten()
        .and_then(|s| s.max_working);
    let mut working = tracker.working_terminals();
    for agent_id in working_chats {
        if !working.contains(&agent_id)
            && !store.agent_runs_in_cloud(&agent_id).await.unwrap_or(false)
        {
            working.insert(agent_id);
        }
    }
    let working_agents =
        u32::try_from(working.len().saturating_add(tracker.in_flight())).unwrap_or(u32::MAX);
    ComputerRoomV1 {
        working_agents,
        max_working: configured.unwrap_or(auto_max),
        configured_max_working: configured,
        auto_max_working: auto_max,
        load_level: load.load_level,
        memory_level: load.memory_level,
        computer_busy: load.is_busy,
    }
}

pub struct QueueHostStaticConfig<'a> {
    pub backend_id: &'a str,
    pub mutation_authority: bool,
    pub folder_waiting_code: &'static str,
    pub folder_declined_code: &'static str,
}

pub trait QueuedStartHost: Sync {
    type Store: DomainStore
        + AgentStartQueueStore
        + AgentSpawnJournalStore
        + AgentRecoveryStore
        + AgentLifecycleStore
        + AgentTimelineStore
        + ProviderCredentialProfileStore
        + ProviderRecoveryStore
        + Send
        + Sync;
    type Error: Send;

    fn store(&self) -> &Self::Store;
    fn tracker(&self) -> &Arc<StartQueueTracker>;
    fn wake(&self);
    fn issue_changed(&self);
    fn issue_repository(&self, root: PathBuf) -> QueueFuture<'_, Option<String>>;
    fn config(&self) -> QueueHostStaticConfig<'_>;
    fn map_error(&self, error: QueueError) -> Self::Error;
    fn prompt_matches_receipt(
        &self,
        note: &str,
        attachments: &[String],
        digest: Option<&AgentSpawnPromptDigestV1>,
    ) -> bool;
    fn is_login_failure_code(&self, code: &str) -> bool;

    fn read_computer_load(&self) -> ObservedComputerLoad;
    fn live_working_chats(&self) -> QueueFuture<'_, Vec<AgentIdV1>>;

    fn validate_enqueue(
        &self,
        incoming: &QueueEnqueueBodyV1,
        core: &QueuedStartCoreV1,
    ) -> Result<(), Self::Error>;

    fn lookup_place<'a>(
        &'a self,
        start_body: &'a Value,
    ) -> QueueFuture<'a, Result<Option<ObservedPlace>, HostPlaceError<Self::Error>>>;

    fn check_auto_room<'a>(
        &'a self,
        core: &'a QueuedStartCoreV1,
        project_id: Option<&'a ProjectIdV1>,
    ) -> QueueFuture<'a, Result<(), (String, Option<Value>)>>;

    /// Returns `None` when the provider CLI is not installed, `Some(true)` when
    /// supported, or `Some(false)` when the plan/settings are unsupported.
    fn plan_supported(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        core: &QueuedStartCoreV1,
        permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    ) -> Option<bool>;

    fn observe_login_room<'a>(
        &'a self,
        intent: &'a AgentSpawnPreviewIntentV1,
        model: Option<&'a str>,
        policy: Option<ProviderRecoveryPolicyV1>,
        now_ms: i64,
        root: &'a Path,
        switch_probe: Option<ProbePolicy>,
    ) -> QueueFuture<'a, Option<ObservedLoginRoom>>;

    fn start_agent(
        &self,
        source: QueuedStartSourceV1,
        body: Value,
    ) -> QueueFuture<'_, Result<Value, (String, Option<Value>)>>;

    fn resting_direct_reports<'a>(
        &'a self,
        caller: Option<&'a QueuedStartParentClaimV1>,
        limit: usize,
    ) -> QueueFuture<'a, Vec<RestingDirectReportV1>>;

    fn prepare_queued_hand_off<'a>(
        &'a self,
        caller: Option<&'a QueuedStartParentClaimV1>,
        idempotency_key: &'a str,
        brief: &'a str,
        reporters: &'a [AgentIdV1],
        workers: &'a [AgentIdV1],
    ) -> QueueFuture<'a, Result<Option<QueuedHandOffV1>, Self::Error>>;

    fn complete_queued_hand_off<'a>(
        &'a self,
        hand_off: &'a QueuedHandOffV1,
        idempotency_key: &'a str,
        agent_id: &'a AgentIdV1,
        since_launch: Duration,
    ) -> QueueFuture<'a, Result<(), Self::Error>>;

    fn launch_scheduled_occurrence<'a>(
        &'a self,
        idempotency_key: &'a str,
    ) -> QueueFuture<'a, Result<QueuedStartOutcome, (String, Option<Value>)>>;

    fn cancel_scheduled_occurrence<'a>(
        &'a self,
        idempotency_key: &'a str,
        observed_at_ms: i64,
    ) -> QueueFuture<'a, ()>;
}

async fn computer_room<H: QueuedStartHost>(host: &H) -> ComputerRoomV1 {
    let load = host
        .tracker()
        .load_override()
        .unwrap_or_else(|| host.read_computer_load());
    let working_chats = host.live_working_chats().await;
    build_computer_room(host.store(), host.tracker(), load, working_chats).await
}

fn is_folder_trust_code(code: &str, folder_declined_code: &str) -> bool {
    code == folder_declined_code || code == "schedule_claude_project_trust_required"
}

async fn check_item_eligibility<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    now_ms: i64,
    probe: ProbePolicy,
    manual_start_now: bool,
) -> Result<(), QueuedStartWaitReasonV1> {
    let prior = find_terminal_or_active_receipt(
        host.store(),
        &item.idempotency_key,
        host.config().folder_waiting_code,
    )
    .await;
    if let Ok(Some((existing, attempt))) = &prior
        && existing.state == AgentSpawnJournalStateV1::Failed
    {
        let retry_available = *attempt < MAX_DYNAMIC_RETRY_ATTEMPTS;
        if !(manual_start_now && retry_available) {
            let code = queued_receipt_failure_code(existing);
            if is_folder_trust_code(&code, host.config().folder_declined_code) {
                return Err(QueuedStartWaitReasonV1::FolderUnavailable {
                    trust_required: true,
                    from_launch: retry_available,
                });
            }
            return Err(QueuedStartWaitReasonV1::StartBlocked {
                code,
                from_launch: retry_available,
            });
        }
    }
    let core = QueuedStartCoreV1::parse(&item.request.start_body).map_err(|_| {
        QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_request_invalid".into(),
            from_launch: false,
        }
    })?;
    let place = host
        .lookup_place(&item.request.start_body)
        .await
        .map_err(|err| match err {
            HostPlaceError::InvalidBody => QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_request_invalid".into(),
                from_launch: false,
            },
            HostPlaceError::Lookup(_) => QueuedStartWaitReasonV1::FolderUnavailable {
                trust_required: false,
                from_launch: false,
            },
        })?;
    let project_id = place
        .as_ref()
        .and_then(|p| ProjectIdV1::new(p.project_id.clone()).ok());
    if core.provider_id.as_str() == "auto" {
        // A restart must resume the recorded plan even if the level was
        // edited after preparation. RetryRequired gets a fresh attempt key.
        if core.work_level.is_some()
            && let Ok(Some((receipt, _))) = &prior
            && !matches!(
                receipt.state,
                AgentSpawnJournalStateV1::Failed | AgentSpawnJournalStateV1::RetryRequired
            )
        {
            return check_queued_replay(host, &core, receipt)
                .await
                .map_err(|_| QueuedStartWaitReasonV1::StartBlocked {
                    code: "agent_spawn_idempotency_conflict".into(),
                    from_launch: false,
                });
        }
        let key = AutoRoomKey::from_core(&core, project_id.clone(), host.tracker().level_epoch());
        if matches!(probe, ProbePolicy::Cached | ProbePolicy::CachedOnly)
            && let Some(cached) = host.tracker().cached_auto_room(&key, now_ms)
        {
            return cached;
        }
        if matches!(probe, ProbePolicy::CachedOnly) {
            return Ok(());
        }
        let model = core.model.as_ref().map(|m| m.as_str().to_owned());
        let outcome = host
            .check_auto_room(&core, project_id.as_ref())
            .await
            .map_err(|(code, details)| parse_auto_room_error(code, details.as_ref(), model));
        let expires = auto_room_cache_expiry(&outcome, now_ms);
        host.tracker()
            .cache_auto_room(key, outcome.clone(), now_ms, expires);
        return outcome;
    }
    let profile = core
        .execution_profile
        .clone()
        .unwrap_or(AgentExecutionProfileV1::ProviderDefault);
    check_queued_stored_prerequisites(
        host.store(),
        &core.provider_id,
        &profile,
        item.request.permission_inherited,
        core.permission_override,
        item.request.account_name.as_deref(),
    )
    .await?;
    match host.plan_supported(&core.provider_id, &profile, &core, core.permission_override) {
        None => {
            return Err(QueuedStartWaitReasonV1::StartBlocked {
                code: "not_installed".into(),
                from_launch: false,
            });
        }
        Some(true) => {}
        Some(false) => {
            let perm = matches!(
                core.permission_override,
                Some(
                    ProviderLaunchPermissionOverrideV1::BypassApprovals
                        | ProviderLaunchPermissionOverrideV1::AutoEdit
                )
            ) && host.plan_supported(
                &core.provider_id,
                &profile,
                &core,
                Some(ProviderLaunchPermissionOverrideV1::RequireApprovals),
            ) == Some(true);
            return Err(unsupported_plan_wait_reason(&core, perm));
        }
    }
    let project_id = project_id.unwrap_or_else(|| ProjectIdV1::new("no-project").unwrap());
    let root = place
        .as_ref()
        .map_or_else(|| Path::new("."), |p| p.root.as_path());
    let intent = core.preview_intent(project_id, core.provider_id.clone(), profile);
    let may_switch = item.request.is_dynamic_account_or_provider();
    let model = intent.model.as_ref().map(|m| m.as_str());
    let shared_policy = if may_switch {
        host.store()
            .provider_recovery_policy(&intent.provider_id)
            .await
            .ok()
            .flatten()
            .filter(|policy| policy.enabled && policy.shares(&intent.execution_profile))
    } else {
        None
    };
    match host
        .observe_login_room(
            &intent,
            model,
            shared_policy,
            now_ms,
            root,
            may_switch.then_some(probe),
        )
        .await
    {
        None | Some(ObservedLoginRoom::Ready) => Ok(()),
        Some(ObservedLoginRoom::SignedOut) => Err(sign_in_wait_reason(
            &intent.provider_id,
            item.request.account_name.clone(),
        )),
        Some(ObservedLoginRoom::Limited {
            resets_at_ms,
            shared_pool,
        }) => Err(usage_limit_wait_reason(
            &intent.provider_id,
            if shared_pool {
                None
            } else {
                item.request.account_name.clone()
            },
            resets_at_ms,
        )),
    }
}

/// The capabilities shared by queue dispatch and callers restoring a saved start.
pub fn agent_start_queue_capabilities(
    operation: &str,
    body: &Value,
) -> impl Iterator<Item = &'static str> {
    let enqueue = operation == AGENT_START_QUEUE_ENQUEUE_OPERATION;
    let by_level = enqueue && body["start"].get("workLevel").is_some();
    let workers = enqueue && body.get("handOffWorkers").is_some();
    let memory_guard = enqueue
        && (body.get("onlyWhenMemoryShort").is_some()
            || body.get("callerClaim").is_some()
            || body.get("handOffReporters").is_some()
            || workers);
    [
        Some(AGENT_START_QUEUE_CAPABILITY),
        (enqueue && !body["issue"].is_null()).then_some(crate::WORK_CLAIM_PROGRESS_CAPABILITY),
        // Provider Auto stays gated as it is on a direct start (#4605).
        (enqueue && body["start"]["providerId"] == "auto")
            .then_some(AGENT_SPAWN_PROVIDER_CHOICE_CAPABILITY),
        by_level.then_some(AGENT_SPAWN_WORK_LEVEL_CAPABILITY),
        by_level.then_some(QUEUED_WORK_LEVEL_CAPABILITY),
        memory_guard.then_some(AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY),
        workers.then_some("agent_manager.notices.v1"),
    ]
    .into_iter()
    .flatten()
}

pub async fn invoke_agent_start_queue<H: QueuedStartHost>(
    host: &H,
    operation: &str,
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, H::Error> {
    if agent_start_queue_capabilities(operation, body)
        .any(|needed| !required_capabilities.iter().any(|cap| cap == needed))
    {
        return Err(host.map_error(QueueError::CapabilityRequired));
    }
    match operation {
        AGENT_START_QUEUE_ENQUEUE_OPERATION => enqueue(host, body).await,
        AGENT_START_QUEUE_LIST_OPERATION => list(host, body).await,
        AGENT_START_QUEUE_GET_OPERATION => get(host, body).await,
        AGENT_START_QUEUE_START_NOW_OPERATION => start_now(host, body).await,
        AGENT_START_QUEUE_REORDER_OPERATION => reorder(host, body).await,
        AGENT_START_QUEUE_REMOVE_OPERATION => remove(host, body).await,
        AGENT_START_QUEUE_LIMIT_GET_OPERATION => limit_get(host, body).await,
        AGENT_START_QUEUE_LIMIT_SET_OPERATION => limit_set(host, body).await,
        _ => Err(host.map_error(QueueError::Invalid(None))),
    }
}

fn caller_claim_for_enqueue(
    incoming: &QueueEnqueueBodyV1,
    core: &QueuedStartCoreV1,
) -> Option<QueuedStartParentClaimV1> {
    if let Some(claim) = &incoming.caller_claim {
        return Some(claim.clone());
    }
    if let Some(claim) = &core.parent_claim {
        return Some(claim.clone());
    }
    let agent_id = core.parent_agent.as_ref().map(|p| p.agent_id.clone());
    let session = core.parent.clone();
    (agent_id.is_some() || session.is_some())
        .then_some(QueuedStartParentClaimV1 { agent_id, session })
}

async fn resolve_queued_issue<H: QueuedStartHost>(
    host: &H,
    place: Option<&ObservedPlace>,
    issue: Option<&str>,
) -> Result<Option<Box<super::QueuedIssueV1>>, H::Error> {
    let Some(issue) = issue else {
        return Ok(None);
    };
    if issue.starts_with('0')
        || !issue.bytes().all(|c| c.is_ascii_digit())
        || issue.parse::<u64>().is_err()
    {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let root = place
        .ok_or_else(|| host.map_error(QueueError::Invalid(None)))?
        .root
        .clone();
    let repository = host.issue_repository(root).await.ok_or_else(|| {
        host.map_error(QueueError::Invalid(Some(
            "An issue needs a Git repository.".into(),
        )))
    })?;
    Ok(Some(Box::new(super::QueuedIssueV1 {
        repository,
        issue: issue.to_owned(),
    })))
}

async fn check_queued_replay<H: QueuedStartHost>(
    host: &H,
    core: &QueuedStartCoreV1,
    existing: &AgentSpawnJournalReceiptV1,
) -> Result<(), H::Error> {
    let same_provider = core.provider_id.as_str() == "auto"
        || existing.plan.request.provider_id == core.provider_id;
    let same_prompt = host.prompt_matches_receipt(
        &core.note,
        &core.attachments,
        existing.plan.request.prompt_digest.as_ref(),
    );
    let saved = host
        .store()
        .recorded_work_level(&existing.operation_id)
        .await
        .map_err(|e| host.map_error(QueueError::from_store(e)))?;
    let same_level = crate::same_work_level_start(
        saved.as_ref(),
        core.work_level.as_ref(),
        core.effort.as_ref(),
    );
    if !same_provider || !same_prompt || !same_level {
        return Err(host.map_error(QueueError::IdempotencyConflict));
    }
    Ok(())
}

async fn enqueue<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueEnqueueBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1
        || !valid_queue_token(&incoming.idempotency_key)
        || incoming.hand_off_reporters.len() > 32
        || incoming.hand_off_workers.len() > 32
        || (!incoming.hand_off_workers.is_empty() && !incoming.only_when_memory_short)
    {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    if let Some(notify) = &incoming.notify {
        parse_child_result_notify(notify).map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    }
    let queue_id = queue_id_for_key(host.config().backend_id, &incoming.idempotency_key)
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;

    if incoming.only_when_memory_short {
        // Fast path for automatic memory-short guard: first check whether this
        // key is already waiting in line (preserving the exact same place even
        // if memory just recovered), or already started, before reading memory.
        if let Some(existing_entry) = host
            .store()
            .queued_agent_start(&queue_id)
            .await
            .map_err(|err| host.map_error(QueueError::from_store(err)))?
        {
            let QueuedStartEntryV1::Ready(existing) = existing_entry else {
                return Err(host.map_error(QueueError::IdempotencyConflict));
            };
            let core = QueuedStartCoreV1::parse(&incoming.start)
                .map_err(|err| host.map_error(QueueError::Invalid(err.refusal_message())))?;
            host.validate_enqueue(&incoming, &core)?;
            let caller = caller_claim_for_enqueue(&incoming, &core);
            let hand_off = if incoming.idempotency_key.starts_with("split-")
                || !incoming.hand_off_reporters.is_empty()
                || !incoming.hand_off_workers.is_empty()
            {
                host.prepare_queued_hand_off(
                    caller.as_ref(),
                    &incoming.idempotency_key,
                    &core.note,
                    &incoming.hand_off_reporters,
                    &incoming.hand_off_workers,
                )
                .await?
            } else {
                None
            };
            let title = agent_preview_title(core.name.as_deref(), &core.note);
            let mut prepared =
                build_prepared_queued_start(host.store(), &incoming, &core, title, None, hand_off)
                    .await
                    .map_err(|err| host.map_error(err))?;
            if incoming.issue.is_some() {
                let place = host
                    .lookup_place(&incoming.start)
                    .await
                    .map_err(|err| match err {
                        HostPlaceError::InvalidBody => host.map_error(QueueError::Invalid(None)),
                        HostPlaceError::Lookup(err) => err,
                    })?;
                prepared.issue =
                    resolve_queued_issue(host, place.as_ref(), incoming.issue.as_deref()).await?;
            }
            prepared
                .take_level_preview()
                .map_err(|e| host.map_error(QueueError::from_store(e)))?;
            if !existing.request.same_caller_intent(&prepared) {
                return Err(host.map_error(QueueError::IdempotencyConflict));
            }
            let items = host
                .store()
                .queued_agent_starts()
                .await
                .map_err(|err| host.map_error(QueueError::from_store(err)))?;
            let ordinal = items
                .iter()
                .position(|entry| *entry.queue_id() == existing.queue_id)
                .map_or(1, |idx| idx + 1);
            let current_room = computer_room(host).await;
            let now = current_now_ms().unwrap_or(existing.updated_at_ms);
            let live_reason = combine_queue_wait_reason_for_item(
                Ok(()),
                &current_room,
                existing.wait_reason.as_ref(),
                now,
                existing.request.memory_only,
            );
            let resting_agents = host.resting_direct_reports(caller.as_ref(), 3).await;
            return Ok(json!({
                "schemaVersion": 1,
                "queued": true,
                "item": project_queued_start_summary(&existing, ordinal, live_reason.as_ref()),
                "room": current_room,
                "restingAgents": resting_agents,
            }));
        }

        if let Some((existing, _)) = find_terminal_or_active_receipt(
            host.store(),
            &incoming.idempotency_key,
            host.config().folder_waiting_code,
        )
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?
        {
            let core = QueuedStartCoreV1::parse(&incoming.start)
                .map_err(|err| host.map_error(QueueError::Invalid(err.refusal_message())))?;
            host.validate_enqueue(&incoming, &core)?;
            check_queued_replay(host, &core, &existing).await?;
            if matches!(
                existing.state,
                AgentSpawnJournalStateV1::Succeeded
                    | AgentSpawnJournalStateV1::PromptDeliveryUncertain
            ) || (existing.state == AgentSpawnJournalStateV1::RetryRequired
                && queued_receipt_failure_code(&existing) == host.config().folder_waiting_code)
            {
                return Ok(json!({ "schemaVersion": 1, "queued": false }));
            }
        }

        let load = host
            .tracker()
            .load_override()
            .unwrap_or_else(|| host.read_computer_load());
        if load.memory_level != "critical" {
            return Ok(json!({ "schemaVersion": 1, "queued": false }));
        }
    }

    let core = QueuedStartCoreV1::parse(&incoming.start)
        .map_err(|err| host.map_error(QueueError::Invalid(err.refusal_message())))?;
    host.validate_enqueue(&incoming, &core)?;
    let caller = caller_claim_for_enqueue(&incoming, &core);
    let hand_off = if incoming.only_when_memory_short
        && (incoming.idempotency_key.starts_with("split-")
            || !incoming.hand_off_reporters.is_empty()
            || !incoming.hand_off_workers.is_empty())
    {
        host.prepare_queued_hand_off(
            caller.as_ref(),
            &incoming.idempotency_key,
            &core.note,
            &incoming.hand_off_reporters,
            &incoming.hand_off_workers,
        )
        .await?
    } else {
        None
    };
    let title = agent_preview_title(core.name.as_deref(), &core.note);
    let place = host
        .lookup_place(&incoming.start)
        .await
        .map_err(|err| match err {
            HostPlaceError::InvalidBody => host.map_error(QueueError::Invalid(None)),
            HostPlaceError::Lookup(err) => err,
        })?;
    let mut prepared = build_prepared_queued_start(
        host.store(),
        &incoming,
        &core,
        title,
        place.as_ref().map(|place| place.display_name.clone()),
        hand_off,
    )
    .await
    .map_err(|err| host.map_error(err))?;
    prepared.issue = resolve_queued_issue(host, place.as_ref(), incoming.issue.as_deref()).await?;
    let now = current_now_ms().map_err(|err| host.map_error(err))?;

    if let Some((existing, _)) = find_terminal_or_active_receipt(
        host.store(),
        &incoming.idempotency_key,
        host.config().folder_waiting_code,
    )
    .await
    .map_err(|err| host.map_error(QueueError::from_store(err)))?
    {
        check_queued_replay(host, &core, &existing).await?;
        prepared
            .take_level_preview()
            .map_err(|e| host.map_error(QueueError::from_store(e)))?;
        if leaves_queue(&existing, host.config().folder_waiting_code) {
            return Ok(json!({
                "schemaVersion": 1,
                "alreadyStarted": true,
                "queueId": queue_id,
                "agentId": existing.plan.agent_id,
                "operationId": existing.operation_id,
            }));
        }
    }

    let preview = QueuedStartRecordV1 {
        queue_id: queue_id.clone(),
        idempotency_key: incoming.idempotency_key.clone(),
        position: 0,
        created_at_ms: now,
        updated_at_ms: now,
        request: prepared.clone(),
        wait_reason: None,
    };
    let current_room = computer_room(host).await;
    let probe = if !incoming.only_when_memory_short && current_room.has_room() {
        ProbePolicy::Cached
    } else {
        ProbePolicy::CachedOnly
    };
    let initial_wait = combine_queue_wait_reason_for_item(
        check_item_eligibility(host, &preview, now, probe, false).await,
        &current_room,
        None,
        now,
        incoming.only_when_memory_short,
    );
    let (record, ordinal) = host
        .store()
        .enqueue_agent_start(
            &queue_id,
            &incoming.idempotency_key,
            &prepared,
            initial_wait.as_ref(),
            now,
        )
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    if record.request.issue.is_some() {
        host.issue_changed();
    }
    host.tracker().mark_waiting();
    host.wake();
    if incoming.only_when_memory_short {
        let resting_agents = host.resting_direct_reports(caller.as_ref(), 3).await;
        return Ok(json!({
            "schemaVersion": 1,
            "queued": true,
            "item": project_queued_start_summary(&record, ordinal, record.wait_reason.as_ref()),
            "room": current_room,
            "restingAgents": resting_agents,
        }));
    }
    Ok(json!({
        "schemaVersion": 1,
        "item": project_queued_start_summary(&record, ordinal, record.wait_reason.as_ref()),
        "room": current_room,
    }))
}

async fn list<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueListBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let items = host
        .store()
        .queued_agent_starts()
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    let current_room = computer_room(host).await;
    let now = current_now_ms().unwrap_or(0);
    let mut projected = Vec::with_capacity(items.len());
    for (index, entry) in items.iter().enumerate() {
        match entry {
            QueuedStartEntryV1::Ready(item) => {
                let live_reason = combine_queue_wait_reason_for_item(
                    check_item_eligibility(host, item, now, ProbePolicy::Cached, false).await,
                    &current_room,
                    item.wait_reason.as_ref(),
                    now,
                    item.request.memory_only,
                );
                projected.push(project_queued_start_summary(
                    item,
                    index + 1,
                    live_reason.as_ref(),
                ));
            }
            QueuedStartEntryV1::Unreadable(unreadable) => {
                projected.push(project_unreadable_queued_start_summary(
                    unreadable,
                    index + 1,
                ));
            }
        }
    }
    Ok(json!({ "schemaVersion": 1, "items": projected, "room": current_room }))
}

async fn get<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueItemIdBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let items = host
        .store()
        .queued_agent_starts()
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    let Some((index, entry)) = items
        .iter()
        .enumerate()
        .find(|(_, e)| *e.queue_id() == incoming.queue_id)
    else {
        return Err(host.map_error(QueueError::NotFound));
    };
    let current_room = computer_room(host).await;
    let defaults = host.store().provider_launch_defaults().await.ok();
    let now = current_now_ms().unwrap_or(0);
    let projected = match entry {
        QueuedStartEntryV1::Ready(item) => {
            let live_reason = combine_queue_wait_reason_for_item(
                check_item_eligibility(host, item, now, ProbePolicy::Cached, false).await,
                &current_room,
                item.wait_reason.as_ref(),
                now,
                item.request.memory_only,
            );
            project_queued_start_detail(item, index + 1, live_reason.as_ref(), defaults.as_ref())
        }
        QueuedStartEntryV1::Unreadable(unreadable) => {
            project_unreadable_queued_start_detail(unreadable, index + 1)
        }
    };
    Ok(json!({
        "schemaVersion": 1,
        "item": projected,
        "room": current_room,
    }))
}

async fn start_now<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueItemIdBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let Some(_claim) = host.tracker().try_claim(&incoming.queue_id) else {
        return Err(host.map_error(QueueError::AlreadyStarting));
    };
    let Some(entry) = host
        .store()
        .queued_agent_start(&incoming.queue_id)
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?
    else {
        return Err(host.map_error(QueueError::NotFound));
    };
    let QueuedStartEntryV1::Ready(item) = entry else {
        return Err(host.map_error(QueueError::StartBlocked(
            incoming.queue_id,
            unreadable_wait_reason(),
        )));
    };
    let now = current_now_ms().map_err(|err| host.map_error(err))?;
    if let Err(reason) = check_item_eligibility(host, &item, now, ProbePolicy::Fresh, true).await {
        record_wait(host, &item, &reason, now).await;
        return Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)));
    }
    let level_epoch = host.tracker().level_epoch();
    match execute_queued_start(host, &item, true, now).await {
        Ok(QueuedStartOutcome::Launched {
            payload,
            agent_id,
            is_terminal,
        }) => {
            if is_terminal {
                host.tracker().note_started_terminal(agent_id);
            }
            host.tracker().clear_probe_caches();
            Ok(json!({ "schemaVersion": 1, "queueId": item.queue_id, "started": payload }))
        }
        Ok(QueuedStartOutcome::AlreadyLaunched {
            agent_id,
            operation_id,
        }) => Ok(json!({
            "schemaVersion": 1,
            "queueId": item.queue_id,
            "alreadyStarted": true,
            "agentId": agent_id,
            "operationId": operation_id,
        })),
        Ok(QueuedStartOutcome::ParkedFolderTrust { payload }) => {
            host.tracker().clear_probe_caches();
            Ok(json!({ "schemaVersion": 1, "queueId": item.queue_id, "started": payload }))
        }
        Ok(QueuedStartOutcome::LevelChanged(reason)) => {
            record_wait(host, &item, &reason, now).await;
            Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)))
        }
        Ok(QueuedStartOutcome::StageFailed { code }) => {
            let reason = record_start_failure_code(host, &item, &code, None, now).await;
            update_probe_cache_after_failure(host, level_epoch, &item, &code, &reason, now).await;
            Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)))
        }
        Err((code, details)) => {
            let reason = record_start_failure_code(host, &item, &code, details.as_ref(), now).await;
            update_probe_cache_after_failure(host, level_epoch, &item, &code, &reason, now).await;
            Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)))
        }
    }
}

async fn reorder<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueReorderBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let now = current_now_ms().map_err(|err| host.map_error(err))?;
    let items = host
        .store()
        .reorder_queued_agent_start(
            &incoming.queue_id,
            matches!(incoming.direction, QueueReorderDirectionV1::First),
            now,
        )
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    host.tracker().mark_waiting();
    host.wake();
    let position = items
        .iter()
        .position(|i| *i.queue_id() == incoming.queue_id)
        .map_or(1, |i| i + 1);
    let projected: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(i, entry)| match entry {
            QueuedStartEntryV1::Ready(item) => {
                project_queued_start_summary(item, i + 1, item.wait_reason.as_ref())
            }
            QueuedStartEntryV1::Unreadable(unreadable) => {
                project_unreadable_queued_start_summary(unreadable, i + 1)
            }
        })
        .collect();
    Ok(
        json!({ "schemaVersion": 1, "queueId": incoming.queue_id, "position": position, "items": projected }),
    )
}

async fn remove<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueItemIdBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let Some(_claim) = host.tracker().try_claim(&incoming.queue_id) else {
        return Err(host.map_error(QueueError::AlreadyStarting));
    };
    let Some(removed) = host
        .store()
        .remove_queued_agent_start(&incoming.queue_id)
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?
    else {
        return Err(host.map_error(QueueError::NotFound));
    };
    let defaults = host.store().provider_launch_defaults().await.ok();
    let now = current_now_ms().unwrap_or(0);
    if let QueuedStartEntryV1::Ready(item) = &removed {
        if item.request.schedule {
            host.cancel_scheduled_occurrence(&item.idempotency_key, now)
                .await;
        }
        if item.request.issue.is_some() {
            host.issue_changed();
        }
    }
    let (queue_id, projected, restore) = match &removed {
        QueuedStartEntryV1::Ready(item) => (
            item.queue_id.clone(),
            project_queued_start_summary(item, 0, item.wait_reason.as_ref()),
            (!item.request.schedule).then(|| project_queued_start_restore(item, defaults.as_ref())),
        ),
        QueuedStartEntryV1::Unreadable(unreadable) => (
            unreadable.queue_id.clone(),
            project_unreadable_queued_start_summary(unreadable, 0),
            None,
        ),
    };
    let mut payload = json!({
        "schemaVersion": 1,
        "queueId": queue_id,
        "removed": projected,
    });
    if let (Some(obj), Some(restore)) = (payload.as_object_mut(), restore) {
        obj.insert("restore".into(), restore);
    }
    Ok(payload)
}

async fn limit_get<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueListBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    Ok(json!({ "schemaVersion": 1, "room": computer_room(host).await }))
}

async fn limit_set<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueLimitSetBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    let now = current_now_ms().map_err(|err| host.map_error(err))?;
    host.store()
        .set_agent_start_queue_limit(incoming.max_working, now)
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    host.tracker().mark_waiting();
    host.wake();
    Ok(json!({ "schemaVersion": 1, "room": computer_room(host).await }))
}

async fn record_wait<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    reason: &QueuedStartWaitReasonV1,
    now: i64,
) {
    if let Ok(true) = host
        .store()
        .update_queued_agent_start_wait(&item.queue_id, Some(reason), now)
        .await
        && item.request.issue.is_some()
    {
        host.issue_changed();
    }
}

fn leaves_queue(receipt: &AgentSpawnJournalReceiptV1, folder_waiting_code: &str) -> bool {
    matches!(
        receipt.state,
        AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain
    ) || (receipt.state == AgentSpawnJournalStateV1::RetryRequired
        && receipt.failure_code() == Some(folder_waiting_code))
}

// A failed write leaves the item for receipt reconciliation on the next pass.
async fn finish_start<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    receipt: &AgentSpawnJournalReceiptV1,
    observed_at_ms: i64,
) -> Result<(), H::Error> {
    // Keep the queue row until the worker receipts are durable. A restart
    // can then complete any remaining moves from the same launch receipt.
    if let Some(hand_off) = &item.request.hand_off
        && (receipt.state == AgentSpawnJournalStateV1::Succeeded
            || (hand_off.workers.is_empty()
                && receipt.state == AgentSpawnJournalStateV1::PromptDeliveryUncertain))
    {
        let since_launch = observed_at_ms.saturating_sub(receipt.updated_at_ms).max(0);
        host.complete_queued_hand_off(
            hand_off,
            &item.idempotency_key,
            &receipt.plan.agent_id,
            Duration::from_millis(since_launch as u64),
        )
        .await?;
    }
    host.store()
        .finish_queued_agent_start(item, receipt)
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    if item.request.issue.is_some() {
        host.issue_changed();
    }
    Ok(())
}

/// Returns `true` when the item's journal receipt already settled it (removed
/// or marked terminal failed) and the caller should skip further work on it.
async fn reconcile_queued_receipt<H: QueuedStartHost>(
    host: &H,
    listed: &QueuedStartRecordV1,
    observed_at_ms: i64,
) -> bool {
    let Ok(Some((existing, attempt))) = find_terminal_or_active_receipt(
        host.store(),
        &listed.idempotency_key,
        host.config().folder_waiting_code,
    )
    .await
    else {
        return false;
    };
    if leaves_queue(&existing, host.config().folder_waiting_code) {
        let _ = finish_start(host, listed, &existing, observed_at_ms).await;
        return true;
    }
    if existing.state != AgentSpawnJournalStateV1::Failed {
        return false;
    }
    let retry_available = attempt < MAX_DYNAMIC_RETRY_ATTEMPTS;
    let code = queued_receipt_failure_code(&existing);
    let reason = if is_folder_trust_code(&code, host.config().folder_declined_code) {
        QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: true,
            from_launch: retry_available,
        }
    } else {
        QueuedStartWaitReasonV1::StartBlocked {
            code,
            from_launch: retry_available,
        }
    };
    if listed.wait_reason.as_ref() != Some(&reason) {
        record_wait(host, listed, &reason, observed_at_ms).await;
    }
    true
}

async fn update_probe_cache_after_failure<H: QueuedStartHost>(
    host: &H,
    level_epoch: u64,
    item: &QueuedStartRecordV1,
    code: &str,
    reason: &QueuedStartWaitReasonV1,
    observed_at_ms: i64,
) {
    if matches!(
        code,
        "agent_spawn_no_provider_room" | crate::PROVIDER_CHECKING_CODE
    ) && let Ok(core) = QueuedStartCoreV1::parse(&item.request.start_body)
        && core.provider_id.as_str() == "auto"
        && let Ok(place) = host.lookup_place(&item.request.start_body).await
    {
        let project_id = place
            .as_ref()
            .and_then(|p| ProjectIdV1::new(p.project_id.clone()).ok());
        let key = AutoRoomKey::from_core(&core, project_id, level_epoch);
        let outcome = Err(reason.clone());
        let expires = auto_room_cache_expiry(&outcome, observed_at_ms);
        host.tracker()
            .cache_auto_room(key, outcome, observed_at_ms, expires);
        return;
    }
    host.tracker().clear_probe_caches();
}

pub async fn tick_agent_start_queue<H: QueuedStartHost>(
    host: &H,
    observed_at_ms: i64,
) -> Result<(), H::Error> {
    if !host.config().mutation_authority {
        return Ok(());
    }
    let wait_snapshot = host.tracker().wait_snapshot();
    if (wait_snapshot & 1) == 0 {
        return Ok(());
    }
    let items = host
        .store()
        .queued_agent_starts()
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    if items
        .iter()
        .all(|entry| matches!(entry, QueuedStartEntryV1::Unreadable(_)))
    {
        host.tracker().clear_waiting_if_unchanged(wait_snapshot);
        return Ok(());
    }
    // Check computer room before inspecting provider logins so ticks never
    // start provider programs while the computer is full or busy.
    // Memory-only items (automatic short-memory waiting) wait only while memory
    // is critical — never on CPU load or working count alone.
    let mut current_room = computer_room(host).await;
    if current_room.memory_critical() {
        for entry in items {
            let QueuedStartEntryV1::Ready(listed) = entry else {
                continue;
            };
            if reconcile_queued_receipt(host, &listed, observed_at_ms).await {
                continue;
            }
            let busy = if listed.request.memory_only {
                current_room.memory_busy_reason()
            } else {
                current_room.busy_reason()
            };
            if matches!(
                listed.wait_reason,
                None | Some(QueuedStartWaitReasonV1::ComputerBusy { .. })
            ) && listed.wait_reason.as_ref() != Some(&busy)
            {
                record_wait(host, &listed, &busy, observed_at_ms).await;
            }
        }
        return Ok(());
    }
    let mut started_memory_only_under_load = false;
    for entry in items {
        let QueuedStartEntryV1::Ready(listed) = entry else {
            continue;
        };
        if reconcile_queued_receipt(host, &listed, observed_at_ms).await {
            continue;
        }
        if listed
            .wait_reason
            .as_ref()
            .is_some_and(|reason| reason.is_held_launch_failure(observed_at_ms))
        {
            continue;
        }
        if !listed.request.memory_only && !current_room.has_room() {
            let busy = current_room.busy_reason();
            if matches!(
                listed.wait_reason,
                None | Some(QueuedStartWaitReasonV1::ComputerBusy { .. })
            ) && listed.wait_reason.as_ref() != Some(&busy)
            {
                let _ = host
                    .store()
                    .update_queued_agent_start_wait(&listed.queue_id, Some(&busy), observed_at_ms)
                    .await;
            }
            continue;
        }
        if listed.request.memory_only && started_memory_only_under_load && !current_room.has_room()
        {
            continue;
        }
        if let Err(reason) =
            check_item_eligibility(host, &listed, observed_at_ms, ProbePolicy::Cached, false).await
        {
            if listed.wait_reason.as_ref() != Some(&reason) {
                record_wait(host, &listed, &reason, observed_at_ms).await;
            }
            continue;
        }
        let Some(_claim) = host.tracker().try_claim(&listed.queue_id) else {
            continue;
        };
        let Ok(Some(QueuedStartEntryV1::Ready(item))) =
            host.store().queued_agent_start(&listed.queue_id).await
        else {
            continue;
        };
        // Re-check computer load, memory pressure and working count before each start.
        // Subtract 1 because `_claim` is counted in `in_flight()` for this item itself.
        current_room = computer_room(host).await;
        current_room.working_agents = current_room.working_agents.saturating_sub(1);
        if item.request.memory_only {
            if current_room.memory_critical() {
                let reason = current_room.memory_busy_reason();
                if item.wait_reason.as_ref() != Some(&reason) {
                    let _ = host
                        .store()
                        .update_queued_agent_start_wait(
                            &item.queue_id,
                            Some(&reason),
                            observed_at_ms,
                        )
                        .await;
                }
                break;
            }
        } else if !current_room.has_room() {
            let reason = current_room.busy_reason();
            if item.wait_reason.as_ref() != Some(&reason) {
                record_wait(host, &item, &reason, observed_at_ms).await;
            }
            continue;
        }
        let level_epoch = host.tracker().level_epoch();
        match execute_queued_start(host, &item, false, observed_at_ms).await {
            Ok(QueuedStartOutcome::Launched {
                agent_id,
                is_terminal,
                ..
            }) => {
                if is_terminal {
                    host.tracker().note_started_terminal(agent_id);
                }
                host.tracker().clear_probe_caches();
                current_room = computer_room(host).await;
                if current_room.memory_critical() {
                    break;
                }
                if item.request.memory_only && !current_room.has_room() {
                    started_memory_only_under_load = true;
                }
            }
            Ok(QueuedStartOutcome::AlreadyLaunched { .. }) => {}
            Ok(QueuedStartOutcome::ParkedFolderTrust { .. }) => {
                host.tracker().clear_probe_caches();
                current_room = computer_room(host).await;
                if current_room.memory_critical() {
                    break;
                }
                if item.request.memory_only && !current_room.has_room() {
                    started_memory_only_under_load = true;
                }
            }
            Ok(QueuedStartOutcome::LevelChanged(reason)) => {
                record_wait(host, &item, &reason, observed_at_ms).await;
            }
            Ok(QueuedStartOutcome::StageFailed { code }) => {
                let reason =
                    record_start_failure_code(host, &item, &code, None, observed_at_ms).await;
                update_probe_cache_after_failure(
                    host,
                    level_epoch,
                    &item,
                    &code,
                    &reason,
                    observed_at_ms,
                )
                .await;
            }
            Err((code, details)) => {
                let reason =
                    record_start_failure_code(host, &item, &code, details.as_ref(), observed_at_ms)
                        .await;
                update_probe_cache_after_failure(
                    host,
                    level_epoch,
                    &item,
                    &code,
                    &reason,
                    observed_at_ms,
                )
                .await;
            }
        }
    }
    Ok(())
}

pub enum QueuedStartOutcome {
    Launched {
        payload: Value,
        agent_id: AgentIdV1,
        is_terminal: bool,
    },
    AlreadyLaunched {
        agent_id: AgentIdV1,
        operation_id: crate::OperationIdV1,
    },
    ParkedFolderTrust {
        payload: Value,
    },
    LevelChanged(QueuedStartWaitReasonV1),
    StageFailed {
        code: String,
    },
}

const MAX_DYNAMIC_RETRY_ATTEMPTS: usize = 8;

fn attempt_idempotency_key(base_key: &str, attempt: usize) -> String {
    if attempt == 0 {
        return base_key.to_owned();
    }
    let candidate = format!("{base_key}-r{attempt}");
    if candidate.len() <= 160 {
        return candidate;
    }
    let mut hash = Sha256::new();
    hash.update(b"dure.agent-start-queue-retry.v1\0");
    hash.update(base_key.as_bytes());
    let hex = format!("{:x}", hash.finalize());
    format!("qr-{}-r{attempt}", &hex[..24])
}

async fn find_terminal_or_active_receipt<S: AgentSpawnJournalStore>(
    store: &S,
    base_key: &str,
    folder_waiting_code: &str,
) -> Result<Option<(AgentSpawnJournalReceiptV1, usize)>, DomainStoreErrorV1> {
    let mut latest = None;
    for attempt in 0..=MAX_DYNAMIC_RETRY_ATTEMPTS {
        let key = attempt_idempotency_key(base_key, attempt);
        let Some(receipt) = store.agent_spawn_receipt_by_idempotency_key(&key).await? else {
            break;
        };
        if leaves_queue(&receipt, folder_waiting_code) {
            return Ok(Some((receipt, attempt)));
        }
        latest = Some((receipt, attempt));
    }
    Ok(latest)
}

enum AttemptKeyResolution {
    UseKey(String),
    AlreadyLaunched(AgentIdV1, crate::OperationIdV1),
    TerminalFailed(String),
}

async fn resolve_attempt_key<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    manual_start_now: bool,
    observed_at_ms: i64,
) -> Result<AttemptKeyResolution, H::Error> {
    let dynamic = item.request.is_dynamic_account_or_provider();
    let max = if dynamic || manual_start_now {
        MAX_DYNAMIC_RETRY_ATTEMPTS
    } else {
        0
    };
    for attempt in 0..=max {
        let key = attempt_idempotency_key(&item.idempotency_key, attempt);
        let Some(receipt) = host
            .store()
            .agent_spawn_receipt_by_idempotency_key(&key)
            .await
            .map_err(|err| host.map_error(QueueError::from_store(err)))?
        else {
            return Ok(AttemptKeyResolution::UseKey(key));
        };
        if leaves_queue(&receipt, host.config().folder_waiting_code) {
            // The receipt confirms the start even when a pending hand-off
            // leaves this row for the next reconciliation pass.
            let _ = finish_start(host, item, &receipt, observed_at_ms).await;
            return Ok(AttemptKeyResolution::AlreadyLaunched(
                receipt.plan.agent_id,
                receipt.operation_id,
            ));
        }
        match receipt.state {
            AgentSpawnJournalStateV1::Failed => {
                let code = queued_receipt_failure_code(&receipt);
                if manual_start_now && attempt < max {
                    continue;
                }
                return Ok(AttemptKeyResolution::TerminalFailed(code));
            }
            AgentSpawnJournalStateV1::RetryRequired if dynamic && attempt < max => continue,
            _ => return Ok(AttemptKeyResolution::UseKey(key)),
        }
    }
    Ok(AttemptKeyResolution::UseKey(attempt_idempotency_key(
        &item.idempotency_key,
        max,
    )))
}

// Only preparation can reject an edit before recording a plan. The same
// code at apply time must still hold the queue for a person's decision.
fn level_changed_before_plan(start: &Value, code: &str) -> Option<QueuedStartWaitReasonV1> {
    (start["workLevel"].is_object() && code == "agent_spawn_revision_conflict").then(|| {
        QueuedStartWaitReasonV1::StartBlocked {
            code: code.to_owned(),
            from_launch: false,
        }
    })
}

async fn execute_queued_start<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    manual_start_now: bool,
    observed_at_ms: i64,
) -> Result<QueuedStartOutcome, (String, Option<Value>)> {
    if item.request.schedule {
        let outcome = host
            .launch_scheduled_occurrence(&item.idempotency_key)
            .await?;
        if matches!(
            outcome,
            QueuedStartOutcome::Launched { .. }
                | QueuedStartOutcome::AlreadyLaunched { .. }
                | QueuedStartOutcome::ParkedFolderTrust { .. }
        ) {
            let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
        }
        return Ok(outcome);
    }
    let attempt_key = match resolve_attempt_key(host, item, manual_start_now, observed_at_ms)
        .await
        .map_err(|_| ("agent_start_queue_store_failed".into(), None))?
    {
        AttemptKeyResolution::UseKey(key) => key,
        AttemptKeyResolution::AlreadyLaunched(agent_id, operation_id) => {
            return Ok(QueuedStartOutcome::AlreadyLaunched {
                agent_id,
                operation_id,
            });
        }
        AttemptKeyResolution::TerminalFailed(code) => {
            return Ok(QueuedStartOutcome::StageFailed { code });
        }
    };
    let prepared = match host
        .start_agent(
            item.request.source,
            queued_start_prepare_body(&item.request.start_body, &attempt_key),
        )
        .await
    {
        Ok(prepared) => prepared,
        Err((code, details)) => {
            if let Some(reason) = level_changed_before_plan(&item.request.start_body, &code) {
                host.tracker().clear_probe_caches();
                return Ok(QueuedStartOutcome::LevelChanged(reason));
            }
            return Err((code, details));
        }
    };
    let receipt: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(prepared["receipt"].clone())
            .map_err(|_| ("agent_spawn_plan_invalid".into(), None))?;
    let now = current_now_ms().unwrap_or(item.updated_at_ms);
    apply_queued_start_policies(host.store(), &receipt, &item.request, now)
        .await
        .map_err(|_| ("agent_start_queue_store_failed".into(), None))?;

    let applied = host
        .start_agent(
            item.request.source,
            queued_start_apply_body(&item.request.start_body, &attempt_key, &receipt),
        )
        .await?;
    let applied_receipt: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(applied["receipt"].clone())
            .map_err(|_| ("agent_spawn_plan_invalid".into(), None))?;
    if !leaves_queue(&applied_receipt, host.config().folder_waiting_code) {
        return Ok(QueuedStartOutcome::StageFailed {
            code: queued_receipt_failure_code(&applied_receipt),
        });
    }
    let _ = finish_start(host, item, &applied_receipt, observed_at_ms).await;
    if applied_receipt.state == AgentSpawnJournalStateV1::RetryRequired {
        return Ok(QueuedStartOutcome::ParkedFolderTrust { payload: applied });
    }
    Ok(QueuedStartOutcome::Launched {
        payload: applied,
        agent_id: applied_receipt.plan.agent_id,
        is_terminal: applied_receipt.plan.launch.interaction_profile()
            == AgentInteractionProfileV1::NativeCli,
    })
}

async fn record_start_failure_code<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    code: &str,
    details: Option<&Value>,
    observed_at_ms: i64,
) -> QueuedStartWaitReasonV1 {
    let provider = item.request.start_body["providerId"]
        .as_str()
        .unwrap_or("unknown");
    let model = item.request.start_body["model"].as_str().map(str::to_owned);
    let reason = classify_queued_start_error(
        provider,
        item.request.account_name.clone(),
        model,
        code,
        details,
        host.is_login_failure_code(code),
        host.config().folder_declined_code,
    );
    record_wait(host, item, &reason, observed_at_ms).await;
    reason
}

fn usage_limit_wait_reason(
    provider_id: &ProviderIdV1,
    account_name: Option<String>,
    resets_at_ms: i64,
) -> QueuedStartWaitReasonV1 {
    QueuedStartWaitReasonV1::UsageLimit {
        provider_id: Some(provider_id.as_str().to_owned()),
        account_name,
        resets_at_ms: Some(resets_at_ms),
        from_launch: false,
    }
}

fn sign_in_wait_reason(
    provider_id: &ProviderIdV1,
    account_name: Option<String>,
) -> QueuedStartWaitReasonV1 {
    QueuedStartWaitReasonV1::SignInRequired {
        provider_id: Some(provider_id.as_str().to_owned()),
        account_name,
        from_launch: false,
    }
}

pub fn build_queued_start_body_with_permission(
    start: &Value,
    idempotency_key: &str,
    provider_id: &ProviderIdV1,
    permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    permission_inherited: bool,
    defaults: Option<&ProviderLaunchDefaultsV1>,
) -> Result<(Value, bool), &'static str> {
    let mut start_obj = start.as_object().cloned().ok_or("invalid_start_body")?;
    start_obj.insert("idempotencyKey".into(), json!(idempotency_key));
    start_obj.remove("prepareOnly");
    let inherited = if provider_id.as_str() == "auto" {
        if permission_override.is_none() {
            start_obj.insert("permissionOverride".into(), json!("require_approvals"));
        }
        false
    } else if permission_override.is_some() {
        permission_inherited
    } else {
        let defaults = defaults.ok_or("missing_launch_defaults")?;
        let concrete = defaults.resolve_permission_mode(provider_id, None);
        start_obj.insert(
            "permissionOverride".into(),
            json!(ProviderLaunchPermissionOverrideV1::from_concrete(&concrete)),
        );
        true
    };
    Ok((Value::Object(start_obj), inherited))
}

#[must_use]
pub fn queued_start_prepare_body(start_body: &Value, idempotency_key: &str) -> Value {
    let mut body = start_body.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("idempotencyKey".into(), json!(idempotency_key));
        obj.insert("prepareOnly".into(), json!(true));
    }
    body
}

#[must_use]
pub fn queued_start_apply_body(
    start_body: &Value,
    idempotency_key: &str,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Value {
    let mut body = start_body.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("idempotencyKey".into(), json!(idempotency_key));
        obj.insert("prepareOnly".into(), json!(false));
        obj.remove("accountChoice");
        if obj.remove("workLevel").is_some() {
            obj.insert("effort".into(), json!(receipt.plan.request.effort));
        }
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
    body
}

#[must_use]
pub fn queued_receipt_failure_code(receipt: &AgentSpawnJournalReceiptV1) -> String {
    match &receipt.recovery {
        AgentSpawnRecoveryDirectiveV1::RetryRequired { error_code, .. } => error_code.clone(),
        AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { error_code, .. } => error_code
            .clone()
            .or_else(|| receipt.terminal_code.clone())
            .unwrap_or_else(|| "agent_spawn_failed".into()),
        _ => receipt
            .terminal_code
            .clone()
            .unwrap_or_else(|| "agent_spawn_failed".into()),
    }
}

#[must_use]
pub fn parse_auto_room_error(
    code: String,
    details: Option<&Value>,
    model: Option<String>,
) -> QueuedStartWaitReasonV1 {
    // A reset or signed-out login in a partial answer says nothing
    // about the unfinished checks. Only this read can map a deadline
    // to checking. An uncertain launch must never be retried here.
    if matches!(
        code.as_str(),
        crate::PROVIDER_CHECKING_CODE | "backend_request_deadline_exceeded"
    ) {
        return QueuedStartWaitReasonV1::StartBlocked {
            code: crate::PROVIDER_CHECKING_CODE.into(),
            from_launch: false,
        };
    }
    let next_room_at_ms = details.and_then(|d| d["nextRoomAtMs"].as_i64());
    let logins = details
        .and_then(|d| d["logins"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let by_reason = |target: &str| -> BTreeSet<&str> {
        logins
            .iter()
            .filter(|e| e["reason"] == target)
            .filter_map(|e| e["providerId"].as_str())
            .collect()
    };
    let limited = by_reason("limit");
    if !limited.is_empty() || next_room_at_ms.is_some() {
        return QueuedStartWaitReasonV1::UsageLimit {
            provider_id: (limited.len() == 1).then(|| (*limited.iter().next().unwrap()).to_owned()),
            account_name: None,
            resets_at_ms: next_room_at_ms,
            from_launch: false,
        };
    }
    let signed_out = by_reason("signed_out");
    if !signed_out.is_empty() {
        return QueuedStartWaitReasonV1::SignInRequired {
            provider_id: (signed_out.len() == 1)
                .then(|| (*signed_out.iter().next().unwrap()).to_owned()),
            account_name: None,
            from_launch: false,
        };
    }
    let no_level_model = code == "agent_spawn_no_provider_room"
        && details
            .and_then(|d| d["services"].as_array())
            .is_some_and(|services| {
                logins
                    .iter()
                    .chain(services)
                    .all(|row| matches!(row["reason"].as_str(), Some("unsupported" | "not_listed")))
            });
    if no_level_model || (model.is_some() && logins.iter().any(|e| e["reason"] == "unsupported")) {
        return QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: "auto".into(),
            model,
            from_launch: false,
        };
    }
    QueuedStartWaitReasonV1::StartBlocked {
        code,
        from_launch: false,
    }
}

pub async fn apply_queued_start_policies<S>(
    store: &S,
    receipt: &AgentSpawnJournalReceiptV1,
    request: &QueuedStartRequestV1,
    now_ms: i64,
) -> Result<(), DomainStoreErrorV1>
where
    S: AgentStartQueueStore + AgentRecoveryStore + AgentLifecycleStore,
{
    if let Some(notify) = &request.notify {
        let mode = parse_child_result_notify(notify).map_err(|reason| {
            DomainStoreErrorV1::InvalidRecord {
                field: "notify",
                reason: reason.into(),
            }
        })?;
        let policy = ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: receipt.operation_id.clone(),
            notify: mode,
            updated_at_ms: now_ms,
        };
        store.put_queued_child_result_policy(&policy).await?;
    }
    if request.no_recovery {
        store
            .put_agent_recovery_pin(&receipt.plan.agent_id, true, now_ms)
            .await?;
    }
    if request.ephemeral {
        store
            .put_agent_lifecycle(
                &receipt.plan.agent_id,
                AgentLifecycleModeV1::Ephemeral,
                None,
                now_ms,
            )
            .await?;
    }
    Ok(())
}

async fn check_queued_stored_prerequisites<S>(
    store: &S,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
    permission_inherited: bool,
    permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    account_name: Option<&str>,
) -> Result<(), QueuedStartWaitReasonV1>
where
    S: DomainStore + ProviderCredentialProfileStore,
{
    if permission_inherited && let Some(queued_override) = permission_override {
        let queued_mode = queued_override.concrete();
        let wider = store
            .provider_launch_defaults()
            .await
            .ok()
            .is_some_and(|defaults| {
                let current = defaults.resolve_permission_mode(provider_id, None);
                !current
                    .this_or_stricter()
                    .any(|allowed| allowed == queued_mode)
            });
        if wider {
            return Err(QueuedStartWaitReasonV1::PermissionRemoved {
                provider_id: provider_id.as_str().to_owned(),
            });
        }
    }
    if let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation,
    } = execution_profile
    {
        let intact = store
            .provider_credential_profile(provider_id, reference_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|reg| {
                credential_generation
                    .as_deref()
                    .is_none_or(|g| reg.profile.credential_generation == g)
            });
        if !intact {
            return Err(QueuedStartWaitReasonV1::AccountRemoved {
                provider_id: provider_id.as_str().to_owned(),
                account_name: account_name
                    .map(str::to_owned)
                    .or_else(|| Some(reference_id.clone())),
                from_launch: false,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_level_edit_before_preparation_can_retry_a_revision_conflict_on_its_own() {
        let start = json!({"providerId":"auto","workLevel":{"kind":"easy"}});
        let conflict = "agent_spawn_revision_conflict";
        let reason = level_changed_before_plan(&start, conflict).unwrap();
        assert!(!reason.is_held_launch_failure(1));
        assert!(level_changed_before_plan(&json!({"providerId":"auto"}), conflict).is_none());
        assert!(level_changed_before_plan(&start, "agent_spawn_idempotency_conflict").is_none());
        let apply =
            classify_queued_start_error("auto", None, None, conflict, None, false, "declined");
        assert!(apply.is_held_launch_failure(1));
    }

    #[test]
    fn work_level_queue_rejects_even_null_top_level_choices() {
        let mut start = json!({
            "schemaVersion": 1, "idempotencyKey": "kind-key", "note": "Make a list",
            "providerId": "auto", "workLevel": {"kind": "medium", "providerId": "codex",
                "executionProfile": {"kind": "provider_default"}}
        });
        assert!(QueuedStartCoreV1::parse(&start).is_ok());
        for field in ["model", "executionProfile", "accountChoice"] {
            let mut invalid = start.clone();
            invalid[field] = Value::Null;
            assert!(QueuedStartCoreV1::parse(&invalid).is_err(), "{field}");
        }
        start.as_object_mut().unwrap().remove("workLevel");
        start["model"] = Value::Null;
        assert!(QueuedStartCoreV1::parse(&start).is_ok());
        for field in ["executionProfile", "accountChoice"] {
            let mut invalid = start.clone();
            invalid[field] = Value::Null;
            assert!(QueuedStartCoreV1::parse(&invalid).is_err(), "{field}");
        }
    }

    #[test]
    fn work_level_queue_scope_carries_all_caps_and_separates_room_checks() {
        let request = json!({
            "schemaVersion": 1, "idempotencyKey":"kind-key", "note":"Make a list",
            "providerId":"auto","workLevel":{"kind":"medium","providerId":"codex"},"effort":"medium"
        });
        let caps: Vec<_> = agent_start_queue_capabilities(
            AGENT_START_QUEUE_ENQUEUE_OPERATION,
            &json!({"start":request, "onlyWhenMemoryShort":true}),
        )
        .collect();
        assert_eq!(
            caps,
            [
                "agent_spawn.queue.v1",
                "agent_spawn.provider_choice.v1",
                "agent_spawn.work_level.v1",
                "agent_spawn.queue.work_level.v1",
                "agent_spawn.queue.memory_guard.v1"
            ]
        );
        let tracker = StartQueueTracker::default();
        let key = |r: &Value| {
            AutoRoomKey::from_core(
                &QueuedStartCoreV1::parse(r).unwrap(),
                None,
                tracker.level_epoch(),
            )
        };
        let original = key(&request);
        for change in [
            json!({"kind":"easy","providerId":"codex"}),
            json!({"kind":"medium"}),
            json!({"kind":"medium","providerId":"claude"}),
        ] {
            let mut other = request.clone();
            other["workLevel"] = change;
            assert!(original != key(&other));
        }
        assert!(original == key(&request));
        tracker.clear_probe_caches();
        tracker.cache_auto_room(original, Ok(()), 10, 100);
        assert!(tracker.cached_auto_room(&key(&request), 20).is_none());
        for change in [
            json!({"workLevel":null}),
            json!({"workLevel":{"kind":"later"}}),
            json!({"workLevel":{"kind":"hard","unexpected":true}}),
            json!({"model":"small"}),
            json!({"providerId":"codex"}),
        ] {
            let mut other = request.clone();
            other
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(QueuedStartCoreV1::parse(&other).is_err());
        }
    }

    #[test]
    fn work_level_queue_wait_names_missing_choices_without_hiding_a_reset() {
        let wait = |details| {
            parse_auto_room_error("agent_spawn_no_provider_room".into(), Some(&details), None)
        };
        for details in [
            json!({"logins":[],"services":[]}),
            json!({"logins":[{"reason":"unsupported"}],"services":[]}),
            json!({"services":[{"reason":"not_listed"}]}),
        ] {
            assert!(
                matches!(wait(details), QueuedStartWaitReasonV1::ModelUnavailable{provider_id,model:None,from_launch:false} if provider_id=="auto")
            );
        }
        // Losing the last match between the probe and preparation still
        // leaves a wait that can be resolved by an edit.
        let after_probe = crate::classify_queued_start_error(
            "auto",
            None,
            None,
            "agent_spawn_no_provider_room",
            Some(&json!({"logins":[],"services":[]})),
            false,
            "declined",
        );
        assert!(matches!(
            after_probe,
            QueuedStartWaitReasonV1::ModelUnavailable {
                from_launch: false,
                ..
            }
        ));
        for reason in ["signed_out", "unconfirmed"] {
            let pending = wait(json!({"logins":[{"reason":reason,"providerId":"codex"}],
                "services":[{"providerId":"claude","reason":"unsupported"}]}));
            assert!(!matches!(
                pending,
                QueuedStartWaitReasonV1::ModelUnavailable { .. }
            ));
        }
        assert!(matches!(
            wait(json!({"logins":[{"reason":"limit","providerId":"codex"}],
                "services":[{"providerId":"claude","reason":"unsupported"}],"nextRoomAtMs":600})),
            QueuedStartWaitReasonV1::UsageLimit {
                resets_at_ms: Some(600),
                ..
            }
        ));
    }

    #[test]
    fn only_issue_enqueues_add_work_claim_progress_to_the_queue_requirements() {
        let enqueue = AGENT_START_QUEUE_ENQUEUE_OPERATION;
        let caps = |operation, body: &Value| {
            agent_start_queue_capabilities(operation, body).collect::<Vec<_>>()
        };
        let mut body = json!({"start":{"providerId":"codex"}});
        assert_eq!(caps(enqueue, &body), ["agent_spawn.queue.v1"]);
        body["issue"] = json!("8");
        assert_eq!(
            caps(enqueue, &body),
            ["agent_spawn.queue.v1", "work_claim.progress.v1"]
        );
        assert_eq!(
            caps(AGENT_START_QUEUE_GET_OPERATION, &body),
            ["agent_spawn.queue.v1"]
        );
        body["start"]["providerId"] = json!("auto");
        assert_eq!(
            caps(enqueue, &body),
            [
                "agent_spawn.queue.v1",
                "work_claim.progress.v1",
                "agent_spawn.provider_choice.v1"
            ]
        );
    }

    #[test]
    fn queued_workers_require_notice_support_and_old_hand_offs_round_trip() {
        let mut body = json!({"onlyWhenMemoryShort":true,"handOffReporters":["reporter"]});
        let caps = |body: &Value| {
            agent_start_queue_capabilities(AGENT_START_QUEUE_ENQUEUE_OPERATION, body)
                .collect::<Vec<_>>()
        };
        let mut expected = vec![
            AGENT_START_QUEUE_CAPABILITY,
            AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY,
        ];
        assert_eq!(caps(&body), expected);
        let old = json!({"callerAgentId":"lead","summary":"Review","reporters":["reporter"]});
        let saved: QueuedHandOffV1 = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(saved).unwrap(), old);
        body["handOffWorkers"] = json!(["worker"]);
        expected.push("agent_manager.notices.v1");
        assert_eq!(caps(&body), expected);
    }

    #[test]
    fn tracker_wait_epoch_survives_concurrent_enqueue_during_clear() {
        let tracker = StartQueueTracker::default();
        let snap = tracker.wait_snapshot();
        tracker.mark_waiting();
        tracker.clear_waiting_if_unchanged(snap);
        assert!(tracker.has_waiting());
        let snap2 = tracker.wait_snapshot();
        tracker.clear_waiting_if_unchanged(snap2);
        assert!(!tracker.has_waiting());
    }

    #[test]
    fn queued_start_core_rejects_unknown_fields_and_oversized_payloads() {
        let unknown = json!({
            "schemaVersion": 1,
            "idempotencyKey": "k1",
            "note": "hello",
            "place": { "kind": "no_project" },
            "providerId": "claude",
            "bogusField": true
        });
        let unknown_err = QueuedStartCoreV1::parse(&unknown).err().unwrap();
        assert_eq!(
            unknown_err,
            QueuedStartParseError::UnknownField("bogusField".into())
        );
        let msg = unknown_err.refusal_message().unwrap();
        assert!(msg.contains("bogusField"));
        assert!(msg.contains("without waiting in line"));

        let huge = json!({
            "schemaVersion": 1,
            "idempotencyKey": "k1",
            "note": "a".repeat(MAX_QUEUED_START_BODY_BYTES + 16),
            "place": { "kind": "no_project" },
            "providerId": "claude"
        });
        assert_eq!(
            QueuedStartCoreV1::parse(&huge).err(),
            Some(QueuedStartParseError::TooLarge)
        );
    }

    #[test]
    fn checking_precedes_partial_reset_or_sign_out_only_before_launch() {
        let details = json!({"logins":[
            {"providerId":"claude","reason":"limit"},
            {"providerId":"codex","reason":"unconfirmed"}
        ], "nextRoomAtMs":500_000});
        let waiting = QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_provider_checking".into(),
            from_launch: false,
        };
        assert!(waiting.allows_start_now());
        assert_eq!(auto_room_cache_expiry(&Err(waiting.clone()), 2000), 12_000);
        for code in [
            "agent_spawn_provider_checking",
            "backend_request_deadline_exceeded",
        ] {
            assert_eq!(
                parse_auto_room_error(code.into(), Some(&details), None),
                waiting
            );
            assert_eq!(
                parse_auto_room_error(
                    code.into(),
                    Some(&json!({"logins":[
                        {"providerId":"claude","reason":"signed_out"}
                    ]})),
                    None
                ),
                waiting
            );
        }
        let prepare = |code| {
            classify_queued_start_error("auto", None, None, code, Some(&details), false, "declined")
        };
        assert_eq!(prepare("agent_spawn_provider_checking"), waiting);
        assert!(prepare("backend_request_deadline_exceeded").is_from_launch());
        assert!(matches!(
            prepare("agent_spawn_no_provider_room"),
            QueuedStartWaitReasonV1::UsageLimit {
                resets_at_ms: Some(500_000),
                ..
            }
        ));
    }

    #[test]
    fn probe_cache_honors_one_minute_ttl_earlier_reset_and_clear() {
        let tracker = StartQueueTracker::default();
        let proj_a = ProjectIdV1::new("proj-a").unwrap();
        let proj_b = ProjectIdV1::new("proj-b").unwrap();
        let parent_a = AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("agent-parent-a").unwrap(),
        };
        let key = AutoRoomKey {
            level: None,
            project_id: Some(proj_a.clone()),
            parent_agent: Some(parent_a.clone()),
            parent: None,
            model: None,
            effort: None,
            interaction_preference: None,
            send_delivery: None,
            permission_override: None,
            has_setup_command: false,
        };
        let reset_soon = Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some("claude".into()),
            account_name: None,
            resets_at_ms: Some(15_000),
            from_launch: false,
        });
        let exp = auto_room_cache_expiry(&reset_soon, 10_000);
        assert_eq!(exp, 15_000);
        tracker.cache_auto_room(key.clone(), reset_soon.clone(), 10_000, exp);
        assert_eq!(tracker.cached_auto_room(&key, 9_999), None);
        assert_eq!(tracker.cached_auto_room(&key, 14_999), Some(reset_soon));
        assert_eq!(tracker.cached_auto_room(&key, 15_000), None);

        // Different project or parent must never reuse the cached auto room answer.
        let other_project = AutoRoomKey {
            project_id: Some(proj_b.clone()),
            ..key.clone()
        };
        let no_parent = AutoRoomKey {
            parent_agent: None,
            ..key
        };
        assert_eq!(tracker.cached_auto_room(&other_project, 14_999), None);
        assert_eq!(tracker.cached_auto_room(&no_parent, 14_999), None);

        let reset_later = Err(QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some("claude".into()),
            account_name: None,
            resets_at_ms: Some(10_000 + 3_600_000),
            from_launch: false,
        });
        let exp_later = auto_room_cache_expiry(&reset_later, 10_000);
        assert_eq!(exp_later, 10_000 + PROBE_CACHE_TTL_MS);

        let alt_key = AlternativeRoomKey {
            project_id: proj_a,
            parent_agent: Some(parent_a),
            parent: None,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            model: None,
            interaction_preference: None,
            root: PathBuf::from("."),
        };
        let alt = ObservedLoginRoom::Limited {
            resets_at_ms: 25_000,
            shared_pool: true,
        };
        tracker.cache_alternative_room(alt_key.clone(), alt, 10_000, 25_000);
        assert_eq!(tracker.cached_alternative_room(&alt_key, 24_999), Some(alt));
        // Same folder with a different project or without the parent must not hit.
        let alt_other_project = AlternativeRoomKey {
            project_id: proj_b,
            ..alt_key.clone()
        };
        let alt_no_parent = AlternativeRoomKey {
            parent_agent: None,
            ..alt_key.clone()
        };
        assert_eq!(
            tracker.cached_alternative_room(&alt_other_project, 24_999),
            None
        );
        assert_eq!(
            tracker.cached_alternative_room(&alt_no_parent, 24_999),
            None
        );
        tracker.clear_probe_caches();
        assert_eq!(tracker.cached_alternative_room(&alt_key, 24_999), None);
    }
}
