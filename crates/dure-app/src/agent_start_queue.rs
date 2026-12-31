mod engine;
pub use engine::*;

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    AgentIdV1, ChildResultNotifyV1, ProviderIdV1, ProviderLaunchDefaultsV1,
    ProviderLaunchPermissionOverrideV1,
};

pub const AGENT_START_QUEUE_SCHEMA_VERSION_V1: u16 = 1;
pub const PROVIDER_CHECKING_CODE: &str = "agent_spawn_provider_checking";
pub const MAX_QUEUED_AGENT_STARTS: usize = 128;
pub const MAX_WORKING_AGENTS_LIMIT: u32 = 32;
pub const UNREADABLE_QUEUED_ROW_CODE: &str = "agent_start_queue_unreadable_row";

const MAX_QUEUE_ID_BYTES: usize = 160;
const MAX_TITLE_BYTES: usize = 256;
const NOTE_PREVIEW_CHARS: usize = 240;

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct QueueItemIdV1(String);

impl QueueItemIdV1 {
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        if value.is_empty()
            || value.len() > MAX_QUEUE_ID_BYTES
            || !value
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
            || !value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-')
            })
        {
            return Err("invalid_queue_id");
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for QueueItemIdV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for QueueItemIdV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedStartSourceV1 {
    #[default]
    DesktopOrCli,
    Phone,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum QueuedStartWaitReasonV1 {
    ComputerBusy {
        working_agents: u32,
        max_working: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        load_critical: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        memory_critical: bool,
    },
    UsageLimit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    SignInRequired {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    AccountRemoved {
        provider_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    PermissionRemoved {
        provider_id: String,
    },
    ModelUnavailable {
        provider_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    FolderUnavailable {
        #[serde(default, skip_serializing_if = "is_false")]
        trust_required: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    StartBlocked {
        code: String,
        #[serde(default, skip_serializing_if = "is_false")]
        from_launch: bool,
    },
    #[serde(other)]
    Unknown,
}

impl QueuedStartWaitReasonV1 {
    /// Whether this wait reason came from a failed launch attempt rather than
    /// a pre-launch eligibility read.
    #[must_use]
    pub fn is_from_launch(&self) -> bool {
        match self {
            Self::UsageLimit { from_launch, .. }
            | Self::SignInRequired { from_launch, .. }
            | Self::AccountRemoved { from_launch, .. }
            | Self::ModelUnavailable { from_launch, .. }
            | Self::FolderUnavailable { from_launch, .. }
            | Self::StartBlocked { from_launch, .. } => *from_launch,
            Self::ComputerBusy { .. } | Self::PermissionRemoved { .. } | Self::Unknown => false,
        }
    }

    /// Automatic ticks hold every failure that came from a launch until a
    /// person asks (Start now) or a known limit reset time passes.
    #[must_use]
    pub fn is_held_launch_failure(&self, now_ms: i64) -> bool {
        match self {
            Self::UsageLimit {
                resets_at_ms: Some(reset),
                from_launch: true,
                ..
            } => now_ms < *reset,
            other => other.is_from_launch(),
        }
    }

    /// Start now is allowed when waiting for room on this computer, after a
    /// retryable launch failure (`from_launch: true`, including folder trust),
    /// or when a provider CLI installation or room re-check can unblock it.
    /// Permanent blocks (`unsupported_plan`, `agent_spawn_request_invalid`,
    /// unreadable rows, or exhausted retry attempts) keep Start now off.
    #[must_use]
    pub fn allows_start_now(&self) -> bool {
        match self {
            Self::ComputerBusy { .. } => true,
            Self::FolderUnavailable {
                trust_required: true,
                from_launch,
            } => *from_launch,
            Self::StartBlocked {
                code, from_launch, ..
            } => {
                *from_launch
                    || matches!(
                        code.as_str(),
                        "not_installed" | "agent_spawn_no_provider_room" | PROVIDER_CHECKING_CODE
                    )
            }
            other => other.is_from_launch(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct QueuedIssueV1 {
    pub repository: String,
    pub issue: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedHandOffV1 {
    pub caller_agent_id: AgentIdV1,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reporters: Vec<AgentIdV1>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub workers: BTreeSet<AgentIdV1>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestingDirectReportV1 {
    pub agent_id: AgentIdV1,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedStartRequestV1 {
    /// Stored alongside the strict request JSON so older schedulers can still launch it.
    #[serde(skip)]
    pub issue: Option<Box<QueuedIssueV1>>,
    pub schema_version: u16,
    /// Exact `agent_spawn.start` body with concrete permissions captured at enqueue time.
    pub start_body: serde_json::Value,
    #[serde(default, skip_serializing_if = "is_false")]
    pub permission_inherited: bool,
    #[serde(default)]
    pub source: QueuedStartSourceV1,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_recovery: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ephemeral: bool,
    /// Automatic short-memory waiting (#4858 slice 4): waits only while memory
    /// is critically short, never on CPU load or working count alone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub memory_only: bool,
    /// Pending `--hand-off` metadata completed automatically once the queued start launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_off: Option<QueuedHandOffV1>,
    /// Automatic scheduled `RunTemplate` occurrence waiting for memory.
    #[serde(default, skip_serializing_if = "is_false")]
    pub schedule: bool,
}

impl QueuedStartRequestV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != AGENT_START_QUEUE_SCHEMA_VERSION_V1 {
            return Err("unsupported_schema_version");
        }
        if !self.start_body.is_object() {
            return Err("invalid_start_body");
        }
        if self.title.is_empty()
            || self.title.len() > MAX_TITLE_BYTES
            || self.title.chars().any(char::is_control)
        {
            return Err("invalid_title");
        }
        Ok(())
    }

    /// Whether another request carries the same caller intent for idempotency
    /// matching, ignoring server-resolved display names (`project_name`,
    /// `account_name`) and inherited default permission snapshots.
    #[must_use]
    pub fn same_caller_intent(&self, other: &Self) -> bool {
        if self.schema_version != other.schema_version
            || self.issue != other.issue
            || self.source != other.source
            || self.title != other.title
            || self.notify != other.notify
            || self.no_recovery != other.no_recovery
            || self.ephemeral != other.ephemeral
            || self.permission_inherited != other.permission_inherited
            || self.hand_off != other.hand_off
            || self.schedule != other.schedule
        {
            return false;
        }
        if !self.permission_inherited {
            return self.start_body == other.start_body;
        }
        let (Some(a), Some(b)) = (self.start_body.as_object(), other.start_body.as_object()) else {
            return self.start_body == other.start_body;
        };
        let keys_match = a
            .iter()
            .filter(|(k, _)| k.as_str() != "permissionOverride")
            .all(|(k, v)| b.get(k) == Some(v));
        let count_a = a
            .keys()
            .filter(|k| k.as_str() != "permissionOverride")
            .count();
        let count_b = b
            .keys()
            .filter(|k| k.as_str() != "permissionOverride")
            .count();
        keys_match && count_a == count_b
    }

    /// Whether this queued start lets Dure pick a provider (`auto`) or switch to
    /// an alternative login (`automatic` / `app_selected` / Phone without an
    /// explicit `executionProfile`).
    #[must_use]
    pub fn is_dynamic_account_or_provider(&self) -> bool {
        if self.start_body["providerId"].as_str() == Some("auto") {
            return true;
        }
        if matches!(
            self.start_body["accountChoice"].as_str(),
            Some("automatic" | "app_selected")
        ) {
            return true;
        }
        matches!(self.source, QueuedStartSourceV1::Phone)
            && self
                .start_body
                .get("executionProfile")
                .is_none_or(Value::is_null)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedStartRecordV1 {
    pub queue_id: QueueItemIdV1,
    pub idempotency_key: String,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub request: QueuedStartRequestV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_reason: Option<QueuedStartWaitReasonV1>,
}

/// A persisted queue row written by a newer Dure version (or with an
/// unrecognized request schema) that this backend keeps in place without
/// blocking other items or launching it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadableQueuedStartV1 {
    pub queue_id: QueueItemIdV1,
    pub idempotency_key: String,
    pub position: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueuedStartEntryV1 {
    Ready(Box<QueuedStartRecordV1>),
    Unreadable(UnreadableQueuedStartV1),
}

impl QueuedStartEntryV1 {
    #[must_use]
    pub fn queue_id(&self) -> &QueueItemIdV1 {
        match self {
            Self::Ready(r) => &r.queue_id,
            Self::Unreadable(u) => &u.queue_id,
        }
    }

    #[must_use]
    pub fn position(&self) -> i64 {
        match self {
            Self::Ready(r) => r.position,
            Self::Unreadable(u) => u.position,
        }
    }

    pub fn set_position(&mut self, position: i64) {
        match self {
            Self::Ready(r) => r.position = position,
            Self::Unreadable(u) => u.position = position,
        }
    }

    #[must_use]
    pub fn updated_at_ms(&self) -> i64 {
        match self {
            Self::Ready(r) => r.updated_at_ms,
            Self::Unreadable(u) => u.updated_at_ms,
        }
    }

    pub fn set_updated_at_ms(&mut self, updated_at_ms: i64) {
        match self {
            Self::Ready(r) => r.updated_at_ms = updated_at_ms,
            Self::Unreadable(u) => u.updated_at_ms = updated_at_ms,
        }
    }

    #[must_use]
    pub fn as_ready(&self) -> Option<&QueuedStartRecordV1> {
        match self {
            Self::Ready(r) => Some(r),
            Self::Unreadable(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueLimitSettingV1 {
    pub max_working: Option<u32>,
    pub updated_at_ms: i64,
}

/// Default cap on concurrently working agents when the person hasn't set one:
/// derived from logical cores and physical RAM, clamped to [2, 8] (or [2, 4]
/// when physical RAM is unavailable).
#[must_use]
pub fn default_max_working_agents(
    logical_cores: Option<usize>,
    physical_memory_bytes: Option<u64>,
) -> u32 {
    let by_cores = logical_cores.map_or(2_u32, |cores| u32::try_from(cores / 2).unwrap_or(8));
    match physical_memory_bytes {
        Some(bytes) => {
            let gib = bytes / (1024 * 1024 * 1024);
            let by_ram = u32::try_from(gib / 4).unwrap_or(8);
            by_cores.min(by_ram).clamp(2, 8)
        }
        None => by_cores.clamp(2, 4),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerRoomV1 {
    pub working_agents: u32,
    pub max_working: u32,
    pub configured_max_working: Option<u32>,
    pub auto_max_working: u32,
    pub load_level: &'static str,
    pub memory_level: &'static str,
    #[serde(skip)]
    pub computer_busy: bool,
}

impl ComputerRoomV1 {
    #[must_use]
    pub fn load_critical(&self) -> bool {
        self.load_level == "critical"
    }

    #[must_use]
    pub fn memory_critical(&self) -> bool {
        self.memory_level == "critical"
    }

    #[must_use]
    pub fn has_room(&self) -> bool {
        !self.computer_busy && self.working_agents < self.max_working
    }

    #[must_use]
    pub fn busy_reason(&self) -> QueuedStartWaitReasonV1 {
        QueuedStartWaitReasonV1::ComputerBusy {
            working_agents: self.working_agents,
            max_working: self.max_working,
            load_critical: self.load_critical(),
            memory_critical: self.memory_critical(),
        }
    }

    #[must_use]
    pub fn memory_busy_reason(&self) -> QueuedStartWaitReasonV1 {
        QueuedStartWaitReasonV1::ComputerBusy {
            working_agents: self.working_agents,
            max_working: self.max_working,
            load_critical: false,
            memory_critical: self.memory_critical(),
        }
    }
}

pub fn queue_id_for_key(
    backend_id: &str,
    idempotency_key: &str,
) -> Result<QueueItemIdV1, &'static str> {
    let mut hash = Sha256::new();
    hash.update(b"dure.agent-start-queue.v1\0");
    hash.update(backend_id.as_bytes());
    hash.update(b"\0");
    hash.update(idempotency_key.as_bytes());
    let hex = format!("{:x}", hash.finalize());
    QueueItemIdV1::new(format!("queue-{}", &hex[..12]))
}

pub fn parse_child_result_notify(value: &str) -> Result<ChildResultNotifyV1, &'static str> {
    match value {
        "all" => Ok(ChildResultNotifyV1::All),
        "attention" => Ok(ChildResultNotifyV1::Attention),
        "none" => Ok(ChildResultNotifyV1::None),
        _ => Err("invalid_notify_mode"),
    }
}

#[must_use]
pub fn combine_queue_wait_reason(
    eligibility: Result<(), QueuedStartWaitReasonV1>,
    current_room: &ComputerRoomV1,
    existing: Option<&QueuedStartWaitReasonV1>,
    now_ms: i64,
) -> Option<QueuedStartWaitReasonV1> {
    combine_queue_wait_reason_for_item(eligibility, current_room, existing, now_ms, false)
}

#[must_use]
pub fn combine_queue_wait_reason_for_item(
    eligibility: Result<(), QueuedStartWaitReasonV1>,
    current_room: &ComputerRoomV1,
    existing: Option<&QueuedStartWaitReasonV1>,
    now_ms: i64,
    memory_only: bool,
) -> Option<QueuedStartWaitReasonV1> {
    match eligibility {
        Err(reason) => Some(reason),
        Ok(()) if existing.is_some_and(|r| r.is_held_launch_failure(now_ms)) => existing.cloned(),
        Ok(()) if memory_only => current_room
            .memory_critical()
            .then(|| current_room.memory_busy_reason()),
        Ok(()) if !current_room.has_room() => Some(current_room.busy_reason()),
        Ok(()) => None,
    }
}

#[must_use]
pub fn classify_queued_start_error(
    provider_id: &str,
    account_name: Option<String>,
    model: Option<String>,
    code: &str,
    details: Option<&Value>,
    is_login_failure: bool,
    folder_declined_code: &str,
) -> QueuedStartWaitReasonV1 {
    if code == "agent_spawn_no_provider_room"
        || (provider_id == "auto" && code == PROVIDER_CHECKING_CODE)
    {
        return parse_auto_room_error(code.to_owned(), details, model);
    }
    if is_login_failure
        || matches!(
            code,
            "codex_app_server_credential_unavailable" | "codex_app_server_credential_stale"
        )
    {
        return QueuedStartWaitReasonV1::SignInRequired {
            provider_id: (provider_id != "auto").then(|| provider_id.to_owned()),
            account_name,
            from_launch: true,
        };
    }
    if code.starts_with("provider_credential_profile_") || code.starts_with("credential_overlay_") {
        return QueuedStartWaitReasonV1::AccountRemoved {
            provider_id: provider_id.to_owned(),
            account_name,
            from_launch: true,
        };
    }
    if matches!(
        code,
        "agent_spawn_project_not_found" | "backend_project_root_unavailable"
    ) {
        return QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: false,
            from_launch: true,
        };
    }
    if code == "schedule_claude_project_trust_required" || code == folder_declined_code {
        return QueuedStartWaitReasonV1::FolderUnavailable {
            trust_required: true,
            from_launch: true,
        };
    }
    if code.contains("model") || code.contains("effort") {
        return QueuedStartWaitReasonV1::ModelUnavailable {
            provider_id: provider_id.to_owned(),
            model,
            from_launch: true,
        };
    }
    QueuedStartWaitReasonV1::StartBlocked {
        code: code.to_owned(),
        from_launch: true,
    }
}

#[must_use]
pub fn unreadable_wait_reason() -> QueuedStartWaitReasonV1 {
    QueuedStartWaitReasonV1::StartBlocked {
        code: UNREADABLE_QUEUED_ROW_CODE.into(),
        from_launch: false,
    }
}

#[must_use]
pub fn project_queued_start_summary(
    record: &QueuedStartRecordV1,
    ordinal: usize,
    wait_reason: Option<&QueuedStartWaitReasonV1>,
) -> Value {
    let start = &record.request.start_body;
    let can_start_now = wait_reason.is_none_or(QueuedStartWaitReasonV1::allows_start_now);
    let note = start["note"].as_str().unwrap_or("");
    let trimmed = note.trim();
    let mut chars = trimmed.chars();
    let mut preview: String = chars.by_ref().take(NOTE_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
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
        "notePreview": preview,
        "createdAtMs": record.created_at_ms,
        "updatedAtMs": record.updated_at_ms,
        "waitReason": wait_reason,
        "canStartNow": can_start_now,
    })
}

/// Projects the re-enqueue payload for Undo (after removal) and single-field
/// recovery in the desktop detail pane. Preserves the saved permission mode or
/// tightens it to the stricter current provider default when the saved mode was
/// inherited, so Undo, account changes, and model changes can never widen the
/// permission mode. Only explicit permission recovery changes it.
#[must_use]
pub fn project_queued_start_restore(
    record: &QueuedStartRecordV1,
    current_defaults: Option<&ProviderLaunchDefaultsV1>,
) -> Value {
    let mut start = record.request.start_body.clone();
    if record.request.permission_inherited
        && let Some(defaults) = current_defaults
        && let Some(obj) = start.as_object_mut()
        && let Some(provider_id) = obj
            .get("providerId")
            .and_then(Value::as_str)
            .filter(|id| *id != "auto")
            .and_then(|id| ProviderIdV1::new(id).ok())
        && let Some(saved_override) = obj
            .get("permissionOverride")
            .cloned()
            .and_then(|v| serde_json::from_value::<ProviderLaunchPermissionOverrideV1>(v).ok())
    {
        let saved = saved_override.concrete();
        let current = defaults.resolve_permission_mode(&provider_id, None);
        let effective = if current.this_or_stricter().any(|allowed| allowed == saved) {
            saved
        } else {
            current
        };
        obj.insert(
            "permissionOverride".into(),
            json!(ProviderLaunchPermissionOverrideV1::from_concrete(
                &effective
            )),
        );
    }
    let mut restore = json!({
        "start": start,
        "permissionInherited": record.request.permission_inherited,
        "source": record.request.source,
        "notify": record.request.notify,
        "noRecovery": record.request.no_recovery,
        "ephemeral": record.request.ephemeral,
    });
    if let Some(issue) = &record.request.issue {
        restore["issue"] = json!(issue.issue);
    }
    restore
}

#[must_use]
pub fn project_queued_start_detail(
    record: &QueuedStartRecordV1,
    ordinal: usize,
    wait_reason: Option<&QueuedStartWaitReasonV1>,
    current_defaults: Option<&ProviderLaunchDefaultsV1>,
) -> Value {
    let mut value = project_queued_start_summary(record, ordinal, wait_reason);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("note".into(), record.request.start_body["note"].clone());
        if !record.request.schedule {
            obj.insert(
                "restore".into(),
                project_queued_start_restore(record, current_defaults),
            );
        }
    }
    value
}

#[must_use]
pub fn project_unreadable_queued_start_summary(
    item: &UnreadableQueuedStartV1,
    ordinal: usize,
) -> Value {
    json!({
        "queueId": item.queue_id,
        "idempotencyKey": item.idempotency_key,
        "position": ordinal,
        "title": item.title,
        "projectName": Value::Null,
        "providerId": Value::Null,
        "accountName": Value::Null,
        "model": Value::Null,
        "effort": Value::Null,
        "permissionMode": Value::Null,
        "notePreview": "",
        "createdAtMs": item.created_at_ms,
        "updatedAtMs": item.updated_at_ms,
        "waitReason": unreadable_wait_reason(),
        "canStartNow": false,
        "unreadable": true,
    })
}

#[must_use]
pub fn project_unreadable_queued_start_detail(
    item: &UnreadableQueuedStartV1,
    ordinal: usize,
) -> Value {
    let mut value = project_unreadable_queued_start_summary(item, ordinal);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("note".into(), Value::String(String::new()));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_working_limit_scales_with_cores_and_memory() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(default_max_working_agents(Some(8), Some(8 * GIB)), 2);
        assert_eq!(default_max_working_agents(Some(10), Some(16 * GIB)), 4);
        assert_eq!(default_max_working_agents(Some(12), Some(32 * GIB)), 6);
        assert_eq!(default_max_working_agents(Some(24), Some(64 * GIB)), 8);
        assert_eq!(default_max_working_agents(Some(16), None), 4);
        assert_eq!(default_max_working_agents(None, None), 2);
    }

    #[test]
    fn unknown_wait_reason_reads_forward_compatibly() {
        let parsed: QueuedStartWaitReasonV1 =
            serde_json::from_value(serde_json::json!({"kind": "future_reason"})).unwrap();
        assert_eq!(parsed, QueuedStartWaitReasonV1::Unknown);
        assert!(!parsed.allows_start_now());
    }

    #[test]
    fn launch_failure_holds_ticks_while_allowing_manual_start_now() {
        let reason = classify_queued_start_error(
            "claude",
            None,
            None,
            "claude_conversation_credential_stale",
            None,
            true,
            "folder_declined",
        );
        assert!(reason.is_from_launch());
        assert!(reason.is_held_launch_failure(1_000));
        assert!(reason.allows_start_now());
        assert!(!unreadable_wait_reason().allows_start_now());
        assert!(
            QueuedStartWaitReasonV1::FolderUnavailable {
                trust_required: true,
                from_launch: true,
            }
            .allows_start_now()
        );
        assert!(
            !QueuedStartWaitReasonV1::FolderUnavailable {
                trust_required: true,
                from_launch: false,
            }
            .allows_start_now()
        );
        assert!(
            !QueuedStartWaitReasonV1::FolderUnavailable {
                trust_required: false,
                from_launch: false,
            }
            .allows_start_now()
        );
        assert!(
            QueuedStartWaitReasonV1::StartBlocked {
                code: "not_installed".into(),
                from_launch: false,
            }
            .allows_start_now()
        );
        assert!(
            QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_failed".into(),
                from_launch: true,
            }
            .allows_start_now()
        );
        assert!(
            !QueuedStartWaitReasonV1::StartBlocked {
                code: "unsupported_plan".into(),
                from_launch: false,
            }
            .allows_start_now()
        );
        assert!(
            !QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_request_invalid".into(),
                from_launch: false,
            }
            .allows_start_now()
        );

        let room = ComputerRoomV1 {
            working_agents: 0,
            max_working: 4,
            configured_max_working: None,
            auto_max_working: 4,
            load_level: "normal",
            memory_level: "normal",
            computer_busy: false,
        };
        let launch_limit = QueuedStartWaitReasonV1::UsageLimit {
            provider_id: Some("claude".into()),
            account_name: None,
            resets_at_ms: Some(5_000),
            from_launch: true,
        };
        assert_eq!(
            combine_queue_wait_reason(Ok(()), &room, Some(&launch_limit), 4_000),
            Some(launch_limit.clone())
        );
        assert_eq!(
            combine_queue_wait_reason(Ok(()), &room, Some(&launch_limit), 5_000),
            None
        );

        let auto_no_room = classify_queued_start_error(
            "auto",
            None,
            None,
            "agent_spawn_no_provider_room",
            None,
            false,
            "folder_declined",
        );
        assert_eq!(
            auto_no_room,
            QueuedStartWaitReasonV1::StartBlocked {
                code: "agent_spawn_no_provider_room".into(),
                from_launch: false,
            }
        );
        assert!(!auto_no_room.is_from_launch());
        assert!(!auto_no_room.is_held_launch_failure(1_000));
    }

    #[test]
    fn caller_intent_ignores_display_names_and_inherited_permission_drift() {
        let base = QueuedStartRequestV1 {
            issue: None,
            schema_version: 1,
            start_body: json!({
                "schemaVersion": 1,
                "idempotencyKey": "k1",
                "note": "Check tests",
                "place": { "kind": "no_project" },
                "providerId": "claude",
                "permissionOverride": "require_approvals"
            }),
            permission_inherited: true,
            source: QueuedStartSourceV1::DesktopOrCli,
            title: "Check tests".into(),
            project_name: Some("Old Name".into()),
            account_name: Some("Work".into()),
            notify: None,
            no_recovery: false,
            ephemeral: false,
            memory_only: false,
            hand_off: None,
            schedule: false,
        };
        let mut retry = base.clone();
        retry.project_name = Some("Renamed Project".into());
        retry.account_name = Some("Renamed Account".into());
        retry.start_body["permissionOverride"] = json!("auto_edit");
        assert!(base.same_caller_intent(&retry));

        let mut explicit = base.clone();
        explicit.permission_inherited = false;
        let mut explicit_diff = explicit.clone();
        explicit_diff.start_body["permissionOverride"] = json!("auto_edit");
        assert!(!explicit.same_caller_intent(&explicit_diff));

        let mut changed_note = base.clone();
        changed_note.start_body["note"] = json!("Different task");
        assert!(!base.same_caller_intent(&changed_note));
    }

    #[test]
    fn restore_projection_keeps_saved_permission_or_stricter_and_never_widens() {
        use crate::{ProviderLaunchDefaultV1, ProviderLaunchPermissionModeV1};

        let claude = ProviderIdV1::new("claude").unwrap();
        let make_defaults = |mode: ProviderLaunchPermissionModeV1| {
            ProviderLaunchDefaultsV1::new(
                1,
                [(claude.clone(), ProviderLaunchDefaultV1::new(mode))].into(),
            )
            .unwrap()
        };
        let wide_defaults = make_defaults(ProviderLaunchPermissionModeV1::BypassApprovals);
        let strict_defaults = make_defaults(ProviderLaunchPermissionModeV1::RequireApprovals);

        let mut request = QueuedStartRequestV1 {
            issue: None,
            schema_version: 1,
            start_body: json!({
                "schemaVersion": 1,
                "idempotencyKey": "k-restore",
                "note": "Review PR",
                "place": { "kind": "no_project" },
                "providerId": "claude",
                "permissionOverride": "require_approvals",
                "model": "sonnet"
            }),
            permission_inherited: true,
            source: QueuedStartSourceV1::DesktopOrCli,
            title: "Review PR".into(),
            project_name: Some("Dure".into()),
            account_name: Some("Work".into()),
            notify: Some("attention".into()),
            no_recovery: true,
            ephemeral: false,
            memory_only: false,
            hand_off: None,
            schedule: false,
        };
        let record = QueuedStartRecordV1 {
            queue_id: QueueItemIdV1::new("queue-restore1").unwrap(),
            idempotency_key: "k-restore".into(),
            position: 1000,
            created_at_ms: 10,
            updated_at_ms: 20,
            request: request.clone(),
            wait_reason: None,
        };
        // Default widened to BypassApprovals: restore must keep RequireApprovals.
        let restored_against_wider = project_queued_start_restore(&record, Some(&wide_defaults));
        assert_eq!(restored_against_wider["permissionInherited"], true);
        assert_eq!(restored_against_wider["notify"], "attention");
        assert_eq!(restored_against_wider["noRecovery"], true);
        assert_eq!(restored_against_wider["ephemeral"], false);
        assert_eq!(restored_against_wider["start"]["model"], "sonnet");
        assert_eq!(
            restored_against_wider["start"]["permissionOverride"],
            "require_approvals"
        );

        // Default tightened from BypassApprovals to RequireApprovals: restore keeps stricter mode.
        let mut wide_inherited = request.clone();
        wide_inherited.start_body["permissionOverride"] = json!("bypass_approvals");
        let wide_record = QueuedStartRecordV1 {
            request: wide_inherited,
            ..record.clone()
        };
        let restored_against_stricter =
            project_queued_start_restore(&wide_record, Some(&strict_defaults));
        assert_eq!(
            restored_against_stricter["start"]["permissionOverride"],
            "require_approvals"
        );

        // Explicit permission override stays unchanged.
        request.permission_inherited = false;
        request.start_body["permissionOverride"] = json!("auto_edit");
        let explicit_record = QueuedStartRecordV1 { request, ..record };
        let detail = project_queued_start_detail(&explicit_record, 1, None, Some(&strict_defaults));
        assert_eq!(detail["restore"]["permissionInherited"], false);
        assert_eq!(
            detail["restore"]["start"]["permissionOverride"],
            "auto_edit"
        );

        // Schedule items omit restore so desktop/phone do not offer manual form recovery.
        let mut sched_req = explicit_record.request.clone();
        sched_req.schedule = true;
        let sched_record = QueuedStartRecordV1 {
            request: sched_req,
            ..explicit_record
        };
        let sched_detail =
            project_queued_start_detail(&sched_record, 1, None, Some(&strict_defaults));
        assert!(sched_detail.get("restore").is_none());
    }

    #[test]
    fn memory_only_wait_reason_ignores_load_and_working_count() {
        let load_only = ComputerRoomV1 {
            working_agents: 8,
            max_working: 4,
            configured_max_working: None,
            auto_max_working: 4,
            load_level: "critical",
            memory_level: "normal",
            computer_busy: true,
        };
        assert_eq!(
            combine_queue_wait_reason_for_item(Ok(()), &load_only, None, 1_000, true),
            None
        );
        assert!(
            combine_queue_wait_reason_for_item(Ok(()), &load_only, None, 1_000, false).is_some()
        );

        let unknown_mem = ComputerRoomV1 {
            memory_level: "unknown",
            ..load_only.clone()
        };
        assert_eq!(
            combine_queue_wait_reason_for_item(Ok(()), &unknown_mem, None, 1_000, true),
            None
        );

        let memory_short = ComputerRoomV1 {
            memory_level: "critical",
            ..load_only
        };
        assert_eq!(
            combine_queue_wait_reason_for_item(Ok(()), &memory_short, None, 1_000, true),
            Some(QueuedStartWaitReasonV1::ComputerBusy {
                working_agents: 8,
                max_working: 4,
                load_critical: false,
                memory_critical: true,
            })
        );
    }
}
