//! Durable authority and recovery contract for replacing an Agent runtime.
//!
//! Interaction-profile changes and credential changes are the same operation:
//! stop one exact writer, start one exact replacement, then atomically publish
//! the replacement selection. Provider adapters own process-specific resume
//! details; this contract owns only the provider-neutral transition facts.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::domain_store::validate_token;
use crate::{
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentSpawnEffortSelectionV1,
    AgentSpawnModelSelectionV1, AgentTurnFailureReasonV1, DomainStoreErrorV1, DomainStoreFuture,
    OperationIdV1, ProviderIdV1, ProviderPermissionModeV1,
};

mod advance;
pub use advance::advance_agent_runtime_transition_v1;
mod deferred;
pub use deferred::{
    AgentRestAfterFailureV1, AgentRestOutcomeV1, AgentRuntimeDeferredTargetV1,
    AgentRuntimeTransitionWakeRequestV1, authorize_agent_runtime_transition_wake_v1,
};
mod history;
mod store;
pub use store::{
    AgentRuntimeRequestOutcomeV1, AgentRuntimeRequestReceiptV1, AgentRuntimeTransitionStore,
};

pub const AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1: u16 = 1;

/// Stable request identity shared by explicit transitions and automatic recovery.
pub fn agent_runtime_transition_identity(
    attempt_id: &str,
) -> Result<(OperationIdV1, String), crate::DomainIdErrorV1> {
    let mut digest = Sha256::new();
    digest.update(b"dure-agent-runtime-transition-attempt/v1\0");
    digest.update((attempt_id.len() as u64).to_be_bytes());
    digest.update(attempt_id.as_bytes());
    let digest = format!("{:x}", digest.finalize());
    Ok((
        OperationIdV1::new(format!("runtime-transition-{digest}"))?,
        format!("runtime-attempt-{digest}"),
    ))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRuntimeNativeLaunchIdentityV1 {
    pub launch_idempotency_key: String,
    pub session_id: String,
}

/// The immutable native launch preference for one target attempt. A managed
/// create may return a different effective pair, but it may never mix one half
/// of this prepared identity with one half of a successor identity.
#[must_use]
pub fn agent_runtime_native_launch_identity_v1(
    operation_id: &OperationIdV1,
) -> AgentRuntimeNativeLaunchIdentityV1 {
    let digest = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "dure-agent-runtime-native-target/v1\0{}",
                operation_id.as_str()
            )
            .as_bytes()
        )
    );
    AgentRuntimeNativeLaunchIdentityV1 {
        launch_idempotency_key: format!("runtime-native-launch-{digest}"),
        session_id: format!("runtime-native-{}", &digest[..32]),
    }
}

pub fn validate_agent_runtime_native_launch_identity_v1(
    operation_id: &OperationIdV1,
    session_id: &str,
    launch_idempotency_key: &str,
) -> Result<(), DomainStoreErrorV1> {
    validate_token("targetLaunchIdempotencyKey", launch_idempotency_key)?;
    let prepared = agent_runtime_native_launch_identity_v1(operation_id);
    if (session_id == prepared.session_id)
        != (launch_idempotency_key == prepared.launch_idempotency_key)
    {
        return Err(invalid(
            "targetLaunchIdempotencyKey",
            "must remain the prepared key exactly for the prepared Session and change exactly for an advanced successor Session",
        ));
    }
    Ok(())
}

fn validate_recorded_agent_runtime_native_launch_identity_v1(
    operation_id: &OperationIdV1,
    session_id: &str,
    launch_idempotency_key: Option<&str>,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(key) = launch_idempotency_key {
        return validate_agent_runtime_native_launch_identity_v1(operation_id, session_id, key);
    }
    let prepared = agent_runtime_native_launch_identity_v1(operation_id);
    if session_id != prepared.session_id {
        return Err(invalid(
            "targetLaunchIdempotencyKey",
            "is required for an advanced successor Session",
        ));
    }
    Ok(())
}

fn invalid(field: &'static str, reason: impl Into<String>) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

fn positive(field: &'static str, value: i64) -> Result<(), DomainStoreErrorV1> {
    if value < 1 {
        return Err(invalid(field, "must be positive"));
    }
    Ok(())
}

fn timestamp(field: &'static str, value: i64) -> Result<(), DomainStoreErrorV1> {
    if value < 0 {
        return Err(invalid(field, "must not be negative"));
    }
    Ok(())
}

fn exact_execution_profile(profile: &AgentExecutionProfileV1) -> Result<(), DomainStoreErrorV1> {
    profile.validate()?;
    if matches!(
        profile,
        AgentExecutionProfileV1::CredentialReference {
            credential_generation: None,
            ..
        }
    ) {
        return Err(invalid(
            "executionProfile",
            "credential references require an exact generation",
        ));
    }
    Ok(())
}

fn selected_execution_profile(
    selection: &AgentRuntimeSelectionV1,
) -> Result<(), DomainStoreErrorV1> {
    selection.execution_profile.validate()?;
    if matches!(
        &selection.execution_profile,
        AgentExecutionProfileV1::CredentialReference {
            credential_generation: None,
            ..
        }
    ) && selection.interaction_profile != AgentInteractionProfileV1::NativeCli
    {
        return Err(invalid(
            "executionProfile",
            "only a Host-proven native runtime may have an unclaimed credential generation",
        ));
    }
    Ok(())
}

/// The single durable answer to which interaction and credential profile is
/// active for a logical Agent. Exact process fences remain in their existing
/// native or structured binding authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeSelectionV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    pub interaction_profile: AgentInteractionProfileV1,
    pub execution_profile: AgentExecutionProfileV1,
    pub permission_mode: ProviderPermissionModeV1,
    pub model: Option<AgentSpawnModelSelectionV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<AgentSpawnEffortSelectionV1>,
    pub revision: i64,
    pub selected_by_operation_id: Option<OperationIdV1>,
    pub updated_at_ms: i64,
}

impl AgentRuntimeSelectionV1 {
    /// Whether moving this Chat selection to the target changes only its
    /// model and effort, each to a named value, on the same account and with
    /// the same permissions ([`AgentRuntimeTransitionIntentV1::changes_only_turn_settings`]).
    pub fn changes_only_turn_settings_to(
        &self,
        target_interaction_profile: AgentInteractionProfileV1,
        target_execution_profile: &AgentExecutionProfileV1,
        launch: &AgentRuntimeLaunchSelectionV1,
        permission_mode: &ProviderPermissionModeV1,
    ) -> bool {
        let structured = AgentInteractionProfileV1::StructuredProtocol;
        self.interaction_profile == structured
            && target_interaction_profile == structured
            && &self.execution_profile == target_execution_profile
            && &self.permission_mode == permission_mode
            && (launch.model.is_some() || launch.model == self.model)
            && (launch.effort.is_some() || launch.effort == self.effort)
            && (launch.model != self.model || launch.effort != self.effort)
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported runtime selection schema",
            ));
        }
        selected_execution_profile(self)?;
        positive("revision", self.revision)?;
        timestamp("updatedAtMs", self.updated_at_ms)?;
        match (self.revision, &self.selected_by_operation_id) {
            (1, None) => Ok(()),
            (_, Some(_)) if self.revision > 1 => Ok(()),
            (1, Some(_)) => Err(invalid(
                "selectedByOperationId",
                "an initial selection must not claim a replacement operation",
            )),
            (_, Some(_)) => Err(invalid("revision", "must be positive")),
            (_, None) => Err(invalid(
                "selectedByOperationId",
                "a replacement selection must identify its operation",
            )),
        }
    }
}

/// Exact process authority associated with a selection. The tagged union keeps
/// provider/runtime details out of the journal state machine.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "interactionProfile",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AgentRuntimeBindingAuthorityV1 {
    NativeCli {
        authority: AgentCheckpointBindingAuthorityV1,
    },
    StructuredProtocol {
        binding: AgentInteractionBindingV1,
    },
}

impl AgentRuntimeBindingAuthorityV1 {
    pub fn validate_for_selection(
        &self,
        selection: &AgentRuntimeSelectionV1,
    ) -> Result<(), DomainStoreErrorV1> {
        selection.validate()?;
        match self {
            Self::NativeCli { authority } => {
                authority.validate()?;
                if selection.interaction_profile != AgentInteractionProfileV1::NativeCli
                    || authority.binding.agent_id != selection.agent_id
                {
                    return Err(invalid(
                        "sourceAuthority",
                        "native binding does not match the runtime selection",
                    ));
                }
                let credential_matches = match &selection.execution_profile {
                    AgentExecutionProfileV1::ProviderDefault => {
                        authority.binding.credential_reference_id.is_none()
                    }
                    AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
                        authority.binding.credential_reference_id.as_deref()
                            == Some(reference_id.as_str())
                    }
                };
                if !credential_matches {
                    return Err(invalid(
                        "sourceAuthority",
                        "native binding does not match the selected credential reference",
                    ));
                }
            }
            Self::StructuredProtocol { binding } => {
                binding.validate()?;
                if selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
                    || binding.agent_id != selection.agent_id
                    || binding.provider_id != selection.provider_id
                    || binding.execution_profile != selection.execution_profile
                {
                    return Err(invalid(
                        "sourceAuthority",
                        "structured binding does not match the runtime selection",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn validate_for_transition(
        &self,
        selection: &AgentRuntimeSelectionV1,
        provider_conversation: &AgentProviderConversationPlanV1,
    ) -> Result<(), DomainStoreErrorV1> {
        self.validate_for_selection(selection)?;
        if self.provider_conversation_ref() != provider_conversation.as_option() {
            return Err(invalid(
                "sourceAuthority",
                "binding does not match the exact source conversation plan",
            ));
        }
        Ok(())
    }

    pub fn validate_for_transition_target(
        &self,
        selection: &AgentRuntimeSelectionV1,
        provider_conversation: &AgentProviderConversationPlanV1,
    ) -> Result<(), DomainStoreErrorV1> {
        self.validate_for_selection(selection)?;
        if provider_conversation
            .as_option()
            .is_some_and(|expected| self.provider_conversation_ref() != Some(expected))
        {
            return Err(invalid(
                "targetAuthority",
                "binding does not match the resumed target conversation",
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn provider_conversation_ref(&self) -> Option<&str> {
        match self {
            Self::NativeCli { authority } => authority.binding.provider_conversation_id.as_deref(),
            Self::StructuredProtocol { binding } => binding.provider_conversation_ref.as_deref(),
        }
    }
}

/// Immutable conversation plan for one transition. `Fresh` is exact absence
/// at the source boundary, not a wildcard; the target adapter may later prove
/// a newly allocated provider conversation through its published authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct AgentProviderConversationPlanV1(Option<String>);

impl Default for AgentProviderConversationPlanV1 {
    fn default() -> Self {
        Self::fresh()
    }
}

impl<'de> Deserialize<'de> for AgentProviderConversationPlanV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<String>::deserialize(deserializer)?;
        Self::from_option(value).map_err(serde::de::Error::custom)
    }
}

impl AgentProviderConversationPlanV1 {
    #[must_use]
    pub const fn fresh() -> Self {
        Self(None)
    }

    pub fn resume(value: impl Into<String>) -> Result<Self, DomainStoreErrorV1> {
        let value = value.into();
        validate_token("providerConversationRef", &value)?;
        Ok(Self(Some(value)))
    }

    pub fn from_option(value: Option<String>) -> Result<Self, DomainStoreErrorV1> {
        match value {
            Some(value) => Self::resume(value),
            None => Ok(Self::fresh()),
        }
    }

    #[must_use]
    pub fn as_option(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

/// Exact authority of a failed predecessor target that a successor
/// is authorized to replace. This is deliberately distinct from the
/// successor's target authority: a new attempt may preserve or change the
/// credential and interaction profile of the immutable failed intent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct AgentRuntimeReplacementAuthorityV1(pub AgentRuntimeBindingAuthorityV1);

impl AgentRuntimeReplacementAuthorityV1 {
    /// Whether `other` is this one or the same Chat after it was retired.
    pub(crate) fn same_holder(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: other },
            ) => {
                binding.agent_id == other.agent_id
                    && binding.interaction_session_id == other.interaction_session_id
                    && binding.provider_id == other.provider_id
            }
            _ => self == other,
        }
    }

    pub fn validate_for_transition_identity(
        &self,
        agent_id: &AgentIdV1,
        provider_id: &ProviderIdV1,
        provider_conversation: &AgentProviderConversationPlanV1,
    ) -> Result<(), DomainStoreErrorV1> {
        match &self.0 {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                authority.validate()?;
                if &authority.binding.agent_id != agent_id
                    || provider_conversation.as_option().is_some_and(|expected| {
                        authority.binding.provider_conversation_id.as_deref() != Some(expected)
                    })
                {
                    return Err(invalid(
                        "replacementSourceAuthority",
                        "native binding does not match the transition identity",
                    ));
                }
            }
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                binding.validate()?;
                if &binding.agent_id != agent_id
                    || &binding.provider_id != provider_id
                    || provider_conversation.as_option().is_some_and(|expected| {
                        binding.provider_conversation_ref.as_deref() != Some(expected)
                    })
                {
                    return Err(invalid(
                        "replacementSourceAuthority",
                        "structured binding does not match the transition identity",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Absolute update semantics for the one pending replacement fence. `None`
/// cannot mean both "no provider mutation" and "the provider proved no durable
/// binding", so those outcomes are distinct variants.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "disposition", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRuntimeReplacementAuthorityUpdateV1 {
    PreserveExisting,
    Replace {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        authority: Option<Box<AgentRuntimeReplacementAuthorityV1>>,
    },
}

/// Complete launch-selection snapshot a transition may install: `None` values
/// mean the provider default (Auto), so returning to Auto is expressible. An
/// absent snapshot on the intent inherits the source selection unchanged.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeLaunchSelectionV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<AgentSpawnModelSelectionV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<AgentSpawnEffortSelectionV1>,
    /// Absent inherits the source's permission mode (unlike model/effort,
    /// the mode has no "Auto": it is always an explicit value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<ProviderPermissionModeV1>,
}

mod scheduled_prompts;
pub use scheduled_prompts::{
    AgentRuntimeScheduledPromptV1, MAX_AGENT_RUNTIME_PENDING_SCHEDULED_PROMPTS,
    MAX_AGENT_RUNTIME_SCHEDULE_CHARS,
};
mod stop_policy;
pub use stop_policy::AgentRuntimeSourceStopPolicyV1;
mod stopped_turn;

/// Fully admitted, non-secret replacement intent. The complete target profile
/// is immutable, so one transition may replace interaction, credentials, and
/// launch selection together. A transition that changes none is rejected.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTransitionIntentV1 {
    pub schema_version: u16,
    pub operation_id: OperationIdV1,
    pub idempotency_key: String,
    pub source: AgentRuntimeSelectionV1,
    pub source_authority: AgentRuntimeBindingAuthorityV1,
    #[serde(
        default,
        skip_serializing_if = "AgentRuntimeSourceStopPolicyV1::is_preserve"
    )]
    pub source_stop_policy: AgentRuntimeSourceStopPolicyV1,
    pub provider_conversation_ref: AgentProviderConversationPlanV1,
    pub target_interaction_profile: AgentInteractionProfileV1,
    pub target_execution_profile: AgentExecutionProfileV1,
    /// Present when the target runs another provider than the source: the
    /// same Agent goes on there with a new provider conversation, told what
    /// came before by Dure's handover, from Dure's records (#2857). Absent
    /// keeps the source's provider. A backend that predates it refuses a
    /// record that names it, so it never starts the source's provider on the
    /// target's account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_provider_id: Option<ProviderIdV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_launch_selection: Option<AgentRuntimeLaunchSelectionV1>,
    /// Same-host workspace handoff, committed with the selected runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_move: Option<AgentRuntimeWorkspaceMoveV1>,
    /// Present when the source's provider held only prompts it had scheduled
    /// to run later: the ones its records name, which the target is told. The
    /// stop ends a provider that still holds exactly these, or nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_scheduled_prompts: Option<Vec<AgentRuntimeScheduledPromptV1>>,
    /// Present when the source's turn had stopped at its account's limit or
    /// expired sign-in and this restart moves its conversation, in a terminal
    /// session or a Chat, to another account: why the turn stopped. The
    /// target continues it, told by the commit or, for a move automatic
    /// recovery made, by recovery's own prompt (#2790).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues_turn_stopped_by: Option<AgentTurnFailureReasonV1>,
    pub requested_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeWorkspaceMoveV1 {
    pub source_agent: crate::AgentRecordV1,
    pub source_workspace: crate::WorkspaceRecordV1,
    /// The original checkout remains retained by this Agent across project
    /// changes. It is never replaced by a claim inferred from the target cwd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_checkout: Option<crate::SessionCheckoutBindingV1>,
    pub target_project: crate::ProjectRecordV1,
    pub target_workspace: crate::WorkspaceRecordV1,
    pub registered_root_id: String,
    pub observed_root_id: String,
    pub registered_repository_id: String,
}

impl AgentRuntimeTransitionIntentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        self.validate_for_source_boundary(false)
    }

    /// Validates a successor whose source runtime already crossed the durable
    /// stop boundary. Such an intent may relaunch the source's logical profile;
    /// the supersede CAS separately proves that it corrects the failed target.
    pub fn validate_after_stopped_source(&self) -> Result<(), DomainStoreErrorV1> {
        self.validate_for_source_boundary(true)
    }

    fn validate_for_source_boundary(
        &self,
        source_already_stopped: bool,
    ) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported runtime transition schema",
            ));
        }
        validate_token("idempotencyKey", &self.idempotency_key)?;
        self.source.validate()?;
        self.source_authority
            .validate_for_transition(&self.source, &self.provider_conversation_ref)?;
        self.source_stop_policy.validate(&self.source_authority)?;
        scheduled_prompts::validate_pending_scheduled_prompts(
            self.pending_scheduled_prompts.as_deref(),
            self.source_stop_policy,
            &self.source_authority,
            self.workspace_move.is_some(),
        )?;
        stopped_turn::validate_continued_turn(self)?;
        exact_execution_profile(&self.target_execution_profile)?;
        if let Some(movement) = &self.workspace_move {
            movement.source_agent.validate()?;
            movement.source_workspace.validate()?;
            movement.target_project.validate()?;
            movement.target_workspace.validate()?;
            validate_token("registeredRootId", &movement.registered_root_id)?;
            validate_token("observedRootId", &movement.observed_root_id)?;
            validate_token("registeredRepositoryId", &movement.registered_repository_id)?;
            if movement.source_agent.agent_id != self.source.agent_id
                || movement.source_agent.provider_id != self.source.provider_id
                || movement.source_agent.workspace_id != movement.source_workspace.workspace_id
                || movement.target_workspace.project_id != movement.target_project.project_id
                || movement.target_workspace.root_path != movement.target_project.root_path
                || movement.source_workspace.workspace_id == movement.target_workspace.workspace_id
                || self.source.interaction_profile != self.target_interaction_profile
                || self.source.execution_profile != self.target_execution_profile
                || self.provider_conversation_ref.as_option().is_none()
                || !self.source_stop_policy.requires_idle()
                || movement.source_checkout.as_ref().is_some_and(|checkout| {
                    !matches!(&checkout.identity.owner, crate::SessionCheckoutOwnerV1::Agent { agent_id, .. }
                        if agent_id == &self.source.agent_id)
                })
            {
                return Err(invalid(
                    "workspaceMove",
                    "invalid conversation workspace handoff",
                ));
            }
        }
        self.validate_provider_move()?;
        let profile_changed = self.source.interaction_profile != self.target_interaction_profile;
        let execution_changed = self.source.execution_profile != self.target_execution_profile;
        if !source_already_stopped
            && !profile_changed
            && !execution_changed
            && !self.moves_provider()
            && !self.launch_selection_changed()
            && self.workspace_move.is_none()
        {
            return Err(invalid(
                "target",
                "transition must change a profile or the launch selection",
            ));
        }
        timestamp("requestedAtMs", self.requested_at_ms)?;
        if self.requested_at_ms < self.source.updated_at_ms {
            return Err(invalid(
                "requestedAtMs",
                "must not precede the source selection",
            ));
        }
        Ok(())
    }

    /// A login change that keeps the session's provider, mode and launch settings.
    pub fn changes_only_login(&self) -> bool {
        self.source_stop_policy.is_preserve()
            && self.source.execution_profile != self.target_execution_profile
            && self.source.interaction_profile == self.target_interaction_profile
            && !self.moves_provider()
            && self.workspace_move.is_none()
            && !self.launch_selection_changed()
    }

    /// Whether the target runs on another account than the source. A renewed
    /// login of the same account is not a move. Another provider's login is
    /// always another account.
    pub fn moves_account(&self) -> bool {
        self.moves_provider()
            || self.source.execution_profile.reference_id()
                != self.target_execution_profile.reference_id()
    }

    /// Whether the target runs on the source's own provider and login, as a
    /// wake or a restart does, rather than switching to another one.
    pub fn keeps_source_login(&self) -> bool {
        !self.moves_provider() && self.target_execution_profile == self.source.execution_profile
    }

    /// The provider the target runs: the source's, unless this change moves
    /// the Agent to another one.
    pub fn target_provider_id(&self) -> &ProviderIdV1 {
        self.target_provider_id
            .as_ref()
            .unwrap_or(&self.source.provider_id)
    }

    /// Whether the target runs another provider than the source (#2857).
    pub fn moves_provider(&self) -> bool {
        self.target_provider_id.is_some()
    }

    /// Only the backend generates this namespace, after the writing turn.
    /// Public transition attempts always receive a hashed runtime-attempt key.
    pub fn starts_from_handover(&self) -> bool {
        self.idempotency_key.starts_with("handover-")
    }

    /// The conversation the target resumes: the source's, except on another
    /// provider, which starts a new one. `provider_conversation_ref` stays
    /// the source's exact conversation, which its stop is fenced by.
    pub fn target_conversation_plan(&self) -> AgentProviderConversationPlanV1 {
        if self.moves_provider() || self.starts_from_handover() {
            AgentProviderConversationPlanV1::fresh()
        } else {
            self.provider_conversation_ref.clone()
        }
    }

    /// A move to another provider names that provider, keeps the kind of view
    /// the person chose (Chat to Chat, terminal to terminal), stays in the
    /// Agent's project, and installs a whole launch selection: one provider's
    /// model, effort and permission mean nothing to another, so none of them
    /// is inherited.
    fn validate_provider_move(&self) -> Result<(), DomainStoreErrorV1> {
        let Some(target) = &self.target_provider_id else {
            return Ok(());
        };
        validate_token("targetProviderId", target.as_str())?;
        let names_permission = self
            .target_launch_selection
            .as_ref()
            .is_some_and(|launch| launch.permission_mode.is_some());
        if target == &self.source.provider_id
            || self.source.interaction_profile != self.target_interaction_profile
            || self.workspace_move.is_some()
            || !names_permission
        {
            return Err(invalid(
                "targetProviderId",
                "a move to another provider names that provider, keeps the Agent's kind of view \
                 and its project, and installs a whole launch selection",
            ));
        }
        Ok(())
    }

    /// The launch selection the target runtime installs: the intent's
    /// snapshot when present, otherwise the source's values unchanged.
    pub fn effective_launch_selection(&self) -> AgentRuntimeLaunchSelectionV1 {
        self.target_launch_selection
            .clone()
            .unwrap_or(AgentRuntimeLaunchSelectionV1 {
                model: self.source.model.clone(),
                effort: self.source.effort.clone(),
                permission_mode: None,
            })
    }

    /// The permission mode the target runtime installs: the snapshot's when
    /// set, otherwise the source's unchanged.
    pub fn effective_permission_mode(&self) -> ProviderPermissionModeV1 {
        self.target_launch_selection
            .as_ref()
            .and_then(|selection| selection.permission_mode.clone())
            .unwrap_or_else(|| self.source.permission_mode.clone())
    }

    fn launch_selection_changed(&self) -> bool {
        let effective = self.effective_launch_selection();
        effective.model != self.source.model
            || effective.effort != self.source.effort
            || self.effective_permission_mode() != self.source.permission_mode
    }

    /// Whether the target launches with the source's own model and effort: no
    /// selection was asked for, or one that changes only the permission mode.
    pub fn inherits_model_and_effort(&self) -> bool {
        self.target_provider_id.is_none()
            && self.target_launch_selection.as_ref().is_none_or(|target| {
                target.model == self.source.model
                    && target.effort == self.source.effort
                    && target
                        .permission_mode
                        .as_ref()
                        .is_some_and(|mode| *mode != self.source.permission_mode)
            })
    }

    /// Whether this intent changes only the model and effort of a structured
    /// conversation, on the same account and with the same permissions: what
    /// a runtime that takes them with each turn applies without a restart
    /// ([`AgentRuntimeTransitionRecordV1::committed_in_place`]). Each changed
    /// value must be named. A move back to Auto is not such a change, since a
    /// turn that names no value keeps the one the conversation runs at.
    pub fn changes_only_turn_settings(&self) -> bool {
        matches!(
            self.source_authority,
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
        ) && self.source_stop_policy.is_preserve()
            && self.workspace_move.is_none()
            && !self.moves_provider()
            && self.pending_scheduled_prompts.is_none()
            && self.source.changes_only_turn_settings_to(
                self.target_interaction_profile,
                &self.target_execution_profile,
                &self.effective_launch_selection(),
                &self.effective_permission_mode(),
            )
    }

    pub fn target_selection_at(
        &self,
        selected_at_ms: i64,
    ) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
        timestamp("selectedAtMs", selected_at_ms)?;
        if selected_at_ms < self.requested_at_ms {
            return Err(invalid(
                "selectedAtMs",
                "must not precede the replacement request",
            ));
        }
        let launch = self.effective_launch_selection();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: self.source.agent_id.clone(),
            provider_id: self.target_provider_id().clone(),
            interaction_profile: self.target_interaction_profile,
            execution_profile: self.target_execution_profile.clone(),
            permission_mode: self.effective_permission_mode(),
            model: launch.model,
            effort: launch.effort,
            revision: self
                .source
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("revision", "overflowed"))?,
            selected_by_operation_id: Some(self.operation_id.clone()),
            updated_at_ms: selected_at_ms,
        };
        selection.validate()?;
        Ok(selection)
    }
}

/// Provider-neutral reason a replacement could not establish its target after
/// the source runtime crossed its destructive stop boundary. Provider codes
/// are retained only as bounded diagnostics; orchestration branches on this
/// closed classification and journal state, never on provider strings.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeTargetFailureKindV1 {
    TargetInvalid,
    RuntimeUnavailable,
    CredentialUnavailable,
    CredentialStale,
    LaunchFailed,
    IdentityMismatch,
    AuthorityPublishFailed,
}

impl AgentRuntimeTargetFailureKindV1 {
    /// The target's own login could not run: it is unavailable, such as
    /// signed out or refused, or it changed since it was chosen. Every other
    /// kind belongs to the request, the runtime or Hmux, and another login
    /// would meet it too.
    #[must_use]
    pub fn is_login_failure(self) -> bool {
        match self {
            Self::CredentialUnavailable | Self::CredentialStale => true,
            Self::TargetInvalid
            | Self::RuntimeUnavailable
            | Self::LaunchFailed
            | Self::IdentityMismatch
            | Self::AuthorityPublishFailed => false,
        }
    }
}

/// The checks of an account's folder a login's preparation runs, which a
/// refusal names (`reasonCheck`, `pendingCheck`), a target failure keeps
/// (`check`), and the clients word: a closed list, so nothing more of a
/// check than its code is ever answered or kept, such as a path or what a
/// login file holds (#2662). A journal's record is read only when its check
/// is listed, so a check added here comes with a store step: an older
/// backend then refuses the store rather than the agent's transition.
pub const AGENT_RUNTIME_LOGIN_CHECKS: [&str; 11] = [
    "credential_overlay_wrong_type",
    "credential_overlay_wrong_target",
    "credential_overlay_io",
    "credential_overlay_source_untrusted",
    "credential_overlay_home_unreadable",
    "credential_overlay_unwritable",
    "provider_account_login_exposed",
    "provider_account_login_untrusted",
    "provider_account_login_unreadable",
    "credential_file_untrusted",
    "credential_directory_untrusted",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTargetFailureV1 {
    pub kind: AgentRuntimeTargetFailureKindV1,
    pub provider_code: String,
    /// The check of the account's folder the target's login failed, one of
    /// [`AGENT_RUNTIME_LOGIN_CHECKS`], so the repair can say what to fix.
    /// Stores before version 94 have none (#2662).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl AgentRuntimeTargetFailureV1 {
    pub fn new(
        kind: AgentRuntimeTargetFailureKindV1,
        provider_code: impl Into<String>,
    ) -> Result<Self, DomainStoreErrorV1> {
        let failure = Self {
            kind,
            provider_code: provider_code.into(),
            check: None,
        };
        failure.validate()?;
        Ok(failure)
    }

    /// The same failure, naming the check its login's preparation failed when
    /// that is one of [`AGENT_RUNTIME_LOGIN_CHECKS`]; any other is left out.
    pub fn with_check(mut self, check: Option<&str>) -> Self {
        self.check = check
            .filter(|check| AGENT_RUNTIME_LOGIN_CHECKS.contains(check))
            .map(str::to_owned);
        self
    }

    /// Normalizes an untrusted provider diagnostic at the adapter boundary.
    /// The closed failure kind remains authoritative; malformed free-form
    /// diagnostics are replaced with one bounded, inert code before the
    /// failure enters the durable transition journal.
    pub fn from_untrusted_provider_diagnostic(
        kind: AgentRuntimeTargetFailureKindV1,
        provider_code: impl Into<String>,
    ) -> Self {
        let provider_code = provider_code.into();
        if validate_token("providerCode", &provider_code).is_ok() {
            Self {
                kind,
                provider_code,
                check: None,
            }
        } else {
            Self {
                kind,
                provider_code: "provider_failure_diagnostic_invalid".to_owned(),
                check: None,
            }
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_token("providerCode", &self.provider_code)?;
        match &self.check {
            Some(check) if !AGENT_RUNTIME_LOGIN_CHECKS.contains(&check.as_str()) => {
                Err(invalid("check", "is not a check of an account's folder"))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeTransitionStateV1 {
    Admitted,
    /// The destructive boundary was refused, so the selected source remains
    /// authoritative. This exact attempt is terminal; a fresh request admits
    /// a new intent from current source and target authority.
    SourceRetained,
    SourceStopped,
    /// The source is durably stopped and a typed target failure requires one
    /// explicit exact repair or supersede operation before effects may resume.
    RepairRequired,
    TargetStarted,
    Committed,
    /// A new immutable intent atomically replaced this failed attempt.
    Superseded,
}

impl AgentRuntimeTransitionStateV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::SourceRetained => "source_retained",
            Self::SourceStopped => "source_stopped",
            Self::RepairRequired => "repair_required",
            Self::TargetStarted => "target_started",
            Self::Committed => "committed",
            Self::Superseded => "superseded",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTransitionRecordV1 {
    pub schema_version: u16,
    pub intent: AgentRuntimeTransitionIntentV1,
    pub state: AgentRuntimeTransitionStateV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_target: Option<AgentRuntimeDeferredTargetV1>,
    pub target_authority: Option<AgentRuntimeBindingAuthorityV1>,
    /// Workspace accepted by a structured replacement runtime. Native targets
    /// already carry the runtime workspace in their Hmux authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_workspace: Option<crate::WorkspaceRecordV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_launch_idempotency_key: Option<String>,
    /// The one exact provider/runtime fence the next target effect must replace
    /// or retire. A provider mutation replaces this value, a pre-effect failure
    /// preserves it, successful target publication clears it, and supersede
    /// atomically moves it to the successor intent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_authority: Option<AgentRuntimeReplacementAuthorityV1>,
    /// Placement belongs to the same exact failed target as replacement_authority,
    /// including while a corrected successor restores the original workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_workspace: Option<crate::WorkspaceRecordV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_failure: Option<AgentRuntimeTargetFailureV1>,
    /// Why the stop kept the source, as its first answer said it
    /// (`details.reasonCode`), so a replay of the request says the same.
    /// Stores before version 94 have none (#2662).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_reason: Option<String>,
    /// The login `retained_reason` is about, when it isn't the Agent's own.
    /// Stores before version 95 have none (#2662).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_login: Option<AgentRuntimeRetainedLoginV1>,
    /// The waiting change this transition ends when it commits (#3902): the
    /// one it applies, or the one a person's newer change replaces. The
    /// commit removes that row in its own transaction, and the stop reads
    /// from here alone that a change applying itself never ends work.
    /// Stores before version 97 have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at_rest: Option<crate::AgentRuntimeAtRestEndV1>,
    /// Present when the last turn of an Agent that rests had failed: its Host,
    /// which said so, ends with the rest (#3928). Stores before version 103
    /// have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rests_after_failure: Option<AgentRestAfterFailureV1>,
    /// The repair that started the target again in this same journal. Backends
    /// up to v135 wrote it (`agent_runtime.repair`); their journals still read,
    /// and a target such a repair started keeps the identity it launched with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_repair_operation_id: Option<OperationIdV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predecessor_operation_id: Option<OperationIdV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by_operation_id: Option<OperationIdV1>,
    pub journal_revision: i64,
    /// Additional journal steps for a started target rejected before commit.
    #[serde(default, skip_serializing_if = "zero_rejections")]
    pub post_start_rejections: u32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn zero_rejections(value: &u32) -> bool {
    *value == 0
}

/// The journal revision of a transition that went from admitted through a
/// stopped source and a started target to committed, with nothing repaired.
const COMPLETED_JOURNAL_REVISION: i64 = 4;

impl AgentRuntimeTransitionRecordV1 {
    pub fn is_pending_login_switch(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::Admitted
            && self.deferred_target.is_none()
            && self.intent.changes_only_login()
    }

    /// Whether this is a waiting change applying itself (#3902), which may
    /// only take a source that still runs.
    #[must_use]
    pub fn applies_at_rest(&self) -> bool {
        self.ends_at_rest
            .as_ref()
            .is_some_and(crate::AgentRuntimeAtRestEndV1::takes_only_a_running_source)
    }

    /// Whether the transition was asked to wait for its Agent's rest (#3902),
    /// so that its stop ends no work.
    #[must_use]
    pub fn never_ends_work(&self) -> bool {
        self.ends_at_rest
            .as_ref()
            .is_some_and(crate::AgentRuntimeAtRestEndV1::never_ends_work)
    }

    /// This record, ending the waiting change `end` names when it commits.
    #[must_use]
    pub fn ending_at_rest(mut self, end: Option<&crate::AgentRuntimeAtRestEndV1>) -> Self {
        self.ends_at_rest = end.cloned();
        self
    }

    pub fn admitted(intent: AgentRuntimeTransitionIntentV1) -> Result<Self, DomainStoreErrorV1> {
        Self::admitted_with_activation(intent, None)
    }

    /// Admits `intent` with its target started at once (`None`) or deferred
    /// ([`AgentRuntimeDeferredTargetV1`]). Only a target that waits for a
    /// wake, or wakes after its stop, can be admitted.
    pub fn admitted_with_activation(
        intent: AgentRuntimeTransitionIntentV1,
        deferred_target: Option<AgentRuntimeDeferredTargetV1>,
    ) -> Result<Self, DomainStoreErrorV1> {
        let requested_at_ms = intent.requested_at_ms;
        let record = Self {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            intent,
            state: AgentRuntimeTransitionStateV1::Admitted,
            deferred_target,
            target_authority: None,
            target_workspace: None,
            target_launch_idempotency_key: None,
            replacement_authority: None,
            replacement_workspace: None,
            target_failure: None,
            last_repair_operation_id: None,
            predecessor_operation_id: None,
            superseded_by_operation_id: None,
            retained_reason: None,
            retained_login: None,
            ends_at_rest: None,
            rests_after_failure: None,
            journal_revision: 1,
            post_start_rejections: 0,
            created_at_ms: requested_at_ms,
            updated_at_ms: requested_at_ms,
        };
        record.validate()?;
        Ok(record)
    }

    /// Records a change of the turn settings that the source's own runtime
    /// took without a restart ([`AgentRuntimeTransitionIntentV1::changes_only_turn_settings`]):
    /// written in one step, committed, with the source runtime itself as its
    /// target. It carries the journal revision of a transition completed
    /// without repair, so every backend, an older one too, reads it as one.
    /// The store moves the selection in the same transaction.
    pub fn committed_in_place(
        intent: AgentRuntimeTransitionIntentV1,
    ) -> Result<Self, DomainStoreErrorV1> {
        let requested_at_ms = intent.requested_at_ms;
        let target_authority = Some(intent.source_authority.clone());
        let record = Self {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            intent,
            state: AgentRuntimeTransitionStateV1::Committed,
            deferred_target: None,
            target_authority,
            target_workspace: None,
            target_launch_idempotency_key: None,
            replacement_authority: None,
            replacement_workspace: None,
            target_failure: None,
            last_repair_operation_id: None,
            predecessor_operation_id: None,
            superseded_by_operation_id: None,
            retained_reason: None,
            retained_login: None,
            ends_at_rest: None,
            rests_after_failure: None,
            journal_revision: COMPLETED_JOURNAL_REVISION,
            post_start_rejections: 0,
            created_at_ms: requested_at_ms,
            updated_at_ms: requested_at_ms,
        };
        record.validate()?;
        Ok(record)
    }

    /// Whether this record is a change of turn settings committed in place
    /// ([`Self::committed_in_place`]), the one journal that never stopped its
    /// source.
    pub fn is_committed_in_place(&self) -> bool {
        self.state == AgentRuntimeTransitionStateV1::Committed
            && self.journal_revision == COMPLETED_JOURNAL_REVISION
            && self.target_authority.as_ref() == Some(&self.intent.source_authority)
            && self.intent.changes_only_turn_settings()
            && self.deferred_target.is_none()
            && self.target_workspace.is_none()
            && self.target_launch_idempotency_key.is_none()
            && self.replacement_authority.is_none()
            && self.replacement_workspace.is_none()
            && self.target_failure.is_none()
            && self.last_repair_operation_id.is_none()
            && self.predecessor_operation_id.is_none()
            && self.superseded_by_operation_id.is_none()
            && self.post_start_rejections == 0
            && self.updated_at_ms == self.created_at_ms
    }

    /// Admits an explicit successor after another durable lifecycle operation
    /// already crossed this exact source's stop boundary. The predecessor is
    /// retained as the audit link; this transition starts at `SourceStopped`
    /// and therefore can never inspect or stop the retired runtime again.
    pub fn after_stopped_source(
        intent: AgentRuntimeTransitionIntentV1,
        predecessor_operation_id: OperationIdV1,
    ) -> Result<Self, DomainStoreErrorV1> {
        Self::successor_after_stopped_source(intent, predecessor_operation_id, None, None)
    }

    fn successor_after_stopped_source(
        intent: AgentRuntimeTransitionIntentV1,
        predecessor_operation_id: OperationIdV1,
        replacement_authority: Option<AgentRuntimeReplacementAuthorityV1>,
        replacement_workspace: Option<crate::WorkspaceRecordV1>,
    ) -> Result<Self, DomainStoreErrorV1> {
        intent.validate_after_stopped_source()?;
        if intent.operation_id == predecessor_operation_id {
            return Err(invalid(
                "predecessorOperationId",
                "must differ from the successor operation",
            ));
        }
        let requested_at_ms = intent.requested_at_ms;
        let record = Self {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            intent,
            state: AgentRuntimeTransitionStateV1::SourceStopped,
            deferred_target: None,
            target_authority: None,
            target_workspace: None,
            target_launch_idempotency_key: None,
            replacement_authority,
            replacement_workspace,
            target_failure: None,
            last_repair_operation_id: None,
            predecessor_operation_id: Some(predecessor_operation_id),
            superseded_by_operation_id: None,
            retained_reason: None,
            retained_login: None,
            ends_at_rest: None,
            rests_after_failure: None,
            journal_revision: 1,
            post_start_rejections: 0,
            created_at_ms: requested_at_ms,
            updated_at_ms: requested_at_ms,
        };
        record.validate()?;
        Ok(record)
    }

    /// This successor in the place of `step`, which the same Agent's stop
    /// parked: with the replacement that `step` held, or else `chat`, the one
    /// its Agent has now. A replacement in another folder is known by `step`
    /// alone.
    pub fn taking_over(
        mut self,
        step: &Self,
        chat: Option<&AgentInteractionBindingV1>,
    ) -> Result<Self, DomainStoreErrorV1> {
        self.replacement_authority = step.replacement_authority.clone();
        self.replacement_workspace = step.replacement_workspace.clone();
        self.validate()?;
        Ok(match chat {
            Some(chat) if step.intent.workspace_move.is_none() => self.replacing_current_chat(chat),
            _ => self,
        })
    }

    /// This successor with `current`, the Chat its Agent has now, as the one
    /// to replace. The failed transition may say nothing of it, or name it as
    /// it was: its target took the Agent over in an earlier try that was cut
    /// off, or changed before its commit was refused.
    #[must_use]
    pub fn replacing_current_chat(self, current: &AgentInteractionBindingV1) -> Self {
        let held = self.replacement_authority.as_ref();
        let known = match held.map_or(&self.intent.source_authority, |held| &held.0) {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => binding,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => return self,
        };
        if self.predecessor_operation_id.is_none()
            || known == current
            || (held.is_none() && known.runtime == current.runtime)
        {
            return self;
        }
        let mut replacing = self.clone();
        // Another start than the one it held, in the Agent's own folder.
        if known.runtime != current.runtime {
            replacing.replacement_workspace = None;
        }
        replacing.replacement_authority = Some(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: current.clone(),
            },
        ));
        if replacing.validate().is_ok() {
            replacing
        } else {
            self
        }
    }

    /// The Chat of another provider that this successor's target replaces
    /// (#2857): the move before it could not settle, and the person chose
    /// again, such as to go back to the provider the Agent came from.
    pub fn left_with_another_provider(&self) -> Option<&AgentInteractionBindingV1> {
        match &self.replacement_authority {
            Some(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            )) if self.predecessor_operation_id.is_some()
                && &binding.provider_id != self.intent.target_provider_id() =>
            {
                Some(binding)
            }
            _ => None,
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported runtime transition record schema",
            ));
        }
        deferred::validate(self)?;
        if self.predecessor_operation_id.is_some() || self.deferred_target.is_some() {
            self.intent.validate_after_stopped_source()?;
        } else {
            self.intent.validate()?;
        }
        timestamp("createdAtMs", self.created_at_ms)?;
        timestamp("updatedAtMs", self.updated_at_ms)?;
        if self.created_at_ms != self.intent.requested_at_ms
            || self.updated_at_ms < self.created_at_ms
        {
            return Err(invalid(
                "updatedAtMs",
                "transition timestamps are inconsistent",
            ));
        }
        positive("journalRevision", self.journal_revision)?;
        let successor = self.predecessor_operation_id.is_some();
        history::validate(self)?;
        if self.state == AgentRuntimeTransitionStateV1::Admitted && successor {
            return Err(invalid(
                "predecessorOperationId",
                "a successor starts after the stopped-source boundary",
            ));
        }
        if let Some(workspace) = &self.target_workspace {
            workspace.validate()?;
            if !matches!(
                &self.target_authority,
                Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. })
            ) {
                return Err(invalid(
                    "targetWorkspace",
                    "requires a structured target authority",
                ));
            }
        }
        if let Some(workspace) = &self.replacement_workspace {
            workspace.validate()?;
            if !matches!(
                &self.replacement_authority,
                Some(AgentRuntimeReplacementAuthorityV1(
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                ))
            ) {
                return Err(invalid(
                    "replacementWorkspace",
                    "requires an exact structured replacement authority",
                ));
            }
        }
        if let Some(movement) = &self.intent.workspace_move {
            if self.intent.target_interaction_profile
                == AgentInteractionProfileV1::StructuredProtocol
                && matches!(
                    self.state,
                    AgentRuntimeTransitionStateV1::TargetStarted
                        | AgentRuntimeTransitionStateV1::Committed
                )
                && self.target_workspace.as_ref() != Some(&movement.target_workspace)
            {
                return Err(invalid(
                    "targetWorkspace",
                    "must prove the admitted structured workspace",
                ));
            }
            if matches!(
                &self.replacement_authority,
                Some(AgentRuntimeReplacementAuthorityV1(
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                ))
            ) && self.replacement_workspace.as_ref() != Some(&movement.target_workspace)
            {
                return Err(invalid(
                    "replacementWorkspace",
                    "must retain the failed structured destination",
                ));
            }
        }
        if let Some(authority) = &self.replacement_authority {
            // Another provider's Chat has a conversation of its own.
            let (provider, conversation) = match self.left_with_another_provider() {
                Some(left) => (&left.provider_id, AgentProviderConversationPlanV1::fresh()),
                // A terminal's fence names no provider, so its conversation
                // may be another provider's as well.
                None if self.predecessor_operation_id.is_some()
                    && matches!(
                        authority.0,
                        AgentRuntimeBindingAuthorityV1::NativeCli { .. }
                    ) =>
                {
                    (
                        self.intent.target_provider_id(),
                        AgentProviderConversationPlanV1::fresh(),
                    )
                }
                None => (
                    self.intent.target_provider_id(),
                    self.intent.target_conversation_plan(),
                ),
            };
            authority.validate_for_transition_identity(
                &self.intent.source.agent_id,
                provider,
                &conversation,
            )?;
            if !matches!(
                self.state,
                AgentRuntimeTransitionStateV1::SourceStopped
                    | AgentRuntimeTransitionStateV1::RepairRequired
                    | AgentRuntimeTransitionStateV1::Superseded
            ) || self.state == AgentRuntimeTransitionStateV1::SourceStopped
                && self.last_repair_operation_id.is_none()
                && self.predecessor_operation_id.is_none()
            {
                return Err(invalid(
                    "replacementAuthority",
                    "is only valid while an authorized target effect remains pending",
                ));
            }
        }
        if self
            .predecessor_operation_id
            .as_ref()
            .is_some_and(|operation| operation == &self.intent.operation_id)
            || self
                .last_repair_operation_id
                .as_ref()
                .is_some_and(|operation| operation == &self.intent.operation_id)
            || self.last_repair_operation_id.is_some()
                && self.last_repair_operation_id == self.predecessor_operation_id
            || self.last_repair_operation_id.is_some()
                && self.last_repair_operation_id == self.superseded_by_operation_id
            || self.predecessor_operation_id.is_some()
                && self.predecessor_operation_id == self.superseded_by_operation_id
        {
            return Err(invalid(
                "operationId",
                "transition, predecessor, and repair operations must be distinct",
            ));
        }
        if let Some(key) = &self.target_launch_idempotency_key {
            validate_token("targetLaunchIdempotencyKey", key)?;
        }
        if let Some(reason) = &self.retained_reason {
            validate_reason_code(reason)?;
            if self.state != AgentRuntimeTransitionStateV1::SourceRetained {
                return Err(invalid(
                    "retainedReason",
                    "is only valid for a transition that kept its source",
                ));
            }
        }
        if self.retained_login.is_some() && self.retained_reason.is_none() {
            return Err(invalid("retainedLogin", "names the login of a reason"));
        }
        if let Some(end) = &self.ends_at_rest {
            end.validate()?;
        }
        match (&self.state, &self.target_authority, &self.target_failure) {
            (
                AgentRuntimeTransitionStateV1::Admitted
                | AgentRuntimeTransitionStateV1::SourceRetained
                | AgentRuntimeTransitionStateV1::SourceStopped,
                None,
                None,
            ) => Ok(()),
            (
                AgentRuntimeTransitionStateV1::TargetStarted
                | AgentRuntimeTransitionStateV1::Committed,
                Some(authority),
                None,
            ) => {
                authority.validate_for_transition_target(
                    &self.intent.target_selection_at(self.updated_at_ms)?,
                    &self.intent.target_conversation_plan(),
                )?;
                if matches!(
                    authority,
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                ) && self.target_launch_idempotency_key.is_some()
                {
                    return Err(invalid(
                        "targetLaunchIdempotencyKey",
                        "is only valid for a native target",
                    ));
                }
                if let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = authority {
                    let target_attempt_operation_id = self
                        .last_repair_operation_id
                        .as_ref()
                        .unwrap_or(&self.intent.operation_id);
                    validate_recorded_agent_runtime_native_launch_identity_v1(
                        target_attempt_operation_id,
                        &authority.binding.session_id,
                        self.target_launch_idempotency_key.as_deref(),
                    )?;
                }
                Ok(())
            }
            (
                AgentRuntimeTransitionStateV1::RepairRequired
                | AgentRuntimeTransitionStateV1::Superseded,
                None,
                Some(failure),
            ) => {
                failure.validate()?;
                Ok(())
            }
            (AgentRuntimeTransitionStateV1::Superseded, None, None)
                if self.target_is_deferred()
                    || (self.deferred_target.is_none()
                        && self.journal_revision == 2
                        && self.predecessor_operation_id.is_none()
                        && self.last_repair_operation_id.is_none()
                        && self.replacement_authority.is_none()
                        && self.post_start_rejections == 0) =>
            {
                Ok(())
            }
            _ => Err(invalid(
                "targetOutcome",
                "authority or failure presence does not match the transition state",
            )),
        }?;
        if !matches!(
            self.state,
            AgentRuntimeTransitionStateV1::TargetStarted | AgentRuntimeTransitionStateV1::Committed
        ) && self.target_launch_idempotency_key.is_some()
        {
            return Err(invalid(
                "targetLaunchIdempotencyKey",
                "is only valid after the target starts",
            ));
        }
        match (&self.state, &self.superseded_by_operation_id) {
            (AgentRuntimeTransitionStateV1::Superseded, Some(operation_id))
                if operation_id != &self.intent.operation_id =>
            {
                Ok(())
            }
            (AgentRuntimeTransitionStateV1::Superseded, _) => Err(invalid(
                "supersededByOperationId",
                "a superseded transition must identify a distinct successor",
            )),
            (_, None) => Ok(()),
            _ => Err(invalid(
                "supersededByOperationId",
                "is only valid for a superseded transition",
            )),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRuntimeTransitionAdvanceV1 {
    SourceRetained {
        /// Why, as the answer says it; see
        /// [`AgentRuntimeTransitionRecordV1::retained_reason`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The login `reason` is about; see
        /// [`AgentRuntimeTransitionRecordV1::retained_login`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login: Option<AgentRuntimeRetainedLoginV1>,
    },
    SourceStopped,
    RepairRequired {
        failure: AgentRuntimeTargetFailureV1,
        replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replacement_workspace: Option<crate::WorkspaceRecordV1>,
    },
    TargetStarted {
        authority: Box<AgentRuntimeBindingAuthorityV1>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_idempotency_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<crate::WorkspaceRecordV1>,
    },
    Committed,
}

impl AgentRuntimeTransitionAdvanceV1 {
    /// The stop kept the source, for `reason` when that is a code; any other
    /// is left out, and a replay then says only that the source was kept, as
    /// before version 94.
    pub fn source_retained(reason: Option<&str>) -> Self {
        Self::SourceRetained {
            reason: reason
                .filter(|reason| is_reason_code(reason))
                .map(str::to_owned),
            login: None,
        }
    }

    /// The stop kept the source for `reason`, found on the login the switch
    /// goes to rather than the Agent's own. Without a code it says neither.
    pub fn source_retained_for(reason: &str, login: AgentRuntimeRetainedLoginV1) -> Self {
        match Self::source_retained(Some(reason)) {
            Self::SourceRetained {
                reason: Some(reason),
                ..
            } => Self::SourceRetained {
                reason: Some(reason),
                login: Some(login),
            },
            bare => bare,
        }
    }
}

/// Which login a kept source's reason is about, when it isn't the Agent's
/// own: the clients name that login, not the one the Agent runs on (#2662).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeRetainedLoginV1 {
    /// The login an account switch goes to, which its check before the stop
    /// refused, so nothing was stopped.
    Target,
}

impl AgentRuntimeRetainedLoginV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
        }
    }
}

/// A kept source's reason is a code, such as `agent_working`: lowercase
/// letters, digits and underscores, never a path or a sentence (#2662).
pub(crate) fn is_reason_code(reason: &str) -> bool {
    (1..=128).contains(&reason.len())
        && reason
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

pub(crate) fn validate_reason_code(reason: &str) -> Result<(), DomainStoreErrorV1> {
    if is_reason_code(reason) {
        Ok(())
    } else {
        Err(invalid("retainedReason", "is not a code"))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTransitionAdvanceRequestV1 {
    pub schema_version: u16,
    pub operation_id: OperationIdV1,
    pub expected_journal_revision: i64,
    pub advance: AgentRuntimeTransitionAdvanceV1,
    pub advanced_at_ms: i64,
}

impl AgentRuntimeTransitionAdvanceRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported runtime transition advance schema",
            ));
        }
        positive("expectedJournalRevision", self.expected_journal_revision)?;
        if let AgentRuntimeTransitionAdvanceV1::SourceRetained { reason, login } = &self.advance {
            if let Some(reason) = reason {
                validate_reason_code(reason)?;
            } else if login.is_some() {
                return Err(invalid("login", "names the login of a reason"));
            }
        }
        if let AgentRuntimeTransitionAdvanceV1::TargetStarted {
            authority,
            launch_idempotency_key,
            workspace,
        } = &self.advance
        {
            if let Some(workspace) = workspace {
                workspace.validate()?;
                if !matches!(
                    authority.as_ref(),
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                ) {
                    return Err(invalid(
                        "targetWorkspace",
                        "is only valid for a structured target",
                    ));
                }
            }
            match (authority.as_ref(), launch_idempotency_key) {
                (AgentRuntimeBindingAuthorityV1::NativeCli { .. }, Some(key)) => {
                    validate_token("targetLaunchIdempotencyKey", key)?;
                }
                (AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }, None)
                | (AgentRuntimeBindingAuthorityV1::NativeCli { .. }, None) => {}
                (AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }, Some(_)) => {
                    return Err(invalid(
                        "targetLaunchIdempotencyKey",
                        "is only valid for a native target",
                    ));
                }
            }
        }
        timestamp("advancedAtMs", self.advanced_at_ms)
    }
}

/// Distinguishes the one journal mutation that grants target effects from a
/// transport replay that may only observe the resulting transition record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentRuntimeTransitionEffectAuthorizationV1 {
    Authorized(AgentRuntimeTransitionRecordV1),
    Replayed(AgentRuntimeTransitionRecordV1),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeTransitionSupersedeRequestV1 {
    pub schema_version: u16,
    pub operation_id: OperationIdV1,
    pub expected_journal_revision: i64,
    pub successor_intent: AgentRuntimeTransitionIntentV1,
    pub superseded_at_ms: i64,
}

impl AgentRuntimeTransitionSupersedeRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported runtime transition supersede schema",
            ));
        }
        positive("expectedJournalRevision", self.expected_journal_revision)?;
        self.successor_intent.validate_after_stopped_source()?;
        timestamp("supersededAtMs", self.superseded_at_ms)?;
        if self.successor_intent.requested_at_ms != self.superseded_at_ms {
            return Err(invalid(
                "supersededAtMs",
                "must equal the successor request timestamp",
            ));
        }
        Ok(())
    }
}

pub fn supersede_agent_runtime_transition_v1(
    current: &AgentRuntimeTransitionRecordV1,
    request: &AgentRuntimeTransitionSupersedeRequestV1,
) -> Result<
    (
        AgentRuntimeTransitionRecordV1,
        AgentRuntimeTransitionRecordV1,
    ),
    DomainStoreErrorV1,
> {
    current.validate()?;
    request.validate()?;
    if current.intent.operation_id != request.operation_id {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent runtime transition supersede",
            id: request.operation_id.as_str().into(),
            reason: "transition operation identity changed".into(),
        });
    }
    if current.journal_revision != request.expected_journal_revision {
        return Err(DomainStoreErrorV1::RevisionConflict {
            agent_id: current.intent.source.agent_id.as_str().into(),
            expected_revision: request.expected_journal_revision,
            actual_revision: Some(current.journal_revision),
        });
    }
    let successor = &request.successor_intent;
    let before_stop = current.is_pending_login_switch()
        && successor.changes_only_login()
        && successor.target_execution_profile != current.intent.target_execution_profile;
    if !before_stop && current.state != AgentRuntimeTransitionStateV1::RepairRequired {
        return Err(DomainStoreErrorV1::InvalidEventStream {
            reason: "only an admitted account switch or a failed transition may be superseded"
                .into(),
        });
    }
    if successor.source != current.intent.source
        || successor.source_authority != current.intent.source_authority
        || successor.source_stop_policy != current.intent.source_stop_policy
        || successor.provider_conversation_ref != current.intent.provider_conversation_ref
    {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent runtime transition successor",
            id: successor.operation_id.as_str().into(),
            reason: "successor changed the source or provider conversation".into(),
        });
    }
    if successor.operation_id == current.intent.operation_id
        || successor.idempotency_key == current.intent.idempotency_key
    {
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "successor must have a distinct operation and idempotency key".into(),
        });
    }
    if request.superseded_at_ms < current.updated_at_ms {
        return Err(invalid("supersededAtMs", "must not move backward"));
    }

    // A predecessor would say the source had stopped and skip its stop.
    let successor_record = if before_stop {
        AgentRuntimeTransitionRecordV1::admitted(successor.clone())?
    } else {
        AgentRuntimeTransitionRecordV1::successor_after_stopped_source(
            successor.clone(),
            current.intent.operation_id.clone(),
            current.replacement_authority.clone(),
            current.replacement_workspace.clone(),
        )?
    };
    // The successor stands to its Agent's waiting change as the transition it
    // replaces did (#3902).
    let successor_record = successor_record.ending_at_rest(current.ends_at_rest.as_ref());
    let mut superseded = current.clone();
    superseded.state = AgentRuntimeTransitionStateV1::Superseded;
    // The atomic supersede transaction moves the one live replacement fence
    // into the successor. The predecessor keeps its typed diagnostic but no
    // second copy of effect authority.
    superseded.replacement_authority = None;
    superseded.replacement_workspace = None;
    superseded.superseded_by_operation_id = Some(successor.operation_id.clone());
    superseded.journal_revision += 1;
    superseded.updated_at_ms = request.superseded_at_ms;
    superseded.validate()?;
    Ok((superseded, successor_record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentProviderRuntimeFenceV1, AgentTimelineEpochV1,
        RuntimeKindIdV1, SessionBindingRecordV1,
    };

    fn native_selection() -> AgentRuntimeSelectionV1 {
        AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-work".into(),
                credential_generation: Some("credential-v1".into()),
            },
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 100,
        }
    }

    #[test]
    fn native_host_selection_may_leave_a_credential_generation_unclaimed() {
        let mut adopted = native_selection();
        adopted.execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-work".into(),
            credential_generation: None,
        };

        adopted.validate().unwrap();

        let mut replaced_native = adopted.clone();
        replaced_native.revision = 2;
        replaced_native.selected_by_operation_id =
            Some(OperationIdV1::new("replacement-1").unwrap());
        replaced_native.validate().unwrap();

        let mut structured = adopted;
        structured.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        assert!(structured.validate().is_err());
    }

    fn native_authority() -> AgentRuntimeBindingAuthorityV1 {
        AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding: SessionBindingRecordV1 {
                    agent_id: AgentIdV1::new("agent-1").unwrap(),
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    session_id: "session-1".into(),
                    provider_conversation_id: Some("conversation-1".into()),
                    credential_reference_id: Some("account-work".into()),
                    binding_generation: 1,
                    bound_at_ms: 90,
                },
                runtime_workspace_id: "workspace-1".into(),
                runner_principal: "runner-principal-1".into(),
                runner_instance: "runner-instance-1".into(),
                channel_epoch: "1".into(),
                host_instance_id: "host-instance-1".into(),
                terminal_epoch: "terminal-epoch-1".into(),
                updated_at_ms: 100,
            },
        }
    }

    fn native_authority_with_conversation(
        provider_conversation_id: Option<&str>,
    ) -> AgentRuntimeBindingAuthorityV1 {
        let mut binding_authority = native_authority();
        let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &mut binding_authority else {
            unreachable!();
        };
        authority.binding.provider_conversation_id = provider_conversation_id.map(str::to_string);
        binding_authority
    }

    #[test]
    fn handover_keeps_the_source_fence_and_starts_without_resume() {
        let mut plan = intent();
        plan.idempotency_key = "handover-1234".into();
        plan.target_execution_profile = plan.source.execution_profile.clone();
        plan.target_interaction_profile = plan.source.interaction_profile;
        plan.target_launch_selection = None;
        assert!(plan.provider_conversation_ref.as_option().is_some());
        assert_eq!(
            plan.target_conversation_plan(),
            AgentProviderConversationPlanV1::fresh()
        );
    }

    /// A backend that predates handovers (v0.3.90) holds every target to the
    /// source's conversation, so it refuses the record of a started handover
    /// instead of resuming the conversation the agent left.
    #[test]
    fn a_backend_before_handovers_refuses_a_started_one() {
        let mut plan = intent();
        plan.idempotency_key = "handover-1234".into();
        plan.target_execution_profile = plan.source.execution_profile.clone();
        plan.target_interaction_profile = plan.source.interaction_profile;
        plan.target_launch_selection = None;
        let target = plan.target_selection_at(130).unwrap();
        for conversation in [None, Some("conversation-2")] {
            let started = native_authority_with_conversation(conversation);
            started
                .validate_for_transition_target(&target, &plan.target_conversation_plan())
                .unwrap();
            assert!(
                started
                    .validate_for_transition_target(&target, &plan.provider_conversation_ref)
                    .is_err()
            );
        }
    }

    fn intent() -> AgentRuntimeTransitionIntentV1 {
        AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("runtime-transition-1").unwrap(),
            idempotency_key: "switch-agent-1-to-chat".into(),
            source: native_selection(),
            source_authority: native_authority(),
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: AgentProviderConversationPlanV1::resume("conversation-1")
                .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: native_selection().execution_profile,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 110,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        }
    }

    /// Antigravity's account folders share their conversations, so one moves
    /// with its agent to another account as any provider's does (#2046).
    #[test]
    fn an_antigravity_conversation_moves_to_another_account() {
        let mut plan = intent();
        plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-home".into(),
            credential_generation: Some("credential-v1".into()),
        };
        plan.validate().unwrap();
        plan.source.provider_id = ProviderIdV1::new("antigravity").unwrap();
        plan.validate().unwrap();
        assert!(plan.moves_account());
        // A launch-selection change on the same account still applies.
        let mut same_account = plan.clone();
        same_account.target_execution_profile = same_account.source.execution_profile.clone();
        same_account.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(crate::AgentSpawnModelSelectionV1::parse("gemini-4-neon").unwrap()),
            effort: None,
            permission_mode: None,
        });
        same_account.validate().unwrap();
    }

    #[test]
    fn deferred_legacy_credential_pins_only_the_same_native_account() {
        let mut plan = intent();
        plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        plan.source.execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-work".into(),
            credential_generation: None,
        };
        let admitted = AgentRuntimeTransitionRecordV1::admitted_deferred(plan.clone()).unwrap();
        assert_eq!(admitted.intent.source, plan.source);
        assert_eq!(
            admitted.intent.target_execution_profile,
            plan.target_execution_profile
        );
        for target in [
            AgentExecutionProfileV1::ProviderDefault,
            AgentExecutionProfileV1::CredentialReference {
                reference_id: "another-account".into(),
                credential_generation: Some("another-generation".into()),
            },
            plan.source.execution_profile.clone(),
        ] {
            let mut changed = plan.clone();
            changed.target_execution_profile = target;
            assert!(AgentRuntimeTransitionRecordV1::admitted_deferred(changed).is_err());
        }
        let mut pinned = plan.clone();
        pinned.source.execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-work".into(),
            credential_generation: Some("known-source-generation".into()),
        };
        assert!(AgentRuntimeTransitionRecordV1::admitted_deferred(pinned).is_err());
        plan.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        assert!(AgentRuntimeTransitionRecordV1::admitted_deferred(plan).is_err());
    }

    /// A hibernation that wakes after its stop holds that state only while
    /// admitted. Its stop records today's wait, and the one wake its own
    /// identity names turns it into today's `requested`. A retry of that stop
    /// reads the woken record as its replay; a person's wake never does.
    #[test]
    fn a_wake_after_stop_lives_only_until_the_stop_is_recorded() {
        let mut plan = intent();
        plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        let admitted = AgentRuntimeTransitionRecordV1::admitted_with_activation(
            plan.clone(),
            Some(AgentRuntimeDeferredTargetV1::WakeAfterStop),
        )
        .unwrap();
        assert!(admitted.target_is_deferred());
        assert!(!admitted.is_dormant());
        assert_eq!(
            serde_json::to_value(&admitted).unwrap()["deferredTarget"],
            serde_json::json!({"state": "wake_after_stop"})
        );
        assert!(
            AgentRuntimeTransitionRecordV1::admitted_with_activation(
                plan.clone(),
                Some(AgentRuntimeDeferredTargetV1::Requested {
                    operation_id: OperationIdV1::new("wake-1").unwrap(),
                    requested_at_ms: 110,
                }),
            )
            .is_err()
        );
        let advance = |current: &AgentRuntimeTransitionRecordV1,
                       expected_journal_revision: i64,
                       step: AgentRuntimeTransitionAdvanceV1| {
            advance_agent_runtime_transition_v1(
                current,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: plan.operation_id.clone(),
                    expected_journal_revision,
                    advance: step,
                    advanced_at_ms: 120,
                },
            )
        };

        let retained = advance(
            &admitted,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
        )
        .unwrap();
        assert_eq!(
            retained.deferred_target,
            Some(AgentRuntimeDeferredTargetV1::Waiting)
        );
        let stopped =
            advance(&admitted, 1, AgentRuntimeTransitionAdvanceV1::SourceStopped).unwrap();
        assert_eq!(
            (stopped.journal_revision, stopped.deferred_target.clone()),
            (2, Some(AgentRuntimeDeferredTargetV1::Waiting))
        );
        {
            use AgentRestOutcomeV1::{Rests, WakeFailed, Woken};
            use AgentRuntimeTransitionStateV1 as Stage;
            let asked = AgentRuntimeDeferredTargetV1::Requested {
                operation_id: OperationIdV1::new("wake-by-a-message").unwrap(),
                requested_at_ms: 130,
            };
            let own_wake = AgentRuntimeDeferredTargetV1::Requested {
                operation_id: stopped.wake_after_stop(120).unwrap().wake_operation_id,
                requested_at_ms: 120,
            };
            let waiting = AgentRuntimeDeferredTargetV1::Waiting;
            for (state, target, outcome) in [
                (Stage::Admitted, &waiting, None),
                (Stage::SourceRetained, &waiting, None),
                (Stage::SourceStopped, &waiting, Some(Rests)),
                (Stage::Superseded, &waiting, Some(Rests)),
                (Stage::SourceStopped, &asked, Some(Rests)),
                (Stage::Committed, &asked, Some(Woken)),
                (Stage::RepairRequired, &asked, Some(WakeFailed)),
                (Stage::Superseded, &asked, Some(WakeFailed)),
                (Stage::Committed, &own_wake, None),
            ] {
                let mut record = stopped.clone();
                (record.state, record.deferred_target) = (state, Some(target.clone()));
                assert_eq!(record.rest_outcome(), outcome, "{state:?} {target:?}");
            }
        }
        for mut kept in [retained, stopped.clone()] {
            kept.deferred_target = Some(AgentRuntimeDeferredTargetV1::WakeAfterStop);
            assert!(kept.validate().is_err(), "{:?}", kept.state);
        }

        let wake = stopped.wake_after_stop(120).unwrap();
        assert_eq!(wake.expected_journal_revision, 2);
        assert_eq!(
            wake.wake_operation_id,
            admitted.wake_after_stop(130).unwrap().wake_operation_id,
            "the wake follows from the transition, not from a caller"
        );
        let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken) =
            authorize_agent_runtime_transition_wake_v1(&stopped, &wake).unwrap()
        else {
            panic!("the stop's own wake must authorize");
        };
        assert_eq!(woken.journal_revision, 3);
        assert!(woken.permits_target_effects());
        assert_eq!(
            advance(&woken, 1, AgentRuntimeTransitionAdvanceV1::SourceStopped).unwrap(),
            woken,
            "a retried stop finds its own wake as the replay"
        );
        // A journal a repair moved on two revisions later is no such replay.
        let parked = advance(
            &woken,
            3,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                    "claude_credential_unavailable",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
        )
        .unwrap();
        // As a backend that still served `agent_runtime.repair` left it.
        let mut repaired = parked.clone();
        repaired.state = AgentRuntimeTransitionStateV1::SourceStopped;
        repaired.target_failure = None;
        repaired.last_repair_operation_id = Some(OperationIdV1::new("runtime-repair-1").unwrap());
        repaired.journal_revision += 1;
        repaired.validate().unwrap();
        assert_eq!(
            (repaired.state, repaired.journal_revision),
            (AgentRuntimeTransitionStateV1::SourceStopped, 5)
        );
        assert!(matches!(
            advance(&repaired, 3, AgentRuntimeTransitionAdvanceV1::SourceStopped),
            Err(DomainStoreErrorV1::RevisionConflict { .. })
        ));

        let mut asked = wake.clone();
        asked.wake_operation_id = OperationIdV1::new("wake-a-person-asked-for").unwrap();
        let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken_by_hand) =
            authorize_agent_runtime_transition_wake_v1(&stopped, &asked).unwrap()
        else {
            panic!("a wake of the dormant record must authorize");
        };
        assert!(matches!(
            advance(
                &woken_by_hand,
                1,
                AgentRuntimeTransitionAdvanceV1::SourceStopped
            ),
            Err(DomainStoreErrorV1::RevisionConflict { .. })
        ));
    }

    /// An idle hibernation never ends scheduled prompts. Only one that wakes
    /// after its stop, a restart someone asked for, may.
    #[test]
    fn only_a_hibernation_that_wakes_after_its_stop_holds_scheduled_prompts() {
        let mut plan = intent();
        plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        plan.pending_scheduled_prompts = Some(vec![
            AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
                .unwrap(),
        ]);
        assert!(AgentRuntimeTransitionRecordV1::admitted_deferred(plan.clone()).is_err());
        AgentRuntimeTransitionRecordV1::admitted_with_activation(
            plan,
            Some(AgentRuntimeDeferredTargetV1::WakeAfterStop),
        )
        .unwrap();
    }

    /// Only a requested restart of a terminal session in place may end a
    /// provider that holds scheduled prompts; every other intent keeps its
    /// old shape.
    #[test]
    fn only_a_requested_terminal_restart_holds_scheduled_prompts() {
        let scheduled =
            AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
                .unwrap();
        assert!(
            serde_json::to_value(intent())
                .unwrap()
                .get("pendingScheduledPrompts")
                .is_none()
        );
        let mut restart = intent();
        restart.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        restart.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-home".into(),
            credential_generation: Some("home-generation".into()),
        };
        // A provider may hold a prompt its records do not name.
        restart.pending_scheduled_prompts = Some(Vec::new());
        restart.validate().unwrap();
        restart.pending_scheduled_prompts = Some(vec![scheduled.clone()]);
        restart.validate().unwrap();
        let encoded = serde_json::to_value(&restart).unwrap();
        assert_eq!(encoded["pendingScheduledPrompts"][0]["id"], "e5a8992b");
        assert_eq!(
            serde_json::from_value::<AgentRuntimeTransitionIntentV1>(encoded).unwrap(),
            restart
        );

        let mut observed = restart.clone();
        observed.source_stop_policy = AgentRuntimeSourceStopPolicyV1::PreserveObserved {
            runtime_revision: 3,
            observed_through_output_seq: 9,
        };
        let mut discarding = restart.clone();
        discarding.source_stop_policy = AgentRuntimeSourceStopPolicyV1::Discard;
        let mut twice = restart.clone();
        twice.pending_scheduled_prompts = Some(vec![scheduled.clone(), scheduled]);
        for refused in [observed, discarding, twice] {
            assert!(refused.validate().is_err(), "{refused:?}");
        }
    }

    /// A requested move to another account continues the turn its account
    /// stopped, from and into a terminal session or a Chat, and only a turn
    /// another account can continue (#2790); every other intent keeps its old
    /// shape.
    #[test]
    fn a_move_to_another_account_continues_a_turn_its_account_stopped() {
        let mut moved = intent();
        moved.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        moved.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-home".into(),
            credential_generation: Some("home-generation".into()),
        };
        assert!(
            serde_json::to_value(&moved)
                .unwrap()
                .get("continuesTurnStoppedBy")
                .is_none()
        );
        let mut from_chat = moved.clone();
        from_chat.source.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        from_chat.source_authority = structured_authority();
        for (source, target) in [
            (&moved, AgentInteractionProfileV1::NativeCli),
            (&moved, AgentInteractionProfileV1::StructuredProtocol),
            (&from_chat, AgentInteractionProfileV1::StructuredProtocol),
            (&from_chat, AgentInteractionProfileV1::NativeCli),
        ] {
            let mut kinds = source.clone();
            kinds.target_interaction_profile = target;
            for reason in [
                AgentTurnFailureReasonV1::UsageLimit,
                AgentTurnFailureReasonV1::RateLimit,
                AgentTurnFailureReasonV1::AuthenticationFailed,
            ] {
                let continued = kinds.clone().continuing_turn_stopped_by(Some(reason));
                assert_eq!(
                    continued.continues_turn_stopped_by,
                    Some(reason),
                    "{target:?}"
                );
                continued.validate().unwrap();
                let encoded = serde_json::to_value(&continued).unwrap();
                assert_eq!(encoded["continuesTurnStoppedBy"], reason.as_token());
                assert_eq!(
                    serde_json::from_value::<AgentRuntimeTransitionIntentV1>(encoded).unwrap(),
                    continued
                );
            }
        }

        // The person let the move stop the work that was left. Another
        // provider goes on from the limit all the same.
        let mut discarding = moved.clone();
        discarding.source_stop_policy = AgentRuntimeSourceStopPolicyV1::Discard;
        let limit = Some(AgentTurnFailureReasonV1::UsageLimit);
        let same = discarding.clone().continuing_turn_stopped_by(limit);
        assert_eq!(same.continues_turn_stopped_by, None);
        discarding.target_provider_id = Some(ProviderIdV1::new("another").unwrap());
        let other = discarding.continuing_turn_stopped_by(limit);
        assert_eq!(other.continues_turn_stopped_by, limit);

        // A renewed login of the same account is not a move for a limit,
        // but does continue a turn that stopped at a sign-out. Keeping the
        // exact same expired login does not continue either.
        let mut renewed = moved.clone();
        renewed.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-work".into(),
            credential_generation: Some("credential-v2".into()),
        };
        assert_eq!(
            renewed
                .clone()
                .continuing_turn_stopped_by(Some(AgentTurnFailureReasonV1::AuthenticationFailed))
                .continues_turn_stopped_by,
            Some(AgentTurnFailureReasonV1::AuthenticationFailed)
        );
        let mut unchanged = moved.clone();
        unchanged.target_execution_profile = unchanged.source.execution_profile.clone();
        // On the same account a limit stop goes on with another model, where
        // its person asked for that, also over the work that held it (#4621).
        let mut another_model = unchanged.clone();
        another_model.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(crate::AgentSpawnModelSelectionV1::parse("another-model").unwrap()),
            effort: None,
            permission_mode: None,
        });
        let limit = Some(AgentTurnFailureReasonV1::UsageLimit);
        for policy in [
            AgentRuntimeSourceStopPolicyV1::Preserve,
            AgentRuntimeSourceStopPolicyV1::Discard,
        ] {
            another_model.source_stop_policy = policy;
            let asked = another_model.clone().going_on_with_another_model(limit);
            assert_eq!(asked.continues_turn_stopped_by, limit, "{policy:?}");
            asked.validate().unwrap();
        }
        assert_eq!(
            another_model
                .continuing_turn_stopped_by(limit)
                .continues_turn_stopped_by,
            None
        );
        assert_eq!(
            unchanged
                .clone()
                .going_on_with_another_model(limit)
                .continues_turn_stopped_by,
            None
        );
        assert_eq!(
            unchanged
                .continuing_turn_stopped_by(Some(AgentTurnFailureReasonV1::AuthenticationFailed))
                .continues_turn_stopped_by,
            None
        );
        let mut observed = moved.clone();
        observed.source_stop_policy = AgentRuntimeSourceStopPolicyV1::PreserveObserved {
            runtime_revision: 3,
            observed_through_output_seq: 9,
        };
        // The policy drops each when the intent is made. A stored one that
        // carries the field anyway stays readable, so a later change to the
        // policy never hides a recorded switch; only a project move has the
        // wrong shape (agent_runtime_transition_tests::workspace_move).
        for (case, other, reason) in [
            (
                "full context",
                moved.clone(),
                AgentTurnFailureReasonV1::ContextWindowExceeded,
            ),
            (
                "provider error",
                moved,
                AgentTurnFailureReasonV1::ProviderError,
            ),
            (
                "renewed login",
                renewed,
                AgentTurnFailureReasonV1::RateLimit,
            ),
            (
                "observed stop",
                observed,
                AgentTurnFailureReasonV1::RateLimit,
            ),
        ] {
            assert_eq!(
                other
                    .clone()
                    .going_on_with_another_model(Some(reason))
                    .continues_turn_stopped_by,
                None,
                "{case}"
            );
            let mut forced = other.clone().continuing_turn_stopped_by(Some(reason));
            assert_eq!(forced.continues_turn_stopped_by, None, "{case}");
            forced.continues_turn_stopped_by = Some(reason);
            forced.validate().unwrap();
            let stored = serde_json::to_value(&forced).unwrap();
            assert_eq!(
                serde_json::from_value::<AgentRuntimeTransitionIntentV1>(stored).unwrap(),
                forced,
                "{case}"
            );
        }
    }

    #[test]
    fn fresh_provider_conversation_round_trips_as_exact_null() {
        let mut encoded = serde_json::to_value(intent()).unwrap();
        encoded["providerConversationRef"] = serde_json::Value::Null;
        encoded["sourceAuthority"]["authority"]["binding"]["providerConversationId"] =
            serde_json::Value::Null;

        let decoded: AgentRuntimeTransitionIntentV1 =
            serde_json::from_value(encoded).expect("fresh conversation intent must deserialize");
        decoded.validate().unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()["providerConversationRef"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn conversation_plan_rejects_invalid_resume_tokens_at_deserialization() {
        let error = serde_json::from_str::<AgentProviderConversationPlanV1>(
            r#""conversation with spaces""#,
        )
        .expect_err("invalid persisted conversation token must be rejected while parsing");

        assert!(error.to_string().contains("providerConversationRef"));
    }

    #[test]
    fn conversation_plan_uses_the_durable_provider_token_boundary() {
        assert!(AgentProviderConversationPlanV1::resume("threads/2026-08-30:turn_1").is_ok());
        assert!(AgentProviderConversationPlanV1::resume(format!("/{}", "a".repeat(159))).is_ok());
        assert!(AgentProviderConversationPlanV1::resume(format!("/{}", "a".repeat(160))).is_err());
        assert!(AgentProviderConversationPlanV1::resume("conversation+alias").is_err());
    }

    fn fresh_intent() -> AgentRuntimeTransitionIntentV1 {
        let mut fresh = intent();
        fresh.provider_conversation_ref = AgentProviderConversationPlanV1::fresh();
        fresh.source_authority = native_authority_with_conversation(None);
        fresh
    }

    fn structured_authority() -> AgentRuntimeBindingAuthorityV1 {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: AgentInteractionBindingV1 {
                schema_version: 1,
                interaction_session_id: crate::AgentInteractionSessionIdV1::new("interaction-1")
                    .unwrap(),
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                provider_id: ProviderIdV1::new("claude").unwrap(),
                execution_profile: native_selection().execution_profile,
                provider_conversation_ref: Some("conversation-1".into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime-generation-2".into(),
                    provider_epoch: "provider-epoch-2".into(),
                },
                timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 120,
                updated_at_ms: 120,
            },
        }
    }

    fn structured_authority_with_conversation(
        provider_conversation_ref: Option<&str>,
    ) -> AgentRuntimeBindingAuthorityV1 {
        let mut authority = structured_authority();
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &mut authority else {
            unreachable!();
        };
        binding.provider_conversation_ref = provider_conversation_ref.map(str::to_string);
        authority
    }

    #[test]
    fn conversation_plan_is_exact_at_the_source_and_adapter_proven_at_the_target() {
        let fresh_native = fresh_intent();
        fresh_native.validate().unwrap();

        let mut fresh_structured = fresh_native.clone();
        fresh_structured.source.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        fresh_structured.source_authority = structured_authority_with_conversation(None);
        fresh_structured.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        fresh_structured.validate().unwrap();

        let mut fresh_with_existing_source = fresh_native.clone();
        fresh_with_existing_source.source_authority = native_authority();
        assert!(fresh_with_existing_source.validate().is_err());

        let mut resume_without_source = intent();
        resume_without_source.source_authority = native_authority_with_conversation(None);
        assert!(resume_without_source.validate().is_err());
        let mut resume_changed_source = intent();
        resume_changed_source.provider_conversation_ref =
            AgentProviderConversationPlanV1::resume("conversation-other").unwrap();
        assert!(resume_changed_source.validate().is_err());

        let fresh_stopped = advance_agent_runtime_transition_v1(
            &AgentRuntimeTransitionRecordV1::admitted(fresh_native.clone()).unwrap(),
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: fresh_native.operation_id.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        for (conversation, expected) in [
            (None, None),
            (
                Some("conversation-allocated"),
                Some("conversation-allocated"),
            ),
        ] {
            let started = advance_agent_runtime_transition_v1(
                &fresh_stopped,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: fresh_native.operation_id.clone(),
                    expected_journal_revision: 2,
                    advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                        workspace: None,
                        launch_idempotency_key: None,
                        authority: Box::new(structured_authority_with_conversation(conversation)),
                    },
                    advanced_at_ms: 130,
                },
            )
            .unwrap();
            assert_eq!(
                started
                    .target_authority
                    .as_ref()
                    .and_then(AgentRuntimeBindingAuthorityV1::provider_conversation_ref),
                expected
            );
        }

        let resume_stopped = advance_agent_runtime_transition_v1(
            &AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap(),
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: intent().operation_id,
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        for conversation in [None, Some("conversation-other")] {
            assert!(
                advance_agent_runtime_transition_v1(
                    &resume_stopped,
                    &AgentRuntimeTransitionAdvanceRequestV1 {
                        schema_version: 1,
                        operation_id: resume_stopped.intent.operation_id.clone(),
                        expected_journal_revision: 2,
                        advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                            workspace: None,
                            launch_idempotency_key: None,
                            authority: Box::new(structured_authority_with_conversation(
                                conversation
                            )),
                        },
                        advanced_at_ms: 130,
                    },
                )
                .is_err()
            );
        }
    }

    #[test]
    fn fresh_failed_target_retains_its_new_exact_conversation_authority() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(fresh_intent()).unwrap();
        let stopped = advance_agent_runtime_transition_v1(
            &admitted,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        let failed_authority = AgentRuntimeReplacementAuthorityV1(
            structured_authority_with_conversation(Some("conversation-allocated-before-failure")),
        );
        let parked = advance_agent_runtime_transition_v1(
            &stopped,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: stopped.intent.operation_id.clone(),
                expected_journal_revision: 2,
                advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                    replacement_workspace: None,
                    failure: AgentRuntimeTargetFailureV1::new(
                        AgentRuntimeTargetFailureKindV1::LaunchFailed,
                        "structured_target_failed_after_identity",
                    )
                    .unwrap(),
                    replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                        authority: Some(Box::new(failed_authority.clone())),
                    },
                },
                advanced_at_ms: 130,
            },
        )
        .unwrap();
        let reopened: AgentRuntimeTransitionRecordV1 =
            serde_json::from_value(serde_json::to_value(&parked).unwrap()).unwrap();

        assert_eq!(reopened.replacement_authority, Some(failed_authority));
        assert_eq!(
            reopened
                .replacement_authority
                .as_ref()
                .and_then(|authority| authority.0.provider_conversation_ref()),
            Some("conversation-allocated-before-failure")
        );
    }

    #[test]
    fn profile_switch_preserves_execution_and_advances_exactly_once_per_stage() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let stopped_request = AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 120,
        };
        let stopped = advance_agent_runtime_transition_v1(&admitted, &stopped_request).unwrap();
        assert_eq!(
            advance_agent_runtime_transition_v1(&stopped, &stopped_request).unwrap(),
            stopped
        );
        let started_request = AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: stopped.intent.operation_id.clone(),
            expected_journal_revision: 2,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(structured_authority()),
            },
            advanced_at_ms: 130,
        };
        let started = advance_agent_runtime_transition_v1(&stopped, &started_request).unwrap();
        let committed = advance_agent_runtime_transition_v1(
            &started,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: started.intent.operation_id.clone(),
                expected_journal_revision: 3,
                advance: AgentRuntimeTransitionAdvanceV1::Committed,
                advanced_at_ms: 140,
            },
        )
        .unwrap();

        assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
        let target = committed.intent.target_selection_at(140).unwrap();
        assert_eq!(target.revision, 2);
        assert_eq!(
            target.execution_profile,
            native_selection().execution_profile
        );
        assert_eq!(
            target.interaction_profile,
            AgentInteractionProfileV1::StructuredProtocol
        );
    }

    #[test]
    fn retained_source_terminates_the_exact_attempt_idempotently() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let retain = AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            advanced_at_ms: 120,
        };
        let retained = advance_agent_runtime_transition_v1(&admitted, &retain).unwrap();

        assert_eq!(
            retained.state,
            AgentRuntimeTransitionStateV1::SourceRetained
        );
        assert_eq!(retained.journal_revision, 2);
        assert_eq!(
            advance_agent_runtime_transition_v1(&retained, &retain).unwrap(),
            retained
        );
    }

    #[test]
    fn a_kept_source_keeps_why_for_a_replay_and_only_while_kept() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let retain = |reason| AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::source_retained(reason),
            advanced_at_ms: 120,
        };
        let retained =
            advance_agent_runtime_transition_v1(&admitted, &retain(Some("agent_working"))).unwrap();
        assert_eq!(retained.retained_reason.as_deref(), Some("agent_working"));
        retained.validate().unwrap();
        // The journal keeps it, and a record from before version 94 reads
        // without one.
        let stored = serde_json::to_value(&retained).unwrap();
        assert_eq!(stored["retainedReason"], "agent_working");
        let mut older = stored.clone();
        older.as_object_mut().unwrap().remove("retainedReason");
        let older: AgentRuntimeTransitionRecordV1 = serde_json::from_value(older).unwrap();
        assert_eq!(older.retained_reason, None);
        older.validate().unwrap();
        assert!(
            serde_json::to_value(&older)
                .unwrap()
                .get("retainedReason")
                .is_none()
        );
        // A reason that isn't a code is left out, not refused.
        for not_a_code in [
            "the Agent's process was not stopped",
            "/home/me/.codex/auth.json",
            "Agent_Working",
            "",
        ] {
            let bare =
                advance_agent_runtime_transition_v1(&admitted, &retain(Some(not_a_code))).unwrap();
            assert_eq!(bare.retained_reason, None, "{not_a_code}");
        }
        let mut path = retained.clone();
        path.retained_reason = Some("/home/me/.codex/auth.json".to_owned());
        assert!(path.validate().is_err());
        // Only a kept source has a reason.
        let mut admitted_with_reason = admitted.clone();
        admitted_with_reason.retained_reason = Some("agent_working".to_owned());
        assert!(admitted_with_reason.validate().is_err());
    }

    /// A kept source names the login its reason is about when that isn't the
    /// Agent's own, keeps it for a replay, and names it only beside a reason
    /// (#2662). A record from before version 95 reads without one.
    #[test]
    fn a_kept_source_keeps_the_login_its_reason_is_about() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let retain = |advance| AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: 1,
            advance,
            advanced_at_ms: 120,
        };
        let target = AgentRuntimeRetainedLoginV1::Target;
        let kept = retain(AgentRuntimeTransitionAdvanceV1::source_retained_for(
            "codex_app_server_credential_unavailable",
            target,
        ));
        kept.validate().unwrap();
        let retained = advance_agent_runtime_transition_v1(&admitted, &kept).unwrap();
        assert_eq!(
            (retained.retained_reason.as_deref(), retained.retained_login),
            (
                Some("codex_app_server_credential_unavailable"),
                Some(target)
            )
        );
        retained.validate().unwrap();
        let stored = serde_json::to_value(&retained).unwrap();
        assert_eq!(stored["retainedLogin"], "target");
        let mut older = stored.clone();
        older.as_object_mut().unwrap().remove("retainedLogin");
        let older: AgentRuntimeTransitionRecordV1 = serde_json::from_value(older).unwrap();
        assert_eq!(older.retained_login, None);
        older.validate().unwrap();
        // The Agent's own reason names no login, and its JSON is as before.
        let own = advance_agent_runtime_transition_v1(
            &admitted,
            &retain(AgentRuntimeTransitionAdvanceV1::source_retained(Some(
                "codex_app_server_credential_unavailable",
            ))),
        )
        .unwrap();
        assert_eq!(own.retained_login, None);
        assert!(
            serde_json::to_value(&own)
                .unwrap()
                .get("retainedLogin")
                .is_none()
        );
        // A reason that isn't a code is left out, and its login with it.
        let bare = AgentRuntimeTransitionAdvanceV1::source_retained_for("/home/me/.codex", target);
        assert_eq!(
            bare,
            AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            }
        );
        // A login without a reason is refused, in the journal and asked for.
        let mut login_alone = retained.clone();
        login_alone.retained_reason = None;
        assert!(login_alone.validate().is_err());
        let asked = retain(AgentRuntimeTransitionAdvanceV1::SourceRetained {
            reason: None,
            login: Some(target),
        });
        assert!(asked.validate().is_err());
    }

    #[test]
    fn a_target_failure_keeps_only_a_listed_login_check() {
        let failure = AgentRuntimeTargetFailureV1::new(
            AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
            "provider_credential_profile_unavailable",
        )
        .unwrap();
        for check in AGENT_RUNTIME_LOGIN_CHECKS {
            let named = failure.clone().with_check(Some(check));
            assert_eq!(named.check.as_deref(), Some(check));
            named.validate().unwrap();
        }
        for unlisted in ["credential_overlay", "/home/me/.codex/auth.json", ""] {
            assert_eq!(failure.clone().with_check(Some(unlisted)).check, None);
        }
        assert!(
            serde_json::to_value(&failure)
                .unwrap()
                .get("check")
                .is_none()
        );
        let mut stored = serde_json::to_value(
            failure
                .clone()
                .with_check(Some("provider_account_login_exposed")),
        )
        .unwrap();
        assert_eq!(stored["check"], "provider_account_login_exposed");
        stored["check"] = serde_json::json!("credential_overlay");
        let unlisted: AgentRuntimeTargetFailureV1 = serde_json::from_value(stored).unwrap();
        assert!(unlisted.validate().is_err());
    }

    #[test]
    fn destructive_source_stop_policy_round_trips_in_the_durable_intent() {
        assert!(AgentRuntimeSourceStopPolicyV1::Preserve.requires_idle());
        assert!(!AgentRuntimeSourceStopPolicyV1::Discard.requires_idle());

        let legacy = serde_json::to_value(intent()).unwrap();
        assert!(legacy.get("sourceStopPolicy").is_none());
        let legacy: AgentRuntimeTransitionIntentV1 = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            legacy.source_stop_policy,
            AgentRuntimeSourceStopPolicyV1::Preserve
        );

        let mut encoded = serde_json::to_value(intent()).unwrap();
        encoded["sourceStopPolicy"] = serde_json::json!("discard");

        let decoded: AgentRuntimeTransitionIntentV1 = serde_json::from_value(encoded).unwrap();

        assert_eq!(
            serde_json::to_value(decoded).unwrap()["sourceStopPolicy"],
            serde_json::json!("discard")
        );
    }

    #[test]
    fn profile_switch_preserves_reasoning_effort() {
        let mut source = serde_json::to_value(native_selection()).unwrap();
        source["effort"] = serde_json::json!("xhigh");
        let source = serde_json::from_value(source).unwrap();
        let mut replacement = intent();
        replacement.source = source;

        let target = replacement.target_selection_at(120).unwrap();

        assert_eq!(
            serde_json::to_value(target).unwrap()["effort"],
            serde_json::json!("xhigh")
        );
    }

    /// A Chat's pick of another model and effort, on its own account and
    /// runtime.
    fn turn_settings_intent() -> AgentRuntimeTransitionIntentV1 {
        let mut change = intent();
        change.source.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        change.source_authority = structured_authority();
        change.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        change.target_execution_profile = change.source.execution_profile.clone();
        change.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(AgentSpawnModelSelectionV1::parse("gpt-5.4").unwrap()),
            effort: Some(AgentSpawnEffortSelectionV1::parse("high").unwrap()),
            permission_mode: None,
        });
        change
    }

    #[test]
    fn a_change_of_turn_settings_commits_in_place_as_a_completed_transition() {
        let change = turn_settings_intent();
        assert!(change.changes_only_turn_settings());

        let record = AgentRuntimeTransitionRecordV1::committed_in_place(change.clone()).unwrap();

        assert_eq!(record.state, AgentRuntimeTransitionStateV1::Committed);
        // What an older backend's history check asks of a completed
        // transition: it reads this one as such.
        assert_eq!(record.journal_revision, 4);
        assert!(record.last_repair_operation_id.is_none());
        assert_eq!(
            record.target_authority.as_ref(),
            Some(&change.source_authority)
        );
        assert!(record.is_committed_in_place());
        let target = record
            .intent
            .target_selection_at(record.updated_at_ms)
            .unwrap();
        assert_eq!(target.revision, 2);
        assert_eq!(
            serde_json::to_value(&target).unwrap()["model"],
            serde_json::json!("gpt-5.4")
        );
        let stored: AgentRuntimeTransitionRecordV1 =
            serde_json::from_value(serde_json::to_value(&record).unwrap()).unwrap();
        stored.validate().unwrap();
    }

    #[test]
    fn only_named_turn_settings_on_the_same_runtime_commit_in_place() {
        let in_place = |change: AgentRuntimeTransitionIntentV1| {
            change.changes_only_turn_settings()
                && AgentRuntimeTransitionRecordV1::committed_in_place(change).is_ok()
        };
        let high = || Some(AgentSpawnEffortSelectionV1::parse("high").unwrap());

        let mut effort_alone = turn_settings_intent();
        effort_alone.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: high(),
            permission_mode: None,
        });
        assert!(in_place(effort_alone), "the model stays as it runs");

        let mut back_to_auto = turn_settings_intent();
        back_to_auto.source.model = Some(AgentSpawnModelSelectionV1::parse("gpt-5.5").unwrap());
        back_to_auto.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: high(),
            permission_mode: None,
        });
        assert!(!in_place(back_to_auto), "a turn can't name Auto");

        let mut permissions = turn_settings_intent();
        permissions
            .target_launch_selection
            .as_mut()
            .unwrap()
            .permission_mode = Some(ProviderPermissionModeV1::AutoEdit);
        assert!(!in_place(permissions));

        let mut account = turn_settings_intent();
        account.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-home".into(),
            credential_generation: Some("credential-v1".into()),
        };
        assert!(!in_place(account));

        let mut terminal = turn_settings_intent();
        terminal.source = native_selection();
        terminal.source_authority = native_authority();
        assert!(!in_place(terminal));

        let mut unchanged = turn_settings_intent();
        unchanged.target_launch_selection = None;
        assert!(!in_place(unchanged));
    }

    #[test]
    fn a_completed_transition_to_another_runtime_is_not_in_place() {
        let mut elsewhere =
            AgentRuntimeTransitionRecordV1::committed_in_place(turn_settings_intent()).unwrap();
        let Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }) =
            elsewhere.target_authority.as_mut()
        else {
            unreachable!();
        };
        binding.binding_revision = 2;

        elsewhere.validate().unwrap();
        assert!(!elsewhere.is_committed_in_place());
    }

    #[test]
    fn selection_only_transition_replaces_model_and_effort_in_place() {
        // Same interaction + execution profile; only the launch selection moves.
        let mut switch = intent();
        switch.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        switch.target_execution_profile = switch.source.execution_profile.clone();
        assert!(matches!(
            switch.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "target",
                ..
            })
        ));

        switch.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
            effort: Some(AgentSpawnEffortSelectionV1::parse("xhigh").unwrap()),
            permission_mode: None,
        });
        switch.validate().unwrap();

        let target = switch.target_selection_at(120).unwrap();
        assert_eq!(
            serde_json::to_value(&target).unwrap()["model"],
            serde_json::json!("gpt-5.6-sol")
        );
        assert_eq!(
            serde_json::to_value(&target).unwrap()["effort"],
            serde_json::json!("xhigh")
        );

        // A full snapshot with None values clears the selection back to Auto.
        let mut source = serde_json::to_value(native_selection()).unwrap();
        source["model"] = serde_json::json!("gpt-5.6-sol");
        let mut clearing = intent();
        clearing.source = serde_json::from_value(source).unwrap();
        clearing.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        clearing.target_execution_profile = clearing.source.execution_profile.clone();
        clearing.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: None,
        });
        clearing.validate().unwrap();
        let cleared = clearing.target_selection_at(120).unwrap();
        assert_eq!(cleared.model, None);
        assert_eq!(cleared.effort, None);

        // A snapshot equal to the source changes nothing and is rejected.
        let mut noop = intent();
        noop.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        noop.target_execution_profile = noop.source.execution_profile.clone();
        noop.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: noop.source.model.clone(),
            effort: noop.source.effort.clone(),
            permission_mode: None,
        });
        assert!(matches!(
            noop.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "target",
                ..
            })
        ));
    }

    #[test]
    fn persisted_native_successor_requires_its_effective_create_key() {
        let mut switch = intent();
        switch.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        switch.target_execution_profile = switch.source.execution_profile.clone();
        switch.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
            effort: None,
            permission_mode: None,
        });
        let admitted = AgentRuntimeTransitionRecordV1::admitted(switch).unwrap();
        let stopped = advance_agent_runtime_transition_v1(
            &admitted,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: admitted.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        let mut persisted = advance_agent_runtime_transition_v1(
            &stopped,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: stopped.intent.operation_id.clone(),
                expected_journal_revision: stopped.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                    workspace: None,
                    authority: Box::new(native_authority()),
                    launch_idempotency_key: Some("runtime-native-successor-key".into()),
                },
                advanced_at_ms: 130,
            },
        )
        .unwrap();

        persisted.target_launch_idempotency_key = None;

        assert!(persisted.validate().is_err());
    }

    #[test]
    fn one_transition_can_replace_interaction_and_credentials_from_one_snapshot() {
        let mut replacement = intent();
        replacement.target_execution_profile = AgentExecutionProfileV1::ProviderDefault;
        replacement.validate().unwrap();

        let target = replacement.target_selection_at(120).unwrap();
        assert_eq!(
            target.interaction_profile,
            AgentInteractionProfileV1::StructuredProtocol
        );
        assert_eq!(
            target.execution_profile,
            AgentExecutionProfileV1::ProviderDefault
        );
    }

    #[test]
    fn target_authority_must_keep_the_exact_conversation_and_credential() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let stopped = advance_agent_runtime_transition_v1(
            &admitted,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        let mut wrong = structured_authority();
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &mut wrong else {
            unreachable!();
        };
        binding.provider_conversation_ref = Some("conversation-other".into());

        assert!(
            advance_agent_runtime_transition_v1(
                &stopped,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: stopped.intent.operation_id.clone(),
                    expected_journal_revision: 2,
                    advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                        workspace: None,
                        launch_idempotency_key: None,
                        authority: Box::new(wrong),
                    },
                    advanced_at_ms: 130,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn corrected_successor_preserves_the_stopped_source_and_conversation() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let stopped = advance_agent_runtime_transition_v1(
            &admitted,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        let parked = advance_agent_runtime_transition_v1(
            &stopped,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: stopped.intent.operation_id.clone(),
                expected_journal_revision: 2,
                advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                    replacement_workspace: None,
                    failure: AgentRuntimeTargetFailureV1::new(
                        AgentRuntimeTargetFailureKindV1::LaunchFailed,
                        "claude_launch_failed",
                    )
                    .unwrap(),
                    replacement_authority:
                        AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
                },
                advanced_at_ms: 130,
            },
        )
        .unwrap();
        let mut successor_intent = parked.intent.clone();
        successor_intent.operation_id = OperationIdV1::new("runtime-transition-2").unwrap();
        successor_intent.idempotency_key = "switch-agent-1-to-chat-corrected".into();
        successor_intent.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-corrected".into(),
            credential_generation: Some("credential-corrected-1".into()),
        };
        successor_intent.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(AgentSpawnModelSelectionV1::parse("claude-opus-4-1").unwrap()),
            effort: None,
            permission_mode: None,
        });
        successor_intent.requested_at_ms = 140;
        let (superseded, successor) = supersede_agent_runtime_transition_v1(
            &parked,
            &AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent,
                superseded_at_ms: 140,
            },
        )
        .unwrap();

        assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
        assert_eq!(
            successor.state,
            AgentRuntimeTransitionStateV1::SourceStopped
        );
        assert_eq!(successor.intent.source, parked.intent.source);
        assert_eq!(
            successor.intent.source_authority,
            parked.intent.source_authority
        );
        assert_eq!(
            successor.intent.provider_conversation_ref,
            parked.intent.provider_conversation_ref
        );
        assert_eq!(
            successor.predecessor_operation_id,
            Some(parked.intent.operation_id.clone())
        );
        assert_ne!(
            successor.intent.target_execution_profile, successor.intent.source.execution_profile,
            "a corrected successor may change both target profile and credential after stop"
        );

        let mut restore_source = parked.intent.clone();
        restore_source.operation_id = OperationIdV1::new("runtime-transition-restore").unwrap();
        restore_source.idempotency_key = "switch-agent-1-restore-source".into();
        restore_source.target_interaction_profile = parked.intent.source.interaction_profile;
        restore_source.target_execution_profile = parked.intent.source.execution_profile.clone();
        restore_source.requested_at_ms = 140;
        let (_, restored) = supersede_agent_runtime_transition_v1(
            &parked,
            &AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent: restore_source,
                superseded_at_ms: 140,
            },
        )
        .unwrap();
        assert_eq!(
            restored.intent.target_interaction_profile,
            restored.intent.source.interaction_profile
        );
        assert_eq!(
            restored.intent.target_execution_profile,
            restored.intent.source.execution_profile
        );

        let mut equivalent_target = parked.intent.clone();
        equivalent_target.operation_id = OperationIdV1::new("runtime-transition-3").unwrap();
        equivalent_target.idempotency_key = "switch-agent-1-to-chat-equivalent".into();
        equivalent_target.target_launch_selection = Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: None,
        });
        equivalent_target.requested_at_ms = 140;
        let (_, equivalent) = supersede_agent_runtime_transition_v1(
            &parked,
            &AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent: equivalent_target,
                superseded_at_ms: 140,
            },
        )
        .unwrap();
        assert_eq!(
            equivalent.state,
            AgentRuntimeTransitionStateV1::SourceStopped
        );
        assert_eq!(
            equivalent.intent.target_execution_profile,
            parked.intent.target_execution_profile
        );
    }

    #[test]
    fn admitted_native_transition_supersedes_with_native_rehost_and_enforces_conversation() {
        let admitted = AgentRuntimeTransitionRecordV1::admitted(intent()).unwrap();
        let AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: source_authority,
        } = admitted.intent.source_authority.clone()
        else {
            unreachable!();
        };
        let mut target_authority = source_authority.clone();
        target_authority.binding.session_id = "session-2".into();
        target_authority.binding.binding_generation = 2;
        target_authority.binding.bound_at_ms = 120;
        target_authority.runner_instance = "runner-instance-2".into();
        target_authority.host_instance_id = "host-instance-2".into();
        target_authority.terminal_epoch = "terminal-epoch-2".into();
        target_authority.updated_at_ms = 120;

        let commit = crate::AgentRuntimeNativeRehostCommitV1 {
            schema_version: crate::AGENT_RUNTIME_NATIVE_REHOST_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new("native-resume-1").unwrap(),
            request_source: crate::AgentRuntimeNativeRehostSourceV1::from_authority(
                &source_authority,
            ),
            source_selection: admitted.intent.source.clone(),
            source_authority: source_authority.clone(),
            repair_transition: Some(crate::AgentRuntimeNativeRehostRepairTransitionV1 {
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: admitted.journal_revision,
                retain_replacement_authority: false,
                retired_replacement_authority: None,
            }),
            target_authority: target_authority.clone(),
            target_execution_profile: admitted.intent.source.execution_profile.clone(),
            target_permission_mode: admitted.intent.source.permission_mode.clone(),
            target_launch_idempotency_key: OperationIdV1::new("launch-resume-1").unwrap(),
            target_provider_launch_reference: None,
            committed_at_ms: 120,
        };

        let superseded =
            crate::supersede_agent_runtime_transition_with_native_rehost_v1(&admitted, &commit)
                .expect("admitted transition must supersede cleanly on native resume");
        assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
        assert_eq!(superseded.journal_revision, 2);
        assert_eq!(superseded.target_failure, None);
        assert_eq!(
            superseded.superseded_by_operation_id.as_ref(),
            Some(&commit.operation_id)
        );
        superseded.validate().unwrap();

        let mut wrong_conversation = commit.clone();
        wrong_conversation
            .target_authority
            .binding
            .provider_conversation_id = Some("different-conversation".into());
        assert!(
            crate::supersede_agent_runtime_transition_with_native_rehost_v1(
                &admitted,
                &wrong_conversation,
            )
            .is_err(),
            "native resume superseding an admitted transition must preserve conversation identity"
        );
    }

    /// A Chat on Claude that goes on with Codex, on one of its logins (#2857).
    fn move_to_codex() -> AgentRuntimeTransitionIntentV1 {
        let mut source = native_selection();
        source.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        AgentRuntimeTransitionIntentV1 {
            source,
            source_authority: structured_authority(),
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "codex-work".into(),
                credential_generation: Some("codex-v1".into()),
            },
            target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
                model: None,
                effort: None,
                permission_mode: Some(ProviderPermissionModeV1::Default),
            }),
            target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
            ..intent()
        }
    }

    /// The Agent goes back to where a move that couldn't settle began. The Chat
    /// it leaves is another provider's, which only such a successor may hold.
    #[test]
    fn only_a_way_back_leaves_the_chat_of_another_provider() {
        let advance = |record: &AgentRuntimeTransitionRecordV1, advance| {
            advance_agent_runtime_transition_v1(
                record,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: record.intent.operation_id.clone(),
                    expected_journal_revision: record.journal_revision,
                    advance,
                    advanced_at_ms: 120,
                },
            )
            .unwrap()
        };
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { mut binding } =
            structured_authority()
        else {
            panic!("a Chat");
        };
        binding.provider_id = ProviderIdV1::new("codex").unwrap();
        binding.provider_conversation_ref = None;
        let admitted = AgentRuntimeTransitionRecordV1::admitted(move_to_codex()).unwrap();
        let stopped = advance(&admitted, AgentRuntimeTransitionAdvanceV1::SourceStopped);
        let parked = advance(
            &stopped,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "codex_launch_failed",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                            binding: binding.clone(),
                        },
                    ))),
                },
            },
        );
        assert_eq!(parked.left_with_another_provider(), None);

        let mut successor_intent = parked.intent.clone();
        successor_intent.operation_id = OperationIdV1::new("way-back").unwrap();
        successor_intent.idempotency_key = "way-back-key".into();
        successor_intent.target_provider_id = None;
        successor_intent.target_launch_selection = None;
        successor_intent.requested_at_ms = 140;
        let (_, back) = supersede_agent_runtime_transition_v1(
            &parked,
            &AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent,
                superseded_at_ms: 140,
            },
        )
        .unwrap();
        assert_eq!(back.left_with_another_provider(), Some(&binding));
        back.validate().unwrap();

        // Where it goes back to a terminal, that start gives the Chat it holds
        // a new runtime. It takes no other provider's Chat for that one.
        let retired_as = |provider: &str| {
            let mut retired = binding.clone();
            retired.provider_id = ProviderIdV1::new(provider).unwrap();
            retired.runtime.runtime_generation = "retired-runtime".into();
            retired.binding_revision += 1;
            advance_agent_runtime_transition_v1(
                &back,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: back.intent.operation_id.clone(),
                    expected_journal_revision: back.journal_revision,
                    advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                        replacement_workspace: None,
                        failure: AgentRuntimeTargetFailureV1::new(
                            AgentRuntimeTargetFailureKindV1::LaunchFailed,
                            "terminal_launch_failed",
                        )
                        .unwrap(),
                        replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                            authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                                AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                                    binding: retired,
                                },
                            ))),
                        },
                    },
                    advanced_at_ms: 150,
                },
            )
        };
        retired_as("codex").unwrap().validate().unwrap();
        assert!(retired_as("gemini").is_err());

        // The way back took the Agent over and was cut off before it said so.
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: mut own } =
            structured_authority()
        else {
            panic!("a Chat");
        };
        assert_eq!(back.clone().replacing_current_chat(&binding), back);
        own.runtime.runtime_generation = "runtime-of-the-way-back".into();
        let again = back.clone().replacing_current_chat(&own);
        assert_eq!(again.left_with_another_provider(), None);
        assert_eq!(
            again.replacement_authority,
            Some(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: own }
            ))
        );

        let mut no_successor = back.clone();
        no_successor.predecessor_operation_id = None;
        assert!(no_successor.validate().is_err());
        binding.agent_id = AgentIdV1::new("another-agent").unwrap();
        let mut foreign = back;
        foreign.replacement_authority = Some(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
        ));
        assert!(foreign.validate().is_err());
    }

    #[test]
    fn a_move_to_another_provider_starts_its_own_conversation_on_a_whole_selection() {
        let plan = move_to_codex();
        plan.validate().unwrap();
        assert!(plan.moves_provider());
        assert!(plan.moves_account());
        assert!(!plan.changes_only_turn_settings());
        assert_eq!(plan.target_provider_id().as_str(), "codex");
        assert_eq!(
            plan.target_conversation_plan(),
            AgentProviderConversationPlanV1::fresh()
        );
        // The source's stop stays fenced by its own conversation.
        assert_eq!(
            plan.provider_conversation_ref.as_option(),
            Some("conversation-1")
        );
        let target = plan.target_selection_at(130).unwrap();
        assert_eq!(target.provider_id.as_str(), "codex");
        assert_eq!(target.execution_profile, plan.target_execution_profile);
        assert_eq!(target.permission_mode, ProviderPermissionModeV1::Default);
        assert_eq!((target.model, target.effort), (None, None));
        // A terminal goes on in the other provider's terminal, and never in
        // its Chat: the person chose the view.
        let terminal = AgentRuntimeTransitionIntentV1 {
            source: native_selection(),
            source_authority: intent().source_authority,
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            ..move_to_codex()
        };
        terminal.validate().unwrap();
        assert!(
            AgentRuntimeTransitionIntentV1 {
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                ..terminal
            }
            .validate()
            .is_err()
        );
        // Without one, the target runs the source's provider, as before.
        assert_eq!(intent().target_provider_id().as_str(), "claude");
        assert!(!intent().moves_provider());
    }

    #[test]
    fn a_move_to_another_provider_is_refused_unless_it_names_another_chat_and_its_mode() {
        let own_provider = AgentRuntimeTransitionIntentV1 {
            target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
            ..move_to_codex()
        };
        let inherited_mode = AgentRuntimeTransitionIntentV1 {
            target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
                model: None,
                effort: None,
                permission_mode: None,
            }),
            ..move_to_codex()
        };
        let to_terminal = AgentRuntimeTransitionIntentV1 {
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            ..move_to_codex()
        };
        let from_terminal = AgentRuntimeTransitionIntentV1 {
            source: native_selection(),
            source_authority: native_authority(),
            ..move_to_codex()
        };
        for refused in [own_provider, inherited_mode, to_terminal, from_terminal] {
            assert!(refused.validate().is_err(), "{refused:?}");
        }
    }

    /// The target of a move is the other provider's Chat in a conversation
    /// of its own, never the source's: it starts there, and a target that
    /// failed there is what a repair replaces.
    #[test]
    fn a_move_advances_on_the_other_providers_own_conversation() {
        let codex_target = || {
            let mut authority = structured_authority_with_conversation(Some("codex-thread-1"));
            let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &mut authority
            else {
                unreachable!();
            };
            binding.provider_id = ProviderIdV1::new("codex").unwrap();
            binding.execution_profile = move_to_codex().target_execution_profile;
            authority
        };
        let advance = |record: &AgentRuntimeTransitionRecordV1, advance, at| {
            advance_agent_runtime_transition_v1(
                record,
                &AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: record.intent.operation_id.clone(),
                    expected_journal_revision: record.journal_revision,
                    advance,
                    advanced_at_ms: at,
                },
            )
        };
        let admitted = AgentRuntimeTransitionRecordV1::admitted(move_to_codex()).unwrap();
        let stopped = advance(
            &admitted,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        )
        .unwrap();

        let started = advance(
            &stopped,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                authority: Box::new(codex_target()),
                launch_idempotency_key: None,
            },
            130,
        )
        .unwrap();
        started.validate().unwrap();
        let repairable = advance(
            &stopped,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "structured_target_failed_after_identity",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(codex_target()))),
                },
            },
            130,
        )
        .unwrap();
        repairable.validate().unwrap();

        let on_the_source = advance(
            &stopped,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                authority: Box::new(structured_authority()),
                launch_idempotency_key: None,
            },
            130,
        );
        assert!(on_the_source.is_err());
    }

    /// Every intent stored before #2857 reads as it did and is written back
    /// unchanged: the field is absent unless a move names it.
    #[test]
    fn a_stored_intent_without_a_provider_move_reads_and_writes_as_before() {
        let stored = serde_json::to_value(intent()).unwrap();
        assert!(stored.get("targetProviderId").is_none());
        let read: AgentRuntimeTransitionIntentV1 = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(read, intent());
        assert_eq!(serde_json::to_value(read).unwrap(), stored);
    }

    /// The intent as a backend before #2857 reads it, which knows no
    /// `targetProviderId`.
    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    #[allow(dead_code)]
    struct IntentBeforeProviderMoves {
        schema_version: u16,
        operation_id: serde_json::Value,
        idempotency_key: serde_json::Value,
        source: serde_json::Value,
        source_authority: serde_json::Value,
        #[serde(default)]
        source_stop_policy: serde_json::Value,
        provider_conversation_ref: serde_json::Value,
        target_interaction_profile: serde_json::Value,
        target_execution_profile: serde_json::Value,
        #[serde(default)]
        target_launch_selection: serde_json::Value,
        #[serde(default)]
        workspace_move: serde_json::Value,
        #[serde(default)]
        pending_scheduled_prompts: serde_json::Value,
        #[serde(default)]
        continues_turn_stopped_by: serde_json::Value,
        requested_at_ms: i64,
    }

    /// A backend that predates moves to another provider refuses a recorded
    /// move instead of reading it as a switch of its own provider, which
    /// would start Claude on a Codex login.
    #[test]
    fn a_backend_before_provider_moves_refuses_a_recorded_move() {
        let switch = serde_json::to_value(intent()).unwrap();
        serde_json::from_value::<IntentBeforeProviderMoves>(switch).unwrap();
        let moved = serde_json::to_value(move_to_codex()).unwrap();
        let error = serde_json::from_value::<IntentBeforeProviderMoves>(moved).unwrap_err();
        assert!(error.to_string().contains("targetProviderId"), "{error}");
    }

    #[test]
    fn a_non_workspace_target_started_transition_can_park_in_repair_required_and_supersede() {
        let mut plan = intent();
        plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
        plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-home".into(),
            credential_generation: Some("credential-home-1".into()),
        };
        let admitted = AgentRuntimeTransitionRecordV1::admitted(plan.clone()).unwrap();
        let stopped = advance_agent_runtime_transition_v1(
            &admitted,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: plan.operation_id.clone(),
                expected_journal_revision: admitted.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 120,
            },
        )
        .unwrap();
        let launch_identity = agent_runtime_native_launch_identity_v1(&plan.operation_id);
        let mut target_authority = native_authority();
        let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &mut target_authority else {
            unreachable!();
        };
        authority.binding.session_id = launch_identity.session_id.clone();
        authority.binding.credential_reference_id = Some("account-home".into());
        authority.binding.binding_generation = 2;
        authority.binding.bound_at_ms = 130;
        authority.updated_at_ms = 130;

        let started = advance_agent_runtime_transition_v1(
            &stopped,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: plan.operation_id.clone(),
                expected_journal_revision: stopped.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                    workspace: None,
                    authority: Box::new(target_authority.clone()),
                    launch_idempotency_key: Some(launch_identity.launch_idempotency_key),
                },
                advanced_at_ms: 130,
            },
        )
        .unwrap();
        assert_eq!(started.state, AgentRuntimeTransitionStateV1::TargetStarted);

        let failure = AgentRuntimeTargetFailureV1::new(
            AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
            "agent_runtime_transition_commit_failed",
        )
        .unwrap();
        // Post-start rejection must retain the exact started target authority.
        for wrong_update in [
            AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            AgentRuntimeReplacementAuthorityUpdateV1::Replace { authority: None },
            AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                    native_authority(),
                ))),
            },
        ] {
            assert!(
                advance_agent_runtime_transition_v1(
                    &started,
                    &AgentRuntimeTransitionAdvanceRequestV1 {
                        schema_version: 1,
                        operation_id: plan.operation_id.clone(),
                        expected_journal_revision: started.journal_revision,
                        advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                            failure: failure.clone(),
                            replacement_authority: wrong_update,
                            replacement_workspace: None,
                        },
                        advanced_at_ms: 140,
                    },
                )
                .is_err()
            );
        }

        let park_request = AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: started.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                failure: failure.clone(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        target_authority.clone(),
                    ))),
                },
                replacement_workspace: None,
            },
            advanced_at_ms: 140,
        };
        let parked = advance_agent_runtime_transition_v1(&started, &park_request).unwrap();
        assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
        assert_eq!(parked.journal_revision, 4);
        assert_eq!(parked.post_start_rejections, 1);
        assert!(parked.target_authority.is_none());
        assert!(parked.target_launch_idempotency_key.is_none());
        assert_eq!(parked.target_failure.as_ref(), Some(&failure));
        assert_eq!(
            parked.replacement_authority,
            Some(AgentRuntimeReplacementAuthorityV1(target_authority.clone()))
        );
        // Replaying the exact same post-start rejection is idempotent.
        assert_eq!(
            advance_agent_runtime_transition_v1(&parked, &park_request).unwrap(),
            parked
        );

        // Superseding transfers the running native target fence to the successor.
        let mut successor_intent = plan.clone();
        successor_intent.operation_id = OperationIdV1::new("runtime-transition-repair-2").unwrap();
        successor_intent.idempotency_key = "repair-after-commit-refusal".into();
        successor_intent.requested_at_ms = 150;
        let (superseded, successor) = supersede_agent_runtime_transition_v1(
            &parked,
            &AgentRuntimeTransitionSupersedeRequestV1 {
                schema_version: 1,
                operation_id: parked.intent.operation_id.clone(),
                expected_journal_revision: parked.journal_revision,
                successor_intent,
                superseded_at_ms: 150,
            },
        )
        .unwrap();
        assert_eq!(superseded.state, AgentRuntimeTransitionStateV1::Superseded);
        assert_eq!(superseded.journal_revision, 5);
        assert_eq!(superseded.post_start_rejections, 1);
        assert!(superseded.replacement_authority.is_none());
        assert_eq!(
            successor.state,
            AgentRuntimeTransitionStateV1::SourceStopped
        );
        assert_eq!(
            successor.replacement_authority,
            Some(AgentRuntimeReplacementAuthorityV1(target_authority))
        );

        // Unrepaired non-repair states and dormant deferred journals cannot carry
        // post-start rejections.
        let mut forged_stopped = stopped;
        forged_stopped.post_start_rejections = 1;
        forged_stopped.journal_revision += 1;
        assert!(forged_stopped.validate().is_err());

        let mut dormant =
            AgentRuntimeTransitionRecordV1::admitted_deferred(AgentRuntimeTransitionIntentV1 {
                target_interaction_profile: AgentInteractionProfileV1::NativeCli,
                target_execution_profile: native_selection().execution_profile,
                ..intent()
            })
            .unwrap();
        dormant.post_start_rejections = 1;
        assert!(dormant.validate().is_err());
    }
}
