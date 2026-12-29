//! Note-only New over the paired computer's hub. Each closed request follows
//! the hello acknowledgement, so notes never enlarge the authentication frame.
use crate::frame::{self, FrameError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

pub const CAPABILITY: &str = "agent_spawn.start.v1";
pub const QUEUE_CAPABILITY: &str = "agent_spawn.queue.v1";
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_ANSWER_BYTES: usize = 512 * 1024;
pub const MAX_CHOICES: usize = 128;
const MAX_QUEUE_TOKEN_BYTES: usize = 160;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentSpawnCapability {
    pub version: u16,
    pub capabilities: Vec<String>,
}
impl AgentSpawnCapability {
    pub fn served() -> Self {
        Self::served_with_queue(false)
    }
    pub fn served_with_queue(queue: bool) -> Self {
        let mut capabilities = vec![CAPABILITY.into()];
        if queue {
            capabilities.push(QUEUE_CAPABILITY.into());
        }
        Self {
            version: 1,
            capabilities,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Offer,
    Start,
    Status,
    QueueList,
    QueueGet,
    QueueStartNow,
    QueueReorder,
    QueueRemove,
    QueueUndo,
}

impl Ask {
    pub const fn is_write(self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::QueueStartNow
                | Self::QueueReorder
                | Self::QueueRemove
                | Self::QueueUndo
        )
    }

    pub const fn is_queue(self) -> bool {
        matches!(
            self,
            Self::QueueList
                | Self::QueueGet
                | Self::QueueStartNow
                | Self::QueueReorder
                | Self::QueueRemove
                | Self::QueueUndo
        )
    }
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
    /// The phone names the cloud before Send and says where the task went, so
    /// the start may follow the person's choice for the project (#4429). Sent
    /// only for a project in the offer's `cloudProjects`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_if_chosen: Option<bool>,
    /// The key of the start that the cloud refused, whose task this one takes.
    /// Sent only after an answer with `cloudRefused`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead_of: Option<String>,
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueList {
    pub schema_version: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueItemId {
    pub schema_version: u16,
    pub queue_id: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueReorderDirection {
    Up,
    First,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReorder {
    pub schema_version: u16,
    pub queue_id: String,
    #[serde(rename = "move")]
    pub direction: QueueReorderDirection,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueUndo {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub undo_token: String,
}

fn valid_queue_token(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_QUEUE_TOKEN_BYTES
        && !value.chars().any(char::is_control)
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
        Ask::QueueList => serde_json::from_value::<QueueList>(value)
            .map(|v| (v.schema_version == 1, serde_json::to_value(v))),
        Ask::QueueGet | Ask::QueueStartNow | Ask::QueueRemove => {
            serde_json::from_value::<QueueItemId>(value).map(|v| {
                (
                    v.schema_version == 1 && valid_queue_token(&v.queue_id),
                    serde_json::to_value(v),
                )
            })
        }
        Ask::QueueReorder => serde_json::from_value::<QueueReorder>(value).map(|v| {
            (
                v.schema_version == 1 && valid_queue_token(&v.queue_id),
                serde_json::to_value(v),
            )
        }),
        Ask::QueueUndo => serde_json::from_value::<QueueUndo>(value).map(|v| {
            (
                v.schema_version == 1
                    && valid_queue_token(&v.idempotency_key)
                    && valid_queue_token(&v.undo_token),
                serde_json::to_value(v),
            )
        }),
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
    #[test]
    fn queue_requests_are_closed_and_bounded_and_capability_is_additive() {
        assert_eq!(
            AgentSpawnCapability::served().capabilities,
            vec![CAPABILITY]
        );
        assert_eq!(
            AgentSpawnCapability::served_with_queue(true).capabilities,
            vec![CAPABILITY, QUEUE_CAPABILITY]
        );
        assert!(Ask::QueueStartNow.is_write());
        assert!(Ask::QueueReorder.is_write());
        assert!(Ask::QueueRemove.is_write());
        assert!(Ask::QueueUndo.is_write());
        assert!(!Ask::QueueList.is_write());
        assert!(!Ask::QueueGet.is_write());

        let list = json!({"schemaVersion":1});
        assert_eq!(
            read_request(
                &mut encode_request(&list, Ask::QueueList).unwrap().as_slice(),
                Ask::QueueList
            )
            .unwrap(),
            list
        );
        assert!(encode_request(&json!({"schemaVersion":1,"extra":true}), Ask::QueueList).is_err());

        let item = json!({"schemaVersion":1,"queueId":"queue-abc123"});
        for ask in [Ask::QueueGet, Ask::QueueStartNow, Ask::QueueRemove] {
            let framed = encode_request(&item, ask).unwrap();
            assert_eq!(read_request(&mut framed.as_slice(), ask).unwrap(), item);
            assert!(encode_request(&json!({"schemaVersion":1,"queueId":""}), ask).is_err());
            assert!(
                encode_request(
                    &json!({"schemaVersion":1,"queueId":"queue-1","extra":1}),
                    ask
                )
                .is_err()
            );
        }

        let reorder = json!({"schemaVersion":1,"queueId":"queue-abc123","move":"first"});
        assert_eq!(
            read_request(
                &mut encode_request(&reorder, Ask::QueueReorder)
                    .unwrap()
                    .as_slice(),
                Ask::QueueReorder
            )
            .unwrap(),
            reorder
        );
        assert!(
            encode_request(
                &json!({"schemaVersion":1,"queueId":"queue-abc123","move":"down"}),
                Ask::QueueReorder
            )
            .is_err()
        );

        let undo =
            json!({"schemaVersion":1,"idempotencyKey":"undo-press-1","undoToken":"undo-tok"});
        assert_eq!(
            read_request(
                &mut encode_request(&undo, Ask::QueueUndo).unwrap().as_slice(),
                Ask::QueueUndo
            )
            .unwrap(),
            undo
        );
        assert!(
            encode_request(
                &json!({"schemaVersion":1,"idempotencyKey":"k","undoToken":"t","start":{}}),
                Ask::QueueUndo
            )
            .is_err()
        );
        assert!(
            encode_request(
                &json!({"schemaVersion":1,"idempotencyKey":"k","undoToken":"   "}),
                Ask::QueueUndo
            )
            .is_err()
        );
    }
}
