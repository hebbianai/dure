//! Disposable backend and runtime fixtures shared by the service tests.

pub(crate) mod goal_provider_smoke;
#[cfg(unix)]
pub(crate) mod held_chat;
mod launch;
mod prompt;
pub(crate) mod rehost;
mod requests;
mod structured;

use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_TIMELINE_SCHEMA_VERSION_V1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseIntentV1, AgentRuntimeReplacementAuthorityUpdateV1,
    AgentRuntimeReplacementAuthorityV1, AgentRuntimeReplacementV1, AgentRuntimeSelectionV1,
    AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1, AgentTimelineEpochV1,
    ContributionIdV2, DelegateOnceTaskSpecV1, OperationIdV1,
    PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1, ProjectRecordV1, SessionBindingRecordV1,
    WorkflowCoordinatorBindingV1, WorkflowLimitMenuDismissFutureV1,
    WorkflowLimitMenuDismissOutcomeV1, WorkflowPromptActivityFailureV1,
    WorkflowPromptActivityFutureV1, WorkflowPromptDeliveryEvidenceV1,
    WorkflowPromptDeliveryFailureV1, WorkflowPromptDeliveryFutureV1,
    WorkflowSessionLaunchFailureV1, WorkflowSessionLaunchFutureV1, WorkflowSessionLaunchReceiptV1,
    WorkspaceRecordV1,
};
use dure_app::{AgentRuntimeCloseStore, AgentRuntimeTransitionStore, AgentTimelineStore};
use hmux_client::recovery_journal::managed_create_ledger::{
    ManagedCreateLedgerState, managed_rehost_recipe, reserve, reserve_with_rehost_recipe,
};
use hmux_client::{
    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, MANAGED_STOP_BROKER_SUBCOMMAND,
    MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt, ManagedCreateRequest,
    ManagedRehostRecipe, ManagedRehostSourceRecipe, ManagedStopOutcome, ProcessDescriptor,
    ProviderStateEnvironment,
};
use tempfile::TempDir;

use super::*;
use crate::fixture_executable::write_fixture_executable;

pub(crate) use dure_provider_runtime::fixture_store::sql;
pub(crate) use {launch::*, prompt::*, requests::*, structured::*};

/// The process's own home, which only a QA runner's own may be written to: a
/// test run by hand would write to the person's.
pub(crate) fn disposable_home() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").is_some());
    assert!(
        home.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dure-control-plane-qa-home-"),
        "run it through scripts/qa/hmux-control-plane-smoke.mjs"
    );
    home
}

/// Records that the Agent hibernated and nothing has woken it.
pub(crate) async fn put_to_rest(
    state: &ServiceState,
    agent: &AgentIdV1,
    operation: &str,
) -> AgentRuntimeTransitionRecordV1 {
    let asleep = stop_for_replacement(state, agent, operation, true).await;
    assert!(asleep.is_dormant(), "{asleep:?}");
    asleep
}

pub(crate) async fn stop_for_replacement(
    state: &ServiceState,
    agent: &AgentIdV1,
    operation: &str,
    deferred: bool,
) -> AgentRuntimeTransitionRecordV1 {
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = crate::agent_runtime_projection::read_from(&state.store, agent)
        .await
        .unwrap()
    else {
        panic!("expected a stable agent before rest");
    };
    let source = *selection;
    let source_authority = *authority;
    let requested_at_ms = source.updated_at_ms.max(20);
    let conversation = source_authority
        .provider_conversation_ref()
        .map(str::to_owned);
    let operation_id = OperationIdV1::new(operation).unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: format!("{operation}-key"),
        target_interaction_profile: source.interaction_profile,
        target_execution_profile: source.execution_profile.clone(),
        source,
        source_authority,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
            conversation,
        )
        .unwrap(),
        target_launch_selection: (!deferred).then(|| dure_app::AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse("high").unwrap()),
            permission_mode: None,
        }),
        workspace_move: None,
        requested_at_ms,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    if deferred {
        state
            .store
            .admit_deferred_agent_runtime_transition(&intent)
            .await
            .unwrap();
    } else {
        state
            .store
            .admit_agent_runtime_transition(&intent)
            .await
            .unwrap();
    }
    state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: requested_at_ms + 1,
        })
        .await
        .unwrap()
}

/// Transcript roots no fixture writes to.
pub(crate) fn no_transcripts() -> dure_agent_transcripts::TranscriptLocations {
    dure_agent_transcripts::TranscriptLocations {
        roots: dure_provider_profile::transcript::TranscriptRoots::resolve(
            Path::new("/nonexistent-home"),
            |_| None,
        ),
        home: None,
    }
}

pub(crate) async fn fixture(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    fixture_with_delivery(outcomes, vec![DeliveryOutcome::Succeed]).await
}

// Real-provider goal QA reuses the same canonical backend fixture and replaces
// its conversation service with the managed provider runtime.
pub(crate) async fn goal_runtime_fixture() -> (TempDir, ServiceState) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    (root, state)
}

pub(crate) async fn reopen_goal_runtime_fixture(
    state: &ServiceState,
    database: &std::path::Path,
) -> ServiceState {
    let (mut reopened, _) = reopen_fixture_service_state(state, database).await;
    reopened.descriptor.generation = "local-v1-11111111111111111111111111111111".into();
    make_fixture_mutation_authority(&mut reopened);
    reopened
}

pub(crate) async fn fixture_with_delivery(
    outcomes: Vec<LaunchOutcome>,
    delivery_outcomes: Vec<DeliveryOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, state, launcher, deliverer, _) = fixture_with_observation(
        outcomes,
        delivery_outcomes,
        vec![ActivityOutcome::Observed("9")],
    )
    .await;
    (root, state, launcher, deliverer)
}

pub(crate) async fn fixture_with_observation(
    outcomes: Vec<LaunchOutcome>,
    delivery_outcomes: Vec<DeliveryOutcome>,
    activity_outcomes: Vec<ActivityOutcome>,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    FakePromptDeliverer,
    FakePromptActivityObserver,
) {
    fixture_with_source_authority(
        outcomes,
        delivery_outcomes,
        activity_outcomes,
        HmuxPermissionMode::Default,
        "coordinator-terminal",
    )
    .await
}

/// The file in the fixture's discovery root that its `hmux` prints for each
/// Host pass probe batch, while it exists.
pub(crate) const PROBE_RECEIPT: &str = "probe-batch-receipt.json";

/// The `stop_patience` of a backend whose fake Host never says how a stop
/// ended: asking it again for the product's ten seconds only passes time.
pub(crate) const UNKNOWN_STOP_PATIENCE: std::time::Duration = std::time::Duration::from_millis(250);

pub(crate) async fn fixture_with_source_authority(
    outcomes: Vec<LaunchOutcome>,
    delivery_outcomes: Vec<DeliveryOutcome>,
    activity_outcomes: Vec<ActivityOutcome>,
    permission_mode: HmuxPermissionMode,
    terminal_epoch: &str,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    FakePromptDeliverer,
    FakePromptActivityObserver,
) {
    fixture_with_source_launch_authority(
        outcomes,
        delivery_outcomes,
        activity_outcomes,
        permission_mode,
        terminal_epoch,
        SourceLaunchAuthorityFixture::default(),
    )
    .await
}

pub(crate) struct SourceLaunchAuthorityFixture {
    pub(crate) include_rehost_recipe: bool,
    pub(crate) source_provider_id: &'static str,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) launch_reference: Option<String>,
    pub(crate) launch_profile_directory_name: Option<String>,
    pub(crate) conversation_id: Option<String>,
    pub(crate) credential_reference_id: Option<String>,
    pub(crate) provider_state_environment: ProviderStateEnvironment,
    pub(crate) agent_provider_id: ProviderIdV1,
}

impl Default for SourceLaunchAuthorityFixture {
    fn default() -> Self {
        Self {
            include_rehost_recipe: false,
            source_provider_id: "codex",
            agent_id: AgentIdV1::new("coordinator-1").unwrap(),
            launch_reference: None,
            launch_profile_directory_name: None,
            conversation_id: None,
            credential_reference_id: None,
            provider_state_environment: ProviderStateEnvironment::default(),
            agent_provider_id: ProviderIdV1::new("provider.codex").unwrap(),
        }
    }
}

pub(crate) async fn fixture_with_source_launch_authority(
    outcomes: Vec<LaunchOutcome>,
    delivery_outcomes: Vec<DeliveryOutcome>,
    activity_outcomes: Vec<ActivityOutcome>,
    permission_mode: HmuxPermissionMode,
    terminal_epoch: &str,
    source_authority: SourceLaunchAuthorityFixture,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    FakePromptDeliverer,
    FakePromptActivityObserver,
) {
    let root = crate::fixture_files::private_root();
    let discovery_root = root.path().join("discovery");
    dure_private_files::create_private_directory(&discovery_root).unwrap();
    // The launch broker and control plane may reach the same ledger through
    // different absolute path aliases (for example /var and /private/var on
    // macOS). Ledger location, rather than receipt spelling, is authoritative.
    let launch_discovery_root = discovery_root.join("..").join("discovery");
    let provider_state_environment = match &source_authority.launch_profile_directory_name {
        Some(profile_directory_name) => {
            let accounts = root.path().join("accounts");
            dure_private_files::create_private_directory(&accounts).unwrap();
            let profile_directory = accounts.join(profile_directory_name);
            dure_private_files::create_private_directory(&profile_directory).unwrap();
            provider_credential_profile::native_provider_state_environment(
                &ProviderIdV1::new("codex").unwrap(),
                Some(
                    &provider_credential_profile::ResolvedProviderCredentialProfileV1::for_test(
                        "codex",
                        "fixture-account",
                        "fixture-generation",
                        dunce::canonicalize(profile_directory).unwrap(),
                    ),
                ),
            )
            .unwrap()
        }
        None => source_authority.provider_state_environment.clone(),
    };
    let source_create = if source_authority.include_rehost_recipe {
        let mut source_request = ManagedCreateRequest::new(
            "coordinator-create",
            "coordinator-session",
            "coordinator-workspace",
            source_authority.source_provider_id,
            permission_mode,
            root.path(),
            vec![source_authority.source_provider_id.into()],
            24,
            80,
        )
        .unwrap()
        .with_required_managed_stop_request_version(MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION)
        .unwrap()
        .with_managed_rehost_recipe(
            ManagedRehostRecipe::new(
                vec![
                    source_authority.source_provider_id.into(),
                    "resume".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                source_authority.launch_reference.clone(),
            )
            .unwrap(),
        )
        .unwrap();
        if !provider_state_environment.is_empty() {
            source_request = source_request
                .with_provider_state_environment(provider_state_environment)
                .unwrap();
        }
        let source_recipe = ManagedRehostSourceRecipe::from_create_request(&source_request)
            .unwrap()
            .unwrap();
        let serialized_source_recipe = serde_json::to_string(&source_recipe).unwrap();
        reserve_with_rehost_recipe(
            &launch_discovery_root,
            "coordinator-workspace",
            "coordinator-session",
            "coordinator-create",
            &"ab".repeat(32),
            Some(&serialized_source_recipe),
        )
        .unwrap()
    } else {
        reserve(
            &launch_discovery_root,
            "coordinator-workspace",
            "coordinator-session",
            "coordinator-create",
            &"ab".repeat(32),
        )
        .unwrap()
    };
    let ManagedCreateLedgerState::Prepared(mut source_create) = source_create else {
        panic!("source create authority must start prepared")
    };
    source_create.checkpoint_pre_spawn_absence().unwrap();
    source_create
        .mark_spawn_reserved(ProcessDescriptor {
            process_id: 101,
            start_marker: "coordinator-host-process".into(),
        })
        .unwrap();
    source_create.release_with_barrier_proof().unwrap();
    let source_receipt = ManagedCreateReceipt::new(
        "coordinator-create",
        "coordinator-session",
        "coordinator-workspace",
        source_authority.source_provider_id,
        permission_mode,
        &launch_discovery_root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            "coordinator-runner",
            "coordinator-instance",
            1,
            "coordinator-host",
            terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    source_create
        .complete(serde_json::to_string(&source_receipt).unwrap())
        .unwrap();
    let hmux = root.path().join("hmux-fixture");
    let coordinator = json!({
        "schema_version": 1,
        "session_id": "coordinator-session",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": source_authority.source_provider_id,
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "health": "healthy",
        "providerConversationIdentity": source_authority.conversation_id.as_ref().map(|conversation_id| json!({
            "session_id": "coordinator-session",
            "workspace_id": "coordinator-workspace",
            "runner_principal": "coordinator-runner",
            "runner_instance": "coordinator-instance",
            "channel_epoch": "1",
            "host_instance_id": "coordinator-host",
            "terminal_epoch": "coordinator-terminal",
            "provider_id": source_authority.source_provider_id,
            "conversation_id": conversation_id,
        }))
    });
    write_fixture_executable(
        &hmux,
        format!(
            "#!/bin/sh\nif [ \"${{4:-}}\" = managed-rehost-resolve ] && [ -f '{}' ]; then cat '{}'; exit 0; fi\nif [ \"${{5:-}}\" = probe-batch ] && [ -f '{}' ]; then cat '{}'; exit 0; fi\nif [ \"${{4:-}}\" = session ] && [ -f \"{}/session-${{6:-}}.json\" ]; then cat \"{}/session-${{6:-}}.json\"; exit 0; fi\nif [ \"${{4:-}}\" = session ] && [ -f '{}' ]; then cat '{}'; exit 0; fi\nprintf '%s' '{}'\n",
            discovery_root.join("rehost-resolution.json").display(),
            discovery_root.join("rehost-resolution.json").display(),
            // A test can answer the Host pass's probe batches.
            discovery_root.join(PROBE_RECEIPT).display(),
            discovery_root.join(PROBE_RECEIPT).display(),
            // A test can answer for one exact Session beside the coordinator.
            discovery_root.display(),
            discovery_root.display(),
            discovery_root.join("current-session.json").display(),
            discovery_root.join("current-session.json").display(),
            coordinator,
        ),
    );
    let hmux_runtime = root.path().join("hmux-runtime-fixture");
    write_fixture_executable(&hmux_runtime, "#!/bin/sh\nexit 0\n");
    trust_in_codex(root.path(), root.path());
    let provider = root.path().join("codex-fixture");
    write_fixture_executable(&provider, "#!/bin/sh\nexit 0\n");

    let hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &discovery_root).unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let project_id = ProjectIdV1::new("project-1").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-1").unwrap();
    let agent_id = source_authority.agent_id.clone();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: root.path().to_string_lossy().into_owned(),
            display_name: "Fixture project".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: root.path().to_string_lossy().into_owned(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: source_authority.agent_provider_id,
            display_name: "Coordinator".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id,
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "coordinator-session".into(),
                provider_conversation_id: source_authority.conversation_id.clone(),
                credential_reference_id: source_authority.credential_reference_id.clone(),
                binding_generation: 1,
                bound_at_ms: 1,
            },
            runtime_workspace_id: "coordinator-workspace".into(),
            runner_principal: "coordinator-runner".into(),
            runner_instance: "coordinator-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "coordinator-host".into(),
            terminal_epoch: "coordinator-terminal".into(),
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let launcher = FakeLauncher::new(outcomes);
    let prompt_deliverer = FakePromptDeliverer::new(delivery_outcomes);
    let prompt_activity_observer = FakePromptActivityObserver::new(activity_outcomes);
    let canonical_descriptor_path = root.path().join("control-plane.json");
    let descriptor = ServiceDescriptor {
        schema_version: 1,
        backend_id: BACKEND_ID.into(),
        build_id: Some(control_plane_build_id().into()),
        generation: "local-v1-00000000000000000000000000000000".into(),
        activation_source_generation: None,
        socket_path: root.path().join("control-plane.sock"),
        database_path: root.path().join("domain.sqlite"),
        control_plane_identity: None,
        hmux_executable_path: Some(hmux_identity.executable_path.clone()),
        hmux_executable_device: None,
        hmux_executable_inode: None,
        hmux_executable_size: None,
        hmux_executable_modified: None,
        hmux_executable_sha256: None,
        hmux_runtime_executable_path: Some(hmux_identity.runtime_executable_path.clone()),
        hmux_runtime_executable_device: None,
        hmux_runtime_executable_inode: None,
        hmux_runtime_executable_size: None,
        hmux_runtime_executable_modified: None,
        hmux_runtime_executable_sha256: None,
        hmux_discovery_root: Some(hmux_identity.discovery_root.clone()),
        hmux_discovery_device: None,
        hmux_discovery_inode: None,
        process_id: std::process::id(),
        observed_at_ms: 1,
    };
    write_descriptor(&canonical_descriptor_path, &descriptor).unwrap();
    let profile_dialing = crate::client_link::profile_dialing(&hmux_identity.executable_path);
    let context = FixtureContext {
        scope_id: crate::backend_scope::load_or_create(
            ensure_backend_root(root.path()).unwrap().durable(),
        )
        .unwrap(),
        descriptor,
        canonical_descriptor_path,
        projects_catalog_path: root.path().join("backend-projects.json"),
        home: root.path().to_path_buf(),
        consent_asking: crate::client_link::ConsentAsking::Terminal,
        consent_keys: crate::client_link::ConsentKeys::in_folder(root.path()),
        client_links: Arc::new(crate::client_link::Links::new(
            crate::client_link::LinkTiming::STANDARD,
            crate::client_link::Rates::STANDARD,
        )),
        remote_outboxes: Arc::new(crate::client_link::SshOutboxes {
            config: profile_dialing.clone(),
        }),
        remote_inboxes: Arc::new(crate::client_link::SshInboxes {
            config: profile_dialing,
        }),
        agent_providers: Arc::new(provider_extension::test_agent_provider_registry(
            provider.to_str().unwrap(),
        )),
        provider_runtime_integrations: provider_extension::local_provider_runtime_integrations(
            root.path(),
            provider_extension::LeftOutProviders::new(),
        ),
        hmux_identity,
        agent_directory_root: root.path().join("Dure").join("Agents"),
    };
    let state = open_service(
        root.path(),
        store,
        context,
        &launcher,
        &prompt_deliverer,
        &prompt_activity_observer,
    );
    (
        root,
        state,
        launcher,
        prompt_deliverer,
        prompt_activity_observer,
    )
}

pub(crate) async fn reopen_fixture_service_state(
    state: &ServiceState,
    database_path: &std::path::Path,
) -> (ServiceState, FakeLauncher) {
    let (reopened, launcher, _, _) =
        reopen_fixture_service_state_with_prompt_observation(state, database_path).await;
    (reopened, launcher)
}

pub(crate) async fn reopen_fixture_service_state_with_prompt_observation(
    state: &ServiceState,
    database_path: &std::path::Path,
) -> (
    ServiceState,
    FakeLauncher,
    FakePromptDeliverer,
    FakePromptActivityObserver,
) {
    let store = Arc::new(SqliteDomainStore::open(database_path).await.unwrap());
    let launcher = FakeLauncher::new(Vec::new());
    let prompt_deliverer = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed]);
    let prompt_activity_observer =
        FakePromptActivityObserver::new(vec![ActivityOutcome::Observed("9")]);
    let context = FixtureContext {
        scope_id: state.scope_id.clone(),
        descriptor: state.descriptor.clone(),
        canonical_descriptor_path: state.canonical_descriptor_path.clone(),
        projects_catalog_path: state.projects_catalog_path.clone(),
        home: state.home.clone(),
        consent_asking: state.consent_asking.clone(),
        consent_keys: state.consent_keys.clone(),
        client_links: Arc::clone(&state.client_links),
        remote_outboxes: Arc::clone(&state.remote_outboxes),
        remote_inboxes: Arc::clone(&state.remote_inboxes),
        agent_providers: Arc::clone(&state.agent_providers),
        provider_runtime_integrations: Arc::clone(&state.provider_runtime_integrations),
        hmux_identity: state.hmux_identity.clone(),
        agent_directory_root: state.agent_directory_root.clone(),
    };
    let reopened = open_service(
        database_path.parent().unwrap(),
        store,
        context,
        &launcher,
        &prompt_deliverer,
        &prompt_activity_observer,
    );
    (
        reopened,
        launcher,
        prompt_deliverer,
        prompt_activity_observer,
    )
}

/// The parts of a fixture that survive reopening its database. Each opening
/// gets new runtime registries, locks, watches and prompt handles.
struct FixtureContext {
    scope_id: String,
    descriptor: ServiceDescriptor,
    canonical_descriptor_path: PathBuf,
    projects_catalog_path: PathBuf,
    home: PathBuf,
    consent_asking: client_link::ConsentAsking,
    consent_keys: client_link::ConsentKeys,
    client_links: Arc<client_link::Links>,
    remote_outboxes: Arc<dyn client_link::RemoteOutboxes>,
    remote_inboxes: Arc<dyn client_link::RemoteInboxes>,
    agent_providers: Arc<AgentProviderRegistry>,
    provider_runtime_integrations: Arc<dyn provider_extension::ProviderRuntimeIntegrationSource>,
    hmux_identity: HmuxToolchainIdentity,
    agent_directory_root: PathBuf,
}

fn open_service(
    root: &Path,
    store: Arc<SqliteDomainStore>,
    context: FixtureContext,
    launcher: &FakeLauncher,
    prompt_deliverer: &FakePromptDeliverer,
    prompt_activity_observer: &FakePromptActivityObserver,
) -> ServiceState {
    let agent_conversation_service = Arc::new(agent_conversation::AgentConversationService::new(
        Arc::clone(&store),
    ));
    let agent_conversation_runtimes =
        Arc::new(agent_conversation_api::AgentConversationRuntimeRegistry::default());
    let agent_conversations = Arc::new(agent_conversation_api::AgentConversationApi::new(
        agent_conversation_service,
        Arc::clone(&agent_conversation_runtimes),
    ));
    crate::cloud_task::later::install(
        &agent_conversations,
        &store,
        &context.agent_providers,
        context.home.clone(),
        Default::default(),
    );
    let credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::new(
            root.to_path_buf(),
            Arc::clone(&store),
        ),
    );
    ServiceState {
        account_usage: crate::account_usage::AccountUsage::new(&context.home, None),
        scope_id: context.scope_id,
        browser: crate::browser_service::BrowserService::new(
            ensure_backend_root(root).unwrap(),
            &context.descriptor.generation,
            root,
        ),
        mail: Default::default(),
        server_apps: Default::default(),
        phone_hub: crate::phone_hub::PhoneHubService::new(
            root,
            context.hmux_identity.clone(),
            no_transcripts(),
            dure_phone_hub::push::PushService::new(None),
            ensure_backend_root(root).unwrap(),
            &context.descriptor.generation,
        ),
        descriptor: context.descriptor,
        canonical_descriptor_path: context.canonical_descriptor_path,
        projects_catalog_path: context.projects_catalog_path,
        home: context.home,
        consent_asking: context.consent_asking,
        consent_keys: context.consent_keys,
        client_links: context.client_links,
        remote_outboxes: context.remote_outboxes,
        remote_inboxes: context.remote_inboxes,
        agent_providers: context.agent_providers,
        provider_runtime_integrations: context.provider_runtime_integrations,
        runtime_adapters: Arc::new(runtime_extension::local_hmux_runtime_registry(
            context.hmux_identity.clone(),
        )),
        credential_aware_workflow_launcher: Arc::new(launcher.clone()),
        workflow_prompt_deliverer: Arc::new(prompt_deliverer.clone()),
        typed_messages: crate::agent_inbox::TypedMessages::default(),
        first_prompts: crate::first_prompt::FirstPrompts::default(),
        workflow_prompt_activity_observer: Arc::new(prompt_activity_observer.clone()),
        workspace_acquirer: Arc::new(workspace_git::GitWorkspaceAcquirer::default()),
        pull_requests: crate::pull_requests::PullRequestService::on_path(),
        hmux_identity: context.hmux_identity,
        agent_mutes: crate::agent_mute::AgentMutes::new(Arc::clone(&store)),
        agent_unfinished: crate::agent_unfinished::AgentUnfinished::new(),
        folder_questions: Default::default(),
        store,
        credential_profiles,
        structured_runtimes: Arc::new(
            crate::structured_provider_runtime::StructuredProviderRuntimeRegistry::default(),
        ),
        agent_conversation_runtimes,
        agent_conversations,
        agent_operations: crate::agent_operation_lock::AgentOperationLocks::default(),
        agent_start_names: tokio::sync::Mutex::new(()),
        cloud_tasks: Default::default(),
        work_presses: Default::default(),
        project_redaction_lock: tokio::sync::Mutex::new(()),
        provider_suggestions: Default::default(),
        start_queue: Default::default(),
        resume_choices: Default::default(),
        schedule_review: Default::default(),
        agent_directory_root: context.agent_directory_root,
        run_links: Default::default(),
        child_hosts: Default::default(),
        child_result_retries: Default::default(),
        wake_watch: Default::default(),
        at_rest: Default::default(),
        agent_runtime_changes: crate::agent_runtime_changes::topic(),
        agent_manager_changes: crate::agent_manager::changes_topic(),
        agent_read_changes: crate::agent_read::changes_topic(),
        client_outbox: crate::client_outbox::OutboxRuntime::default(),
        agent_runtime_recovery_wake: Notify::new(),
        native_recovery_watches: Default::default(),
        host_absences: Default::default(),
        native_limits: Default::default(),
        other_resets: Default::default(),
        left_work: Default::default(),
        turn_models: Default::default(),
        compactions: Default::default(),
        limit_moves: Default::default(),
        held_wakes: Default::default(),
        stable_runtime_requests: Default::default(),
        rehost_watches: Default::default(),
        managed_rehost_recovery_wake: Notify::new(),
        goal_wakeup: Notify::new(),
        commitments_wakeup: Notify::new(),
        commitments_compaction_backoff: Default::default(),
        runtime_idle: Default::default(),
        project_catalog_lock: Mutex::new(()),
        workflow_lock: Mutex::new(()),
        agent_manager_lock: tokio::sync::RwLock::new(()),
        request_slots: Arc::new(Semaphore::new(1)),
        stop_slots: Arc::new(Semaphore::new(1)),
        subscription_slots: Arc::new(Semaphore::new(1)),
        turn_slots: Arc::new(Semaphore::new(16)),
        connection_slots: Arc::new(Semaphore::new(1)),
        heavy_turns: Arc::new(crate::heavy_turn::HeavyTurns::default()),
        storage_inspection: Default::default(),
        background_loops: Default::default(),
        replacement: Default::default(),
        stop_patience: crate::managed_stop::OUTCOME_TIMEOUT,
        shutdown: Notify::new(),
    }
}

/// The address of the generation `descriptor` names, below `root`.
pub(crate) fn served_at(root: &Path, descriptor: &ServiceDescriptor) -> PathBuf {
    let runtime_root = crate::backend_runtime_root::from_durable(root).unwrap();
    #[cfg(unix)]
    let socket =
        runtime_root.control_plane_socket(descriptor.schema_version, &descriptor.generation);
    // A backend for Windows takes a new pipe name at every start.
    #[cfg(windows)]
    let socket = runtime_root.socket_to_serve(&descriptor.generation);
    socket.unwrap()
}

pub(crate) fn make_fixture_mutation_authority(state: &mut ServiceState) {
    let descriptor_root = state.canonical_descriptor_path.parent().unwrap();
    #[cfg(unix)]
    let schema_version = 3;
    // A backend for Windows has never written an older schema.
    #[cfg(windows)]
    let schema_version = SERVICE_DESCRIPTOR_SCHEMA_VERSION;
    state.descriptor.schema_version = schema_version;
    #[cfg(windows)]
    {
        state.descriptor.control_plane_identity = Some(
            resolve_control_plane_executable_identity(&state.hmux_identity.executable_path)
                .unwrap(),
        );
        crate::backend_runtime_root::name_for_test(descriptor_root);
    }
    state.descriptor.socket_path = served_at(descriptor_root, &state.descriptor);
    state.descriptor.database_path = descriptor_root.join("application-state.sqlite3");
    state.descriptor.hmux_executable_device = Some(state.hmux_identity.executable_device.clone());
    state.descriptor.hmux_executable_inode = Some(state.hmux_identity.executable_inode.clone());
    state.descriptor.hmux_executable_size = Some(state.hmux_identity.executable_size.clone());
    state.descriptor.hmux_executable_modified =
        Some(state.hmux_identity.executable_modified.clone());
    state.descriptor.hmux_executable_sha256 = Some(state.hmux_identity.executable_sha256.clone());
    state.descriptor.hmux_runtime_executable_device =
        Some(state.hmux_identity.runtime_executable_device.clone());
    state.descriptor.hmux_runtime_executable_inode =
        Some(state.hmux_identity.runtime_executable_inode.clone());
    state.descriptor.hmux_runtime_executable_size =
        Some(state.hmux_identity.runtime_executable_size.clone());
    state.descriptor.hmux_runtime_executable_modified =
        Some(state.hmux_identity.runtime_executable_modified.clone());
    state.descriptor.hmux_runtime_executable_sha256 =
        Some(state.hmux_identity.runtime_executable_sha256.clone());
    state.descriptor.hmux_discovery_device = Some(state.hmux_identity.discovery_device.clone());
    state.descriptor.hmux_discovery_inode = Some(state.hmux_identity.discovery_inode.clone());
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    assert!(state.is_mutation_authority());
}
