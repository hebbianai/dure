use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

pub const AGENT_START_QUEUE_SCHEMA_VERSION_V1: u16 = 1;
pub const MAX_QUEUED_AGENT_STARTS: usize = 128;
pub const MAX_WORKING_AGENTS_LIMIT: u32 = 32;

const MAX_QUEUE_ID_BYTES: usize = 160;
const MAX_TITLE_BYTES: usize = 256;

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
    },
    UsageLimit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
    },
    SignInRequired {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
    },
    AccountRemoved {
        provider_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_name: Option<String>,
    },
    PermissionRemoved {
        provider_id: String,
    },
    ModelUnavailable {
        provider_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    FolderUnavailable {
        #[serde(default, skip_serializing_if = "is_false")]
        trust_required: bool,
    },
    StartBlocked {
        code: String,
    },
    #[serde(other)]
    Unknown,
}

impl QueuedStartWaitReasonV1 {
    /// Start now is allowed when the item waits only for room on this computer.
    #[must_use]
    pub fn allows_start_now(&self) -> bool {
        matches!(self, Self::ComputerBusy { .. })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedStartRequestV1 {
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
}
