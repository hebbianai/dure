use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentInteractionBindingV1,
    AgentInteractionProfileV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeReplacementAuthorityV1, AgentRuntimeReplacementV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
    AgentRuntimeTransitionStore, AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1,
    AgentTimelineStore, DomainStore, DomainStoreErrorV1, OperationIdV1,
    ProviderCredentialProfileStore, ProviderIdV1, ProviderPermissionModeV1, SessionBindingRecordV1,
    WorkflowSessionGenerationV1,
};
use dure_private_files::Entry;
use dure_session_runtime::workflow_launch::started_hosts::{Generation, StartedHosts};
use hmux_client::{
    LocalProcessGenerationStatus, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
    ManagedAgentStateReporter, ManagedCreateAdvanceResolution, ManagedCreateChainResolution,
    ManagedCreateFailureDisposition, ManagedCreateReconcileRequest, ManagedCreateRequest,
    ManagedSessionCreator, ManagedSessionStopper, ManagedStopOutcome, ManagedStopRequest,
    PermissionMode, ProviderConversationIdentitySeed, ProviderStateEnvironment, ReportWait,
    SessionDescriptor, probe_local_process_generation,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::time::{Duration, Instant};

use crate::activity::AgentActivityEvidence;
use crate::agent_conversation::{AgentConversationErrorV1, AgentConversationService};
use crate::backend_runtime_root::endpoint_in;
use crate::claude_conversation_host::{
    ClaudeConversationAttachmentV1, ClaudeConversationHost, ClaudeConversationHostErrorV1,
    ClaudeConversationProcessBindingV1, NO_ROOM_REASON, PROGRAM_CHANGED_REASON,
};
use crate::claude_sdk_host_client::{ClaudeDch1HostIdentity, ClaudeDch1QueryIdentity};
use crate::exact_path;
use crate::launch_failures::{LaunchFailures, STARTS_FAILED};
use crate::managed_conversation_identity::{
    ManagedSessionConversationReporter, ProviderConversationObserver,
};
use crate::managed_stop::stop_until_known;
use crate::private_driver_socket::is_listening;
use crate::provider_credential_profile::{
    AccountLookup, ProviderCredentialProfileErrorV1, ProviderCredentialProfileRegistry,
};
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderTargetQuiescenceV1, StructuredStop,
    replacement_provider_conversation_ref, replacement_target_conversation_matches,
    runs_session_generation, transition_owns_structured_source,
};

#[cfg(test)]
mod credential_detail_tests;
#[cfg(test)]
mod dormant_recovery_tests;
mod journal;
#[cfg(any(test, all(unix, feature = "test-support")))]
pub mod managed_create_fixture;
#[cfg(test)]
mod managed_create_recovery_tests;
mod open;
#[cfg(test)]
mod provider_move_tests;
#[cfg(test)]
mod recovery_tests;
mod resume;
mod retirement;
mod unrecorded;

pub use open::{ClaudeStructuredOpenReceiptV1, ClaudeStructuredOpenRequestV1};
pub(crate) use resume::RecordedFailure;

use self::journal::{
    ClaudeManagedCreateIdentityV1, ClaudeRuntimeLaunchJournalV1, ClaudeRuntimeLaunchStateV1,
    read_journal, write_journal,
};

const RELAY_READY_TIMEOUT: Duration = Duration::from_secs(5);
const EXACT_STOP_RECONCILE_TIMEOUT: Duration = Duration::from_secs(5);
const EXACT_STOP_RECONCILE_INTERVAL: Duration = Duration::from_millis(25);
const CLAUDE_PROVIDER_ID: &str = "claude";
#[derive(Clone, Debug)]
pub struct ClaudeStructuredLaunchRequestV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ClaudeStructuredLaunchOptionsV1 {
    permission_mode: ProviderPermissionModeV1,
    model: Option<AgentSpawnModelSelectionV1>,
    effort: Option<AgentSpawnEffortSelectionV1>,
}

impl Default for ClaudeStructuredLaunchOptionsV1 {
    fn default() -> Self {
        Self {
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
        }
    }
}

impl ClaudeStructuredLaunchOptionsV1 {
    fn from_open(request: &ClaudeStructuredOpenRequestV1) -> Self {
        Self {
            permission_mode: request.permission_mode.clone(),
            model: request.model.clone(),
            effort: request.effort.clone(),
        }
    }

    fn from_selection(selection: &AgentRuntimeSelectionV1) -> Self {
        Self {
            permission_mode: selection.permission_mode.clone(),
            model: selection.model.clone(),
            effort: selection.effort.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStructuredLaunchReceiptV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub runtime_generation: String,
    pub query_epoch: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ClaudeStructuredRecordedFailureV1 {
    HostAttach {
        reason: String,
        /// Why the attach failed, in the host's own words (its stderr tail).
        /// Optional so records written before this field stay readable, and
        /// skipped when absent so a retirement does not invent evidence.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    RelayReadiness,
    ManagedCreateNormalizationRequired,
    ManagedCreateRetiredExact,
    ManagedCreateRejected,
    WorkspaceCommitRejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeStructuredRuntimeErrorV1 {
    RequestInvalid,
    RuntimeUnavailable,
    RuntimeLaunchRequired,
    CredentialUnavailable,
    CredentialStale,
    SourceBusy,
    RuntimeConflict,
    RelayLaunchFailed,
    ConversationHeld,
    ManagedCreateRecoveryPending,
    ManagedCreateRecoveryRequired,
    RelayReadinessFailed,
    HostAttachFailed,
    /// The same, because the host has no room for Claude's chat runtime.
    RuntimeNoRoom,
    /// The same, because Claude's installed program was changed.
    RuntimeChanged,
    HostAttachUncertain,
    HostAttachRecoveryRequired,
    RelayReadinessRecoveryRequired,
    /// Its starts keep failing: none starts for a while.
    StartsFailed,
    JournalFailed,
    StopFailed,
    /// The Chat's folder is gone, so nothing can start there (#2639).
    WorkspaceUnavailable,
}

pub(crate) struct ClaudeStructuredReplacementFailureV1 {
    pub(crate) error: ClaudeStructuredRuntimeErrorV1,
    pub(crate) target_quiescence: StructuredProviderTargetQuiescenceV1,
    /// Why it failed, in the failing layer's own words — the SDK host's stderr
    /// tail, say. The error enum is a Copy code shared by three causes
    /// (HostAttachFailed covers attach, uncertain, and recovery-required), so
    /// the evidence has to ride beside it or it is lost at the first `?`.
    pub(crate) detail: Option<String>,
}

impl From<ClaudeStructuredRuntimeErrorV1> for ClaudeStructuredReplacementFailureV1 {
    /// A bare error arrived without evidence — nothing to carry.
    fn from(error: ClaudeStructuredRuntimeErrorV1) -> Self {
        let target_quiescence = match error {
            ClaudeStructuredRuntimeErrorV1::RequestInvalid
            | ClaudeStructuredRuntimeErrorV1::CredentialUnavailable
            | ClaudeStructuredRuntimeErrorV1::CredentialStale
            | ClaudeStructuredRuntimeErrorV1::SourceBusy => {
                StructuredProviderTargetQuiescenceV1::NoTarget
            }
            _ => StructuredProviderTargetQuiescenceV1::Unknown,
        };
        Self {
            error,
            target_quiescence,
            detail: None,
        }
    }
}

impl ClaudeStructuredRuntimeErrorV1 {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RequestInvalid => "claude_conversation_request_invalid",
            Self::RuntimeUnavailable => "claude_conversation_runtime_unavailable",
            Self::RuntimeLaunchRequired => "claude_conversation_runtime_unavailable",
            Self::CredentialUnavailable => "claude_conversation_credential_unavailable",
            Self::CredentialStale => "claude_conversation_credential_stale",
            Self::SourceBusy => "claude_conversation_source_busy",
            Self::RuntimeConflict => "claude_conversation_runtime_conflict",
            Self::RelayLaunchFailed => "claude_conversation_relay_launch_failed",
            Self::ConversationHeld => {
                hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
            }
            Self::ManagedCreateRecoveryPending => {
                "claude_conversation_managed_create_recovery_pending"
            }
            Self::ManagedCreateRecoveryRequired => {
                "claude_conversation_managed_create_recovery_required"
            }
            Self::RelayReadinessFailed => "claude_conversation_relay_readiness_failed",
            Self::HostAttachFailed => "claude_conversation_host_attach_failed",
            Self::RuntimeNoRoom => "claude_conversation_runtime_no_room",
            Self::RuntimeChanged => "claude_conversation_runtime_changed",
            Self::HostAttachUncertain => "claude_conversation_host_attach_failed",
            Self::HostAttachRecoveryRequired => "claude_conversation_host_attach_failed",
            Self::RelayReadinessRecoveryRequired => "claude_conversation_relay_readiness_failed",
            Self::StartsFailed => STARTS_FAILED,
            Self::JournalFailed => "claude_conversation_journal_failed",
            Self::StopFailed => "claude_conversation_stop_failed",
            Self::WorkspaceUnavailable => "agent_runtime_workspace_unavailable",
        }
    }
}

#[derive(Clone)]
pub struct ClaudeStructuredRuntimeConfiguration {
    pub backend_generation: String,
    pub hmux_runtime: PathBuf,
    pub discovery_root: PathBuf,
    pub relay_executable: PathBuf,
    pub state_root: PathBuf,
    address_root: PathBuf,
    pub environment: BTreeMap<String, String>,
}

impl fmt::Debug for ClaudeStructuredRuntimeConfiguration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeStructuredRuntimeConfiguration")
            .field("backend_generation", &self.backend_generation)
            .field("hmux_runtime", &self.hmux_runtime)
            .field("discovery_root", &self.discovery_root)
            .field("relay_executable", &self.relay_executable)
            .field("state_root", &self.state_root)
            .field("address_root", &self.address_root)
            .field(
                "environment_keys",
                &self.environment.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl ClaudeStructuredRuntimeConfiguration {
    pub fn new(
        backend_generation: impl Into<String>,
        hmux_runtime: impl Into<PathBuf>,
        discovery_root: impl Into<PathBuf>,
        relay_executable: impl Into<PathBuf>,
        state_root: impl Into<PathBuf>,
        environment: BTreeMap<String, String>,
    ) -> Result<Self, ClaudeStructuredRuntimeErrorV1> {
        let state_root = state_root.into();
        let mut configuration = Self::new_with_address_root(
            backend_generation,
            hmux_runtime,
            discovery_root,
            relay_executable,
            state_root.clone(),
            state_root,
            environment,
        )?;
        configuration.address_root = configuration.state_root.clone();
        Ok(configuration)
    }

    pub fn new_with_address_root(
        backend_generation: impl Into<String>,
        hmux_runtime: impl Into<PathBuf>,
        discovery_root: impl Into<PathBuf>,
        relay_executable: impl Into<PathBuf>,
        state_root: impl Into<PathBuf>,
        address_root: impl Into<PathBuf>,
        environment: BTreeMap<String, String>,
    ) -> Result<Self, ClaudeStructuredRuntimeErrorV1> {
        let backend_generation = backend_generation.into();
        if !safe_token(&backend_generation) {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable);
        }
        let hmux_runtime = exact_executable(&hmux_runtime.into())?;
        let relay_executable = exact_executable(&relay_executable.into())?;
        let discovery_root = exact_owner_directory(&discovery_root.into())?;
        let state_root = exact_owner_directory(&state_root.into())?;
        let address_root = address_root.into();
        if !address_root.is_absolute() || address_root.to_str().is_none() {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable);
        }
        validate_environment(&environment)?;
        Ok(Self {
            backend_generation,
            hmux_runtime,
            discovery_root,
            relay_executable,
            state_root,
            address_root,
            environment,
        })
    }
}

struct ActiveClaudeRuntime {
    binding: AgentInteractionBindingV1,
    cwd: PathBuf,
    /// The relay's Hmux Session, where Claude and its tools run.
    relay: SessionDescriptor,
    launch_options: ClaudeStructuredLaunchOptionsV1,
    host_identity: ClaudeDch1HostIdentity,
    query_identity: ClaudeDch1QueryIdentity,
    receipt: ClaudeStructuredLaunchReceiptV1,
}

struct ClaudeRuntimeFiles {
    capability_file: PathBuf,
    create_idempotency_key: String,
    endpoint: PathBuf,
    relay_id: String,
    relay_session_id: String,
    runtime_directory: PathBuf,
}

struct PreparedClaudeRuntime {
    spawned_host: Option<hmux_client::ProcessDescriptor>,
    /// The relay's launch capability until the relay consumes it.
    capability: Option<String>,
    files: ClaudeRuntimeFiles,
    journal: ClaudeRuntimeLaunchJournalV1,
}

impl PreparedClaudeRuntime {
    /// What a Query binds to while the relay still waits for its host. A
    /// claimed relay has consumed its capability; reattaching then adopts the
    /// Query the SDK Host already runs and binds nothing.
    fn process_binding(&self) -> Option<ClaudeConversationProcessBindingV1> {
        self.capability
            .clone()
            .map(|relay_capability| ClaudeConversationProcessBindingV1 {
                relay_capability,
                relay_endpoint: self.files.endpoint.clone(),
            })
    }

    /// Whether the relay is still waiting for its one host connection. It
    /// removes its endpoint and launch capability once it accepts one.
    fn relay_is_unclaimed(&self) -> bool {
        self.capability.is_some() && relay_waits(&self.files.endpoint, &self.journal)
    }
}

enum ManagedRelayCreateOutcome {
    Created {
        spawned_host: Option<hmux_client::ProcessDescriptor>,
        descriptor: Box<SessionDescriptor>,
        identity: ClaudeManagedCreateIdentityV1,
    },
    Rejected,
    RecoveryPending,
}

enum ManagedRelayIdentityOutcome {
    Existing {
        descriptor: Box<SessionDescriptor>,
        identity: ClaudeManagedCreateIdentityV1,
    },
    NotFound,
    Terminal,
    RecoveryPending,
}

#[derive(Clone)]
struct ClaudeRuntimeContext {
    binding: AgentInteractionBindingV1,
    workspace_id: String,
    cwd: PathBuf,
}

/// Where a launch takes its account's environment from.
enum LaunchCredential {
    /// The transition that admitted the launch prepared it.
    Prepared {
        environment: BTreeMap<String, String>,
        waking: bool,
    },
    /// The launch prepares it from its binding's account, found as the
    /// lookup finds it.
    Found(AccountLookup),
}

#[derive(Clone, Copy)]
enum ClaudeFailedTargetDisposition {
    Launch,
    Stop,
}

pub mod cloud;
mod workspace_move;

type ClaudeRuntimeSlot = Arc<Mutex<Option<ActiveClaudeRuntime>>>;

pub struct ClaudeStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    started_hosts: Arc<StartedHosts>,
    slots: Mutex<BTreeMap<AgentInteractionSessionIdV1, ClaudeRuntimeSlot>>,
    configuration: ClaudeStructuredRuntimeConfiguration,
    conversation_service: Arc<AgentConversationService<S>>,
    credential_profiles: Arc<ProviderCredentialProfileRegistry<S>>,
    host: Arc<ClaudeConversationHost<S>>,
    store: Arc<S>,
    claude_code_version: Option<String>,
    launch_failures: LaunchFailures,
}

/// What starts, attaches or opens a runtime. It is boxed so that a program that
/// awaits it does not compile the whole start again.
pub type ClaudeStructuredRuntimeFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, ClaudeStructuredRuntimeErrorV1>> + Send + 'a>>;

impl<S> ClaudeStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    pub fn new(
        configuration: ClaudeStructuredRuntimeConfiguration,
        credential_profiles: Arc<ProviderCredentialProfileRegistry<S>>,
        conversation_service: Arc<AgentConversationService<S>>,
        host: Arc<ClaudeConversationHost<S>>,
        store: Arc<S>,
    ) -> Self {
        Self {
            started_hosts: Arc::default(),
            slots: Mutex::new(BTreeMap::new()),
            configuration,
            conversation_service,
            credential_profiles,
            host,
            store,
            claude_code_version: None,
            launch_failures: LaunchFailures::default(),
        }
    }

    pub fn with_started_hosts(mut self, hosts: Arc<StartedHosts>) -> Self {
        self.started_hosts = hosts;
        self
    }

    /// Names the Claude Code version every Chat turn of this runtime runs.
    pub fn with_claude_code_version(mut self, version: Option<String>) -> Self {
        self.claude_code_version = version;
        self
    }

    pub(crate) fn claude_code_version(&self) -> Option<&str> {
        self.claude_code_version.as_deref()
    }

    async fn runtime_context(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Option<ClaudeRuntimeContext>, ClaudeStructuredRuntimeErrorV1> {
        self.runtime_context_at(interaction_session_id, None).await
    }

    async fn runtime_context_at(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        target_workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<Option<ClaudeRuntimeContext>, ClaudeStructuredRuntimeErrorV1> {
        let Some(mut context) = self
            .runtime_context_recorded(interaction_session_id, target_workspace)
            .await?
        else {
            return Ok(None);
        };
        let cwd = exact_directory(&context.cwd)?;
        if target_workspace.is_some() && cwd != context.cwd {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        context.cwd = cwd;
        Ok(Some(context))
    }

    /// The context a stop goes by: the recorded process, whose folder may be
    /// gone since. A stop, a removal and a hibernation need no folder; only a
    /// launch does (#2639).
    async fn runtime_context_for_stop(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Option<ClaudeRuntimeContext>, ClaudeStructuredRuntimeErrorV1> {
        let Some(mut context) = self
            .runtime_context_recorded(interaction_session_id, None)
            .await?
        else {
            return Ok(None);
        };
        if let Ok(cwd) = exact_directory(&context.cwd) {
            context.cwd = cwd;
        }
        Ok(Some(context))
    }

    // Reconstruct existing ownership without interpreting path disappearance
    // as process exit or changing the cwd saved in the provider journal.
    async fn runtime_context_recorded(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        target_workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<Option<ClaudeRuntimeContext>, ClaudeStructuredRuntimeErrorV1> {
        let Some(binding) = self
            .conversation_service
            .binding(interaction_session_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
        else {
            return Ok(None);
        };
        if binding.provider_id.as_str() != CLAUDE_PROVIDER_ID {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
        }
        self.context_of(binding, target_workspace).await.map(Some)
    }

    /// The context of `binding`, whichever provider it runs: a move from
    /// another provider starts from that one's (#2857), and until the move
    /// commits, the Agent's own row still names that provider.
    async fn context_of(
        &self,
        binding: AgentInteractionBindingV1,
        target_workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<ClaudeRuntimeContext, ClaudeStructuredRuntimeErrorV1> {
        binding
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        if binding.schema_version != AGENT_TIMELINE_SCHEMA_VERSION_V1 {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
        }
        let agent = self
            .store
            .agent(&binding.agent_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        if agent.agent_id != binding.agent_id {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
        }
        let workspace = self
            .store
            .workspace(&agent.workspace_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        let workspace = target_workspace.unwrap_or(&workspace);
        workspace
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        let cwd = PathBuf::from(&workspace.root_path);
        if !cwd.is_absolute() {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
        }
        Ok(ClaudeRuntimeContext {
            binding,
            workspace_id: workspace.workspace_id.as_str().to_owned(),
            cwd,
        })
    }

    /// The context a replacement of `source` starts from, whose Chat may still
    /// be another provider's.
    async fn replacement_context(
        &self,
        source: &AgentInteractionBindingV1,
    ) -> Result<ClaudeRuntimeContext, ClaudeStructuredRuntimeErrorV1> {
        let current = self
            .conversation_service
            .binding(&source.interaction_session_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        let mut context = self.context_of(current, None).await?;
        context.cwd = exact_directory(&context.cwd)?;
        Ok(context)
    }

    async fn prepare_launch(
        &self,
        binding: AgentInteractionBindingV1,
        workspace_id: &str,
        cwd: &Path,
        waking: bool,
    ) -> Result<(AgentInteractionBindingV1, PreparedClaudeRuntime), ClaudeStructuredRuntimeErrorV1>
    {
        let Some(prepared) = self.read_runtime(&binding, workspace_id, cwd)? else {
            let prepared = self.create_runtime(&binding, workspace_id, cwd, None)?;
            return Ok((binding, prepared));
        };
        let mut prepared = prepared;
        let resuming_stop_cleanup =
            prepared.journal.state() == ClaudeRuntimeLaunchStateV1::StopCleanupPending;
        let resuming_retired_direct_stop = prepared.journal.state()
            == ClaudeRuntimeLaunchStateV1::QueryRetired
            && prepared
                .journal
                .retirement_authority()
                .is_some_and(|authority| authority.allowed_target.is_none());
        if resuming_retired_direct_stop {
            self.begin_prepared_stop_cleanup(workspace_id, &mut prepared)
                .await?;
        }
        if resuming_stop_cleanup
            || prepared.journal.state() == ClaudeRuntimeLaunchStateV1::Stopped
            || resuming_retired_direct_stop
        {
            self.complete_stop_cleanup(
                cwd,
                &prepared.files.runtime_directory,
                &mut prepared.journal,
            )
            .await?;
            if resuming_stop_cleanup || resuming_retired_direct_stop {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeLaunchRequired);
            }
        }
        if matches!(
            prepared.journal.state(),
            ClaudeRuntimeLaunchStateV1::FailureCleanupPending | ClaudeRuntimeLaunchStateV1::Failed
        ) {
            prepared
                .journal
                .failure()
                .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?;
            if prepared.journal.state() == ClaudeRuntimeLaunchStateV1::FailureCleanupPending {
                self.complete_failed_runtime_cleanup(cwd, &mut prepared)
                    .await?;
            }
            return self
                .replace_runtime(binding, workspace_id, cwd, prepared)
                .await;
        }
        if prepared.journal.state() == ClaudeRuntimeLaunchStateV1::Prepared
            && prepared.capability.is_none()
        {
            self.start_prepared_relay(&binding, workspace_id, cwd, &mut prepared, waking)
                .await?;
        }
        let cursor = self
            .conversation_service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        let adoptable = match prepared.journal.state() {
            ClaudeRuntimeLaunchStateV1::Prepared => {
                cursor.committed_through_sequence == 0 && prepared.capability.is_some()
            }
            // On Windows a relay that ended meanwhile left its pipe's name to
            // anyone, so the launch starts again under a new name.
            ClaudeRuntimeLaunchStateV1::RelayReady => {
                !cfg!(windows) && prepared.capability.is_some()
            }
            ClaudeRuntimeLaunchStateV1::Attached => self.attached_relay_is_live(&prepared).await?,
            ClaudeRuntimeLaunchStateV1::QueryRetired
            | ClaudeRuntimeLaunchStateV1::StopCleanupPending
            | ClaudeRuntimeLaunchStateV1::FailureCleanupPending
            | ClaudeRuntimeLaunchStateV1::Failed
            | ClaudeRuntimeLaunchStateV1::Stopped => false,
        };
        if adoptable {
            return Ok((binding, prepared));
        }
        if self.is_active_transition_source(&binding).await? {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        self.replace_runtime(binding, workspace_id, cwd, prepared)
            .await
    }

    /// Whether an Attached journal's relay can still be reattached. A relay
    /// its host has not connected to yet holds its endpoint and capability.
    /// A claimed relay has removed both and lives as long as the Query its
    /// SDK Host runs; the Host keeps that Query running after the control
    /// plane that bound it exits, so only the Host's listing shows whether
    /// it still runs. A relay whose Hmux processes are gone runs nothing,
    /// whatever the Host still lists; a Host that cannot be asked proves
    /// nothing.
    async fn attached_relay_is_live(
        &self,
        prepared: &PreparedClaudeRuntime,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        if prepared.relay_is_unclaimed() {
            return Ok(true);
        }
        self.attached_query_is_live(&prepared.journal).await
    }

    /// Whether `binding`'s exact query still runs. The host may have kept it
    /// alive after the last backend disconnected. An unfinished launch, stop
    /// or cleanup proves nothing.
    pub(crate) async fn source_driver(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<SourceDriver, ClaudeStructuredRuntimeErrorV1> {
        let files = runtime_files(&self.configuration, binding)?;
        if !runtime_directory_exists(&files.runtime_directory)? {
            return Ok(SourceDriver::Unknown);
        }
        let journal = read_journal(&files.runtime_directory)?;
        if journal.query_identity() != runtime_query_identity(&self.configuration, binding)? {
            return Ok(SourceDriver::Unknown);
        }
        Ok(match journal.state() {
            ClaudeRuntimeLaunchStateV1::Stopped => SourceDriver::Ended,
            ClaudeRuntimeLaunchStateV1::Attached => {
                if self.attached_query_is_live(&journal).await? {
                    SourceDriver::Running
                } else if relay_waits(&files.endpoint, &journal) {
                    // No host has connected to this relay yet.
                    SourceDriver::Unknown
                } else {
                    SourceDriver::Ended
                }
            }
            ClaudeRuntimeLaunchStateV1::Prepared
            | ClaudeRuntimeLaunchStateV1::RelayReady
            | ClaudeRuntimeLaunchStateV1::QueryRetired
            | ClaudeRuntimeLaunchStateV1::StopCleanupPending
            | ClaudeRuntimeLaunchStateV1::FailureCleanupPending
            | ClaudeRuntimeLaunchStateV1::Failed => SourceDriver::Unknown,
        })
    }

    async fn attached_query_is_live(
        &self,
        journal: &ClaudeRuntimeLaunchJournalV1,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        let descriptor = journal
            .descriptor()
            .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?;
        // A failed probe proves no absence; the Host still decides.
        if relay_generation_is_absent(descriptor).unwrap_or(false) {
            return Ok(false);
        }
        self.host
            .hosts_live_query(&journal.query_identity())
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::HostAttachUncertain)
    }

    /// The Claude Chats whose Query an earlier build's host still runs, with
    /// that build's host code (#2553). `None` once no such host is left.
    pub(crate) async fn conversations_on_older_hosts(
        &self,
    ) -> Result<Option<Vec<AgentInteractionBindingV1>>, ClaudeStructuredRuntimeErrorV1> {
        const PAGE: usize = 128;
        let Some(older) = self
            .host
            .queries_on_predecessors()
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::HostAttachUncertain)?
        else {
            return Ok(None);
        };
        if older.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut found = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .agent_interactions(after.as_ref(), PAGE)
                .await
                .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
            found.extend(
                page.iter()
                    .filter(|binding| {
                        binding.provider_id.as_str() == "claude"
                            && runtime_query_identity_for_binding(binding)
                                .is_ok_and(|identity| older.contains(&identity))
                    })
                    .cloned(),
            );
            if page.len() < PAGE {
                return Ok(Some(found));
            }
            after = page
                .last()
                .map(|binding| binding.interaction_session_id.clone());
        }
    }

    /// Marks the Query of `binding` as moving to this build's host, or no
    /// longer: its end then writes no row (#2553).
    pub(crate) fn mark_moving(&self, binding: &AgentInteractionBindingV1, moving: bool) {
        let moves = self.host.moves();
        if moving {
            moves.begin(&binding.runtime.runtime_generation);
        } else {
            moves.end(&binding.runtime.runtime_generation);
        }
    }

    async fn is_active_transition_source(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        let transition = self
            .store
            .active_agent_runtime_transition(&binding.agent_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        Ok(transition
            .is_some_and(|transition| transition_owns_structured_source(&transition, binding)))
    }

    async fn replace_runtime(
        &self,
        binding: AgentInteractionBindingV1,
        workspace_id: &str,
        cwd: &Path,
        mut source: PreparedClaudeRuntime,
    ) -> Result<(AgentInteractionBindingV1, PreparedClaudeRuntime), ClaudeStructuredRuntimeErrorV1>
    {
        let target_runtime = replacement_runtime(
            &binding.interaction_session_id,
            &binding.runtime,
            &self.configuration.backend_generation,
        );
        let replaced_at_ms = now_ms()?;
        let target_revision = binding
            .binding_revision
            .checked_add(1)
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        let mut expected = binding.clone();
        expected.runtime = target_runtime.clone();
        expected.binding_revision = target_revision;
        expected.updated_at_ms = replaced_at_ms;
        let target_identity = runtime_query_identity(&self.configuration, &expected)?;
        if matches!(
            source.journal.state(),
            ClaudeRuntimeLaunchStateV1::Attached | ClaudeRuntimeLaunchStateV1::QueryRetired
        ) {
            let source_identity = source.journal.query_identity();
            self.retire_query_before_stop(
                &binding,
                &source_identity,
                &source.files.runtime_directory,
                &mut source.journal,
                false,
                Some(&target_identity),
            )
            .await?;
            if source
                .journal
                .retirement_authority()
                .and_then(|authority| authority.allowed_target.as_ref())
                != Some(&target_identity)
            {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
        }
        // A failed source stays on record as failed: only then may the
        // retirement of the runtime it replaced move on to the next target.
        let failed = source.journal.state() == ClaudeRuntimeLaunchStateV1::Failed;
        let handed_on = if failed {
            self.failed_target_replacement_source(&binding, &mut source)
                .await?
        } else {
            if source.journal.state() != ClaudeRuntimeLaunchStateV1::Stopped
                && let Some(descriptor) = source.journal.descriptor()
            {
                stop_exact_or_confirm_absent(
                    &self.configuration,
                    cwd,
                    descriptor,
                    "claude-chat-recovery-stop",
                )
                .await?;
            }
            self.release_and_consume_predecessor(&mut source).await?;
            source.journal.stopped();
            write_journal(&source.files.runtime_directory, &source.journal)?;
            None
        };
        let target = match self.read_runtime(&expected, workspace_id, cwd)? {
            Some(target) => {
                let predecessor = target.journal.provider_predecessor();
                let accepted = if failed {
                    predecessor == handed_on.as_ref()
                } else {
                    source
                        .journal
                        .accepts_existing_target_predecessor(&target_identity, predecessor)
                };
                if !accepted || target.journal.state() != ClaudeRuntimeLaunchStateV1::Prepared {
                    return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
                }
                target
            }
            None => {
                let predecessor = if failed {
                    handed_on
                } else {
                    source.journal.provider_predecessor_for_new_target()?
                };
                self.create_runtime(&expected, workspace_id, cwd, predecessor)?
            }
        };
        let replacement = AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            expected_binding_revision: binding.binding_revision,
            source: binding.runtime.clone(),
            source_execution_profile: binding.execution_profile.clone(),
            target: target_runtime,
            target_execution_profile: binding.execution_profile.clone(),
            provider_conversation_ref: binding.provider_conversation_ref.clone(),
            replaced_at_ms,
            target_provider_id: None,
        };
        let replaced = self
            .conversation_service
            .replace_runtime(&replacement)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        if !expected.same_runtime_authority(&replaced)
            || expected.binding_revision != replaced.binding_revision
            || expected.provider_conversation_ref != replaced.provider_conversation_ref
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        Ok((replaced, target))
    }

    async fn start_prepared_relay(
        &self,
        binding: &AgentInteractionBindingV1,
        workspace_id: &str,
        cwd: &Path,
        prepared: &mut PreparedClaudeRuntime,
        waking: bool,
    ) -> Result<SessionDescriptor, ClaudeStructuredRuntimeErrorV1> {
        match create_managed_relay(
            &self.configuration,
            binding,
            workspace_id,
            cwd,
            &prepared.files,
            &prepared.journal,
            waking,
        )
        .await?
        {
            ManagedRelayCreateOutcome::Created {
                spawned_host,
                descriptor,
                identity,
            } => {
                let descriptor = *descriptor;
                let mut relay_ready = prepared.journal.clone();
                relay_ready.relay_ready_with_managed_identity(descriptor.clone(), identity);
                if write_journal(&prepared.files.runtime_directory, &relay_ready).is_err() {
                    // The Hmux successor edge is already immutable. Preserve
                    // that exact target so replaying the source advance can
                    // return it and retry this journal checkpoint.
                    return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
                }
                prepared.spawned_host = spawned_host;
                prepared.journal = relay_ready;
                Ok(descriptor)
            }
            ManagedRelayCreateOutcome::Rejected => {
                self.record_managed_create_failure(
                    cwd,
                    prepared,
                    ClaudeStructuredRecordedFailureV1::ManagedCreateRejected,
                )
                .await?;
                Err(ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired)
            }
            ManagedRelayCreateOutcome::RecoveryPending => {
                Err(ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryPending)
            }
        }
    }

    async fn record_managed_create_failure(
        &self,
        cwd: &Path,
        source: &mut PreparedClaudeRuntime,
        failure: ClaudeStructuredRecordedFailureV1,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        self.publish_failure(source, failure)?;
        self.complete_failed_runtime_cleanup(cwd, source).await?;
        Ok(())
    }

    fn publish_failure(
        &self,
        prepared: &mut PreparedClaudeRuntime,
        failure: ClaudeStructuredRecordedFailureV1,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        // The pending state is published before cleanup so a restart can only
        // reconcile this exact generation; it cannot create or attach again.
        prepared.journal.failure_cleanup_pending(failure);
        write_journal(&prepared.files.runtime_directory, &prepared.journal)
    }

    async fn complete_failed_runtime_cleanup(
        &self,
        cwd: &Path,
        prepared: &mut PreparedClaudeRuntime,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        self.release_failed_target_predecessor(prepared).await?;
        if let Some(descriptor) = prepared.journal.descriptor() {
            // Hmux refuses a stop for a session it no longer knows; without the
            // absence proof every later open would repeat that refusal.
            stop_exact_or_confirm_absent(
                &self.configuration,
                cwd,
                descriptor,
                "claude-chat-failed-runtime-stop",
            )
            .await?;
        }
        prepared.journal.failure_cleanup_completed();
        write_journal(&prepared.files.runtime_directory, &prepared.journal)
    }

    async fn complete_stop_cleanup(
        &self,
        cwd: &Path,
        runtime_directory: &Path,
        journal: &mut ClaudeRuntimeLaunchJournalV1,
    ) -> Result<StructuredStop, ClaudeStructuredRuntimeErrorV1> {
        let mut outcome = ManagedStopOutcome::AlreadyExited;
        match journal.state() {
            ClaudeRuntimeLaunchStateV1::StopCleanupPending => {
                if let Some(descriptor) = journal.descriptor().cloned() {
                    outcome = stop_exact_or_confirm_absent(
                        &self.configuration,
                        cwd,
                        &descriptor,
                        "claude-chat-stop",
                    )
                    .await?;
                }
            }
            // Older builds could publish Stopped before releasing predecessor
            // authority. Repair that terminal journal without repeating stop.
            ClaudeRuntimeLaunchStateV1::Stopped => {}
            _ => return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict),
        }
        if journal
            .retirement_authority()
            .is_some_and(|authority| authority.allowed_target.is_none())
        {
            self.release_terminal_authority(runtime_directory, journal)
                .await?;
        }
        if journal.provider_predecessor().is_some() {
            self.release_terminal_predecessor(journal).await?;
            journal.consume_provider_predecessor();
        }
        let stopped = StructuredStop::new(outcome, journal.descriptor());
        journal.stopped();
        write_journal(runtime_directory, journal)?;
        Ok(stopped)
    }

    async fn begin_prepared_stop_cleanup(
        &self,
        workspace_id: &str,
        prepared: &mut PreparedClaudeRuntime,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        if matches!(
            prepared.journal.state(),
            ClaudeRuntimeLaunchStateV1::StopCleanupPending | ClaudeRuntimeLaunchStateV1::Stopped
        ) {
            return Ok(());
        }
        let (descriptor, managed_create_identity) = match prepared.journal.state() {
            ClaudeRuntimeLaunchStateV1::Prepared => {
                match resolve_managed_relay_for_stop(
                    &self.configuration,
                    workspace_id,
                    &prepared.files,
                    &prepared.journal,
                )
                .await
                {
                    ManagedRelayIdentityOutcome::Existing {
                        descriptor,
                        identity,
                    } => (Some(*descriptor), Some(identity)),
                    ManagedRelayIdentityOutcome::NotFound
                    | ManagedRelayIdentityOutcome::Terminal => (None, None),
                    ManagedRelayIdentityOutcome::RecoveryPending => {
                        return Err(ClaudeStructuredRuntimeErrorV1::StopFailed);
                    }
                }
            }
            ClaudeRuntimeLaunchStateV1::RelayReady
            | ClaudeRuntimeLaunchStateV1::Attached
            | ClaudeRuntimeLaunchStateV1::QueryRetired => (
                Some(
                    prepared
                        .journal
                        .descriptor()
                        .cloned()
                        .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?,
                ),
                None,
            ),
            ClaudeRuntimeLaunchStateV1::FailureCleanupPending
            | ClaudeRuntimeLaunchStateV1::Failed => (prepared.journal.descriptor().cloned(), None),
            ClaudeRuntimeLaunchStateV1::StopCleanupPending
            | ClaudeRuntimeLaunchStateV1::Stopped => unreachable!("terminal state returned above"),
        };
        if let Some(identity) = managed_create_identity {
            prepared.journal.stop_cleanup_pending_with_managed_identity(
                descriptor.ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?,
                identity,
            );
        } else {
            prepared.journal.stop_cleanup_pending(descriptor);
        }
        write_journal(&prepared.files.runtime_directory, &prepared.journal)
    }

    fn read_runtime(
        &self,
        binding: &AgentInteractionBindingV1,
        workspace_id: &str,
        cwd: &Path,
    ) -> Result<Option<PreparedClaudeRuntime>, ClaudeStructuredRuntimeErrorV1> {
        let files = runtime_files(&self.configuration, binding)?;
        if !runtime_directory_exists(&files.runtime_directory)? {
            return Ok(None);
        }
        let journal = read_journal(&files.runtime_directory)?;
        if !journal.matches(
            binding,
            workspace_id,
            cwd,
            &files.relay_id,
            &files.relay_session_id,
            &files.create_idempotency_key,
        ) {
            return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
        }
        let capability = read_owner_capability(&files.capability_file)?;
        Ok(Some(PreparedClaudeRuntime {
            spawned_host: None,
            capability,
            files,
            journal,
        }))
    }

    fn create_runtime(
        &self,
        binding: &AgentInteractionBindingV1,
        workspace_id: &str,
        cwd: &Path,
        replaces: Option<ClaudeDch1QueryIdentity>,
    ) -> Result<PreparedClaudeRuntime, ClaudeStructuredRuntimeErrorV1> {
        let files = runtime_files(&self.configuration, binding)?;
        let capability = random_capability()?;
        dure_private_files::create_private_directory(&files.runtime_directory)
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        write_owner_file(&files.capability_file, capability.as_bytes())?;
        let journal = ClaudeRuntimeLaunchJournalV1::prepared(
            binding,
            workspace_id,
            cwd,
            &files.relay_id,
            &files.relay_session_id,
            replaces,
        );
        write_journal(&files.runtime_directory, &journal)?;
        Ok(PreparedClaudeRuntime {
            spawned_host: None,
            capability: Some(capability),
            files,
            journal,
        })
    }

    pub fn launch(
        &self,
        request: ClaudeStructuredLaunchRequestV1,
    ) -> ClaudeStructuredRuntimeFuture<'_, ClaudeStructuredLaunchReceiptV1> {
        Box::pin(async move {
            let context = self
                .runtime_context(&request.interaction_session_id)
                .await?
                .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
            let launch_options = self
                .committed_launch_options(&context)
                .await?
                .unwrap_or_default();
            self.launch_context(
                context,
                launch_options,
                LaunchCredential::Found(AccountLookup::Bound),
            )
            .await
            .map_err(|failure| failure.error)
        })
    }

    async fn launch_with_options(
        &self,
        request: ClaudeStructuredLaunchRequestV1,
        launch_options: ClaudeStructuredLaunchOptionsV1,
        lookup: AccountLookup,
    ) -> Result<ClaudeStructuredLaunchReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let context = self
            .runtime_context(&request.interaction_session_id)
            .await?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        if self
            .committed_launch_options(&context)
            .await?
            .is_some_and(|committed| committed != launch_options)
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        self.launch_context(context, launch_options, LaunchCredential::Found(lookup))
            .await
    }

    async fn launch_with_transition_options(
        &self,
        request: ClaudeStructuredLaunchRequestV1,
        launch_options: ClaudeStructuredLaunchOptionsV1,
        environment: BTreeMap<String, String>,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
        waking: bool,
    ) -> Result<ClaudeStructuredLaunchReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let interaction_session_id = request.interaction_session_id.clone();
        let context = self
            .runtime_context_at(&request.interaction_session_id, workspace)
            .await?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        match self
            .launch_context(
                context,
                launch_options,
                LaunchCredential::Prepared {
                    environment,
                    waking,
                },
            )
            .await
        {
            Ok(receipt) => Ok(receipt),
            Err(failure) => {
                let error = failure.error;
                let target_quiescence = if replacement_failure_is_quiescent(error) {
                    self.runtime_context_at(&interaction_session_id, workspace)
                        .await
                        .ok()
                        .flatten()
                        .map_or(StructuredProviderTargetQuiescenceV1::Unknown, |context| {
                            StructuredProviderTargetQuiescenceV1::ExactFailedBinding(Box::new(
                                context.binding,
                            ))
                        })
                } else {
                    StructuredProviderTargetQuiescenceV1::Unknown
                };
                Err(ClaudeStructuredReplacementFailureV1 {
                    error,
                    target_quiescence,
                    // This frame re-decides quiescence, not the cause.
                    detail: failure.detail,
                })
            }
        }
    }

    async fn committed_launch_options(
        &self,
        context: &ClaudeRuntimeContext,
    ) -> Result<Option<ClaudeStructuredLaunchOptionsV1>, ClaudeStructuredRuntimeErrorV1> {
        let Some(selection) = self
            .store
            .agent_runtime_selection(&context.binding.agent_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
        else {
            return Ok(None);
        };
        selection
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if selection.agent_id != context.binding.agent_id
            || selection.provider_id != context.binding.provider_id
            || selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
            || selection.execution_profile != context.binding.execution_profile
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        Ok(Some(ClaudeStructuredLaunchOptionsV1::from_selection(
            &selection,
        )))
    }

    /// A refused credential keeps what it lacked (the account and the failed
    /// check), so the Run receipt says what to fix instead of a bare code.
    async fn prepared_environment(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<BTreeMap<String, String>, ClaudeStructuredReplacementFailureV1> {
        let prepared_profile = self
            .credential_profiles
            .prepare_for_launch_found(provider_id, execution_profile, lookup)
            .await
            .map_err(|failure| ClaudeStructuredReplacementFailureV1 {
                detail: failure.detail,
                ..ClaudeStructuredReplacementFailureV1::from(map_credential_error(failure.error))
            })?;
        Ok(prepared_claude_environment(
            &self.configuration.environment,
            &prepared_profile.environment(),
        )?)
    }

    /// The provider launch-feature settings a Claude Chat Query starts with,
    /// read from the backend's launch defaults at each start or resume so
    /// running conversations keep what they started with (#2159).
    async fn launch_settings(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<serde_json::Map<String, serde_json::Value>, ClaudeStructuredRuntimeErrorV1> {
        let defaults = self
            .store
            .provider_launch_defaults()
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        Ok(launching_claude_settings(&defaults, provider_id))
    }

    /// Returns the replacement carrier rather than the bare error: this is the
    /// frame where a host attach failure still knows *why*, and every caller
    /// that does not want the evidence narrows it back with one map_err.
    async fn launch_context(
        &self,
        context: ClaudeRuntimeContext,
        launch_options: ClaudeStructuredLaunchOptionsV1,
        credential: LaunchCredential,
    ) -> Result<ClaudeStructuredLaunchReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let ClaudeRuntimeContext {
            binding,
            workspace_id,
            cwd,
        } = context;
        let slot = {
            let mut slots = self.slots.lock().await;
            Arc::clone(
                slots
                    .entry(binding.interaction_session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(None))),
            )
        };
        let mut active = slot.lock().await;
        if let Some(existing) = active.as_ref() {
            if !existing.binding.same_runtime_authority(&binding)
                || existing.cwd != cwd
                || existing.launch_options != launch_options
            {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
            }
            if self
                .host
                .attachment_is_live(&existing.query_identity, &existing.host_identity)
                .await
                .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            {
                return Ok(existing.receipt.clone());
            }
            *active = None;
        }

        // Credential resolution depends only on the exact persisted binding.
        // Keep it before runtime-directory or relay creation so a stale account
        // generation cannot leave a provider process for repair to discover.
        let (environment, waking) = match credential {
            LaunchCredential::Prepared {
                environment,
                waking,
            } => (environment, waking),
            LaunchCredential::Found(lookup) => (
                self.prepared_environment(&binding.provider_id, &binding.execution_profile, lookup)
                    .await?,
                false,
            ),
        };
        let launch_settings = self.launch_settings(&binding.provider_id).await?;

        let (binding, mut prepared) = self
            .prepare_launch(binding, &workspace_id, &cwd, waking)
            .await?;
        let descriptor = match prepared.journal.state() {
            ClaudeRuntimeLaunchStateV1::Prepared => {
                self.start_prepared_relay(&binding, &workspace_id, &cwd, &mut prepared, waking)
                    .await?
            }
            ClaudeRuntimeLaunchStateV1::RelayReady => prepared
                .journal
                .descriptor()
                .cloned()
                .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?,
            ClaudeRuntimeLaunchStateV1::Attached => prepared
                .journal
                .descriptor()
                .cloned()
                .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?,
            ClaudeRuntimeLaunchStateV1::QueryRetired
            | ClaudeRuntimeLaunchStateV1::StopCleanupPending
            | ClaudeRuntimeLaunchStateV1::FailureCleanupPending
            | ClaudeRuntimeLaunchStateV1::Failed
            | ClaudeRuntimeLaunchStateV1::Stopped => {
                return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed.into());
            }
        };
        // An Attached relay was proven live by prepare_launch; once claimed it
        // has no endpoint left to wait for.
        let reattaching = prepared.journal.state() == ClaudeRuntimeLaunchStateV1::Attached;
        if !reattaching && wait_for_relay(&prepared.files.endpoint).await.is_err() {
            self.publish_failure(
                &mut prepared,
                ClaudeStructuredRecordedFailureV1::RelayReadiness,
            )?;
            self.complete_failed_runtime_cleanup(&cwd, &mut prepared)
                .await?;
            return Err(ClaudeStructuredRuntimeErrorV1::RelayReadinessFailed.into());
        }
        let process = prepared.process_binding();
        if process.is_none() && !reattaching {
            return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed.into());
        }

        let replacement_authority = if reattaching {
            None
        } else {
            self.replacement_authority_for_target(&binding, &prepared.journal)
                .await?
        };

        let conversation_observer = self.relay_conversation_observer(&descriptor);
        let attachment = self
            .host
            .attach(ClaudeConversationAttachmentV1 {
                binding: binding.clone(),
                cwd: cwd.clone(),
                environment,
                launch_settings,
                permission_mode: launch_options.permission_mode.clone(),
                model: launch_options.model.clone(),
                effort: launch_options.effort.clone(),
                process,
                relay_id: prepared.files.relay_id.clone(),
                replacement_authority,
                conversation_observer: Some(Arc::clone(&conversation_observer)),
            })
            .await;
        let attachment = match attachment {
            Ok(attachment) => attachment,
            Err(error) => {
                self.record_host_attach_failure(&cwd, &mut prepared, &error)
                    .await?;
                let failure = if error.is_without_room() {
                    ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom
                } else if error.is_program_changed() {
                    ClaudeStructuredRuntimeErrorV1::RuntimeChanged
                } else {
                    ClaudeStructuredRuntimeErrorV1::HostAttachFailed
                };
                return Err(ClaudeStructuredReplacementFailureV1 {
                    detail: error.detail().map(str::to_owned),
                    ..failure.into()
                });
            }
        };
        let query_identity = attachment.identity;
        let binding = attachment.binding;
        if reattaching {
            tell_reattached_relay(conversation_observer.as_ref(), &binding);
        }
        let receipt = ClaudeStructuredLaunchReceiptV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime_generation: query_identity.runtime_generation.clone(),
            query_epoch: query_identity.query_epoch.clone(),
        };
        prepared.journal.attached(attachment.host_process_id);
        if write_journal(&prepared.files.runtime_directory, &prepared.journal).is_err() {
            let _ = self.host.retire(&binding, &query_identity, None).await;
            let _ = stop_exact(
                &self.configuration,
                &cwd,
                &descriptor,
                "claude-chat-attach-journal-failure-stop",
            )
            .await;
            return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed.into());
        }
        self.finalize_replacement_authority(&binding, &mut prepared)
            .await?;
        self.launch_failures.ready(&binding.interaction_session_id);
        self.started_hosts
            .chat_started(&binding, &descriptor, prepared.spawned_host);
        *active = Some(ActiveClaudeRuntime {
            binding,
            cwd,
            relay: descriptor,
            launch_options,
            host_identity: attachment.host_identity,
            query_identity,
            receipt: receipt.clone(),
        });
        Ok(receipt)
    }

    /// Reattaches the new control-plane generation to the selected Claude
    /// conversation. A live relay keeps its exact runtime generation; a relay
    /// proven dead is replaced through the same launch journal while preserving
    /// the logical interaction and provider conversation.
    pub fn attach_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> ClaudeStructuredRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            self.attach_existing_with_detail(selection, binding)
                .await
                .map_err(|failure| failure.error)
        })
    }

    /// `attach_existing`, keeping what an unavailable account lacked so the
    /// refusal can say which account to add again.
    pub(crate) async fn attach_existing_with_detail(
        &self,
        selection: &AgentRuntimeSelectionV1,
        binding: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredReplacementFailureV1> {
        self.attach_existing_found(
            selection,
            binding,
            AccountLookup::Bound,
            RecordedFailure::Park,
        )
        .await
    }

    /// `attach_existing`, finding the binding's account as `lookup` does: a
    /// new Agent's first open takes only a registered account.
    async fn attach_existing_found(
        &self,
        selection: &AgentRuntimeSelectionV1,
        binding: &AgentInteractionBindingV1,
        lookup: AccountLookup,
        recorded_failure: RecordedFailure,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredReplacementFailureV1> {
        selection
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: binding.clone(),
        }
        .validate_for_selection(selection)
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
            || selection.provider_id.as_str() != CLAUDE_PROVIDER_ID
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }

        let context = self
            .runtime_context(&binding.interaction_session_id)
            .await?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if !context.binding.same_runtime_authority(binding) {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        let authoritative_binding = context.binding.clone();
        let launch_options = ClaudeStructuredLaunchOptionsV1::from_selection(selection);
        let slot = {
            let mut slots = self.slots.lock().await;
            Arc::clone(
                slots
                    .entry(authoritative_binding.interaction_session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(None))),
            )
        };
        let mut active = slot.lock().await;
        if let Some(existing) = active.as_mut() {
            if !existing
                .binding
                .same_runtime_authority(&authoritative_binding)
                || existing.cwd != context.cwd
                || existing.launch_options != launch_options
            {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
            }
            if self
                .host
                .attachment_is_live(&existing.query_identity, &existing.host_identity)
                .await
                .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            {
                existing.binding = authoritative_binding.clone();
                return Ok(authoritative_binding);
            }
            *active = None;
        }

        let Some(mut prepared) =
            self.read_runtime(&authoritative_binding, &context.workspace_id, &context.cwd)?
        else {
            drop(active);
            return self
                .recover_existing_context(context, launch_options, lookup)
                .await;
        };
        match prepared.journal.state() {
            ClaudeRuntimeLaunchStateV1::StopCleanupPending => {
                self.complete_stop_cleanup(
                    &context.cwd,
                    &prepared.files.runtime_directory,
                    &mut prepared.journal,
                )
                .await?;
                drop(active);
                return self
                    .recover_existing_context(context, launch_options, lookup)
                    .await;
            }
            ClaudeRuntimeLaunchStateV1::FailureCleanupPending
            | ClaudeRuntimeLaunchStateV1::Failed => {
                let failure = prepared
                    .journal
                    .failure()
                    .cloned()
                    .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?;
                if prepared.journal.state() == ClaudeRuntimeLaunchStateV1::FailureCleanupPending {
                    self.complete_failed_runtime_cleanup(&context.cwd, &mut prepared)
                        .await?;
                }
                if recorded_failure == RecordedFailure::Report {
                    return Err(recorded_failure_error(&failure).into());
                }
                if self
                    .launch_failures
                    .held(&authoritative_binding.interaction_session_id)
                {
                    return Err(ClaudeStructuredRuntimeErrorV1::StartsFailed.into());
                }
                if recorded_failure == RecordedFailure::Park {
                    return Err(parked_failure_error(&failure).into());
                }
                drop(active);
                return self
                    .recover_existing_context(context, launch_options, lookup)
                    .await;
            }
            ClaudeRuntimeLaunchStateV1::Attached => {}
            ClaudeRuntimeLaunchStateV1::Prepared
            | ClaudeRuntimeLaunchStateV1::RelayReady
            | ClaudeRuntimeLaunchStateV1::QueryRetired
            | ClaudeRuntimeLaunchStateV1::Stopped => {
                // The durable binding selects this exact journal generation.
                // Its incomplete transaction resumes through the same launch
                // authority; a recorded failure waits for explicit launch.
                drop(active);
                return self
                    .recover_existing_context(context, launch_options, lookup)
                    .await;
            }
        }
        let relay = prepared
            .journal
            .descriptor()
            .cloned()
            .ok_or(ClaudeStructuredRuntimeErrorV1::JournalFailed)?;
        if !self.attached_relay_is_live(&prepared).await? {
            drop(active);
            return self
                .recover_existing_context(context, launch_options, lookup)
                .await;
        }
        let prepared_profile = self
            .credential_profiles
            .prepare_for_launch_found(
                &authoritative_binding.provider_id,
                &authoritative_binding.execution_profile,
                lookup,
            )
            .await
            .map_err(|failure| ClaudeStructuredReplacementFailureV1 {
                detail: failure.detail,
                ..ClaudeStructuredReplacementFailureV1::from(map_credential_error(failure.error))
            })?;
        let environment = prepared_claude_environment(
            &self.configuration.environment,
            &prepared_profile.environment(),
        )?;
        let launch_settings = self
            .launch_settings(&authoritative_binding.provider_id)
            .await?;
        let conversation_observer = self.relay_conversation_observer(&relay);
        let attachment = self
            .host
            .attach(ClaudeConversationAttachmentV1 {
                binding: authoritative_binding.clone(),
                cwd: context.cwd.clone(),
                environment,
                launch_settings,
                permission_mode: launch_options.permission_mode.clone(),
                model: launch_options.model.clone(),
                effort: launch_options.effort.clone(),
                process: prepared.process_binding(),
                relay_id: prepared.files.relay_id.clone(),
                replacement_authority: None,
                conversation_observer: Some(Arc::clone(&conversation_observer)),
            })
            .await;
        let attachment = match attachment {
            Ok(attachment) => attachment,
            Err(error) => {
                self.record_host_attach_failure(&context.cwd, &mut prepared, &error)
                    .await?;
                return Err(ClaudeStructuredRuntimeErrorV1::HostAttachFailed.into());
            }
        };
        let attached_binding = attachment.binding;
        let query_identity = prepared.journal.query_identity();
        if attachment.identity != query_identity
            || !authoritative_binding.same_runtime_authority(&attached_binding)
            || attachment.identity.runtime_generation != attached_binding.runtime.runtime_generation
            || attachment.identity.query_epoch != attached_binding.runtime.provider_epoch
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        tell_reattached_relay(conversation_observer.as_ref(), &attached_binding);
        let receipt = ClaudeStructuredLaunchReceiptV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: attached_binding.interaction_session_id.clone(),
            runtime_generation: attached_binding.runtime.runtime_generation.clone(),
            query_epoch: attached_binding.runtime.provider_epoch.clone(),
        };
        self.finalize_replacement_authority(&attached_binding, &mut prepared)
            .await?;
        *active = Some(ActiveClaudeRuntime {
            binding: attached_binding.clone(),
            cwd: context.cwd,
            relay,
            launch_options,
            host_identity: attachment.host_identity,
            query_identity,
            receipt,
        });
        Ok(attached_binding)
    }

    /// What tells the relay's Hmux session which Claude session it runs, so
    /// Hmux files the relay's exit under the provider's runtime (#1091). The
    /// relay starts before Claude names a new conversation; its timeline
    /// records the name with Claude's first turn.
    fn relay_conversation_observer(
        &self,
        relay: &SessionDescriptor,
    ) -> Arc<dyn ProviderConversationObserver> {
        // Like a stop, the report never runs in the project's directory,
        // which may be gone. The observer reports each conversation once, off
        // its caller's task, so nothing waits while a late Host gets its time.
        let reporter = ManagedAgentStateReporter::new(
            &self.configuration.hmux_runtime,
            &self.configuration.state_root,
            ReportWait::Patient,
        )
        .with_discovery_root(&self.configuration.discovery_root);
        Arc::new(ManagedSessionConversationReporter::new(
            reporter,
            relay.clone(),
        ))
    }

    async fn recover_existing_context(
        &self,
        context: ClaudeRuntimeContext,
        launch_options: ClaudeStructuredLaunchOptionsV1,
        lookup: AccountLookup,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredReplacementFailureV1> {
        let receipt = self
            .launch_context(context, launch_options, LaunchCredential::Found(lookup))
            .await?;
        let replacement = self
            .conversation_service
            .binding(&receipt.interaction_session_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        if replacement.runtime.runtime_generation != receipt.runtime_generation
            || replacement.runtime.provider_epoch != receipt.query_epoch
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        Ok(replacement)
    }

    pub fn open(
        &self,
        request: ClaudeStructuredOpenRequestV1,
    ) -> ClaudeStructuredRuntimeFuture<'_, ClaudeStructuredOpenReceiptV1> {
        Box::pin(async move {
            self.open_with_detail(request)
                .await
                .map_err(|failure| failure.error)
        })
    }

    /// `open`, keeping the failing layer's evidence for the spawn receipt.
    pub(crate) async fn open_with_detail(
        &self,
        request: ClaudeStructuredOpenRequestV1,
    ) -> Result<ClaudeStructuredOpenReceiptV1, ClaudeStructuredReplacementFailureV1> {
        self.open_with_native_replacement(request, None, None).await
    }

    pub(crate) async fn open_replacement(
        &self,
        request: ClaudeStructuredOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
    ) -> Result<ClaudeStructuredOpenReceiptV1, ClaudeStructuredReplacementFailureV1> {
        self.open_replacement_at(request, transition, provider_state_environment, None)
            .await
    }

    async fn open_replacement_at(
        &self,
        mut request: ClaudeStructuredOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<ClaudeStructuredOpenReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let dispatch = replacement_dispatch(transition, &request)?;
        let environment = prepared_claude_environment(
            &self.configuration.environment,
            &provider_state_environment,
        )?;
        let failed_target = self.failed_target_binding(transition)?;
        request.provider_conversation_ref = replacement_provider_conversation_ref(
            request.provider_conversation_ref.as_deref(),
            failed_target.as_ref(),
        );
        match dispatch {
            ReplacementDispatch::NativeSource(binding) => {
                if workspace.is_some() {
                    return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
                }
                self.open_with_native_replacement(
                    request,
                    Some((binding, transition)),
                    Some(environment),
                )
                .await
            }
            ReplacementDispatch::StructuredSource => {
                self.open_with_structured_replacement(request, transition, environment, workspace)
                    .await
            }
        }
    }

    async fn open_with_structured_replacement(
        &self,
        request: ClaudeStructuredOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        environment: BTreeMap<String, String>,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<ClaudeStructuredOpenReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let binding = self
            .prepare_structured_replacement(&request, transition, workspace)
            .await?;
        let launch = self
            .launch_with_transition_options(
                ClaudeStructuredLaunchRequestV1 {
                    interaction_session_id: binding.interaction_session_id.clone(),
                },
                ClaudeStructuredLaunchOptionsV1::from_open(&request),
                environment,
                workspace,
                transition.is_requested_chat_wake(),
            )
            .await?;
        let binding = self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        if binding.execution_profile != request.execution_profile
            || request
                .provider_conversation_ref
                .as_ref()
                .is_some_and(|expected| {
                    binding.provider_conversation_ref.as_ref() != Some(expected)
                })
            || binding.runtime.runtime_generation != launch.runtime_generation
            || binding.runtime.provider_epoch != launch.query_epoch
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        Ok(ClaudeStructuredOpenReceiptV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding,
            launch,
        })
    }

    async fn prepare_structured_replacement(
        &self,
        request: &ClaudeStructuredOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
        let source_binding = structured_transition_source_binding(transition)?;
        request
            .execution_profile
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        let context = self.replacement_context(source_binding).await?;
        if source_binding.agent_id != request.agent_id
            || source_binding.provider_id != transition.intent.source.provider_id
            || source_binding.provider_conversation_ref.as_deref()
                != transition.intent.provider_conversation_ref.as_option()
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let target_context = workspace
            .map(|workspace| context.at_workspace(workspace))
            .transpose()?
            .unwrap_or_else(|| context.clone());
        let failed_context = transition
            .replacement_workspace
            .as_ref()
            .map(|workspace| context.at_recorded_workspace(workspace))
            .transpose()?
            .unwrap_or_else(|| context.clone());
        let failed_binding = self.failed_target_binding(transition)?;
        let stopped_binding = transition
            .left_with_another_provider()
            .unwrap_or(source_binding);
        let binding = if let Some(failed_binding) = failed_binding.as_ref() {
            self.replace_earlier_start(
                &failed_context,
                failed_binding,
                request,
                transition_target_effect_operation_id(transition),
                &target_context,
            )
            .await?
        } else {
            self.replace_stopped_target(
                &context,
                stopped_binding,
                request,
                transition_target_effect_operation_id(transition),
                &target_context,
            )
            .await?
        };
        let replacement_source = failed_binding.as_ref().unwrap_or(stopped_binding);
        let matches_authorized_target = {
            let target_revision = replacement_source
                .binding_revision
                .checked_add(1)
                .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
            let target_runtime = replacement_runtime_for_operation(
                &replacement_source.interaction_session_id,
                &replacement_source.runtime,
                transition_target_effect_operation_id(transition),
            );
            is_exact_replacement_target(
                &binding,
                replacement_source,
                request,
                &target_runtime,
                target_revision,
            )
        };
        if !matches_authorized_target {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        Ok(binding)
    }

    pub(crate) async fn stop_replacement_source(
        &self,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        let binding = structured_replacement_source_binding(transition)?;
        let current = self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if current != *binding {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        // A Chat on another provider (#2857) takes no Query here: the
        // source retires as it does for a Terminal target.
        let allowed_target = if transition.intent.target_interaction_profile
            == AgentInteractionProfileV1::StructuredProtocol
            && !transition.intent.moves_provider()
        {
            let mut target = binding.clone();
            target.runtime = replacement_runtime_for_operation(
                &binding.interaction_session_id,
                &binding.runtime,
                &transition.intent.operation_id,
            );
            Some(runtime_query_identity(&self.configuration, &target)?)
        } else {
            None
        };
        self.stop_runtime(
            &binding.interaction_session_id,
            &binding.runtime.runtime_generation,
            Some(binding),
            transition.intent.source_stop_policy.requires_idle(),
            allowed_target,
        )
        .await?;
        Ok(())
    }

    /// Where this manager keeps the runtime of `binding`'s conversation, once
    /// it launched or attached one.
    async fn slot(&self, binding: &AgentInteractionBindingV1) -> Option<ClaudeRuntimeSlot> {
        self.slots
            .lock()
            .await
            .get(&binding.interaction_session_id)
            .cloned()
    }

    pub(crate) async fn live_generation(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<Generation> {
        let slot = self.slot(binding).await?;
        let active = slot.try_lock().ok()?;
        let runtime = active.as_ref()?;
        if !runtime.binding.same_runtime_authority(binding)
            || !self
                .host
                .attachment_is_live(&runtime.query_identity, &runtime.host_identity)
                .await
                .ok()?
        {
            return None;
        }
        Some(Generation::from_descriptor(&runtime.relay))
    }

    /// The binding of this manager's live runtime whose relay runs in this
    /// exact Hmux Session generation. A slot that is busy launching or
    /// stopping cannot say, so it does not count.
    pub(crate) async fn hosted_binding(
        &self,
        session: &WorkflowSessionGenerationV1,
    ) -> Option<AgentInteractionBindingV1> {
        let slots: Vec<ClaudeRuntimeSlot> = self.slots.lock().await.values().cloned().collect();
        slots.iter().find_map(|slot| {
            let active = slot.try_lock().ok()?;
            let runtime = active.as_ref()?;
            runs_session_generation(&runtime.relay, session).then(|| runtime.binding.clone())
        })
    }

    /// The Session ID the launch journal of `binding`'s exact runtime gives
    /// its relay, whether or not this manager has attached that runtime.
    pub(crate) fn recorded_relay_session(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<String> {
        let files = runtime_files(&self.configuration, binding).ok()?;
        if !runtime_directory_exists(&files.runtime_directory).ok()? {
            return None;
        }
        read_journal(&files.runtime_directory)
            .ok()?
            .relay_session_of(
                binding,
                &files.relay_session_id,
                &files.create_idempotency_key,
            )
            .map(str::to_owned)
    }

    /// Whether the live runtime this manager holds for `binding` takes a pick
    /// of its model and effort without a restart (#3902).
    pub async fn takes_turn_settings(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        let Some(slot) = self.slot(binding).await else {
            return Ok(false);
        };
        // Its host is asked with the slot free: a launch or stop of this
        // runtime does not wait for the answer.
        let query_identity = {
            let active = slot.lock().await;
            let Some(runtime) = active
                .as_ref()
                .filter(|runtime| runtime.binding.same_runtime_authority(binding))
            else {
                return Ok(false);
            };
            runtime.query_identity.clone()
        };
        Ok(self.host.takes_turn_settings(&query_identity).await)
    }

    /// Has the live runtime this manager holds for `binding` run `model` and
    /// `effort` from Claude's next call to its model. The selection that
    /// names them is committed by now, so the runtime is held as the one that
    /// selection launches whatever its Query answers: a later launch or attach
    /// finds it instead of a conflict, and its host tells a session that did
    /// not take them again when its next turn starts. `false` when no such
    /// runtime is held or its Query did not take them.
    pub async fn take_turn_settings(
        &self,
        binding: &AgentInteractionBindingV1,
        model: &Option<AgentSpawnModelSelectionV1>,
        effort: &Option<AgentSpawnEffortSelectionV1>,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        let Some(slot) = self.slot(binding).await else {
            return Ok(false);
        };
        let query_identity = {
            let mut active = slot.lock().await;
            let Some(runtime) = active
                .as_mut()
                .filter(|runtime| runtime.binding.same_runtime_authority(binding))
            else {
                return Ok(false);
            };
            runtime.launch_options.model = model.clone();
            runtime.launch_options.effort = effort.clone();
            runtime.query_identity.clone()
        };
        Ok(self
            .host
            .take_turn_settings(&query_identity, model, effort)
            .await)
    }

    /// What the connected SDK host reports this exact source's Query doing.
    /// Advisory before admission: the idle-only retirement rechecks it.
    pub(crate) async fn source_activity(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Option<AgentActivityEvidence>, ClaudeStructuredRuntimeErrorV1> {
        let identity = runtime_query_identity(&self.configuration, binding)?;
        self.host
            .query_activity(&identity)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)
    }

    pub(crate) async fn retire_replacement_source(
        &self,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<AgentRuntimeReplacementAuthorityV1, ClaudeStructuredRuntimeErrorV1> {
        transition
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        let Some(authority) = transition.replacement_authority.as_ref() else {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        };
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: failed } = &authority.0
        else {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        };
        if failed.provider_id.as_str() != CLAUDE_PROVIDER_ID {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let context = match transition.replacement_workspace.as_ref() {
            Some(workspace) => {
                self.runtime_context_recorded(&failed.interaction_session_id, Some(workspace))
                    .await?
            }
            None => self.runtime_context(&failed.interaction_session_id).await?,
        }
        .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if self.stop_unsettled_start(&context, failed).await? {
            // Another start than this one may run by now.
            if !context.binding.same_runtime_authority(failed) {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
            return Ok(authority.clone());
        }
        let request = ClaudeStructuredOpenRequestV1 {
            agent_id: failed.agent_id.clone(),
            execution_profile: transition.intent.target_execution_profile.clone(),
            provider_conversation_ref: failed.provider_conversation_ref.clone(),
            permission_mode: transition.intent.effective_permission_mode(),
            model: None,
            effort: None,
        };
        let replacement = self
            .replace_failed_target(
                &context,
                failed,
                &request,
                &transition.intent.operation_id,
                ClaudeFailedTargetDisposition::Stop,
                &context,
            )
            .await?;
        Ok(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: replacement,
            },
        ))
    }

    async fn open_with_native_replacement(
        &self,
        request: ClaudeStructuredOpenRequestV1,
        authorized_native: Option<(SessionBindingRecordV1, &AgentRuntimeTransitionRecordV1)>,
        transition_environment: Option<BTreeMap<String, String>>,
    ) -> Result<ClaudeStructuredOpenReceiptV1, ClaudeStructuredReplacementFailureV1> {
        let transition_authorized = authorized_native.is_some();
        let waking = authorized_native
            .as_ref()
            .is_some_and(|(_, step)| step.is_requested_chat_wake());
        let authorized_native_binding = authorized_native.as_ref().map(|(binding, _)| binding);
        request
            .execution_profile
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        if request
            .provider_conversation_ref
            .as_deref()
            .is_some_and(|reference| !safe_token(reference))
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid.into());
        }
        let agent = self
            .store
            .agent(&request.agent_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
        if agent.provider_id.as_str() != CLAUDE_PROVIDER_ID {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid.into());
        }
        let native_binding = self
            .store
            .session_binding(&request.agent_id)
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        let committed_interaction =
            if let (Some(_), None) = (&native_binding, &authorized_native_binding) {
                let selection = self
                    .store
                    .agent_runtime_selection(&request.agent_id)
                    .await
                    .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
                    .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
                let operation_id = selection
                    .selected_by_operation_id
                    .as_ref()
                    .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
                let transition = self
                    .store
                    .agent_runtime_transition(operation_id)
                    .await
                    .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
                    .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
                Some(
                    committed_structured_interaction(
                        &selection,
                        &transition,
                        &request,
                        &agent.provider_id,
                    )
                    .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?,
                )
            } else {
                None
            };
        match (&native_binding, authorized_native_binding) {
            (None, None) => {}
            (Some(current), Some(expected)) if current == expected => {}
            (Some(_), None) if committed_interaction.is_some() => {}
            _ => {
                // An active Native selection may be replaced only by the exact
                // source-stopped transition. Ordinary reopen accepts a stored
                // Native row only after the committed Structured target proves
                // that row is historical.
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
            }
        }
        let existing_binding = self
            .conversation_service
            .binding_for_agent(&request.agent_id)
            .await
            .map_err(map_conversation_error)?;
        // An Agent whose launch committed keeps a forgotten account. A new
        // one, or a start that failed or was cut off before it committed,
        // takes only a registered account.
        let committed = existing_binding.is_some()
            && self
                .store
                .agent_runtime_selection(&request.agent_id)
                .await
                .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?
                .is_some();
        let lookup = if committed {
            AccountLookup::Bound
        } else {
            AccountLookup::Registered
        };
        let binding = match existing_binding {
            Some(existing) => {
                if let Some((_, transition)) = authorized_native {
                    // Another provider's where the Agent moved here in its
                    // terminal (#2857).
                    let context = self.replacement_context(&existing).await?;
                    // Without one on record, a start of this transition may have
                    // been cut off all the same: a dormant Chat is stopped.
                    let own = existing.provider_id.as_str() == CLAUDE_PROVIDER_ID;
                    let earlier = self
                        .failed_target_binding(transition)?
                        .or_else(|| own.then(|| existing.clone()));
                    if let Some(earlier) = earlier {
                        self.replace_earlier_start(
                            &context,
                            &earlier,
                            &request,
                            transition_target_effect_operation_id(transition),
                            &context,
                        )
                        .await?
                    } else {
                        self.replace_stopped_target(
                            &context,
                            &existing,
                            &request,
                            transition_target_effect_operation_id(transition),
                            &context,
                        )
                        .await?
                    }
                } else {
                    if existing.agent_id != request.agent_id
                        || existing.provider_id.as_str() != CLAUDE_PROVIDER_ID
                        || existing.execution_profile != request.execution_profile
                        || !existing.continues_provider_conversation(
                            request.provider_conversation_ref.as_deref(),
                        )
                    {
                        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
                    }
                    existing
                }
            }
            None => {
                let proposed = open::initial_binding(
                    &agent,
                    &request,
                    &self.configuration.backend_generation,
                )?;
                self.conversation_service
                    .create(&proposed)
                    .await
                    .map_err(map_conversation_error)?
            }
        };
        if committed_interaction
            .as_ref()
            .is_some_and(|expected| *expected != binding.interaction_session_id)
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        let launch_request = ClaudeStructuredLaunchRequestV1 {
            interaction_session_id: binding.interaction_session_id.clone(),
        };
        let launch_options = ClaudeStructuredLaunchOptionsV1::from_open(&request);
        let launch = if transition_authorized {
            self.launch_with_transition_options(
                launch_request,
                launch_options,
                transition_environment.ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?,
                None,
                waking,
            )
            .await?
        } else {
            let selection = self
                .store
                .agent_runtime_selection(&request.agent_id)
                .await
                .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
            match selection {
                Some(selection) => match self
                    .attach_existing_found(&selection, &binding, lookup, RecordedFailure::Report)
                    .await
                {
                    Ok(attached) => ClaudeStructuredLaunchReceiptV1 {
                        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                        interaction_session_id: attached.interaction_session_id,
                        runtime_generation: attached.runtime.runtime_generation,
                        query_epoch: attached.runtime.provider_epoch,
                    },
                    Err(failure)
                        if matches!(
                            failure.error,
                            ClaudeStructuredRuntimeErrorV1::HostAttachRecoveryRequired
                                | ClaudeStructuredRuntimeErrorV1::RelayReadinessRecoveryRequired
                                | ClaudeStructuredRuntimeErrorV1::RuntimeLaunchRequired
                        ) =>
                    {
                        self.launch_with_options(launch_request, launch_options, lookup)
                            .await?
                    }
                    Err(failure) => return Err(failure),
                },
                None => {
                    self.launch_with_options(launch_request, launch_options, lookup)
                        .await?
                }
            }
        };
        let binding = self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(map_conversation_error)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        if binding.runtime.runtime_generation != launch.runtime_generation
            || binding.runtime.provider_epoch != launch.query_epoch
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict.into());
        }
        Ok(ClaudeStructuredOpenReceiptV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding,
            launch,
        })
    }

    fn failed_target_binding(
        &self,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<Option<AgentInteractionBindingV1>, ClaudeStructuredRuntimeErrorV1> {
        transition
            .validate()
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        // Another provider's Chat has no journal here: it is replaced as the
        // source of a move is.
        if transition.left_with_another_provider().is_some() {
            return Ok(None);
        }
        let authority = transition
            .replacement_authority
            .as_ref()
            .map(|authority| &authority.0);
        match authority {
            Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding })
                if binding.agent_id == transition.intent.source.agent_id
                    && binding.provider_id.as_str() == CLAUDE_PROVIDER_ID
                    && transition
                        .intent
                        .target_conversation_plan()
                        .as_option()
                        .is_none_or(|expected| {
                            binding.provider_conversation_ref.as_deref() == Some(expected)
                        }) =>
            {
                Ok(Some(binding.clone()))
            }
            Some(AgentRuntimeBindingAuthorityV1::NativeCli { .. }) | None => Ok(None),
            Some(_) => Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict),
        }
    }

    /// Rotate one exact dormant Structured binding under a durable transition.
    /// The provider journal proves the old runtime is stopped; the transition
    /// operation deterministically names the only target that may replace it.
    /// A target that resumes another conversation than the binding's, such as
    /// the one a Terminal's `/clear` started, writes to its own timeline epoch
    /// ([`AgentInteractionBindingV1::replacement_timeline_epoch`]).
    ///
    /// A source on another provider (#2857) has no journal here: that
    /// provider's runtime stopped it, which the transition records, and the
    /// target takes over no Query.
    async fn replace_stopped_target(
        &self,
        context: &ClaudeRuntimeContext,
        source: &AgentInteractionBindingV1,
        request: &ClaudeStructuredOpenRequestV1,
        operation_id: &OperationIdV1,
        target_context: &ClaudeRuntimeContext,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
        if source.agent_id != request.agent_id {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let target_provider_id = if source.provider_id.as_str() == CLAUDE_PROVIDER_ID {
            None
        } else {
            Some(
                ProviderIdV1::new(CLAUDE_PROVIDER_ID)
                    .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?,
            )
        };
        let target_runtime = replacement_runtime_for_operation(
            &source.interaction_session_id,
            &source.runtime,
            operation_id,
        );
        let target_revision = source
            .binding_revision
            .checked_add(1)
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        let source_runtime = if target_provider_id.is_some() {
            None
        } else {
            let runtime = self
                .read_runtime(source, &context.workspace_id, &context.cwd)?
                .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
            if runtime.journal.state() != ClaudeRuntimeLaunchStateV1::Stopped {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
            Some(runtime)
        };
        let mut expected = source.clone();
        if let Some(provider) = &target_provider_id {
            expected.provider_id = provider.clone();
            expected.provider_conversation_ref = request.provider_conversation_ref.clone();
        }
        expected.execution_profile = request.execution_profile.clone();
        expected.runtime = target_runtime.clone();
        expected.binding_revision = target_revision;
        let target_identity = runtime_query_identity(&self.configuration, &expected)?;
        let accepts_predecessor = |predecessor: Option<&ClaudeDch1QueryIdentity>| {
            source_runtime
                .as_ref()
                .map_or(predecessor.is_none(), |source| {
                    source
                        .journal
                        .accepts_existing_target_predecessor(&target_identity, predecessor)
                })
        };
        if is_exact_replacement_target(
            &context.binding,
            source,
            request,
            &target_runtime,
            target_revision,
        ) {
            let target = self
                .read_runtime(
                    &context.binding,
                    &target_context.workspace_id,
                    &target_context.cwd,
                )?
                .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
            if !accepts_predecessor(target.journal.provider_predecessor()) {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
            return Ok(context.binding.clone());
        }
        if context.binding != *source {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let replaced_at_ms = now_ms()?.max(source.updated_at_ms);
        expected.updated_at_ms = replaced_at_ms;
        match self.read_runtime(&expected, &target_context.workspace_id, &target_context.cwd)? {
            Some(target) if accepts_predecessor(target.journal.provider_predecessor()) => {}
            Some(_) => return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict),
            None => {
                let predecessor = match &source_runtime {
                    Some(source) => source.journal.provider_predecessor_for_new_target()?,
                    None => None,
                };
                self.create_runtime(
                    &expected,
                    &target_context.workspace_id,
                    &target_context.cwd,
                    predecessor,
                )?;
            }
        }
        let replacement = AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target: target_runtime,
            target_execution_profile: request.execution_profile.clone(),
            provider_conversation_ref: request.provider_conversation_ref.clone(),
            replaced_at_ms,
            target_provider_id,
        };
        let replaced = self
            .conversation_service
            .replace_runtime(&replacement)
            .await
            .map_err(map_conversation_error)?;
        if !is_exact_replacement_target(
            &replaced,
            source,
            request,
            &expected.runtime,
            target_revision,
        ) {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        Ok(replaced)
    }

    /// Replaces `earlier`, which an earlier attempt of the transition started,
    /// unless this attempt did already.
    async fn replace_earlier_start(
        &self,
        context: &ClaudeRuntimeContext,
        earlier: &AgentInteractionBindingV1,
        request: &ClaudeStructuredOpenRequestV1,
        operation_id: &OperationIdV1,
        target_context: &ClaudeRuntimeContext,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
        if self.stop_unsettled_start(context, earlier).await? {
            // Claude names its conversation while it runs, after the start was
            // recorded: the next one goes on in the conversation as it is now,
            // unless another was asked for, as for a terminal after `/clear`.
            let current = self.replacement_context(earlier).await?.binding;
            let own = current.same_runtime_authority(earlier);
            let mut named = request.clone();
            if own
                && request.provider_conversation_ref.is_none()
                && earlier.provider_conversation_ref.is_none()
            {
                named
                    .provider_conversation_ref
                    .clone_from(&current.provider_conversation_ref);
            }
            let context = ClaudeRuntimeContext {
                binding: current.clone(),
                ..context.clone()
            };
            let earlier = if own { &current } else { earlier };
            self.replace_stopped_target(&context, earlier, &named, operation_id, target_context)
                .await
        } else {
            self.replace_failed_target(
                context,
                earlier,
                request,
                operation_id,
                ClaudeFailedTargetDisposition::Launch,
                target_context,
            )
            .await
        }
    }

    /// Whether nobody saw `earlier` fail, as when the backend ended in its
    /// start. What it left is stopped then, while it is the Agent's Chat.
    async fn stop_unsettled_start(
        &self,
        context: &ClaudeRuntimeContext,
        earlier: &AgentInteractionBindingV1,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        let unsettled = self
            .read_runtime(earlier, &context.workspace_id, &context.cwd)?
            .is_some_and(|runtime| runtime.journal.state() != ClaudeRuntimeLaunchStateV1::Failed);
        // Its conversation may have a name since it started.
        if unsettled && context.binding.same_runtime_authority(earlier) {
            self.stop_unrecorded(earlier).await?;
        }
        Ok(unsettled)
    }

    async fn replace_failed_target(
        &self,
        context: &ClaudeRuntimeContext,
        failed: &AgentInteractionBindingV1,
        request: &ClaudeStructuredOpenRequestV1,
        operation_id: &OperationIdV1,
        disposition: ClaudeFailedTargetDisposition,
        target_context: &ClaudeRuntimeContext,
    ) -> Result<AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
        if failed.agent_id != request.agent_id
            || failed.provider_id.as_str() != CLAUDE_PROVIDER_ID
            || failed.provider_conversation_ref != request.provider_conversation_ref
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let target_runtime = replacement_runtime_for_operation(
            &failed.interaction_session_id,
            &failed.runtime,
            operation_id,
        );
        let target_revision = failed
            .binding_revision
            .checked_add(1)
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
        let mut failed_runtime = self
            .read_runtime(failed, &context.workspace_id, &context.cwd)?
            .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
        if failed_runtime.journal.state() != ClaudeRuntimeLaunchStateV1::Failed {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let replacement_source = self
            .failed_target_replacement_source(failed, &mut failed_runtime)
            .await?;

        if is_exact_replacement_target(
            &context.binding,
            failed,
            request,
            &target_runtime,
            target_revision,
        ) {
            let mut target = self
                .read_runtime(
                    &context.binding,
                    &target_context.workspace_id,
                    &target_context.cwd,
                )?
                .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
            let completed_terminal_stop =
                matches!(disposition, ClaudeFailedTargetDisposition::Stop)
                    && target.journal.state() == ClaudeRuntimeLaunchStateV1::Stopped
                    && target.journal.provider_predecessor().is_none();
            let predecessor_matches =
                target.journal.provider_predecessor() == replacement_source.as_ref();
            let stop_state_is_recoverable =
                !matches!(disposition, ClaudeFailedTargetDisposition::Stop)
                    || matches!(
                        target.journal.state(),
                        ClaudeRuntimeLaunchStateV1::Prepared
                            | ClaudeRuntimeLaunchStateV1::StopCleanupPending
                            | ClaudeRuntimeLaunchStateV1::Stopped
                    );
            if (!completed_terminal_stop && !predecessor_matches) || !stop_state_is_recoverable {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
            if matches!(disposition, ClaudeFailedTargetDisposition::Stop) {
                self.begin_prepared_stop_cleanup(&target_context.workspace_id, &mut target)
                    .await?;
                self.complete_stop_cleanup(
                    &target_context.cwd,
                    &target.files.runtime_directory,
                    &mut target.journal,
                )
                .await?;
            }
            return Ok(context.binding.clone());
        }
        if context.binding != *failed {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }

        self.retire_failed_runtime(context, failed).await?;
        let replaced_at_ms = now_ms()?.max(failed.updated_at_ms);
        let mut expected = failed.clone();
        expected.execution_profile = request.execution_profile.clone();
        expected.runtime = target_runtime.clone();
        expected.binding_revision = target_revision;
        expected.updated_at_ms = replaced_at_ms;
        let mut target = match self.read_runtime(
            &expected,
            &target_context.workspace_id,
            &target_context.cwd,
        )? {
            Some(target)
                if target.journal.provider_predecessor() == replacement_source.as_ref()
                    || matches!(disposition, ClaudeFailedTargetDisposition::Stop)
                        && target.journal.state() == ClaudeRuntimeLaunchStateV1::Stopped
                        && target.journal.provider_predecessor().is_none() =>
            {
                target
            }
            Some(_) => return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict),
            None => self.create_runtime(
                &expected,
                &target_context.workspace_id,
                &target_context.cwd,
                replacement_source,
            )?,
        };
        if matches!(disposition, ClaudeFailedTargetDisposition::Stop) {
            if !matches!(
                target.journal.state(),
                ClaudeRuntimeLaunchStateV1::Prepared
                    | ClaudeRuntimeLaunchStateV1::StopCleanupPending
                    | ClaudeRuntimeLaunchStateV1::Stopped
            ) {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
            self.begin_prepared_stop_cleanup(&target_context.workspace_id, &mut target)
                .await?;
            self.complete_stop_cleanup(
                &target_context.cwd,
                &target.files.runtime_directory,
                &mut target.journal,
            )
            .await?;
        }
        let replacement = AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: failed.interaction_session_id.clone(),
            expected_binding_revision: failed.binding_revision,
            source: failed.runtime.clone(),
            source_execution_profile: failed.execution_profile.clone(),
            target: target_runtime,
            target_execution_profile: request.execution_profile.clone(),
            provider_conversation_ref: request.provider_conversation_ref.clone(),
            replaced_at_ms,
            target_provider_id: None,
        };
        let replaced = self
            .conversation_service
            .replace_runtime(&replacement)
            .await
            .map_err(map_conversation_error)?;
        if !is_exact_replacement_target(
            &replaced,
            failed,
            request,
            &expected.runtime,
            target_revision,
        ) {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        Ok(replaced)
    }

    async fn retire_failed_runtime(
        &self,
        context: &ClaudeRuntimeContext,
        failed: &AgentInteractionBindingV1,
    ) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
        if context.binding != *failed {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let slot = {
            let mut slots = self.slots.lock().await;
            Arc::clone(
                slots
                    .entry(failed.interaction_session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(None))),
            )
        };
        let active = slot.lock().await;
        if active.is_some() {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        if let Some(mut prepared) =
            self.read_runtime(failed, &context.workspace_id, &context.cwd)?
        {
            match prepared.journal.state() {
                ClaudeRuntimeLaunchStateV1::FailureCleanupPending => {
                    self.complete_failed_runtime_cleanup(&context.cwd, &mut prepared)
                        .await?;
                }
                ClaudeRuntimeLaunchStateV1::Failed => {}
                ClaudeRuntimeLaunchStateV1::Prepared
                | ClaudeRuntimeLaunchStateV1::RelayReady
                | ClaudeRuntimeLaunchStateV1::Attached
                | ClaudeRuntimeLaunchStateV1::QueryRetired
                | ClaudeRuntimeLaunchStateV1::StopCleanupPending
                | ClaudeRuntimeLaunchStateV1::Stopped => {
                    return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
                }
            }
            if prepared.journal.state() != ClaudeRuntimeLaunchStateV1::Failed
                || prepared.journal.failure().is_none()
            {
                return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
            }
        }
        drop(active);
        self.remove_idle_slot(&failed.interaction_session_id, &slot)
            .await;
        Ok(())
    }

    pub async fn stop(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        runtime_generation: &str,
    ) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
        self.stop_runtime(
            interaction_session_id,
            runtime_generation,
            None,
            false,
            None,
        )
        .await
        .map(|outcome| outcome.is_some())
    }

    pub(crate) async fn stop_terminal(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<StructuredStop, ClaudeStructuredRuntimeErrorV1> {
        self.stop_runtime(
            &binding.interaction_session_id,
            &binding.runtime.runtime_generation,
            Some(binding),
            false,
            None,
        )
        .await?
        .ok_or(ClaudeStructuredRuntimeErrorV1::StopFailed)
    }

    async fn stop_runtime(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        runtime_generation: &str,
        expected_binding: Option<&AgentInteractionBindingV1>,
        require_idle: bool,
        allowed_target: Option<ClaudeDch1QueryIdentity>,
    ) -> Result<Option<StructuredStop>, ClaudeStructuredRuntimeErrorV1> {
        if !safe_token(runtime_generation) {
            return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
        }
        let Some(context) = self
            .runtime_context_for_stop(interaction_session_id)
            .await?
        else {
            return Ok(None);
        };
        if context.binding.runtime.runtime_generation != runtime_generation
            || expected_binding
                .is_some_and(|expected| !context.binding.same_runtime_authority(expected))
        {
            return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
        }
        let slot = {
            let mut slots = self.slots.lock().await;
            Arc::clone(
                slots
                    .entry(interaction_session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(None))),
            )
        };
        let mut active = slot.lock().await;
        if let Some(runtime) = active.as_ref() {
            if runtime.receipt.runtime_generation != runtime_generation
                || !runtime.binding.same_runtime_authority(&context.binding)
            {
                return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
            }
        }
        // The durable launch journal owns stop progress for both attached and
        // recovered slots. A pending exact stop must never retire the Query again.
        let Some(mut prepared) =
            self.read_runtime(&context.binding, &context.workspace_id, &context.cwd)?
        else {
            if active.is_some() {
                return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
            }
            drop(active);
            self.remove_idle_slot(interaction_session_id, &slot).await;
            return Ok(None);
        };
        if matches!(
            prepared.journal.state(),
            ClaudeRuntimeLaunchStateV1::Attached | ClaudeRuntimeLaunchStateV1::QueryRetired
        ) {
            self.retire_query_before_stop(
                &context.binding,
                &prepared.journal.query_identity(),
                &prepared.files.runtime_directory,
                &mut prepared.journal,
                require_idle,
                allowed_target.as_ref(),
            )
            .await?;
        }
        self.begin_prepared_stop_cleanup(&context.workspace_id, &mut prepared)
            .await?;
        let outcome = self
            .complete_stop_cleanup(
                &context.cwd,
                &prepared.files.runtime_directory,
                &mut prepared.journal,
            )
            .await?;
        active.take();
        drop(active);
        self.remove_idle_slot(interaction_session_id, &slot).await;
        Ok(Some(outcome))
    }

    async fn remove_idle_slot(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        slot: &ClaudeRuntimeSlot,
    ) {
        let mut slots = self.slots.lock().await;
        if slots
            .get(interaction_session_id)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
            && Arc::strong_count(slot) == 2
        {
            slots.remove(interaction_session_id);
        }
    }
}

enum ReplacementDispatch {
    NativeSource(SessionBindingRecordV1),
    StructuredSource,
}

/// Pure admission for a replacement open: the intent is the one authority —
/// the request must equal its target execution profile, permission mode, and
/// EFFECTIVE launch selection (the snapshot when one rides the transition),
/// and dispatch follows the SOURCE authority: a structured source is a
/// structured replacement whether the change is credentials or launch
/// selection.
fn replacement_dispatch(
    transition: &AgentRuntimeTransitionRecordV1,
    request: &ClaudeStructuredOpenRequestV1,
) -> Result<ReplacementDispatch, ClaudeStructuredRuntimeErrorV1> {
    transition
        .validate()
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
    let launch = transition.intent.effective_launch_selection();
    if !transition.permits_target_effects()
        || transition.intent.target_provider_id().as_str() != CLAUDE_PROVIDER_ID
        || transition.intent.source.agent_id != request.agent_id
        || transition.intent.target_interaction_profile
            != AgentInteractionProfileV1::StructuredProtocol
        || transition.intent.target_execution_profile != request.execution_profile
        || request.provider_conversation_ref.as_deref()
            != transition.intent.target_conversation_plan().as_option()
        || transition.intent.effective_permission_mode() != request.permission_mode
        || launch.model.as_ref() != request.model.as_ref()
        || launch.effort.as_ref() != request.effort.as_ref()
    {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    }
    match &transition.intent.source_authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority }
            if transition.intent.source.interaction_profile
                == AgentInteractionProfileV1::NativeCli =>
        {
            Ok(ReplacementDispatch::NativeSource(authority.binding.clone()))
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
            if transition.intent.source.interaction_profile
                == AgentInteractionProfileV1::StructuredProtocol =>
        {
            Ok(ReplacementDispatch::StructuredSource)
        }
        _ => Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict),
    }
}

fn structured_replacement_source_binding(
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<&AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
    transition
        .validate()
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &transition.intent.source_authority
    else {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    };
    if transition.state != AgentRuntimeTransitionStateV1::Admitted
        || transition.intent.source.interaction_profile
            != AgentInteractionProfileV1::StructuredProtocol
    {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    }
    Ok(binding)
}

fn structured_transition_source_binding(
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<&AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
    transition
        .validate()
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        &transition.intent.source_authority
    else {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    };
    if !transition.permits_target_effects()
        || transition.intent.source.interaction_profile
            != AgentInteractionProfileV1::StructuredProtocol
    {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    }
    Ok(binding)
}

fn prepared_claude_environment(
    base: &BTreeMap<String, String>,
    mutation: &ProviderStateEnvironment,
) -> Result<BTreeMap<String, String>, ClaudeStructuredRuntimeErrorV1> {
    let outer_session = outer_claude_session_environment(base.keys());
    let mut environment = base
        .iter()
        .filter(|(key, _)| !control_environment(key) && !outer_session.contains(*key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    // The base was captured when the backend started, possibly before the install.
    #[cfg(windows)]
    if let Some(path) = hebbian_bounded_process::person_launch::search_path() {
        environment.insert("PATH".into(), path.to_string_lossy().into_owned());
    }
    for key in mutation.removals() {
        environment.remove(key);
    }
    for (key, value) in mutation.values() {
        environment.insert(key.clone(), value.clone());
    }
    if !environment.contains_key(crate::person_home::VARIABLE) || !environment.contains_key("PATH")
    {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable);
    }
    validate_environment(&environment)?;
    Ok(environment)
}

/// The settings document that `defaults` turns on for `provider_id` through
/// the same provider-adapter table terminal launches use.
fn launching_claude_settings(
    defaults: &dure_app::ProviderLaunchDefaultsV1,
    provider_id: &ProviderIdV1,
) -> serde_json::Map<String, serde_json::Value> {
    dure_provider_adapter::native_provider_launch_feature_settings(
        provider_id,
        defaults.launch_features(provider_id),
    )
}

fn control_environment(key: &str) -> bool {
    key == "HMUX" || key.starts_with("HMUX_") || key.starts_with("DURE_")
}

pub(crate) use crate::provider_executable::outer_claude_session_environment;

fn validate_environment(
    environment: &BTreeMap<String, String>,
) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
    if environment.len() > 4096
        || environment.iter().any(|(key, value)| {
            key.is_empty()
                || key.len() > 1024
                || key.contains('=')
                || key.as_bytes().contains(&0)
                || value.len() > 1024 * 1024
                || value.as_bytes().contains(&0)
        })
    {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable);
    }
    Ok(())
}

pub fn map_credential_error(
    error: ProviderCredentialProfileErrorV1,
) -> ClaudeStructuredRuntimeErrorV1 {
    match error {
        ProviderCredentialProfileErrorV1::StaleGeneration => {
            ClaudeStructuredRuntimeErrorV1::CredentialStale
        }
        ProviderCredentialProfileErrorV1::Unavailable => {
            ClaudeStructuredRuntimeErrorV1::CredentialUnavailable
        }
        ProviderCredentialProfileErrorV1::RequestInvalid
        | ProviderCredentialProfileErrorV1::Conflict => {
            ClaudeStructuredRuntimeErrorV1::RequestInvalid
        }
        ProviderCredentialProfileErrorV1::StoreFailed => {
            ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable
        }
    }
}

fn map_query_retirement_error(
    error: ClaudeConversationHostErrorV1,
) -> ClaudeStructuredRuntimeErrorV1 {
    if error.is_source_busy() {
        ClaudeStructuredRuntimeErrorV1::SourceBusy
    } else if error.reason().starts_with("supervisor_")
        || error.reason() == "supervisor_unavailable"
    {
        // The DCH1 host itself is down - a distinct code, because callers
        // that see only stop_failed spent a day unable to tell a dead host
        // layer from an ordinary stop failure (2026-08-31).
        ClaudeStructuredRuntimeErrorV1::HostAttachFailed
    } else {
        ClaudeStructuredRuntimeErrorV1::StopFailed
    }
}

fn committed_structured_interaction(
    selection: &AgentRuntimeSelectionV1,
    transition: &AgentRuntimeTransitionRecordV1,
    request: &ClaudeStructuredOpenRequestV1,
    provider_id: &ProviderIdV1,
) -> Option<AgentInteractionSessionIdV1> {
    selection.validate().ok()?;
    transition.validate().ok()?;
    let target = transition
        .intent
        .target_selection_at(transition.updated_at_ms)
        .ok()?;
    if selection.agent_id != request.agent_id
        || selection.provider_id != *provider_id
        || selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
        || selection.execution_profile != request.execution_profile
        || selection.permission_mode != request.permission_mode
        || selection.model.as_ref() != request.model.as_ref()
        || selection.effort.as_ref() != request.effort.as_ref()
        || transition.state != AgentRuntimeTransitionStateV1::Committed
        || &target != selection
    {
        return None;
    }
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
        transition.target_authority.as_ref()?
    else {
        return None;
    };
    if request
        .provider_conversation_ref
        .as_ref()
        .is_some_and(|expected| binding.provider_conversation_ref.as_ref() != Some(expected))
    {
        return None;
    }
    Some(binding.interaction_session_id.clone())
}

fn map_conversation_error(error: AgentConversationErrorV1) -> ClaudeStructuredRuntimeErrorV1 {
    match error {
        AgentConversationErrorV1::Store(
            DomainStoreErrorV1::IdentityConflict { .. }
            | DomainStoreErrorV1::IdempotencyConflict { .. },
        ) => ClaudeStructuredRuntimeErrorV1::RuntimeConflict,
        AgentConversationErrorV1::Store(
            DomainStoreErrorV1::InvalidRecord { .. } | DomainStoreErrorV1::NotFound { .. },
        ) => ClaudeStructuredRuntimeErrorV1::RequestInvalid,
        AgentConversationErrorV1::Store(_)
        | AgentConversationErrorV1::Provider(_)
        | AgentConversationErrorV1::Clock => ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable,
    }
}

/// [`recorded_failure_error`], with a cause someone must fix first under its
/// own name, as the start that failed named it.
fn parked_failure_error(
    failure: &ClaudeStructuredRecordedFailureV1,
) -> ClaudeStructuredRuntimeErrorV1 {
    match failure {
        ClaudeStructuredRecordedFailureV1::HostAttach { reason, .. }
            if reason == NO_ROOM_REASON =>
        {
            ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom
        }
        ClaudeStructuredRecordedFailureV1::HostAttach { reason, .. }
            if reason == PROGRAM_CHANGED_REASON =>
        {
            ClaudeStructuredRuntimeErrorV1::RuntimeChanged
        }
        _ => recorded_failure_error(failure),
    }
}

fn recorded_failure_error(
    failure: &ClaudeStructuredRecordedFailureV1,
) -> ClaudeStructuredRuntimeErrorV1 {
    match failure {
        ClaudeStructuredRecordedFailureV1::HostAttach { .. } => {
            ClaudeStructuredRuntimeErrorV1::HostAttachRecoveryRequired
        }
        ClaudeStructuredRecordedFailureV1::RelayReadiness => {
            ClaudeStructuredRuntimeErrorV1::RelayReadinessRecoveryRequired
        }
        ClaudeStructuredRecordedFailureV1::ManagedCreateNormalizationRequired
        | ClaudeStructuredRecordedFailureV1::ManagedCreateRetiredExact
        | ClaudeStructuredRecordedFailureV1::ManagedCreateRejected
        | ClaudeStructuredRecordedFailureV1::WorkspaceCommitRejected => {
            ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired
        }
    }
}

fn replacement_failure_is_quiescent(error: ClaudeStructuredRuntimeErrorV1) -> bool {
    matches!(
        error,
        ClaudeStructuredRuntimeErrorV1::CredentialUnavailable
            | ClaudeStructuredRuntimeErrorV1::CredentialStale
            | ClaudeStructuredRuntimeErrorV1::HostAttachFailed
            | ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom
            | ClaudeStructuredRuntimeErrorV1::RuntimeChanged
            | ClaudeStructuredRuntimeErrorV1::RelayReadinessFailed
            | ClaudeStructuredRuntimeErrorV1::HostAttachRecoveryRequired
            | ClaudeStructuredRuntimeErrorV1::RelayReadinessRecoveryRequired
            | ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryRequired
    )
}

/// A relay an earlier controller attached may never have been told its
/// conversation, such as one a Dure version without the report started, so a
/// reattach tells it the conversation its binding records. A new relay is
/// created with that conversation, or learns it from Claude's first turn.
fn tell_reattached_relay(
    observer: &dyn ProviderConversationObserver,
    binding: &AgentInteractionBindingV1,
) {
    if let Some(conversation) = binding.provider_conversation_ref.as_deref() {
        observer.conversation_recorded(conversation);
    }
}

fn relay_arguments(
    relay_executable: &Path,
    endpoint: &Path,
    capability_file: &Path,
    binding: &AgentInteractionBindingV1,
    relay_id: &str,
) -> Vec<String> {
    [
        relay_executable.to_string_lossy().into_owned(),
        "--endpoint".into(),
        endpoint.to_string_lossy().into_owned(),
        "--capability-file".into(),
        capability_file.to_string_lossy().into_owned(),
        "--runtime-generation".into(),
        binding.runtime.runtime_generation.clone(),
        "--query-epoch".into(),
        binding.runtime.provider_epoch.clone(),
        "--relay-id".into(),
        relay_id.into(),
    ]
    .into()
}

async fn create_managed_relay(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
    workspace_id: &str,
    cwd: &Path,
    files: &ClaudeRuntimeFiles,
    journal: &ClaudeRuntimeLaunchJournalV1,
    waking: bool,
) -> Result<ManagedRelayCreateOutcome, ClaudeStructuredRuntimeErrorV1> {
    let (source_session_id, source_idempotency_key) = journal
        .effective_managed_create_identity(&files.relay_session_id, &files.create_idempotency_key);
    let mut request = ManagedCreateRequest::new(
        source_idempotency_key,
        source_session_id,
        workspace_id,
        CLAUDE_PROVIDER_ID,
        PermissionMode::Default,
        cwd,
        relay_arguments(
            &configuration.relay_executable,
            &files.endpoint,
            &files.capability_file,
            binding,
            &files.relay_id,
        ),
        24,
        80,
    )
    .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
    if let Some(conversation_id) = binding.provider_conversation_ref.as_deref() {
        request = request
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new(CLAUDE_PROVIDER_ID, conversation_id)
                    .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?,
            )
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
    }
    request = request
        .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RequestInvalid)?;
    let creator = ManagedSessionCreator::new(&configuration.hmux_runtime)
        .with_discovery_root(&configuration.discovery_root);
    let resolution =
        tokio::task::spawn_blocking(move || creator.create_or_reconcile_and_advance(request))
            .await
            .map_err(|_| ClaudeStructuredRuntimeErrorV1::ManagedCreateRecoveryPending)?;
    match resolution {
        Ok(
            ManagedCreateAdvanceResolution::Current(created)
            | ManagedCreateAdvanceResolution::Advanced(created),
        ) => {
            let identity = ClaudeManagedCreateIdentityV1::new(
                &files.relay_session_id,
                &files.create_idempotency_key,
                created.receipt().session_id(),
                created.receipt().idempotency_key(),
            )?;
            Ok(ManagedRelayCreateOutcome::Created {
                spawned_host: created.spawned_host().cloned(),
                descriptor: Box::new(created.session().descriptor().clone()),
                identity,
            })
        }
        Ok(
            ManagedCreateAdvanceResolution::Pending
            | ManagedCreateAdvanceResolution::AuthorityUnavailable(_),
        ) => Ok(ManagedRelayCreateOutcome::RecoveryPending),
        // A requested wake retries this exact prepared launch when the writer leaves.
        Err(error)
            if waking
                && error.code()
                    == hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE =>
        {
            Err(ClaudeStructuredRuntimeErrorV1::ConversationHeld)
        }
        Err(error) => match error.disposition() {
            ManagedCreateFailureDisposition::Rejected => Ok(ManagedRelayCreateOutcome::Rejected),
            ManagedCreateFailureDisposition::Retryable => {
                Err(ClaudeStructuredRuntimeErrorV1::RelayLaunchFailed)
            }
        },
    }
}

async fn resolve_managed_relay_for_stop(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    workspace_id: &str,
    files: &ClaudeRuntimeFiles,
    journal: &ClaudeRuntimeLaunchJournalV1,
) -> ManagedRelayIdentityOutcome {
    let (session_id, idempotency_key) = journal
        .effective_managed_create_identity(&files.relay_session_id, &files.create_idempotency_key);
    let request =
        match ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id) {
            Ok(request) => request,
            Err(_) => return ManagedRelayIdentityOutcome::RecoveryPending,
        };
    let creator = ManagedSessionCreator::new(&configuration.hmux_runtime)
        .with_discovery_root(&configuration.discovery_root);
    match tokio::task::spawn_blocking(move || creator.claim_successor_chain_cleanup(request)).await
    {
        Ok(Ok(ManagedCreateChainResolution::Existing(existing))) => {
            let descriptor = existing.session().descriptor();
            if descriptor.provider_id == CLAUDE_PROVIDER_ID {
                match ClaudeManagedCreateIdentityV1::new(
                    &files.relay_session_id,
                    &files.create_idempotency_key,
                    existing.receipt().session_id(),
                    existing.receipt().idempotency_key(),
                ) {
                    Ok(identity) => ManagedRelayIdentityOutcome::Existing {
                        descriptor: Box::new(descriptor.clone()),
                        identity,
                    },
                    Err(_) => ManagedRelayIdentityOutcome::RecoveryPending,
                }
            } else {
                ManagedRelayIdentityOutcome::RecoveryPending
            }
        }
        Ok(Ok(ManagedCreateChainResolution::NotFound)) => ManagedRelayIdentityOutcome::NotFound,
        Ok(Ok(ManagedCreateChainResolution::TerminalWithoutSuccessor)) => {
            ManagedRelayIdentityOutcome::Terminal
        }
        Ok(Ok(ManagedCreateChainResolution::Pending)) | Ok(Err(_)) | Err(_) => {
            ManagedRelayIdentityOutcome::RecoveryPending
        }
    }
}

fn runtime_files(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
) -> Result<ClaudeRuntimeFiles, ClaudeStructuredRuntimeErrorV1> {
    let identity = runtime_identity(binding);
    let directory = format!("r.{identity}");
    let runtime_directory = configuration.state_root.join(&directory);
    let endpoint = endpoint_in(&configuration.address_root, &directory, "relay.sock");
    if endpoint.as_os_str().len() >= 100 {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable);
    }
    Ok(ClaudeRuntimeFiles {
        capability_file: runtime_directory.join("relay-capability"),
        create_idempotency_key: format!("claude-chat-create-{identity}"),
        endpoint,
        relay_id: format!("relay-{identity}"),
        relay_session_id: format!("claude-chat-{identity}"),
        runtime_directory,
    })
}

/// Whether a runtime's directory exists. Anything there but an owner-only
/// directory of this account is not one this manager made.
fn runtime_directory_exists(directory: &Path) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
    let entry = match Entry::kept_at(directory) {
        Ok(entry) => entry,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed),
    };
    if !entry.metadata().is_dir() || !entry.owner_only() {
        return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
    }
    Ok(true)
}

fn runtime_directory_for_query(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    interaction_session_id: &AgentInteractionSessionIdV1,
    identity: &ClaudeDch1QueryIdentity,
) -> Result<PathBuf, ClaudeStructuredRuntimeErrorV1> {
    identity
        .validate()
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
    let digest = Sha256::digest(
        format!(
            "claude-structured-runtime/v1\0{interaction_session_id}\0{}\0{}",
            identity.runtime_generation, identity.query_epoch,
        )
        .as_bytes(),
    );
    let runtime_directory = configuration
        .state_root
        .join(format!("r.{}", &format!("{digest:x}")[..24]));
    let expected_relay = format!("relay-{}", &format!("{digest:x}")[..24]);
    if identity.relay_id != expected_relay {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    }
    Ok(runtime_directory)
}

fn replacement_runtime(
    interaction_session_id: &AgentInteractionSessionIdV1,
    source: &AgentProviderRuntimeFenceV1,
    backend_generation: &str,
) -> AgentProviderRuntimeFenceV1 {
    let digest = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "claude-runtime-replacement/v1\0{interaction_session_id}\0{}\0{}\0{backend_generation}",
                source.runtime_generation, source.provider_epoch,
            )
            .as_bytes(),
        )
    );
    AgentProviderRuntimeFenceV1 {
        runtime_generation: format!("claude-runtime-{}", &digest[..24]),
        provider_epoch: format!("claude-query-{}", &digest[24..48]),
    }
}

fn replacement_runtime_for_operation(
    interaction_session_id: &AgentInteractionSessionIdV1,
    source: &AgentProviderRuntimeFenceV1,
    operation_id: &OperationIdV1,
) -> AgentProviderRuntimeFenceV1 {
    let digest = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "claude-runtime-transition-replacement/v1\0{interaction_session_id}\0{}\0{}\0{}",
                source.runtime_generation,
                source.provider_epoch,
                operation_id.as_str(),
            )
            .as_bytes(),
        )
    );
    AgentProviderRuntimeFenceV1 {
        runtime_generation: format!("claude-runtime-{}", &digest[..24]),
        provider_epoch: format!("claude-query-{}", &digest[24..48]),
    }
}

fn transition_target_effect_operation_id(
    transition: &AgentRuntimeTransitionRecordV1,
) -> &OperationIdV1 {
    transition
        .last_repair_operation_id
        .as_ref()
        .unwrap_or(&transition.intent.operation_id)
}

fn runtime_query_identity(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
) -> Result<ClaudeDch1QueryIdentity, ClaudeStructuredRuntimeErrorV1> {
    let files = runtime_files(configuration, binding)?;
    Ok(ClaudeDch1QueryIdentity {
        runtime_generation: binding.runtime.runtime_generation.clone(),
        query_epoch: binding.runtime.provider_epoch.clone(),
        relay_id: files.relay_id,
    })
}

fn predecessor_binding(
    target: &AgentInteractionBindingV1,
    source: &ClaudeDch1QueryIdentity,
) -> Result<AgentInteractionBindingV1, ClaudeStructuredRuntimeErrorV1> {
    let mut binding = target.clone();
    binding.runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: source.runtime_generation.clone(),
        provider_epoch: source.query_epoch.clone(),
    };
    binding.binding_revision = binding.binding_revision.saturating_sub(1).max(1);
    let expected = runtime_query_identity_for_binding(&binding)?;
    if expected != *source {
        return Err(ClaudeStructuredRuntimeErrorV1::RuntimeConflict);
    }
    Ok(binding)
}

fn runtime_query_identity_for_binding(
    binding: &AgentInteractionBindingV1,
) -> Result<ClaudeDch1QueryIdentity, ClaudeStructuredRuntimeErrorV1> {
    let identity = runtime_identity(binding);
    Ok(ClaudeDch1QueryIdentity {
        runtime_generation: binding.runtime.runtime_generation.clone(),
        query_epoch: binding.runtime.provider_epoch.clone(),
        relay_id: format!("relay-{identity}"),
    })
}

/// Whether `candidate` is the binding that replacing `failed` (a stopped
/// source or a failed target) published for `target_runtime`. Like
/// [`AgentInteractionBindingV1::same_history_authority`], it leaves out
/// `history_complete`: the store derives it from the timeline's rows and the
/// target's history seeding settles it, so a replacement applied again after
/// that seeding still finds its own target.
fn is_exact_replacement_target(
    candidate: &AgentInteractionBindingV1,
    failed: &AgentInteractionBindingV1,
    request: &ClaudeStructuredOpenRequestV1,
    target_runtime: &AgentProviderRuntimeFenceV1,
    target_revision: i64,
) -> bool {
    candidate.schema_version == failed.schema_version
        && candidate.interaction_session_id == failed.interaction_session_id
        && candidate.agent_id == failed.agent_id
        && candidate.provider_id.as_str() == CLAUDE_PROVIDER_ID
        && candidate.execution_profile == request.execution_profile
        && replacement_target_conversation_matches(
            request.provider_conversation_ref.as_deref(),
            candidate.provider_conversation_ref.as_deref(),
            target_revision,
            candidate.binding_revision,
        )
        && &candidate.runtime == target_runtime
        && (if request.provider_conversation_ref.is_none()
            && failed.provider_conversation_ref.is_some()
            // An Agent that comes from another provider goes on in its own
            // timeline (#2857).
            && candidate.provider_id == failed.provider_id
        {
            failed.new_timeline_epoch(target_runtime, "")
        } else {
            failed.replacement_timeline_epoch(
                request.provider_conversation_ref.as_deref(),
                target_runtime,
            )
        })
        .is_ok_and(|epoch| {
            candidate.timeline_epoch == epoch
                // Back from another provider to the conversation in this
                // timeline. The store tells it from a terminal's.
                || candidate.provider_id != failed.provider_id
                    && candidate.timeline_epoch == failed.timeline_epoch
        })
        && candidate.created_at_ms == failed.created_at_ms
        && candidate.updated_at_ms >= failed.updated_at_ms
}

fn read_owner_capability(path: &Path) -> Result<Option<String>, ClaudeStructuredRuntimeErrorV1> {
    let entry = match Entry::kept_at(path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed),
    };
    if !entry.metadata().is_file()
        || !entry.owner_only()
        || !(16..=256).contains(&entry.metadata().len())
    {
        return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
    }
    let capability = String::from_utf8(
        fs::read(path).map_err(|_| ClaudeStructuredRuntimeErrorV1::JournalFailed)?,
    )
    .map_err(|_| ClaudeStructuredRuntimeErrorV1::JournalFailed)?;
    if !safe_token(&capability) {
        return Err(ClaudeStructuredRuntimeErrorV1::JournalFailed);
    }
    Ok(Some(capability))
}

fn relay_generation_is_absent(
    descriptor: &SessionDescriptor,
) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
    Ok(relay_process_is_absent(&descriptor.host_process)?
        && relay_process_is_absent(&descriptor.provider_process)?)
}

fn relay_process_is_absent(
    process: &hmux_client::ProcessDescriptor,
) -> Result<bool, ClaudeStructuredRuntimeErrorV1> {
    probe_local_process_generation(process)
        .map(|status| status == LocalProcessGenerationStatus::Absent)
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::StopFailed)
}

/// Whether a started relay still waits at its endpoint. On Windows the name is
/// free once the relay ended, so whoever listens there then is a stranger.
fn relay_waits(endpoint: &Path, journal: &ClaudeRuntimeLaunchJournalV1) -> bool {
    is_listening(endpoint)
        && !(cfg!(windows)
            && journal.descriptor().is_some_and(|relay| {
                relay_process_is_absent(&relay.provider_process).unwrap_or(false)
            }))
}

async fn wait_for_relay(endpoint: &Path) -> Result<(), ()> {
    let deadline = Instant::now() + RELAY_READY_TIMEOUT;
    loop {
        if is_listening(endpoint) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn now_ms() -> Result<i64, ClaudeStructuredRuntimeErrorV1> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
    i64::try_from(duration.as_millis())
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)
}

async fn stop_exact(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    _recorded_cwd: &Path,
    descriptor: &SessionDescriptor,
    idempotency_prefix: &str,
) -> Result<ManagedStopOutcome, ClaudeStructuredRuntimeErrorV1> {
    let idempotency_key = format!("{idempotency_prefix}-{}", exact_stop_identity(descriptor));
    let channel_epoch = descriptor
        .channel_epoch
        .parse()
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::StopFailed)?;
    let request = ManagedStopRequest::new(
        idempotency_key,
        &descriptor.session_id,
        &descriptor.workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &descriptor.runner_principal,
            &descriptor.runner_instance,
            channel_epoch,
            &descriptor.host_instance_id,
            &descriptor.terminal_epoch,
        )
    })
    .map_err(|_| ClaudeStructuredRuntimeErrorV1::StopFailed)?;
    // Stop authority is the complete recorded generation, never the project's
    // current filesystem path. The broker must survive a removed project cwd.
    let stopper =
        ManagedSessionStopper::new(&configuration.hmux_runtime, &configuration.state_root)
            .with_discovery_root(&configuration.discovery_root);
    let receipt = stop_until_known(stopper, request)
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(ClaudeStructuredRuntimeErrorV1::StopFailed)?;
    let deadline = Instant::now() + EXACT_STOP_RECONCILE_TIMEOUT;
    loop {
        if relay_generation_is_absent(descriptor)? {
            return Ok(receipt.outcome());
        }
        if Instant::now() >= deadline {
            return Err(ClaudeStructuredRuntimeErrorV1::StopFailed);
        }
        tokio::time::sleep(EXACT_STOP_RECONCILE_INTERVAL).await;
    }
}

async fn stop_exact_or_confirm_absent(
    configuration: &ClaudeStructuredRuntimeConfiguration,
    cwd: &Path,
    descriptor: &SessionDescriptor,
    idempotency_prefix: &str,
) -> Result<ManagedStopOutcome, ClaudeStructuredRuntimeErrorV1> {
    match stop_exact(configuration, cwd, descriptor, idempotency_prefix).await {
        Ok(outcome) => Ok(outcome),
        Err(_) if relay_generation_is_absent(descriptor)? => Ok(ManagedStopOutcome::AlreadyExited),
        Err(error) => Err(error),
    }
}

fn write_owner_file(path: &Path, source: &[u8]) -> Result<(), ClaudeStructuredRuntimeErrorV1> {
    let mut file = dure_private_files::create_private_file(path)
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeConflict)?;
    file.write_all(source)
        .and_then(|_| file.sync_all())
        .map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)
}

fn random_capability() -> Result<String, ClaudeStructuredRuntimeErrorV1> {
    Ok(format!("claude-relay-{}", random_hex::<32>()?))
}

fn random_hex<const N: usize>() -> Result<String, ClaudeStructuredRuntimeErrorV1> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|_| ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn runtime_identity(binding: &AgentInteractionBindingV1) -> String {
    let digest = Sha256::digest(
        format!(
            "claude-structured-runtime/v1\0{}\0{}\0{}",
            binding.interaction_session_id,
            binding.runtime.runtime_generation,
            binding.runtime.provider_epoch,
        )
        .as_bytes(),
    );
    format!("{digest:x}")[..24].into()
}

fn exact_stop_identity(descriptor: &SessionDescriptor) -> String {
    let digest = Sha256::digest(
        format!(
            "claude-structured-stop/v1\0{}\0{}\0{}\0{}\0{}",
            descriptor.session_id,
            descriptor.runner_instance,
            descriptor.channel_epoch,
            descriptor.host_instance_id,
            descriptor.terminal_epoch,
        )
        .as_bytes(),
    );
    format!("{digest:x}")[..24].into()
}

fn exact_executable(path: &Path) -> Result<PathBuf, ClaudeStructuredRuntimeErrorV1> {
    exact_path::program(path)
        .and_then(|_| dunce::canonicalize(path).ok())
        .ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)
}

fn exact_owner_directory(path: &Path) -> Result<PathBuf, ClaudeStructuredRuntimeErrorV1> {
    exact_path::owner_directory(path).ok_or(ClaudeStructuredRuntimeErrorV1::RuntimeUnavailable)
}

fn exact_directory(path: &Path) -> Result<PathBuf, ClaudeStructuredRuntimeErrorV1> {
    if !path.is_absolute() {
        return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
    }
    let canonical = dunce::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ClaudeStructuredRuntimeErrorV1::WorkspaceUnavailable
        } else {
            ClaudeStructuredRuntimeErrorV1::RequestInvalid
        }
    })?;
    if !canonical.is_dir() {
        return Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid);
    }
    Ok(canonical)
}

fn safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod managed_create_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod workspace_folder_tests {
    use super::*;

    /// A launch into a folder that is gone says so; any other unusable path
    /// stays an invalid request (#2639).
    #[test]
    fn a_missing_folder_is_a_workspace_unavailable_not_an_invalid_request() {
        let root = tempfile::tempdir().unwrap();
        let gone = root.path().join("worktree-removed");
        assert!(matches!(
            exact_directory(&gone),
            Err(ClaudeStructuredRuntimeErrorV1::WorkspaceUnavailable)
        ));
        assert_eq!(
            ClaudeStructuredRuntimeErrorV1::WorkspaceUnavailable.code(),
            "agent_runtime_workspace_unavailable"
        );
        let file = root.path().join("a-file");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(
            exact_directory(&file),
            Err(ClaudeStructuredRuntimeErrorV1::RequestInvalid)
        ));
        assert!(exact_directory(root.path()).is_ok());
    }
}
