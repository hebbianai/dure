//! Note-only New over the paired computer's hub. Each closed request follows
//! the hello acknowledgement, so notes never enlarge the authentication frame.
use crate::frame::{self, FrameError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

pub const CAPABILITY: &str = "agent_spawn.start.v1";
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_ANSWER_BYTES: usize = 512 * 1024;
pub const MAX_CHOICES: usize = 128;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentSpawnCapability {
    pub version: u16,
    pub capabilities: Vec<String>,
    /// Runs with no session to carry a presentation. Older phones ignore
    /// these rows and never offer to open a nonexistent terminal or chat.
    #[serde(
        default,
        deserialize_with = "frame::readable_entries",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub failed_starts: Vec<FailedStart>,
}
impl AgentSpawnCapability {
    pub fn served() -> Self {
        Self {
            version: 1,
            capabilities: vec![CAPABILITY.into()],
            failed_starts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FailedStart {
    pub agent_id: String,
    pub name: String,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(deserialize_with = "failure_time")]
    pub start_failed_at_ms: u64,
    pub stage: StartStage,
    #[serde(
        default,
        deserialize_with = "known_reason",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<StartReason>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartStage {
    Worktree,
    RuntimeLaunch,
    StructuredLaunch,
}

/// Only codes the desktop can word without evidence from the Run.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    AgentRuntimeWorkspaceUnavailable,
    AgentSpawnNativeBindingFailed,
    AgentSpawnRuntimeSelectionFailed,
    ManagedProviderCredentialUnavailable,
    ManagedProviderCredentialStale,
    CodexAppServerCredentialUnavailable,
    CodexAppServerCredentialStale,
    ClaudeConversationCredentialUnavailable,
    ClaudeConversationCredentialStale,
    WorkspaceGitTimeout,
    WorkspaceProjectRootInvalid,
    WorkspaceRepositoryUnavailable,
    WorkspaceBranchAlreadyCheckedOut,
    WorktreeGitFailed,
}

fn known_reason<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<StartReason>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

fn failure_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    crate::catalog::settled_message_time(d)?
        .ok_or_else(|| serde::de::Error::custom("invalid failure time"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Offer,
    Start,
    Status,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    NoProject,
    Project {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Folder {
        path: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutionProfile {
    ProviderDefault,
    CredentialReference {
        reference_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_generation: Option<String>,
    },
}

/// An identity, never a token or a caller-supplied session claim.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParentIdentity {
    pub agent_id: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    RequireApprovals,
    AutoEdit,
    BypassApprovals,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub note: String,
    pub place: Place,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_profile: Option<ExecutionProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_override: Option<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_claim: Option<ParentIdentity>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Status {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub include_start: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Offer {
    pub schema_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_profile: Option<ExecutionProfile>,
}

/// Run's refusal is carried intact, including its retry disposition.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Failure {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    pub disposition: String,
}
impl Failure {
    pub fn terminal(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            disposition: "terminal".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Answer {
    pub hub_agent_spawn_version: u16,
    #[serde(flatten)]
    pub outcome: Outcome,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Result(Value),
    Error(Failure),
}
impl Answer {
    pub fn result(value: Value) -> Self {
        Self {
            hub_agent_spawn_version: 1,
            outcome: Outcome::Result(value),
        }
    }
    pub fn failed(error: Failure) -> Self {
        Self {
            hub_agent_spawn_version: 1,
            outcome: Outcome::Error(error),
        }
    }
}

pub fn read_request(reader: &mut impl Read, ask: Ask) -> Result<Value, FrameError> {
    let value: Value = frame::read(reader, MAX_REQUEST_BYTES)?;
    validate_request(value, ask)
}
pub fn validate_request(value: Value, ask: Ask) -> Result<Value, FrameError> {
    let invalid = || FrameError::Malformed("Invalid agent start request");
    let checked = match ask {
        Ask::Start => serde_json::from_value::<Start>(value)
            .map(|v| (v.schema_version == 1, serde_json::to_value(v))),
        Ask::Status => serde_json::from_value::<Status>(value).map(|v| {
            (
                v.schema_version == 1 && v.include_start,
                serde_json::to_value(v),
            )
        }),
        Ask::Offer => serde_json::from_value::<Offer>(value)
            .map(|v| (v.schema_version == 1, serde_json::to_value(v))),
    }
    .map_err(|_| invalid())?;
    if !checked.0 {
        return Err(invalid());
    }
    checked.1.map_err(|_| invalid())
}
pub fn encode_request(value: &Value, ask: Ask) -> Result<Vec<u8>, FrameError> {
    frame::encode(&validate_request(value.clone(), ask)?, MAX_REQUEST_BYTES)
}
pub fn encode_answer(answer: &Answer) -> Result<Vec<u8>, FrameError> {
    frame::encode(answer, MAX_ANSWER_BYTES)
}
pub fn read_answer(reader: &mut impl Read) -> Result<Answer, crate::versioned::DocumentError> {
    crate::versioned::Document {
        name: "agent start answer",
        field: "hub_agent_spawn_version",
        version: 1,
        unreadable: "Invalid agent start answer",
    }
    .read(reader, MAX_ANSWER_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn requests_are_closed_and_bounded_after_the_greeting() {
        let start = json!({"schemaVersion":1,"idempotencyKey":"same-key","note":"hello","place":{"kind":"no_project"}});
        let frame = encode_request(&start, Ask::Start).unwrap();
        assert_eq!(
            read_request(&mut frame.as_slice(), Ask::Start).unwrap(),
            start
        );
        for extra in [
            json!({"attachments":["private"]}),
            json!({"parentClaim":{"agentId":"lead","token":"secret"}}),
        ] {
            let mut bad = start.clone();
            bad.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(encode_request(&bad, Ask::Start).is_err());
        }
        let mut large = start;
        large["note"] = json!("x".repeat(MAX_REQUEST_BYTES));
        assert!(encode_request(&large, Ask::Start).is_err());
        assert!(
            read_request(
                &mut ((MAX_REQUEST_BYTES + 1) as u32).to_be_bytes().as_slice(),
                Ask::Start
            )
            .is_err()
        );
        assert!(
            encode_request(
                &json!({"schemaVersion":1,"idempotencyKey":"key","observeConversation":true}),
                Ask::Status
            )
            .is_err()
        );
    }
    #[test]
    fn run_refusals_and_receipts_cross_without_rewriting() {
        let answer = Answer::failed(Failure {
            code: "agent_spawn_provider_preflight_failed".into(),
            message: "Account at its limit".into(),
            details: Some(json!({"reasonCode":"usage_limit"})),
            disposition: "retry_same".into(),
        });
        assert_eq!(
            read_answer(&mut encode_answer(&answer).unwrap().as_slice()).unwrap(),
            answer
        );
        let too_large = Answer::result(json!("x".repeat(MAX_ANSWER_BYTES)));
        assert!(encode_answer(&too_large).is_err());
    }
}
