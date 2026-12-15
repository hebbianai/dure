use std::collections::BTreeSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentClientMessageIdV1,
    AgentDispatchStopStateV1, AgentDispatchStopStore, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentProviderConversationPlanV1,
    AgentProviderPromptTargetV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStore,
    AgentSpawnEffortSelectionV1, AgentSpawnJournalEventBodyV1, AgentSpawnJournalEventV1,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore,
    AgentSpawnLaunchPlanV1, AgentSpawnModelSelectionV1, AgentSpawnPermissionModeV1,
    AgentSpawnPlanTokenV1, AgentSpawnRecoveryDirectiveV1, AgentSpawnStageDispositionV1,
    AgentSpawnStageEvidenceV1, AgentSpawnStageInputsV1, AgentSpawnStageV1,
    AgentSpawnStartupGateKindV1, AgentSpawnStartupGateV1, AgentSpawnTerminalOutcomeV1,
    AgentSpawnWorktreePolicyV1, AgentTurnEffectReceiptV1, AgentTurnEffectStateV1, AgentTurnIdV1,
    DomainStore, OperationEventIdV1, OperationIdV1, ProviderIdV1, ProviderLaunchFeatureIdV1,
    SessionBindingRecordV1, WorkflowPromptActivityObservationRequestV1,
    WorkflowPromptActivityObserver, WorkflowPromptActivityStateV1, WorkflowPromptDeliverer,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
    WorkflowSessionLaunchReceiptV1, WorkflowSessionLaunchRequestV1,
    agent_provider_launch_prompt_is_valid, structured_prompt_identity,
};
use dure_app_sqlite::SqliteDomainStore;
use hmux_client::ProviderStateEnvironment;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::agent_spawn_support::{random_nonce, store_error};
use crate::project_catalog::ProjectAuthority;
use crate::provider_credential_profile::ProviderCredentialProfileRegistry;
use crate::workflow_launch::{
    CredentialAwareWorkflowSessionLauncher, LaunchPromptObservation, LaunchPromptWatch,
    WORKFLOW_PROMPT_HELD_FOR_START,
};
use crate::workspace_git::{WorkspaceAcquireRequest, WorkspaceAcquirer, WorkspaceHandle};

const MAX_PROMPT_BYTES: usize = 16 * 1024;

mod workspace;
use workspace::{
    record_checkout_registration, resolve_workspace, validate_workspace_handle, workspace_request,
};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentSpawnApplyBody {
    pub(crate) schema_version: u16,
    pub(crate) operation_id: OperationIdV1,
    pub(crate) plan_token: AgentSpawnPlanTokenV1,
    pub(crate) expected_last_sequence: u32,
    #[serde(default)]
    pub(crate) prompt: Option<String>,
}

pub(crate) struct AgentSpawnExecution<'a> {
    pub(crate) project_root: PathBuf,
    pub(crate) project_display_name: String,
    pub(crate) workspace_acquirer: &'a dyn WorkspaceAcquirer,
    pub(crate) launch: AgentSpawnLaunchExecution<'a>,
}

pub(crate) type ProviderStatePreparationFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ProviderStateEnvironment, String>> + Send + 'a>>;

/// A refused launch preparation as a spawn's error: the account check that
/// refused the login of an account that keeps it in its folder, which says
/// what to do, or else the credential error's code as before.
fn spawn_preparation_error(
    failure: &crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> String {
    failure
        .detail
        .as_deref()
        .filter(|detail| detail.starts_with("provider_account_login_"))
        .map_or_else(|| failure.error.code().to_string(), str::to_string)
}

pub(crate) type ProviderStateReadFuture<'a> =
    Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;

pub(crate) trait AgentSpawnProviderStatePreparer: Send + Sync {
    fn prepare<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a>;

    /// Whether the provider already trusts `workspace` in the profile that
    /// `execution_profile` selects. `Ok(false)` predicts its folder-trust
    /// prompt; an error means the decision could not be read and claims
    /// nothing either way.
    fn workspace_trusted<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _workspace: &'a Path,
    ) -> ProviderStateReadFuture<'a> {
        Box::pin(async { Err("workspace_trust_unavailable".to_string()) })
    }

    /// Whether the person already said yes to the provider's one-time prompt
    /// for launch `feature` in the profile that `execution_profile` selects.
    /// `Ok(false)` predicts that prompt where the provider offers the
    /// feature; an error claims nothing either way.
    fn launch_feature_consented<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _feature: &'a ProviderLaunchFeatureIdV1,
    ) -> ProviderStateReadFuture<'a> {
        Box::pin(async { Err("launch_feature_consent_unavailable".to_string()) })
    }
}

impl AgentSpawnProviderStatePreparer for ProviderCredentialProfileRegistry<SqliteDomainStore> {
    fn prepare<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a> {
        Box::pin(async move {
            self.prepare_for_launch_with_detail(provider_id, execution_profile)
                .await
                .map(|prepared| prepared.environment())
                .map_err(|failure| spawn_preparation_error(&failure))
        })
    }

    fn workspace_trusted<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        workspace: &'a Path,
    ) -> ProviderStateReadFuture<'a> {
        Box::pin(ProviderCredentialProfileRegistry::workspace_trusted(
            self,
            provider_id,
            execution_profile,
            workspace,
        ))
    }

    fn launch_feature_consented<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        feature: &'a ProviderLaunchFeatureIdV1,
    ) -> ProviderStateReadFuture<'a> {
        Box::pin(ProviderCredentialProfileRegistry::launch_feature_consented(
            self,
            provider_id,
            execution_profile,
            feature,
        ))
    }
}

/// The gates provider state records an answer to, in the order the provider
/// shows them: Claude Code asks about the folder before it asks about Code
/// Mode.
const RECORDED_STARTUP_GATES: [AgentSpawnStartupGateKindV1; 2] = [
    AgentSpawnStartupGateKindV1::WorkspaceTrust,
    AgentSpawnStartupGateKindV1::CodeMode,
];

/// The launch features a provider asks about once before it turns them on,
/// and the gate that question is.
const LAUNCH_FEATURE_GATES: &[(&str, AgentSpawnStartupGateKindV1)] = &[(
    "experimental_code_mode",
    AgentSpawnStartupGateKindV1::CodeMode,
)];

/// Whether provider state alone proves the gate. Claude Code shows its
/// folder-trust prompt in every folder it has not trusted. A launch feature's
/// question depends on whether the provider offers the feature where it runs:
/// Claude Code turns Code Mode off by itself, without asking, through a
/// gateway or proxy or when it can't read the organization's policy. So an
/// unanswered feature question only predicts the prompt, and the provider's
/// silence after launch confirms it (`startup_gate_once_launched`).
fn proven_before_launch(kind: AgentSpawnStartupGateKindV1) -> bool {
    !LAUNCH_FEATURE_GATES.iter().any(|(_, gate)| *gate == kind)
}

/// What provider state says about the gate `kind` for this launch: `Ok(true)`
/// when the person already answered it, `Ok(false)` when the provider asks it
/// before it reads any input. An error claims nothing either way: the answer
/// could not be read, the provider keeps none, or this launch does not ask it.
async fn recorded_gate_answer(
    preparer: &dyn AgentSpawnProviderStatePreparer,
    receipt: &AgentSpawnJournalReceiptV1,
    kind: AgentSpawnStartupGateKindV1,
    workspace_root: &str,
    launch_features: &BTreeSet<ProviderLaunchFeatureIdV1>,
) -> Result<bool, String> {
    let request = &receipt.plan.request;
    match kind {
        AgentSpawnStartupGateKindV1::WorkspaceTrust => {
            preparer
                .workspace_trusted(
                    &request.provider_id,
                    &request.execution_profile,
                    Path::new(workspace_root),
                )
                .await
        }
        AgentSpawnStartupGateKindV1::CodeMode => {
            let feature = launch_features
                .iter()
                .find(|feature| {
                    LAUNCH_FEATURE_GATES
                        .iter()
                        .any(|(id, gate)| *id == feature.as_str() && *gate == kind)
                })
                .ok_or_else(|| "launch_feature_not_requested".to_string())?;
            preparer
                .launch_feature_consented(&request.provider_id, &request.execution_profile, feature)
                .await
        }
        // The provider reports its sign-in itself; no state before launch
        // shows an expired login.
        AgentSpawnStartupGateKindV1::Login => Err("startup_gate_unrecorded".to_string()),
    }
}

/// The first-run prompt the provider will stop at before it reads any input,
/// when the Hub can read that from provider state before launch. Claude Code
/// and Antigravity show a folder-trust prompt for a workspace they have not
/// trusted, and Claude Code asks once per account before it turns on Code
/// Mode; neither runs a hook until the person answers, so nothing downstream
/// can report it and the Hub has to know up front. An answered prompt, an
/// unreadable answer or a provider that keeps none predicts no gate: the Hub
/// never claims one it cannot see.
async fn startup_gate_before_launch(
    preparer: &dyn AgentSpawnProviderStatePreparer,
    receipt: &AgentSpawnJournalReceiptV1,
    workspace_root: &str,
    launch_features: &BTreeSet<ProviderLaunchFeatureIdV1>,
) -> Option<AgentSpawnStartupGateKindV1> {
    for kind in RECORDED_STARTUP_GATES {
        if recorded_gate_answer(preparer, receipt, kind, workspace_root, launch_features).await
            == Ok(false)
        {
            return Some(kind);
        }
    }
    None
}

/// How long Claude's first turn has to stand before the Hub believes it got
/// past sign-in. Claude opens the turn before it reads its login and ends it
/// with a sign-in failure: 0.1 s later with no login and 3.2 s later with a
/// refused one (Claude Code 2.1.325). Every Claude Run waits this long after
/// its first prompt unless the turn finishes sooner.
const CLAUDE_SIGN_IN_REFUSAL_WINDOW: Duration = Duration::from_secs(8);

/// The first-run prompt the provider stopped at once it had its first prompt,
/// when the Host shows it. A missing or expired login is the one neither
/// provider shows before launch: an expired login is still on disk, and
/// probing would start a second provider that refreshes the same login beside
/// the session's own. Codex starts no session without a usable login and shows
/// its sign-in screen instead of reading a prompt its launch command carried,
/// which its native driver reports to the Host as `input_required` ahead of any
/// turn; a prompt typed to Codex is confirmed by its reply alone. Claude takes
/// its prompt however it arrived and ends that turn at sign-in, which its hook
/// reports the same way. The Hub waits for that or for a turn that got past
/// sign-in before it claims the prompt was read. Without either it claims
/// nothing.
async fn startup_gate_after_prompt(
    launcher: &dyn CredentialAwareWorkflowSessionLauncher,
    receipt: &AgentSpawnJournalReceiptV1,
    session: &WorkflowSessionGenerationV1,
    launch_prompt_carried: bool,
) -> Option<AgentSpawnStartupGateV1> {
    let watch = match receipt.plan.request.provider_id.as_str() {
        "codex" if launch_prompt_carried => LaunchPromptWatch::TurnStart,
        "claude" => LaunchPromptWatch::TurnStartUnrefusedFor(CLAUDE_SIGN_IN_REFUSAL_WINDOW),
        _ => return None,
    };
    match launcher.observe_launch_prompt(session.clone(), watch).await {
        Some(LaunchPromptObservation::InputRequired) => Some(AgentSpawnStartupGateV1 {
            kind: AgentSpawnStartupGateKindV1::Login,
            launch_prompt_carried,
        }),
        Some(LaunchPromptObservation::TakenUp | LaunchPromptObservation::ProviderStarted)
        | None => None,
    }
}

/// The gate provider state `predicted` once the launched provider had its
/// say. A gate that provider state proves stands as predicted. One it only
/// predicts stands while the provider stays silent: such a prompt holds the
/// provider before it reports anything, so a report or program status of its
/// own within the watch shows it started without one. A watch that sees
/// nothing, or cannot see, leaves the prediction standing; the Host still
/// ends the gate at the provider's first report or program status.
async fn startup_gate_once_launched(
    launcher: &dyn CredentialAwareWorkflowSessionLauncher,
    session: &WorkflowSessionGenerationV1,
    predicted: Option<AgentSpawnStartupGateKindV1>,
) -> Option<AgentSpawnStartupGateKindV1> {
    let kind = predicted?;
    if proven_before_launch(kind) {
        return Some(kind);
    }
    match launcher
        .observe_launch_prompt(session.clone(), LaunchPromptWatch::ProviderStart)
        .await
    {
        Some(LaunchPromptObservation::ProviderStarted) => None,
        _ => Some(kind),
    }
}

pub(crate) enum AgentSpawnLaunchExecution<'a> {
    NativeCli {
        provider_executable: String,
        provider_arguments: Vec<String>,
        provider_resume_arguments: Option<Vec<String>>,
        prompt_target: AgentProviderPromptTargetV1,
        /// The provider features the plan froze, which may ask the person
        /// once before the provider turns them on.
        launch_features: BTreeSet<ProviderLaunchFeatureIdV1>,
        launcher: &'a dyn CredentialAwareWorkflowSessionLauncher,
        provider_state_preparer: &'a dyn AgentSpawnProviderStatePreparer,
        prompt_deliverer: &'a dyn WorkflowPromptDeliverer,
        /// Writing the prompt into the PTY is not evidence that the provider
        /// read it — a spawn once reported success for an agent that had been
        /// handed nothing (2026-09-01). The stage commits only after the
        /// provider reacts, and this is who watches for that.
        prompt_activity_observer: &'a dyn WorkflowPromptActivityObserver,
    },
    StructuredProtocol {
        launcher: &'a dyn StructuredAgentSessionLauncher,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct StructuredAgentLaunchRequest {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) execution_profile: AgentExecutionProfileV1,
    pub(crate) permission_mode: AgentSpawnPermissionModeV1,
    pub(crate) model: Option<AgentSpawnModelSelectionV1>,
    pub(crate) effort: Option<AgentSpawnEffortSelectionV1>,
    pub(crate) provider_conversation_ref: AgentProviderConversationPlanV1,
}

#[derive(Clone, Debug)]
pub(crate) struct StructuredAgentPromptRequest {
    pub(crate) binding: AgentInteractionBindingV1,
    pub(crate) turn_id: AgentTurnIdV1,
    pub(crate) client_message_id: AgentClientMessageIdV1,
    pub(crate) input: String,
    pub(crate) requested_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StructuredAgentLaunchFailure {
    pub(crate) code: String,
    /// What the failing layer said, when it said anything — the host's stderr
    /// tail, say. Rides to the receipt so an operator reading a failed spawn
    /// sees the cause, not only the code (2026-08-31: a day was spent
    /// rediscovering a cause the backend already knew).
    pub(crate) detail: Option<String>,
}

pub(crate) type StructuredLaunchFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<AgentInteractionBindingV1, StructuredAgentLaunchFailure>>
            + Send
            + 'a,
    >,
>;
pub(crate) type StructuredPromptFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<AgentTurnEffectReceiptV1, StructuredAgentLaunchFailure>>
            + Send
            + 'a,
    >,
>;

pub(crate) trait StructuredAgentSessionLauncher: Send + Sync {
    fn launch(&self, request: StructuredAgentLaunchRequest) -> StructuredLaunchFuture<'_>;
    fn start_turn(&self, request: StructuredAgentPromptRequest) -> StructuredPromptFuture<'_>;
}

pub(crate) async fn authorize(
    store: &SqliteDomainStore,
    backend_id: &str,
    body: &AgentSpawnApplyBody,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    if body.schema_version != AGENT_SPAWN_SCHEMA_VERSION_V1
        || body.expected_last_sequence < 1
        || body.prompt.as_ref().is_some_and(|prompt| {
            prompt.is_empty()
                || prompt.len() > MAX_PROMPT_BYTES
                || prompt
                    .chars()
                    .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        })
    {
        return Err("agent_spawn_apply_request_invalid".into());
    }
    let receipt = store
        .agent_spawn_receipt(&body.operation_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| "agent_spawn_operation_not_found".to_string())?;
    if receipt.plan.plan_token != body.plan_token || receipt.plan.authority.backend_id != backend_id
    {
        return Err("agent_spawn_apply_authority_mismatch".into());
    }
    if receipt.last_sequence != body.expected_last_sequence
        && !(receipt.state == AgentSpawnJournalStateV1::Succeeded
            && body.expected_last_sequence < receipt.last_sequence)
    {
        return Err("agent_spawn_revision_conflict".into());
    }
    match (&receipt.plan.request.prompt_digest, &body.prompt) {
        (None, None) => {}
        (Some(expected), Some(prompt))
            if *expected == dure_app::AgentSpawnPromptDigestV1::sha256(prompt) => {}
        _ => return Err("agent_spawn_prompt_mismatch".into()),
    }
    if receipt.state != AgentSpawnJournalStateV1::Succeeded {
        let stop = store
            .agent_dispatch_stop_for_spawn_operation(&receipt.operation_id)
            .await
            .map_err(store_error)?;
        if stop.is_some_and(|stop| !matches!(stop.state(), AgentDispatchStopStateV1::Superseded)) {
            return Err("agent_spawn_stop_in_progress".into());
        }
    }
    Ok(receipt)
}

pub(crate) fn validate_project_authority(
    receipt: &AgentSpawnJournalReceiptV1,
    project: &ProjectAuthority,
) -> Result<(), String> {
    let projection = project.projection();
    if projection.id != receipt.plan.authority.project_id.as_str()
        || projection.root_id != receipt.plan.authority.root_id
        || projection.repository_id != receipt.plan.authority.repository_id
    {
        return Err("agent_spawn_project_authority_changed".into());
    }
    Ok(())
}

/// Terminal and journal-only transitions must replay without consulting mutable adapters.
pub(crate) fn requires_external_context(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    !matches!(
        receipt.recovery,
        AgentSpawnRecoveryDirectiveV1::None
            | AgentSpawnRecoveryDirectiveV1::Finish
            | AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { .. }
    )
}

pub(crate) async fn apply(
    store: &SqliteDomainStore,
    mut receipt: AgentSpawnJournalReceiptV1,
    body: &AgentSpawnApplyBody,
    execution: Option<AgentSpawnExecution<'_>>,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let mut workspace_root = None;
    loop {
        match receipt.recovery.clone() {
            AgentSpawnRecoveryDirectiveV1::None => return Ok(receipt),
            AgentSpawnRecoveryDirectiveV1::Finish => {
                receipt = append(store, &receipt, AgentSpawnJournalEventBodyV1::Succeeded).await?;
            }
            AgentSpawnRecoveryDirectiveV1::Continue {
                stage,
                next_attempt,
            } => {
                if stage != AgentSpawnStageV1::Worktree && workspace_root.is_none() {
                    workspace_root =
                        Some(resolve_workspace(store, &mut receipt, execution.as_ref()).await?);
                }
                receipt = prepare_stage(store, &receipt, stage, next_attempt).await?;
                receipt = execute_prepared_stage(
                    store,
                    receipt,
                    next_attempt,
                    body,
                    execution.as_ref(),
                    workspace_root.as_deref(),
                )
                .await?;
                if requires_client_action(&receipt.recovery) {
                    return Ok(receipt);
                }
            }
            AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { attempt, inputs } => {
                if inputs.stage() != AgentSpawnStageV1::Worktree && workspace_root.is_none() {
                    workspace_root =
                        Some(resolve_workspace(store, &mut receipt, execution.as_ref()).await?);
                }
                receipt = execute_prepared_stage(
                    store,
                    receipt,
                    attempt,
                    body,
                    execution.as_ref(),
                    workspace_root.as_deref(),
                )
                .await?;
                if requires_client_action(&receipt.recovery) {
                    return Ok(receipt);
                }
            }
            AgentSpawnRecoveryDirectiveV1::RetryRequired {
                stage,
                failed_attempt,
                ..
            } => {
                receipt = append(
                    store,
                    &receipt,
                    AgentSpawnJournalEventBodyV1::RetryAuthorized {
                        stage,
                        failed_attempt,
                    },
                )
                .await?;
            }
            AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { .. } => return Ok(receipt),
        }
    }
}

fn requires_client_action(recovery: &AgentSpawnRecoveryDirectiveV1) -> bool {
    matches!(
        recovery,
        AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { .. }
            | AgentSpawnRecoveryDirectiveV1::RetryRequired { .. }
            | AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { .. }
    )
}

async fn prepare_stage(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    stage: AgentSpawnStageV1,
    attempt: u32,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let plan = &receipt.plan;
    let inputs = match stage {
        AgentSpawnStageV1::Worktree => AgentSpawnStageInputsV1::Worktree {
            workspace_id: plan.workspace_id.clone(),
            project_root_id: plan.authority.root_id.clone(),
            repository_id: plan.authority.repository_id.clone(),
            policy: plan.request.worktree.clone(),
        },
        AgentSpawnStageV1::RuntimeLaunch => {
            let (session_id, runtime) = native_launch(plan)?;
            AgentSpawnStageInputsV1::RuntimeLaunch {
                agent_id: plan.agent_id.clone(),
                workspace_id: plan.workspace_id.clone(),
                session_id: session_id.into(),
                runtime_kind_id: runtime.runtime_kind_id.clone(),
                provider_id: plan.request.provider_id.clone(),
                provider_conversation_ref: plan.request.provider_conversation_ref.clone(),
                permission_mode: plan.request.permission_mode.clone(),
                setup_command: plan.request.setup_command.clone(),
                model: plan.request.model.clone(),
                effort: plan.request.effort.clone(),
            }
        }
        AgentSpawnStageV1::PromptDelivery => {
            let session_id = runtime_session(receipt)?.session_id;
            AgentSpawnStageInputsV1::PromptDelivery {
                session_id,
                prompt_digest: plan
                    .request
                    .prompt_digest
                    .clone()
                    .ok_or_else(|| "agent_spawn_prompt_mismatch".to_string())?,
            }
        }
        AgentSpawnStageV1::StructuredLaunch => AgentSpawnStageInputsV1::StructuredLaunch {
            agent_id: plan.agent_id.clone(),
            workspace_id: plan.workspace_id.clone(),
            provider_id: plan.request.provider_id.clone(),
            execution_profile: plan.request.execution_profile.clone(),
            provider_conversation_ref: plan.request.provider_conversation_ref.clone(),
        },
        AgentSpawnStageV1::StructuredPromptDelivery => {
            let binding = structured_binding(receipt)?;
            let (turn_id, client_message_id) = structured_prompt_identity(&plan.operation_id)
                .ok_or_else(|| "agent_spawn_structured_prompt_identity_invalid".to_string())?;
            AgentSpawnStageInputsV1::StructuredPromptDelivery {
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id,
                client_message_id,
                prompt_digest: plan
                    .request
                    .prompt_digest
                    .clone()
                    .ok_or_else(|| "agent_spawn_prompt_mismatch".to_string())?,
            }
        }
    };
    append(
        store,
        receipt,
        AgentSpawnJournalEventBodyV1::StagePrepared { attempt, inputs },
    )
    .await
}

async fn execute_prepared_stage(
    store: &SqliteDomainStore,
    receipt: AgentSpawnJournalReceiptV1,
    attempt: u32,
    body: &AgentSpawnApplyBody,
    execution: Option<&AgentSpawnExecution<'_>>,
    workspace_root: Option<&str>,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let inputs = match &receipt.recovery {
        AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { inputs, .. }
        | AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { inputs, .. } => inputs,
        _ => return Err("agent_spawn_journal_state_invalid".into()),
    };
    if matches!(
        inputs.stage(),
        AgentSpawnStageV1::RuntimeLaunch | AgentSpawnStageV1::StructuredLaunch
    ) {
        let execution =
            execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
        let workspace_root =
            workspace_root.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
        if let Err(error_code) = crate::agent_spawn_records::prepare(
            store,
            &receipt,
            &execution.project_root,
            &execution.project_display_name,
            workspace_root,
            clock_ms()?.max(receipt.updated_at_ms),
        )
        .await
        {
            return append(
                store,
                &receipt,
                AgentSpawnJournalEventBodyV1::StageFailed {
                    stage: inputs.stage(),
                    attempt,
                    error_code,
                    error_detail: None,
                    may_have_written: None,
                },
            )
            .await;
        }
    }
    match inputs.stage() {
        AgentSpawnStageV1::Worktree => {
            let execution =
                execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let request = workspace_request(&receipt, execution)?;
            match execution.workspace_acquirer.acquire(request).await {
                Ok(handle) => {
                    validate_workspace_handle(&receipt, &handle)?;
                    let receipt = record_checkout_registration(store, receipt, &handle).await?;
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageCommitted {
                            attempt,
                            evidence: AgentSpawnStageEvidenceV1::Worktree {
                                workspace_id: receipt.plan.workspace_id.clone(),
                                disposition: handle.disposition,
                                lease: handle.lease,
                            },
                        },
                    )
                    .await
                }
                Err(failure) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::Worktree,
                            attempt,
                            error_code: failure.code,
                            error_detail: failure.detail,
                            may_have_written: None,
                        },
                    )
                    .await
                }
            }
        }
        AgentSpawnStageV1::RuntimeLaunch => {
            let execution =
                execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let AgentSpawnLaunchExecution::NativeCli {
                provider_executable,
                provider_arguments,
                provider_resume_arguments,
                prompt_target,
                launch_features,
                launcher,
                provider_state_preparer,
                ..
            } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let workspace_root = workspace_root
                .ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let (session_id, runtime) = native_launch(&receipt.plan)?;
            let initial_prompt = body
                .prompt
                .as_ref()
                .filter(|prompt| {
                    *prompt_target == AgentProviderPromptTargetV1::LaunchArgument
                        && agent_provider_launch_prompt_is_valid(prompt)
                })
                .cloned();
            let launch_prompt_carried = initial_prompt.is_some();
            let launch = WorkflowSessionLaunchRequestV1 {
                runtime_kind_id: runtime.runtime_kind_id.clone(),
                launch_idempotency_key: format!(
                    "spawn-runtime:{}",
                    receipt.plan.operation_id.as_str()
                ),
                session_id: session_id.into(),
                workspace_id: receipt.plan.workspace_id.as_str().into(),
                provider_id: receipt.plan.request.provider_id.clone(),
                provider_conversation_ref: receipt
                    .plan
                    .request
                    .provider_conversation_ref
                    .as_option()
                    .map(str::to_string),
                permission_mode: receipt.plan.request.permission_mode.clone(),
                provider_executable: provider_executable.clone(),
                provider_arguments: provider_arguments.clone(),
                provider_resume: dure_app::WorkflowSessionResumePlanV1::from_arguments(
                    provider_resume_arguments.clone(),
                    &receipt.plan.request.execution_profile,
                ),
                initial_prompt,
                working_directory: workspace_root.into(),
                prelaunch_command: receipt.plan.request.setup_command.clone(),
            };
            launch
                .validate()
                .map_err(|_| "agent_spawn_runtime_request_invalid".to_string())?;
            let provider_state_environment = provider_state_preparer
                .prepare(
                    &receipt.plan.request.provider_id,
                    &receipt.plan.request.execution_profile,
                )
                .await?;
            let predicted_gate = startup_gate_before_launch(
                *provider_state_preparer,
                &receipt,
                workspace_root,
                launch_features,
            )
            .await;
            match launcher
                .launch_with_provider_state(launch.clone(), provider_state_environment, None)
                .await
            {
                Ok(launch_receipt) if launch_receipt.validate_for_request(&launch).is_ok() => {
                    let WorkflowSessionLaunchReceiptV1 {
                        launch_idempotency_key,
                        session,
                    } = launch_receipt;
                    // The provider is already running. Its session-start hook
                    // opens the Session's durable inbox only once an Agent
                    // binds the Session, so the binding is recorded before
                    // the launch prompt watch, which can last seconds.
                    if let Err((error_code, cause)) =
                        persist_native_runtime_selection(store, &receipt, &session).await
                    {
                        return append(
                            store,
                            &receipt,
                            AgentSpawnJournalEventBodyV1::StageFailed {
                                stage: AgentSpawnStageV1::RuntimeLaunch,
                                attempt,
                                error_code,
                                error_detail: unbound_session_detail(&session, &cause),
                                may_have_written: None,
                            },
                        )
                        .await;
                    }
                    // Behind a gate the provider reads nothing until the
                    // person answers, so a prompt the launch command carries
                    // is queued, not accepted; the receipt says so instead of
                    // claiming delivery.
                    let mut startup_gate =
                        startup_gate_once_launched(*launcher, &session, predicted_gate)
                            .await
                            .map(|kind| AgentSpawnStartupGateV1 {
                                kind,
                                launch_prompt_carried,
                            });
                    if let Some(gate) = &startup_gate {
                        // The Host owns what the agent is doing. Without this
                        // report it shows a merely waiting agent while the
                        // provider sits on a question only a person can
                        // answer. The Host ends that wait at the provider's
                        // first report or program status, so a brief it holds
                        // for the provider's start is never kept out by it. A
                        // Host that cannot take the report leaves the spawn
                        // receipt as the only evidence.
                        let _ = launcher
                            .report_startup_gate(session.clone(), gate.kind)
                            .await;
                    } else if launch_prompt_carried {
                        startup_gate =
                            startup_gate_after_prompt(*launcher, &receipt, &session, true).await;
                    }
                    let initial_prompt_accepted = launch_prompt_carried && startup_gate.is_none();
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageCommitted {
                            attempt,
                            evidence: AgentSpawnStageEvidenceV1::RuntimeLaunch {
                                session,
                                launch_idempotency_key: Some(launch_idempotency_key),
                                initial_prompt_accepted,
                                startup_gate,
                            },
                        },
                    )
                    .await
                }
                Ok(_) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::Terminated {
                            outcome: AgentSpawnTerminalOutcomeV1::ManualInterventionRequired,
                            error_code: "agent_spawn_runtime_identity_mismatch".into(),
                        },
                    )
                    .await
                }
                Err(failure) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::RuntimeLaunch,
                            attempt,
                            error_code: failure.code,
                            error_detail: failure.detail,
                            may_have_written: None,
                        },
                    )
                    .await
                }
            }
        }
        AgentSpawnStageV1::PromptDelivery => {
            let execution =
                execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let AgentSpawnLaunchExecution::NativeCli {
                prompt_target,
                launch_features,
                launcher,
                prompt_deliverer,
                prompt_activity_observer,
                provider_state_preparer,
                ..
            } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let prompt = body
                .prompt
                .clone()
                .ok_or_else(|| "agent_spawn_prompt_mismatch".to_string())?;
            let session = runtime_session(&receipt)?;
            let session_id = session.session_id.clone();
            // The provider has read nothing yet: it is stopped at a first-run
            // question only a person can answer.
            let startup_gate = runtime_launch_startup_gate(&receipt);
            if let Some(gate) = &startup_gate {
                let host_holds_it = *prompt_target == AgentProviderPromptTargetV1::ProviderEvent;
                // Only a positive reading counts: an unreadable answer keeps
                // the prompt out of the dialog.
                let gate_answered =
                    match (gate.launch_prompt_carried || host_holds_it, workspace_root) {
                        (false, Some(root)) => {
                            recorded_gate_answer(
                                *provider_state_preparer,
                                &receipt,
                                gate.kind,
                                root,
                                launch_features,
                            )
                            .await
                                == Ok(true)
                        }
                        _ => false,
                    };
                if let Some(prompt) = prompt_stopped_at_gate(gate, host_holds_it, gate_answered) {
                    return prompt_behind_startup_gate(store, &receipt, attempt, gate, prompt)
                        .await;
                }
            }
            if runtime_launch_accepted_initial_prompt(&receipt) {
                return append(
                    store,
                    &receipt,
                    AgentSpawnJournalEventBodyV1::StageCommitted {
                        attempt,
                        evidence: AgentSpawnStageEvidenceV1::PromptDelivery {
                            session_id,
                            delivery_id: format!(
                                "launch-prompt:{}",
                                receipt.plan.operation_id.as_str()
                            ),
                        },
                    },
                )
                .await;
            }
            let delivery_session = session.clone();
            let (_, runtime) = native_launch(&receipt.plan)?;
            let delivery = WorkflowPromptDeliveryRequestV1 {
                runtime_kind_id: runtime.runtime_kind_id.clone(),
                delivery_idempotency_key: format!(
                    "spawn-prompt:{}",
                    receipt.plan.operation_id.as_str()
                ),
                session,
                intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
                handoff: prompt,
            };
            match prompt_deliverer.deliver(delivery).await {
                Ok(evidence) => {
                    let delivery_id = delivery_evidence_id(&evidence);
                    // Bytes reaching the PTY is not the task being taken up.
                    // The provider has to react, or the spawn says so instead
                    // of handing back a success for an idle agent.
                    if let Some(failure) = prompt_went_unanswered(
                        *prompt_activity_observer,
                        runtime,
                        &delivery_session,
                        &evidence,
                    )
                    .await
                    {
                        return append(
                            store,
                            &receipt,
                            AgentSpawnJournalEventBodyV1::StageFailed {
                                stage: AgentSpawnStageV1::PromptDelivery,
                                attempt,
                                error_code: "agent_spawn_prompt_unanswered".into(),
                                error_detail: Some(failure),
                                may_have_written: Some(true),
                            },
                        )
                        .await;
                    }
                    // Claude takes up a typed prompt too before it reads its
                    // login, so its first turn can still end at sign-in.
                    if let Some(gate) =
                        startup_gate_after_prompt(*launcher, &receipt, &delivery_session, false)
                            .await
                    {
                        return prompt_behind_startup_gate(
                            store,
                            &receipt,
                            attempt,
                            &gate,
                            GatedPrompt::Taken,
                        )
                        .await;
                    }
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageCommitted {
                            attempt,
                            evidence: AgentSpawnStageEvidenceV1::PromptDelivery {
                                session_id,
                                delivery_id,
                            },
                        },
                    )
                    .await
                }
                Err(failure) => {
                    let held = failure.code == WORKFLOW_PROMPT_HELD_FOR_START;
                    if let Some(gate) = &startup_gate {
                        let prompt = if held {
                            GatedPrompt::Held
                        } else if failure.may_have_written {
                            GatedPrompt::Taken
                        } else {
                            GatedPrompt::NotWritten
                        };
                        return prompt_behind_startup_gate(store, &receipt, attempt, gate, prompt)
                            .await;
                    }
                    let (error_code, error_detail) = if held {
                        (
                            "agent_spawn_prompt_held".to_string(),
                            Some(held_prompt_detail()),
                        )
                    } else {
                        (failure.code, None)
                    };
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::PromptDelivery,
                            attempt,
                            error_code,
                            error_detail,
                            may_have_written: Some(failure.may_have_written),
                        },
                    )
                    .await
                }
            }
        }
        AgentSpawnStageV1::StructuredLaunch => {
            let execution =
                execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let AgentSpawnLaunchExecution::StructuredProtocol { launcher } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let request = StructuredAgentLaunchRequest {
                agent_id: receipt.plan.agent_id.clone(),
                execution_profile: receipt.plan.request.execution_profile.clone(),
                permission_mode: receipt.plan.request.permission_mode.clone(),
                model: receipt.plan.request.model.clone(),
                effort: receipt.plan.request.effort.clone(),
                provider_conversation_ref: receipt.plan.request.provider_conversation_ref.clone(),
            };
            match launcher.launch(request).await {
                Ok(binding) if exact_structured_identity(&receipt, &binding) => {
                    match persist_structured_runtime_selection(store, &receipt, &binding).await {
                        Ok(()) => {
                            append(
                                store,
                                &receipt,
                                AgentSpawnJournalEventBodyV1::StageCommitted {
                                    attempt,
                                    evidence: AgentSpawnStageEvidenceV1::StructuredLaunch {
                                        binding,
                                    },
                                },
                            )
                            .await
                        }
                        Err(error_code) => {
                            append(
                                store,
                                &receipt,
                                AgentSpawnJournalEventBodyV1::StageFailed {
                                    stage: AgentSpawnStageV1::StructuredLaunch,
                                    attempt,
                                    error_code,
                                    error_detail: None,
                                    may_have_written: None,
                                },
                            )
                            .await
                        }
                    }
                }
                Ok(_) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::Terminated {
                            outcome: AgentSpawnTerminalOutcomeV1::ManualInterventionRequired,
                            error_code: "agent_spawn_structured_identity_mismatch".into(),
                        },
                    )
                    .await
                }
                Err(failure) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::StructuredLaunch,
                            attempt,
                            error_code: failure.code,
                            error_detail: failure.detail,
                            may_have_written: None,
                        },
                    )
                    .await
                }
            }
        }
        AgentSpawnStageV1::StructuredPromptDelivery => {
            let execution =
                execution.ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let AgentSpawnLaunchExecution::StructuredProtocol { launcher } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let prompt = body
                .prompt
                .clone()
                .ok_or_else(|| "agent_spawn_prompt_mismatch".to_string())?;
            let binding = structured_binding(&receipt)?.clone();
            let AgentSpawnStageInputsV1::StructuredPromptDelivery {
                interaction_session_id,
                runtime,
                turn_id,
                client_message_id,
                ..
            } = inputs
            else {
                return Err("agent_spawn_journal_state_invalid".into());
            };
            let request = StructuredAgentPromptRequest {
                binding: binding.clone(),
                turn_id: turn_id.clone(),
                client_message_id: client_message_id.clone(),
                input: prompt,
                requested_at_ms: clock_ms()?,
            };
            match launcher.start_turn(request).await {
                Ok(effect)
                    if effect.state == AgentTurnEffectStateV1::Accepted
                        && effect.intent.interaction_session_id == *interaction_session_id
                        && effect.intent.runtime == *runtime
                        && effect.intent.turn_id == *turn_id
                        && effect.intent.client_message_id == *client_message_id =>
                {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageCommitted {
                            attempt,
                            evidence: AgentSpawnStageEvidenceV1::StructuredPromptDelivery {
                                interaction_session_id: binding.interaction_session_id,
                                runtime: binding.runtime,
                                turn_id: turn_id.clone(),
                                client_message_id: client_message_id.clone(),
                            },
                        },
                    )
                    .await
                }
                Ok(_) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::StructuredPromptDelivery,
                            attempt,
                            error_code: "agent_spawn_structured_prompt_failed".into(),
                            error_detail: None,
                            may_have_written: None,
                        },
                    )
                    .await
                }
                Err(failure) => {
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::StructuredPromptDelivery,
                            attempt,
                            error_code: failure.code,
                            error_detail: failure.detail,
                            may_have_written: None,
                        },
                    )
                    .await
                }
            }
        }
    }
}

/// The Host already runs this session, and a launch-argument prompt is already
/// in the provider. A failure to record its Agent names the session and the
/// cause, because the same request finishes the binding: its retry asks the
/// Host for the same launch key, which reconciles to this session instead of
/// starting another provider.
fn unbound_session_detail(session: &WorkflowSessionGenerationV1, cause: &str) -> Option<String> {
    crate::workspace_git::bounded_detail(&format!(
        "provider session {} is running but its Agent was not recorded ({cause}); \
         retry with the same idempotency key to bind it without starting another provider",
        session.session_id
    ))
}

/// Records the Agent of a session the Host started. A failure carries its
/// machine code and the cause as evidence for the receipt.
async fn persist_native_runtime_selection(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    session: &WorkflowSessionGenerationV1,
) -> Result<(), (String, String)> {
    let binding_failed = |cause: String| ("agent_spawn_native_binding_failed".to_string(), cause);
    let (_, runtime) = native_launch(&receipt.plan)
        .map_err(|code| (code, "the plan has no native runtime".to_string()))?;
    let observed_at_ms = clock_ms()
        .map_err(|code| (code, "the system clock is unavailable".to_string()))?
        .max(receipt.updated_at_ms);
    let credential_reference_id = match &receipt.plan.request.execution_profile {
        AgentExecutionProfileV1::ProviderDefault => None,
        AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
            Some(reference_id.clone())
        }
    };
    let existing = store
        .agent_checkpoint_binding_authority(&receipt.plan.agent_id)
        .await
        .map_err(|error| binding_failed(error.to_string()))?;
    let exact = existing.as_ref().is_some_and(|authority| {
        authority.binding.runtime_kind_id == runtime.runtime_kind_id
            && authority.binding.session_id == session.session_id
            && authority.binding.credential_reference_id == credential_reference_id
            && authority.binding.provider_conversation_id.as_deref()
                == receipt.plan.request.provider_conversation_ref.as_option()
            && authority.runtime_workspace_id == session.workspace_id
            && authority.runner_principal == session.runner_principal
            && authority.runner_instance == session.runner_instance
            && authority.channel_epoch == session.channel_epoch
            && authority.host_instance_id == session.host_instance_id
            && authority.terminal_epoch == session.terminal_epoch
    });
    if !exact {
        let binding_generation = existing.as_ref().map_or(Ok(1), |authority| {
            authority
                .binding
                .binding_generation
                .checked_add(1)
                .ok_or_else(|| binding_failed("the binding generation overflowed".into()))
        })?;
        store
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding: SessionBindingRecordV1 {
                    agent_id: receipt.plan.agent_id.clone(),
                    runtime_kind_id: runtime.runtime_kind_id.clone(),
                    session_id: session.session_id.clone(),
                    provider_conversation_id: receipt
                        .plan
                        .request
                        .provider_conversation_ref
                        .as_option()
                        .map(str::to_string),
                    credential_reference_id,
                    binding_generation,
                    bound_at_ms: observed_at_ms,
                },
                runtime_workspace_id: session.workspace_id.clone(),
                runner_principal: session.runner_principal.clone(),
                runner_instance: session.runner_instance.clone(),
                channel_epoch: session.channel_epoch.clone(),
                host_instance_id: session.host_instance_id.clone(),
                terminal_epoch: session.terminal_epoch.clone(),
                updated_at_ms: observed_at_ms,
            })
            .await
            .map_err(|error| binding_failed(error.to_string()))?;
    }
    store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: receipt.plan.agent_id.clone(),
            provider_id: receipt.plan.request.provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: receipt.plan.request.execution_profile.clone(),
            permission_mode: receipt.plan.request.permission_mode.clone(),
            model: receipt.plan.request.model.clone(),
            effort: receipt.plan.request.effort.clone(),
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: receipt.created_at_ms,
        })
        .await
        .map_err(|error| {
            (
                "agent_spawn_runtime_selection_failed".to_string(),
                error.to_string(),
            )
        })?;
    Ok(())
}

async fn persist_structured_runtime_selection(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    binding: &AgentInteractionBindingV1,
) -> Result<(), String> {
    store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: binding.agent_id.clone(),
            provider_id: binding.provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: binding.execution_profile.clone(),
            permission_mode: receipt.plan.request.permission_mode.clone(),
            model: receipt.plan.request.model.clone(),
            effort: receipt.plan.request.effort.clone(),
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: receipt.created_at_ms,
        })
        .await
        .map_err(|_| "agent_spawn_runtime_selection_failed".to_string())?;
    Ok(())
}

fn exact_structured_identity(
    receipt: &AgentSpawnJournalReceiptV1,
    binding: &AgentInteractionBindingV1,
) -> bool {
    matches!(
        receipt.plan.launch,
        AgentSpawnLaunchPlanV1::StructuredProtocol
    ) && binding.agent_id == receipt.plan.agent_id
        && binding.provider_id == receipt.plan.request.provider_id
        && binding.execution_profile == receipt.plan.request.execution_profile
        && receipt
            .plan
            .request
            .provider_conversation_ref
            .as_option()
            .is_none_or(|expected| binding.provider_conversation_ref.as_deref() == Some(expected))
}

fn native_launch(
    plan: &dure_app::AgentSpawnPlanV1,
) -> Result<(&str, &dure_app::AgentSpawnRuntimePlanV1), String> {
    match &plan.launch {
        AgentSpawnLaunchPlanV1::NativeCli {
            session_id,
            runtime,
        } => Ok((session_id, runtime)),
        AgentSpawnLaunchPlanV1::StructuredProtocol => {
            Err("agent_spawn_interaction_profile_mismatch".into())
        }
    }
}

fn structured_binding(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<&AgentInteractionBindingV1, String> {
    receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::StructuredLaunch { binding } => Some(binding),
            _ => None,
        })
        .ok_or_else(|| "agent_spawn_structured_receipt_missing".to_string())
}

fn runtime_session(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<WorkflowSessionGenerationV1, String> {
    receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => Some(session.clone()),
            _ => None,
        })
        .ok_or_else(|| "agent_spawn_runtime_receipt_missing".to_string())
}

fn runtime_launch_startup_gate(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<AgentSpawnStartupGateV1> {
    receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::RuntimeLaunch { startup_gate, .. } => startup_gate.clone(),
            _ => None,
        })
}

/// What the first-run gate the launch recorded leaves of a prompt delivery:
/// `None` sends the prompt now. A prompt the launch command carried is
/// queued inside the provider and must never be typed again. One the Host
/// admits on the provider's own start report is sent, and the Host holds it
/// until the provider is past the question. One the Host would admit on the
/// agent's process alone could reach that question, so it waits for a
/// positive reading that the person answered it, and a retry sends it then.
fn prompt_stopped_at_gate(
    gate: &AgentSpawnStartupGateV1,
    host_holds_it: bool,
    gate_answered: bool,
) -> Option<GatedPrompt> {
    if gate.launch_prompt_carried {
        Some(GatedPrompt::Carried)
    } else if host_holds_it || gate_answered {
        None
    } else {
        Some(GatedPrompt::NotWritten)
    }
}

/// Where a prompt stands when the provider's first-run gate stopped its
/// delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GatedPrompt {
    /// The launch command carried it: the provider submits it once past the
    /// gate.
    Carried,
    /// The Host holds it and types it once the provider is past the gate.
    Held,
    /// It reached the provider, which stopped at the gate with it.
    Taken,
    /// Nothing was written: a retry once the gate is passed sends it.
    NotWritten,
}

/// Records a prompt delivery that the provider's first-run gate stopped.
async fn prompt_behind_startup_gate(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    attempt: u32,
    gate: &AgentSpawnStartupGateV1,
    prompt: GatedPrompt,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let (error_code, error_detail) =
        startup_gate_prompt_failure(receipt.plan.request.provider_id.as_str(), gate, prompt);
    append(
        store,
        receipt,
        AgentSpawnJournalEventBodyV1::StageFailed {
            stage: AgentSpawnStageV1::PromptDelivery,
            attempt,
            error_code,
            error_detail: Some(error_detail),
            may_have_written: Some(prompt != GatedPrompt::NotWritten),
        },
    )
    .await
}

/// The failure a prompt delivery records while the provider is stopped at its
/// gate: the code names the gate, the detail says where the prompt stands and
/// what the person has to do.
fn startup_gate_prompt_failure(
    provider_id: &str,
    gate: &AgentSpawnStartupGateV1,
    prompt: GatedPrompt,
) -> (String, String) {
    // Claude read the prompt and failed its turn at sign-in. It does not
    // retry that turn after /login, so the prompt has to be sent again.
    if gate.kind == AgentSpawnStartupGateKindV1::Login && provider_id == "claude" {
        return (
            "agent_spawn_prompt_behind_login".into(),
            "Claude Code ended its first turn at sign-in because the selected account's \
             login is missing or expired; nothing ran and Claude does not retry that turn, \
             so sign in again with /login in the session, then send the prompt again"
                .into(),
        );
    }
    // The gate's code, what the provider shows, the program that holds the
    // prompt, what passes the gate, and what to do when nothing was written.
    let (code, situation, program, passed, not_written) = match gate.kind {
        AgentSpawnStartupGateKindV1::WorkspaceTrust => {
            // The providers whose trust record Dure reads: the name the
            // person knows and the program that holds the prompt.
            let (label, program) = match provider_id {
                "antigravity" => ("Antigravity", "agy"),
                _ => ("Claude Code", "Claude"),
            };
            (
                "agent_spawn_prompt_behind_workspace_trust",
                format!("{label} is asking whether to trust this folder before it reads anything"),
                program,
                "the folder is trusted in the session",
                "typing the prompt now would answer that dialog instead, so trust the folder in \
                 the session and retry",
            )
        }
        AgentSpawnStartupGateKindV1::CodeMode => (
            "agent_spawn_prompt_behind_code_mode",
            "Claude Code is asking once for this account whether to turn on Code Mode before it \
             reads anything"
                .to_string(),
            "Claude",
            "the question is answered in the session",
            "typing the prompt now would answer that question instead, so answer it in the \
             session and send the prompt there",
        ),
        AgentSpawnStartupGateKindV1::Login => (
            "agent_spawn_prompt_behind_login",
            "Codex is showing its sign-in screen because the selected account's login is \
             missing or expired"
                .to_string(),
            "Codex",
            "someone signs in in the session",
            "typing the prompt now would answer that screen instead, so sign in in the \
             session and retry",
        ),
    };
    let next = match prompt {
        GatedPrompt::Carried => format!(
            "the prompt rode the launch command and {program} submits it once {passed}, so it \
             must not be sent again"
        ),
        GatedPrompt::Held => format!(
            "Dure holds the prompt and types it once {passed}, so it must not be sent again"
        ),
        GatedPrompt::Taken => {
            format!("the prompt may already have reached {program}, so it must not be sent again")
        }
        GatedPrompt::NotWritten => not_written.to_string(),
    };
    (code.into(), format!("{situation}; {next}"))
}

/// The detail of a brief the Host holds for an agent that was not ready
/// within the delivery's wait and stopped at no gate the Hub knows of.
fn held_prompt_detail() -> String {
    "the agent has not said it can take a prompt yet, for example while a dialog is open in \
     its terminal; Dure holds the prompt and types it once the agent is ready, so it must not \
     be sent again"
        .into()
}

fn runtime_launch_accepted_initial_prompt(receipt: &AgentSpawnJournalReceiptV1) -> bool {
    receipt.completed.iter().any(|stage| {
        matches!(
            &stage.evidence,
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                initial_prompt_accepted: true,
                ..
            }
        )
    })
}

/// Watches for the provider reacting to a prompt that has already reached the
/// PTY. Returns the evidence of a non-answer when the provider stayed silent,
/// or None when it reacted.
///
/// Why the spawn waits at all: the delivery receipt proves the bytes were
/// written, and nothing more. A provider that never read them — because the
/// terminal was still running something else, or because its input loop was
/// not up — leaves an agent sitting with no task, and the saga used to call
/// that success (2026-09-01).
async fn prompt_went_unanswered(
    observer: &dyn WorkflowPromptActivityObserver,
    runtime: &dure_app::AgentSpawnRuntimePlanV1,
    session: &WorkflowSessionGenerationV1,
    evidence: &dure_app::WorkflowPromptDeliveryEvidenceV1,
) -> Option<String> {
    let observation = WorkflowPromptActivityObservationRequestV1 {
        runtime_kind_id: runtime.runtime_kind_id.clone(),
        session: session.clone(),
        input_baseline_output_sequence: evidence.input_baseline_output_sequence().into(),
    };
    match observer.observe(observation).await {
        Ok(activity) => match activity.state {
            WorkflowPromptActivityStateV1::Observed => None,
            WorkflowPromptActivityStateV1::Stalled => Some(format!(
                "the provider produced no output after the prompt (through output seq {})",
                activity.observed_output_seq
            )),
            WorkflowPromptActivityStateV1::Failed => Some(format!(
                "prompt activity could not be observed ({})",
                activity.error_code.unwrap_or_else(|| "unknown".into())
            )),
        },
        Err(failure) => Some(format!(
            "prompt activity could not be observed ({})",
            failure.code
        )),
    }
}

fn delivery_evidence_id(evidence: &dure_app::WorkflowPromptDeliveryEvidenceV1) -> String {
    let mut hash = Sha256::new();
    for value in evidence.delivery_identity_parts() {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    let digest = format!("{:x}", hash.finalize());
    format!("delivery-{}", &digest[..32])
}

async fn append(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    body: AgentSpawnJournalEventBodyV1,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let sequence = receipt
        .last_sequence
        .checked_add(1)
        .ok_or_else(|| "agent_spawn_journal_exhausted".to_string())?;
    let nonce = random_nonce()?;
    let recorded_at_ms = clock_ms()?.max(receipt.updated_at_ms);
    store
        .append_agent_spawn_event(&AgentSpawnJournalEventV1 {
            event_id: OperationEventIdV1::new(format!("spawn-event-{nonce}"))
                .map_err(|_| "agent_spawn_journal_event_invalid".to_string())?,
            operation_id: receipt.operation_id.clone(),
            sequence,
            plan_token: receipt.plan.plan_token.clone(),
            body,
            recorded_at_ms,
        })
        .await
        .map_err(store_error)
}

fn clock_ms() -> Result<i64, String> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "agent_spawn_clock_unavailable".to_string())?
        .as_millis();
    i64::try_from(value).map_err(|_| "agent_spawn_clock_unavailable".to_string())
}

#[cfg(test)]
#[path = "agent_spawn_apply_tests.rs"]
mod tests;
