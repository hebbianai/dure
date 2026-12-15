//! What this computer does with the messages its links read from remote
//! backends (#1799, slice 3c): the agents it introduced to each backend,
//! which a consent of the `introduced` scope lets that backend reach, the
//! Runs its agents started there, whose results it accepts (slice 4), and
//! what became of each entry it read, kept until the remote can no longer
//! hand that entry out again.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1, OperationIdV1};
use dure_app_protocol::valid_backend_profile_id;

/// The most agents one profile has introduced; past it the oldest
/// introduction is forgotten.
pub const CLIENT_LINK_MAX_INTRODUCTIONS_PER_PROFILE_V1: u32 = 256;

/// The most Runs one profile has recorded; past it the oldest is forgotten.
pub const CLIENT_LINK_MAX_RUNS_PER_PROFILE_V1: u32 = 256;

/// The most agents one name finds: a full page means more may share it, and
/// the name names none of them.
pub const CLIENT_LINK_MAX_AGENTS_NAMED_V1: usize = 65;

/// How long what became of an entry is kept: longer than a remote keeps an
/// entry waiting (`CLIENT_OUTBOX_ENTRY_TTL_MS_V1`, 7 days).
pub const CLIENT_LINK_DELIVERY_KEPT_MS_V1: i64 = 8 * 24 * 60 * 60 * 1000;

/// An agent of this computer introduced to the backend a profile reaches:
/// it started a Run there. This computer's CLI records it, never the remote.
/// It names the backend the profile expected then, so a profile pointed at
/// another backend later doesn't carry it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkIntroductionV1 {
    pub profile_id: String,
    pub backend_id: String,
    pub agent_id: AgentIdV1,
    pub introduced_at_ms: i64,
}

impl ClientLinkIntroductionV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        profile_id(&self.profile_id)?;
        backend_id(&self.backend_id)?;
        if self.introduced_at_ms < 0 {
            return Err(invalid("introducedAtMs", "must not be negative"));
        }
        Ok(())
    }
}

/// A Run an agent of this computer started on the backend a profile
/// reaches: its operation there, the agent that started it and the child
/// agent it runs. This computer's CLI records it once that backend started
/// the Run, never the remote. A child's result is delivered only for a Run
/// recorded here, only from its child and only to its parent, by Agent ID.
/// Withdrawing the profile's consent forgets its Runs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRunV1 {
    pub profile_id: String,
    pub backend_id: String,
    pub operation_id: OperationIdV1,
    pub parent_agent_id: AgentIdV1,
    pub child_agent_id: AgentIdV1,
    pub recorded_at_ms: i64,
}

impl ClientLinkRunV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        profile_id(&self.profile_id)?;
        backend_id(&self.backend_id)?;
        if self.recorded_at_ms < 0 {
            return Err(invalid("recordedAtMs", "must not be negative"));
        }
        Ok(())
    }
}

/// What became of an entry this computer read.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientLinkDeliveryOutcomeV1 {
    /// It is in the recipient's inbox, or queued as its input.
    Delivered,
    /// It never will be: no agent here by that name or ID, outside what the
    /// consent covers, an agent that can never receive again, or an entry
    /// this computer won't read.
    NotDelivered,
}

/// One entry this computer read, by the digest of the consent, the remote
/// outbox's epoch and the entry's ID, and what became of it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkDeliveryV1 {
    /// 32 lowercase hex digits.
    pub digest: String,
    pub profile_id: String,
    pub outcome: ClientLinkDeliveryOutcomeV1,
    pub decided_at_ms: i64,
}

impl ClientLinkDeliveryV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.digest.len() != 32
            || !self
                .digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid("digest", "must be 32 lowercase hex digits"));
        }
        profile_id(&self.profile_id)?;
        if self.decided_at_ms < 0 {
            return Err(invalid("decidedAtMs", "must not be negative"));
        }
        Ok(())
    }
}

fn backend_id(value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
    {
        return Err(invalid("backendId", "must be a backend ID"));
    }
    Ok(())
}

fn profile_id(value: &str) -> Result<(), DomainStoreErrorV1> {
    if valid_backend_profile_id(value) {
        Ok(())
    } else {
        Err(invalid("profileId", "must be a backend profile ID"))
    }
}

fn invalid(field: &'static str, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}
