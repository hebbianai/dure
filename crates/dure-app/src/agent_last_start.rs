//! What started an Agent last, and when (#3249). The code that starts the Agent
//! says it: nothing here is worked out afterwards from other records. It is for
//! the person to read, on the computer that runs the Agent, and decides nothing.

use serde::Serialize;

use crate::{AgentIdV1, AgentRuntimeBindingAuthorityV1};

/// What started an Agent. A closed list: a store can hold a code of a newer
/// build, which reads as no answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStartCauseV1 {
    /// A request of the app, a phone or the CLI, whoever gave it there.
    Request,
    AccountRecovery,
    /// Input that waited in the queue of an Agent at rest.
    Message,
    /// A schedule, or a workflow that a schedule started.
    Schedule,
    /// Dure moved it to the build that an update installed.
    Update,
    /// Dure started it again because its process had stopped.
    UnexpectedStop,
}

impl AgentStartCauseV1 {
    pub const ALL: [Self; 6] = [
        Self::Request,
        Self::AccountRecovery,
        Self::Message,
        Self::Schedule,
        Self::Update,
        Self::UnexpectedStop,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::AccountRecovery => "account_recovery",
            Self::Message => "message",
            Self::Schedule => "schedule",
            Self::Update => "update",
            Self::UnexpectedStop => "unexpected_stop",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.as_str() == code)
    }
}

/// One start of an Agent, as its last one is kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentLastStartV1 {
    pub agent_id: AgentIdV1,
    /// The runtime it started, as [`AgentRuntimeBindingAuthorityV1::runtime_ref`]
    /// names it. The start tells about the Agent only while it is on this one.
    pub runtime_ref: String,
    pub cause: AgentStartCauseV1,
    pub started_at_ms: i64,
}

/// Names a terminal runtime as [`AgentRuntimeBindingAuthorityV1::runtime_ref`]
/// does, for the launch that has only its session yet.
pub fn native_runtime_ref(session_id: &str, terminal_epoch: &str) -> String {
    format!("native_cli:{session_id}:{terminal_epoch}")
}

impl AgentRuntimeBindingAuthorityV1 {
    /// Names the runtime: another start has another name, and a change that
    /// starts nothing keeps it.
    pub fn runtime_ref(&self) -> String {
        match self {
            Self::NativeCli { authority } => {
                native_runtime_ref(&authority.binding.session_id, &authority.terminal_epoch)
            }
            Self::StructuredProtocol { binding } => format!(
                "structured_protocol:{}:{}",
                binding.interaction_session_id.as_str(),
                binding.runtime.runtime_generation
            ),
        }
    }
}
