use dure_app::{
    AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionProfileV1, AgentProviderConversationPlanV1, AgentRestAfterFailureV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeLaunchSelectionV1,
    AgentRuntimeReplacementAuthorityUpdateV1, AgentRuntimeReplacementAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeSourceStopPolicyV1, AgentRuntimeTargetFailureKindV1,
    AgentRuntimeTargetFailureV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionEffectAuthorizationV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
    AgentRuntimeTransitionStore, AgentRuntimeTransitionSupersedeRequestV1, DomainStore,
    DomainStoreErrorV1, OperationIdV1, ProviderIdV1,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent_runtime_projection::AgentRuntimeSourceSnapshotV1;
use crate::agent_runtime_stop_boundary::{RetainedReason, SourceStopFailure, kept_source};
use crate::hmux_session_inspection::{
    AgentBusyReason, HmuxSessionInspection, HmuxSessionInspectionFailure,
};
use crate::provider_credential_profile::{
    AccountLookup, PreparedProviderCredentialLaunchV1, ProviderCredentialProfileErrorV1,
};
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderOpenRequestV1, StructuredProviderRuntimeErrorKindV1,
    StructuredProviderRuntimeErrorV1,
};

use super::{
    ServiceState, authority_stop_fence, now_ms, query_hmux_for_runtime_transition, valid_token,
};

mod account_conversations;
mod admission;
mod at_rest;
pub(crate) use at_rest::{
    AgentRuntimeAtRestProjectionV1, AskedV1, Look, Tried, ask as ask_at_rest, ask_locked,
    holding as at_rest_holding, settle_restarts, try_locked as try_at_rest_locked,
};
mod held_wake;
pub(crate) use held_wake::HeldWakes;
mod inspection;
pub(crate) mod left_work;
pub(crate) mod project_move;
mod provider_handover;
mod provider_move;
#[cfg(test)]
mod provider_move_account_tests;
#[cfg(test)]
mod provider_move_at_rest_tests;
#[cfg(test)]
pub(crate) use inspection::AgentRuntimeInspectObservationV1;
use inspection::inspect_projection_locked;
pub(crate) use inspection::{
    AgentRuntimeProjectionInspectObservationV1, inspect, inspect_projection,
};
pub(super) mod deferred;
mod drive;
pub(super) use drive::drive_locked;
use drive::drive_prepared;
mod request_replay;
#[cfg(test)]
pub(super) use request_replay::apply;
pub(super) use request_replay::{
    apply_asked_locked, apply_locked, apply_recovery_locked, apply_with_override,
};
pub(super) mod native;
mod replacement;
pub(super) use replacement::retry_parked_chat;
pub(super) mod schedule_notice;
mod session_settings;
pub(crate) use session_settings::{
    api_error, limit_message, provider_home, running_model, successor_model, terminal_conversation,
};
pub(super) mod source_background_work;
mod successor_prompt;
pub(crate) use provider_move::{conversation_refusal, takes_agent};
pub(crate) use successor_prompt::HeldNotice;
#[cfg(test)]
pub(crate) use successor_prompt::inbox_message_ids;
pub(crate) use successor_prompt::tell_moved_target;
pub(crate) use successor_prompt::tell_restored_session;
mod workspace;
use admission::validate_replay;
use source_background_work::{
    only_scheduled_prompts, recorded_running_work, refuse_busy_structured_source,
    refuse_recorded_work, scheduled_work, shows_structured_rest, source_busy_refusal,
    structured_source_busy_reason,
};
pub(crate) use workspace::{
    RuntimeWorkspaceError, WORKSPACE_UNAVAILABLE, is_workspace_unavailable, runtime_workspace,
};

/// Fixed diagnostic code recorded on `repair_required` when a started target's
/// commit is refused for a deterministic reason that retrying cannot change.
pub(crate) const COMMIT_REFUSED_CODE: &str = "agent_runtime_transition_commit_failed";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentRuntimeTransitionApplyBodyV1 {
    pub(crate) schema_version: u16,
    pub(crate) agent_id: dure_app::AgentIdV1,
    pub(crate) target_interaction_profile: AgentInteractionProfileV1,
    #[serde(default)]
    pub(crate) expected_source_revision: Option<i64>,
    /// The exact journal being replaced, checked while holding the agent lock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_operation_id: Option<OperationIdV1>,
    /// Keeping the current login is valid only before this exact switch starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_journal_revision: Option<i64>,
    #[serde(default)]
    pub(crate) source_stop_policy: AgentRuntimeSourceStopPolicyV1,
    /// Refuses a source that still runs, idle or not, so continuing an ended
    /// conversation never stops one. A backend that takes it declares
    /// `agent_runtime.transition.only_if_ended.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) only_if_ended: bool,
    /// The person saw that this switch makes an account share its
    /// conversations, and agreed. A backend that takes it answers
    /// `provider_recovery.get` with `ownConversations`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) share_conversations: bool,
    #[serde(default)]
    pub(crate) target_execution_profile: Option<AgentExecutionProfileV1>,
    /// Another provider the Agent goes on with, on `target_execution_profile`,
    /// one of that provider's logins (#2857). A backend that takes it
    /// declares `agent_runtime.transition.provider_move.v1` for a Chat's move
    /// to Codex and `…provider_move.terminal.v1` for a terminal's; for a move
    /// to Claude `…provider_move.to_claude.v1` and
    /// `…provider_move.terminal.to_claude.v1`. One that predates it refuses
    /// the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target_provider_id: Option<ProviderIdV1>,
    /// Complete target launch selection; absent inherits the source values.
    #[serde(default)]
    pub(crate) target_launch_selection: Option<AgentRuntimeLaunchSelectionV1>,
}

impl AgentRuntimeTransitionApplyBodyV1 {
    /// The provider this change moves an Agent on `source` to: none when it
    /// names none, or the source's own.
    pub(crate) fn provider_move_from(&self, source: &ProviderIdV1) -> Option<&ProviderIdV1> {
        self.target_provider_id
            .as_ref()
            .filter(|provider| *provider != source)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentRuntimeInspectBodyV1 {
    pub(crate) schema_version: u16,
    pub(crate) agent_id: AgentIdV1,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentRuntimeRepairIntentInspectBodyV1 {
    pub(crate) schema_version: u16,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) operation_id: OperationIdV1,
    pub(crate) expected_journal_revision: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRuntimeTransitionApplyReceiptV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    selection_revision: i64,
    provider_id: ProviderIdV1,
    execution_profile: AgentExecutionProfileV1,
    permission_mode: dure_app::ProviderPermissionModeV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<dure_app::AgentSpawnModelSelectionV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<dure_app::AgentSpawnEffortSelectionV1>,
    provider_conversation_ref: Option<String>,
    authority: AgentRuntimeBindingAuthorityV1,
    launch_idempotency_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transition_lineage: Option<AgentRuntimeTransitionLineageV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule_notice: Option<schedule_notice::ScheduleNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resume_from_preference: Option<hmux_client::ResumeChoice>,
    /// The same for the word to continue a stopped turn, where no schedule
    /// went with it (#4621). A field of its own, as an app from before it says
    /// of the other that schedules may not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_notice: Option<schedule_notice::ScheduleNotice>,
    /// What the previous provider had scheduled to run later when this
    /// transition ended it (`pending_scheduled_prompts`), so a client can say
    /// so where the target was not told.
    #[serde(skip_serializing_if = "Option::is_none")]
    scheduled_before_restart: Option<Vec<dure_app::AgentRuntimeScheduledPromptV1>>,
    /// Why the previous provider's turn had stopped when this transition
    /// moved it to another account, which continues it there
    /// (`continues_turn_stopped_by`): a person's move tells the target, and
    /// automatic recovery's own prompt does for its moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    continues_turn_stopped_by: Option<dure_app::AgentTurnFailureReasonV1>,
    /// The provider this transition moved the Agent from (#2857): a terminal
    /// has no timeline whose notice says so, as a Chat has.
    #[serde(skip_serializing_if = "Option::is_none")]
    moved_from_provider: Option<ProviderIdV1>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuntimeTransitionLineageV1 {
    operation_id: OperationIdV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    predecessor_operation_id: Option<OperationIdV1>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRuntimeRepairIntentInspectObservationV1 {
    #[serde(flatten)]
    status: InspectedIntentStatus,
    schema_version: u16,
    agent_id: AgentIdV1,
    operation_id: OperationIdV1,
    journal_revision: i64,
    source_selection_revision: i64,
    source_interaction_profile: AgentInteractionProfileV1,
    source_execution_profile: AgentExecutionProfileV1,
    source_launch_selection: AgentRuntimeLaunchSelectionV1,
    target_interaction_profile: AgentInteractionProfileV1,
    target_execution_profile: AgentExecutionProfileV1,
    target_launch_selection: AgentRuntimeLaunchSelectionV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_move_plan: Option<AgentRuntimeTransitionIntentV1>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum InspectedIntentStatus {
    Admitted,
    RepairRequired {
        target_failure: AgentRuntimeTargetFailureV1,
    },
}

enum AdmissionOutcome {
    AlreadySelected {
        source: Box<(AgentRuntimeSelectionV1, AgentRuntimeBindingAuthorityV1)>,
        retain: Option<Box<AgentRuntimeTransitionAdvanceRequestV1>>,
    },
    /// A transition to drive, with its target login when the admission
    /// prepared it before admitting the change (#2662).
    Transition(
        Box<AgentRuntimeTransitionRecordV1>,
        Option<Box<PreparedProviderCredentialLaunchV1>>,
    ),
    Replayed(Box<AgentRuntimeTransitionRecordV1>),
    /// A request that asked to wait for its Agent's rest found the source
    /// busy, after its target passed every check (#3902).
    Kept(Box<at_rest::KeptSource>),
    /// A waiting change applying itself found its target refused (#3902):
    /// the source is at rest, and the change can't apply as things are.
    TargetRefused(Box<super::BackendDispatchError>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SourceObservationFailure {
    NativeAuthorityStale,
    ProviderConversationUnavailable { source_exited: bool },
    ProviderConversationStale,
}

impl SourceObservationFailure {
    fn admission_error(self) -> super::BackendDispatchError {
        let code = match self {
            Self::NativeAuthorityStale => "agent_runtime_native_authority_stale",
            Self::ProviderConversationUnavailable { .. } => {
                "agent_runtime_provider_conversation_unavailable"
            }
            Self::ProviderConversationStale => "agent_runtime_provider_conversation_stale",
        };
        match self {
            Self::ProviderConversationUnavailable {
                source_exited: true,
            } => super::BackendDispatchError::terminal(code),
            _ => super::BackendDispatchError::from(code),
        }
    }
}

#[derive(Debug)]
pub(super) enum TransitionDriveOutcome {
    Committed(Box<AgentRuntimeTransitionApplyReceiptV1>),
    Deferred,
    /// The stop kept the source as it was; when it said why, the reason a
    /// client explains (a busy source's reason, or the stop's own code), and
    /// the login it is about when that isn't the Agent's own.
    SourceRetained(RetainedReason),
    RepairRequired,
    Superseded,
}

pub(super) enum TargetStartFailure {
    RepairRequired {
        failure: AgentRuntimeTargetFailureV1,
        replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1,
        replacement_workspace: Option<Box<dure_app::WorkspaceRecordV1>>,
    },
    Retryable(String),
}

impl TargetStartFailure {
    pub(super) fn repair(
        kind: AgentRuntimeTargetFailureKindV1,
        provider_code: impl Into<String>,
    ) -> Self {
        Self::RepairRequired {
            failure: AgentRuntimeTargetFailureV1::from_untrusted_provider_diagnostic(
                kind,
                provider_code,
            ),
            replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            replacement_workspace: None,
        }
    }

    /// The same repair, naming the login check its target failed (#2662).
    pub(super) fn with_check(self, check: Option<&str>) -> Self {
        match self {
            Self::RepairRequired {
                failure,
                replacement_authority,
                replacement_workspace,
            } => Self::RepairRequired {
                failure: failure
                    .with_check(check.map(crate::runtime_login_failures::journal_check)),
                replacement_authority,
                replacement_workspace,
            },
            retryable => retryable,
        }
    }

    pub(super) fn with_replacement_authority(
        self,
        authority: Option<AgentRuntimeBindingAuthorityV1>,
    ) -> Self {
        match self {
            Self::RepairRequired {
                failure,
                replacement_workspace,
                ..
            } => Self::RepairRequired {
                failure,
                replacement_workspace,
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: authority
                        .map(AgentRuntimeReplacementAuthorityV1)
                        .map(Box::new),
                },
            },
            other => other,
        }
    }

    fn at_workspace(mut self, workspace: Option<Box<dure_app::WorkspaceRecordV1>>) -> Self {
        if let Self::RepairRequired {
            replacement_workspace,
            ..
        } = &mut self
        {
            *replacement_workspace = workspace;
        }
        self
    }

    pub(super) fn retryable(code: impl Into<String>) -> Self {
        Self::Retryable(code.into())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TransitionKind {
    StructuredTarget,
    NativeTarget,
}

fn transition_kind(
    source: &AgentRuntimeSelectionV1,
    target_interaction_profile: AgentInteractionProfileV1,
    target_execution_profile: &AgentExecutionProfileV1,
    launch_selection_changed: bool,
    same_selection_replacement: bool,
) -> Result<TransitionKind, String> {
    let profile_changed = source.interaction_profile != target_interaction_profile;
    let execution_changed = source.execution_profile != *target_execution_profile;
    if !profile_changed
        && !execution_changed
        && !launch_selection_changed
        && !same_selection_replacement
    {
        return Err("agent_runtime_transition_direction_unsupported".into());
    }
    match target_interaction_profile {
        AgentInteractionProfileV1::StructuredProtocol
            if profile_changed
                || source.interaction_profile == AgentInteractionProfileV1::StructuredProtocol =>
        {
            Ok(TransitionKind::StructuredTarget)
        }
        AgentInteractionProfileV1::NativeCli => Ok(TransitionKind::NativeTarget),
        _ => Err("agent_runtime_transition_direction_unsupported".into()),
    }
}

fn drive_outcome(
    outcome: TransitionDriveOutcome,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, super::BackendDispatchError> {
    match outcome {
        TransitionDriveOutcome::Committed(receipt) => Ok(*receipt),
        TransitionDriveOutcome::Deferred => Err(super::BackendDispatchError::terminal(
            "agent_runtime_target_deferred",
        )),
        TransitionDriveOutcome::SourceRetained(reason) => Err(kept_source(reason)),
        TransitionDriveOutcome::RepairRequired => Err(repair_required_error()),
        TransitionDriveOutcome::Superseded => Err(superseded_error()),
    }
}

async fn observe_replayed_repair(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, super::BackendDispatchError> {
    transition.validate().map_err(repair_store_error)?;
    match transition.state {
        AgentRuntimeTransitionStateV1::Committed => {
            let selection = state
                .store
                .agent_runtime_selection(&transition.intent.source.agent_id)
                .await
                .map_err(repair_store_error)?
                .ok_or_else(|| {
                    super::BackendDispatchError::from("agent_runtime_repair_store_failed")
                })?;
            let expected = transition
                .intent
                .target_selection_at(transition.updated_at_ms)
                .map_err(repair_store_error)?;
            if selection != expected {
                return Err(super::BackendDispatchError::terminal(
                    "agent_runtime_repair_conflict",
                ));
            }
            let authority = transition.target_authority.as_ref().ok_or_else(|| {
                super::BackendDispatchError::from("agent_runtime_repair_store_failed")
            })?;
            transition_receipt(state, &selection, authority, transition)
                .await
                .map_err(Into::into)
        }
        AgentRuntimeTransitionStateV1::RepairRequired => Err(repair_required_error()),
        AgentRuntimeTransitionStateV1::Superseded => Err(superseded_error()),
        AgentRuntimeTransitionStateV1::Admitted
        | AgentRuntimeTransitionStateV1::SourceStopped
        | AgentRuntimeTransitionStateV1::TargetStarted => Err(
            super::BackendDispatchError::terminal("agent_runtime_repair_in_progress"),
        ),
        AgentRuntimeTransitionStateV1::SourceRetained => {
            Err(kept_source(RetainedReason::of(transition)))
        }
    }
}

fn repair_required_error() -> super::BackendDispatchError {
    super::BackendDispatchError::terminal("agent_runtime_repair_required")
}

fn superseded_error() -> super::BackendDispatchError {
    super::BackendDispatchError::terminal("agent_runtime_transition_superseded")
}

/// Projects the immutable source and target for action input preparation.
/// The existing negotiated operation also serves admitted intents, without
/// changing the established inspect-v1 or repair-required wire shapes.
pub(crate) async fn inspect_repair_intent(
    state: &ServiceState,
    body: AgentRuntimeRepairIntentInspectBodyV1,
) -> Result<AgentRuntimeRepairIntentInspectObservationV1, String> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1
        || body.expected_journal_revision <= 0
    {
        return Err("agent_runtime_repair_intent_inspect_request_invalid".into());
    }
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    let transition = state
        .store
        .active_agent_runtime_transition(&body.agent_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_runtime_repair_intent_unavailable".to_string())?;
    transition.validate().map_err(store_error)?;
    if transition.intent.operation_id != body.operation_id
        || transition.journal_revision != body.expected_journal_revision
    {
        return Err("agent_runtime_repair_intent_conflict".into());
    }
    let status = match transition.state {
        AgentRuntimeTransitionStateV1::Admitted => InspectedIntentStatus::Admitted,
        AgentRuntimeTransitionStateV1::RepairRequired => InspectedIntentStatus::RepairRequired {
            target_failure: transition
                .target_failure
                .clone()
                .ok_or_else(|| "agent_runtime_repair_intent_conflict".to_string())?,
        },
        _ => return Err("agent_runtime_repair_intent_conflict".into()),
    };
    let source_launch_selection = AgentRuntimeLaunchSelectionV1 {
        model: transition.intent.source.model.clone(),
        effort: transition.intent.source.effort.clone(),
        permission_mode: Some(transition.intent.source.permission_mode.clone()),
    };
    let mut target_launch_selection = transition.intent.effective_launch_selection();
    target_launch_selection.permission_mode = Some(transition.intent.effective_permission_mode());
    let workspace_move_plan = transition
        .intent
        .workspace_move
        .as_ref()
        .map(|_| transition.intent.clone());
    Ok(AgentRuntimeRepairIntentInspectObservationV1 {
        status,
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: body.agent_id,
        operation_id: body.operation_id,
        journal_revision: transition.journal_revision,
        source_selection_revision: transition.intent.source.revision,
        source_interaction_profile: transition.intent.source.interaction_profile,
        source_execution_profile: transition.intent.source.execution_profile,
        source_launch_selection,
        target_interaction_profile: transition.intent.target_interaction_profile,
        target_execution_profile: transition.intent.target_execution_profile,
        target_launch_selection,
        workspace_move_plan,
    })
}

/// The receipt of a transition that has just applied its target: that
/// target's authority still names the conversation the transition resumed.
async fn transition_receipt(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, String> {
    let receipt = committed_receipt(state, selection, authority, transition).await?;
    authority
        .validate_for_transition_target(selection, &transition.intent.target_conversation_plan())
        .map_err(store_error)?;
    Ok(receipt)
}

async fn committed_receipt(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, String> {
    let mut receipt = runtime_receipt(selection, authority, Some(transition))?;
    let missed = schedule_notice::pending(state, transition, authority).await?;
    let intent = &transition.intent;
    if intent.pending_scheduled_prompts.is_some() || intent.moves_provider() {
        receipt.schedule_notice = missed;
    } else {
        receipt.turn_notice = missed;
    }
    Ok(receipt)
}

fn runtime_receipt(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    transition: Option<&AgentRuntimeTransitionRecordV1>,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, String> {
    let provider_conversation_ref = match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            authority.binding.provider_conversation_id.clone()
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            binding.provider_conversation_ref.clone()
        }
    };
    authority
        .validate_for_selection(selection)
        .map_err(store_error)?;
    let launch_idempotency_key = match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => selection
            .selected_by_operation_id
            .as_ref()
            .and_then(|operation_id| {
                transition.filter(|transition| transition.intent.operation_id == *operation_id)
            })
            .map(|transition| {
                let target_attempt_operation_id = native::target_attempt_operation_id(transition);
                transition
                    .target_launch_idempotency_key
                    .clone()
                    .map(|key| {
                        dure_app::validate_agent_runtime_native_launch_identity_v1(
                            target_attempt_operation_id,
                            &authority.binding.session_id,
                            &key,
                        )
                        .map_err(store_error)?;
                        Ok(key)
                    })
                    .unwrap_or_else(|| {
                        native::legacy_target_launch_idempotency_key(
                            target_attempt_operation_id,
                            &authority.binding.session_id,
                        )
                    })
            })
            .transpose()?,
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
    };
    Ok(AgentRuntimeTransitionApplyReceiptV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: selection.agent_id.clone(),
        selection_revision: selection.revision,
        provider_id: selection.provider_id.clone(),
        execution_profile: selection.execution_profile.clone(),
        permission_mode: selection.permission_mode.clone(),
        model: selection.model.clone(),
        effort: selection.effort.clone(),
        provider_conversation_ref,
        authority: authority.clone(),
        launch_idempotency_key,
        transition_lineage: transition.map(|record| AgentRuntimeTransitionLineageV1 {
            operation_id: record.intent.operation_id.clone(),
            predecessor_operation_id: record.predecessor_operation_id.clone(),
        }),
        schedule_notice: None,
        resume_from_preference: None,
        turn_notice: None,
        scheduled_before_restart: transition
            .and_then(|record| record.intent.pending_scheduled_prompts.clone()),
        continues_turn_stopped_by: transition
            .and_then(|record| record.intent.continues_turn_stopped_by),
        moved_from_provider: transition
            .filter(|record| record.intent.moves_provider())
            .map(|record| record.intent.source.provider_id.clone()),
    })
}

pub(crate) fn native_rehost_receipt(
    selection: &AgentRuntimeSelectionV1,
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
    durable_receipt: &dure_app::AgentRuntimeNativeRehostReceiptV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, String> {
    durable_receipt
        .validate_for(selection, authority)
        .map_err(store_error)?;
    let binding_authority = AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: authority.clone(),
    };
    let mut receipt = runtime_receipt(selection, &binding_authority, None)?;
    receipt.launch_idempotency_key =
        Some(durable_receipt.launch_idempotency_key.as_str().to_owned());
    Ok(receipt)
}

async fn stable_runtime_receipt(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<AgentRuntimeTransitionApplyReceiptV1, String> {
    let Some(operation_id) = selection.selected_by_operation_id.as_ref() else {
        return runtime_receipt(selection, authority, None);
    };
    if let Some(transition) = state
        .store
        .agent_runtime_transition(operation_id)
        .await
        .map_err(store_error)?
    {
        if transition.state != AgentRuntimeTransitionStateV1::Committed
            || transition
                .intent
                .target_selection_at(transition.updated_at_ms)
                .map_err(store_error)?
                != *selection
        {
            return Err("agent_runtime_transition_commit_stale".into());
        }
        // Commit checked the conversation the target resumed. Since then the
        // live binding may follow a successor its Host verified (Claude's
        // `/clear` or a continued session id, #747) without a new selection,
        // so a stable read validates the binding against the selection only.
        return committed_receipt(state, selection, authority, &transition).await;
    }
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: native_authority,
    } = authority
    else {
        return Err("agent_runtime_transition_commit_stale".into());
    };
    let durable_receipt = state
        .store
        .agent_runtime_native_rehost_receipt(&selection.agent_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_runtime_transition_commit_stale".to_string())?;
    native_rehost_receipt(selection, native_authority, &durable_receipt)
}

async fn stop_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionRecordV1, SourceStopFailure> {
    match &transition.intent.source_authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } => {
            native::stop_source(state, transition).await
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => {
            stop_structured_source(state, transition).await
        }
    }
}

async fn stop_structured_source(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionRecordV1, SourceStopFailure> {
    let runtime = state
        .structured_runtimes
        .resolve(&transition.intent.source.provider_id)
        .ok_or_else(|| {
            SourceStopFailure::Failed("agent_runtime_structured_profile_unavailable".into())
        })?;
    if let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &transition.intent.source_authority
    {
        let provider = left_work::chat_process(state, binding).await;
        left_work::note(state, &transition.intent.operation_id, provider).await;
    }
    if let Err(error) = runtime.stop_replacement_source(transition).await {
        let busy = match (&error.kind, &transition.intent.source_authority) {
            (
                StructuredProviderRuntimeErrorKindV1::SourceBusy,
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            ) => structured_source_busy_reason(state, binding).await,
            _ => None,
        };
        return Err(structured_stop_failure(error, busy));
    }
    advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
    )
    .await
    .map_err(SourceStopFailure::from)
}

/// A structured stop that kept its source says why (#2662). A busy source
/// names what its provider reports doing, as a refusal before admission
/// does, so a client can wait for it, or that it hasn't said it is idle;
/// any other cause names the stop's code.
fn structured_stop_failure(
    error: StructuredProviderRuntimeErrorV1,
    busy: Option<AgentBusyReason>,
) -> SourceStopFailure {
    if !error.retains_source() {
        return SourceStopFailure::Failed(error.code);
    }
    let reason = match error.kind {
        StructuredProviderRuntimeErrorKindV1::SourceBusy => busy
            .unwrap_or(AgentBusyReason::StateUnavailable)
            .code()
            .to_owned(),
        _ => error.code,
    };
    match error.login {
        Some(login) => SourceStopFailure::SourceRetainedFor { reason, login },
        None => SourceStopFailure::SourceRetained(reason),
    }
}

async fn start_structured_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    prepared_profile: PreparedProviderCredentialLaunchV1,
) -> Result<AgentRuntimeTransitionRecordV1, TargetStartFailure> {
    let runtime = state
        .structured_runtimes
        .resolve(transition.intent.target_provider_id())
        .ok_or_else(|| {
            TargetStartFailure::retryable("agent_runtime_structured_profile_unavailable")
        })?;
    let launch = transition.intent.effective_launch_selection();
    project_move::preflight(state, &transition.intent)
        .await
        .map_err(|refused| {
            TargetStartFailure::repair(AgentRuntimeTargetFailureKindV1::TargetInvalid, refused.code)
        })?;
    if transition.intent.workspace_move.is_none() {
        // A chat agent a schedule started may have lost its checkout while it
        // slept or stopped; it resumes in the same folder, as a terminal does.
        // Any other agent is left to the runtime's own workspace checks.
        crate::schedule_runtime::lifecycle::restore_checkout_for_wake(
            state,
            &transition.intent.source.agent_id,
            &transition.intent.operation_id,
            (
                transition.intent.target_provider_id(),
                &transition.intent.target_execution_profile,
            ),
        )
        .await
        .map_err(TargetStartFailure::retryable)?;
    }
    native::retire_native_replacement_target(state, transition).await?;
    // The provider an unsettled move left (#2857) may still run its Chat. An
    // earlier try of this start stopped it before it took the Agent over.
    let agent = &transition.intent.source.agent_id;
    let current = dure_app::AgentTimelineStore::agent_interaction_for_agent(&*state.store, agent)
        .await
        .map_err(|error| TargetStartFailure::retryable(store_error(error)))?;
    if let Some(left) = transition.left_with_another_provider()
        && current.is_some_and(|current| {
            current.interaction_session_id == left.interaction_session_id
                && current.runtime == left.runtime
        })
    {
        let runtime = state.structured_runtimes.resolve(&left.provider_id);
        let runtime = runtime.ok_or_else(|| {
            TargetStartFailure::retryable("agent_runtime_structured_profile_unavailable")
        })?;
        runtime
            .stop_unrecorded(left)
            .await
            .map_err(|error| TargetStartFailure::retryable(error.code))?;
    }
    let request = StructuredProviderOpenRequestV1 {
        agent_id: transition.intent.source.agent_id.clone(),
        execution_profile: transition.intent.target_execution_profile.clone(),
        permission_mode: transition.intent.effective_permission_mode(),
        model: launch.model,
        effort: launch.effort,
        provider_conversation_ref: transition
            .intent
            .target_conversation_plan()
            .as_option()
            .map(str::to_owned),
    };
    let (opened, workspace) = if let Some(movement) = &transition.intent.workspace_move {
        let receipt = runtime
            .open_workspace_replacement(
                request,
                movement.target_workspace.clone(),
                transition,
                prepared_profile.environment(),
            )
            .await
            .map_err(structured_target_failure)?;
        if receipt.workspace != movement.target_workspace {
            return Err(TargetStartFailure::retryable(
                "agent_project_move_target_workspace_mismatch",
            ));
        }
        (receipt.binding, Some(receipt.workspace))
    } else {
        use crate::structured_provider_runtime::StructuredProviderTargetQuiescenceV1::ExactFailedBinding;
        let opened = runtime
            .open_replacement(request, transition, prepared_profile.environment())
            .await;
        if let Err(error) = &opened
            && error.code == crate::managed_structured_runtime::RECOVERY_REQUIRED
            && replacement::is_chat_retry(transition)
            && let ExactFailedBinding(binding) = &error.target_quiescence
        {
            crate::agent_runtime_recovery::record_failed_restart(
                state,
                binding,
                &binding.runtime,
                error,
            )
            .await;
        }
        (opened.map_err(structured_target_failure)?, None)
    };
    record_structured_target(state, transition, opened, workspace).await
}

async fn record_structured_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    opened: dure_app::AgentInteractionBindingV1,
    workspace: Option<dure_app::WorkspaceRecordV1>,
) -> Result<AgentRuntimeTransitionRecordV1, TargetStartFailure> {
    advance(
        state,
        transition,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace,
            authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: opened,
            }),
            launch_idempotency_key: None,
        },
    )
    .await
    .map_err(TargetStartFailure::retryable)
}

fn structured_target_failure(error: StructuredProviderRuntimeErrorV1) -> TargetStartFailure {
    use crate::structured_provider_runtime::{
        StructuredProviderRuntimeErrorKindV1 as Kind, StructuredProviderTargetQuiescenceV1,
    };

    let replacement_authority = match error.target_quiescence {
        StructuredProviderTargetQuiescenceV1::Unknown => {
            return TargetStartFailure::retryable(error.code);
        }
        StructuredProviderTargetQuiescenceV1::NoTarget => None,
        StructuredProviderTargetQuiescenceV1::ExactFailedBinding(binding) => {
            Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: *binding })
        }
    };
    let kind = match error.kind {
        Kind::RequestInvalid => AgentRuntimeTargetFailureKindV1::TargetInvalid,
        Kind::CredentialUnavailable => AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
        Kind::CredentialStale => AgentRuntimeTargetFailureKindV1::CredentialStale,
        Kind::RuntimeConflict => AgentRuntimeTargetFailureKindV1::IdentityMismatch,
        Kind::ExplicitRecoveryRequired => AgentRuntimeTargetFailureKindV1::LaunchFailed,
        Kind::RuntimeUnavailable | Kind::SourceBusy | Kind::LaunchFailed | Kind::StopFailed => {
            return TargetStartFailure::retryable(error.code);
        }
    };
    let failure = TargetStartFailure::repair(kind, error.code).at_workspace(error.target_workspace);
    match replacement_authority {
        Some(authority) => failure.with_replacement_authority(Some(authority)),
        None => failure,
    }
}

enum AdvanceError {
    Clock(String),
    Store(DomainStoreErrorV1),
}

impl AdvanceError {
    fn into_code(self) -> String {
        match self {
            Self::Clock(code) => code,
            Self::Store(error) => store_error(error),
        }
    }
}

async fn advance_transition(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    advance: AgentRuntimeTransitionAdvanceV1,
) -> Result<AgentRuntimeTransitionRecordV1, AdvanceError> {
    let advanced_at_ms = clock_at_least(transition.updated_at_ms).map_err(AdvanceError::Clock)?;
    let advanced = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            advance,
            advanced_at_ms,
        })
        .await
        .map_err(AdvanceError::Store)?;
    if !matches!(
        advanced.state,
        AgentRuntimeTransitionStateV1::Admitted | AgentRuntimeTransitionStateV1::SourceStopped
    ) {
        release_unused_handoffs(state, Some(&transition.intent.source.agent_id)).await;
    }
    crate::agent_runtime_changes::announce(state, &transition.intent.source.agent_id).await;
    Ok(advanced)
}

async fn advance(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    advance: AgentRuntimeTransitionAdvanceV1,
) -> Result<AgentRuntimeTransitionRecordV1, String> {
    advance_transition(state, transition, advance)
        .await
        .map_err(AdvanceError::into_code)
}

/// End the conversation handoffs this backend's switches no longer need: one
/// Agent's once its switch ends, or every Agent's at backend start. A failure
/// leaves them for the next pass; the claim is never handed on by mistake.
pub(crate) async fn release_unused_handoffs(state: &ServiceState, agent: Option<&AgentIdV1>) {
    if let Err(error) = native::handoff::release_unused(state, agent).await {
        tracing::warn!(error = %error, "agent runtime conversation handoffs were not released");
    }
}

async fn inspect_native_source(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    if authority.binding.agent_id != source.agent_id {
        return Err(HmuxSessionInspectionFailure::AuthorityStale);
    }
    query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &authority_stop_fence(authority),
    )
    .await
}

fn validate_source_observation(
    source: &AgentRuntimeSelectionV1,
    provider_conversation: &AgentProviderConversationPlanV1,
    inspection: &HmuxSessionInspection,
) -> Result<(), SourceObservationFailure> {
    if inspection.provider_id != source.provider_id.as_str() {
        return Err(SourceObservationFailure::NativeAuthorityStale);
    }
    if provider_conversation.as_option().is_none()
        && (inspection.is_exited_exact()
            || inspection.turn_completed_count() != Some(0)
            || !inspection.is_agent_quiescent())
    {
        return Err(SourceObservationFailure::ProviderConversationUnavailable {
            source_exited: inspection.is_exited_exact(),
        });
    }
    if inspection.is_exited_exact() {
        return Ok(());
    }
    if inspection
        .provider_conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.as_str())
        != provider_conversation.as_option()
    {
        return Err(SourceObservationFailure::ProviderConversationStale);
    }
    Ok(())
}

/// A restart whose target starts fresh: admission let a source with no
/// conversation defer its target only for that.
fn is_fresh_restart(transition: &AgentRuntimeTransitionRecordV1) -> bool {
    transition.deferred_target.is_some()
        && transition
            .intent
            .provider_conversation_ref
            .as_option()
            .is_none()
}

/// The conversation an exact native source runs now. Its Host verifies the
/// conversation of the exact Session generation and follows Claude's `/clear`
/// and in-process continuations, so its identity wins over the one the binding
/// recorded. The binding's identity stands while the Host reports none.
pub(crate) fn native_source_conversation(
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
) -> Option<String> {
    inspection
        .provider_conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.clone())
        .or_else(|| authority.binding.provider_conversation_id.clone())
}

/// Validates an exact native source against the conversation it runs now and
/// records that conversation on its binding, so every plan made from the
/// source resumes what the process runs rather than what it was bound with.
async fn converge_native_provider_conversation(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
) -> Result<
    (
        dure_app::AgentCheckpointBindingAuthorityV1,
        AgentProviderConversationPlanV1,
    ),
    super::BackendDispatchError,
> {
    let provider_conversation = AgentProviderConversationPlanV1::from_option(
        native_source_conversation(&authority, inspection),
    )
    .map_err(store_error)?;
    validate_source_observation(source, &provider_conversation, inspection)
        .map_err(SourceObservationFailure::admission_error)?;
    let authority = record_native_provider_conversation(state, authority, inspection)
        .await
        .map_err(store_error)?;
    Ok((authority, provider_conversation))
}

/// Records `conversation` on an exact native source's binding when it differs
/// from what the binding already names, keeping the selection and binding
/// generation.
pub(crate) async fn record_native_provider_conversation_id(
    state: &ServiceState,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    conversation: &str,
) -> Result<dure_app::AgentCheckpointBindingAuthorityV1, DomainStoreErrorV1> {
    if authority.binding.provider_conversation_id.as_deref() == Some(conversation) {
        return Ok(authority);
    }
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, conversation)
        .await
}

/// Records on an exact native source's binding the conversation its Host
/// names, keeping the selection and binding generation.
pub(crate) async fn record_native_provider_conversation(
    state: &ServiceState,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
) -> Result<dure_app::AgentCheckpointBindingAuthorityV1, DomainStoreErrorV1> {
    match native_source_conversation(&authority, inspection) {
        Some(conversation) => {
            record_native_provider_conversation_id(state, authority, &conversation).await
        }
        None => Ok(authority),
    }
}

/// The source authority a close freezes. A native binding learns its
/// conversation only when the app or a runtime change asks the Host, which
/// never happens for a Run no app presents, so a close first asks the exact
/// Session generation's Host and records the conversation it names; the
/// stopped Agent keeps it to resume. A Host that cannot answer within its
/// bounded query, or a binding that moved meanwhile, leaves the binding as
/// recorded for close admission to judge: a stop never depends on the Host's
/// answer. A structured binding already records what its provider reported.
pub(crate) async fn close_source_authority(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: AgentRuntimeBindingAuthorityV1,
) -> AgentRuntimeBindingAuthorityV1 {
    let native = match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => authority,
        structured => return structured,
    };
    let native = match inspect_native_source(state, source, &native).await {
        Ok(inspection) if inspection.provider_id == source.provider_id.as_str() => {
            record_native_provider_conversation(state, native.clone(), &inspection)
                .await
                .unwrap_or(native)
        }
        _ => native,
    };
    AgentRuntimeBindingAuthorityV1::NativeCli { authority: native }
}

pub(super) fn runtime_transition_identity(
    attempt_id: &str,
) -> Result<(OperationIdV1, String), String> {
    dure_app::agent_runtime_transition_identity(attempt_id)
        .map_err(|_| "agent_runtime_transition_request_invalid".to_string())
}

fn runtime_operation_identity(
    domain: &[u8],
    fields: &[&[u8]],
) -> Result<(OperationIdV1, String), String> {
    let mut digest = Sha256::new();
    digest.update(domain);
    for field in fields {
        update_digest_field(&mut digest, field);
    }
    let digest = format!("{:x}", digest.finalize());
    let idempotency_key = format!("runtime-attempt-{digest}");
    if !valid_token(&idempotency_key) {
        return Err("agent_runtime_transition_request_invalid".into());
    }
    let operation_id = OperationIdV1::new(format!("runtime-transition-{digest}"))
        .map_err(|_| "agent_runtime_transition_request_invalid".to_string())?;
    Ok((operation_id, idempotency_key))
}

/// What the ID of every stop a transition takes of its own source starts
/// with. A person's stop, a target's cleanup and a Host's own `kill` name
/// theirs otherwise.
const SOURCE_STOP_PREFIX: &str = "runtime-stop-";

/// Whether `stop_id` names a transition's stop of its own source.
pub(super) fn is_source_stop_identity(stop_id: &str) -> bool {
    stop_id.starts_with(SOURCE_STOP_PREFIX)
}

pub(super) fn stop_identity(operation_id: &OperationIdV1, runtime_revision: u64) -> String {
    let digest = Sha256::digest(
        format!(
            "dure-agent-runtime-stop/v1\0{}\0{runtime_revision}",
            operation_id.as_str()
        )
        .as_bytes(),
    );
    format!("{SOURCE_STOP_PREFIX}{digest:x}")
}

pub(super) fn quiescent_stop_identity(
    operation_id: &OperationIdV1,
    runtime_revision: u64,
    observed_through_output_seq: u64,
) -> String {
    let digest = Sha256::digest(
        format!(
            "dure-agent-runtime-quiescent-stop/v1\0{}\0{runtime_revision}\0{observed_through_output_seq}",
            operation_id.as_str()
        )
        .as_bytes(),
    );
    format!("{SOURCE_STOP_PREFIX}{digest:x}")
}

fn update_digest_field(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value);
}

fn clock_at_least(minimum: i64) -> Result<i64, String> {
    now_ms()
        .map(|value| value.max(minimum))
        .map_err(|_| "agent_runtime_clock_unavailable".into())
}

fn store_error(error: DomainStoreErrorV1) -> String {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => {
            "agent_runtime_transition_request_invalid".into()
        }
        DomainStoreErrorV1::IdentityConflict { .. }
        | DomainStoreErrorV1::IdempotencyConflict { .. }
        | DomainStoreErrorV1::RevisionConflict { .. } => "agent_runtime_transition_conflict".into(),
        _ => "agent_runtime_transition_store_failed".into(),
    }
}

fn repair_store_error(error: DomainStoreErrorV1) -> super::BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => {
            super::BackendDispatchError::terminal("agent_runtime_repair_request_invalid")
        }
        DomainStoreErrorV1::InvalidEventStream { .. }
        | DomainStoreErrorV1::IdentityConflict { .. }
        | DomainStoreErrorV1::IdempotencyConflict { .. }
        | DomainStoreErrorV1::RevisionConflict { .. } => {
            super::BackendDispatchError::terminal("agent_runtime_repair_conflict")
        }
        DomainStoreErrorV1::NotFound { .. } => {
            super::BackendDispatchError::terminal("agent_runtime_repair_transition_unavailable")
        }
        _ => super::BackendDispatchError::from("agent_runtime_repair_store_failed"),
    }
}

/// The refusal of a change whose source is not at rest.
const SOURCE_BUSY_CODE: &str = "agent_runtime_source_busy";

/// An idle-only stop refused before admission: nothing was stopped, switched
/// or recorded, so the same request may be retried once the source is idle.
/// The reason code names the Host evidence; clients own the guidance. The
/// background work the provider records as running or scheduled, when known,
/// says what stopping the session would interrupt.
fn source_busy(
    reason: AgentBusyReason,
    background_work: Option<&source_background_work::SourceBackgroundWork>,
) -> super::BackendDispatchError {
    let mut details = serde_json::json!({ "reasonCode": reason.code() });
    if let Some(work) = background_work.and_then(|work| serde_json::to_value(work).ok()) {
        details["backgroundWork"] = work;
    }
    super::BackendDispatchError {
        code: SOURCE_BUSY_CODE.into(),
        message: format!(
            "The current session is not idle ({}). Nothing was stopped or changed; retry the same request once it is idle.",
            reason.code()
        ),
        details: Some(details),
        disposition: super::BackendFailureDispositionV1::RetrySame,
    }
}

/// Why a change was refused, as an idle status shows it: the Host evidence a
/// `source_busy` refusal names, or the error's own code.
pub(crate) fn refusal_reason(error: &super::BackendDispatchError) -> &str {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("reasonCode"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&error.code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structured_provider_runtime::StructuredProviderRuntimeErrorKindV1;
    use dure_app::{AgentExecutionProfileV1, AgentIdV1, ProviderIdV1, ProviderPermissionModeV1};

    fn selection(revision: i64) -> AgentRuntimeSelectionV1 {
        AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision,
            selected_by_operation_id: (revision > 1)
                .then(|| OperationIdV1::new("prior-transition").unwrap()),
            updated_at_ms: 1,
        }
    }

    #[test]
    fn transition_identity_is_stable_only_for_the_exact_transport_attempt() {
        let first = runtime_transition_identity("request-1").unwrap();
        let replay = runtime_transition_identity("request-1").unwrap();
        let fresh_attempt = runtime_transition_identity("request-2").unwrap();

        assert_eq!(first, replay);
        assert_ne!(first, fresh_attempt);
        assert!(first.1.starts_with("runtime-attempt-"));
    }

    #[test]
    fn transition_request_parses_stop_policy_and_expected_source_revision() {
        let request = |source_stop_policy: Option<&str>, expected_source_revision: Option<i64>| {
            let mut value = serde_json::json!({
                "schemaVersion": 1,
                "agentId": "agent-1",
                "targetInteractionProfile": "structured_protocol"
            });
            if let Some(policy) = source_stop_policy {
                value["sourceStopPolicy"] = serde_json::json!(policy);
            }
            if let Some(revision) = expected_source_revision {
                value["expectedSourceRevision"] = serde_json::json!(revision);
            }
            serde_json::from_value::<AgentRuntimeTransitionApplyBodyV1>(value).unwrap()
        };

        assert_eq!(
            request(None, None).source_stop_policy,
            AgentRuntimeSourceStopPolicyV1::Preserve
        );
        let discard = request(Some("discard"), Some(7));
        assert_eq!(
            discard.source_stop_policy,
            AgentRuntimeSourceStopPolicyV1::Discard
        );
        assert_eq!(discard.expected_source_revision, Some(7));
    }

    #[test]
    fn exact_exited_source_remains_valid_when_its_conversation_is_already_durable() {
        let inspection: HmuxSessionInspection = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "session_class": "managed",
            "lifecycle": "exited",
            "provider_id": "claude",
            "runner_principal": "local-user",
            "runner_instance": "runner-1",
            "channel_epoch": "1",
            "host_instance_id": "host-1",
            "terminal_epoch": "terminal-1",
            "output_seq": "0",
            "health": "exited",
            "agentRuntimeState": null,
            "providerConversationIdentity": null
        }))
        .unwrap();

        assert_eq!(
            validate_source_observation(
                &selection(1),
                &AgentProviderConversationPlanV1::resume("conversation-1").unwrap(),
                &inspection,
            ),
            Ok(())
        );
    }

    #[test]
    fn exited_source_cannot_be_classified_fresh_from_a_live_looking_zero_projection() {
        let inspection: HmuxSessionInspection = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "session_class": "managed",
            "lifecycle": "exited",
            "provider_id": "claude",
            "runner_principal": "local-user",
            "runner_instance": "runner-1",
            "channel_epoch": "1",
            "host_instance_id": "host-1",
            "terminal_epoch": "terminal-1",
            "output_seq": "0",
            "health": "exited",
            "agentRuntimeState": {
                "terminal_epoch": "terminal-1",
                "revision": "1",
                "observed_through_output_seq": "0",
                "turn_completed_count": "0",
                "lifecycle": "running",
                "activity": "waiting",
                "attention": "none",
                "attention_id": null
            },
            "providerConversationIdentity": null
        }))
        .unwrap();

        assert_eq!(
            validate_source_observation(
                &selection(1),
                &AgentProviderConversationPlanV1::fresh(),
                &inspection,
            ),
            Err(SourceObservationFailure::ProviderConversationUnavailable {
                source_exited: true,
            })
        );
    }

    #[test]
    fn current_transition_directions_remain_classified_by_one_authority() {
        let native = selection(1);
        assert_eq!(
            transition_kind(
                &native,
                AgentInteractionProfileV1::StructuredProtocol,
                &native.execution_profile,
                false,
                false,
            ),
            Ok(TransitionKind::StructuredTarget)
        );

        let mut structured = native;
        structured.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
        let replacement = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-b".into(),
            credential_generation: Some("credential-b-9".into()),
        };
        assert_eq!(
            transition_kind(
                &structured,
                AgentInteractionProfileV1::StructuredProtocol,
                &replacement,
                false,
                false,
            ),
            Ok(TransitionKind::StructuredTarget)
        );

        // A launch-selection change with unchanged profiles rides the target
        // runtime's replacement machinery for either interaction profile.
        assert_eq!(
            transition_kind(
                &structured,
                AgentInteractionProfileV1::StructuredProtocol,
                &structured.execution_profile,
                true,
                false,
            ),
            Ok(TransitionKind::StructuredTarget)
        );
        let native_again = selection(3);
        assert_eq!(
            transition_kind(
                &native_again,
                AgentInteractionProfileV1::NativeCli,
                &native_again.execution_profile,
                true,
                false,
            ),
            Ok(TransitionKind::NativeTarget)
        );
    }

    #[test]
    fn structured_chat_can_replace_itself_with_the_native_profile() {
        let mut structured = selection(1);
        structured.interaction_profile = AgentInteractionProfileV1::StructuredProtocol;

        assert_eq!(
            transition_kind(
                &structured,
                AgentInteractionProfileV1::NativeCli,
                &structured.execution_profile,
                false,
                false,
            ),
            Ok(TransitionKind::NativeTarget)
        );

        assert_eq!(
            transition_kind(
                &structured,
                AgentInteractionProfileV1::StructuredProtocol,
                &structured.execution_profile,
                false,
                true,
            ),
            Ok(TransitionKind::StructuredTarget),
            "an explicit successor may relaunch the stopped logical source profile"
        );
    }

    #[test]
    fn stop_identity_changes_when_a_busy_runtime_advances_revision() {
        let operation = OperationIdV1::new("runtime-transition-1").unwrap();
        assert_eq!(stop_identity(&operation, 3), stop_identity(&operation, 3));
        assert_ne!(stop_identity(&operation, 3), stop_identity(&operation, 4));
        assert_eq!(
            quiescent_stop_identity(&operation, 3, 8),
            quiescent_stop_identity(&operation, 3, 8)
        );
        assert_ne!(
            quiescent_stop_identity(&operation, 3, 8),
            quiescent_stop_identity(&operation, 4, 8)
        );
        assert_ne!(
            quiescent_stop_identity(&operation, 3, 8),
            quiescent_stop_identity(&operation, 3, 9),
            "a refused quiescence CAS must retry under a fresh exact request identity"
        );
    }

    #[test]
    fn only_a_transitions_stop_of_its_own_source_reads_as_one() {
        let operation = OperationIdV1::new("runtime-transition-1").unwrap();
        let exact = stop_identity(&operation, 0);
        assert!(is_source_stop_identity(&exact));
        assert!(is_source_stop_identity(&quiescent_stop_identity(
            &operation, 3, 8
        )));
        // A person's stop, a target's cleanup and a Host's own kill.
        for other in [
            format!("close-{exact}"),
            format!("target-{exact}"),
            "cli_stop_0f8fad5b".to_owned(),
        ] {
            assert!(!is_source_stop_identity(&other), "{other}");
        }
    }

    #[test]
    fn structured_stop_conflict_retains_the_selected_source() {
        let failure = structured_stop_failure(
            crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                "provider_runtime_conflict",
            ),
            None,
        );

        assert!(matches!(
            failure,
            SourceStopFailure::SourceRetained(reason) if reason == "provider_runtime_conflict"
        ));
    }

    /// A stop kept for the login a switch goes to keeps that login beside its
    /// code (#2662).
    #[test]
    fn a_structured_stop_kept_for_the_target_login_names_that_login() {
        let failure = structured_stop_failure(
            crate::codex_structured_connection::signed_out()
                .of_target_login()
                .retaining_source(),
            None,
        );

        assert!(matches!(
            failure,
            SourceStopFailure::SourceRetainedFor {
                reason,
                login: dure_app::AgentRuntimeRetainedLoginV1::Target,
            } if reason == "codex_app_server_credential_unavailable"
        ));
    }

    /// A stop that found its source busy names what keeps it busy, the
    /// reason a refusal before admission gives, so a client can wait (#2662).
    #[test]
    fn a_busy_structured_stop_names_what_keeps_the_source_busy() {
        let busy = || {
            crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::SourceBusy,
                "managed_provider_source_busy",
            )
        };
        for (reported, reason) in [
            (
                Some(AgentBusyReason::AttentionRequired),
                "agent_attention_required",
            ),
            (
                Some(AgentBusyReason::BackgroundWork),
                "agent_background_work",
            ),
            // The provider refused as busy, and its host can't say why.
            (None, "agent_state_unavailable"),
        ] {
            assert!(matches!(
                structured_stop_failure(busy(), reported),
                SourceStopFailure::SourceRetained(code) if code == reason
            ));
        }
    }

    #[test]
    fn only_provider_proven_quiescence_can_publish_repair_required() {
        let unknown = structured_target_failure(
            crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                "provider_runtime_conflict",
            ),
        );
        assert!(matches!(unknown, TargetStartFailure::Retryable(_)));

        let no_target = structured_target_failure(
            crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                "provider_credential_unavailable",
            )
            .without_target(),
        );
        assert!(matches!(
            no_target,
            TargetStartFailure::RepairRequired {
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
                ..
            }
        ));
    }

    #[test]
    fn runtime_inspection_uses_the_frontend_wire_shape() {
        assert_eq!(
            serde_json::to_value(AgentRuntimeInspectObservationV1::Unmanaged {
                schema_version: 1,
                agent_id: AgentIdV1::new("agent-1").unwrap(),
            })
            .unwrap(),
            serde_json::json!({
                "state": "unmanaged",
                "schemaVersion": 1,
                "agentId": "agent-1",
            })
        );
    }
}
