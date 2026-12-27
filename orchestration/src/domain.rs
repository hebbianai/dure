//! Canonical durable workflow and interaction model.

pub mod graph;

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

pub const INTERACTION_SCHEMA_VERSION: u16 = 1;
pub const MAX_REFERENCE_BYTES: usize = 256;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
pub const MAX_TITLE_BYTES: usize = 512;
pub const MAX_MARKDOWN_BYTES: usize = 64 * 1024;
pub const MAX_TEXT_ANSWER_BYTES: usize = 16 * 1024;
pub const MAX_TASK_INSTRUCTIONS_BYTES: usize = 16 * 1024;
pub const MAX_AUDIENCE_MEMBERS: usize = 64;
pub const MAX_ROLES_PER_PARTICIPANT: usize = 16;
pub const MAX_CAPABILITIES_PER_PARTICIPANT: usize = 16;
pub const MAX_SELECT_OPTIONS: usize = 64;
/// A sender's label is at most 64 characters of up to four bytes each.
pub const MAX_SENDER_LABEL_BYTES: usize = 256;
/// A replace key is at most 64 characters of up to four bytes each.
pub const MAX_REPLACE_KEY_BYTES: usize = 256;
/// A remote sender's backend profile: a profile ID's bound.
pub const MAX_REMOTE_PROFILE_BYTES: usize = 64;
/// A remote sender's Agent ID: a durable ID's bound.
pub const MAX_REMOTE_AGENT_ID_BYTES: usize = 160;
/// A remote sender's Run name: an agent name's bound.
pub const MAX_REMOTE_AGENT_NAME_BYTES: usize = 64;
/// An ID a channel origin names: the team store's bound for its IDs.
pub const MAX_ORIGIN_ID_BYTES: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationError {
    pub field: &'static str,
    pub code: &'static str,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.field, self.code)
    }
}

impl std::error::Error for ValidationError {}

macro_rules! bounded_reference {
    ($name:ident, $field:literal) => {
        #[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
                let value = value.into();
                validate_reference($field, &value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub(crate) fn validate(&self) -> Result<(), ValidationError> {
                validate_reference($field, &self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

bounded_reference!(RunId, "runId");
bounded_reference!(TaskId, "taskId");
bounded_reference!(DispatchId, "dispatchId");
bounded_reference!(InteractionId, "interactionId");
bounded_reference!(DeliveryReceiptId, "deliveryReceiptId");
bounded_reference!(WakeEffectRef, "wake.effectRef");
bounded_reference!(WakeReasonCode, "wake.reasonCode");
bounded_reference!(MembershipRef, "membershipRef");
bounded_reference!(WorkspaceId, "workspaceId");
bounded_reference!(TenantRef, "tenantRef");
bounded_reference!(ParticipantRef, "participantRef");
bounded_reference!(RoleRef, "roleRef");
bounded_reference!(CapabilityRef, "capabilityRef");
bounded_reference!(OptionId, "optionId");
bounded_reference!(WorkerEndpointRef, "workerEndpointRef");
bounded_reference!(SessionIdentityRef, "sessionIdentityRef");
bounded_reference!(InstallRootRef, "installRootRef");
bounded_reference!(IntegrationVersion, "integrationVersion");
bounded_reference!(IntegrationChannel, "integrationChannel");
bounded_reference!(WorkflowKindRef, "workflowKindRef");
bounded_reference!(RuntimeRef, "runtimeRef");
bounded_reference!(TargetReferenceRef, "targetReference");
bounded_reference!(SessionRef, "session.sessionId");
bounded_reference!(ProviderRef, "session.providerId");
bounded_reference!(RunnerPrincipalRef, "session.runnerPrincipal");
bounded_reference!(RunnerInstanceRef, "session.runnerInstance");
bounded_reference!(ChannelEpochRef, "session.channelEpoch");
bounded_reference!(HostInstanceRef, "session.hostInstanceId");
bounded_reference!(TerminalEpochRef, "session.terminalEpoch");
bounded_reference!(SenderAgentRef, "sender.agent");

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Sha256Digest(String);

impl Sha256Digest {
    pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
        let value = value.into();
        let valid = value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'));
        if !valid {
            return Err(invalid("sha256Digest", "invalid"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn validate(&self) -> Result<(), ValidationError> {
        Self::new(self.0.clone()).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Generation(u64);

impl Generation {
    pub fn new(value: u64) -> Result<Self, ValidationError> {
        if value == 0 {
            return Err(invalid("generation", "must_be_positive"));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub(crate) fn validate(self) -> Result<(), ValidationError> {
        Self::new(self.0).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Revision(u64);

impl Revision {
    pub const INITIAL: Self = Self(1);

    pub fn new(value: u64) -> Result<Self, ValidationError> {
        if value == 0 {
            return Err(invalid("revision", "must_be_positive"));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub(crate) fn validate(self) -> Result<(), ValidationError> {
        Self::new(self.0).map(|_| ())
    }

    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct EventCursor(u64);

impl EventCursor {
    pub const BEGINNING: Self = Self(0);

    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthorityScope {
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_ref: Option<TenantRef>,
}

impl AuthorityScope {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.workspace_id.validate()?;
        if let Some(tenant_ref) = &self.tenant_ref {
            tenant_ref.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteractionTarget {
    pub authority: AuthorityScope,
    pub run_id: RunId,
    pub task_id: TaskId,
    pub dispatch_id: DispatchId,
    pub generation: Generation,
}

impl InteractionTarget {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.authority.validate()?;
        self.run_id.validate()?;
        self.task_id.validate()?;
        self.dispatch_id.validate()?;
        self.generation.validate()
    }
}

/// Exact, transport-neutral generation receipt for one worker session.
///
/// The fields are opaque fencing evidence. The core never interprets them as
/// local paths, SSH identities, runtime-specific state, or provider semantics.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerSessionGeneration {
    pub session_id: SessionRef,
    pub workspace_id: WorkspaceId,
    pub provider_id: ProviderRef,
    pub runner_principal: RunnerPrincipalRef,
    pub runner_instance: RunnerInstanceRef,
    pub channel_epoch: ChannelEpochRef,
    pub host_instance_id: HostInstanceRef,
    pub terminal_epoch: TerminalEpochRef,
}

impl WorkerSessionGeneration {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.session_id.validate()?;
        self.workspace_id.validate()?;
        self.provider_id.validate()?;
        self.runner_principal.validate()?;
        self.runner_instance.validate()?;
        self.channel_epoch.validate()?;
        self.host_instance_id.validate()?;
        self.terminal_epoch.validate()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunTaskSpec {
    pub summary: String,
    pub instructions: String,
}

impl RunTaskSpec {
    pub fn validate(&self) -> Result<(), ValidationError> {
        validate_plain_text("task.summary", &self.summary, MAX_TITLE_BYTES, false)?;
        if self.instructions.is_empty() || self.instructions.len() > MAX_TASK_INSTRUCTIONS_BYTES {
            return Err(invalid("task.instructions", "size_out_of_bounds"));
        }
        validate_control_free("task.instructions", &self.instructions, true)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerEndpoint {
    pub endpoint_ref: WorkerEndpointRef,
    pub participant: ParticipantRef,
    pub session_identity: SessionIdentityRef,
    pub generation: Generation,
    pub delivery_capability: CapabilityRef,
    pub acknowledgement_capability: CapabilityRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_capability: Option<CapabilityRef>,
    pub integration_receipt: IntegrationCapabilityReceipt,
}

impl WorkerEndpoint {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.endpoint_ref.validate()?;
        self.participant.validate()?;
        self.session_identity.validate()?;
        self.generation.validate()?;
        self.delivery_capability.validate()?;
        self.acknowledgement_capability.validate()?;
        if let Some(wake_capability) = &self.wake_capability {
            wake_capability.validate()?;
        }
        self.integration_receipt.validate()?;
        if !self
            .integration_receipt
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "event_cursor_v1")
            || !self
                .integration_receipt
                .capabilities
                .iter()
                .any(|capability| capability.as_str() == "idempotent_delivery_receipt_v1")
        {
            return Err(invalid(
                "workerEndpoint.integrationReceipt",
                "capability_missing",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCapabilityReceipt {
    pub install_root_ref: InstallRootRef,
    pub version: IntegrationVersion,
    pub digest: Sha256Digest,
    pub channel: IntegrationChannel,
    pub capabilities: Vec<CapabilityRef>,
}

impl IntegrationCapabilityReceipt {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.install_root_ref.validate()?;
        self.version.validate()?;
        self.digest.validate()?;
        self.channel.validate()?;
        validate_unique_bounded(
            "integrationReceipt.capabilities",
            &self.capabilities,
            MAX_CAPABILITIES_PER_PARTICIPANT,
            CapabilityRef::validate,
        )?;
        if self.capabilities.is_empty() {
            return Err(invalid(
                "integrationReceipt.capabilities",
                "size_out_of_bounds",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerEndpointFence {
    pub endpoint_ref: WorkerEndpointRef,
    pub session_identity: SessionIdentityRef,
    pub generation: Generation,
    pub delivery_capability: CapabilityRef,
    pub acknowledgement_capability: CapabilityRef,
}

impl WorkerEndpointFence {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.endpoint_ref.validate()?;
        self.session_identity.validate()?;
        self.generation.validate()?;
        self.delivery_capability.validate()?;
        self.acknowledgement_capability.validate()
    }

    pub fn matches(&self, endpoint: &WorkerEndpoint) -> bool {
        self.endpoint_ref == endpoint.endpoint_ref
            && self.session_identity == endpoint.session_identity
            && self.generation == endpoint.generation
            && self.delivery_capability == endpoint.delivery_capability
            && self.acknowledgement_capability == endpoint.acknowledgement_capability
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudienceGrant {
    pub membership_ref: MembershipRef,
    pub participant: ParticipantRef,
    #[serde(default)]
    pub roles: Vec<RoleRef>,
    pub capabilities: Vec<CapabilityRef>,
    pub delivery_capability: CapabilityRef,
}

impl AudienceGrant {
    fn validate(&self, author: &ParticipantRef) -> Result<(), ValidationError> {
        self.membership_ref.validate()?;
        self.participant.validate()?;
        validate_unique_bounded(
            "audience.roles",
            &self.roles,
            MAX_ROLES_PER_PARTICIPANT,
            RoleRef::validate,
        )?;
        validate_unique_bounded(
            "audience.capabilities",
            &self.capabilities,
            MAX_CAPABILITIES_PER_PARTICIPANT,
            CapabilityRef::validate,
        )?;
        self.delivery_capability.validate()?;
        if !self.grants(&self.delivery_capability) {
            return Err(invalid("audience.deliveryCapability", "capability_missing"));
        }
        if &self.participant != author && self.roles.is_empty() {
            return Err(invalid("audience.roles", "membership_role_required"));
        }
        Ok(())
    }

    pub fn grants(&self, capability: &CapabilityRef) -> bool {
        self.capabilities.contains(capability)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Audience {
    pub grants: Vec<AudienceGrant>,
}

impl Audience {
    pub fn validate(&self, author: &ParticipantRef) -> Result<(), ValidationError> {
        if self.grants.is_empty() || self.grants.len() > MAX_AUDIENCE_MEMBERS {
            return Err(invalid("audience", "size_out_of_bounds"));
        }
        let mut participants = BTreeSet::new();
        for grant in &self.grants {
            grant.validate(author)?;
            if !participants.insert(grant.participant.clone()) {
                return Err(invalid("audience", "duplicate_participant"));
            }
        }
        Ok(())
    }

    pub fn grant_for(&self, participant: &ParticipantRef) -> Option<&AudienceGrant> {
        self.grants
            .iter()
            .find(|grant| &grant.participant == participant)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagePurpose {
    Update,
    CompletionReport,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectOption {
    pub id: OptionId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_markdown: Option<String>,
}

impl SelectOption {
    fn validate(&self) -> Result<(), ValidationError> {
        self.id.validate()?;
        validate_plain_text(
            "response.options.label",
            &self.label,
            MAX_TITLE_BYTES,
            false,
        )?;
        if let Some(description) = &self.description_markdown {
            validate_markdown("response.options.descriptionMarkdown", description)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ResponseSpec {
    Text {
        min_bytes: usize,
        max_bytes: usize,
    },
    Select {
        options: Vec<SelectOption>,
        min_selections: usize,
        max_selections: usize,
    },
}

impl ResponseSpec {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::Text {
                min_bytes,
                max_bytes,
            } => {
                if *max_bytes == 0 || *max_bytes > MAX_TEXT_ANSWER_BYTES || min_bytes > max_bytes {
                    return Err(invalid("response.text", "bounds_invalid"));
                }
            }
            Self::Select {
                options,
                min_selections,
                max_selections,
            } => {
                if options.is_empty() || options.len() > MAX_SELECT_OPTIONS {
                    return Err(invalid("response.options", "size_out_of_bounds"));
                }
                if min_selections > max_selections
                    || *max_selections > options.len()
                    || *max_selections == 0
                {
                    return Err(invalid("response.select", "bounds_invalid"));
                }
                let mut option_ids = BTreeSet::new();
                for option in options {
                    option.validate()?;
                    if !option_ids.insert(option.id.clone()) {
                        return Err(invalid("response.options", "duplicate_option_id"));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn validate_answer(&self, answer: &DecisionAnswer) -> Result<(), ValidationError> {
        match (self, answer) {
            (
                Self::Text {
                    min_bytes,
                    max_bytes,
                },
                DecisionAnswer::Text { value },
            ) => {
                validate_control_free("answer.value", value, true)?;
                let size = value.len();
                if size < *min_bytes || size > *max_bytes {
                    return Err(invalid("answer.value", "size_out_of_bounds"));
                }
            }
            (
                Self::Select {
                    options,
                    min_selections,
                    max_selections,
                },
                DecisionAnswer::Select { option_ids },
            ) => {
                if option_ids.len() < *min_selections || option_ids.len() > *max_selections {
                    return Err(invalid("answer.optionIds", "selection_count_out_of_bounds"));
                }
                let allowed: BTreeSet<_> = options.iter().map(|option| &option.id).collect();
                let mut selected = BTreeSet::new();
                for option_id in option_ids {
                    option_id.validate()?;
                    if !allowed.contains(option_id) {
                        return Err(invalid("answer.optionIds", "unknown_option"));
                    }
                    if !selected.insert(option_id) {
                        return Err(invalid("answer.optionIds", "duplicate_option"));
                    }
                }
            }
            _ => return Err(invalid("answer", "response_kind_mismatch")),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum DecisionAnswer {
    Text { value: String },
    Select { option_ids: Vec<OptionId> },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchState {
    Active,
    Blocked,
    Completed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DispatchDeadline {
    pub due_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue_event_cursor: Option<EventCursor>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DispatchRecord {
    pub coordinator_grant: AudienceGrant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DispatchDeadline>,
    pub target: InteractionTarget,
    pub revision: Revision,
    pub state: DispatchState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<InteractionId>,
    pub interaction_capability: CapabilityRef,
    pub completion_capability: CapabilityRef,
    pub worker_endpoint: WorkerEndpoint,
}

impl DispatchRecord {
    pub fn validate(&self) -> Result<(), ValidationError> {
        Audience {
            grants: vec![self.coordinator_grant.clone()],
        }
        .validate(&self.worker_endpoint.participant)?;
        if let Some(deadline) = &self.deadline {
            validate_timestamp("deadline.dueAtMs", deadline.due_at_ms)?;
        }
        self.target.validate()?;
        self.revision.validate()?;
        self.interaction_capability.validate()?;
        self.completion_capability.validate()?;
        self.worker_endpoint.validate()?;
        if self.worker_endpoint.generation != self.target.generation {
            return Err(invalid("dispatch.workerEndpoint", "generation_mismatch"));
        }
        match (self.state, &self.blocked_by) {
            (DispatchState::Blocked, Some(interaction_id)) => interaction_id.validate(),
            (DispatchState::Active | DispatchState::Completed, None) => Ok(()),
            _ => Err(invalid("dispatch.blockedBy", "state_mismatch")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerRecord {
    pub answered_by: ParticipantRef,
    pub answer: DecisionAnswer,
    pub answered_at_ms: i64,
    pub idempotency_key: String,
    /// Who the answer was given for, as the hosting service recorded it, the
    /// way a Message records its sender. `answered_by` is the participant
    /// the Decision's audience grants, which is the same for the lead and
    /// for a person answering in the app. Answers recorded without one, and
    /// every answer recorded before answers had senders, have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<InteractionSender>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum DecisionState {
    Open,
    Answered { receipt: Box<AnswerRecord> },
}

/// Who an interaction was sent for, as the hosting service recorded it. The
/// author stays the participant the inbox addresses. `agent` is the Agent the
/// service resolved from the Session the sender reported, never a value a
/// request names; `label` is the sender's own text. Neither is an
/// authenticated identity: a process can report any Session. `replace_key`
/// names a stream of the sender's Messages, such as a status it keeps
/// updating, in which only the newest unread one matters
/// (`InteractionRecord::supersedes`). `remote` is an agent on another
/// backend, as the service's link to that backend read it (#1799); never a
/// value a request names, and never beside `agent`. `origin` is where the
/// Message came from on this backend, such as a channel that mentioned the
/// agent (#2651), as the service read it from its own records; never a value
/// a request names, and never beside `agent` or `remote`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteractionSender {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<SenderAgentRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteSender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<SenderOrigin>,
}

/// Child delivery settles this group explicitly. Two requests can be open
/// at once, so opening one is not evidence that another was replaced.
pub const CHILD_REQUEST_KEY_PREFIX: &str = "dure.child-request.";

impl InteractionSender {
    pub fn replaces_on_open(&self, id: &InteractionId) -> bool {
        self.agent.is_some()
            && !(id.as_str().starts_with("message.child-result.")
                && self
                    .replace_key
                    .as_deref()
                    .is_some_and(|key| key.starts_with(CHILD_REQUEST_KEY_PREFIX)))
    }

    /// A Message that came from `origin`, with the label a client that
    /// doesn't read `origin` shows, which also groups its Messages. It names
    /// no Agent: a Message from it is never a repeat of another
    /// ([`InteractionRecord::supersedes`]).
    #[must_use]
    pub fn from_origin(origin: SenderOrigin) -> Self {
        Self {
            agent: None,
            label: Some(origin.label().to_owned()),
            replace_key: None,
            remote: None,
            origin: Some(origin),
        }
    }

    /// An agent on another backend, as a link read it, with the label a
    /// client that doesn't read `remote` shows, which also groups its
    /// Messages ([`SenderSelector`]).
    #[must_use]
    pub fn remote(remote: RemoteSender) -> Self {
        Self {
            agent: None,
            label: Some(remote.label()),
            replace_key: None,
            remote: Some(remote),
            origin: None,
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.agent.is_none()
            && self.label.is_none()
            && self.replace_key.is_none()
            && self.remote.is_none()
            && self.origin.is_none()
        {
            return Err(invalid("sender", "empty"));
        }
        if let Some(origin) = &self.origin {
            if self.agent.is_some() || self.remote.is_some() || self.replace_key.is_some() {
                return Err(invalid("sender.origin", "beside_sender"));
            }
            if self.label.as_deref() != Some(origin.label()) {
                return Err(invalid("sender.label", "not_the_origins"));
            }
            origin.validate()?;
        }
        if let Some(agent) = &self.agent {
            agent.validate()?;
        }
        if let Some(remote) = &self.remote {
            if self.agent.is_some() {
                return Err(invalid("sender.remote", "beside_agent"));
            }
            remote.validate()?;
        }
        if let Some(label) = &self.label {
            validate_plain_text("sender.label", label, MAX_SENDER_LABEL_BYTES, false)?;
        }
        if let Some(key) = &self.replace_key {
            validate_plain_text("sender.replaceKey", key, MAX_REPLACE_KEY_BYTES, false)?;
        }
        Ok(())
    }

    /// An answer's sender: any valid sender without a replace key, since an
    /// answer replaces nothing.
    pub fn validate_for_answer(&self) -> Result<(), ValidationError> {
        self.validate()?;
        if self.replace_key.is_some() {
            return Err(invalid("sender.replaceKey", "unsupported"));
        }
        Ok(())
    }
}

/// An agent on another backend that a Message is from, as the backend that
/// delivered it read it over its own link there (#1799). Its profile, ID and
/// name are text from another machine: bounded and checked when recorded,
/// and never resolved against this backend's own agents. It names no
/// authenticated identity either. A Message relayed here by a computer has
/// none: this backend can't tell that computer from any process of its own
/// user, so a relayed sender is a label, a claim.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteSender {
    /// This backend's profile of the backend it came from.
    pub profile_id: String,
    pub agent_id: String,
    /// The agent's Run name there, when that backend gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl RemoteSender {
    pub fn validate(&self) -> Result<(), ValidationError> {
        let profile = self.profile_id.as_bytes();
        if profile.is_empty()
            || profile.len() > MAX_REMOTE_PROFILE_BYTES
            || !(profile[0].is_ascii_lowercase() || profile[0].is_ascii_digit())
            || !profile[profile.len() - 1].is_ascii_alphanumeric()
            || !profile.iter().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
        {
            return Err(invalid("sender.remote.profileId", "invalid"));
        }
        let agent = self.agent_id.as_bytes();
        if agent.is_empty()
            || agent.len() > MAX_REMOTE_AGENT_ID_BYTES
            || !agent[0].is_ascii_alphanumeric()
            || !agent.iter().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-')
            })
        {
            return Err(invalid("sender.remote.agentId", "invalid"));
        }
        if let Some(name) = &self.name {
            let name = name.as_bytes();
            if name.is_empty()
                || name.len() > MAX_REMOTE_AGENT_NAME_BYTES
                || !name[0].is_ascii_alphanumeric()
                || !name.iter().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/')
                })
            {
                return Err(invalid("sender.remote.name", "invalid"));
            }
        }
        Ok(())
    }

    /// What a client that doesn't read `remote` shows, which also groups its
    /// Messages: an agent on its backend, by this backend's own profile ID.
    /// Nothing the other machine chose: an inbox's wake writes its senders'
    /// labels to the agent's terminal, so the agent's ID and name stay in
    /// `remote`, for a client to show. Every agent of one backend groups
    /// together.
    #[must_use]
    pub fn label(&self) -> String {
        format!("an agent on {}", self.profile_id)
    }
}

/// Where a Message came from on this backend, as the service read it from
/// its own records.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SenderOrigin {
    /// A message in a channel of this backend's personal workspace that
    /// mentions the agent (#2651), as the workspace's route handed it on.
    Channel(ChannelOrigin),
}

impl SenderOrigin {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::Channel(channel) => channel.validate(),
        }
    }

    /// What a client that doesn't read the origin shows, which also groups
    /// its Messages: this backend's own words, never a name anyone chose.
    /// An inbox's wake writes its senders' labels to the agent's terminal,
    /// and a channel's name is whatever the person or an agent called it.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Channel(_) => "a channel mention",
        }
    }
}

/// The message of a channel that mentioned the agent, by the IDs of the
/// team store that keeps it: the agent reads it, and its thread, by them,
/// and replies there.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelOrigin {
    /// The workspace.
    pub organization: String,
    /// The channel.
    pub conversation: String,
    /// The message, by its place in the channel.
    pub seq: u64,
    /// The thread it belongs to, by its first message's place.
    pub thread: u64,
    /// What carried it to the agent.
    pub delivery: String,
    /// Whether the person this backend runs for wrote it, through none but
    /// their own agents: a copy for the agent to read. Whose request the
    /// agent's turn works for is the home's record of that turn to say,
    /// and nothing decides by this copy.
    pub by_owner: bool,
}

impl ChannelOrigin {
    pub fn validate(&self) -> Result<(), ValidationError> {
        validate_origin_id("sender.origin.organization", &self.organization)?;
        validate_origin_id("sender.origin.conversation", &self.conversation)?;
        validate_origin_id("sender.origin.delivery", &self.delivery)?;
        if self.seq == 0 || self.thread == 0 || self.thread > self.seq {
            return Err(invalid("sender.origin.seq", "out_of_bounds"));
        }
        Ok(())
    }
}

/// An ID as the team store makes them: an ASCII letter or digit, then
/// letters, digits, `-`, `_`, `.` and `:`.
fn validate_origin_id(field: &'static str, value: &str) -> Result<(), ValidationError> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_ORIGIN_ID_BYTES
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
    {
        return Err(invalid(field, "invalid"));
    }
    Ok(())
}

/// How a newer Message leaves an older unread one with nothing its
/// recipient still needs (`InteractionRecord::supersedes`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Supersession {
    /// The same title and body again.
    Repeat,
    /// The next Message of the same replace key, with any title or body.
    Replacement,
}

/// Whose messages these are, for grouping and selecting an inbox: the
/// resolved Agent when one was recorded, otherwise the sender's label,
/// otherwise unknown. Like the sender, it names no authenticated identity.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SenderSelector {
    Agent(SenderAgentRef),
    Label(String),
    Unknown,
}

impl SenderSelector {
    pub fn of(sender: Option<&InteractionSender>) -> Self {
        match sender {
            Some(InteractionSender {
                agent: Some(agent), ..
            }) => Self::Agent(agent.clone()),
            Some(InteractionSender {
                label: Some(label), ..
            }) => Self::Label(label.clone()),
            _ => Self::Unknown,
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::Agent(agent) => agent.validate(),
            Self::Label(label) => {
                validate_plain_text("sender.label", label, MAX_SENDER_LABEL_BYTES, false)
            }
            Self::Unknown => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteractionCommon {
    pub id: InteractionId,
    pub target: InteractionTarget,
    pub author: ParticipantRef,
    pub audience: Audience,
    pub title: String,
    pub description_markdown: String,
    pub revision: Revision,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<InteractionSender>,
}

impl InteractionCommon {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.id.validate()?;
        self.target.validate()?;
        self.author.validate()?;
        self.audience.validate(&self.author)?;
        self.revision.validate()?;
        validate_plain_text("title", &self.title, MAX_TITLE_BYTES, false)?;
        validate_markdown("descriptionMarkdown", &self.description_markdown)?;
        validate_timestamp("createdAtMs", self.created_at_ms)?;
        if let Some(sender) = &self.sender {
            sender.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum InteractionRecord {
    Message {
        common: InteractionCommon,
        purpose: MessagePurpose,
    },
    Decision {
        common: InteractionCommon,
        response: ResponseSpec,
        reply_capability: CapabilityRef,
        state: DecisionState,
    },
}

impl InteractionRecord {
    pub fn common(&self) -> &InteractionCommon {
        match self {
            Self::Message { common, .. } | Self::Decision { common, .. } => common,
        }
    }

    /// The answer a Decision was given, once it has one.
    pub fn answer(&self) -> Option<&AnswerRecord> {
        match self {
            Self::Decision {
                state: DecisionState::Answered { receipt },
                ..
            } => Some(receipt.as_ref()),
            _ => None,
        }
    }

    /// Whether this Message supersedes `earlier`, and how. Both come from the
    /// same sender (the same Agent, label and replace key) with an Agent the
    /// service resolved from its Session, and go to the same Dispatch for
    /// the same purpose. A repeat has the same title and body; a replacement
    /// carries a replace key and may say anything. A sender with a label
    /// alone never supersedes.
    pub fn supersedes(&self, earlier: &Self) -> Option<Supersession> {
        let (
            Self::Message { common, purpose },
            Self::Message {
                common: earlier_common,
                purpose: earlier_purpose,
            },
        ) = (self, earlier)
        else {
            return None;
        };
        let sender = common
            .sender
            .as_ref()
            .filter(|sender| sender.replaces_on_open(&common.id))?;
        if common.sender != earlier_common.sender
            || common.id == earlier_common.id
            || purpose != earlier_purpose
            || common.target != earlier_common.target
        {
            return None;
        }
        if common.title == earlier_common.title
            && common.description_markdown == earlier_common.description_markdown
        {
            Some(Supersession::Repeat)
        } else {
            sender
                .replace_key
                .as_ref()
                .map(|_| Supersession::Replacement)
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        self.common().validate()?;
        if let Self::Decision {
            common,
            response,
            reply_capability,
            state,
        } = self
        {
            response.validate()?;
            reply_capability.validate()?;
            if !common
                .audience
                .grants
                .iter()
                .any(|grant| grant.grants(reply_capability))
            {
                return Err(invalid("audience", "reply_capability_missing"));
            }
            if let DecisionState::Answered { receipt } = state {
                receipt.answered_by.validate()?;
                if let Some(sender) = &receipt.sender {
                    sender.validate_for_answer()?;
                }
                validate_idempotency_key(&receipt.idempotency_key)?;
                validate_timestamp("answeredAtMs", receipt.answered_at_ms)?;
                response.validate_answer(&receipt.answer)?;
            }
        }
        Ok(())
    }
}

pub fn validate_idempotency_key(value: &str) -> Result<(), ValidationError> {
    if value.is_empty()
        || value.len() > MAX_IDEMPOTENCY_KEY_BYTES
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
    {
        return Err(invalid("idempotencyKey", "invalid"));
    }
    Ok(())
}

pub fn validate_timestamp(field: &'static str, value: i64) -> Result<(), ValidationError> {
    if value < 0 {
        return Err(invalid(field, "must_be_nonnegative"));
    }
    Ok(())
}

pub fn validate_markdown(field: &'static str, value: &str) -> Result<(), ValidationError> {
    if value.len() > MAX_MARKDOWN_BYTES {
        return Err(invalid(field, "too_large"));
    }
    validate_control_free(field, value, true)
}

fn validate_reference(field: &'static str, value: &str) -> Result<(), ValidationError> {
    if value.is_empty() || value.len() > MAX_REFERENCE_BYTES {
        return Err(invalid(field, "size_out_of_bounds"));
    }
    validate_control_free(field, value, false)?;
    if matches!(
        field,
        "installRootRef" | "workerEndpointRef" | "sessionIdentityRef"
    ) && (value.starts_with('/')
        || value.starts_with('~')
        || value.contains('\\')
        || value.contains("./")
        || value.contains("../"))
    {
        return Err(invalid(field, "must_be_opaque"));
    }
    Ok(())
}

fn validate_plain_text(
    field: &'static str,
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> Result<(), ValidationError> {
    if (!allow_empty && value.is_empty()) || value.len() > max_bytes {
        return Err(invalid(field, "size_out_of_bounds"));
    }
    validate_control_free(field, value, false)
}

fn validate_control_free(
    field: &'static str,
    value: &str,
    allow_layout: bool,
) -> Result<(), ValidationError> {
    if value.chars().any(|character| {
        character.is_control() && !(allow_layout && matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(invalid(field, "control_character"));
    }
    Ok(())
}

fn validate_unique_bounded<T: Ord>(
    field: &'static str,
    values: &[T],
    maximum: usize,
    validate: impl Fn(&T) -> Result<(), ValidationError>,
) -> Result<(), ValidationError> {
    if values.len() > maximum {
        return Err(invalid(field, "too_many"));
    }
    let mut unique = BTreeSet::new();
    for value in values {
        validate(value)?;
        if !unique.insert(value) {
            return Err(invalid(field, "duplicate"));
        }
    }
    Ok(())
}

fn invalid(field: &'static str, code: &'static str) -> ValidationError {
    ValidationError { field, code }
}
