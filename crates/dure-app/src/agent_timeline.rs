//! Provider-neutral durable structured-agent timeline contracts.
//!
//! Provider adapters normalize their private streams into these mutations. The
//! store is the only canonical sequencer; provider replay cursors and live text
//! heads are recovery inputs, never competing transcript authorities.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::domain_store::{validate_domain_id, validate_token};
use crate::{
    AgentIdV1, AgentInputOriginV1, DomainIdErrorV1, DomainStoreErrorV1, DomainStoreFuture,
    ProviderIdV1,
};

pub const AGENT_TIMELINE_SCHEMA_VERSION_V1: u16 = 1;
pub const MAX_AGENT_TIMELINE_PAGE_ITEMS_V1: usize = 128;
pub const MAX_AGENT_TIMELINE_EVENT_MUTATIONS_V1: usize = 64;
pub const MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1: usize = 64;
pub const MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1: usize = 512;
pub const MAX_AGENT_TIMELINE_TEXT_BYTES_V1: usize = 256 * 1024;
pub const MAX_AGENT_TIMELINE_JSON_BYTES_V1: usize = 128 * 1024;
pub const MAX_AGENT_PENDING_REQUESTS_V1: usize = 32;
pub const MAX_AGENT_HISTORY_ITEMS_V1: usize = 2_048;
/// The history boundary reason that opens a provider history at the
/// provider's compaction. The provider resumes from its summary, which stands
/// in for the transcript records before the boundary, so the history it opens
/// is complete; those records stay readable in the provider's transcript.
pub const PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1: &str = "provider_conversation_compacted";
/// The history boundary reason that opens the newest window of a longer
/// provider history at its place in the provider's transcript:
/// `droppedThroughProviderSequence` is where the window starts, which a
/// transcript reader pages the older history before: a byte offset in a
/// transcript file.
pub const PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1: &str = "provider_transcript_window";
/// The history boundary reason that opens the newest window of a longer
/// provider history at no known place in the provider's transcript: older
/// history precedes it, at least `droppedThroughProviderSequence` messages or
/// turns of it. It also marks where a continued timeline skips provider
/// history that falls between the rows it already held and the newest window,
/// when the skipped history has no known place in the transcript.
pub const PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1: &str = "provider_history_truncated";
/// The history boundary reason that marks provider history a continued
/// timeline skips, at its place in the provider's transcript: between the rows
/// the timeline held, whose records end at `requestedAfterProviderSequence`,
/// and the history it continues with, whose records start at
/// `droppedThroughProviderSequence`. A transcript reader pages the records
/// between the two offsets.
pub const PROVIDER_TRANSCRIPT_GAP_HISTORY_BOUNDARY_V1: &str = "provider_transcript_gap";

macro_rules! timeline_id {
    ($name:ident) => {
        #[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, DomainIdErrorV1> {
                let value = value.into();
                validate_domain_id(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Self::new(value).map_err(serde::de::Error::custom)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

timeline_id!(AgentInteractionSessionIdV1);
timeline_id!(AgentTimelineEpochV1);
timeline_id!(AgentTimelineItemIdV1);
timeline_id!(AgentTimelineStreamIdV1);
timeline_id!(AgentTurnIdV1);
timeline_id!(AgentClientMessageIdV1);
timeline_id!(AgentProviderMessageIdV1);
timeline_id!(AgentInteractionRequestIdV1);

/// Provider-neutral process interaction shape. Execution location and
/// credential selection are independent facts and must not be encoded here.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentInteractionProfileV1 {
    NativeCli,
    StructuredProtocol,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentExecutionProfileV1 {
    ProviderDefault,
    CredentialReference {
        reference_id: String,
        credential_generation: Option<String>,
    },
}

impl AgentExecutionProfileV1 {
    /// The Dure account the profile names, whatever generation its login has.
    /// `None` is the provider's own default login.
    pub fn reference_id(&self) -> Option<&str> {
        match self {
            Self::ProviderDefault => None,
            Self::CredentialReference { reference_id, .. } => Some(reference_id),
        }
    }

    /// The account ID, when the profile names it alone: which generation of
    /// its login the runtime has is not recorded.
    #[must_use]
    pub fn unclaimed_reference_id(&self) -> Option<&str> {
        match self {
            Self::CredentialReference {
                reference_id,
                credential_generation: None,
            } => Some(reference_id),
            _ => None,
        }
    }

    /// The profile with the generation `generation_of` gives its account ID,
    /// when it names the ID alone.
    #[must_use]
    pub fn claiming(&self, generation_of: impl FnOnce(&str) -> Option<String>) -> Self {
        match self.unclaimed_reference_id() {
            Some(reference_id) => Self::CredentialReference {
                reference_id: reference_id.into(),
                credential_generation: generation_of(reference_id),
            },
            None => self.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        match self {
            Self::ProviderDefault => Ok(()),
            Self::CredentialReference {
                reference_id,
                credential_generation,
            } => {
                validate_token("executionProfile.referenceId", reference_id)?;
                if let Some(generation) = credential_generation {
                    validate_token("executionProfile.credentialGeneration", generation)?;
                }
                Ok(())
            }
        }
    }
}

/// Exact provider-runtime fence. `provider_epoch` is provider-neutral; Claude
/// maps its private Query epoch here while another adapter may use a channel or
/// process epoch with equivalent stale-callback semantics.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProviderRuntimeFenceV1 {
    pub runtime_generation: String,
    pub provider_epoch: String,
}

impl AgentProviderRuntimeFenceV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_token("runtimeGeneration", &self.runtime_generation)?;
        validate_token("providerEpoch", &self.provider_epoch)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInteractionBindingV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    pub execution_profile: AgentExecutionProfileV1,
    pub provider_conversation_ref: Option<String>,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub timeline_epoch: AgentTimelineEpochV1,
    pub binding_revision: i64,
    pub history_complete: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl AgentInteractionBindingV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.execution_profile.validate()?;
        if let Some(reference) = &self.provider_conversation_ref {
            validate_token("providerConversationRef", reference)?;
        }
        self.runtime.validate()?;
        positive("bindingRevision", self.binding_revision)?;
        timestamp("createdAtMs", self.created_at_ms)?;
        timestamp("updatedAtMs", self.updated_at_ms)?;
        if self.updated_at_ms < self.created_at_ms {
            return invalid("updatedAtMs", "must not precede createdAtMs");
        }
        Ok(())
    }

    /// Whether two binding snapshots authorize commands against the same
    /// provider runtime. The provider conversation reference and revision may
    /// advance after the runtime commits its initialization event; credential,
    /// provider, agent, timeline, and runtime fences may not. A known provider
    /// reference also cannot change to a different known reference.
    #[must_use]
    pub fn same_runtime_authority(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.interaction_session_id == other.interaction_session_id
            && self.agent_id == other.agent_id
            && self.provider_id == other.provider_id
            && self.execution_profile == other.execution_profile
            && (self.provider_conversation_ref.is_none()
                || other.provider_conversation_ref.is_none()
                || self.provider_conversation_ref == other.provider_conversation_ref)
            && self.runtime == other.runtime
            && self.timeline_epoch == other.timeline_epoch
            && self.created_at_ms == other.created_at_ms
    }

    /// Whether two snapshots identify the same exact provider-history seed.
    /// History completion and observation time may advance after commit; the
    /// provider conversation and binding revision may not.
    #[must_use]
    pub fn same_history_authority(&self, other: &Self) -> bool {
        self.same_runtime_authority(other)
            && self.provider_conversation_ref == other.provider_conversation_ref
            && self.binding_revision == other.binding_revision
    }

    /// Whether a runtime that resumes `conversation` may continue this
    /// binding's timeline. A binding continues one provider conversation; a
    /// runtime without one (`None`) continues the binding's own.
    #[must_use]
    pub fn continues_provider_conversation(&self, conversation: Option<&str>) -> bool {
        conversation.is_none_or(|conversation| {
            self.provider_conversation_ref.as_deref() == Some(conversation)
        })
    }

    /// The timeline epoch a replacement of this binding's runtime writes to
    /// when its `target` runtime resumes `conversation`. A timeline holds the
    /// person's conversation with the Agent: a replacement that continues the
    /// provider conversation keeps the epoch, and so does one that starts a
    /// new provider conversation (`None`), as a move to another provider
    /// does (#2857), whose rows follow the earlier provider's. One that
    /// resumes another existing conversation, as a Chat move after Claude's
    /// `/clear` in the Terminal does, opens a new, empty epoch named by its
    /// target runtime. That conversation's history then seeds the new epoch
    /// as on a first move into Chat, and the earlier rows stay under their
    /// own epoch.
    pub fn replacement_timeline_epoch(
        &self,
        conversation: Option<&str>,
        target: &AgentProviderRuntimeFenceV1,
    ) -> Result<AgentTimelineEpochV1, DomainStoreErrorV1> {
        let conversation = match conversation {
            Some(conversation) if !self.continues_provider_conversation(Some(conversation)) => {
                conversation
            }
            _ => return Ok(self.timeline_epoch.clone()),
        };
        self.new_timeline_epoch(target, conversation)
    }

    /// A fresh Chat has no provider conversation ID yet. Its new runtime
    /// still identifies its empty timeline across a replay.
    pub fn new_timeline_epoch(
        &self,
        target: &AgentProviderRuntimeFenceV1,
        conversation: &str,
    ) -> Result<AgentTimelineEpochV1, DomainStoreErrorV1> {
        let mut digest = Sha256::new();
        for field in [
            "agent-timeline-conversation-epoch/v1",
            self.interaction_session_id.as_str(),
            &target.runtime_generation,
            &target.provider_epoch,
            conversation,
        ] {
            digest.update(field.len().to_be_bytes());
            digest.update(field.as_bytes());
        }
        let digest = format!("{:x}", digest.finalize());
        AgentTimelineEpochV1::new(format!("timeline-{}", &digest[..32]))
            .or_else(|_| invalid("timelineEpoch", "derived epoch is not a domain identifier"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeReplacementV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub expected_binding_revision: i64,
    pub source: AgentProviderRuntimeFenceV1,
    pub source_execution_profile: AgentExecutionProfileV1,
    pub target: AgentProviderRuntimeFenceV1,
    pub target_execution_profile: AgentExecutionProfileV1,
    pub provider_conversation_ref: Option<String>,
    /// Present when the target runtime runs another provider (#2857): the
    /// binding then names it, starts a new provider conversation with no
    /// history of its own to seed, and keeps the timeline epoch. Only the
    /// Agent's own provider resumes one: where an Agent goes back from an
    /// unsettled move, and where one that moved in a terminal opens as a Chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_provider_id: Option<ProviderIdV1>,
    pub replaced_at_ms: i64,
}

impl AgentRuntimeReplacementV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        positive("expectedBindingRevision", self.expected_binding_revision)?;
        self.source.validate()?;
        self.source_execution_profile.validate()?;
        self.target.validate()?;
        self.target_execution_profile.validate()?;
        if self.source == self.target {
            return invalid("target", "must identify a new provider runtime");
        }
        if let Some(reference) = &self.provider_conversation_ref {
            validate_token("providerConversationRef", reference)?;
        }
        timestamp("replacedAtMs", self.replaced_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineCursorV1 {
    pub epoch: AgentTimelineEpochV1,
    pub sequence: i64,
}

impl AgentTimelineCursorV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        non_negative("sequence", self.sequence)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineMessageRoleV1 {
    User,
    Assistant,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineLifecycleStateV1 {
    SessionReady,
    SessionFailed,
    SessionExited,
    TurnStarted,
    TurnCompleted,
    TurnFailed,
    TurnCanceled,
}

/// The provider evidence kind a runtime records about a prompt sent into the
/// running turn, a turn's own or a steer, that its provider held without
/// taking it up, with `{"state": <AgentPromptStateV1>}`. Its row names the
/// prompt by client message id only, so provider history never meets it as a
/// message the provider recorded. A prompt the provider takes up at once has
/// none, so a reader shows the newest state of each prompt and otherwise
/// nothing.
pub const AGENT_PROMPT_STATE_EVIDENCE_KIND_V1: &str = "prompt_state";

/// What became of a prompt its provider held ([`AGENT_PROMPT_STATE_EVIDENCE_KIND_V1`]).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPromptStateV1 {
    /// The provider has the prompt and has not taken it up yet: other work
    /// of its own, such as a background task's report or a long tool call,
    /// runs ahead of it.
    Waiting,
    /// The provider took the prompt up.
    Started,
    /// The provider dropped the prompt without taking it up.
    Canceled,
}

mod prompt_take_up;
pub use prompt_take_up::waiting_prompts;

mod failed_turn_resend;
pub use failed_turn_resend::{
    cut_turn_only_messages, cut_turn_unread_messages, failed_turn_only_message,
    provider_process_exited, stopped_turn_unread_messages,
};

mod input_shown_once;
pub use input_shown_once::{InputShownOnce, input_shown_once, input_shown_once_on_page};

mod cut_notice_message;
pub use cut_notice_message::{cut_notice_messages, cut_notice_with_messages, without_cut_notice};

mod queued_batch_message;
pub use queued_batch_message::{
    MAX_QUEUED_BATCH_BYTES_V1, POSSIBLE_DUPLICATE_NOTE_V1, QueuedBatchMessage,
    format_queued_message_utc, queued_batch_prefix_count, queued_batch_with_messages,
    queued_message_sender_from_input, with_possible_duplicate_note,
};

mod cloud_result;
pub use cloud_result::{
    AGENT_CLOUD_CHANGES_WAITING_EVIDENCE_KIND_V1, AGENT_CLOUD_PUSH_REQUEST_EVIDENCE_KIND_V1,
    AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1, AgentCloudAddressWarningV1, AgentCloudChangesWaitingV1,
    AgentCloudPushRequestV1, AgentCloudRepositoryV1, AgentCloudResultStateV1, AgentCloudResultV1,
};

mod conversation_summary;
pub use conversation_summary::{
    AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1, AgentCompactionTriggerV1,
    AgentConversationSummaryV1,
};

mod skipped_hooks;
pub use skipped_hooks::{
    AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1, AgentHookSourceV1, AgentSkippedHookReasonV1,
    AgentSkippedHookV1, AgentSkippedHooksV1,
};

mod turn_failure_cause;
pub use turn_failure_cause::{
    AGENT_MODEL_QUOTA_CAUSE_V1, AGENT_PROVIDER_ERROR_CODE_V1,
    AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1, AgentPassingFaultCauseV1, AgentTurnFailureCauseV1,
};

mod deleted_message;
pub use deleted_message::{AgentDeletedMessageV1, AgentDeletedMessageWasV1};

mod turn_stop_asked;
pub use turn_stop_asked::{
    AGENT_DURE_EVIDENCE_NAMESPACE_V1, AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1,
    turn_stop_asked_evidence,
};

/// Why a turn ended in `TurnFailed`. Every provider bridge writes it as the
/// lifecycle `detail` token, so every consumer parses one closed vocabulary
/// instead of provider prose; the chat surface keys its recovery actions on
/// this token and never on inference from a generic failure.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTurnFailureReasonV1 {
    UsageLimit,
    RateLimit,
    AuthenticationFailed,
    ContextWindowExceeded,
    ProviderError,
    RuntimeReplaced,
}

impl AgentTurnFailureReasonV1 {
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::UsageLimit => "usage_limit",
            Self::RateLimit => "rate_limit",
            Self::AuthenticationFailed => "authentication_failed",
            Self::ContextWindowExceeded => "context_window_exceeded",
            Self::ProviderError => "provider_error",
            Self::RuntimeReplaced => "runtime_replaced",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "usage_limit" => Some(Self::UsageLimit),
            "rate_limit" => Some(Self::RateLimit),
            "authentication_failed" => Some(Self::AuthenticationFailed),
            "context_window_exceeded" => Some(Self::ContextWindowExceeded),
            "provider_error" => Some(Self::ProviderError),
            "runtime_replaced" => Some(Self::RuntimeReplaced),
            _ => None,
        }
    }

    /// What the HTTP status of a request the provider refused says about the
    /// turn it ended, when the provider says nothing more exact. Only 401 says
    /// the sign-in is gone: a 403 can be a policy, plan or region refusal that
    /// signing in again cannot fix. A 402 is the account out of credits or
    /// over its plan, and a 429 is its rate limit: another account can go on
    /// at once (#3246).
    pub const fn from_http_status(status: Option<u64>) -> Self {
        match status {
            Some(401) => Self::AuthenticationFailed,
            Some(402) => Self::UsageLimit,
            Some(429) => Self::RateLimit,
            _ => Self::ProviderError,
        }
    }

    /// What about the account stopped this turn, when moving the
    /// conversation to another account can continue it. Every other failure
    /// would fail the same way on any account.
    pub const fn account_recovery_cause(self) -> Option<AccountRecoveryCauseV1> {
        match self {
            Self::UsageLimit | Self::RateLimit => Some(AccountRecoveryCauseV1::Limit),
            Self::AuthenticationFailed => Some(AccountRecoveryCauseV1::SignedOut),
            Self::ContextWindowExceeded | Self::ProviderError | Self::RuntimeReplaced => None,
        }
    }
}

/// Why automatic account recovery moves a conversation, which decides what
/// it records about the account it leaves and what happens with nowhere to
/// go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRecoveryCauseV1 {
    /// The account is at its usage or rate limit. It is set aside until a
    /// newer reading shows headroom, and with no other account the same one
    /// may continue after the limit resets.
    Limit,
    /// The account's sign-in is missing or expired. It is set aside until a
    /// newer reading shows it signed in again; nothing resets on its own, so
    /// with no other account recovery stops and the person signs in.
    SignedOut,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineToolStateV1 {
    Running,
    Completed,
    Failed,
    Canceled,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentTimelineItemBodyV1 {
    Lifecycle {
        state: AgentTimelineLifecycleStateV1,
        detail: Option<String>,
    },
    Message {
        role: AgentTimelineMessageRoleV1,
        markdown: String,
    },
    /// Dure's own notice, which the agent read as input
    /// ([`crate::AgentNoticeV1`]). Readers of `agent_conversation.read.v7`
    /// see it as the user message it was before.
    Notice {
        notice: crate::AgentNoticeV1,
        markdown: String,
    },
    GoalContinuation {
        objective: String,
        goal_revision: u64,
    },
    QueuedInput {
        state: crate::AgentQueuedTurnStateV1,
    },
    PendingAnswer {
        idempotency_key: String,
        request: Box<AgentPendingRequestV1>,
        answer: Value,
    },
    Reasoning {
        text: String,
    },
    Tool {
        tool_call_id: String,
        name: String,
        state: AgentTimelineToolStateV1,
        input: Option<Value>,
        output: Option<Value>,
    },
    ToolInput {
        json_text: String,
    },
    Plan {
        value: Value,
    },
    Error {
        code: String,
        message: String,
    },
    HistoryBoundary {
        reason: String,
        requested_after_provider_sequence: i64,
        dropped_through_provider_sequence: i64,
    },
    ProviderEvidence {
        namespace: String,
        kind: String,
        value: Value,
    },
}

impl AgentTimelineItemBodyV1 {
    /// The boundary that opens the newest window of a longer provider
    /// history. With the place in the transcript where the window starts, it
    /// is placed there, so a reader pages the older history before it;
    /// without it, it says only that older history precedes the window.
    pub fn history_window(transcript_start: Option<i64>) -> Self {
        match transcript_start {
            Some(start) if start > 0 => Self::HistoryBoundary {
                reason: PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1.into(),
                requested_after_provider_sequence: 0,
                dropped_through_provider_sequence: start,
            },
            _ => Self::HistoryBoundary {
                reason: PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1.into(),
                requested_after_provider_sequence: 0,
                dropped_through_provider_sequence: 1,
            },
        }
    }

    /// The boundary a continued timeline shows where it leaves out provider
    /// history between the rows it held and the history it continues with.
    /// With the transcript offsets where the held rows' records end and the
    /// continuing history's start, it is placed, so a reader pages the history
    /// between them; without them, or when they do not enclose any records, it
    /// is at no place a reader could page from.
    pub fn history_gap(transcript_range: Option<(i64, i64)>) -> Self {
        match transcript_range {
            Some((held_end, resumed_at)) if 0 <= held_end && held_end < resumed_at => {
                Self::HistoryBoundary {
                    reason: PROVIDER_TRANSCRIPT_GAP_HISTORY_BOUNDARY_V1.into(),
                    requested_after_provider_sequence: held_end,
                    dropped_through_provider_sequence: resumed_at,
                }
            }
            _ => Self::HistoryBoundary {
                reason: PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1.into(),
                requested_after_provider_sequence: 0,
                dropped_through_provider_sequence: 1,
            },
        }
    }

    /// Where the history after this boundary starts in the provider's
    /// transcript, when the boundary opens a history at its place there: a
    /// window's start or a compaction's.
    pub fn transcript_history_start(&self) -> Option<i64> {
        match self {
            Self::HistoryBoundary {
                reason,
                dropped_through_provider_sequence,
                ..
            } if reason == PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1
                || reason == PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1 =>
            {
                Some(*dropped_through_provider_sequence)
            }
            _ => None,
        }
    }

    /// Whether this row marks provider history that the timeline leaves out
    /// and the provider resumes from: any history boundary but a compaction's,
    /// whose summary stands in for the records before it.
    pub fn omits_provider_history(&self) -> bool {
        matches!(
            self,
            Self::HistoryBoundary { reason, .. }
                if reason != PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1
        )
    }

    /// Whether the row is input the agent was given in a turn: the person's
    /// message, or Dure's notice.
    pub fn is_turn_input(&self) -> bool {
        matches!(
            self,
            Self::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } | Self::Notice { .. }
        )
    }

    /// The row as version `version` of `agent_conversation.read` shows it:
    /// a notice of a kind it doesn't type is the user message it was before
    /// notices of that kind were typed.
    #[must_use]
    pub fn for_read(self, version: u16) -> Self {
        match self {
            Self::Notice { notice, markdown } => match notice.for_read(version) {
                Some(notice) => Self::Notice { notice, markdown },
                None => Self::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown,
                },
            },
            body => body,
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        match self {
            Self::Lifecycle { detail, .. } => {
                if let Some(detail) = detail {
                    bounded_text("lifecycle.detail", detail)?;
                }
            }
            Self::Message { markdown, .. } => bounded_text("message.markdown", markdown)?,
            Self::Notice { notice, markdown } => {
                notice.validate()?;
                bounded_text("notice.markdown", markdown)?;
            }
            Self::QueuedInput { .. } => {}
            Self::GoalContinuation {
                objective,
                goal_revision,
            } => {
                bounded_text("goalContinuation.objective", objective)?;
                if *goal_revision == 0 {
                    return invalid("goalContinuation.goalRevision", "must be positive");
                }
            }
            Self::PendingAnswer {
                idempotency_key,
                request,
                answer,
            } => {
                validate_token("pendingAnswer.idempotencyKey", idempotency_key)?;
                request.runtime.validate()?;
                request.request.validate()?;
                bounded_json("pendingAnswer.answer", answer)?;
                // The retained request and answer each keep their accepted bounds.
                // Composing their history must not shrink either input's limit.
                return Ok(());
            }
            Self::Reasoning { text } => bounded_text("reasoning.text", text)?,
            Self::Tool {
                tool_call_id,
                name,
                input,
                output,
                ..
            } => {
                validate_token("tool.toolCallId", tool_call_id)?;
                bounded_tool_name("tool.name", name)?;
                bounded_optional_json("tool.input", input.as_ref())?;
                bounded_optional_json("tool.output", output.as_ref())?;
            }
            Self::ToolInput { json_text } => bounded_text("toolInput.jsonText", json_text)?,
            Self::Plan { value } => bounded_json("plan.value", value)?,
            Self::Error { code, message } => {
                validate_token("error.code", code)?;
                bounded_text("error.message", message)?;
            }
            Self::HistoryBoundary {
                reason,
                requested_after_provider_sequence,
                dropped_through_provider_sequence,
            } => {
                validate_token("historyBoundary.reason", reason)?;
                non_negative(
                    "historyBoundary.requestedAfterProviderSequence",
                    *requested_after_provider_sequence,
                )?;
                if dropped_through_provider_sequence <= requested_after_provider_sequence {
                    return invalid(
                        "historyBoundary.droppedThroughProviderSequence",
                        "must follow requestedAfterProviderSequence",
                    );
                }
            }
            Self::ProviderEvidence {
                namespace,
                kind,
                value,
            } => {
                validate_token("providerEvidence.namespace", namespace)?;
                validate_token("providerEvidence.kind", kind)?;
                bounded_json("providerEvidence.value", value)?;
            }
        }
        bounded_json(
            "timelineItem",
            &serde_json::to_value(self).map_err(|error| DomainStoreErrorV1::InvalidRecord {
                field: "timelineItem",
                reason: error.to_string(),
            })?,
        )
    }

    /// This body, or its largest smaller form within the timeline's bounds
    /// when it is over them. A tool keeps its call and drops its input, then
    /// its output, then both. A message or reasoning keeps the beginning of
    /// its text, marked as clipped. Claude's history and live tool events
    /// fit by the same rule. A body with no smaller form that fits, or one
    /// that fails validation for another reason, comes back unchanged, so its
    /// validation still names what is wrong.
    pub fn fitted(self) -> Self {
        if self.validate().is_ok() {
            return self;
        }
        let fitted = self.smaller_forms().find(|body| body.validate().is_ok());
        fitted.unwrap_or(self)
    }

    /// Normalizes a legacy `Tool` row persisted before `tool.name` was bounded
    /// to [`MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1`], so older databases remain
    /// readable without losing tool calls or requiring manual edits.
    pub fn normalize_legacy_tool_name(&mut self) {
        if let Self::Tool { name, .. } = self
            && (name.is_empty() || name.len() > MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1)
        {
            *name = normalize_agent_timeline_tool_name(name);
        }
    }

    /// The smaller forms `fitted` tries, largest first.
    fn smaller_forms(&self) -> Box<dyn Iterator<Item = Self> + '_> {
        match self {
            Self::Tool {
                tool_call_id,
                name,
                state,
                input,
                output,
            } => {
                let normalized_name = if !name.contains('\0')
                    && (name.is_empty() || name.len() > MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1)
                {
                    Some(normalize_agent_timeline_tool_name(name))
                } else {
                    None
                };
                let effective_name = normalized_name.as_deref().unwrap_or(name).to_owned();
                let tool = move |input: Option<&Value>, output: Option<&Value>| Self::Tool {
                    tool_call_id: tool_call_id.clone(),
                    name: effective_name.clone(),
                    state: state.clone(),
                    input: input.cloned(),
                    output: output.cloned(),
                };
                let mut forms = Vec::with_capacity(4);
                if normalized_name.is_some() {
                    forms.push(tool(input.as_ref(), output.as_ref()));
                }
                forms.push(tool(None, output.as_ref()));
                forms.push(tool(input.as_ref(), None));
                forms.push(tool(None, None));
                Box::new(forms.into_iter())
            }
            Self::Message { role, markdown } => {
                Box::new(clipped_texts(markdown).map(|markdown| Self::Message {
                    role: role.clone(),
                    markdown,
                }))
            }
            Self::Notice { notice, markdown } => {
                Box::new(clipped_texts(markdown).map(|markdown| Self::Notice {
                    notice: notice.clone(),
                    markdown,
                }))
            }
            Self::Reasoning { text } => {
                Box::new(clipped_texts(text).map(|text| Self::Reasoning { text }))
            }
            _ => Box::new(std::iter::empty()),
        }
    }
}

/// The shortest beginning of a text that a clipped body keeps.
const MIN_CLIPPED_TEXT_BYTES: usize = 1024;

/// Ever shorter beginnings of `text`, marked as clipped and never splitting a
/// character: just under one item's bound first, then half as long each
/// time. The shortest fits one item however its text encodes in JSON.
fn clipped_texts(text: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::successors(
        Some(MAX_AGENT_TIMELINE_JSON_BYTES_V1 - MIN_CLIPPED_TEXT_BYTES),
        |bytes| Some(bytes / 2).filter(|bytes| *bytes >= MIN_CLIPPED_TEXT_BYTES),
    )
    .map(|bytes| {
        let mut end = bytes.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &text[..end])
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineItemDraftV1 {
    pub item_id: AgentTimelineItemIdV1,
    pub turn_id: Option<AgentTurnIdV1>,
    pub client_message_id: Option<AgentClientMessageIdV1>,
    pub provider_message_id: Option<AgentProviderMessageIdV1>,
    pub body: AgentTimelineItemBodyV1,
    pub created_at_ms: i64,
}

/// What every reader says first of a lost Codex Cloud client. A linked
/// computer gets only text, so it knows the report by this sentence.
pub const CODEX_CLOUD_CONTACT_LOST: &str =
    "Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud.";
const CODEX_CLOUD_CONTACT_LOST_KIND: &str = "codex_cloud_contact_lost";

/// The detail of the SessionExited row that ends one Codex Cloud turn whose
/// local client is gone. The SessionReady beside it says that the binding
/// still takes input, even across a page boundary. Readers know the row by
/// its kind (cloudContactLost in cli/lib/contracts/agent-session-exit.mjs),
/// never by its words; one that doesn't shows the whole reason.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CodexCloudContactLostV1 {
    kind: String,
    pub reason: String,
    pub cause: String,
    /// Which cause of Dure's own it is, for a reader to say in the person's
    /// language. What Codex reported has none, nor has an older record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
    /// Whether the cloud thread's ID is known, so that a message continues it.
    pub resumable: bool,
    /// Whether Dure asks the thread for the missed answer by itself, once the
    /// cloud is done with the turn (#4436). A record of an older Dure has
    /// none: nobody asks for a turn it lost.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub followed: bool,
}

/// What the ID of the input starts with that asks a cloud thread for the
/// answer Dure missed. The rest names the exit that prompted the question.
pub const CODEX_CLOUD_ANSWER_INPUT_PREFIX: &str = "cloud-answer-";

impl CodexCloudContactLostV1 {
    pub const RESTARTED: &str = "Dure restarted while the turn was running.";
    pub const UNRECORDED: &str = "Dure could not record the output of Codex CLI.";
    pub const UNCONFIRMED: &str = "Codex Cloud did not confirm the turn.";

    #[must_use]
    pub fn new(cause: &str, resumable: bool) -> Self {
        let next = if resumable {
            "Check the thread in Codex before asking again."
        } else {
            "Dure can't continue this thread. Start a new agent to go on."
        };
        Self {
            kind: CODEX_CLOUD_CONTACT_LOST_KIND.into(),
            reason: format!("{CODEX_CLOUD_CONTACT_LOST} {cause} {next}"),
            cause: cause.into(),
            cause_code: match cause {
                Self::RESTARTED => Some("restarted".into()),
                Self::UNRECORDED => Some("unrecorded".into()),
                Self::UNCONFIRMED => Some("unconfirmed".into()),
                _ => None,
            },
            resumable,
            followed: false,
        }
    }

    /// The loss of a turn the cloud took, whose answer Dure asks for. Its
    /// words stay true whatever comes of that: Dure's question and the
    /// answer say it in rows of their own.
    #[must_use]
    pub fn followed(cause: &str) -> Self {
        Self {
            reason: format!("{CODEX_CLOUD_CONTACT_LOST} {cause}"),
            followed: true,
            ..Self::new(cause, true)
        }
    }

    /// Each question names the exit that prompted it. Follow those links back
    /// to the first loss, even when a restart interrupted several questions.
    /// A missing link never starts a new day.
    #[must_use]
    pub fn answer_deadline<'a>(
        provider: &ProviderIdV1,
        rows: &'a [AgentTimelineRowV1],
        mut question: &'a str,
    ) -> Option<i64> {
        let mut before = i64::MAX;
        loop {
            let id = crate::refused_steer_original_id(question).unwrap_or(question);
            let exit = id.strip_prefix(CODEX_CLOUD_ANSWER_INPUT_PREFIX)?;
            let row = rows
                .iter()
                .rev()
                .find(|row| row.cursor.sequence < before && row.item.item_id.as_str() == exit)?;
            if !row.item.codex_cloud_client_exit(provider)?.followed {
                return None;
            }
            question = row.item.client_message_id.as_ref()?.as_str();
            if !question.starts_with(CODEX_CLOUD_ANSWER_INPUT_PREFIX) {
                return Some(row.item.created_at_ms.saturating_add(24 * 60 * 60 * 1000));
            }
            before = row.cursor.sequence;
        }
    }

    /// The loss in a line, without its cause.
    #[must_use]
    pub fn line(&self) -> String {
        self.reason.replacen(&format!(" {}", self.cause), "", 1)
    }
}

impl AgentTimelineItemDraftV1 {
    /// A provider exit can also name a prompt. Only the cloud client's
    /// diagnostic identifies a loss of contact with that turn.
    pub fn codex_cloud_client_exit(
        &self,
        provider: &ProviderIdV1,
    ) -> Option<CodexCloudContactLostV1> {
        if provider.as_str() != "codex"
            || self.turn_id.is_none()
            || self.client_message_id.is_none()
        {
            return None;
        }
        let AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            detail: Some(detail),
        } = &self.body
        else {
            return None;
        };
        serde_json::from_str::<CodexCloudContactLostV1>(detail)
            .ok()
            .filter(|lost| lost.kind == CODEX_CLOUD_CONTACT_LOST_KIND)
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        self.body.validate()?;
        timestamp("createdAtMs", self.created_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineRowV1 {
    pub cursor: AgentTimelineCursorV1,
    pub item: AgentTimelineItemDraftV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineTextKindV1 {
    Assistant,
    Reasoning,
    ToolInput,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineTextFragmentV1 {
    pub stream_id: AgentTimelineStreamIdV1,
    pub item_id: AgentTimelineItemIdV1,
    pub kind: AgentTimelineTextKindV1,
    pub fragment: String,
    pub turn_id: Option<AgentTurnIdV1>,
    pub client_message_id: Option<AgentClientMessageIdV1>,
    pub provider_message_id: AgentProviderMessageIdV1,
    pub observed_at_ms: i64,
}

impl AgentTimelineTextFragmentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        bounded_text("textFragment.fragment", &self.fragment)?;
        timestamp("textFragment.observedAtMs", self.observed_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineLiveTextV1 {
    pub stream_id: AgentTimelineStreamIdV1,
    pub item_id: AgentTimelineItemIdV1,
    pub kind: AgentTimelineTextKindV1,
    pub text: String,
    pub turn_id: Option<AgentTurnIdV1>,
    pub client_message_id: Option<AgentClientMessageIdV1>,
    pub provider_message_id: AgentProviderMessageIdV1,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPendingRequestKindV1 {
    Permission,
    Question,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPendingRequestDraftV1 {
    pub request_id: AgentInteractionRequestIdV1,
    pub kind: AgentPendingRequestKindV1,
    pub turn_id: Option<AgentTurnIdV1>,
    pub client_message_id: AgentClientMessageIdV1,
    pub payload: Value,
    pub created_at_ms: i64,
}

impl AgentPendingRequestDraftV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        bounded_json("pendingRequest.payload", &self.payload)?;
        timestamp("pendingRequest.createdAtMs", self.created_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPendingRequestV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub request: AgentPendingRequestDraftV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentTimelineMutationV1 {
    EstablishProviderConversation {
        provider_conversation_ref: String,
        established_at_ms: i64,
    },
    Append {
        item: AgentTimelineItemDraftV1,
    },
    /// The provider session behind the runtime is up. The store appends
    /// `item`, a `SessionReady` lifecycle row, unless the timeline already
    /// reads as running: its newest session lifecycle row is `SessionReady`.
    /// A runtime that learns it is up from more than one event then starts
    /// the session once per launch, from whichever event comes first. A
    /// launch names its start with an item ID of its own, so a start the
    /// timeline already holds is that launch's replay and adds nothing.
    StartSession {
        item: AgentTimelineItemDraftV1,
    },
    /// A turn its provider began by itself, such as Claude's on what a
    /// background task returned. The store appends `item`, a `TurnStarted`
    /// lifecycle row naming the turn and its client message, unless a turn
    /// is active: a prompt's turn that began a moment earlier then holds what
    /// the provider says. A provider that took the prompt into its own turn
    /// ends that turn as the prompt's. One that had already ended its own
    /// turn before the prompt reached it records that end inside the
    /// prompt's turn, which stays active until its own end.
    StartTurn {
        item: AgentTimelineItemDraftV1,
    },
    /// Something that stays true until the provider says otherwise. The store
    /// appends `item`, provider evidence, unless the newest evidence of its
    /// namespace and kind on the timeline says the same; a timeline without
    /// any reads as `unsaid`.
    RecordChange {
        item: AgentTimelineItemDraftV1,
        unsaid: Value,
    },
    AppendText {
        fragment: AgentTimelineTextFragmentV1,
    },
    /// The provider ended this message: its streamed text becomes its row.
    FinishTextForProviderMessage {
        provider_message_id: AgentProviderMessageIdV1,
        finished_at_ms: i64,
        /// The answer as the provider recorded it, when what was streamed
        /// here isn't it, as after a part of it was lost (#3664). The row
        /// gets this text instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recorded_answer: Option<String>,
    },
    PutPending {
        request: AgentPendingRequestDraftV1,
    },
    ResolvePending {
        request_id: AgentInteractionRequestIdV1,
        outcome: Value,
        resolved_at_ms: i64,
    },
    CancelPending {
        request_id: AgentInteractionRequestIdV1,
        reason: String,
        canceled_at_ms: i64,
    },
    /// A runtime that reconciles its provider's history through its own
    /// events has reconciled what it read when it attached. The store then
    /// settles whether the timeline holds the whole history the provider
    /// resumes from: it does unless a row marks provider history it leaves
    /// out ([`AgentTimelineItemBodyV1::omits_provider_history`]). A history
    /// seeded from one snapshot is settled by that snapshot instead.
    SettleHistory {
        settled_at_ms: i64,
    },
    /// The provider's own event stream or history shows that it has
    /// `client_message_id` (such as local Claude's `user_message_accepted`,
    /// #4301, or the ID a Codex turn's prompt names, #4817). Settles a matching
    /// non-accepted turn effect on this runtime as accepted, or one of an
    /// earlier runtime whose delivery nobody could confirm, and takes back any
    /// still-waiting fallback copy (`<id>-queued`).
    AcceptInput {
        client_message_id: AgentClientMessageIdV1,
        accepted_at_ms: i64,
    },
}

impl AgentTimelineMutationV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        match self {
            Self::EstablishProviderConversation {
                provider_conversation_ref,
                established_at_ms,
            } => {
                validate_token("providerConversationRef", provider_conversation_ref)?;
                timestamp("establishedAtMs", *established_at_ms)
            }
            Self::Append { item } => item.validate(),
            Self::StartSession { item } => {
                item.validate()?;
                match item.body {
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionReady,
                        ..
                    } => Ok(()),
                    _ => invalid("startSession.item", "must be a session_ready lifecycle row"),
                }
            }
            Self::StartTurn { item } => {
                item.validate()?;
                match item.body {
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnStarted,
                        ..
                    } if item.turn_id.is_some() && item.client_message_id.is_some() => Ok(()),
                    _ => invalid(
                        "startTurn.item",
                        "must be a turn_started lifecycle row naming its turn and client message",
                    ),
                }
            }
            Self::RecordChange { item, .. } => {
                item.validate()?;
                match item.body {
                    AgentTimelineItemBodyV1::ProviderEvidence { .. } => Ok(()),
                    _ => invalid("recordChange.item", "must be provider evidence"),
                }
            }
            Self::AppendText { fragment } => fragment.validate(),
            Self::FinishTextForProviderMessage { finished_at_ms, .. } => {
                timestamp("finishedAtMs", *finished_at_ms)
            }
            Self::PutPending { request } => request.validate(),
            Self::ResolvePending {
                outcome,
                resolved_at_ms,
                ..
            } => {
                bounded_json("pendingOutcome", outcome)?;
                timestamp("resolvedAtMs", *resolved_at_ms)
            }
            Self::CancelPending {
                reason,
                canceled_at_ms,
                ..
            } => {
                validate_token("pendingCancelReason", reason)?;
                timestamp("canceledAtMs", *canceled_at_ms)
            }
            Self::SettleHistory { settled_at_ms } => timestamp("settledAtMs", *settled_at_ms),
            Self::AcceptInput { accepted_at_ms, .. } => timestamp("acceptedAtMs", *accepted_at_ms),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProviderEventIdentityV1 {
    pub runtime: AgentProviderRuntimeFenceV1,
    pub sequence: i64,
}

impl AgentProviderEventIdentityV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        self.runtime.validate()?;
        positive("providerEvent.sequence", self.sequence)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProviderEventCommitV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub event: AgentProviderEventIdentityV1,
    /// Stable digest of the validated provider-private source event. This is
    /// what makes replay idempotent even when adapter-observation timestamps
    /// differ after a control-plane replacement.
    pub source_fingerprint: String,
    pub mutations: Vec<AgentTimelineMutationV1>,
    pub recorded_at_ms: i64,
}

impl AgentProviderEventCommitV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.event.validate()?;
        validate_token("sourceFingerprint", &self.source_fingerprint)?;
        if self.mutations.len() > MAX_AGENT_TIMELINE_EVENT_MUTATIONS_V1 {
            return invalid("mutations", "exceeds the per-event mutation limit");
        }
        for mutation in &self.mutations {
            mutation.validate()?;
        }
        timestamp("recordedAtMs", self.recorded_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProviderCursorV1 {
    pub runtime: AgentProviderRuntimeFenceV1,
    pub committed_through_sequence: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineCommitReceiptV1 {
    pub provider_cursor: AgentProviderCursorV1,
    pub timeline_cursor: AgentTimelineCursorV1,
    pub duplicate: bool,
    pub timeline_changed: bool,
    pub pending_changed: bool,
    pub live_text_changed: bool,
}

/// One provider-owned history snapshot for the exact current binding: the
/// whole bounded history, or its newest window opened by a history boundary.
/// A whole history that starts at the provider's compaction opens with its
/// compaction boundary.
/// The store is the sole durable sequencer: adapters collect the full bounded
/// snapshot before presenting it here and never advance a live provider cursor.
/// It seeds an empty timeline, or continues one that already holds part of
/// the conversation (see [`AgentHistoryHydrationDispositionV1`]).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentHistorySnapshotV1 {
    pub schema_version: u16,
    pub binding: AgentInteractionBindingV1,
    pub items: Vec<AgentTimelineItemDraftV1>,
    pub observed_at_ms: i64,
    /// For a history that continues a timeline: where the records of the
    /// newest provider message the timeline holds end in the provider's
    /// transcript, as the runtime that read the history found them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_history_end: Option<AgentHeldHistoryEndV1>,
}

/// Where, in a provider's transcript, the records of one provider message a
/// timeline holds end. A continued history that does not reach the held rows
/// follows them behind a gap placed from here to where that history starts.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentHeldHistoryEndV1 {
    pub provider_message_id: AgentProviderMessageIdV1,
    pub transcript_offset: i64,
}

impl AgentHistorySnapshotV1 {
    /// Whether this is the newest window of a longer history: its first item
    /// is the boundary that marks where the shown history starts. A
    /// compaction boundary omits nothing the provider resumes from.
    pub fn omits_older_history(&self) -> bool {
        self.items
            .first()
            .is_some_and(|item| item.body.omits_provider_history())
    }

    /// The history boundary that opens this snapshot, if any.
    pub fn opening_boundary(&self) -> Option<&AgentTimelineItemDraftV1> {
        self.items
            .first()
            .filter(|item| matches!(item.body, AgentTimelineItemBodyV1::HistoryBoundary { .. }))
    }

    /// The snapshot's own history, after any boundary that opens it.
    pub fn history_items(&self) -> &[AgentTimelineItemDraftV1] {
        let opened = usize::from(self.opening_boundary().is_some());
        &self.items[opened..]
    }

    /// Whether this snapshot can seed an empty timeline: a seed completes an
    /// incomplete history, so it never targets a complete one.
    pub fn validate_seed(&self) -> Result<(), DomainStoreErrorV1> {
        self.validate()?;
        if self.binding.history_complete {
            return invalid(
                "binding.historyComplete",
                "history snapshot must target an incomplete binding",
            );
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.binding.validate()?;
        if self.binding.provider_conversation_ref.is_none() {
            return invalid(
                "binding.providerConversationRef",
                "history snapshot requires an exact provider conversation",
            );
        }
        if self.items.len() > MAX_AGENT_HISTORY_ITEMS_V1 {
            return invalid("items", "must be a bounded complete history");
        }
        let mut item_ids = std::collections::BTreeSet::new();
        for (index, item) in self.items.iter().enumerate() {
            item.validate()?;
            if item.turn_id.is_some() || item.client_message_id.is_some() {
                return invalid(
                    "items",
                    "provider history cannot claim a Dure turn or client message",
                );
            }
            if index > 0 && matches!(item.body, AgentTimelineItemBodyV1::HistoryBoundary { .. }) {
                return invalid("items", "a history boundary can only open the snapshot");
            }
            if !item_ids.insert(&item.item_id) {
                return invalid("items", "contains duplicate stable item IDs");
            }
        }
        if let Some(held) = &self.held_history_end {
            non_negative("heldHistoryEnd.transcriptOffset", held.transcript_offset)?;
        }
        timestamp("observedAtMs", self.observed_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentHistorySnapshotReceiptV1 {
    pub binding: AgentInteractionBindingV1,
    pub timeline_cursor: AgentTimelineCursorV1,
    pub newly_completed: bool,
    pub timeline_changed: bool,
}

/// What a structured runtime does with its provider's history when it
/// attaches to a timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentHistoryHydrationDispositionV1 {
    /// The timeline holds nothing the provider history could follow, and the
    /// history is complete: there is nothing to read.
    Complete,
    /// The timeline is empty: the provider history seeds it.
    Seedable,
    /// The timeline has a known gap and no provider conversation to read
    /// history from.
    KnownGap,
    /// The timeline already holds part of the provider conversation. Another
    /// runtime may have continued that conversation since, for example a
    /// Terminal between two Chat sessions, so the provider history continues
    /// the timeline after the newest provider message it holds. Older history
    /// is never inserted ahead of what the timeline holds.
    Continuable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentHistoryHydrationAuthorityV1 {
    pub binding: AgentInteractionBindingV1,
    pub disposition: AgentHistoryHydrationDispositionV1,
    /// For a continuable timeline, the newest provider message it holds: where
    /// a continuing history meets it, or ends before the history it skips.
    pub newest_provider_message_id: Option<AgentProviderMessageIdV1>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProviderGapV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub requested_after_sequence: i64,
    pub dropped_through_sequence: i64,
    pub observed_at_ms: i64,
}

impl AgentProviderGapV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        non_negative("requestedAfterSequence", self.requested_after_sequence)?;
        if self.dropped_through_sequence <= self.requested_after_sequence {
            return invalid(
                "droppedThroughSequence",
                "must follow requestedAfterSequence",
            );
        }
        timestamp("observedAtMs", self.observed_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPendingSnapshotV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub observed_through_sequence: i64,
    pub requests: Vec<AgentPendingRequestDraftV1>,
    pub observed_at_ms: i64,
}

impl AgentPendingSnapshotV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        non_negative("observedThroughSequence", self.observed_through_sequence)?;
        if self.requests.len() > MAX_AGENT_PENDING_REQUESTS_V1 {
            return invalid("requests", "exceeds the pending-request limit");
        }
        let mut ids = std::collections::BTreeSet::new();
        for request in &self.requests {
            request.validate()?;
            if !ids.insert(&request.request_id) {
                return invalid("requests", "contains duplicate request IDs");
            }
        }
        timestamp("observedAtMs", self.observed_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTurnEffectStateV1 {
    Prepared,
    Accepted,
    Failed,
    Uncertain,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentStartTurnIntentV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub turn_id: AgentTurnIdV1,
    pub client_message_id: AgentClientMessageIdV1,
    pub input: String,
    pub requested_at_ms: i64,
}

impl AgentStartTurnIntentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        bounded_text("input", &self.input)?;
        timestamp("requestedAtMs", self.requested_at_ms)
    }
}

/// Automatic input is admitted only while its observed conversation is idle
/// and unchanged. Explicit human sends retain their ordinary admission path.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentContinueTurnRequestV1 {
    pub intent: AgentStartTurnIntentV1,
    pub expected_cursor: AgentTimelineCursorV1,
}

impl AgentContinueTurnRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        self.intent.validate()?;
        self.expected_cursor.validate()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTurnEffectReceiptV1 {
    pub intent: AgentStartTurnIntentV1,
    pub state: AgentTurnEffectStateV1,
    pub provider_receipt: Option<Value>,
    pub timeline_cursor: AgentTimelineCursorV1,
    pub newly_prepared: bool,
    pub updated_at_ms: i64,
}

/// A provider may have taken the input before its acknowledgement was lost.
/// This receipt never authorizes an automatic retry, regardless of provider.
pub const AGENT_INPUT_UNCONFIRMED_ERROR_CODE: &str = "agent_conversation_turn_unconfirmed";

/// What a conversation says under a message whose delivery could not be
/// confirmed and whose sender no longer waits for the answer (#4301): the
/// sentence the desktop's composer has for the same state, in English. A
/// client that knows the code says it in its own language.
pub const AGENT_INPUT_UNCONFIRMED_WORDS: &str =
    "Message delivery could not be confirmed. Check the conversation before sending again.";

/// The code of a steer that left Dure and got no answer, before who sent it
/// decides whether it is unconfirmed or given again.
pub const AGENT_STEER_UNANSWERED_ERROR_CODE: &str = "steer_unanswered";

fn receipt_error_code(provider_receipt: Option<&Value>) -> Option<&str> {
    provider_receipt?.get("errorCode")?.as_str()
}

pub fn agent_input_is_unconfirmed(provider_receipt: Option<&Value>) -> bool {
    receipt_error_code(provider_receipt) == Some(AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
}

/// Whether the receipt says that no answer came, so the provider may have
/// taken the input: the one list of the codes that say so. Any other code is
/// an answer, a refusal or a failure (#4797). Only the driver that sent the
/// input knows which it was, so it gives a lost answer one of these codes.
pub fn agent_input_is_unanswered(provider_receipt: Option<&Value>) -> bool {
    matches!(
        receipt_error_code(provider_receipt),
        Some(AGENT_INPUT_UNCONFIRMED_ERROR_CODE | AGENT_STEER_UNANSWERED_ERROR_CODE)
    )
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCompleteTurnEffectV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub client_message_id: AgentClientMessageIdV1,
    pub state: AgentTurnEffectStateV1,
    pub provider_receipt: Option<Value>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInterruptTurnRequestV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub turn_id: AgentTurnIdV1,
    pub client_message_id: AgentClientMessageIdV1,
    pub interrupt_request_id: String,
    pub requested_at_ms: i64,
}

impl AgentInterruptTurnRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        validate_token("interruptRequestId", &self.interrupt_request_id)?;
        timestamp("requestedAtMs", self.requested_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInterruptTurnReceiptV1 {
    pub request: AgentInterruptTurnRequestV1,
    pub provider_receipt: Value,
    pub completed_at_ms: i64,
}

impl AgentCompleteTurnEffectV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        if !matches!(
            self.state,
            AgentTurnEffectStateV1::Accepted | AgentTurnEffectStateV1::Failed
        ) {
            return invalid("state", "completion must be accepted or failed");
        }
        bounded_optional_json("providerReceipt", self.provider_receipt.as_ref())?;
        timestamp("updatedAtMs", self.updated_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPendingAnswerIntentV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime: AgentProviderRuntimeFenceV1,
    pub request_id: AgentInteractionRequestIdV1,
    pub client_message_id: AgentClientMessageIdV1,
    pub idempotency_key: String,
    pub answer: Value,
    pub requested_at_ms: i64,
}

impl AgentPendingAnswerIntentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        self.runtime.validate()?;
        validate_token("idempotencyKey", &self.idempotency_key)?;
        bounded_json("answer", &self.answer)?;
        timestamp("requestedAtMs", self.requested_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPendingAnswerStateV1 {
    Prepared,
    Succeeded,
    Failed,
    Uncertain,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPendingAnswerReceiptV1 {
    pub intent: AgentPendingAnswerIntentV1,
    pub request: AgentPendingRequestV1,
    pub state: AgentPendingAnswerStateV1,
    pub provider_receipt: Option<Value>,
    pub newly_prepared: bool,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCompletePendingAnswerV1 {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub state: AgentPendingAnswerStateV1,
    pub provider_receipt: Option<Value>,
    pub updated_at_ms: i64,
}

impl AgentCompletePendingAnswerV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        validate_token("idempotencyKey", &self.idempotency_key)?;
        if !matches!(
            self.state,
            AgentPendingAnswerStateV1::Succeeded | AgentPendingAnswerStateV1::Failed
        ) {
            return invalid("state", "completion must be succeeded or failed");
        }
        bounded_optional_json("providerReceipt", self.provider_receipt.as_ref())?;
        timestamp("updatedAtMs", self.updated_at_ms)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineReadDirectionV1 {
    After,
    Before,
    Tail,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineReadRequestV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub direction: AgentTimelineReadDirectionV1,
    pub cursor: Option<AgentTimelineCursorV1>,
    pub limit: usize,
}

impl AgentTimelineReadRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_schema(self.schema_version)?;
        if self.limit == 0 || self.limit > MAX_AGENT_TIMELINE_PAGE_ITEMS_V1 {
            return invalid("limit", "must be within the bounded page limit");
        }
        if let Some(cursor) = &self.cursor {
            cursor.validate()?;
        }
        match self.direction {
            AgentTimelineReadDirectionV1::After | AgentTimelineReadDirectionV1::Before
                if self.cursor.is_none() =>
            {
                invalid("cursor", "is required for before/after reads")
            }
            AgentTimelineReadDirectionV1::Tail if self.cursor.is_some() => {
                invalid("cursor", "must be absent for tail reads")
            }
            _ => Ok(()),
        }
    }
}

/// Store-derived current-turn fence, independent of the bounded row window.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineActiveTurnV1 {
    pub turn_id: AgentTurnIdV1,
    pub client_message_id: AgentClientMessageIdV1,
}

/// The current failed turn and its retained input, independent of row pagination.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelineFailureV1 {
    pub item_id: AgentTimelineItemIdV1,
    pub created_at_ms: i64,
    pub reason: AgentTurnFailureReasonV1,
    /// The message the turn answered: the one the failure's row names, or
    /// the newest given to its turn since where that row names the turn. A
    /// message its provider refused was never taken by the turn, and is not
    /// it. None when Dure's own notice opened the turn, such as a move's,
    /// which nobody sends again.
    pub user_input: Option<String>,
    /// Until when the failure is no news, because Dure repairs it or is about
    /// to (#4529). Only a page read sets it, and only this backend reads it.
    #[serde(skip)]
    pub held_until_ms: Option<i64>,
}

impl AgentTimelineFailureV1 {
    /// Whether this failure, read now, is the one a recovery holds as
    /// `held`: the same row. Its message is not compared, because it can be
    /// another by now. A follow-up still on its way to the provider when the
    /// turn failed reads as the turn's message until that provider refuses
    /// it, so a recovery reads the message again when it prepares its turn
    /// (#4399).
    #[must_use]
    pub fn is_still(&self, held: &Self) -> bool {
        self.item_id == held.item_id
            && self.created_at_ms == held.created_at_ms
            && self.reason == held.reason
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTimelinePageV1 {
    pub binding: AgentInteractionBindingV1,
    pub rows: Vec<AgentTimelineRowV1>,
    pub live_text: Vec<AgentTimelineLiveTextV1>,
    pub pending_requests: Vec<AgentPendingRequestV1>,
    pub active_turn: Option<AgentTimelineActiveTurnV1>,
    pub latest_failure: Option<AgentTimelineFailureV1>,
    pub recovery: Option<crate::AgentRecoveryObservationV1>,
    pub goal: Option<crate::AgentGoalRecordV1>,
    pub queued_inputs: crate::AgentQueuedInputPageV1,
    pub final_cursor: AgentTimelineCursorV1,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentTimelineReadV1 {
    Page {
        page: Box<AgentTimelinePageV1>,
    },
    Reset {
        binding: Box<AgentInteractionBindingV1>,
        reason: String,
    },
}

impl AgentTimelineReadV1 {
    /// The read as version `version` of `agent_conversation.read` and
    /// `subscribe` answers it: a notice of a kind that version doesn't type
    /// is a user message, and a waiting one is queued input without its mark,
    /// exactly as before notices of that kind were typed.
    #[must_use]
    pub fn for_read(self, version: u16) -> Self {
        match self {
            Self::Page { mut page } => {
                page.rows = std::mem::take(&mut page.rows)
                    .into_iter()
                    .map(|mut row| {
                        row.item.body = row.item.body.for_read(version);
                        row
                    })
                    .collect();
                page.queued_inputs = page.queued_inputs.for_read(version);
                Self::Page { page }
            }
            reset => reset,
        }
    }
}

/// Local instructions for the existing effect-completion transaction.
/// A retry has no turn boundary. Diagnostics may still explain the wait.
pub struct AgentTurnAdmission {
    pub retry: bool,
    pub rows: Vec<AgentTimelineItemBodyV1>,
}

/// A live subscriber can follow a large history check after provider attachment.
pub type AgentHistorySettled = Box<dyn FnOnce(AgentTimelineCursorV1) + Send>;

pub trait AgentTimelineStore: Send + Sync {
    /// The handovers no provider has read yet, newest first: of moves that left
    /// the Agent at rest ([`crate::AgentNoticeV1::hands_over_at_rest`]), and
    /// those whose own turn was refused or ended unread. The next turn's
    /// provider is given them ahead of its message, `input`. None where that is a command of
    /// the provider's own, which it knows only as the first word it reads;
    /// they wait for the message after it.
    fn unread_handovers<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        input: &'a str,
    ) -> DomainStoreFuture<'a, Vec<String>>;

    fn create_agent_interaction<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> DomainStoreFuture<'a, AgentInteractionBindingV1>;

    fn agent_interaction<'a>(
        &'a self,
        interaction_session_id: &'a AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentInteractionBindingV1>>;

    fn agent_interaction_for_agent<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentInteractionBindingV1>>;

    /// Up to `limit` conversation bindings, one per Agent that has a chat
    /// conversation, ordered by interaction session after `after`.
    fn agent_interactions<'a>(
        &'a self,
        after: Option<&'a AgentInteractionSessionIdV1>,
        limit: usize,
    ) -> DomainStoreFuture<'a, Vec<AgentInteractionBindingV1>>;

    /// The newest `TurnCompleted` row of the conversation's current timeline,
    /// however far back it is. `None` when no turn has completed in it.
    fn latest_agent_turn_completed<'a>(
        &'a self,
        interaction_session_id: &'a AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentTimelineCursorV1>>;

    fn replace_agent_interaction_runtime<'a>(
        &'a self,
        replacement: &'a AgentRuntimeReplacementV1,
    ) -> DomainStoreFuture<'a, AgentInteractionBindingV1>;

    fn agent_provider_cursor<'a>(
        &'a self,
        interaction_session_id: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
    ) -> DomainStoreFuture<'a, AgentProviderCursorV1>;

    fn apply_agent_provider_event<'a>(
        &'a self,
        event: &'a AgentProviderEventCommitV1,
    ) -> DomainStoreFuture<'a, AgentTimelineCommitReceiptV1> {
        self.apply_agent_provider_event_observed(event, None)
    }

    /// With a listener, a long check may finish after the commit. History
    /// keeps its last verified value. Notify when automatic work can resume.
    fn apply_agent_provider_event_observed<'a>(
        &'a self,
        event: &'a AgentProviderEventCommitV1,
        settled: Option<AgentHistorySettled>,
    ) -> DomainStoreFuture<'a, AgentTimelineCommitReceiptV1>;

    fn record_agent_provider_gap<'a>(
        &'a self,
        gap: &'a AgentProviderGapV1,
    ) -> DomainStoreFuture<'a, AgentTimelineCommitReceiptV1>;

    /// Replaces the markdown of a committed assistant message row in place when
    /// a provider's own transcript holds the complete answer that a Host replay
    /// gap dropped during handover (#2565). Returns the timeline cursor when
    /// the row changed, or `None` when it already matched or was absent.
    fn backfill_agent_timeline_assistant_message<'a>(
        &'a self,
        interaction_session_id: &'a AgentInteractionSessionIdV1,
        timeline_epoch: &'a AgentTimelineEpochV1,
        item_id: &'a AgentTimelineItemIdV1,
        markdown: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentTimelineCursorV1>>;

    fn agent_history_hydration_authority<'a>(
        &'a self,
        interaction_session_id: &'a AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, AgentHistoryHydrationAuthorityV1>;

    fn reconcile_agent_history<'a>(
        &'a self,
        snapshot: &'a AgentHistorySnapshotV1,
    ) -> DomainStoreFuture<'a, AgentHistorySnapshotReceiptV1>;

    /// Appends the part of `snapshot` that follows the newest provider message
    /// the timeline already holds, for a [`AgentHistoryHydrationDispositionV1::Continuable`]
    /// timeline. A snapshot that does not reach back to the held conversation
    /// continues it only after a history boundary that marks the gap.
    fn continue_agent_history<'a>(
        &'a self,
        snapshot: &'a AgentHistorySnapshotV1,
    ) -> DomainStoreFuture<'a, AgentHistorySnapshotReceiptV1>;

    fn reconcile_agent_pending_snapshot<'a>(
        &'a self,
        snapshot: &'a AgentPendingSnapshotV1,
    ) -> DomainStoreFuture<'a, AgentTimelineCommitReceiptV1>;

    /// Journals a new turn's input. `origin` is the route a client says it
    /// came from: the person's own message is marked in the same
    /// transaction, so it can lift a goal pause the person caused.
    fn record_agent_turn_intent<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1>;

    fn prepare_agent_continuation_turn<'a>(
        &'a self,
        request: &'a AgentContinueTurnRequestV1,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>>;

    /// Journals a mid-turn steer: the durable user row joins the RUNNING
    /// turn (no TurnStarted row), with the same idempotent effect tracking
    /// and `origin` a turn intent gets.
    fn record_agent_steer_intent<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1> {
        self.record_agent_steer_intent_from(intent, origin, None)
    }

    /// The same steer journal, with the steered row kept as Dure's `notice`
    /// when the input is one, such as a backend link's verified sender.
    fn record_agent_steer_intent_from<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        notice: Option<&'a crate::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1>;

    /// Journals a mid-turn steer for background/non-person traffic (other
    /// agents' messages, remote relays, schedules, or child notices): refuses
    /// with `IdentityConflict` without recording anything when the active turn
    /// already carries a person input so the caller queues it for the next
    /// turn instead of extending the person's turn.
    fn record_agent_background_steer_intent_from<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        notice: Option<&'a crate::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1>;

    /// Resolve commands a previous backend left open before admitting new input.
    fn recover_agent_turn_effects<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        at_ms: i64,
        queues_steers: bool,
    ) -> DomainStoreFuture<'a, ()> {
        self.recover_agent_turn_effects_with_idle(binding, at_ms, queues_steers, false)
    }

    /// An idle provider can disprove a queued start left open by a previous backend.
    fn recover_agent_turn_effects_with_idle<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        at_ms: i64,
        queues_steers: bool,
        provider_idle: bool,
    ) -> DomainStoreFuture<'a, ()>;

    /// Whether `client_message_id` is a queued turn start left `prepared` by a
    /// previous backend process on `binding`.
    fn has_abandoned_queued_start<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _client_message_id: &'a AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async { Ok(false) })
    }

    fn complete_agent_turn_effect<'a>(
        &'a self,
        completion: &'a AgentCompleteTurnEffectV1,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1> {
        self.complete_agent_turn_effect_with_admission(completion, None)
    }

    /// A background steer can outlive its sender. The store owns its
    /// fallback on refusal, even if the input never waited in the queue.
    fn complete_agent_background_steer<'a>(
        &'a self,
        completion: &'a AgentCompleteTurnEffectV1,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1>;

    fn complete_agent_turn_effect_with_admission<'a>(
        &'a self,
        completion: &'a AgentCompleteTurnEffectV1,
        deferred: Option<AgentTurnAdmission>,
    ) -> DomainStoreFuture<'a, AgentTurnEffectReceiptV1>;

    /// Whether the agent's conversation runs in its provider's cloud.
    fn agent_runs_in_cloud<'a>(&'a self, agent_id: &'a AgentIdV1) -> DomainStoreFuture<'a, bool>;

    /// Keeps the person's Stop of the turn `request` names, while that turn
    /// runs on the request's runtime
    /// ([`AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1`]). False when it no longer
    /// runs, or its Stop was kept before.
    fn record_agent_turn_stop_asked<'a>(
        &'a self,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> DomainStoreFuture<'a, bool>;

    fn prepare_agent_pending_answer<'a>(
        &'a self,
        intent: &'a AgentPendingAnswerIntentV1,
    ) -> DomainStoreFuture<'a, AgentPendingAnswerReceiptV1>;

    fn complete_agent_pending_answer<'a>(
        &'a self,
        completion: &'a AgentCompletePendingAnswerV1,
    ) -> DomainStoreFuture<'a, AgentPendingAnswerReceiptV1>;

    fn read_agent_timeline<'a>(
        &'a self,
        request: &'a AgentTimelineReadRequestV1,
    ) -> DomainStoreFuture<'a, AgentTimelineReadV1>;

    /// [`Self::read_agent_timeline`] as a client shows it: the row of a
    /// message its sender deleted says so in the message's place, without
    /// its words (#5097). What acts on the conversation reads the other.
    fn read_agent_timeline_shown<'a>(
        &'a self,
        request: &'a AgentTimelineReadRequestV1,
    ) -> DomainStoreFuture<'a, AgentTimelineReadV1>;
}

fn validate_schema(schema_version: u16) -> Result<(), DomainStoreErrorV1> {
    if schema_version != AGENT_TIMELINE_SCHEMA_VERSION_V1 {
        return invalid("schemaVersion", "unsupported Agent timeline schema");
    }
    Ok(())
}

fn bounded_text(field: &'static str, value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.len() > MAX_AGENT_TIMELINE_TEXT_BYTES_V1 || value.contains('\0') {
        return invalid(field, "must be bounded and free of NUL bytes");
    }
    Ok(())
}

fn bounded_tool_name(field: &'static str, value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.is_empty()
        || value.len() > MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1
        || value.contains('\0')
    {
        return invalid(
            field,
            "must be non-empty, within 512 bytes, and free of NUL bytes",
        );
    }
    Ok(())
}

/// Reduces a provider-supplied tool title to a single-line, non-empty label
/// within [`MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1`] on a UTF-8 char boundary.
pub fn normalize_agent_timeline_tool_name(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Tool");
    let cleaned: String = first_line.chars().filter(|ch| *ch != '\0').collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Tool".to_string();
    }
    if trimmed.len() <= MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1 {
        return trimmed.to_string();
    }
    let ellipsis = '…';
    let max_prefix = MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1 - ellipsis.len_utf8();
    let mut end = max_prefix.min(trimmed.len());
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ellipsis}", &trimmed[..end])
}

fn bounded_optional_json(
    field: &'static str,
    value: Option<&Value>,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(value) = value {
        bounded_json(field, value)?;
    }
    Ok(())
}

fn bounded_json(field: &'static str, value: &Value) -> Result<(), DomainStoreErrorV1> {
    let bytes = serde_json::to_vec(value).map_err(|error| DomainStoreErrorV1::InvalidRecord {
        field,
        reason: error.to_string(),
    })?;
    if bytes.len() > MAX_AGENT_TIMELINE_JSON_BYTES_V1 {
        return invalid(field, "exceeds the bounded JSON size");
    }
    Ok(())
}

fn timestamp(field: &'static str, value: i64) -> Result<(), DomainStoreErrorV1> {
    non_negative(field, value)
}

fn non_negative(field: &'static str, value: i64) -> Result<(), DomainStoreErrorV1> {
    if value < 0 {
        return invalid(field, "must be non-negative");
    }
    Ok(())
}

fn positive(field: &'static str, value: i64) -> Result<(), DomainStoreErrorV1> {
    if value < 1 {
        return invalid(field, "must be positive");
    }
    Ok(())
}

fn invalid<T>(field: &'static str, reason: &'static str) -> Result<T, DomainStoreErrorV1> {
    Err(DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_cloud_turn_names_a_cause_of_dures_own_by_code() {
        let restarted = CodexCloudContactLostV1::followed(CodexCloudContactLostV1::RESTARTED);
        assert_eq!(restarted.cause_code.as_deref(), Some("restarted"));
        let mut stored = serde_json::to_value(&restarted).unwrap();
        assert_eq!(stored["cause"], CodexCloudContactLostV1::RESTARTED);
        // What Codex reported stays in its own words, as in an older record.
        let reported = CodexCloudContactLostV1::new("Codex CLI ended with exit status: 1.", true);
        assert_eq!(reported.cause_code, None);
        stored.as_object_mut().unwrap().remove("cause_code");
        let older: CodexCloudContactLostV1 = serde_json::from_value(stored).unwrap();
        assert_eq!(older.cause_code, None);
        assert_eq!(older.reason, restarted.reason);
    }

    #[test]
    fn lost_acknowledgements_are_classified_by_error_code_only() {
        for receipt in [
            serde_json::json!({"errorCode": "agent_conversation_turn_unconfirmed"}),
            serde_json::json!({"errorCode": "agent_conversation_turn_unconfirmed", "provider": "terminal"}),
            serde_json::json!({"errorCode": "agent_conversation_turn_unconfirmed", "provider": "cloud"}),
        ] {
            assert!(agent_input_is_unconfirmed(Some(&receipt)));
        }
        for receipt in [
            serde_json::json!({"errorCode": "turn_not_running"}),
            serde_json::json!({"message": "agent_conversation_turn_unconfirmed"}),
            serde_json::json!({"errorCode": null}),
        ] {
            assert!(!agent_input_is_unconfirmed(Some(&receipt)));
        }
        assert!(!agent_input_is_unconfirmed(None));
    }

    /// A provider's refusal or failure is an answer, whatever its code
    /// (#4797).
    #[test]
    fn only_a_code_of_a_lost_answer_is_unanswered() {
        for code in ["agent_conversation_turn_unconfirmed", "steer_unanswered"] {
            assert!(
                agent_input_is_unanswered(Some(&serde_json::json!({ "errorCode": code }))),
                "{code}"
            );
        }
        for code in [
            "claude_dch1",
            "turn_busy",
            "steer_unsupported",
            "provider_failed",
        ] {
            assert!(
                !agent_input_is_unanswered(Some(&serde_json::json!({ "errorCode": code }))),
                "{code}"
            );
        }
        assert!(!agent_input_is_unanswered(Some(
            &serde_json::json!({ "acceptedEventSequence": 1 })
        )));
        assert!(!agent_input_is_unanswered(None));
    }

    /// A provider that says no more than the HTTP status: 402 is the
    /// account out of credits and 429 its rate limit, both limits another
    /// account moves past (#3246); only 401 is a sign-out.
    #[test]
    fn an_http_status_names_the_accounts_limit_or_sign_out() {
        for (status, reason) in [
            (Some(401), AgentTurnFailureReasonV1::AuthenticationFailed),
            (Some(402), AgentTurnFailureReasonV1::UsageLimit),
            (Some(429), AgentTurnFailureReasonV1::RateLimit),
            (Some(403), AgentTurnFailureReasonV1::ProviderError),
            (Some(500), AgentTurnFailureReasonV1::ProviderError),
            (None, AgentTurnFailureReasonV1::ProviderError),
        ] {
            assert_eq!(
                AgentTurnFailureReasonV1::from_http_status(status),
                reason,
                "{status:?}"
            );
        }
    }

    fn binding() -> AgentInteractionBindingV1 {
        AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "credential-a".into(),
                credential_generation: Some("generation-a".into()),
            },
            provider_conversation_ref: None,
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-1".into(),
                provider_epoch: "epoch-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn a_replacement_onto_another_conversation_opens_its_own_timeline_epoch() {
        let mut source = binding();
        source.provider_conversation_ref = Some("conversation-before-clear".into());
        let target = AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-2".into(),
            provider_epoch: "epoch-2".into(),
        };

        for continuing in [None, Some("conversation-before-clear")] {
            assert_eq!(
                source
                    .replacement_timeline_epoch(continuing, &target)
                    .unwrap(),
                source.timeline_epoch,
                "a replacement that continues the conversation keeps its timeline",
            );
        }

        let cleared = source
            .replacement_timeline_epoch(Some("conversation-after-clear"), &target)
            .unwrap();
        assert_ne!(cleared, source.timeline_epoch);
        assert_eq!(
            source
                .replacement_timeline_epoch(Some("conversation-after-clear"), &target)
                .unwrap(),
            cleared,
            "a replayed replacement names the same epoch",
        );
        let other_target = AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-3".into(),
            provider_epoch: "epoch-3".into(),
        };
        assert_ne!(
            source
                .replacement_timeline_epoch(Some("conversation-after-clear"), &other_target)
                .unwrap(),
            cleared,
            "each replacement opens its own epoch",
        );

        // A binding whose runtime never learned its conversation holds no
        // provider history to continue, so a resumed conversation opens one.
        let unbound = binding();
        assert_ne!(
            unbound
                .replacement_timeline_epoch(Some("conversation-after-clear"), &target)
                .unwrap(),
            unbound.timeline_epoch,
        );
        assert_eq!(
            unbound.replacement_timeline_epoch(None, &target).unwrap(),
            unbound.timeline_epoch,
        );
    }

    #[test]
    fn read_pages_and_provider_payloads_are_bounded() {
        let session = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
        assert!(
            AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: session,
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1 + 1,
            }
            .validate()
            .is_err()
        );
        assert!(
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.fake".into(),
                kind: "oversized".into(),
                value: Value::String("x".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1)),
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn an_oversized_body_fits_by_dropping_tool_payloads_and_clipping_text() {
        let large = "x".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1);
        let half = "x".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1 / 2);
        let tool = |input: Option<&str>, output: Option<&str>| AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "write".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: input.map(Value::from),
            output: output.map(Value::from),
        };
        let fits = tool(Some("small"), Some("small"));
        assert_eq!(fits.clone().fitted(), fits);
        // An oversized multiline tool name clips to 512 bytes while preserving
        // both input and output payloads.
        let long_name = format!("python3 -c '\n{}\n'", "한".repeat(400));
        let mut oversized_name_tool = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-long".into(),
            name: long_name.clone(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(Value::from("small-in")),
            output: Some(Value::from("small-out")),
        };
        assert!(oversized_name_tool.validate().is_err());
        let fitted_tool = oversized_name_tool.clone().fitted();
        fitted_tool.validate().unwrap();
        let AgentTimelineItemBodyV1::Tool {
            name: fitted_name,
            input: fitted_input,
            output: fitted_output,
            ..
        } = fitted_tool
        else {
            panic!("expected tool body");
        };
        assert!(fitted_name.len() <= MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1);
        assert!(!fitted_name.contains('\n'));
        assert_eq!(fitted_input, Some(Value::from("small-in")));
        assert_eq!(fitted_output, Some(Value::from("small-out")));

        oversized_name_tool.normalize_legacy_tool_name();
        oversized_name_tool.validate().unwrap();
        // A tool keeps its call and drops its input, then its output, then
        // both, also when each fits alone but not together.
        for (body, expected) in [
            (tool(Some(&large), Some("small")), tool(None, Some("small"))),
            (tool(Some("small"), Some(&large)), tool(Some("small"), None)),
            (tool(Some(&large), Some(&large)), tool(None, None)),
            (tool(Some(&half), Some(&half)), tool(None, Some(&half))),
            (tool(Some(&large), None), tool(None, None)),
        ] {
            assert!(body.validate().is_err());
            assert_eq!(body.fitted(), expected);
        }
        // Text keeps its beginning, marked as clipped, on a character
        // boundary, however much its JSON encoding grows.
        for text in [
            "한".repeat(MAX_AGENT_TIMELINE_TEXT_BYTES_V1 / 3),
            "\"".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1 - 1024),
            "\u{1}".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1),
        ] {
            for body in [
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown: text.clone(),
                },
                AgentTimelineItemBodyV1::Reasoning { text: text.clone() },
            ] {
                assert!(body.validate().is_err());
                let fitted = body.fitted();
                fitted.validate().unwrap();
                let (AgentTimelineItemBodyV1::Message { markdown: kept, .. }
                | AgentTimelineItemBodyV1::Reasoning { text: kept }) = &fitted
                else {
                    panic!("text body changed kind: {fitted:?}");
                };
                let kept = kept.strip_suffix('…').unwrap();
                assert!(kept.len() >= 1024 && text.starts_with(kept));
            }
        }
        // What clipping can't fix comes back unchanged, still invalid.
        for body in [
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "\0".into(),
            },
            AgentTimelineItemBodyV1::Plan {
                value: Value::from(large.clone()),
            },
        ] {
            assert_eq!(body.clone().fitted(), body);
            assert!(body.validate().is_err());
        }
    }

    #[test]
    fn provider_reference_may_advance_without_weakening_runtime_authority() {
        let source = binding();
        let mut established = source.clone();
        established.provider_conversation_ref = Some("session-1".into());
        established.binding_revision = 2;
        established.updated_at_ms = 2;
        established.history_complete = false;
        assert!(source.same_runtime_authority(&established));
        assert!(!source.same_history_authority(&established));

        let mut completed = established.clone();
        completed.history_complete = true;
        completed.updated_at_ms = 3;
        assert!(established.same_history_authority(&completed));

        let mut changed_provider_conversation = established.clone();
        changed_provider_conversation.provider_conversation_ref = Some("session-2".into());
        assert!(!established.same_runtime_authority(&changed_provider_conversation));

        let mut changed_credential = established.clone();
        changed_credential.execution_profile = AgentExecutionProfileV1::ProviderDefault;
        assert!(!source.same_runtime_authority(&changed_credential));

        let mut changed_runtime = established;
        changed_runtime.runtime.runtime_generation = "runtime-2".into();
        assert!(!source.same_runtime_authority(&changed_runtime));
    }
}
