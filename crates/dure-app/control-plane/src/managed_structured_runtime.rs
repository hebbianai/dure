use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeReplacementAuthorityV1, AgentRuntimeReplacementV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineStore, DomainStore, ProviderCredentialProfileStore, ProviderIdV1,
    WorkflowSessionGenerationV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_session_runtime::workflow_launch::started_hosts::{Generation, StartedHosts};
use hmux_client::{
    ManagedStopOutcome, PresentationCheckpointPredecessor, ProviderStateEnvironment,
    SessionDescriptor,
};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::agent_conversation::AgentConversationService;
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use crate::attach_progress;
use crate::backend_log::{
    self,
    event::{
        self, AgentRef, AttachStep, AttachTarget, ChatProvider, LostProvider, ReplaceCause,
        RuntimeRef,
    },
};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::launch_failures::{LaunchFailures, STARTS_FAILED};
use crate::provider_credential_profile::{
    AccountLookup, ProviderCredentialProfileErrorV1, ProviderCredentialProfileRegistry,
};
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    SourceDriver, StructuredProviderOpenRequestV1, StructuredProviderRuntime,
    StructuredProviderRuntimeErrorKindV1 as ErrorKind, StructuredProviderRuntimeErrorV1 as Error,
    StructuredProviderRuntimeFuture, StructuredProviderWorkspaceOpenReceiptV1, StructuredStop,
    replacement_provider_conversation_ref, runs_session_generation,
    transition_owns_structured_source,
};

use crate::managed_provider_connection::{
    AttachLogin, AttachedProviderConnection, ManagedProviderConnection, conflict, launch_failed,
    running_provider_answered, safe_token, unavailable,
};

mod agy_cloud;
pub(crate) mod cloud;
mod codex_cloud;
mod configuration;
mod provider;
mod runtime;
pub(crate) use configuration::ManagedStructuredRuntimeConfiguration;
pub(crate) use provider::{ManagedProviderExecutable, ManagedProviderKind};

mod binding;
#[cfg(any(windows, test))]
mod launch_name;
mod managed_connection_driver;
#[cfg(test)]
mod managed_connection_driver_tests;
mod managed_create_checkpoint;

use binding::*;
use managed_connection_driver::*;
use managed_create_checkpoint::{
    persist_presentation_predecessor, recorded_relay_session, resolve_presentation_predecessor,
};

#[cfg(test)]
const CODEX_PROVIDER_ID: &str = "codex";

struct ActiveManagedRuntime {
    binding: AgentInteractionBindingV1,
    cwd: PathBuf,
    descriptor: SessionDescriptor,
    files: RuntimeFiles,
    settings: ProviderTurnSettings,
    bridge: Arc<dyn ManagedProviderConnection>,
}

#[derive(Debug)]
struct StoppedManagedRuntime {
    outcome: ManagedStopOutcome,
    descriptor: Option<SessionDescriptor>,
    files: RuntimeFiles,
}

type RuntimeSlot = Arc<Mutex<Option<ActiveManagedRuntime>>>;

/// How long a connection attached only to stop its provider is given to
/// store what reached it as it lets go: then it ends anyway, and the
/// provider runs on.
const LET_GO_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

enum ManagedLaunchOutcome {
    Ready(Box<AgentInteractionBindingV1>),
    /// The runtime was retired, and why: the launch goes on with a new one.
    RetiredExact(ReplaceCause),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ManagedLaunchMode {
    Ensure,
    TransitionEnsure,
    RecoverExisting,
    RecoverExistingForStop,
}

#[derive(Clone)]
struct PreparedProviderCredential {
    expected_home: Option<PathBuf>,
    environment: ProviderStateEnvironment,
}

/// The login a launch runs on: one its caller prepared, or the account its
/// binding names, found as the lookup says.
enum LaunchCredential {
    Prepared(PreparedProviderCredential),
    Found(AccountLookup),
}

fn prepared_provider_credential_from_environment(
    provider: ManagedProviderKind,
    execution_profile: &AgentExecutionProfileV1,
    environment: ProviderStateEnvironment,
) -> Result<PreparedProviderCredential, Error> {
    let expected_home = provider.credential_home(&environment);
    match (execution_profile, expected_home.as_ref()) {
        (AgentExecutionProfileV1::ProviderDefault, None)
        | (AgentExecutionProfileV1::CredentialReference { .. }, Some(_)) => {}
        _ => {
            return Err(map_credential_error(
                ProviderCredentialProfileErrorV1::Unavailable,
            ));
        }
    }
    Ok(PreparedProviderCredential {
        expected_home,
        environment,
    })
}

pub(crate) struct ManagedStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    started_hosts: Arc<StartedHosts>,
    slots: Arc<Mutex<BTreeMap<AgentInteractionSessionIdV1, RuntimeSlot>>>,
    /// Set once this backend has begun to end, and never cleared: from
    /// then on a connection's end leaves its provider to the next backend.
    ending: Arc<std::sync::atomic::AtomicBool>,
    configuration: ManagedStructuredRuntimeConfiguration,
    credential_profiles: Arc<ProviderCredentialProfileRegistry<S>>,
    conversation_service: Arc<AgentConversationService<S>>,
    runtime_registry: Arc<AgentConversationRuntimeRegistry>,
    store: Arc<S>,
    launch_failures: Arc<LaunchFailures>,
}

impl<S> ManagedStructuredRuntimeManager<S>
where
    S: AgentTimelineStore
        + AgentRuntimeTransitionStore
        + DomainStore
        + ProviderCredentialProfileStore
        + 'static,
{
    pub(crate) fn new(
        configuration: ManagedStructuredRuntimeConfiguration,
        credential_profiles: Arc<ProviderCredentialProfileRegistry<S>>,
        conversation_service: Arc<AgentConversationService<S>>,
        runtime_registry: Arc<AgentConversationRuntimeRegistry>,
        store: Arc<S>,
    ) -> Self {
        Self {
            started_hosts: Arc::default(),
            slots: Arc::new(Mutex::new(BTreeMap::new())),
            ending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            configuration,
            credential_profiles,
            conversation_service,
            runtime_registry,
            store,
            launch_failures: Arc::default(),
        }
    }

    pub(crate) fn with_started_hosts(mut self, hosts: Arc<StartedHosts>) -> Self {
        self.started_hosts = hosts;
        self
    }

    /// Counts a new runtime of `binding`'s conversation that failed to start,
    /// and ends its session in the conversation once that holds it. True
    /// then.
    async fn start_failed(&self, binding: &AgentInteractionBindingV1, kind: ErrorKind) -> bool {
        // A signed-out provider can still answer. Keep the login refusal,
        // even when Resume follows two failed automatic starts.
        if kind.is_login_failure() {
            return false;
        }
        self.launch_failures
            .record_failed_start(&self.conversation_service, binding)
            .await
    }

    async fn open_runtime(
        &self,
        request: StructuredProviderOpenRequestV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        self.configuration.new_session_availability()?;
        let (binding, lookup) = self.ensure_binding(&request).await?;
        let settings =
            ProviderTurnSettings::new(request.permission_mode, request.model, request.effort);
        self.open_binding(
            binding,
            settings,
            ManagedLaunchMode::Ensure,
            None,
            LaunchCredential::Found(lookup),
            None,
        )
        .await
    }

    /// The Agent's binding, made when it has none, and how its launch finds
    /// its account: an Agent whose launch committed keeps a forgotten
    /// account, and a new one takes only a registered account.
    async fn ensure_binding(
        &self,
        request: &StructuredProviderOpenRequestV1,
    ) -> Result<(AgentInteractionBindingV1, AccountLookup), Error> {
        validate_request(request)?;
        let agent = self
            .store
            .agent(&request.agent_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(invalid)?;
        if agent.provider_id.as_str() != self.configuration.provider.kind.id() {
            return Err(invalid());
        }
        let binding = match self
            .conversation_service
            .binding_for_agent(&request.agent_id)
            .await
            .map_err(|_| unavailable())?
        {
            Some(binding) => {
                validate_existing_binding(
                    self.configuration.provider.kind.id(),
                    &binding,
                    request,
                )?;
                let lookup = self.launch_lookup(&request.agent_id).await?;
                (binding, lookup)
            }
            None => {
                let binding =
                    initial_binding(&agent, request, &self.configuration.backend_generation)?;
                let binding = self
                    .conversation_service
                    .create(&binding)
                    .await
                    .map_err(|_| unavailable())?;
                (binding, AccountLookup::Registered)
            }
        };
        Ok(binding)
    }

    async fn attach_existing_runtime(
        &self,
        selection: &dure_app::AgentRuntimeSelectionV1,
        binding: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let request = StructuredProviderOpenRequestV1 {
            agent_id: selection.agent_id.clone(),
            execution_profile: selection.execution_profile.clone(),
            provider_conversation_ref: binding.provider_conversation_ref.clone(),
            permission_mode: selection.permission_mode.clone(),
            model: selection.model.clone(),
            effort: selection.effort.clone(),
        };
        validate_request(&request)?;
        validate_existing_binding(self.configuration.provider.kind.id(), binding, &request)?;
        let settings = ProviderTurnSettings::new(
            selection.permission_mode.clone(),
            selection.model.clone(),
            selection.effort.clone(),
        );
        self.open_binding(
            binding.clone(),
            settings,
            ManagedLaunchMode::RecoverExisting,
            Some(selection),
            LaunchCredential::Found(AccountLookup::Bound),
            None,
        )
        .await
    }

    pub(crate) async fn open_replacement_runtime(
        &self,
        request: StructuredProviderOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
    ) -> Result<AgentInteractionBindingV1, Error> {
        self.open_replacement_runtime_at(request, transition, provider_state_environment, None)
            .await
    }

    async fn open_replacement_runtime_at(
        &self,
        mut request: StructuredProviderOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<AgentInteractionBindingV1, Error> {
        self.configuration.new_session_availability()?;
        validate_replacement_request(self.configuration.provider.kind.id(), &request, transition)
            .map_err(Error::without_target)?;
        let prepared_credential = prepared_provider_credential_from_environment(
            self.configuration.provider.kind,
            &request.execution_profile,
            provider_state_environment,
        )
        .map_err(Error::without_target)?;
        let target_runtime = transition_runtime(transition);
        let failed_target = transition_failed_structured_binding(
            self.configuration.provider.kind.id(),
            transition,
        )?;
        request.provider_conversation_ref = replacement_provider_conversation_ref(
            request.provider_conversation_ref.as_deref(),
            failed_target,
        );
        let existing = self
            .conversation_service
            .binding_for_agent(&request.agent_id)
            .await
            .map_err(|_| unavailable())?;
        let binding = match &transition.intent.source_authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                let binding = transition.left_with_another_provider().unwrap_or(binding);
                let existing = existing.ok_or_else(conflict)?;
                if let Some(failed) = failed_target {
                    self.replace_earlier_start(existing, failed, &request, transition)
                        .await?
                } else if is_structured_transition_target(
                    &existing,
                    binding,
                    &request,
                    &target_runtime,
                    transition.intent.target_provider_id(),
                    transition.intent.requested_at_ms,
                ) {
                    existing
                } else if existing == *binding {
                    self.replace_binding(&existing, &request, target_runtime.clone())
                        .await?
                } else {
                    return Err(conflict());
                }
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => match existing {
                Some(existing) => {
                    if let Some(failed) = failed_target {
                        self.replace_earlier_start(existing, failed, &request, transition)
                            .await?
                    } else {
                        // The Agent's earlier Chat may hold another
                        // conversation than the Terminal now runs, as after
                        // `/clear`: the replacement then opens its own
                        // timeline epoch for this one.
                        if existing.agent_id != request.agent_id {
                            return Err(conflict());
                        }
                        if is_native_transition_target(
                            &existing,
                            &request,
                            &target_runtime,
                            transition.intent.requested_at_ms,
                        ) {
                            existing
                        } else {
                            // Another provider's ended when the Agent went to
                            // its terminal, in which it moved here (#2857).
                            let own = self.configuration.provider.kind.id();
                            if existing.provider_id.as_str() == own {
                                self.retire_failed_binding(&existing).await?;
                            }
                            self.replace_binding(&existing, &request, target_runtime.clone())
                                .await?
                        }
                    }
                }
                None => {
                    let agent = self
                        .store
                        .agent(&request.agent_id)
                        .await
                        .map_err(|_| unavailable())?
                        .ok_or_else(invalid)?;
                    let mut binding =
                        initial_binding(&agent, &request, &self.configuration.backend_generation)?;
                    binding.runtime = target_runtime.clone();
                    binding.updated_at_ms = transition.intent.requested_at_ms;
                    self.conversation_service
                        .create(&binding)
                        .await
                        .map_err(|_| unavailable())?
                }
            },
        };
        let settings =
            ProviderTurnSettings::new(request.permission_mode, request.model, request.effort);
        let failed_binding = binding.clone();
        match self
            .open_binding(
                binding,
                settings,
                ManagedLaunchMode::TransitionEnsure,
                None,
                LaunchCredential::Prepared(prepared_credential),
                workspace,
            )
            .await
        {
            Ok(binding) => Ok(binding),
            Err(error) if replacement_failure_is_quiescent(&error) => {
                match self.current_owned_binding(&failed_binding).await {
                    Ok(published) => Err(error.with_failed_binding(published)),
                    Err(_) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn replace_binding(
        &self,
        source: &AgentInteractionBindingV1,
        request: &StructuredProviderOpenRequestV1,
        target: AgentProviderRuntimeFenceV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let replaced_at_ms = now_ms()?.max(source.updated_at_ms);
        // A Chat of another provider goes on here in a conversation of this
        // one (#2857).
        let provider = self.configuration.provider.kind.id();
        let target_provider_id = if source.provider_id.as_str() == provider {
            None
        } else {
            Some(ProviderIdV1::new(provider).map_err(|_| invalid())?)
        };
        let replacement = AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target,
            target_execution_profile: request.execution_profile.clone(),
            provider_conversation_ref: request.provider_conversation_ref.clone(),
            replaced_at_ms,
            target_provider_id,
        };
        self.conversation_service
            .replace_runtime(&replacement)
            .await
            .map_err(|_| conflict())
    }

    async fn prepare_credential(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<PreparedProviderCredential, Error> {
        let prepared = self
            .credential_profiles
            .prepare_for_launch_found(provider_id, execution_profile, lookup)
            .await
            .map_err(|failure| map_credential_error(failure.error).with_detail(failure.detail))?;
        let expected_home = prepared
            .resolved()
            .map(|profile| profile.directory().to_path_buf());
        Ok(PreparedProviderCredential {
            expected_home,
            environment: prepared.environment(),
        })
    }

    async fn probe_login(
        &self,
        prepared: PreparedProviderCredential,
        within: std::time::Duration,
    ) -> Result<bool, Error> {
        let Ok(executable) = self.configuration.provider.current() else {
            return Ok(false);
        };
        crate::codex_structured_connection::confirm_target_login(
            &executable,
            &prepared.environment,
            prepared.expected_home.as_deref(),
            within,
        )
        .await
    }

    /// The login `binding`'s launch runs on.
    async fn launch_credential(
        &self,
        binding: &AgentInteractionBindingV1,
        credential: &LaunchCredential,
    ) -> Result<PreparedProviderCredential, Error> {
        match credential {
            LaunchCredential::Prepared(prepared) => Ok(prepared.clone()),
            LaunchCredential::Found(lookup) => {
                self.prepare_credential(&binding.provider_id, &binding.execution_profile, *lookup)
                    .await
            }
        }
    }

    async fn open_binding(
        &self,
        mut binding: AgentInteractionBindingV1,
        settings: ProviderTurnSettings,
        mut mode: ManagedLaunchMode,
        expected_selection: Option<&dure_app::AgentRuntimeSelectionV1>,
        mut credential: LaunchCredential,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<AgentInteractionBindingV1, Error> {
        if mode == ManagedLaunchMode::RecoverExisting && !self.configuration.supports_new_sessions()
        {
            return Err(recovery_required());
        }
        if mode == ManagedLaunchMode::RecoverExisting
            && self.launch_failures.held(&binding.interaction_session_id)
        {
            return Err(starts_failed());
        }
        loop {
            match self
                .launch_once(
                    binding.clone(),
                    &settings,
                    mode,
                    expected_selection,
                    &credential,
                    workspace,
                )
                .await?
            {
                ManagedLaunchOutcome::Ready(binding) => return Ok(*binding),
                ManagedLaunchOutcome::RetiredExact(cause) => {
                    if mode == ManagedLaunchMode::TransitionEnsure {
                        return Err(recovery_required());
                    }
                    if self.is_active_transition_source(&binding).await? {
                        return Err(conflict());
                    }
                    let retired = binding.clone();
                    binding = self.rotate_failed_binding(&binding).await?;
                    record_replaced(&retired, cause);
                    mode = ManagedLaunchMode::Ensure;
                    // A runtime replaced after its Agent's launch committed
                    // keeps the account the binding names; a start that
                    // never committed is still a new Agent's.
                    if let LaunchCredential::Found(lookup) = &mut credential {
                        *lookup = self.launch_lookup(&binding.agent_id).await?;
                    }
                }
            }
        }
    }

    /// The account lookup `agent_id`'s launch takes. A conversation alone is
    /// no launch: an Agent whose launch committed keeps a forgotten account,
    /// while a new one, or a start that failed or was cut off before it
    /// committed, takes only a registered account (#3202).
    async fn launch_lookup(&self, agent_id: &AgentIdV1) -> Result<AccountLookup, Error> {
        let committed = self
            .store
            .agent_runtime_selection(agent_id)
            .await
            .map_err(|_| unavailable())?
            .is_some();
        Ok(if committed {
            AccountLookup::Bound
        } else {
            AccountLookup::Registered
        })
    }

    async fn is_active_transition_source(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<bool, Error> {
        let transition = self
            .store
            .active_agent_runtime_transition(&binding.agent_id)
            .await
            .map_err(|_| unavailable())?;
        Ok(transition
            .is_some_and(|transition| transition_owns_structured_source(&transition, binding)))
    }

    /// The workspace a runtime of `binding` runs in, and its folder:
    /// `target_workspace` when given, else its Agent's.
    async fn runtime_place(
        &self,
        binding: &AgentInteractionBindingV1,
        for_stop: bool,
        target_workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<(String, PathBuf), Error> {
        let workspace = agent_workspace(self.store.as_ref(), binding).await?;
        let workspace = target_workspace.unwrap_or(&workspace);
        workspace.validate().map_err(|_| invalid())?;
        // A stop goes by the recorded process: a folder that is gone since
        // doesn't keep it running. Only a launch needs the folder (#2639).
        let cwd = match exact_directory(Path::new(&workspace.root_path)) {
            Err(_) if for_stop && !Path::new(&workspace.root_path).exists() => {
                PathBuf::from(&workspace.root_path)
            }
            cwd => cwd?,
        };
        if target_workspace.is_some() && cwd.to_str() != Some(workspace.root_path.as_str()) {
            return Err(conflict());
        }
        Ok((workspace.workspace_id.as_str().to_owned(), cwd))
    }

    /// The slot of `binding`'s conversation, made when it has none.
    async fn slot(&self, binding: &AgentInteractionBindingV1) -> RuntimeSlot {
        let mut slots = self.slots.lock().await;
        Arc::clone(
            slots
                .entry(binding.interaction_session_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(None))),
        )
    }

    async fn launch_once(
        &self,
        binding: AgentInteractionBindingV1,
        settings: &ProviderTurnSettings,
        mode: ManagedLaunchMode,
        expected_selection: Option<&dure_app::AgentRuntimeSelectionV1>,
        credential: &LaunchCredential,
        target_workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<ManagedLaunchOutcome, Error> {
        if let Some(expected) = expected_selection {
            let selection = self
                .store
                .agent_runtime_selection(&binding.agent_id)
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(conflict)?;
            if expected != &selection {
                return Err(conflict());
            }
        }
        let (workspace_id, cwd) = self
            .runtime_place(
                &binding,
                mode == ManagedLaunchMode::RecoverExistingForStop,
                target_workspace,
            )
            .await?;
        let slot = self.slot(&binding).await;
        let mut active = slot.lock().await;
        if let Some(current) = active.as_ref() {
            if current.binding.same_runtime_authority(&binding)
                && current.cwd == cwd
                && current.settings == *settings
            {
                if current.bridge.is_connected() {
                    return Ok(ManagedLaunchOutcome::Ready(Box::new(
                        current.binding.clone(),
                    )));
                }
                let descriptor = current.descriptor.clone();
                let files = current.files.clone();
                stop_lost_provider(&self.configuration, &binding, &descriptor).await?;
                cleanup_runtime_files(&files);
                self.runtime_registry
                    .retire(&binding.interaction_session_id, &binding.runtime)
                    .map_err(|_| unavailable())?;
                active.take();
                return Ok(ManagedLaunchOutcome::RetiredExact(
                    ReplaceCause::ConnectionLost,
                ));
            }
            return Err(conflict());
        }
        let files = runtime_files(&self.configuration, &binding)?;
        let mut started = true;
        let create = async || {
            let prepared = self.launch_credential(&binding, credential).await?;
            make_launch_folder(&files)?;
            let created = create_managed_connection_driver(
                &self.configuration,
                &binding,
                &workspace_id,
                &cwd,
                &files,
                prepared.environment.clone(),
                settings,
            )
            .await
            .map_err(|error| {
                if expected_selection.is_some() {
                    error.after_relaunch(&binding)
                } else {
                    error
                }
            })?;
            Ok::<_, Error>((created, prepared))
        };
        let (created, prepared_credential) = match mode {
            ManagedLaunchMode::Ensure => create().await?,
            ManagedLaunchMode::TransitionEnsure => {
                match managed_create_checkpoint::completed_transition_driver(
                    &self.configuration,
                    &workspace_id,
                    &files,
                )
                .await?
                {
                    Some(descriptor) => {
                        started = false;
                        let prepared = self.launch_credential(&binding, credential).await?;
                        (
                            ManagedConnectionDriverCreateOutcome::Live(Box::new(descriptor), None),
                            prepared,
                        )
                    }
                    None => create().await?,
                }
            }
            ManagedLaunchMode::RecoverExisting | ManagedLaunchMode::RecoverExistingForStop => {
                match reconcile_existing_managed_connection_driver(
                    &self.configuration,
                    &workspace_id,
                    &files,
                )
                .await
                {
                    ManagedConnectionDriverExistingOutcome::Existing(descriptor) => {
                        if mode == ManagedLaunchMode::RecoverExistingForStop
                            && !self.configuration.supports_new_sessions()
                        {
                            return Err(source_busy());
                        }
                        started = false;
                        let prepared = self.launch_credential(&binding, credential).await?;
                        (
                            ManagedConnectionDriverCreateOutcome::Live(descriptor, None),
                            prepared,
                        )
                    }
                    ManagedConnectionDriverExistingOutcome::ReplayPrepared
                        if mode == ManagedLaunchMode::RecoverExisting
                            && self.configuration.supports_new_sessions() =>
                    {
                        create().await?
                    }
                    ManagedConnectionDriverExistingOutcome::ReplayPrepared => {
                        return Err(source_busy());
                    }
                    ManagedConnectionDriverExistingOutcome::NotFound
                    | ManagedConnectionDriverExistingOutcome::Terminal => {
                        cleanup_runtime_files(&files);
                        self.runtime_registry
                            .retire(&binding.interaction_session_id, &binding.runtime)
                            .map_err(|_| unavailable())?;
                        return Ok(ManagedLaunchOutcome::RetiredExact(ReplaceCause::DriverGone));
                    }
                    ManagedConnectionDriverExistingOutcome::RetrySame => {
                        return Err(recovery_pending());
                    }
                }
            }
        };
        let expected_home = prepared_credential.expected_home;
        let ManagedConnectionDriverCreateOutcome::Live(descriptor, spawned_host) = created;
        let descriptor = *descriptor;
        // A tokio instant, as the running provider's patience is
        // (`running_provider_answered`).
        let attach_began = tokio::time::Instant::now();
        let (attached, attach_step) = attach_progress::tracked(AttachStep::Socket, async {
            wait_for_socket(&files.endpoint).await?;
            attach_progress::reached(AttachStep::Attach);
            let attached = self
                .configuration
                .provider
                .kind
                .attach(
                    &binding,
                    &files.endpoint,
                    &cwd,
                    AttachLogin::Serves {
                        home: expected_home.as_deref(),
                        running: !started,
                    },
                    settings,
                    Arc::clone(&self.conversation_service),
                )
                .await?;
            attach_progress::reached(AttachStep::Register);
            if let Err(error) = self
                .runtime_registry
                .register_attached(
                    &self.conversation_service,
                    &attached.binding,
                    Arc::clone(&attached.commands),
                )
                .await
            {
                attached.handler.abort();
                return Err(match error {
                    crate::agent_conversation_api::AgentConversationApiErrorV1::Conflict => {
                        conflict()
                    }
                    _ => unavailable(),
                });
            }
            Ok::<_, Error>(attached)
        })
        .await;
        let AttachedProviderConnection {
            binding,
            connection: bridge,
            handler,
            ..
        } = match attached {
            Ok(attached) => attached,
            Err(mut error) => {
                if error.kind == ErrorKind::LaunchFailed && error.detail.is_none() {
                    error.detail = codex_driver_detail(
                        &self.configuration,
                        &workspace_id,
                        &descriptor.session_id,
                        |session| descriptor.same_generation(session.descriptor()),
                    );
                }
                backend_log::record(event::chat_attach_failed(
                    AgentRef::of(binding.agent_id.as_str()),
                    RuntimeRef::of(&binding.runtime.runtime_generation),
                    ChatProvider::of(binding.provider_id.as_str()),
                    if started {
                        AttachTarget::New
                    } else {
                        AttachTarget::Running
                    },
                    attach_step,
                    error.kind.into(),
                    attach_began.elapsed(),
                ));
                if mode == ManagedLaunchMode::RecoverExisting
                    && error.kind == ErrorKind::LaunchFailed
                {
                    // A provider that was running when this backend came, and
                    // answered, keeps running: stopping it for an attach it
                    // refused cut its turn (#3099) and ended the commands it
                    // started, which Dure can't read, so a quiet one may have
                    // them too (#3100). Recovery attaches again, for a while; a
                    // provider that ended since is replaced then, and one that
                    // never answered (#2512) now.
                    if !started
                        && running_provider_answered(attach_began)
                        && !self.is_idle_older_opencode(&binding, &error).await
                        && self.launch_failures.keeps_running(
                            &binding.interaction_session_id,
                            &binding.runtime.runtime_generation,
                        )
                    {
                        return Err(attach_pending());
                    }
                    stop_exact(&self.configuration, &descriptor).await?;
                    cleanup_runtime_files(&files);
                    self.runtime_registry
                        .retire(&binding.interaction_session_id, &binding.runtime)
                        .map_err(|_| unavailable())?;
                    // Replaying a prepared create already spent one start.
                    // Return its failure to recovery before starting another.
                    if started {
                        if self.start_failed(&binding, error.kind).await {
                            return Err(starts_failed());
                        }
                        return Err(error.after_relaunch(&binding));
                    }
                    return Ok(ManagedLaunchOutcome::RetiredExact(
                        ReplaceCause::AttachFailed,
                    ));
                }
                if matches!(
                    mode,
                    ManagedLaunchMode::Ensure | ManagedLaunchMode::TransitionEnsure
                ) {
                    stop_exact(&self.configuration, &descriptor).await?;
                    cleanup_runtime_files(&files);
                    if mode == ManagedLaunchMode::Ensure {
                        if self.start_failed(&binding, error.kind).await {
                            return Err(starts_failed());
                        }
                        let next = self.rotate_failed_binding(&binding).await?;
                        record_replaced(&binding, ReplaceCause::NewRuntimeFailed);
                        if expected_selection.is_some() {
                            return Err(error.after_relaunch(&next));
                        }
                    }
                }
                return Err(
                    if mode == ManagedLaunchMode::TransitionEnsure
                        && matches!(
                            error.kind,
                            ErrorKind::LaunchFailed | ErrorKind::RuntimeUnavailable
                        )
                    {
                        recovery_required().with_detail(error.detail)
                    } else {
                        error
                    },
                );
            }
        };
        self.started_hosts
            .chat_started(&binding, &descriptor, spawned_host);
        *active = Some(ActiveManagedRuntime {
            binding: binding.clone(),
            cwd,
            descriptor,
            files,
            settings: settings.clone(),
            bridge: Arc::clone(&bridge),
        });
        drop(active);
        if started {
            Arc::clone(&bridge).provider_started();
        }
        self.launch_failures.ready(&binding.interaction_session_id);
        self.watch_connection(Arc::clone(&slot), binding.clone(), bridge, handler);
        Ok(ManagedLaunchOutcome::Ready(Box::new(binding)))
    }

    /// Whether `error` refused an attach to the OpenCode server that Dure
    /// 0.3.93 or older started for `binding`, whose driver speaks no ACP, and
    /// no turn runs there. It has nothing to lose, so it is replaced at once.
    /// It goes in 0.5.0.
    async fn is_idle_older_opencode(
        &self,
        binding: &AgentInteractionBindingV1,
        error: &Error,
    ) -> bool {
        if self.configuration.provider.kind != ManagedProviderKind::OpenCode
            || error.code != "handshake_failed"
        {
            return false;
        }
        let tail = self
            .conversation_service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await;
        matches!(tail, Ok(AgentTimelineReadV1::Page { page }) if page.active_turn.is_none())
    }

    fn watch_connection(
        &self,
        slot: RuntimeSlot,
        binding: AgentInteractionBindingV1,
        bridge: Arc<dyn ManagedProviderConnection>,
        handler: tokio::task::JoinHandle<()>,
    ) {
        let slots = Arc::clone(&self.slots);
        let ending = Arc::clone(&self.ending);
        let configuration = self.configuration.clone();
        let conversation_service = Arc::clone(&self.conversation_service);
        let runtime_registry = Arc::clone(&self.runtime_registry);
        tokio::spawn(async move {
            let _ = handler.await;
            let mut active = slot.lock().await;
            let Some(runtime) = active.as_ref() else {
                return;
            };
            if !runtime.binding.same_runtime_authority(&binding)
                || !Arc::ptr_eq(&runtime.bridge, &bridge)
            {
                return;
            }
            let Some(runtime) = active.take() else {
                return;
            };
            // A connection this backend let go of, or one that ends once
            // this backend has begun to end, leaves its provider to the next
            // backend, files and all. Before, the store closing under a
            // streaming bridge ended it, and this stopped the provider in
            // the middle of its turn (#2467).
            let detached = bridge.detached() || ending.load(std::sync::atomic::Ordering::SeqCst);
            let stopped = !detached
                && stop_lost_provider(&configuration, &binding, &runtime.descriptor)
                    .await
                    .is_ok();
            let _ = runtime_registry.retire(&binding.interaction_session_id, &binding.runtime);
            if stopped {
                cleanup_runtime_files(&runtime.files);
            }
            drop(active);
            let mut slots = slots.lock().await;
            if slots
                .get(&binding.interaction_session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &slot))
                && slot.try_lock().is_ok_and(|active| active.is_none())
            {
                slots.remove(&binding.interaction_session_id);
            }
            drop(slots);
            if !detached {
                let _ = conversation_service.invalidate_runtime(&binding).await;
            }
        });
    }

    /// Marks this backend as ending, before anything of it stops (#2467).
    /// From then on a provider's connection that ends doesn't stop the
    /// provider: the next backend finds it running, or ended, and goes on
    /// from there. A stop that a person or an operation asks for still
    /// stops it.
    pub(crate) fn begin_ending(&self) {
        self.ending.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Lets go of every attached provider before this backend ends
    /// (#2467). Each connection that can closes as a backend that goes
    /// away, all at once, and what reached this backend is stored first;
    /// the providers run on for the next backend. A runtime that an
    /// operation holds, or that is still storing at `deadline`, ends with
    /// the process as before. Each one that leaves messages unstored says
    /// how many.
    pub(crate) async fn detach_for_shutdown(&self, deadline: tokio::time::Instant) {
        let slots: Vec<RuntimeSlot> = self.slots.lock().await.values().cloned().collect();
        let attached = slots
            .iter()
            .filter_map(|slot| {
                let active = slot.try_lock().ok()?;
                let runtime = active.as_ref()?;
                Some((
                    runtime.binding.interaction_session_id.clone(),
                    Arc::clone(&runtime.bridge),
                ))
            })
            .collect::<Vec<_>>();
        let mut detaching = attached
            .iter()
            .filter_map(|(_, bridge)| bridge.detach())
            .collect::<futures_util::stream::FuturesUnordered<_>>();
        let _ = tokio::time::timeout_at(deadline, async {
            while futures_util::StreamExt::next(&mut detaching)
                .await
                .is_some()
            {}
        })
        .await;
        drop(detaching);
        for (session, bridge) in &attached {
            let unhandled = bridge.unhandled();
            if unhandled > 0 {
                backend_log::record(event::messages_not_stored(
                    event::ConversationId::of(session),
                    event::Count(unhandled),
                ));
            }
        }
    }

    async fn rotate_failed_binding(
        &self,
        source: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let published = self.current_owned_binding(source).await?;
        rotate_binding(
            &self.conversation_service,
            &published,
            failed_binding_recovery_runtime(&published),
        )
        .await
    }

    /// Attachment may allocate the exact conversation before a later operation
    /// fails. Recovery follows that publication within the same generation;
    /// it cannot adopt another runtime or forget a committed conversation.
    async fn current_owned_binding(
        &self,
        source: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let current = self
            .conversation_service
            .binding(&source.interaction_session_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(conflict)?;
        if !source.same_runtime_authority(&current)
            || !crate::structured_provider_runtime::replacement_target_conversation_matches(
                source.provider_conversation_ref.as_deref(),
                current.provider_conversation_ref.as_deref(),
                source.binding_revision,
                current.binding_revision,
            )
        {
            return Err(conflict());
        }
        Ok(current)
    }

    async fn stop_replacement(
        &self,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<(), Error> {
        transition.validate().map_err(|_| conflict())?;
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
            &transition.intent.source_authority
        else {
            return Err(conflict());
        };
        if transition.state != AgentRuntimeTransitionStateV1::Admitted
            || binding.provider_id.as_str() != self.configuration.provider.kind.id()
        {
            return Err(conflict());
        }
        let current = self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(conflict)?;
        if current != *binding {
            return Err(conflict());
        }
        // Validate a Codex account switch's target login before stopping the
        // running Chat, so switching to a signed-out login retains the source
        // instead of parking the agent in repair_required (#2816). What
        // Codex says of that login is said to be that login's: the Chat's own
        // fails with the same codes when the stop below needs it (#2662). A
        // folder or record that can't be read says so in its own code.
        if transition.intent.target_interaction_profile
            == dure_app::AgentInteractionProfileV1::StructuredProtocol
            && transition.intent.target_provider_id() == &binding.provider_id
            && transition.intent.target_execution_profile != binding.execution_profile
            && self.configuration.provider.kind == ManagedProviderKind::Codex
        {
            let target = self
                .prepare_credential(
                    &binding.provider_id,
                    &transition.intent.target_execution_profile,
                    AccountLookup::Registered,
                )
                .await
                .map_err(|error| error.retaining_source())?;
            self.probe_login(
                target,
                crate::codex_structured_connection::SWITCH_LOGIN_PROBE,
            )
            .await
            .map_err(|error| error.of_target_login().retaining_source())?;
        }
        // Another provider's Chat (#2857) runs in a folder of its own runtime's
        // and takes over nothing here.
        let target_files = if transition.intent.moves_provider() {
            None
        } else {
            let mut target_binding = binding.clone();
            target_binding.runtime = transition_runtime(transition);
            let files = runtime_files(&self.configuration, &target_binding)?;
            make_launch_folder(&files)?;
            Some(files)
        };
        let stopped = self
            .stop_binding_preserving_files(
                binding,
                transition.intent.source_stop_policy.requires_idle(),
                Some(&transition.intent.target_execution_profile),
            )
            .await?;
        if let Some(target_files) = &target_files
            && let Some(descriptor) = stopped.descriptor.as_ref()
            && resolve_presentation_predecessor(target_files)?.is_none()
        {
            persist_presentation_predecessor(target_files, &presentation_predecessor(descriptor)?)?;
        }
        cleanup_runtime_files(&stopped.files);
        Ok(())
    }

    async fn retire_replacement_runtime(
        &self,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<AgentRuntimeReplacementAuthorityV1, Error> {
        transition.validate().map_err(|_| conflict())?;
        let Some(authority) = transition.replacement_authority.as_ref() else {
            return Err(conflict());
        };
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: failed } = &authority.0
        else {
            return Err(conflict());
        };
        if failed.provider_id.as_str() != self.configuration.provider.kind.id() {
            return Err(conflict());
        }
        let current = self
            .conversation_service
            .binding(&failed.interaction_session_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(conflict)?;
        let target = failed_binding_recovery_runtime(failed);
        if is_exact_failed_target_successor(
            &current,
            failed,
            &target,
            &transition.intent.target_execution_profile,
        ) {
            return Ok(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current },
            ));
        }
        if current != *failed {
            return Err(conflict());
        }
        self.retire_failed_binding_at(failed, transition.replacement_workspace.as_ref())
            .await?;
        let request = StructuredProviderOpenRequestV1 {
            agent_id: failed.agent_id.clone(),
            execution_profile: transition.intent.target_execution_profile.clone(),
            provider_conversation_ref: failed.provider_conversation_ref.clone(),
            permission_mode: transition.intent.effective_permission_mode(),
            model: None,
            effort: None,
        };
        let replacement = self
            .replace_binding(failed, &request, target.clone())
            .await?;
        if !is_exact_failed_target_successor(
            &replacement,
            failed,
            &target,
            &transition.intent.target_execution_profile,
        ) {
            return Err(conflict());
        }
        Ok(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: replacement,
            },
        ))
    }

    /// Replaces `failed`, which an earlier attempt of the transition started,
    /// unless this attempt did already. Nobody may have seen that start end, as
    /// when the backend ended in it, so what it left is stopped first.
    async fn replace_earlier_start(
        &self,
        existing: AgentInteractionBindingV1,
        failed: &AgentInteractionBindingV1,
        request: &StructuredProviderOpenRequestV1,
        transition: &AgentRuntimeTransitionRecordV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let target = transition_runtime(transition);
        let profile = &request.execution_profile;
        if is_exact_failed_target_successor(&existing, failed, &target, profile) {
            return Ok(existing);
        }
        // Seen again since it was recorded, it is the same start.
        if !existing.same_history_authority(failed) {
            return Err(conflict());
        }
        self.retire_failed_binding_at(&existing, transition.replacement_workspace.as_ref())
            .await?;
        self.replace_binding(&existing, request, target).await
    }

    async fn retire_failed_binding(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), Error> {
        self.retire_failed_binding_at(binding, None).await
    }

    async fn retire_failed_binding_at(
        &self,
        binding: &AgentInteractionBindingV1,
        workspace: Option<&dure_app::WorkspaceRecordV1>,
    ) -> Result<(), Error> {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(&binding.interaction_session_id).map(Arc::clone)
        };
        if let Some(slot) = slot.as_ref() {
            let mut active = slot.lock().await;
            if let Some(runtime) = active.as_ref() {
                // Its conversation may have a name since it started.
                if !runtime.binding.same_runtime_authority(binding) {
                    return Err(conflict());
                }
                stop_exact(&self.configuration, &runtime.descriptor).await?;
                cleanup_runtime_files(&runtime.files);
                self.runtime_registry
                    .retire(&binding.interaction_session_id, &binding.runtime)
                    .map_err(|_| unavailable())?;
                active.take();
            }
        }
        let agent = self
            .store
            .agent(&binding.agent_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(invalid)?;
        let files = runtime_files(&self.configuration, binding)?;
        match claim_managed_connection_driver_for_stop(
            &self.configuration,
            workspace.map_or(agent.workspace_id.as_str(), |workspace| {
                workspace.workspace_id.as_str()
            }),
            &files,
        )
        .await
        {
            ManagedConnectionDriverStopTargetOutcome::Existing(descriptor) => {
                stop_exact(&self.configuration, &descriptor).await?;
            }
            ManagedConnectionDriverStopTargetOutcome::NotFound
            | ManagedConnectionDriverStopTargetOutcome::Terminal => {}
            ManagedConnectionDriverStopTargetOutcome::RetrySame => return Err(stop_failed()),
        }
        cleanup_runtime_files(&files);
        let _ = self
            .runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime);
        if let Some(slot) = slot.as_ref() {
            self.remove_empty_slot(binding, slot).await;
        }
        Ok(())
    }

    async fn stop_binding(
        &self,
        binding: &AgentInteractionBindingV1,
        require_idle: bool,
    ) -> Result<StructuredStop, Error> {
        let stopped = self
            .stop_binding_preserving_files(binding, require_idle, None)
            .await?;
        cleanup_runtime_files(&stopped.files);
        Ok(StructuredStop::new(
            stopped.outcome,
            stopped.descriptor.as_ref(),
        ))
    }

    /// Stops `binding`'s runtime and keeps its files. `next_login` is the
    /// login the Chat goes on with when this stop is a switch's.
    async fn stop_binding_preserving_files(
        &self,
        binding: &AgentInteractionBindingV1,
        require_idle: bool,
        next_login: Option<&AgentExecutionProfileV1>,
    ) -> Result<StoppedManagedRuntime, Error> {
        if !require_idle {
            return self.stop_current_binding_preserving_files(binding).await;
        }
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(&binding.interaction_session_id).map(Arc::clone)
        };
        let needs_launch = match slot.as_ref() {
            Some(slot) => slot.lock().await.is_none(),
            None => true,
        };
        if needs_launch {
            let settings = self
                .selected_settings(binding)
                .await
                .map_err(Error::retaining_source)?;
            let probe = self
                .launch_once(
                    binding.clone(),
                    &settings,
                    ManagedLaunchMode::RecoverExistingForStop,
                    None,
                    &LaunchCredential::Found(AccountLookup::Bound),
                    None,
                )
                .await;
            if let Err(error) = &probe
                && let Some(home) = self.left_login_home(binding, error, next_login).await
            {
                return self.stop_left_login_source(binding, &settings, &home).await;
            }
            let probe = probe.map_err(Error::retaining_source)?;
            let launched = match probe {
                ManagedLaunchOutcome::Ready(launched) => *launched,
                ManagedLaunchOutcome::RetiredExact(_) => {
                    let files = runtime_files(&self.configuration, binding)?;
                    let _ = self
                        .runtime_registry
                        .retire(&binding.interaction_session_id, &binding.runtime);
                    return Ok(StoppedManagedRuntime {
                        outcome: ManagedStopOutcome::AlreadyExited,
                        descriptor: None,
                        files,
                    });
                }
            };
            if !launched.same_runtime_authority(binding) {
                return Err(conflict());
            }
        }
        let slot = {
            let slots = self.slots.lock().await;
            Arc::clone(
                slots
                    .get(&binding.interaction_session_id)
                    .ok_or_else(unavailable)?,
            )
        };
        let mut active = slot.lock().await;
        let runtime = active.as_ref().ok_or_else(conflict)?;
        if !runtime.binding.same_runtime_authority(binding) {
            return Err(conflict());
        }
        let outcome = match self
            .drain_and_stop(binding, runtime.bridge.as_ref(), &runtime.descriptor)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                runtime.bridge.cancel_drain();
                drop(active);
                let _ = self.conversation_service.invalidate_runtime(binding).await;
                return Err(error);
            }
        };
        let stopped = StoppedManagedRuntime {
            outcome,
            descriptor: Some(runtime.descriptor.clone()),
            files: runtime.files.clone(),
        };
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| unavailable())?;
        active.take();
        drop(active);
        let mut slots = self.slots.lock().await;
        if slots
            .get(&binding.interaction_session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &slot))
        {
            slots.remove(&binding.interaction_session_id);
        }
        Ok(stopped)
    }

    /// The turn settings `binding`'s Agent has selected.
    async fn selected_settings(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<ProviderTurnSettings, Error> {
        let selection = self
            .store
            .agent_runtime_selection(&binding.agent_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(invalid)?;
        Ok(ProviderTurnSettings::new(
            selection.permission_mode,
            selection.model,
            selection.effort,
        ))
    }

    /// Stops `descriptor`, the provider `bridge` is connected to, once the
    /// bridge has drained idle and `binding` is still its conversation's
    /// runtime. When it doesn't stop, the caller cancels or lets go of the
    /// drain.
    async fn drain_and_stop(
        &self,
        binding: &AgentInteractionBindingV1,
        bridge: &dyn ManagedProviderConnection,
        descriptor: &SessionDescriptor,
    ) -> Result<ManagedStopOutcome, Error> {
        if !bridge.begin_idle_drain().await {
            return Err(source_busy());
        }
        // Draining reconciles provider state. The first persisted conversation
        // can be published during that await; an admitted empty source may no
        // longer describe what would be stopped. Preserve it for fresh admission.
        let current = self
            .conversation_service
            .binding(&binding.interaction_session_id)
            .await;
        if !matches!(current, Ok(Some(ref current)) if current == binding) {
            return Err(conflict());
        }
        stop_selected_source_exact(&self.configuration, descriptor).await
    }

    /// The folder of `binding`'s own login when a switch to `next_login`
    /// may stop its driver without that login, which failed with `error`
    /// (#2662). Recovery leaves such a Chat unattached for a switch to take
    /// on (agent_runtime_recovery). Only a switch to another login may: any
    /// other stop would start the Chat on that login again. And only while
    /// the login's folder is in place: the provider keeps the conversation's
    /// history there, so without it no login can continue the conversation,
    /// and the running driver is its only live copy.
    async fn left_login_home(
        &self,
        binding: &AgentInteractionBindingV1,
        error: &Error,
        next_login: Option<&AgentExecutionProfileV1>,
    ) -> Option<PathBuf> {
        if !error.kind.is_login_failure()
            || !next_login.is_some_and(|next| *next != binding.execution_profile)
        {
            return None;
        }
        self.credential_profiles
            .bound_folder(&binding.provider_id, &binding.execution_profile)
            .await
    }

    /// Stops the driver of a source whose own login failed, for a switch
    /// that leaves that login behind (#2662). Its Hmux session names the
    /// driver, whatever login it runs on, so this attaches without the login
    /// ([`AttachLogin::StopsOnly`]). That connection never becomes the
    /// Chat's runtime: it is not registered, put in the slot or watched, so
    /// no turn or queued prompt reaches it, and the slot stays locked and
    /// empty until this is done. A stop that doesn't happen lets go of it,
    /// and the provider runs on, unattached, as it was. `home` is the
    /// login's own folder.
    async fn stop_left_login_source(
        &self,
        binding: &AgentInteractionBindingV1,
        settings: &ProviderTurnSettings,
        home: &Path,
    ) -> Result<StoppedManagedRuntime, Error> {
        let slot = self.slot(binding).await;
        let active = slot.lock().await;
        if active.is_some() {
            return Err(conflict());
        }
        let files = runtime_files(&self.configuration, binding)?;
        let attached = self
            .attach_only_to_stop(binding, settings, &files, home)
            .await
            .map_err(Error::retaining_source)?;
        let stopped = match attached {
            None => Ok((None, ManagedStopOutcome::AlreadyExited)),
            Some((descriptor, attached)) => self
                .stop_or_let_go(binding, &descriptor, attached)
                .await
                .map(|outcome| (Some(descriptor), outcome)),
        };
        drop(active);
        self.remove_empty_slot(binding, &slot).await;
        let (descriptor, outcome) = stopped?;
        Ok(StoppedManagedRuntime {
            descriptor,
            outcome,
            files,
        })
    }

    /// Stops `descriptor`'s driver through a connection attached only for
    /// that, or lets go of the connection and leaves the driver running.
    async fn stop_or_let_go(
        &self,
        binding: &AgentInteractionBindingV1,
        descriptor: &SessionDescriptor,
        attached: AttachedProviderConnection,
    ) -> Result<ManagedStopOutcome, Error> {
        let stopped = if attached.binding.same_runtime_authority(binding) {
            self.drain_and_stop(binding, attached.connection.as_ref(), descriptor)
                .await
        } else {
            Err(conflict())
        };
        if stopped.is_err() {
            // An ACP agent and Pi can't detach: their connection simply ends
            // here, and no watcher stops them for it.
            if let Some(detach) = attached.connection.detach() {
                let _ = tokio::time::timeout(LET_GO_LIMIT, detach).await;
            }
            attached.handler.abort();
        }
        stopped
    }

    /// Attaches to `binding`'s driver only to stop it
    /// ([`AttachLogin::StopsOnly`] on the login's folder `home`), with what
    /// it runs on now: `None` when none runs, so nothing needs stopping.
    async fn attach_only_to_stop(
        &self,
        binding: &AgentInteractionBindingV1,
        settings: &ProviderTurnSettings,
        files: &RuntimeFiles,
        home: &Path,
    ) -> Result<Option<(SessionDescriptor, AttachedProviderConnection)>, Error> {
        let (workspace_id, cwd) = self.runtime_place(binding, true, None).await?;
        let descriptor = match reconcile_existing_managed_connection_driver(
            &self.configuration,
            &workspace_id,
            files,
        )
        .await
        {
            ManagedConnectionDriverExistingOutcome::Existing(descriptor) => {
                // As for a checked stop: the switch's target couldn't start.
                if !self.configuration.supports_new_sessions() {
                    return Err(source_busy());
                }
                *descriptor
            }
            ManagedConnectionDriverExistingOutcome::NotFound
            | ManagedConnectionDriverExistingOutcome::Terminal => return Ok(None),
            ManagedConnectionDriverExistingOutcome::ReplayPrepared => {
                return Err(source_busy());
            }
            ManagedConnectionDriverExistingOutcome::RetrySame => {
                return Err(recovery_pending());
            }
        };
        wait_for_socket(&files.endpoint).await?;
        let attached = self
            .configuration
            .provider
            .kind
            .attach(
                binding,
                &files.endpoint,
                &cwd,
                AttachLogin::StopsOnly { home },
                settings,
                Arc::clone(&self.conversation_service),
            )
            .await?;
        Ok(Some((descriptor, attached)))
    }

    async fn stop_current_binding_preserving_files(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<StoppedManagedRuntime, Error> {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(&binding.interaction_session_id).map(Arc::clone)
        };
        if let Some(slot) = slot.as_ref() {
            let mut active = slot.lock().await;
            if let Some(runtime) = active.as_ref() {
                if !runtime.binding.same_runtime_authority(binding) {
                    return Err(conflict());
                }
                let outcome =
                    stop_selected_source_exact(&self.configuration, &runtime.descriptor).await?;
                let stopped = StoppedManagedRuntime {
                    outcome,
                    descriptor: Some(runtime.descriptor.clone()),
                    files: runtime.files.clone(),
                };
                self.runtime_registry
                    .retire(&binding.interaction_session_id, &binding.runtime)
                    .map_err(|_| unavailable())?;
                active.take();
                drop(active);
                self.remove_empty_slot(binding, slot).await;
                return Ok(stopped);
            }
        }

        let agent = self
            .store
            .agent(&binding.agent_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(invalid)?;
        let files = runtime_files(&self.configuration, binding)?;
        let (descriptor, outcome) = match claim_managed_connection_driver_for_stop(
            &self.configuration,
            agent.workspace_id.as_str(),
            &files,
        )
        .await
        {
            ManagedConnectionDriverStopTargetOutcome::Existing(descriptor) => {
                let outcome = stop_selected_source_exact(&self.configuration, &descriptor).await?;
                (Some(*descriptor), outcome)
            }
            ManagedConnectionDriverStopTargetOutcome::NotFound
            | ManagedConnectionDriverStopTargetOutcome::Terminal => {
                (None, ManagedStopOutcome::AlreadyExited)
            }
            ManagedConnectionDriverStopTargetOutcome::RetrySame => return Err(stop_failed()),
        };
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| unavailable())?;
        if let Some(slot) = slot.as_ref() {
            self.remove_empty_slot(binding, slot).await;
        }
        Ok(StoppedManagedRuntime {
            descriptor,
            files,
            outcome,
        })
    }

    async fn remove_empty_slot(&self, binding: &AgentInteractionBindingV1, slot: &RuntimeSlot) {
        let mut slots = self.slots.lock().await;
        if slots
            .get(&binding.interaction_session_id)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
            && slot.try_lock().is_ok_and(|active| active.is_none())
        {
            slots.remove(&binding.interaction_session_id);
        }
    }

    pub(crate) async fn live_generation(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<Generation> {
        let slot = self
            .slots
            .lock()
            .await
            .get(&binding.interaction_session_id)
            .cloned()?;
        let active = slot.try_lock().ok()?;
        let runtime = active.as_ref()?;
        if !runtime.binding.same_runtime_authority(binding) || !runtime.bridge.is_connected() {
            return None;
        }
        Some(Generation::from_descriptor(&runtime.descriptor))
    }

    /// The binding of this manager's live runtime that runs in this exact
    /// Hmux Session generation. A slot that is busy launching or stopping
    /// cannot say, so it does not count.
    async fn hosted_binding(
        &self,
        session: &WorkflowSessionGenerationV1,
    ) -> Option<AgentInteractionBindingV1> {
        let slots: Vec<RuntimeSlot> = self.slots.lock().await.values().cloned().collect();
        slots.iter().find_map(|slot| {
            let active = slot.try_lock().ok()?;
            let runtime = active.as_ref()?;
            runs_session_generation(&runtime.descriptor, session).then(|| runtime.binding.clone())
        })
    }

    /// What the provider of `binding`'s exact live runtime reports doing.
    /// `None` when this backend hasn't attached it, as after a restart, its
    /// slot is busy launching or stopping, or its connection is gone, which
    /// leaves a turn it recorded unended: the idle-only stop decides.
    async fn source_activity(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Option<AgentActivityEvidence> {
        let slot = self
            .slots
            .lock()
            .await
            .get(&binding.interaction_session_id)
            .map(Arc::clone)?;
        let bridge = {
            let active = slot.try_lock().ok()?;
            let runtime = active.as_ref()?;
            runtime
                .binding
                .same_runtime_authority(binding)
                .then(|| Arc::clone(&runtime.bridge))?
        };
        if !bridge.is_connected() {
            return None;
        }
        bridge.activity().await
    }

    /// Whether `binding`'s exact live runtime takes a pick of its model and
    /// effort with its next turn. `false` when this backend hasn't attached
    /// it, or its slot is busy launching or stopping.
    async fn takes_turn_settings(&self, binding: &AgentInteractionBindingV1) -> bool {
        let Some(slot) = self
            .slots
            .lock()
            .await
            .get(&binding.interaction_session_id)
            .map(Arc::clone)
        else {
            return false;
        };
        let Ok(active) = slot.try_lock() else {
            return false;
        };
        active.as_ref().is_some_and(|runtime| {
            runtime.binding.same_runtime_authority(binding) && runtime.bridge.takes_turn_settings()
        })
    }

    /// Starts every later turn of `binding`'s exact live runtime with
    /// `settings`, which it then runs with: a later attach of the same
    /// runtime expects the committed selection. Only the model and effort
    /// change in place.
    async fn take_turn_settings(
        &self,
        binding: &AgentInteractionBindingV1,
        settings: &ProviderTurnSettings,
    ) -> bool {
        let Some(slot) = self
            .slots
            .lock()
            .await
            .get(&binding.interaction_session_id)
            .map(Arc::clone)
        else {
            return false;
        };
        let mut active = slot.lock().await;
        let Some(runtime) = active.as_mut() else {
            return false;
        };
        if !runtime.binding.same_runtime_authority(binding)
            || runtime.settings.permission_mode != settings.permission_mode
            || !runtime.bridge.take_turn_settings(settings)
        {
            return false;
        }
        runtime.settings = settings.clone();
        true
    }

    /// The Session ID the managed create checkpoint of `binding`'s exact
    /// runtime gives its relay, whether or not this manager has attached it.
    fn recorded_relay_session(&self, binding: &AgentInteractionBindingV1) -> Option<String> {
        let files = runtime_files(&self.configuration, binding).ok()?;
        recorded_relay_session(&files).ok()
    }
}

fn presentation_predecessor(
    descriptor: &SessionDescriptor,
) -> Result<PresentationCheckpointPredecessor, Error> {
    let channel_epoch = descriptor
        .channel_epoch
        .parse::<u64>()
        .map_err(|_| conflict())?;
    PresentationCheckpointPredecessor::new(
        &descriptor.session_id,
        &descriptor.runner_principal,
        &descriptor.runner_instance,
        channel_epoch,
        &descriptor.host_instance_id,
        &descriptor.terminal_epoch,
    )
    .map_err(|_| conflict())
}

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

async fn rotate_binding<S: AgentTimelineStore + 'static>(
    service: &AgentConversationService<S>,
    source: &AgentInteractionBindingV1,
    target: AgentProviderRuntimeFenceV1,
) -> Result<AgentInteractionBindingV1, Error> {
    service
        .replace_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target,
            target_execution_profile: source.execution_profile.clone(),
            provider_conversation_ref: source.provider_conversation_ref.clone(),
            replaced_at_ms: now_ms()?.max(source.updated_at_ms),
            target_provider_id: None,
        })
        .await
        .map_err(|_| unavailable())
}

fn now_ms() -> Result<i64, Error> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| unavailable())?;
    i64::try_from(duration.as_millis()).map_err(|_| unavailable())
}

fn map_credential_error(source: ProviderCredentialProfileErrorV1) -> Error {
    match source {
        ProviderCredentialProfileErrorV1::StaleGeneration => error(
            ErrorKind::CredentialStale,
            "managed_provider_credential_stale",
        ),
        ProviderCredentialProfileErrorV1::Unavailable => error(
            ErrorKind::CredentialUnavailable,
            "managed_provider_credential_unavailable",
        ),
        _ => unavailable(),
    }
}

fn transition_failed_structured_binding<'a>(
    provider_id: &str,
    transition: &'a AgentRuntimeTransitionRecordV1,
) -> Result<Option<&'a AgentInteractionBindingV1>, Error> {
    transition.validate().map_err(|_| conflict())?;
    // Another provider's Chat is replaced as the source of a move is.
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
                && binding.provider_id.as_str() == provider_id
                && transition
                    .intent
                    .target_conversation_plan()
                    .as_option()
                    .is_none_or(|expected| {
                        binding.provider_conversation_ref.as_deref() == Some(expected)
                    }) =>
        {
            Ok(Some(binding))
        }
        Some(AgentRuntimeBindingAuthorityV1::NativeCli { .. }) | None => Ok(None),
        Some(_) => Err(conflict()),
    }
}

fn replacement_failure_is_quiescent(error: &Error) -> bool {
    matches!(
        error.kind,
        ErrorKind::RequestInvalid
            | ErrorKind::CredentialUnavailable
            | ErrorKind::CredentialStale
            | ErrorKind::RuntimeConflict
            | ErrorKind::ExplicitRecoveryRequired
    )
}

pub(crate) fn error(kind: ErrorKind, code: &'static str) -> Error {
    Error::new(kind, code)
}

fn invalid() -> Error {
    error(
        ErrorKind::RequestInvalid,
        "managed_provider_request_invalid",
    )
}

fn source_busy() -> Error {
    error(ErrorKind::SourceBusy, "managed_provider_source_busy")
}

fn recovery_pending() -> Error {
    error(
        ErrorKind::RuntimeUnavailable,
        "managed_provider_recovery_pending",
    )
}

/// An attach to a provider that runs a turn failed: the provider keeps
/// running, and recovery attaches again.
fn attach_pending() -> Error {
    error(
        ErrorKind::RuntimeUnavailable,
        "managed_provider_attach_pending",
    )
}

/// The conversation's new runtimes stopped starting
/// ([`LaunchFailures`]): none starts for a while.
fn starts_failed() -> Error {
    error(ErrorKind::ExplicitRecoveryRequired, STARTS_FAILED)
}

pub(crate) const RECOVERY_REQUIRED: &str = "managed_provider_recovery_required";

/// Hmux refused the runtime's creation, whose exact request is repeated.
pub(crate) const CREATE_REJECTED: &str = "managed_provider_managed_create_rejected";

fn recovery_required() -> Error {
    error(ErrorKind::ExplicitRecoveryRequired, RECOVERY_REQUIRED)
}

fn stop_failed() -> Error {
    error(ErrorKind::StopFailed, "managed_provider_stop_failed")
}

/// Notes in the backend's log that `retired`'s runtime was replaced, and why.
/// Stops `binding`'s provider, whose connection ended while this backend
/// ran and wasn't handed on, and logs whether it still ran (#3099): a lost
/// connection to a running provider ends its turn and its commands. No log
/// or rig has shown one yet; reattaching to it would need recovery to be
/// asked from here.
async fn stop_lost_provider(
    configuration: &ManagedStructuredRuntimeConfiguration,
    binding: &AgentInteractionBindingV1,
    descriptor: &SessionDescriptor,
) -> Result<(), Error> {
    let found = stop_exact_found(configuration, descriptor).await;
    backend_log::record(event::chat_connection_lost(
        AgentRef::of(binding.agent_id.as_str()),
        RuntimeRef::of(&binding.runtime.runtime_generation),
        ChatProvider::of(binding.provider_id.as_str()),
        match &found {
            Ok(ManagedStopOutcome::Stopped) => LostProvider::Stopped,
            Ok(ManagedStopOutcome::AlreadyExited) => LostProvider::Ended,
            Err(_) => LostProvider::StopFailed,
        },
    ));
    found.map(|_| ())
}

fn record_replaced(retired: &AgentInteractionBindingV1, cause: ReplaceCause) {
    backend_log::record(event::chat_runtime_replaced(
        AgentRef::of(retired.agent_id.as_str()),
        RuntimeRef::of(&retired.runtime.runtime_generation),
        ChatProvider::of(retired.provider_id.as_str()),
        cause,
    ));
}

#[cfg(test)]
#[path = "managed_structured_runtime/tests.rs"]
mod tests;

#[cfg(test)]
mod allocation_tests;
#[cfg(test)]
mod move_availability_tests;

#[cfg(test)]
mod antigravity_tests;
#[cfg(test)]
mod conformance_support;
#[cfg(all(test, windows))]
mod login_check_tests;
#[cfg(test)]
mod opencode_tests;
#[cfg(test)]
mod pi_tests;
#[cfg(test)]
mod provider_move_tests;
