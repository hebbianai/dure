//! First-class durable commitments ledger (`commitments.v1`).
//!
//! Agents and people record dated promises to each other or to the owner,
//! keyed by durable agent identity so commitments survive compaction,
//! restarts, handovers, provider moves, and account switches.

use dure_app_protocol::validate_domain_id;
use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const COMMITMENT_SCHEMA_VERSION_V1: u16 = 1;
pub const COMMITMENT_CAPABILITY_V1: &str = "commitments.v1";
/// Maximum commitments returned in one list response; `complete` is false when more exist.
pub const MAX_COMMITMENTS_LISTED_V1: usize = 256;
/// Maximum open commitments allowed for a single owning agent at one time.
pub const MAX_OPEN_COMMITMENTS_PER_AGENT_V1: usize = 256;
pub const MAX_COMMITMENT_TEXT_BYTES_V1: usize = 2048;
/// Largest timestamp representable by JavaScript `Date` (year 275760), keeping
/// wire timestamps safe for CLI and web clients.
pub const MAX_COMMITMENT_DUE_AT_MS_V1: i64 = 8_640_000_000_000_000;

const MAX_PARTY_BYTES: usize = 160;
const MAX_NOTE_BYTES: usize = 1024;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 160;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentPartyKindV1 {
    Person,
    Agent,
}

impl CommitmentPartyKindV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, DomainStoreErrorV1> {
        match value {
            "person" => Ok(Self::Person),
            "agent" => Ok(Self::Agent),
            _ => Err(invalid("counterpartKind", "must be person or agent")),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentStatusV1 {
    Open,
    Done,
    Cancelled,
}

impl CommitmentStatusV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, DomainStoreErrorV1> {
        match value {
            "open" => Ok(Self::Open),
            "done" => Ok(Self::Done),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(invalid("status", "must be open, done or cancelled")),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentWakeOutcomeV1 {
    Sent,
    AgentGone,
}

impl CommitmentWakeOutcomeV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::AgentGone => "agent_gone",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, DomainStoreErrorV1> {
        match value {
            "sent" => Ok(Self::Sent),
            "agent_gone" => Ok(Self::AgentGone),
            _ => Err(invalid("wakeOutcome", "must be sent or agent_gone")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitmentRecordV1 {
    pub schema_version: u16,
    pub commitment_id: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_agent_id: Option<AgentIdV1>,
    pub counterpart: String,
    pub counterpart_kind: CommitmentPartyKindV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_agent_id: Option<AgentIdV1>,
    pub text: String,
    pub due_at_ms: i64,
    pub status: CommitmentStatusV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woken_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woken_for_due_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_outcome: Option<CommitmentWakeOutcomeV1>,
}

/// Validated input for creating a commitment in the store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewCommitmentV1 {
    pub commitment_id: String,
    pub owner: String,
    pub owner_agent_id: Option<AgentIdV1>,
    pub counterpart: String,
    pub counterpart_kind: CommitmentPartyKindV1,
    pub counterpart_agent_id: Option<AgentIdV1>,
    pub text: String,
    pub due_at_ms: i64,
    pub idempotency_key: Option<String>,
}

impl NewCommitmentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_commitment_id(&self.commitment_id)?;
        validate_party("owner", &self.owner)?;
        validate_party("counterpart", &self.counterpart)?;
        validate_text("text", &self.text, MAX_COMMITMENT_TEXT_BYTES_V1)?;
        validate_due_at_ms(self.due_at_ms)?;
        if let Some(key) = self.idempotency_key.as_deref() {
            validate_idempotency_key(key)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitmentAddOutcomeV1 {
    pub commitment: CommitmentRecordV1,
    pub created: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitmentMutationOutcomeV1 {
    pub commitment: CommitmentRecordV1,
    pub changed: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommitmentListFilterV1 {
    pub status: Option<CommitmentStatusV1>,
    pub owner: Option<String>,
    pub owner_agent_id: Option<AgentIdV1>,
    pub counterpart: Option<String>,
    pub counterpart_agent_id: Option<AgentIdV1>,
    pub involving_agent_id: Option<AgentIdV1>,
}

pub fn validate_commitment_id(value: &str) -> Result<(), DomainStoreErrorV1> {
    validate_domain_id(value)
        .map_err(|_| invalid("commitmentId", "must be a valid durable identifier"))
}

/// Normalizes CRLF and lone CR line endings to LF before validation and storage.
#[must_use]
pub fn normalize_commitment_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn validate_due_at_ms(due_at_ms: i64) -> Result<(), DomainStoreErrorV1> {
    if !(0..=MAX_COMMITMENT_DUE_AT_MS_V1).contains(&due_at_ms) {
        return Err(invalid(
            "dueAtMs",
            "must be a valid non-negative Unix timestamp",
        ));
    }
    Ok(())
}

pub fn validate_party(field: &'static str, value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.trim().is_empty() {
        return Err(invalid(field, "must not be empty"));
    }
    if value.trim() != value {
        return Err(invalid(field, "must not start or end with whitespace"));
    }
    if value.len() > MAX_PARTY_BYTES {
        return Err(invalid(field, "exceeds maximum length"));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(
            field,
            "must be a single line without control characters",
        ));
    }
    Ok(())
}

pub fn validate_text(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), DomainStoreErrorV1> {
    if value.trim().is_empty() {
        return Err(invalid(field, "must not be empty"));
    }
    if value.trim() != value {
        return Err(invalid(field, "must not start or end with whitespace"));
    }
    if value.len() > max_bytes {
        return Err(invalid(field, "exceeds maximum length"));
    }
    if value
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        return Err(invalid(field, "must not contain control characters"));
    }
    Ok(())
}

pub fn validate_optional_note(value: Option<&str>) -> Result<(), DomainStoreErrorV1> {
    if let Some(note) = value {
        validate_text("note", note, MAX_NOTE_BYTES)?;
    }
    Ok(())
}

pub fn validate_idempotency_key(value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.is_empty() {
        return Err(invalid("idempotencyKey", "must not be empty"));
    }
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(invalid("idempotencyKey", "exceeds maximum length"));
    }
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(invalid(
            "idempotencyKey",
            "must not contain whitespace or control characters",
        ));
    }
    Ok(())
}

fn invalid(field: &'static str, reason: &'static str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NewCommitmentV1 {
        NewCommitmentV1 {
            commitment_id: "owe-0123456789".into(),
            owner: "scout".into(),
            owner_agent_id: Some(AgentIdV1::new("agent-1").unwrap()),
            counterpart: "person".into(),
            counterpart_kind: CommitmentPartyKindV1::Person,
            counterpart_agent_id: None,
            text: "Report test results".into(),
            due_at_ms: 1_800_000_000_000,
            idempotency_key: Some("key-1".into()),
        }
    }

    #[test]
    fn validates_new_commitment_fields() {
        assert!(sample().validate().is_ok());

        let mut bad = sample();
        bad.owner = " scout ".into();
        assert!(bad.validate().is_err());

        let mut bad = sample();
        bad.counterpart = "line1\nline2".into();
        assert!(bad.validate().is_err());

        let mut bad = sample();
        bad.text = "   ".into();
        assert!(bad.validate().is_err());

        let mut bad = sample();
        bad.due_at_ms = -1;
        assert!(bad.validate().is_err());

        let mut bad = sample();
        bad.due_at_ms = MAX_COMMITMENT_DUE_AT_MS_V1 + 1;
        assert!(bad.validate().is_err());

        let mut bad = sample();
        bad.idempotency_key = Some("has space".into());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn allows_multiline_text_and_notes_without_control_chars() {
        let mut entry = sample();
        entry.text = "First line\nSecond line".into();
        assert!(entry.validate().is_ok());
        assert!(validate_optional_note(Some("Done\nSee PR #123")).is_ok());
        assert!(validate_optional_note(Some("Bad\u{0000}note")).is_err());
    }
}
