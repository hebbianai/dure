use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentClientMessageIdV1,
    AgentDispatchStopStateV1, AgentDispatchStopStore, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentLastStartV1,
    AgentProviderConversationPlanV1, AgentProviderPromptTargetV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseIntentV1, AgentRuntimeCloseStore, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore, AgentSpawnEffortSelectionV1, AgentSpawnJournalEventBodyV1,
    AgentSpawnJournalEventV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnLaunchPlanV1, AgentSpawnModelSelectionV1,
    AgentSpawnPermissionModeV1, AgentSpawnPlanTokenV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnStageDispositionV1, AgentSpawnStageEvidenceV1, AgentSpawnStageInputsV1,
    AgentSpawnStageV1, AgentSpawnStartupGateKindV1, AgentSpawnStartupGateV1,
    AgentSpawnTerminalOutcomeV1, AgentSpawnWorktreePolicyV1, AgentStartCauseV1,
    AgentTurnEffectReceiptV1, AgentTurnEffectStateV1, AgentTurnIdV1, DomainStore,
    DomainStoreErrorV1, OperationEventIdV1, OperationIdV1, ProviderIdV1, ProviderLaunchFeatureIdV1,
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

use crate::ServiceState;
use crate::agent_final_response::inspect_terminal;
use crate::agent_spawn_support::{random_nonce, store_error};
use crate::asked_folders::{AskedFolder, MadeWorktree};
use crate::first_prompt::FirstPrompt;
use crate::folder_questions::FolderHold;
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::owner_write_access::SystemAccounts;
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

pub(crate) type KeepFolder<'a> =
    dyn Fn(&OperationIdV1, AskedFolder) -> Result<(), String> + Send + Sync + 'a;

pub(crate) struct AgentSpawnExecution<'a> {
    pub(crate) project_root: PathBuf,
    pub(crate) project_display_name: String,
    pub(crate) workspace_acquirer: &'a dyn WorkspaceAcquirer,
    /// Where a start whose provider doesn't trust the folder waits for the
    /// person's answer in Dure instead of stopping at the provider's dialog.
    pub(crate) hold_untrusted_folder: FolderHold,
    /// Keeps what the folder of a start that waits is.
    pub(crate) keep_folder: &'a KeepFolder<'a>,
    /// What starts the Agent (#3249).
    pub(crate) start_cause: Option<AgentStartCauseV1>,
    /// Nobody is at the start to answer what the provider asks once
    /// ([`crate::start_attendance`]).
    pub(crate) unattended: bool,
    pub(crate) launch: AgentSpawnLaunchExecution<'a>,
}

pub(crate) type ProviderStatePreparationFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ProviderStateEnvironment, String>> + Send + 'a>>;

pub(crate) type WorkspaceTrustFuture<'a> =
    Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;

pub(crate) trait AgentSpawnProviderStatePreparer: Send + Sync {
    fn prepare<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a>;

    fn first_setup_open<'a>(
        &'a self,
        _request: &'a dure_app::AgentSpawnPreviewRequestV1,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }

    /// Whether the provider already trusts `workspace` in the profile that
    /// `execution_profile` selects. `Ok(false)` predicts its folder-trust
    /// prompt; an error means the decision could not be read and claims
    /// nothing either way.
    fn workspace_trusted<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _workspace: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(async { Err("workspace_trust_unavailable".to_string()) })
    }

    /// Carries the person's trust in `folder` from their other accounts to the
    /// one this launch uses, where the provider would ask again. Says whether
    /// it recorded anything.
    fn carry_account_trust<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _folder: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(async { Ok(false) })
    }

    /// Carries the provider's recorded trust in a repository to `worktree`,
    /// which Dure made in it, where the provider would ask again. Says
    /// whether it recorded anything.
    fn carry_repository_trust<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _worktree: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(async { Ok(false) })
    }

    /// The main folder of the repository `worktree` was made in for `project`,
    /// when the person's trust there lets the provider start in `worktree`.
    fn repository_to_trust(
        &self,
        _provider_id: &ProviderIdV1,
        _project: &Path,
        _worktree: &Path,
    ) -> Option<PathBuf> {
        None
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
                .map_err(|failure| failure.spawn_preparation_error())
        })
    }

    fn first_setup_open<'a>(
        &'a self,
        request: &'a dure_app::AgentSpawnPreviewRequestV1,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(self.first_setup_open(&request.provider_id, &request.execution_profile))
    }

    fn workspace_trusted<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        workspace: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(ProviderCredentialProfileRegistry::workspace_trusted(
            self,
            provider_id,
            execution_profile,
            workspace,
        ))
    }

    fn carry_repository_trust<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        worktree: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(ProviderCredentialProfileRegistry::carry_repository_trust(
            self,
            provider_id,
            execution_profile,
            worktree,
        ))
    }

    fn carry_account_trust<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        folder: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        Box::pin(ProviderCredentialProfileRegistry::carry_account_trust(
            self,
            provider_id,
            execution_profile,
            folder,
        ))
    }

    fn repository_to_trust(
        &self,
        provider_id: &ProviderIdV1,
        project: &Path,
        worktree: &Path,
    ) -> Option<PathBuf> {
        ProviderCredentialProfileRegistry::repository_to_trust(
            self,
            provider_id,
            project,
            worktree,
            &crate::owner_write_access::SystemAccounts,
        )
    }
}

/// The first-run prompt the provider will stop at before it reads any input,
/// when the Hub can read that from provider state before launch. Claude Code,
/// Codex and Antigravity show a folder-trust prompt for a workspace they have
/// not trusted and run no hook until the person answers, so nothing downstream
/// can report it; the Hub has to know up front. A trusted workspace, an
/// unreadable decision or a provider that keeps none predicts no gate: the
/// Hub never claims one it cannot see.
async fn startup_gate_before_launch(
    preparer: &dyn AgentSpawnProviderStatePreparer,
    receipt: &AgentSpawnJournalReceiptV1,
    workspace_root: &str,
) -> Option<AgentSpawnStartupGateKindV1> {
    match preparer
        .workspace_trusted(
            &receipt.plan.request.provider_id,
            &receipt.plan.request.execution_profile,
            Path::new(workspace_root),
        )
        .await
    {
        Ok(false) => Some(AgentSpawnStartupGateKindV1::WorkspaceTrust),
        Ok(true) | Err(_) => None,
    }
}

/// What the folder leaves of a launch.
enum FolderTrust {
    /// It waits for the person's answer.
    Held(Box<AgentSpawnJournalReceiptV1>),
    /// It goes on, to the prompt its provider stops at, if any.
    Launch(Option<AgentSpawnStartupGateKindV1>),
}

/// Records the trust this launch may take on, and holds it where the provider
/// still doesn't trust the folder and the person can be asked. A terminal and a
/// Chat pass here alike: a provider that runs a Chat may ask nobody.
async fn folder_trust_before_launch(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    attempt: u32,
    body: &AgentSpawnApplyBody,
    execution: &AgentSpawnExecution<'_>,
    workspace_root: &str,
) -> Result<FolderTrust, String> {
    let preparer = execution.launch.provider_state_preparer();
    let request = &receipt.plan.request;
    let (provider, profile) = (&request.provider_id, &request.execution_profile);
    let folder = Path::new(workspace_root);
    let _ = preparer
        .carry_account_trust(provider, profile, folder)
        .await;
    // Only a worktree Dure made takes on its repository's trust. When it
    // cannot, the provider asks as before, which the gate names.
    let made_worktree = matches!(
        request.worktree,
        AgentSpawnWorktreePolicyV1::Dedicated { .. }
    );
    if made_worktree {
        let _ = preparer
            .carry_repository_trust(provider, profile, folder)
            .await;
    }
    let gate = startup_gate_before_launch(preparer, receipt, workspace_root).await;
    if gate != Some(AgentSpawnStartupGateKindV1::WorkspaceTrust) {
        return Ok(FolderTrust::Launch(gate));
    }
    let Some(own) = crate::folder_questions::whole_path(workspace_root) else {
        return Ok(FolderTrust::Launch(gate));
    };
    if !execution.hold_untrusted_folder.holds(&own) {
        return Ok(FolderTrust::Launch(gate));
    }
    // Each start has a new worktree, so the person is asked about its
    // repository: trust there covers this one and the next. Where the provider
    // trusts that already, asking about it again would change nothing.
    let repository = made_worktree
        .then(|| preparer.repository_to_trust(provider, &execution.project_root, folder))
        .flatten()
        .and_then(|repository| crate::folder_questions::whole_path(repository.to_str()?));
    let (folder, worktree) = match repository {
        Some(repository)
            if startup_gate_before_launch(preparer, receipt, &repository)
                .await
                .is_some() =>
        {
            let worktree = MadeWorktree {
                project: execution.project_root.clone(),
                path: folder.into(),
            };
            (repository, Some(worktree))
        }
        _ => (own, None),
    };
    // One that is gone already can't be answered.
    if let Some(asked) = AskedFolder::read(Path::new(&folder), worktree, &SystemAccounts) {
        (execution.keep_folder)(&receipt.operation_id, asked)?;
    }
    store
        .hold_agent_start(&dure_app::HeldAgentStartV1 {
            operation_id: receipt.operation_id.clone(),
            folder: folder.clone(),
            prompt: body.prompt.clone(),
            held_at_ms: clock_ms()?,
        })
        .await
        .map_err(store_error)?;
    let held = AgentSpawnJournalEventBodyV1::StageFailed {
        stage: match receipt.plan.launch {
            AgentSpawnLaunchPlanV1::NativeCli { .. } => AgentSpawnStageV1::RuntimeLaunch,
            AgentSpawnLaunchPlanV1::StructuredProtocol => AgentSpawnStageV1::StructuredLaunch,
        },
        attempt,
        error_code: crate::folder_questions::WAITING.into(),
        error_detail: crate::folder_questions::waiting_detail(&folder),
        may_have_written: None,
    };
    append(store, receipt, held)
        .await
        .map(|receipt| FolderTrust::Held(Box::new(receipt)))
}

/// How long Claude's first turn has to stand before the Hub believes it got
/// past sign-in. Claude opens the turn before it reads its login and ends it
/// with a sign-in failure: 0.1 s later with no login and 3.2 s later with a
/// refused one (Claude Code 2.1.325). Every Claude Run waits this long after
/// its first prompt unless the turn finishes sooner.
const CLAUDE_SIGN_IN_REFUSAL_WINDOW: Duration = Duration::from_secs(8);

/// Where a provider stopped once it had its first prompt.
enum FirstPromptStop {
    Gate(AgentSpawnStartupGateV1),
    /// Codex's question about hooks that are new or changed. The launch stage
    /// records no gate for it, since a released CLI refuses a whole receipt
    /// over a gate it does not know: the prompt delivery it stopped names it.
    HookReview,
}

/// The first-run prompt the provider stopped at once it had its first prompt,
/// when the Host shows it. A missing or expired login is the one neither
/// provider shows before launch: an expired login is still on disk, and
/// probing would start a second provider that refreshes the same login beside
/// the session's own. Codex starts no session without a usable login, nor
/// while a hook needs the person's review, and shows that screen instead of
/// reading a prompt its launch command carried, which its native driver
/// reports to the Host as `input_required` ahead of any turn; a prompt typed
/// to Codex is confirmed by its reply alone. Claude takes its prompt however it
/// arrived and ends that turn at sign-in, which its hook reports by name.
/// The Hub waits for that or for a turn that got past sign-in before it claims
/// the prompt was read. Without either it claims nothing.
async fn stop_ahead_of_prompt(
    launcher: &dyn CredentialAwareWorkflowSessionLauncher,
    receipt: &AgentSpawnJournalReceiptV1,
    session: &WorkflowSessionGenerationV1,
    launch_prompt_carried: bool,
) -> Option<FirstPromptStop> {
    let watch = match receipt.plan.request.provider_id.as_str() {
        "codex" if launch_prompt_carried => LaunchPromptWatch::TurnStart,
        "claude" => LaunchPromptWatch::TurnStartUnrefusedFor(CLAUDE_SIGN_IN_REFUSAL_WINDOW),
        _ => return None,
    };
    match launcher.observe_launch_prompt(session.clone(), watch).await {
        // Codex's driver names its sign-in screen; its other question ahead of
        // a turn is the one about its hooks.
        Some(LaunchPromptObservation::InputRequired(None))
            if receipt.plan.request.provider_id.as_str() == "codex" =>
        {
            Some(FirstPromptStop::HookReview)
        }
        Some(LaunchPromptObservation::InputRequired(Some(
            hmux_client::AgentStartupGate::Login,
        ))) => Some(FirstPromptStop::Gate(AgentSpawnStartupGateV1 {
            kind: AgentSpawnStartupGateKindV1::Login,
            launch_prompt_carried,
        })),
        // The Host's own waits for a start stand only before the provider's
        // own report, which a typed prompt needs, and it raises none for a
        // provider whose launch carries its prompt. Claude's hook names its
        // sign-in, so any other input it wants is about the prompt it took up.
        Some(
            LaunchPromptObservation::TakenUp
            | LaunchPromptObservation::InputRequired(None)
            | LaunchPromptObservation::FirstRunPrompt
            | LaunchPromptObservation::StartHeld,
        )
        | None => None,
    }
}

/// How long after the Host holds a brief the Hub waits for the Host's own
/// wait for the start. The Host raises one whose reason it knows 8 s after the
/// agent starts (Hmux's `NAMED_OBSTACLE_GRACE`) and publishes it on its next
/// process scans, while it holds a brief 10 s after the delivery began. A
/// setup command that delays the agent's start by more than this, or a start
/// nothing explains, leaves the receipt the plain hold, which is as safe and
/// names no gate.
const START_WAIT_RAISE_WINDOW: Duration = Duration::from_secs(10);

/// The gate a brief the Host holds waits behind, when the Host's own wait for
/// the start names one: the account's sign-in, or a first-run question the
/// launch asked for.
async fn gate_holding_brief(
    launcher: &dyn CredentialAwareWorkflowSessionLauncher,
    session: &WorkflowSessionGenerationV1,
    first_run_prompts: &[ProviderLaunchFeatureIdV1],
) -> Option<AgentSpawnStartupGateV1> {
    let observed = launcher
        .observe_launch_prompt(
            session.clone(),
            LaunchPromptWatch::StartWaitWithin(START_WAIT_RAISE_WINDOW),
        )
        .await?;
    let kind = match observed {
        LaunchPromptObservation::InputRequired(Some(hmux_client::AgentStartupGate::Login)) => {
            AgentSpawnStartupGateKindV1::Login
        }
        LaunchPromptObservation::FirstRunPrompt => first_run_gate(first_run_prompts)?,
        LaunchPromptObservation::TakenUp
        | LaunchPromptObservation::InputRequired(None)
        | LaunchPromptObservation::StartHeld => return None,
    };
    Some(AgentSpawnStartupGateV1 {
        kind,
        launch_prompt_carried: false,
    })
}

/// The launch features a provider asks about once before it turns them on,
/// and the gate a receipt names that question by.
const LAUNCH_FEATURE_GATES: &[(&str, AgentSpawnStartupGateKindV1)] = &[(
    "experimental_code_mode",
    AgentSpawnStartupGateKindV1::CodeMode,
)];

/// The gate of the first of a launch's first-run prompts a receipt can name.
fn first_run_gate(
    first_run_prompts: &[ProviderLaunchFeatureIdV1],
) -> Option<AgentSpawnStartupGateKindV1> {
    first_run_prompts.iter().find_map(|feature| {
        LAUNCH_FEATURE_GATES
            .iter()
            .find(|(id, _)| *id == feature.as_str())
            .map(|(_, gate)| *gate)
    })
}

pub(crate) enum AgentSpawnLaunchExecution<'a> {
    NativeCli {
        provider_executable: String,
        provider_arguments: Vec<String>,
        provider_resume_arguments: Option<Vec<String>>,
        /// The subfolder inside the workspace recorded at preview, for a
        /// Claude conversation that started there. None starts at the root.
        start_folder: Option<String>,
        prompt_target: AgentProviderPromptTargetV1,
        /// The launch's first-run prompts, from its provider launch plan.
        first_run_prompts: Vec<ProviderLaunchFeatureIdV1>,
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
        provider_state_preparer: &'a dyn AgentSpawnProviderStatePreparer,
    },
}

impl<'a> AgentSpawnLaunchExecution<'a> {
    fn provider_state_preparer(&self) -> &'a dyn AgentSpawnProviderStatePreparer {
        match self {
            Self::NativeCli {
                provider_state_preparer,
                ..
            }
            | Self::StructuredProtocol {
                provider_state_preparer,
                ..
            } => *provider_state_preparer,
        }
    }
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
    /// The provider surely has nothing of the prompt.
    pub(crate) never_sent: bool,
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

/// The key Hmux's launch ledger holds a Run's terminal launch under.
pub(crate) fn launch_key(operation_id: &OperationIdV1) -> String {
    format!("spawn-runtime:{}", operation_id.as_str())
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
    if let AgentSpawnWorktreePolicyV1::Cloud { environment_id } = &receipt.plan.request.worktree {
        crate::managed_structured_runtime::cloud::validate(
            &receipt.plan.request.provider_id,
            environment_id.as_deref(),
        )?;
        if !matches!(
            receipt.plan.launch,
            AgentSpawnLaunchPlanV1::StructuredProtocol
        ) {
            return Err("cloud_runtime_unsupported".into());
        }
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
    validate_authority(&receipt.plan.authority, project)
}

pub(crate) fn validate_authority(
    authority: &dure_app::AgentSpawnAuthorityV1,
    project: &ProjectAuthority,
) -> Result<(), String> {
    let projection = project.projection();
    if projection.id != authority.project_id.as_str()
        || projection.root_id != authority.root_id
        || projection.repository_id != authority.repository_id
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
    mut execution: Option<AgentSpawnExecution<'_>>,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let mut workspace_root = None;
    loop {
        if launches_again(&receipt.recovery)
            && let Some(execution) = &mut execution
        {
            execution.start_cause = None;
        }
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

/// Whether the next step repeats a launch. It can find the runtime that an
/// earlier try started, at another time and maybe for another reason, so it
/// says nothing of what started the Agent.
fn launches_again(recovery: &AgentSpawnRecoveryDirectiveV1) -> bool {
    let (stage, again) = match recovery {
        AgentSpawnRecoveryDirectiveV1::Continue {
            stage,
            next_attempt,
        } => (*stage, *next_attempt > 1),
        AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { inputs, .. } => (inputs.stage(), true),
        _ => return false,
    };
    again
        && matches!(
            stage,
            AgentSpawnStageV1::RuntimeLaunch | AgentSpawnStageV1::StructuredLaunch
        )
}

fn requires_client_action(recovery: &AgentSpawnRecoveryDirectiveV1) -> bool {
    matches!(
        recovery,
        AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { .. }
            | AgentSpawnRecoveryDirectiveV1::RetryRequired { .. }
            | AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt { .. }
    )
}

pub(crate) async fn prepare_stage(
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
                provider_conversation_fork: plan.request.provider_conversation_fork.clone(),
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
        // The records say where an earlier try ran. A retry somewhere else
        // rewrites them only once it may launch there.
        let recorded = store.workspace(&receipt.plan.workspace_id).await;
        if recorded
            .map_err(store_error)?
            .is_some_and(|recorded| recorded.root_path != workspace_root)
            && let FolderTrust::Held(held) = folder_trust_before_launch(
                store,
                &receipt,
                attempt,
                body,
                execution,
                workspace_root,
            )
            .await?
        {
            return Ok(*held);
        }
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
                start_folder,
                prompt_target,
                first_run_prompts,
                launcher,
                provider_state_preparer,
                ..
            } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let workspace_root = workspace_root
                .ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            let working_directory = start_folder.as_deref().unwrap_or(workspace_root);
            let (session_id, runtime) = native_launch(&receipt.plan)?;
            let initial_prompt = body
                .prompt
                .as_ref()
                .filter(|prompt| launch_carries_prompt(*prompt_target, prompt))
                .cloned();
            let launch_prompt_carried = initial_prompt.is_some();
            let launch = WorkflowSessionLaunchRequestV1 {
                runtime_kind_id: runtime.runtime_kind_id.clone(),
                launch_idempotency_key: launch_key(&receipt.plan.operation_id),
                session_id: session_id.into(),
                workspace_id: receipt.plan.workspace_id.as_str().into(),
                provider_id: receipt.plan.request.provider_id.clone(),
                provider_conversation_ref: receipt
                    .plan
                    .request
                    .launch_conversation()
                    .map(str::to_string),
                permission_mode: receipt.plan.request.permission_mode.clone(),
                provider_executable: provider_executable.clone(),
                provider_arguments: provider_arguments.clone(),
                provider_resume: dure_app::WorkflowSessionResumePlanV1::from_arguments(
                    provider_resume_arguments.clone(),
                    &receipt.plan.request.execution_profile,
                ),
                initial_prompt,
                working_directory: working_directory.into(),
                prelaunch_command: receipt.plan.request.setup_command.clone(),
                first_run_prompts: first_run_prompts.clone(),
                unattended: execution.unattended,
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
            // Behind a gate the provider reads nothing until the person
            // answers, so a prompt the launch command carries is queued, not
            // accepted; the receipt says so instead of claiming delivery.
            let mut delivery_only = false;
            let mut startup_gate = match folder_trust_before_launch(
                store,
                &receipt,
                attempt,
                body,
                execution,
                working_directory,
            )
            .await?
            {
                FolderTrust::Held(receipt) => return Ok(*receipt),
                FolderTrust::Launch(gate) => gate.map(|kind| AgentSpawnStartupGateV1 {
                    kind,
                    launch_prompt_carried,
                }),
            };
            let launched = if dure_provider_profile::amp_login::required(
                launch.provider_id.as_str(),
                body.prompt.as_deref(),
            ) && !amp_login_confirmed(&launch, &provider_state_environment).await
            {
                use dure_provider_profile::amp_login;
                Err(
                    dure_app::WorkflowSessionLaunchFailureV1::rejected(amp_login::REFUSAL)
                        .expect("static login refusal is valid")
                        .with_detail(Some(amp_login::sign_in(
                            receipt.plan.request.execution_profile.reference_id(),
                        ))),
                )
            } else {
                launcher
                    .launch_with_provider_state(launch.clone(), provider_state_environment, None)
                    .await
            };
            match launched {
                Ok(launch_receipt) if launch_receipt.validate_for_request(&launch).is_ok() => {
                    let WorkflowSessionLaunchReceiptV1 {
                        launch_idempotency_key,
                        session,
                    } = launch_receipt;
                    // The agent's own Host, for who may fetch what the
                    // person gives its commands (#2843).
                    launcher.give_started_host(receipt.plan.agent_id.as_str(), &session);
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
                    note_start(
                        store,
                        &receipt,
                        execution,
                        dure_app::native_runtime_ref(&session.session_id, &session.terminal_epoch),
                    );
                    // Only report gates for a prompt carried by the command.
                    // A synthetic input request can cause the Host to reject
                    // a brief it holds for delivery. Antigravity reports and
                    // clears its own setup question, even without a task.
                    if provider_state_preparer
                        .first_setup_open(&receipt.plan.request)
                        .await
                    {
                        startup_gate = None;
                        delivery_only = true;
                    } else if launch_prompt_carried {
                        if let Some(gate) = &startup_gate {
                            // If the Host misses this question, the receipt
                            // still records it.
                            let report = launcher.report_startup_gate(session.clone(), gate.kind);
                            let _ = report.await;
                        } else {
                            match stop_ahead_of_prompt(*launcher, &receipt, &session, true).await {
                                Some(FirstPromptStop::Gate(gate)) => startup_gate = Some(gate),
                                Some(FirstPromptStop::HookReview) => delivery_only = true,
                                None => {}
                            }
                        }
                    }
                    let initial_prompt_accepted =
                        launch_prompt_carried && startup_gate.is_none() && !delivery_only;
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
                start_folder,
                prompt_target,
                first_run_prompts,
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
                let started_in = start_folder.as_deref().or(workspace_root);
                let gate_answered = match (gate.launch_prompt_carried || host_holds_it, started_in)
                {
                    (false, Some(root)) => {
                        startup_gate_answered(*provider_state_preparer, &receipt, gate, root).await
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
            // The command carried the prompt but the provider stopped at
            // a question only the delivery can name. Never type it again.
            if startup_gate.is_none() && launch_carries_prompt(*prompt_target, &prompt) {
                let request = &receipt.plan.request;
                let (code, detail) = if request.provider_id.as_str() == "antigravity" {
                    let name = crate::agent_recovery::account_name(
                        store,
                        &request.provider_id,
                        &request.execution_profile,
                    )
                    .await
                    .unwrap_or_default();
                    let login = name.as_deref().unwrap_or("this account");
                    (
                        crate::provider_credential_profile::FIRST_SETUP_OPEN,
                        format!(
                            "Antigravity's first setup is still open for {login}. Answer its questions in the agent's terminal. The prompt was sent with the launch command and must not be sent again."
                        ),
                    )
                } else {
                    ("agent_spawn_prompt_behind_hook_review",
                    "Codex is asking about hooks that are new or changed before it reads anything; \
                     the prompt rode the launch command and Codex submits it once the question \
                     is answered in the session, so it must not be sent again".to_string())
                };
                return append(
                    store,
                    &receipt,
                    AgentSpawnJournalEventBodyV1::StageFailed {
                        stage: AgentSpawnStageV1::PromptDelivery,
                        attempt,
                        error_code: code.into(),
                        error_detail: Some(detail),
                        may_have_written: Some(true),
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
                start_wait: None,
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
                    if let Some(FirstPromptStop::Gate(gate)) =
                        stop_ahead_of_prompt(*launcher, &receipt, &delivery_session, false).await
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
                    // No gate was known at launch, yet the Host may hold the
                    // brief behind a missing sign-in or a first-run question
                    // the launch asked for. Only a provider that reports its
                    // start has one raised.
                    let raises = dure_provider_hooks::start::provider_reports_start(
                        receipt.plan.request.provider_id.as_str(),
                    );
                    let startup_gate = match startup_gate {
                        None if held && raises => {
                            gate_holding_brief(*launcher, &delivery_session, first_run_prompts)
                                .await
                        }
                        gate => gate,
                    };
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
                        (PROMPT_HELD.to_string(), Some(held_prompt_detail()))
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
            let AgentSpawnLaunchExecution::StructuredProtocol { launcher, .. } = &execution.launch
            else {
                return Err("agent_spawn_execution_context_mismatch".into());
            };
            let workspace_root = workspace_root
                .ok_or_else(|| "agent_spawn_execution_context_required".to_string())?;
            if let FolderTrust::Held(receipt) = folder_trust_before_launch(
                store,
                &receipt,
                attempt,
                body,
                execution,
                workspace_root,
            )
            .await?
            {
                return Ok(*receipt);
            }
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
                            let started = AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                                binding: binding.clone(),
                            };
                            note_start(store, &receipt, execution, started.runtime_ref());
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
            let AgentSpawnLaunchExecution::StructuredProtocol { launcher, .. } = &execution.launch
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
                result => {
                    let never_sent = result.as_ref().is_err_and(|failure| failure.never_sent);
                    let (code, detail) = match result {
                        Ok(effect)
                            if matches!(
                                effect.state,
                                AgentTurnEffectStateV1::Uncertain
                                    | AgentTurnEffectStateV1::Prepared
                            ) || dure_app::agent_input_is_unconfirmed(
                                effect.provider_receipt.as_ref(),
                            ) =>
                        {
                            (dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into(), None)
                        }
                        Ok(_) => ("agent_spawn_structured_prompt_failed".into(), None),
                        Err(failure) => (failure.code, failure.detail),
                    };
                    append(
                        store,
                        &receipt,
                        AgentSpawnJournalEventBodyV1::StageFailed {
                            stage: AgentSpawnStageV1::StructuredPromptDelivery,
                            attempt,
                            may_have_written: match never_sent {
                                true => Some(false),
                                false => (code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                                    .then_some(true),
                            },
                            error_code: code,
                            error_detail: detail,
                        },
                    )
                    .await
                }
            }
        }
    }
}

/// Keeps what started the Agent, now that its runtime is recorded.
fn note_start(
    store: &SqliteDomainStore,
    receipt: &AgentSpawnJournalReceiptV1,
    execution: &AgentSpawnExecution<'_>,
    runtime_ref: String,
) {
    if let (Some(cause), Ok(started_at_ms)) = (execution.start_cause, clock_ms()) {
        crate::agent_last_start::note(
            store,
            AgentLastStartV1 {
                agent_id: receipt.plan.agent_id.clone(),
                runtime_ref,
                cause,
                started_at_ms,
            },
        );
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
    let existing = read_existing_checkpoint_binding_authority(store, &receipt.plan.agent_id)
        .await
        .map_err(|error| binding_failed(error.to_string()))?;
    let exact = existing.as_ref().is_some_and(|authority| {
        authority.binding.runtime_kind_id == runtime.runtime_kind_id
            && authority.binding.session_id == session.session_id
            && authority.binding.credential_reference_id == credential_reference_id
            // On replay the Host may already have announced the child's ID.
            && (authority.binding.provider_conversation_id.as_deref() == receipt.plan.request.launch_conversation()
                || (receipt.plan.request.provider_conversation_fork.is_some()
                    && receipt.plan.request.launch_conversation().is_none()))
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
                        .launch_conversation()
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

const BINDING_READ_BUSY_RETRY_DELAY: Duration = Duration::from_millis(25);

/// Reads the Agent's existing checkpoint binding after a native provider has
/// already started. On a transient store `Busy` error, performs one bounded
/// fresh read so the running session can still be bound without relaunching
/// the provider or resending its prompt (#2884).
async fn read_existing_checkpoint_binding_authority(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentCheckpointBindingAuthorityV1>, DomainStoreErrorV1> {
    match read_checkpoint_binding_authority_once(store, agent_id).await {
        Err(DomainStoreErrorV1::Busy { .. }) => {
            tokio::time::sleep(BINDING_READ_BUSY_RETRY_DELAY).await;
            read_checkpoint_binding_authority_once(store, agent_id).await
        }
        other => other,
    }
}

async fn read_checkpoint_binding_authority_once(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentCheckpointBindingAuthorityV1>, DomainStoreErrorV1> {
    #[cfg(test)]
    if binding_read_fault::take_busy(agent_id.as_str()) {
        return Err(DomainStoreErrorV1::Busy {
            operation: "read_checkpoint_binding_authority",
        });
    }
    store.agent_checkpoint_binding_authority(agent_id).await
}

#[cfg(test)]
mod binding_read_fault {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    static REMAINING_BUSY_READS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

    pub(super) fn inject_busy(agent_id: &str, count: usize) {
        REMAINING_BUSY_READS
            .lock()
            .unwrap()
            .insert(agent_id.to_owned(), count);
    }

    pub(super) fn take_busy(agent_id: &str) -> bool {
        let mut map = REMAINING_BUSY_READS.lock().unwrap();
        let Some(remaining) = map.get_mut(agent_id) else {
            return false;
        };
        if *remaining == 0 {
            map.remove(agent_id);
            return false;
        }
        *remaining -= 1;
        if *remaining == 0 {
            map.remove(agent_id);
        }
        true
    }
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

pub(crate) fn structured_binding(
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

const PROMPT_BEHIND_LOGIN: &str = "agent_spawn_prompt_behind_login";
const PROMPT_BEHIND_CODE_MODE: &str = "agent_spawn_prompt_behind_code_mode";
const PROMPT_BEHIND_WORKSPACE_TRUST: &str = "agent_spawn_prompt_behind_workspace_trust";
/// The Host holds the prompt and types it once the agent takes one.
const PROMPT_HELD: &str = "agent_spawn_prompt_held";

/// Whether the agent of a terminal start has the start's prompt: the journal
/// says so, or, where it couldn't tell, `first_prompt` is this prompt. That is
/// the first one in the agent's own conversation, which proves it whatever
/// happened to the write and whichever process goes on with the conversation.
/// A person's own words before it spend the Host's only attempt. Claude
/// records the turn that failed at sign-in and never tries it again.
pub(crate) fn terminal_prompt_taken(
    receipt: &AgentSpawnJournalReceiptV1,
    first_prompt: Option<&dure_app::AgentSpawnPromptDigestV1>,
) -> bool {
    let recorded = receipt.completed.iter().any(|stage| {
        matches!(
            stage.evidence,
            AgentSpawnStageEvidenceV1::PromptDelivery { .. }
        )
    });
    let failed_at_sign_in = receipt.failure_code() == Some(PROMPT_BEHIND_LOGIN)
        && receipt.plan.request.provider_id.as_str() == "claude";
    recorded
        || receipt.state == AgentSpawnJournalStateV1::PromptDeliveryUncertain
            && !failed_at_sign_in
            && first_prompt.is_some()
            && first_prompt == receipt.plan.request.prompt_digest.as_ref()
}

/// The start whose Host may hold this receipt's prompt still, or held it.
pub(crate) fn session_holding_prompt(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<WorkflowSessionGenerationV1> {
    let held = receipt.state == AgentSpawnJournalStateV1::PromptDeliveryUncertain
        && matches!(
            receipt.failure_code(),
            Some(
                PROMPT_HELD
                    | PROMPT_BEHIND_LOGIN
                    | PROMPT_BEHIND_CODE_MODE
                    | PROMPT_BEHIND_WORKSPACE_TRUST
            )
        );
    held.then(|| runtime_session(receipt).ok()).flatten()
}

/// Whom a reading of a first prompt asks. A page asks the start's Host, which
/// starts a process each time, and reads the agent's conversation in its
/// provider's folder. A list of many rows asks nobody: it goes by what this
/// backend heard of that Host while it ran. The reply route settles a prompt
/// that the conversation shows.
#[derive(Clone, Copy)]
pub(crate) enum Ask {
    Host,
    Nobody,
}

/// What the terminal of a stopped agent left behind. Nobody can say more of
/// its prompt than that the agent may not have received it.
pub(crate) async fn first_prompt_of_stopped(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    ask: Ask,
) -> FirstPrompt {
    let Some(session) = session_holding_prompt(receipt) else {
        return FirstPrompt::NotSaid;
    };
    let close = state
        .store
        .effective_agent_runtime_close(&receipt.plan.agent_id)
        .await;
    let known = match close.ok().flatten().map(|close| close.intent) {
        Some(AgentRuntimeCloseIntentV1 {
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            ..
        }) => match ask {
            Ask::Host => {
                let host = inspect_terminal(state, &source, &authority).await;
                let host = host.ok().flatten();
                first_prompt_on(state, receipt, &source, &authority, host.as_ref()).await
            }
            Ask::Nobody => first_prompt_left(state, receipt, &authority),
        },
        _ => state.first_prompts.standing(&session.terminal_epoch, None),
    };
    match known {
        FirstPrompt::NotSaid | FirstPrompt::Held => FirstPrompt::Unknown,
        known => known,
    }
}

/// The first prompt of an agent whose terminal is `authority`'s, once the
/// start's Host is gone, for a reader that asks nobody: what that Host said
/// to this backend before it stopped, or that nobody knows.
pub(crate) fn first_prompt_left(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> FirstPrompt {
    match first_prompt_said(state, receipt, authority, None) {
        FirstPrompt::NotSaid | FirstPrompt::Held => FirstPrompt::Unknown,
        known => known,
    }
}

/// What the start's Host says of its prompt, or said to this backend before
/// it stopped, of an agent whose terminal is `authority`'s now.
fn first_prompt_said(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
) -> FirstPrompt {
    match session_holding_prompt(receipt) {
        // The start's own Host stopped as the agent moved to another.
        Some(session) if session.terminal_epoch != authority.terminal_epoch => state
            .first_prompts
            .standing_of_replaced(&session.terminal_epoch),
        Some(session) => state.first_prompts.standing(&session.terminal_epoch, host),
        None => FirstPrompt::NotSaid,
    }
}

/// The first prompt of an agent whose terminal is `authority`'s now, by what
/// that terminal's `host` says. The agent's own conversation proves that it
/// got the prompt where no Host can say, as an older one never does.
pub(crate) async fn first_prompt_on(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
) -> FirstPrompt {
    let known = first_prompt_said(state, receipt, authority, host);
    if matches!(known, FirstPrompt::Written | FirstPrompt::LetGo(_)) {
        return known;
    }
    let conversation = match host {
        Some(host) => {
            crate::agent_runtime_transition_apply::native_source_conversation(authority, host)
        }
        None => authority.binding.provider_conversation_id.clone(),
    };
    let first = match conversation {
        Some(conversation) => {
            crate::agent_runtime_native_io::native_initial_prompt(state, selection, &conversation)
                .await
        }
        None => None,
    };
    if first.is_some_and(|(digest, _)| terminal_prompt_taken(receipt, Some(&digest))) {
        FirstPrompt::Written
    } else {
        known
    }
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

/// Whether the gate recorded at launch has since been answered. Folder trust
/// is the one gate whose answer the Hub reads; only a positive reading counts,
/// so an unreadable decision keeps the prompt out of the dialog.
async fn startup_gate_answered(
    preparer: &dyn AgentSpawnProviderStatePreparer,
    receipt: &AgentSpawnJournalReceiptV1,
    gate: &AgentSpawnStartupGateV1,
    workspace_root: &str,
) -> bool {
    gate.kind == AgentSpawnStartupGateKindV1::WorkspaceTrust
        && matches!(
            preparer
                .workspace_trusted(
                    &receipt.plan.request.provider_id,
                    &receipt.plan.request.execution_profile,
                    Path::new(workspace_root),
                )
                .await,
            Ok(true)
        )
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
    if gate.kind == AgentSpawnStartupGateKindV1::Login
        && provider_id == "claude"
        && !matches!(prompt, GatedPrompt::Held)
    {
        return (
            PROMPT_BEHIND_LOGIN.into(),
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
                "codex" => ("Codex", "Codex"),
                _ => ("Claude Code", "Claude"),
            };
            (
                PROMPT_BEHIND_WORKSPACE_TRUST,
                format!("{label} is asking whether to trust this folder before it reads anything"),
                program,
                "the folder is trusted in the session",
                "typing the prompt now would answer that dialog instead, so trust the folder in \
                 the session and retry",
            )
        }
        AgentSpawnStartupGateKindV1::CodeMode => (
            PROMPT_BEHIND_CODE_MODE,
            "Claude Code is asking once for this account whether to turn on Code Mode before it \
             reads anything"
                .to_string(),
            "Claude",
            "the question is answered in the session",
            "typing the prompt now would answer that question instead, so answer it in the \
             session and send the prompt there",
        ),
        AgentSpawnStartupGateKindV1::Unknown => (
            "agent_spawn_prompt_uncertain",
            "the provider is asking something this version of Dure does not know before it \
             reads anything"
                .to_string(),
            "the provider",
            "the question is answered in the session",
            "typing the prompt now would answer that question instead, so answer it in the \
             session and send the prompt there",
        ),
        // Its onboarding, which Claude shows before it reads anything. For
        // Claude `PROMPT_BEHIND_LOGIN` says that its turn failed at sign-in and
        // the prompt has to be sent again, so a held one never carries it.
        AgentSpawnStartupGateKindV1::Login if provider_id == "claude" => (
            PROMPT_HELD,
            "Claude Code is asking for a sign-in because the selected account was never signed \
             in or was signed out"
                .to_string(),
            "Claude",
            "someone signs in in the session",
            "typing the prompt now would answer that screen instead, so sign in in the \
             session and send the prompt there",
        ),
        AgentSpawnStartupGateKindV1::Login => (
            PROMPT_BEHIND_LOGIN,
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
            "Dure holds the prompt and types it once {passed}, so it must not be sent again unless \
             dure runs show says that the agent never got it"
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
     be sent again unless dure runs show says that the agent never got it"
        .into()
}

async fn amp_login_confirmed(
    launch: &WorkflowSessionLaunchRequestV1,
    state: &ProviderStateEnvironment,
) -> bool {
    let command: Vec<_> = std::iter::once(&launch.provider_executable)
        .chain(&launch.provider_arguments)
        .cloned()
        .collect();
    let Some(executable) =
        dure_provider_adapter::managed_environment::managed_launch_program(&command)
            .map(PathBuf::from)
            .filter(|program| {
                let name = if cfg!(windows) { "amp.exe" } else { "amp" };
                program.is_absolute() && program.file_name().is_some_and(|own| own == name)
            })
    else {
        return false;
    };
    let cwd = PathBuf::from(&launch.working_directory);
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        dure_provider_profile::amp_login::confirmed(
            &executable,
            &cwd,
            crate::provider_executable::provider_environment(),
            &state,
        )
    })
    .await
    .unwrap_or(false)
}

/// Whether the launch command carries the prompt itself.
fn launch_carries_prompt(target: AgentProviderPromptTargetV1, prompt: &str) -> bool {
    target == AgentProviderPromptTargetV1::LaunchArgument
        && agent_provider_launch_prompt_is_valid(prompt)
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

/// A failure's detail can quote what a program printed, so it is masked like
/// Claude's exit lines. One without anything to mask stays as it is. What
/// stands in for a masked part can be longer, so the line is bounded again.
fn masked(mut body: AgentSpawnJournalEventBodyV1) -> AgentSpawnJournalEventBodyV1 {
    if let AgentSpawnJournalEventBodyV1::StageFailed { error_detail, .. } = &mut body
        && let Some(detail) = error_detail
    {
        let read = dure_team::redact::redact(detail);
        if !read.found.is_empty() {
            *error_detail = crate::workspace_git::bounded_detail(&read.text);
        }
    }
    body
}

pub(crate) async fn append(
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
            body: masked(body),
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
pub(crate) mod tests;
