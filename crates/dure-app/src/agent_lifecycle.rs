//! Durable per-Agent lifecycle configuration (`persistent` vs `ephemeral`).
//!
//! Persistent Agents stay registered until a person removes them. Ephemeral
//! Agents (`dure run --ephemeral` or `dure runs lifecycle <agent> ephemeral`)
//! opt into automatic backend cleanup after all observed pull requests for the
//! Agent have merged and a grace period has elapsed, while preserving
//! workspaces, worktrees, and conversation history.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1, DomainStoreFuture};

/// Backend capability advertising per-Agent lifecycle storage and operations.
pub const AGENT_LIFECYCLE_CAPABILITY_V1: &str = "agent_lifecycle.v1";

/// Wire schema version for `agent_lifecycle.get` and `agent_lifecycle.put`.
pub const AGENT_LIFECYCLE_SCHEMA_VERSION_V1: u16 = 1;

/// Default grace period after the latest observed PR merge before an ephemeral
/// Agent becomes eligible for automatic removal (30 minutes).
pub const DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS: u64 = 30 * 60 * 1_000;

/// Upper bound on a configured auto-remove grace period (30 days).
pub const MAX_AUTO_REMOVE_AFTER_MERGE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentLifecycleModeV1 {
    #[default]
    Persistent,
    Ephemeral,
}

impl AgentLifecycleModeV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Persistent => "persistent",
            Self::Ephemeral => "ephemeral",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "persistent" => Some(Self::Persistent),
            "ephemeral" => Some(Self::Ephemeral),
            _ => None,
        }
    }
}

/// Stored lifecycle choice for one Agent.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentLifecycleV1 {
    pub mode: AgentLifecycleModeV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_remove_after_merge_ms: Option<u64>,
    pub updated_at_ms: i64,
}

impl AgentLifecycleV1 {
    /// Effective grace window in milliseconds after PR merge for ephemeral
    /// Agents, or `None` when persistent.
    #[must_use]
    pub const fn effective_auto_remove_after_merge_ms(&self) -> Option<u64> {
        match self.mode {
            AgentLifecycleModeV1::Persistent => None,
            AgentLifecycleModeV1::Ephemeral => Some(match self.auto_remove_after_merge_ms {
                Some(ms) => ms,
                None => DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS,
            }),
        }
    }
}

/// One Agent's stored lifecycle record, returned when scanning ephemeral
/// candidates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentLifecycleRecordV1 {
    pub agent_id: AgentIdV1,
    pub lifecycle: AgentLifecycleV1,
}

/// Durable store port for per-Agent lifecycle records.
pub trait AgentLifecycleStore: Send + Sync {
    fn agent_lifecycle<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentLifecycleV1>>;

    fn put_agent_lifecycle<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        mode: AgentLifecycleModeV1,
        auto_remove_after_merge_ms: Option<u64>,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentLifecycleV1>;

    fn list_ephemeral_agent_lifecycles(&self)
    -> DomainStoreFuture<'_, Vec<AgentLifecycleRecordV1>>;

    fn agent_lifecycles_for_agents<'a>(
        &'a self,
        agent_ids: &'a [AgentIdV1],
    ) -> DomainStoreFuture<'a, BTreeMap<AgentIdV1, AgentLifecycleV1>>;
}

/// Validates an optional auto-remove grace window for the given lifecycle mode.
pub fn validate_auto_remove_after_merge_ms(
    mode: AgentLifecycleModeV1,
    auto_remove_after_merge_ms: Option<u64>,
) -> Result<Option<u64>, DomainStoreErrorV1> {
    match (mode, auto_remove_after_merge_ms) {
        (AgentLifecycleModeV1::Persistent, Some(_)) => Err(DomainStoreErrorV1::InvalidRecord {
            field: "autoRemoveAfterMergeMs",
            reason: "cannot be set for persistent agents".into(),
        }),
        (AgentLifecycleModeV1::Persistent, None) => Ok(None),
        (AgentLifecycleModeV1::Ephemeral, None) => Ok(None),
        (AgentLifecycleModeV1::Ephemeral, Some(ms)) if ms > MAX_AUTO_REMOVE_AFTER_MERGE_MS => {
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "autoRemoveAfterMergeMs",
                reason: "exceeds maximum allowed duration".into(),
            })
        }
        (AgentLifecycleModeV1::Ephemeral, Some(ms)) => Ok(Some(ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_grace_window_defaults_for_ephemeral_and_is_none_for_persistent() {
        let persistent = AgentLifecycleV1 {
            mode: AgentLifecycleModeV1::Persistent,
            auto_remove_after_merge_ms: None,
            updated_at_ms: 100,
        };
        assert_eq!(persistent.effective_auto_remove_after_merge_ms(), None);

        let default_ephemeral = AgentLifecycleV1 {
            mode: AgentLifecycleModeV1::Ephemeral,
            auto_remove_after_merge_ms: None,
            updated_at_ms: 100,
        };
        assert_eq!(
            default_ephemeral.effective_auto_remove_after_merge_ms(),
            Some(DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS)
        );

        let custom_ephemeral = AgentLifecycleV1 {
            mode: AgentLifecycleModeV1::Ephemeral,
            auto_remove_after_merge_ms: Some(0),
            updated_at_ms: 100,
        };
        assert_eq!(
            custom_ephemeral.effective_auto_remove_after_merge_ms(),
            Some(0)
        );
    }

    #[test]
    fn validates_grace_window_against_mode_and_upper_bound() {
        assert_eq!(
            validate_auto_remove_after_merge_ms(AgentLifecycleModeV1::Persistent, None).unwrap(),
            None
        );
        assert!(
            validate_auto_remove_after_merge_ms(AgentLifecycleModeV1::Persistent, Some(1_000))
                .is_err()
        );
        assert_eq!(
            validate_auto_remove_after_merge_ms(
                AgentLifecycleModeV1::Ephemeral,
                Some(MAX_AUTO_REMOVE_AFTER_MERGE_MS)
            )
            .unwrap(),
            Some(MAX_AUTO_REMOVE_AFTER_MERGE_MS)
        );
        assert!(
            validate_auto_remove_after_merge_ms(
                AgentLifecycleModeV1::Ephemeral,
                Some(MAX_AUTO_REMOVE_AFTER_MERGE_MS + 1)
            )
            .is_err()
        );
    }
}
