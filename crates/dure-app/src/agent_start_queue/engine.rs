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
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1, AgentLifecycleModeV1,
    AgentLifecycleStore, AgentNameInputV1, AgentProviderConversationPlanV1, AgentRecoveryStore,
    AgentSpawnEffortSelectionV1, AgentSpawnInteractionPreferenceV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnModelSelectionV1,
    AgentSpawnParentAgentV1, AgentSpawnParentClientV1, AgentSpawnParentV1,
    AgentSpawnPreviewIntentV1, AgentSpawnPromptDigestV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnSendDeliveryV1, AgentSpawnWorktreePolicyV1, AgentTimelineStore, ChildResultPolicyV1,
    ComputerRoomV1, DomainStore, DomainStoreErrorV1, DomainStoreFuture, ProjectIdV1,
    ProviderAccountNameV1, ProviderCredentialProfileStore, ProviderIdV1, ProviderLaunchDefaultsV1,
    ProviderLaunchPermissionOverrideV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
    ProviderRecoveryStore, QueueItemIdV1, QueueLimitSettingV1, QueuedStartEntryV1,
    QueuedStartRecordV1, QueuedStartRequestV1, QueuedStartSourceV1, QueuedStartWaitReasonV1,
    WorkflowSessionPrelaunchCommandV1, classify_queued_start_error, combine_queue_wait_reason,
    parse_child_result_notify, project_queued_start_detail, project_queued_start_summary,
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

async fn earliest_shared_limit_reset<S, P, PFut, R, RFut>(
    store: &S,
    provider_id: &ProviderIdV1,
    source: &AgentExecutionProfileV1,
    mut earliest: i64,
    load_skip: P,
    mut read_reset: R,
) -> i64
where
    S: ProviderRecoveryStore,
    P: FnOnce(ProviderRecoveryPolicyV1) -> PFut,
    PFut: Future<Output = Option<Vec<ProviderRecoveryAccountV1>>>,
    R: FnMut(AgentExecutionProfileV1) -> RFut,
    RFut: Future<Output = Option<i64>>,
{
    let Ok(Some(policy)) = store.provider_recovery_policy(provider_id).await else {
        return earliest;
    };
    if !policy.enabled || !policy.shares(source) {
        return earliest;
    }
    let Some(candidates) = load_skip(policy).await else {
        return earliest;
    };
    for account in candidates {
        let profile = account.execution_profile();
        if profile == *source {
            continue;
        }
        if let Some(reset) = read_reset(profile).await {
            earliest = earliest.min(reset);
        }
    }
    earliest
}

/// Durable store port for the new-agent start queue and its working limit.
pub trait AgentStartQueueStore: Send + Sync {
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

pub const AGENT_START_QUEUE_CAPABILITY: &str = "agent_spawn.queue.v1";
pub const AGENT_START_QUEUE_ENQUEUE_OPERATION: &str = "agent_spawn.queue.enqueue";
pub const AGENT_START_QUEUE_LIST_OPERATION: &str = "agent_spawn.queue.list";
pub const AGENT_START_QUEUE_GET_OPERATION: &str = "agent_spawn.queue.get";
pub const AGENT_START_QUEUE_START_NOW_OPERATION: &str = "agent_spawn.queue.start_now";
pub const AGENT_START_QUEUE_REORDER_OPERATION: &str = "agent_spawn.queue.reorder";
pub const AGENT_START_QUEUE_REMOVE_OPERATION: &str = "agent_spawn.queue.remove";
pub const AGENT_START_QUEUE_LIMIT_GET_OPERATION: &str = "agent_spawn.queue.limit.get";
pub const AGENT_START_QUEUE_LIMIT_SET_OPERATION: &str = "agent_spawn.queue.limit.set";

pub const MAX_QUEUED_START_BODY_BYTES: usize = 32 * 1024;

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
    "providerConversationRef",
    "permissionOverride",
    "setupCommand",
    "model",
    "effort",
    "interactionPreference",
    "parent",
    "parentAgent",
    "parentClient",
    "parentClaim",
    "sendDelivery",
    "includePresentationProject",
];

pub type QueueFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Concurrency, wakeup epoch, and active-terminal tracking for the start queue.
pub struct StartQueueTracker {
    /// Bit 0 = waiting items may exist; upper 63 bits = monotonic enqueue epoch.
    wait_state: AtomicU64,
    host_pass_gen: AtomicU64,
    working_terminals: Mutex<BTreeSet<AgentIdV1>>,
    recent_starts: Mutex<BTreeMap<AgentIdV1, u64>>,
    starting: Mutex<BTreeSet<QueueItemIdV1>>,
}

impl Default for StartQueueTracker {
    fn default() -> Self {
        Self {
            wait_state: AtomicU64::new(1),
            host_pass_gen: AtomicU64::new(0),
            working_terminals: Mutex::new(BTreeSet::new()),
            recent_starts: Mutex::new(BTreeMap::new()),
            starting: Mutex::new(BTreeSet::new()),
        }
    }
}

impl StartQueueTracker {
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
    pub schema_version: u16,
    pub idempotency_key: String,
    pub start: Value,
    #[serde(default)]
    pub source: QueuedStartSourceV1,
    #[serde(default)]
    pub notify: Option<String>,
    #[serde(default)]
    pub no_recovery: bool,
    #[serde(default)]
    pub ephemeral: bool,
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
    #[serde(default)]
    pub effort: Option<AgentSpawnEffortSelectionV1>,
    #[serde(default)]
    pub interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    #[serde(default)]
    pub parent: Option<AgentSpawnParentV1>,
    #[serde(default)]
    pub parent_agent: Option<AgentSpawnParentAgentV1>,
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
        serde_json::from_value(value.clone()).map_err(|_| QueuedStartParseError::Invalid)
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
            provider_conversation_ref: AgentProviderConversationPlanV1::default(),
            permission_override: self.permission_override,
            prompt_digest: None,
            setup_command: self.setup_command.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            interaction_preference: self.interaction_preference,
            parent: self.parent.clone(),
            parent_agent: self.parent_agent.clone(),
            parent_client: self.parent_client.clone(),
            send_delivery: self.send_delivery,
        }
    }
}

struct PreparedQueuedStart {
    request: QueuedStartRequestV1,
    provider_id: ProviderIdV1,
    note: String,
    attachments: Vec<String>,
}

pub struct ObservedPlace {
    pub project_id: String,
    pub root: PathBuf,
}

pub enum PlaceLookupError {
    InvalidBody,
    Unavailable,
}

pub struct ObservedLogin {
    pub signed_in: Option<bool>,
    pub launch_limit_reset_ms: Option<i64>,
    pub allows_alternative: bool,
}

pub struct ObservedComputerLoad {
    pub logical_cores: Option<usize>,
    pub physical_memory_bytes: Option<u64>,
    pub load_level: &'static str,
    pub memory_level: &'static str,
    pub is_busy: bool,
}

#[derive(PartialEq)]
struct AutoRoomKey {
    model: Option<AgentSpawnModelSelectionV1>,
    effort: Option<AgentSpawnEffortSelectionV1>,
    interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    send_delivery: Option<AgentSpawnSendDeliveryV1>,
    permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    has_setup_command: bool,
}

impl AutoRoomKey {
    fn from_core(core: &QueuedStartCoreV1) -> Self {
        Self {
            model: core.model.clone(),
            effort: core.effort.clone(),
            interaction_preference: core.interaction_preference,
            send_delivery: core.send_delivery,
            permission_override: core.permission_override,
            has_setup_command: core.setup_command.is_some(),
        }
    }
}

type AutoRoomCache = Vec<(AutoRoomKey, Result<(), QueuedStartWaitReasonV1>)>;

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
    core: QueuedStartCoreV1,
    title: String,
    project_name: Option<String>,
) -> Result<PreparedQueuedStart, QueueError> {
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
        defaults.as_ref(),
    )
    .map_err(|_| QueueError::Invalid(None))?;
    Ok(PreparedQueuedStart {
        request: QueuedStartRequestV1 {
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
        },
        provider_id: core.provider_id,
        note: core.note,
        attachments: core.attachments,
    })
}

async fn build_computer_room<S, F, Fut>(
    store: &S,
    tracker: &StartQueueTracker,
    load: ObservedComputerLoad,
    running_chats: &[AgentInteractionBindingV1],
    is_chat_working: F,
) -> ComputerRoomV1
where
    S: DomainStore + AgentTimelineStore + AgentStartQueueStore,
    F: FnMut(AgentInteractionBindingV1) -> Fut,
    Fut: Future<Output = bool>,
{
    let auto_max =
        crate::default_max_working_agents(load.logical_cores, load.physical_memory_bytes);
    let configured = store
        .agent_start_queue_limit()
        .await
        .ok()
        .flatten()
        .and_then(|s| s.max_working);
    let working_agents =
        count_working_queued_agents(store, tracker, running_chats, is_chat_working).await;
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

async fn count_working_queued_agents<S, F, Fut>(
    store: &S,
    tracker: &StartQueueTracker,
    running_chats: &[AgentInteractionBindingV1],
    mut is_chat_working: F,
) -> u32
where
    S: AgentTimelineStore,
    F: FnMut(AgentInteractionBindingV1) -> Fut,
    Fut: Future<Output = bool>,
{
    let mut working = tracker.working_terminals();
    for binding in running_chats {
        if working.contains(&binding.agent_id)
            || store
                .agent_runs_in_cloud(&binding.agent_id)
                .await
                .unwrap_or(false)
        {
            continue;
        }
        if is_chat_working(binding.clone()).await {
            working.insert(binding.agent_id.clone());
        }
    }
    u32::try_from(working.len().saturating_add(tracker.in_flight())).unwrap_or(u32::MAX)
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
    fn running_chat_bindings(&self) -> Vec<AgentInteractionBindingV1>;
    fn is_chat_working<'a>(&'a self, binding: AgentInteractionBindingV1) -> QueueFuture<'a, bool>;

    fn resolve_enqueue<'a>(
        &'a self,
        incoming: &'a QueueEnqueueBodyV1,
        core: &'a QueuedStartCoreV1,
    ) -> QueueFuture<'a, Result<(String, Option<String>), Self::Error>>;

    fn lookup_place<'a>(
        &'a self,
        start_body: &'a Value,
    ) -> QueueFuture<'a, Result<Option<ObservedPlace>, PlaceLookupError>>;

    fn check_auto_room<'a>(
        &'a self,
        core: &'a QueuedStartCoreV1,
    ) -> QueueFuture<'a, Result<(), (String, Option<Value>)>>;

    fn program_missing(&self, provider_id: &ProviderIdV1) -> bool;

    fn plan_supported(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        core: &QueuedStartCoreV1,
        permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    ) -> bool;

    fn observe_login<'a>(
        &'a self,
        intent: &'a AgentSpawnPreviewIntentV1,
        model: Option<&'a str>,
        now_ms: i64,
    ) -> QueueFuture<'a, Option<ObservedLogin>>;

    fn has_alternative<'a>(
        &'a self,
        intent: &'a AgentSpawnPreviewIntentV1,
        model: Option<&'a str>,
        now_ms: i64,
        root: &'a Path,
    ) -> QueueFuture<'a, bool>;

    fn observe_recovery_candidates<'a>(
        &'a self,
        intent: &'a AgentSpawnPreviewIntentV1,
        model: Option<&'a str>,
        policy: ProviderRecoveryPolicyV1,
        now_ms: i64,
    ) -> QueueFuture<'a, Option<Vec<ProviderRecoveryAccountV1>>>;

    fn observe_limit_reset<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        profile: AgentExecutionProfileV1,
        model: Option<&'a str>,
        now_ms: i64,
    ) -> QueueFuture<'a, Option<i64>>;

    fn start_agent(
        &self,
        source: QueuedStartSourceV1,
        body: Value,
    ) -> QueueFuture<'_, Result<Value, (String, Option<Value>)>>;
}

async fn computer_room<H: QueuedStartHost>(host: &H) -> ComputerRoomV1 {
    let load = host.read_computer_load();
    let running = host.running_chat_bindings();
    build_computer_room(host.store(), host.tracker(), load, &running, |binding| {
        host.is_chat_working(binding)
    })
    .await
}

async fn check_item_eligibility<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
    now_ms: i64,
    auto_cache: Option<&mut AutoRoomCache>,
) -> Result<(), QueuedStartWaitReasonV1> {
    if let Ok(Some(existing)) = find_terminal_or_active_receipt(
        host.store(),
        &item.idempotency_key,
        item.request.is_dynamic_account_or_provider(),
        host.config().folder_waiting_code,
    )
    .await
        && existing.state == AgentSpawnJournalStateV1::Failed
    {
        return Err(QueuedStartWaitReasonV1::StartBlocked {
            code: queued_receipt_failure_code(&existing),
            from_launch: false,
        });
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
            PlaceLookupError::InvalidBody => QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_request_invalid".into(),
                from_launch: false,
            },
            PlaceLookupError::Unavailable => QueuedStartWaitReasonV1::FolderUnavailable {
                trust_required: false,
                from_launch: false,
            },
        })?;
    if core.provider_id.as_str() == "auto" {
        let key = AutoRoomKey::from_core(&core);
        if let Some(cache) = auto_cache.as_deref()
            && let Some((_, cached)) = cache.iter().find(|(k, _)| *k == key)
        {
            return cached.clone();
        }
        let model = core.model.as_ref().map(|m| m.as_str().to_owned());
        let outcome = host
            .check_auto_room(&core)
            .await
            .map_err(|(code, details)| parse_auto_room_error(code, details.as_ref(), model));
        if let Some(cache) = auto_cache {
            cache.push((key, outcome.clone()));
        }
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
    if host.program_missing(&core.provider_id) {
        return Err(QueuedStartWaitReasonV1::StartBlocked {
            code: "not_installed".into(),
            from_launch: false,
        });
    }
    if !host.plan_supported(&core.provider_id, &profile, &core, core.permission_override) {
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
        );
        return Err(unsupported_plan_wait_reason(&core, perm));
    }
    let project_id = place
        .as_ref()
        .and_then(|p| ProjectIdV1::new(p.project_id.clone()).ok())
        .unwrap_or_else(|| ProjectIdV1::new("no-project").unwrap());
    let root = place
        .as_ref()
        .map_or_else(|| Path::new("."), |p| p.root.as_path());
    let intent = core.preview_intent(project_id, core.provider_id.clone(), profile);
    let fixed = !item.request.is_dynamic_account_or_provider();
    let model = intent.model.as_ref().map(|m| m.as_str());
    let Some(login) = host.observe_login(&intent, model, now_ms).await else {
        return Ok(());
    };
    if login.signed_in == Some(false) {
        return Err(sign_in_wait_reason(
            &intent.provider_id,
            item.request.account_name.clone(),
        ));
    }
    let Some(reset_ms) = login.launch_limit_reset_ms else {
        return Ok(());
    };
    if !fixed && login.allows_alternative {
        if host.has_alternative(&intent, model, now_ms, root).await {
            return Ok(());
        }
        let earliest = earliest_shared_limit_reset(
            host.store(),
            &intent.provider_id,
            &intent.execution_profile,
            reset_ms,
            |policy| host.observe_recovery_candidates(&intent, model, policy, now_ms),
            |p| host.observe_limit_reset(&intent.provider_id, p, model, now_ms),
        )
        .await;
        return Err(usage_limit_wait_reason(&intent.provider_id, None, earliest));
    }
    Err(usage_limit_wait_reason(
        &intent.provider_id,
        item.request.account_name.clone(),
        reset_ms,
    ))
}

pub async fn invoke_agent_start_queue<H: QueuedStartHost>(
    host: &H,
    operation: &str,
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, H::Error> {
    if !required_capabilities
        .iter()
        .any(|cap| cap == AGENT_START_QUEUE_CAPABILITY)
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

async fn enqueue<H: QueuedStartHost>(host: &H, body: &Value) -> Result<Value, H::Error> {
    let incoming: QueueEnqueueBodyV1 = serde_json::from_value(body.clone())
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    if incoming.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1
        || !valid_queue_token(&incoming.idempotency_key)
    {
        return Err(host.map_error(QueueError::Invalid(None)));
    }
    if let Some(notify) = &incoming.notify {
        parse_child_result_notify(notify).map_err(|_| host.map_error(QueueError::Invalid(None)))?;
    }
    let core = QueuedStartCoreV1::parse(&incoming.start)
        .map_err(|err| host.map_error(QueueError::Invalid(err.refusal_message())))?;
    let (title, project_name) = host.resolve_enqueue(&incoming, &core).await?;
    let prepared = build_prepared_queued_start(host.store(), &incoming, core, title, project_name)
        .await
        .map_err(|err| host.map_error(err))?;
    let now = current_now_ms().map_err(|err| host.map_error(err))?;
    let queue_id = queue_id_for_key(host.config().backend_id, &incoming.idempotency_key)
        .map_err(|_| host.map_error(QueueError::Invalid(None)))?;

    if let Some(existing) = find_terminal_or_active_receipt(
        host.store(),
        &incoming.idempotency_key,
        true,
        host.config().folder_waiting_code,
    )
    .await
    .map_err(|err| host.map_error(QueueError::from_store(err)))?
    {
        let same_provider = prepared.provider_id.as_str() == "auto"
            || existing.plan.request.provider_id == prepared.provider_id;
        let same_prompt = host.prompt_matches_receipt(
            &prepared.note,
            &prepared.attachments,
            existing.plan.request.prompt_digest.as_ref(),
        );
        if !same_provider || !same_prompt {
            return Err(host.map_error(QueueError::IdempotencyConflict));
        }
        if matches!(
            existing.state,
            AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain
        ) || (existing.state == AgentSpawnJournalStateV1::RetryRequired
            && queued_receipt_failure_code(&existing) == host.config().folder_waiting_code)
        {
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
        request: prepared.request.clone(),
        wait_reason: None,
    };
    let current_room = computer_room(host).await;
    let initial_wait = combine_queue_wait_reason(
        check_item_eligibility(host, &preview, now, None).await,
        &current_room,
        None,
        now,
    );
    let (record, ordinal) = host
        .store()
        .enqueue_agent_start(
            &queue_id,
            &incoming.idempotency_key,
            &prepared.request,
            initial_wait.as_ref(),
            now,
        )
        .await
        .map_err(|err| host.map_error(QueueError::from_store(err)))?;
    host.tracker().mark_waiting();
    host.wake();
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
    let mut auto_cache = AutoRoomCache::new();
    let mut projected = Vec::with_capacity(items.len());
    for (index, entry) in items.iter().enumerate() {
        match entry {
            QueuedStartEntryV1::Ready(item) => {
                let live_reason = combine_queue_wait_reason(
                    check_item_eligibility(host, item, now, Some(&mut auto_cache)).await,
                    &current_room,
                    item.wait_reason.as_ref(),
                    now,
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
    let now = current_now_ms().unwrap_or(0);
    let projected = match entry {
        QueuedStartEntryV1::Ready(item) => {
            let live_reason = combine_queue_wait_reason(
                check_item_eligibility(host, item, now, None).await,
                &current_room,
                item.wait_reason.as_ref(),
                now,
            );
            project_queued_start_detail(item, index + 1, live_reason.as_ref())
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
    if let Err(reason) = check_item_eligibility(host, &item, now, None).await {
        let _ = host
            .store()
            .update_queued_agent_start_wait(&item.queue_id, Some(&reason), now)
            .await;
        return Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)));
    }
    match execute_queued_start(host, &item).await {
        Ok(QueuedStartOutcome::Launched {
            payload,
            agent_id,
            is_terminal,
        }) => {
            if is_terminal {
                host.tracker().note_started_terminal(agent_id);
            }
            let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
            Ok(json!({ "schemaVersion": 1, "queueId": item.queue_id, "started": payload }))
        }
        Ok(QueuedStartOutcome::AlreadyLaunched {
            agent_id,
            operation_id,
        }) => {
            let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
            Ok(json!({
                "schemaVersion": 1,
                "queueId": item.queue_id,
                "alreadyStarted": true,
                "agentId": agent_id,
                "operationId": operation_id,
            }))
        }
        Ok(QueuedStartOutcome::ParkedFolderTrust { payload }) => {
            let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
            Ok(json!({ "schemaVersion": 1, "queueId": item.queue_id, "started": payload }))
        }
        Ok(QueuedStartOutcome::StageFailed { code }) => {
            let reason = record_start_failure_code(host, &item, &code, None, now).await;
            Err(host.map_error(QueueError::StartBlocked(item.queue_id, reason)))
        }
        Err((code, details)) => {
            let reason = record_start_failure_code(host, &item, &code, details.as_ref(), now).await;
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
    let (queue_id, projected) = match &removed {
        QueuedStartEntryV1::Ready(item) => (
            item.queue_id.clone(),
            project_queued_start_summary(item, 0, item.wait_reason.as_ref()),
        ),
        QueuedStartEntryV1::Unreadable(unreadable) => (
            unreadable.queue_id.clone(),
            project_unreadable_queued_start_summary(unreadable, 0),
        ),
    };
    Ok(json!({
        "schemaVersion": 1,
        "queueId": queue_id,
        "removed": projected,
    }))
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
    let mut auto_cache = AutoRoomCache::new();
    let mut room_full: Option<QueuedStartWaitReasonV1> = None;
    for entry in items {
        let QueuedStartEntryV1::Ready(listed) = entry else {
            continue;
        };
        let dynamic = listed.request.is_dynamic_account_or_provider();
        if let Ok(Some(existing)) = find_terminal_or_active_receipt(
            host.store(),
            &listed.idempotency_key,
            dynamic,
            host.config().folder_waiting_code,
        )
        .await
        {
            match existing.state {
                AgentSpawnJournalStateV1::Succeeded
                | AgentSpawnJournalStateV1::PromptDeliveryUncertain => {
                    let _ = host
                        .store()
                        .remove_queued_agent_start(&listed.queue_id)
                        .await;
                    continue;
                }
                AgentSpawnJournalStateV1::RetryRequired
                    if queued_receipt_failure_code(&existing)
                        == host.config().folder_waiting_code =>
                {
                    let _ = host
                        .store()
                        .remove_queued_agent_start(&listed.queue_id)
                        .await;
                    continue;
                }
                AgentSpawnJournalStateV1::Failed => {
                    let reason = QueuedStartWaitReasonV1::StartBlocked {
                        code: queued_receipt_failure_code(&existing),
                        from_launch: false,
                    };
                    if listed.wait_reason.as_ref() != Some(&reason) {
                        let _ = host
                            .store()
                            .update_queued_agent_start_wait(
                                &listed.queue_id,
                                Some(&reason),
                                observed_at_ms,
                            )
                            .await;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if listed
            .wait_reason
            .as_ref()
            .is_some_and(|reason| reason.is_held_launch_failure(observed_at_ms))
        {
            continue;
        }
        if let Err(reason) =
            check_item_eligibility(host, &listed, observed_at_ms, Some(&mut auto_cache)).await
        {
            if listed.wait_reason.as_ref() != Some(&reason) {
                let _ = host
                    .store()
                    .update_queued_agent_start_wait(&listed.queue_id, Some(&reason), observed_at_ms)
                    .await;
            }
            continue;
        }
        if let Some(reason) = &room_full {
            if listed.wait_reason.as_ref() != Some(reason) {
                let _ = host
                    .store()
                    .update_queued_agent_start_wait(&listed.queue_id, Some(reason), observed_at_ms)
                    .await;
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
        let mut current_room = computer_room(host).await;
        current_room.working_agents = current_room.working_agents.saturating_sub(1);
        if !current_room.has_room() {
            let reason = current_room.busy_reason();
            if item.wait_reason.as_ref() != Some(&reason) {
                let _ = host
                    .store()
                    .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
                    .await;
            }
            room_full = Some(reason);
            continue;
        }
        match execute_queued_start(host, &item).await {
            Ok(QueuedStartOutcome::Launched {
                agent_id,
                is_terminal,
                ..
            }) => {
                if is_terminal {
                    host.tracker().note_started_terminal(agent_id);
                }
                let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
                auto_cache.clear();
            }
            Ok(QueuedStartOutcome::AlreadyLaunched { .. }) => {
                let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
            }
            Ok(QueuedStartOutcome::ParkedFolderTrust { .. }) => {
                let _ = host.store().remove_queued_agent_start(&item.queue_id).await;
                auto_cache.clear();
            }
            Ok(QueuedStartOutcome::StageFailed { code }) => {
                let _ = record_start_failure_code(host, &item, &code, None, observed_at_ms).await;
            }
            Err((code, details)) => {
                let _ =
                    record_start_failure_code(host, &item, &code, details.as_ref(), observed_at_ms)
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
    AlreadyLaunched {
        agent_id: AgentIdV1,
        operation_id: crate::OperationIdV1,
    },
    ParkedFolderTrust {
        payload: Value,
    },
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
    scan_dynamic_retries: bool,
    folder_waiting_code: &str,
) -> Result<Option<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
    let max = if scan_dynamic_retries {
        MAX_DYNAMIC_RETRY_ATTEMPTS
    } else {
        0
    };
    let mut latest = None;
    for attempt in 0..=max {
        let key = attempt_idempotency_key(base_key, attempt);
        let Some(receipt) = store.agent_spawn_receipt_by_idempotency_key(&key).await? else {
            break;
        };
        if matches!(
            receipt.state,
            AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain
        ) || (receipt.state == AgentSpawnJournalStateV1::RetryRequired
            && queued_receipt_failure_code(&receipt) == folder_waiting_code)
        {
            return Ok(Some(receipt));
        }
        latest = Some(receipt);
    }
    Ok(latest)
}

enum AttemptKeyResolution {
    UseKey(String),
    AlreadyLaunched(AgentIdV1, crate::OperationIdV1),
    TerminalFailed(String),
}

async fn resolve_attempt_key<S: AgentSpawnJournalStore>(
    store: &S,
    item: &QueuedStartRecordV1,
    folder_waiting_code: &str,
) -> Result<AttemptKeyResolution, DomainStoreErrorV1> {
    let dynamic = item.request.is_dynamic_account_or_provider();
    let max = if dynamic {
        MAX_DYNAMIC_RETRY_ATTEMPTS
    } else {
        0
    };
    for attempt in 0..=max {
        let key = attempt_idempotency_key(&item.idempotency_key, attempt);
        let Some(receipt) = store.agent_spawn_receipt_by_idempotency_key(&key).await? else {
            return Ok(AttemptKeyResolution::UseKey(key));
        };
        match receipt.state {
            AgentSpawnJournalStateV1::Succeeded
            | AgentSpawnJournalStateV1::PromptDeliveryUncertain => {
                return Ok(AttemptKeyResolution::AlreadyLaunched(
                    receipt.plan.agent_id,
                    receipt.operation_id,
                ));
            }
            AgentSpawnJournalStateV1::RetryRequired
                if queued_receipt_failure_code(&receipt) == folder_waiting_code =>
            {
                return Ok(AttemptKeyResolution::AlreadyLaunched(
                    receipt.plan.agent_id,
                    receipt.operation_id,
                ));
            }
            AgentSpawnJournalStateV1::Failed => {
                return Ok(AttemptKeyResolution::TerminalFailed(
                    queued_receipt_failure_code(&receipt),
                ));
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

async fn execute_queued_start<H: QueuedStartHost>(
    host: &H,
    item: &QueuedStartRecordV1,
) -> Result<QueuedStartOutcome, (String, Option<Value>)> {
    let attempt_key =
        match resolve_attempt_key(host.store(), item, host.config().folder_waiting_code)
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
    let prepared = host
        .start_agent(
            item.request.source,
            queued_start_prepare_body(&item.request.start_body, &attempt_key),
        )
        .await?;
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
    let is_terminal =
        applied_receipt.plan.launch.interaction_profile() == AgentInteractionProfileV1::NativeCli;
    match applied_receipt.state {
        AgentSpawnJournalStateV1::Succeeded | AgentSpawnJournalStateV1::PromptDeliveryUncertain => {
            Ok(QueuedStartOutcome::Launched {
                payload: applied,
                agent_id: applied_receipt.plan.agent_id,
                is_terminal,
            })
        }
        _ => {
            let code = queued_receipt_failure_code(&applied_receipt);
            if code == host.config().folder_waiting_code {
                Ok(QueuedStartOutcome::ParkedFolderTrust { payload: applied })
            } else {
                Ok(QueuedStartOutcome::StageFailed { code })
            }
        }
    }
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
    let _ = host
        .store()
        .update_queued_agent_start_wait(&item.queue_id, Some(&reason), observed_at_ms)
        .await;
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
    defaults: Option<&ProviderLaunchDefaultsV1>,
) -> Result<(Value, bool), &'static str> {
    let mut start_obj = start.as_object().cloned().ok_or("invalid_start_body")?;
    start_obj.insert("idempotencyKey".into(), json!(idempotency_key));
    start_obj.remove("prepareOnly");
    let inherited = if permission_override.is_some() {
        false
    } else if provider_id.as_str() == "auto" {
        start_obj.insert("permissionOverride".into(), json!("require_approvals"));
        false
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
    if model.is_some() && logins.iter().any(|e| e["reason"] == "unsupported") {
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
}
