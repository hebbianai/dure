//! Serialized exit observations shared by discovery and session consumers.

pub use crate::provider_exit_diagnostic::ProviderExitDiagnostic;
use crate::{Exit, ProcessProof, ProviderConversationIdentityProjection, SessionFence};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderExitKind {
    Normal,
    UsageLimit,
    AuthenticationFailed,
    ProviderError,
    Signaled,
}

impl ProviderExitKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::UsageLimit => "usage_limit",
            Self::AuthenticationFailed => "authentication_failed",
            Self::ProviderError => "provider_error",
            Self::Signaled => "signaled",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionFailurePhase {
    ConversationIdentity,
    ProviderRuntime,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionFailureRetryPosture {
    Never,
}

/// One bounded, sanitized terminal failure retained by the runtime authority.
/// Terminal bytes, provider environment, and credential material never enter
/// this record; provider adapters must reduce any provider-specific detail to
/// a safe code and summary before it reaches Hmux. The one exception is the
/// provider's own exit diagnostic, which the provider redacts and Hmux bounds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionFailureCapsule {
    pub correlation_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub terminal_epoch: String,
    pub code: String,
    pub phase: SessionFailurePhase,
    pub summary: String,
    pub exit_kind: ProviderExitKind,
    pub exit_code: Option<i32>,
    pub occurred_unix_ms: u64,
    pub retry_posture: SessionFailureRetryPosture,
    /// How the program the provider ran ended, when the provider said.
    /// Older records and providers that run no other program have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_diagnostic: Option<ProviderExitDiagnostic>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExitTombstone {
    /// Last Host-accepted identity, retained even when no client observed it.
    /// Older tombstones omit it and cannot establish a conversation by inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_conversation_identity: Option<Box<ProviderConversationIdentityProjection>>,
    pub fence: SessionFence,
    pub provider_process: ProcessProof,
    pub exit: Exit,
    pub exit_kind: ProviderExitKind,
    pub created_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<SessionFailureCapsule>,
}
