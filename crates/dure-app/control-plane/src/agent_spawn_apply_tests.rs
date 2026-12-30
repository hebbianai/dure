use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentInteractionBindingV1,
    AgentInteractionProfileV1, AgentInteractionSessionIdV1, AgentProviderConversationPlanV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, AgentSpawnEffortSelectionV1, AgentSpawnInteractionPreferenceV1,
    AgentSpawnModelSelectionV1, AgentSpawnPermissionModeV1, AgentSpawnPreviewIntentV1,
    AgentSpawnPromptDigestV1, AgentSpawnWorktreePolicyV1, AgentTimelineCursorV1,
    AgentTimelineEpochV1, AgentTimelineStore, AgentTurnEffectReceiptV1, AgentTurnEffectStateV1,
    PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1, ProviderIdV1, ProviderLaunchDefaultV1,
    ProviderLaunchDefaultsPutRequestV1, ProviderLaunchPermissionModeV1,
    ProviderLaunchPermissionOverrideV1, ProviderPermissionModeV1, WorkflowPromptActivityFutureV1,
    WorkflowPromptActivityObservationRequestV1, WorkflowPromptActivityObserver,
    WorkflowPromptActivityReceiptV1, WorkflowPromptActivityStateV1,
    WorkflowPromptDeliveryEvidenceV1, WorkflowPromptDeliveryFailureV1,
    WorkflowPromptDeliveryFutureV1, WorkflowSessionLaunchFailureV1, WorkflowSessionLaunchFutureV1,
    WorkspaceRecordV1,
};
use hmux_client::ProviderStateEnvironment;

use super::*;
use crate::agent_spawn_api;
use crate::project_catalog::ProjectProjection;
use crate::workspace_git::{
    WorkspaceAcquireRequest, WorkspaceAcquirer, WorkspaceFuture, WorkspaceHandle,
};

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[path = "agent_spawn_project_records_tests.rs"]
mod project_records;

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[path = "agent_spawn_checkout_tests.rs"]
mod checkout_registration;

struct FixtureWorkspace;

impl WorkspaceAcquirer for FixtureWorkspace {
    fn acquire(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        Box::pin(async move { Ok(fixture_workspace_handle(request)) })
    }

    fn resolve(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        Box::pin(async move { Ok(fixture_workspace_handle(request)) })
    }
}

fn fixture_workspace_handle(request: WorkspaceAcquireRequest) -> WorkspaceHandle {
    match request.policy {
        AgentSpawnWorktreePolicyV1::Cloud { .. } | AgentSpawnWorktreePolicyV1::ProjectRoot => {
            WorkspaceHandle {
                root: request.project_root,
                disposition: AgentSpawnStageDispositionV1::AdoptedExisting,
                lease: None,
                registration: None,
            }
        }
        AgentSpawnWorktreePolicyV1::Dedicated { branch, .. } => {
            let lease =
                dure_app::AgentSpawnWorkspaceLeaseV1::for_dedicated(&request.workspace_id, &branch)
                    .unwrap();
            WorkspaceHandle {
                root: request
                    .project_root
                    .join(".worktrees")
                    .join(&lease.directory_name),
                disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
                lease: Some(lease),
                registration: None,
            }
        }
        AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } => WorkspaceHandle {
            root: PathBuf::from(source.workspace_root),
            disposition: AgentSpawnStageDispositionV1::AdoptedExisting,
            lease: None,
            registration: None,
        },
        AgentSpawnWorktreePolicyV1::ExistingCheckout { instance, .. } => WorkspaceHandle {
            root: PathBuf::from(&instance.canonical_path),
            disposition: AgentSpawnStageDispositionV1::AdoptedExisting,
            lease: None,
            registration: Some(dure_app::GitCheckoutRegistrationV1 {
                repository_path: request.project_root.to_str().unwrap().into(),
                instance,
            }),
        },
    }
}

static FIXTURE_WORKSPACE: FixtureWorkspace = FixtureWorkspace;

struct FixtureProviderStatePreparer;

impl AgentSpawnProviderStatePreparer for FixtureProviderStatePreparer {
    fn prepare<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a> {
        Box::pin(async { Ok(provider_default_state_environment()) })
    }
}

static FIXTURE_PROVIDER_STATE_PREPARER: FixtureProviderStatePreparer = FixtureProviderStatePreparer;

/// A Claude profile whose trust decision for the workspace is already known.
struct ClaudeTrustPreparer {
    trusted: bool,
}

impl AgentSpawnProviderStatePreparer for ClaudeTrustPreparer {
    fn prepare<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a> {
        Box::pin(async { Ok(provider_default_state_environment()) })
    }

    fn workspace_trusted<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        _workspace: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        let trusted = (provider_id.as_str() == "claude")
            .then_some(self.trusted)
            .ok_or_else(|| "workspace_trust_unavailable".to_string());
        Box::pin(async move { trusted })
    }
}

static UNTRUSTED_CLAUDE_WORKSPACE_PREPARER: ClaudeTrustPreparer =
    ClaudeTrustPreparer { trusted: false };
static TRUSTED_CLAUDE_WORKSPACE_PREPARER: ClaudeTrustPreparer =
    ClaudeTrustPreparer { trusted: true };

#[derive(Default)]
struct RecordingProviderStatePreparer {
    calls: AtomicUsize,
}

impl AgentSpawnProviderStatePreparer for RecordingProviderStatePreparer {
    fn prepare<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(provider_default_state_environment()) })
    }
}

#[derive(Clone)]
struct FixtureStructuredLauncher {
    provider_id: ProviderIdV1,
    launch_calls: Arc<AtomicUsize>,
    prompt_calls: Arc<AtomicUsize>,
    launch_requests: Arc<Mutex<Vec<StructuredAgentLaunchRequest>>>,
}

impl FixtureStructuredLauncher {
    fn for_provider(provider_id: &str) -> Self {
        Self {
            provider_id: ProviderIdV1::new(provider_id).unwrap(),
            launch_calls: Arc::new(AtomicUsize::new(0)),
            prompt_calls: Arc::new(AtomicUsize::new(0)),
            launch_requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl StructuredAgentSessionLauncher for FixtureStructuredLauncher {
    fn launch(&self, request: StructuredAgentLaunchRequest) -> StructuredLaunchFuture<'_> {
        let calls = Arc::clone(&self.launch_calls);
        let requests = Arc::clone(&self.launch_requests);
        let provider_id = self.provider_id.clone();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            requests.lock().unwrap().push(request.clone());
            let provider_conversation_ref = request
                .provider_conversation_ref
                .as_option()
                .map(str::to_string);
            Ok(AgentInteractionBindingV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: AgentInteractionSessionIdV1::new(format!(
                    "interaction-{}",
                    request.agent_id.as_str()
                ))
                .unwrap(),
                agent_id: request.agent_id,
                provider_id,
                execution_profile: request.execution_profile,
                provider_conversation_ref,
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "structured-runtime-1".into(),
                    provider_epoch: "structured-provider-1".into(),
                },
                timeline_epoch: AgentTimelineEpochV1::new("structured-timeline-1").unwrap(),
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
        })
    }

    fn start_turn(&self, request: StructuredAgentPromptRequest) -> StructuredPromptFuture<'_> {
        let calls = Arc::clone(&self.prompt_calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            let timeline_epoch = request.binding.timeline_epoch.clone();
            Ok(AgentTurnEffectReceiptV1 {
                intent: dure_app::AgentStartTurnIntentV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: request.binding.interaction_session_id,
                    runtime: request.binding.runtime,
                    turn_id: request.turn_id,
                    client_message_id: request.client_message_id,
                    input: request.input,
                    requested_at_ms: request.requested_at_ms,
                },
                state: AgentTurnEffectStateV1::Accepted,
                provider_receipt: None,
                timeline_cursor: AgentTimelineCursorV1 {
                    epoch: timeline_epoch,
                    sequence: 1,
                },
                newly_prepared: true,
                updated_at_ms: request.requested_at_ms,
            })
        })
    }
}

#[derive(Clone, Default)]
struct RecordingWorkspace {
    acquire_calls: Arc<AtomicUsize>,
    resolve_calls: Arc<AtomicUsize>,
}

impl WorkspaceAcquirer for RecordingWorkspace {
    fn acquire(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        let calls = Arc::clone(&self.acquire_calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(fixture_workspace_handle(request))
        })
    }

    fn resolve(&self, request: WorkspaceAcquireRequest) -> WorkspaceFuture {
        let calls = Arc::clone(&self.resolve_calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(fixture_workspace_handle(request))
        })
    }
}

fn project() -> ProjectProjection {
    ProjectProjection {
        id: "dure".into(),
        display_name: "Dure".into(),
        root_id: "root_0123456789abcdef0123456789abcdef".into(),
        repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
    }
}

fn request() -> AgentSpawnPreviewIntentV1 {
    AgentSpawnPreviewIntentV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        idempotency_key: "spawn-request-1".into(),
        project_id: dure_app::ProjectIdV1::new("dure").unwrap(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        agent_name: "codex-1".into(),
        worktree: AgentSpawnWorktreePolicyV1::ProjectRoot,
        provider_conversation_ref: Default::default(),
        permission_override: None,
        prompt_digest: Some(AgentSpawnPromptDigestV1::sha256("private prompt")),
        setup_command: None,
        model: None,
        effort: None,
        interaction_preference: None,
        parent: None,
        parent_agent: None,
        parent_client: None,
        send_delivery: None,
        agent_name_supplied: false,
    }
}

fn dedicated_request() -> AgentSpawnPreviewIntentV1 {
    AgentSpawnPreviewIntentV1 {
        worktree: AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: "a".repeat(40),
            branch: "agent/feature-x".into(),
            branch_mode: Default::default(),
            checkout_path: None,
        },
        ..request()
    }
}

fn existing_structured_source() -> (
    AgentRecordV1,
    WorkspaceRecordV1,
    AgentRuntimeSelectionV1,
    AgentInteractionBindingV1,
) {
    let agent_id = dure_app::AgentIdV1::new("agent-source").unwrap();
    let workspace_id = dure_app::WorkspaceIdV1::new("workspace-source").unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    let agent = AgentRecordV1 {
        agent_id: agent_id.clone(),
        workspace_id: workspace_id.clone(),
        provider_id: provider_id.clone(),
        display_name: "Source".into(),
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    let workspace = WorkspaceRecordV1 {
        workspace_id,
        project_id: dure_app::ProjectIdV1::new("dure").unwrap(),
        root_path: crate::fixture_programs::absolute("/fixture/project/.worktrees/source"),
        base_commit_sha: Some("a".repeat(40)),
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 4,
        selected_by_operation_id: Some(dure_app::OperationIdV1::new("transition-source").unwrap()),
        updated_at_ms: 2,
    };
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-source").unwrap(),
        agent_id,
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-source".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-source".into(),
            provider_epoch: "provider-source".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-source").unwrap(),
        binding_revision: 3,
        history_complete: true,
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    (agent, workspace, selection, binding)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn exact_resume_adopts_the_source_workspace_through_the_shared_acquirer() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let (source_agent, source_workspace, selection, source_binding) = existing_structured_source();
    register_project(&store).await;
    store.upsert_workspace(&source_workspace).await.unwrap();
    store.upsert_agent(&source_agent).await.unwrap();
    let source_authority = agent_spawn_api::existing_workspace_authority(
        &source_agent,
        &source_workspace,
        &selection,
        &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: source_binding,
        },
    )
    .unwrap();
    let mut requested = request();
    requested.idempotency_key = "spawn-history-resume".into();
    requested.provider_id = ProviderIdV1::new("claude").unwrap();
    requested.agent_name = "claude-history".into();
    requested.prompt_digest = None;
    requested.provider_conversation_ref =
        AgentProviderConversationPlanV1::resume("conversation-history").unwrap();
    requested.worktree = AgentSpawnWorktreePolicyV1::ExistingWorkspace {
        source: Box::new(source_authority),
    };
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        3,
    )
    .await
    .unwrap();
    let body = AgentSpawnApplyBody {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: planned.operation_id.clone(),
        plan_token: planned.plan.plan_token.clone(),
        expected_last_sequence: planned.last_sequence,
        prompt: None,
    };
    let workspace = RecordingWorkspace::default();
    let launcher = FixtureStructuredLauncher::for_provider("claude");
    let execution = AgentSpawnExecution {
        start_cause: Some(dure_app::AgentStartCauseV1::Request),
        unattended: false,
        project_root: PathBuf::from(crate::fixture_programs::absolute("/fixture/project")),
        project_display_name: "Dure".into(),
        workspace_acquirer: &workspace,
        hold_untrusted_folder: FolderHold::Nowhere,
        keep_folder: &|_, _| Ok(()),
        launch: AgentSpawnLaunchExecution::StructuredProtocol {
            launcher: &launcher,
            provider_state_preparer: &FIXTURE_PROVIDER_STATE_PREPARER,
        },
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(succeeded.plan.workspace_id, source_workspace.workspace_id);
    assert_eq!(workspace.acquire_calls.load(Ordering::SeqCst), 1);
    assert_eq!(workspace.resolve_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        launcher.launch_requests.lock().unwrap()[0]
            .provider_conversation_ref
            .as_option(),
        Some("conversation-history")
    );
    assert_eq!(
        structured_binding(&succeeded)
            .unwrap()
            .provider_conversation_ref
            .as_deref(),
        Some("conversation-history")
    );
    assert_eq!(
        store
            .workspace(&source_workspace.workspace_id)
            .await
            .unwrap()
            .unwrap(),
        source_workspace
    );
    assert_eq!(
        store
            .agent(&succeeded.plan.agent_id)
            .await
            .unwrap()
            .unwrap()
            .workspace_id,
        source_workspace.workspace_id
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn structured_spawn_uses_one_chat_runtime_and_typed_prompt_effect() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut requested = request();
    requested.idempotency_key = "spawn-structured-claude".into();
    requested.provider_id = ProviderIdV1::new("claude").unwrap();
    requested.agent_name = "claude-chat-1".into();
    requested.permission_override = Some(ProviderLaunchPermissionOverrideV1::BypassApprovals);
    requested.model = Some(AgentSpawnModelSelectionV1::parse("opus").unwrap());
    requested.effort = Some(AgentSpawnEffortSelectionV1::parse("high").unwrap());
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        1,
    )
    .await
    .unwrap();
    assert!(matches!(
        planned.plan.launch,
        AgentSpawnLaunchPlanV1::StructuredProtocol
    ));
    let body = apply_body(&planned, "private prompt");
    let launcher = FixtureStructuredLauncher::for_provider("claude");
    let execution = AgentSpawnExecution {
        start_cause: Some(dure_app::AgentStartCauseV1::Request),
        unattended: false,
        project_root: PathBuf::from(crate::fixture_programs::absolute("/fixture/project")),
        project_display_name: "Dure".into(),
        workspace_acquirer: &FIXTURE_WORKSPACE,
        hold_untrusted_folder: FolderHold::Nowhere,
        keep_folder: &|_, _| Ok(()),
        launch: AgentSpawnLaunchExecution::StructuredProtocol {
            launcher: &launcher,
            provider_state_preparer: &FIXTURE_PROVIDER_STATE_PREPARER,
        },
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launcher.launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.prompt_calls.load(Ordering::SeqCst), 1);
    {
        let launch_requests = launcher.launch_requests.lock().unwrap();
        assert_eq!(launch_requests.len(), 1);
        assert_eq!(
            launch_requests[0].permission_mode,
            AgentSpawnPermissionModeV1::SkipPermissions
        );
        assert_eq!(launch_requests[0].model.as_ref().unwrap().as_str(), "opus");
        assert_eq!(launch_requests[0].effort.as_ref().unwrap().as_str(), "high");
    }
    let persisted_project = store
        .project(&succeeded.plan.authority.project_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        persisted_project.root_path,
        crate::fixture_programs::absolute("/fixture/project")
    );
    assert_eq!(persisted_project.display_name, "Dure");
    let selection = store
        .agent_runtime_selection(&succeeded.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.interaction_profile,
        AgentInteractionProfileV1::StructuredProtocol
    );
    assert_eq!(
        selection.permission_mode,
        AgentSpawnPermissionModeV1::SkipPermissions
    );
    assert_eq!(selection.model.as_ref().unwrap().as_str(), "opus");
    assert_eq!(selection.effort.as_ref().unwrap().as_str(), "high");
    assert_eq!(
        succeeded
            .completed
            .iter()
            .map(|stage| stage.stage)
            .collect::<Vec<_>>(),
        vec![
            AgentSpawnStageV1::Worktree,
            AgentSpawnStageV1::StructuredLaunch,
            AgentSpawnStageV1::StructuredPromptDelivery,
        ]
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_preflight_rejection_names_the_failed_provider_check() {
    // A headless Run pins the native CLI. Without the app-published provider
    // integration, preview must say which provider check refused the plan.
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let providers = crate::provider_extension::test_unintegrated_provider_registry();
    let mut native = request();
    native.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    let error = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        native,
        1,
    )
    .await
    .unwrap_err();
    assert_eq!(
        error,
        "agent_spawn_provider_preflight_failed:provider_runtime_integration_unavailable"
    );

    // The chat path plans the structured runtime, which needs no integration.
    let mut structured = request();
    structured.idempotency_key = "spawn-request-structured".into();
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        structured,
        2,
    )
    .await
    .unwrap();
    assert!(matches!(
        planned.plan.launch,
        AgentSpawnLaunchPlanV1::StructuredProtocol
    ));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_start_whose_cli_is_missing_records_nothing_and_goes_through_once_it_is_there() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let mut native = request();
    native.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    native.provider_id = ProviderIdV1::new("claude").unwrap();
    let start = |executable: String| {
        let (store, native) = (store.clone(), native.clone());
        async move {
            let providers = crate::provider_extension::test_installed_provider_registry(
                "claude",
                &executable,
                dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
                    path: "/fixture/managed-claude-settings.json".into(),
                },
            );
            agent_spawn_api::preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                native,
                1,
            )
            .await
        }
    };
    let recorded = || async {
        store
            .list_agent_spawn_receipts(None, dure_app_sqlite::AgentSpawnListing::All)
            .await
            .unwrap()
            .len()
    };
    assert_eq!(
        start("dure-missing-provider-fixture".into())
            .await
            .unwrap_err(),
        "agent_spawn_provider_preflight_failed:provider_executable_unavailable"
    );
    assert_eq!(recorded().await, 0);
    let installed = std::env::current_exe().unwrap();
    start(installed.to_str().unwrap().into()).await.unwrap();
    assert_eq!(recorded().await, 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn unattended_launches_unpin_the_terminal_only_without_the_native_integration() {
    let codex = ProviderIdV1::new("codex").unwrap();
    let pinned = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    assert_eq!(
        crate::unattended_interaction_preference(
            &crate::provider_extension::test_codex_structured_agent_provider_registry(),
            &codex,
        ),
        pinned
    );
    for provider in ["codex", "claude"] {
        assert_eq!(
            crate::unattended_interaction_preference(
                &crate::provider_extension::test_unintegrated_provider_registry(),
                &ProviderIdV1::new(provider).unwrap(),
            ),
            None,
            "{provider}"
        );
    }
    // An unknown provider keeps the pin, so preview refuses it as before.
    assert_eq!(
        crate::unattended_interaction_preference(
            &crate::provider_extension::test_unintegrated_provider_registry(),
            &ProviderIdV1::new("unknown-provider").unwrap(),
        ),
        pinned
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_preference_pins_the_pty_launch_even_when_structured_exists() {
    // Basic interface mode creates agents as terminal panes (owner decision
    // 2026-08-31): the caller's native_cli preference must skip the
    // structured session plan the provider would otherwise win.
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut requested = request();
    requested.idempotency_key = "spawn-native-preference-claude".into();
    requested.provider_id = ProviderIdV1::new("claude").unwrap();
    requested.agent_name = "claude-terminal-1".into();
    requested.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        1,
    )
    .await
    .unwrap();
    assert!(matches!(
        planned.plan.launch,
        AgentSpawnLaunchPlanV1::NativeCli { .. }
    ));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn codex_structured_spawn_applies_through_the_common_chat_launcher() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let run = apply_chat(&store, request(), 1).await;
    assert!(!store.agent_runs_in_cloud(&run.plan.agent_id).await.unwrap());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_cloud_replacement_never_repeats_an_abandoned_background_steer() {
    use crate::timeline_bridge_test_support::{
        abandon_inputs, assert_cloud_steer_unconfirmed, replace_runtime,
    };
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let mut intent = request();
    intent.provider_id = ProviderIdV1::new("claude").unwrap();
    intent.worktree = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: None,
    };
    let run = apply_chat(&store, intent, 1).await;
    let service = Arc::new(crate::agent_conversation::AgentConversationService::new(
        store.clone(),
    ));
    let binding = service
        .create(structured_binding(&run).unwrap())
        .await
        .unwrap();
    abandon_inputs(store.database_path(), &binding).await;
    let next = replace_runtime(&service, &binding, "replacement").await;
    assert_cloud_steer_unconfirmed(&service, &next).await;
}

/// While no runtime is registered (the backend just started, or attaching
/// fails), where the conversation runs says whether its turn can be stopped.
/// A Stop that can't happen is not kept: it would hold every later message
/// back until the turn ended by itself (#4082).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn only_a_claude_cloud_turn_has_no_stop_while_its_runtime_is_away() {
    use crate::agent_conversation_api::{
        AgentConversationApi, AgentConversationApiErrorV1, INTERRUPT_TURN_OPERATION,
    };
    let cloud = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: None,
    };
    for (provider, worktree, stops) in [
        ("claude", cloud.clone(), false),
        ("claude", AgentSpawnWorktreePolicyV1::ProjectRoot, true),
        ("codex", cloud, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let mut intent = request();
        intent.provider_id = ProviderIdV1::new(provider).unwrap();
        intent.worktree = worktree;
        let run = apply_chat(&store, intent, 1).await;
        let binding = structured_binding(&run).unwrap();
        let service = Arc::new(crate::agent_conversation::AgentConversationService::new(
            Arc::clone(&store),
        ));
        service.create(binding).await.unwrap();
        crate::timeline_bridge_test_support::leave_a_turn_running(&service, binding, "away").await;
        let api = AgentConversationApi::new(service, Default::default());
        let in_cloud = store.agent_runs_in_cloud(&binding.agent_id).await.unwrap();
        assert_eq!(api.stops(binding, in_cloud), stops, "{provider}");

        let stop = dure_app::AgentInterruptTurnRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: dure_app::AgentTurnIdV1::new("away-lost-turn").unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new("away-lost-message").unwrap(),
            interrupt_request_id: "stop".into(),
            requested_at_ms: 2,
        };
        let answer = api
            .dispatch(
                INTERRUPT_TURN_OPERATION,
                &serde_json::to_value(&stop).unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(answer, Err(AgentConversationApiErrorV1::RuntimeUnavailable)),
            "{provider}: {answer:?}"
        );
        // Recording it now says whether the refused Stop was kept.
        let kept = !store.record_agent_turn_stop_asked(&stop).await.unwrap();
        assert_eq!(kept, stops, "{provider}");
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn recent_cloud_runs_are_unique_latest_first_and_scoped_to_the_exact_login() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let login = |id: &str, generation: &str| AgentExecutionProfileV1::CredentialReference {
        reference_id: id.into(),
        credential_generation: Some(generation.into()),
    };
    let owner = login("owner", "generation-1");
    let provider = request().provider_id;
    for (index, (execution_profile, environment_id)) in [
        (owner.clone(), Some("asenvcfg_one")),
        (owner.clone(), Some("asenvcfg_two")),
        (owner.clone(), Some("asenvcfg_one")),
        (owner.clone(), None),
        (login("other", "generation-1"), Some("asenvcfg_other")),
        (login("owner", "generation-2"), Some("asenvcfg_changed")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut intent = request();
        intent.idempotency_key = format!("cloud-start-{index}");
        intent.agent_name = format!("cloud-{index}");
        intent.execution_profile = execution_profile;
        intent.worktree = AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: environment_id.map(str::to_owned),
        };
        let run = apply_chat(&store, intent, index as i64 + 1).await;
        assert!(store.agent_runs_in_cloud(&run.plan.agent_id).await.unwrap());
    }
    let agents = store.login_agent_names(&provider).await.unwrap();
    assert_eq!(agents.len(), 6);
    assert!(agents.iter().all(|(_, _, _, cloud)| *cloud));
    for (profile, project, expected) in [
        (&owner, "dure", Some("cloud-3")), // Default supersedes the previous choice.
        (&owner, "other", None),
        (&login("owner", "generation-2"), "dure", Some("cloud-5")),
        (&login("other", "generation-1"), "dure", Some("cloud-4")),
    ] {
        let last = store
            .recent_cloud_runs(&provider, profile, Some(project))
            .await
            .unwrap();
        assert_eq!(
            last.first().map(|run| run.plan.request.agent_name.as_str()),
            expected
        );
    }
    let recent = store
        .recent_cloud_runs(&provider, &owner, None)
        .await
        .unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|run| run.plan.request.agent_name.as_str())
            .collect::<Vec<_>>(),
        ["cloud-2", "cloud-1"]
    );
    assert!(
        store
            .recent_cloud_runs(&provider, &AgentExecutionProfileV1::ProviderDefault, None)
            .await
            .unwrap()
            .is_empty()
    );
}

/// A succeeded chat Run of `intent`, started at `at`.
pub(crate) async fn apply_chat(
    store: &SqliteDomainStore,
    intent: AgentSpawnPreviewIntentV1,
    at: i64,
) -> AgentSpawnJournalReceiptV1 {
    let provider = intent.provider_id.clone();
    let providers =
        crate::provider_extension::test_structured_agent_provider_registry(provider.as_str());
    let planned = agent_spawn_api::preview(
        store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        intent,
        at,
    )
    .await
    .unwrap();
    assert!(matches!(
        planned.plan.launch,
        AgentSpawnLaunchPlanV1::StructuredProtocol
    ));
    let body = apply_body(&planned, "private prompt");
    let launcher = FixtureStructuredLauncher::for_provider(provider.as_str());
    let execution = AgentSpawnExecution {
        start_cause: Some(dure_app::AgentStartCauseV1::Request),
        unattended: false,
        project_root: PathBuf::from(crate::fixture_programs::absolute("/fixture/project")),
        project_display_name: "Dure".into(),
        workspace_acquirer: &FIXTURE_WORKSPACE,
        hold_untrusted_folder: FolderHold::Nowhere,
        keep_folder: &|_, _| Ok(()),
        launch: AgentSpawnLaunchExecution::StructuredProtocol {
            launcher: &launcher,
            provider_state_preparer: &FIXTURE_PROVIDER_STATE_PREPARER,
        },
    };

    let succeeded = apply(
        store,
        authorize(store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launcher.launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.prompt_calls.load(Ordering::SeqCst), 1);
    let binding = structured_binding(&succeeded).unwrap();
    assert_eq!(binding.provider_id, provider);
    assert_eq!(binding.agent_id, succeeded.plan.agent_id);
    succeeded
}

#[derive(Clone)]
struct FixtureLauncher {
    calls: Arc<AtomicUsize>,
}

type GateReport = (String, AgentSpawnStartupGateKindV1);

#[derive(Clone, Default)]
struct RecordingLauncher {
    calls: Arc<AtomicUsize>,
    initial_prompts: Arc<Mutex<Vec<Option<String>>>>,
    working_directories: Arc<Mutex<Vec<String>>>,
    permission_modes: Arc<Mutex<Vec<AgentSpawnPermissionModeV1>>>,
    setup_commands: Arc<Mutex<Vec<Option<String>>>>,
    provider_state_environments: Arc<Mutex<Vec<ProviderStateEnvironment>>>,
    provider_conversations: Arc<Mutex<Vec<Option<String>>>>,
    startup_gates: Arc<Mutex<Vec<GateReport>>>,
    first_run_prompts: Arc<Mutex<Vec<Vec<ProviderLaunchFeatureIdV1>>>>,
    /// What the Host shows about the launch prompt; `None` is a Host that
    /// showed nothing in time.
    launch_prompt: Option<LaunchPromptObservation>,
    launch_prompt_watches: Arc<Mutex<Vec<(String, LaunchPromptWatch)>>>,
}

impl RecordingLauncher {
    fn showing(launch_prompt: LaunchPromptObservation) -> Self {
        Self {
            launch_prompt: Some(launch_prompt),
            ..Self::default()
        }
    }
}

impl crate::workflow_launch::CredentialAwareWorkflowSessionLauncher for RecordingLauncher {
    fn observe_launch_prompt(
        &self,
        session: WorkflowSessionGenerationV1,
        watch: LaunchPromptWatch,
    ) -> crate::workflow_launch::LaunchPromptObservationFuture<'_> {
        self.launch_prompt_watches
            .lock()
            .unwrap()
            .push((session.session_id, watch));
        let observation = self.launch_prompt;
        Box::pin(async move { observation })
    }

    fn report_startup_gate(
        &self,
        session: WorkflowSessionGenerationV1,
        gate: AgentSpawnStartupGateKindV1,
    ) -> crate::workflow_launch::StartupGateReportFuture<'_> {
        self.startup_gates
            .lock()
            .unwrap()
            .push((session.session_id, gate));
        Box::pin(async { Ok(()) })
    }

    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: ProviderStateEnvironment,
        _presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        self.provider_state_environments
            .lock()
            .unwrap()
            .push(provider_state_environment);
        self.first_run_prompts
            .lock()
            .unwrap()
            .push(request.first_run_prompts.clone());
        let calls = Arc::clone(&self.calls);
        let initial_prompts = Arc::clone(&self.initial_prompts);
        let working_directories = Arc::clone(&self.working_directories);
        let permission_modes = Arc::clone(&self.permission_modes);
        let setup_commands = Arc::clone(&self.setup_commands);
        let provider_conversations = Arc::clone(&self.provider_conversations);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            initial_prompts
                .lock()
                .unwrap()
                .push(request.initial_prompt.clone());
            working_directories
                .lock()
                .unwrap()
                .push(request.working_directory.clone());
            permission_modes
                .lock()
                .unwrap()
                .push(request.permission_mode.clone());
            setup_commands.lock().unwrap().push(
                request
                    .prelaunch_command
                    .as_ref()
                    .map(|command| command.as_str().to_string()),
            );
            provider_conversations
                .lock()
                .unwrap()
                .push(request.provider_conversation_ref.clone());
            Ok(dure_app::WorkflowSessionLaunchReceiptV1 {
                launch_idempotency_key: request.launch_idempotency_key,
                session: WorkflowSessionGenerationV1 {
                    session_id: request.session_id,
                    workspace_id: request.workspace_id,
                    provider_id: request.provider_id,
                    runner_principal: "runner-principal-1".into(),
                    runner_instance: "runner-instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-instance-1".into(),
                    terminal_epoch: "terminal-epoch-1".into(),
                },
            })
        })
    }
}

/// Asks the store, while the Hub watches the launch prompt, the question a
/// provider's session-start enrollment asks: does an Agent bind this exact
/// Session generation yet?
struct EnrollmentProbeLauncher {
    launcher: RecordingLauncher,
    store: SqliteDomainStore,
    bound_during_watch: Mutex<Vec<bool>>,
}

impl crate::workflow_launch::CredentialAwareWorkflowSessionLauncher for EnrollmentProbeLauncher {
    fn observe_launch_prompt(
        &self,
        session: WorkflowSessionGenerationV1,
        watch: LaunchPromptWatch,
    ) -> crate::workflow_launch::LaunchPromptObservationFuture<'_> {
        Box::pin(async move {
            let bound = self
                .store
                .orchestration_run_authority_for_exact_session(&session)
                .await
                .is_ok();
            self.bound_during_watch.lock().unwrap().push(bound);
            self.launcher.observe_launch_prompt(session, watch).await
        })
    }

    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: ProviderStateEnvironment,
        presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        self.launcher.launch_with_provider_state(
            request,
            provider_state_environment,
            presentation_predecessor,
        )
    }
}

impl crate::workflow_launch::CredentialAwareWorkflowSessionLauncher for FixtureLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        _provider_state_environment: ProviderStateEnvironment,
        _presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        let calls = Arc::clone(&self.calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(dure_app::WorkflowSessionLaunchReceiptV1 {
                launch_idempotency_key: request.launch_idempotency_key,
                session: WorkflowSessionGenerationV1 {
                    session_id: request.session_id,
                    workspace_id: request.workspace_id,
                    provider_id: request.provider_id,
                    runner_principal: "runner-principal-1".into(),
                    runner_instance: "runner-instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-instance-1".into(),
                    terminal_epoch: "terminal-epoch-1".into(),
                },
            })
        })
    }
}

#[derive(Clone, Default)]
struct ResponseLossLauncher {
    calls: Arc<AtomicUsize>,
    effects: Arc<AtomicUsize>,
    session: Arc<Mutex<Option<dure_app::WorkflowSessionLaunchReceiptV1>>>,
}

impl crate::workflow_launch::CredentialAwareWorkflowSessionLauncher for ResponseLossLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        _provider_state_environment: ProviderStateEnvironment,
        _presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        let calls = Arc::clone(&self.calls);
        let effects = Arc::clone(&self.effects);
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            let created = {
                let mut stored = session.lock().unwrap();
                stored
                    .get_or_insert_with(|| {
                        effects.fetch_add(1, Ordering::SeqCst);
                        dure_app::WorkflowSessionLaunchReceiptV1 {
                            launch_idempotency_key: format!(
                                "{}-advanced",
                                request.launch_idempotency_key
                            ),
                            session: WorkflowSessionGenerationV1 {
                                session_id: format!("{}-advanced", request.session_id),
                                workspace_id: request.workspace_id,
                                provider_id: request.provider_id,
                                runner_principal: "runner-principal-1".into(),
                                runner_instance: "runner-instance-1".into(),
                                channel_epoch: "1".into(),
                                host_instance_id: "host-instance-1".into(),
                                terminal_epoch: "terminal-epoch-1".into(),
                            },
                        }
                    })
                    .clone()
            };
            if call == 0 {
                Err(WorkflowSessionLaunchFailureV1::new("fixture_launch_response_lost").unwrap())
            } else {
                Ok(created)
            }
        })
    }
}

#[derive(Clone)]
struct FixtureFailureLauncher {
    calls: Arc<AtomicUsize>,
}

impl crate::workflow_launch::CredentialAwareWorkflowSessionLauncher for FixtureFailureLauncher {
    fn launch_with_provider_state(
        &self,
        _request: WorkflowSessionLaunchRequestV1,
        _provider_state_environment: ProviderStateEnvironment,
        _presentation_predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        let calls = Arc::clone(&self.calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(WorkflowSessionLaunchFailureV1::new("fixture_runtime_unavailable").unwrap())
        })
    }
}

#[derive(Clone)]
struct FixturePromptDeliverer {
    calls: Arc<AtomicUsize>,
    uncertain: bool,
}

/// Answers whichever way a test needs: the provider reacted, or it stayed
/// silent after the prompt reached the PTY.
#[derive(Clone)]
struct FixturePromptActivityObserver {
    state: WorkflowPromptActivityStateV1,
}

impl FixturePromptActivityObserver {
    fn observed() -> Self {
        Self {
            state: WorkflowPromptActivityStateV1::Observed,
        }
    }

    fn stalled() -> Self {
        Self {
            state: WorkflowPromptActivityStateV1::Stalled,
        }
    }
}

impl WorkflowPromptActivityObserver for FixturePromptActivityObserver {
    fn observe(
        &self,
        _request: WorkflowPromptActivityObservationRequestV1,
    ) -> WorkflowPromptActivityFutureV1 {
        let state = self.state;
        Box::pin(async move {
            Ok(WorkflowPromptActivityReceiptV1 {
                state,
                observed_output_seq: "7".into(),
                error_code: None,
            })
        })
    }
}

fn fixture_prompt_evidence(terminal_epoch: String) -> WorkflowPromptDeliveryEvidenceV1 {
    WorkflowPromptDeliveryEvidenceV1::agent_prompt(terminal_epoch, "1", "1", Some("1".into()))
}

impl WorkflowPromptDeliverer for FixturePromptDeliverer {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let calls = Arc::clone(&self.calls);
        let uncertain = self.uncertain;
        let terminal_epoch = request.session.terminal_epoch;
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            if uncertain {
                return Err(
                    WorkflowPromptDeliveryFailureV1::new("fixture_prompt_uncertain", true).unwrap(),
                );
            }
            Ok(fixture_prompt_evidence(terminal_epoch))
        })
    }
}

/// A Host that holds the brief for the agent's start: nothing is written
/// yet, and the Host types it once the agent can take it.
#[derive(Clone, Default)]
struct HoldingPromptDeliverer {
    calls: Arc<AtomicUsize>,
}

impl WorkflowPromptDeliverer for HoldingPromptDeliverer {
    fn deliver(&self, _request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let calls = Arc::clone(&self.calls);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(WorkflowPromptDeliveryFailureV1::new(
                crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
                true,
            )
            .unwrap())
        })
    }
}

#[derive(Clone)]
struct NoWriteThenSuccessPromptDeliverer {
    calls: Arc<AtomicUsize>,
}

impl WorkflowPromptDeliverer for NoWriteThenSuccessPromptDeliverer {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let calls = Arc::clone(&self.calls);
        let terminal_epoch = request.session.terminal_epoch;
        Box::pin(async move {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(WorkflowPromptDeliveryFailureV1::new(
                    "fixture_prompt_not_written",
                    false,
                )
                .unwrap());
            }
            Ok(fixture_prompt_evidence(terminal_epoch))
        })
    }
}

async fn planned_prompt_spawn(store: &SqliteDomainStore) -> AgentSpawnJournalReceiptV1 {
    planned_prompt_spawn_for(store, "private prompt").await
}

async fn planned_prompt_spawn_for(
    store: &SqliteDomainStore,
    prompt: &str,
) -> AgentSpawnJournalReceiptV1 {
    register_project(store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut request = request();
    request.prompt_digest = Some(AgentSpawnPromptDigestV1::sha256(prompt));
    agent_spawn_api::preview(
        store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        request,
        1,
    )
    .await
    .unwrap()
}

async fn register_project(store: &SqliteDomainStore) {
    store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: dure_app::ProjectIdV1::new("dure").unwrap(),
            root_path: crate::fixture_programs::absolute("/fixture/project"),
            display_name: "Dure".into(),
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .unwrap();
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn dedicated_worktree_plan_is_authorized_for_the_workspace_boundary() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        dedicated_request(),
        1,
    )
    .await
    .unwrap();

    let authorized = authorize(
        &store,
        "dure-local",
        &apply_body(&planned, "private prompt"),
    )
    .await
    .unwrap();

    assert_eq!(authorized, planned);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn skip_permissions_is_authorized_for_the_runtime_boundary() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    register_project(&store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let bypass = store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                idempotency_key: "apply-defaults-bypass".into(),
                expected_revision: 0,
                defaults: BTreeMap::from([(
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                )]),
            },
            0,
        )
        .await
        .unwrap();
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        request(),
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        planned
            .plan
            .provider_launch_defaults
            .as_ref()
            .unwrap()
            .revision,
        bypass.document.revision
    );

    store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                idempotency_key: "apply-defaults-require".into(),
                expected_revision: bypass.document.revision,
                defaults: BTreeMap::from([(
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]),
            },
            2,
        )
        .await
        .unwrap();

    let authorized = authorize(
        &store,
        "dure-local",
        &apply_body(&planned, "private prompt"),
    )
    .await
    .unwrap();

    assert_eq!(authorized, planned);
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let succeeded = apply(
        &store,
        authorized,
        &apply_body(&planned, "private prompt"),
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(
        *launcher.permission_modes.lock().unwrap(),
        vec![AgentSpawnPermissionModeV1::SkipPermissions]
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn dedicated_worktree_is_acquired_once_and_drives_the_runtime_directory() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    register_project(&store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut requested = dedicated_request();
    requested.setup_command =
        Some(dure_app::WorkflowSessionPrelaunchCommandV1::new("pnpm install").unwrap());
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        1,
    )
    .await
    .unwrap();
    let body = apply_body(&planned, "private prompt");
    let workspace = RecordingWorkspace::default();
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let execution = AgentSpawnExecution {
        start_cause: Some(dure_app::AgentStartCauseV1::Request),
        unattended: false,
        project_root: PathBuf::from(crate::fixture_programs::absolute("/fixture/project")),
        project_display_name: "Dure".into(),
        workspace_acquirer: &workspace,
        hold_untrusted_folder: FolderHold::Nowhere,
        keep_folder: &|_, _| Ok(()),
        launch: AgentSpawnLaunchExecution::NativeCli {
            provider_executable: crate::fixture_programs::absolute("/fixture/codex"),
            provider_arguments: Vec::new(),
            provider_resume_arguments: None,
            start_folder: None,
            prompt_target: dure_app::AgentProviderPromptTargetV1::ProviderEvent,
            first_run_prompts: Vec::new(),
            launcher: &launcher,
            provider_state_preparer: &FIXTURE_PROVIDER_STATE_PREPARER,
            prompt_deliverer: &prompt_deliverer,
            prompt_activity_observer: &FixturePromptActivityObserver::observed(),
        },
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(workspace.acquire_calls.load(Ordering::SeqCst), 1);
    assert_eq!(workspace.resolve_calls.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *launcher.working_directories.lock().unwrap(),
        vec![
            PathBuf::from(crate::fixture_programs::absolute("/fixture/project"))
                .join(".worktrees")
                .join("feature-x")
                .to_str()
                .unwrap()
        ]
    );
    assert_eq!(
        *launcher.setup_commands.lock().unwrap(),
        vec![Some("pnpm install".into())]
    );
    assert_eq!(
        *launcher.provider_state_environments.lock().unwrap(),
        vec![provider_default_state_environment()]
    );
    assert!(matches!(
        &succeeded.completed[0].evidence,
        AgentSpawnStageEvidenceV1::Worktree {
            disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
            lease: Some(lease),
            ..
        } if lease.directory_name == "feature-x"
    ));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn native_exact_resume_reaches_the_existing_launcher_and_durable_binding() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    register_project(&store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut requested = request();
    requested.idempotency_key = "spawn-native-resume".into();
    requested.provider_conversation_ref =
        AgentProviderConversationPlanV1::resume("conversation-history").unwrap();
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        1,
    )
    .await
    .unwrap();
    assert!(matches!(
        planned.plan.launch,
        AgentSpawnLaunchPlanV1::NativeCli { .. }
    ));
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: prompt_calls,
        uncertain: false,
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(
        *launcher.provider_conversations.lock().unwrap(),
        vec![Some("conversation-history".into())]
    );
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&succeeded.plan.agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conversation-history")
    );
}

async fn planned_native_claude_prompt_spawn(
    store: &SqliteDomainStore,
) -> AgentSpawnJournalReceiptV1 {
    planned_native_claude_prompt_spawn_in(store, AgentSpawnWorktreePolicyV1::ProjectRoot).await
}

async fn planned_native_claude_prompt_spawn_in(
    store: &SqliteDomainStore,
    worktree: AgentSpawnWorktreePolicyV1,
) -> AgentSpawnJournalReceiptV1 {
    register_project(store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut request = request();
    request.worktree = worktree;
    request.idempotency_key = "spawn-native-claude-prompt".into();
    request.provider_id = ProviderIdV1::new("claude").unwrap();
    request.agent_name = "claude-1".into();
    request.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    agent_spawn_api::preview(
        store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        request,
        1,
    )
    .await
    .unwrap()
}

fn apply_body(receipt: &AgentSpawnJournalReceiptV1, prompt: &str) -> AgentSpawnApplyBody {
    AgentSpawnApplyBody {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: receipt.operation_id.clone(),
        plan_token: receipt.plan.plan_token.clone(),
        expected_last_sequence: receipt.last_sequence,
        prompt: Some(prompt.into()),
    }
}

fn execution<'a>(
    launcher: &'a dyn crate::workflow_launch::CredentialAwareWorkflowSessionLauncher,
    prompt_deliverer: &'a dyn WorkflowPromptDeliverer,
    prompt_activity_observer: &'a dyn WorkflowPromptActivityObserver,
) -> AgentSpawnExecution<'a> {
    execution_with_prompt_target(
        launcher,
        prompt_deliverer,
        &FIXTURE_PROVIDER_STATE_PREPARER,
        prompt_activity_observer,
        dure_app::AgentProviderPromptTargetV1::ProviderEvent,
    )
}

fn execution_with_provider_state_preparer<'a>(
    launcher: &'a dyn crate::workflow_launch::CredentialAwareWorkflowSessionLauncher,
    prompt_deliverer: &'a dyn WorkflowPromptDeliverer,
    provider_state_preparer: &'a dyn AgentSpawnProviderStatePreparer,
    prompt_activity_observer: &'a dyn WorkflowPromptActivityObserver,
) -> AgentSpawnExecution<'a> {
    execution_with_prompt_target(
        launcher,
        prompt_deliverer,
        provider_state_preparer,
        prompt_activity_observer,
        dure_app::AgentProviderPromptTargetV1::ProviderEvent,
    )
}

fn execution_with_prompt_target<'a>(
    launcher: &'a dyn crate::workflow_launch::CredentialAwareWorkflowSessionLauncher,
    prompt_deliverer: &'a dyn WorkflowPromptDeliverer,
    provider_state_preparer: &'a dyn AgentSpawnProviderStatePreparer,
    prompt_activity_observer: &'a dyn WorkflowPromptActivityObserver,
    prompt_target: dure_app::AgentProviderPromptTargetV1,
) -> AgentSpawnExecution<'a> {
    AgentSpawnExecution {
        start_cause: Some(dure_app::AgentStartCauseV1::Request),
        unattended: false,
        project_root: PathBuf::from(crate::fixture_programs::absolute("/fixture/project")),
        project_display_name: "Dure".into(),
        workspace_acquirer: &FIXTURE_WORKSPACE,
        hold_untrusted_folder: FolderHold::Nowhere,
        keep_folder: &|_, _| Ok(()),
        launch: AgentSpawnLaunchExecution::NativeCli {
            provider_executable: crate::fixture_programs::absolute("/fixture/codex"),
            provider_arguments: Vec::new(),
            provider_resume_arguments: None,
            start_folder: None,
            prompt_target,
            first_run_prompts: Vec::new(),
            launcher,
            provider_state_preparer,
            prompt_deliverer,
            prompt_activity_observer,
        },
    }
}

fn provider_default_state_environment() -> ProviderStateEnvironment {
    ProviderStateEnvironment::from_mutations(
        BTreeMap::new(),
        BTreeSet::from(["CODEX_HOME".into(), "CODEX_SQLITE_HOME".into()]),
    )
    .unwrap()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn apply_journals_runtime_launch_and_persists_reasoning_effort() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    register_project(&store).await;
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut requested = request();
    requested.effort = Some(AgentSpawnEffortSelectionV1::parse("xhigh").unwrap());
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        requested,
        1,
    )
    .await
    .unwrap();
    let body = apply_body(&planned, "private prompt");
    let authorized = authorize(&store, "dure-local", &body).await.unwrap();
    let launch_calls = Arc::new(AtomicUsize::new(0));
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let launcher = FixtureLauncher {
        calls: Arc::clone(&launch_calls),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let succeeded = apply(
        &store,
        authorized,
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(succeeded.last_sequence, 8);
    assert_eq!(
        succeeded
            .completed
            .iter()
            .map(|stage| stage.stage)
            .collect::<Vec<_>>(),
        vec![
            AgentSpawnStageV1::Worktree,
            AgentSpawnStageV1::RuntimeLaunch,
            AgentSpawnStageV1::PromptDelivery,
        ]
    );
    assert_eq!(launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
    let selection = store
        .agent_runtime_selection(&succeeded.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert_eq!(
        selection.execution_profile,
        succeeded.plan.request.execution_profile
    );
    assert_eq!(
        serde_json::to_value(&selection).unwrap()["effort"],
        serde_json::json!("xhigh")
    );
    assert!(
        !serde_json::to_string(&succeeded)
            .unwrap()
            .contains("private prompt")
    );

    let replay = authorize(&store, "dure-local", &body).await.unwrap();
    assert!(!requires_external_context(&replay));
    let replayed = apply(&store, replay, &body, None).await.unwrap();
    assert_eq!(replayed, succeeded);
    assert_eq!(launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn brief_waits_for_sign_in() {
    use crate::fixture_executable::write_fixture_executable;

    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    register_project(&store).await;
    let prompt = "yesterday's first turn";
    let mut request = request();
    request.provider_id = ProviderIdV1::new("amp").unwrap();
    request.prompt_digest = Some(AgentSpawnPromptDigestV1::sha256(prompt));
    let planned = agent_spawn_api::preview(
        &store,
        &crate::provider_extension::test_local_agent_provider_registry(),
        "dure-local",
        "generation-1",
        project(),
        request,
        1,
    )
    .await
    .unwrap();
    let body = apply_body(&planned, prompt);
    let executable = root
        .path()
        .join(format!("amp{}", std::env::consts::EXE_SUFFIX));
    write_fixture_executable(
        &executable,
        r#"#!/bin/sh
printf '%s' "$*" > checked
/bin/cat > received
exit 1
"#,
    );
    let launcher = RecordingLauncher::default();
    let deliverer = FixturePromptDeliverer {
        calls: Arc::default(),
        uncertain: false,
    };
    let observer = FixturePromptActivityObserver::observed();
    let mut execution = execution_with_prompt_target(
        &launcher,
        &deliverer,
        &FIXTURE_PROVIDER_STATE_PREPARER,
        &observer,
        dure_app::AgentProviderPromptTargetV1::LaunchArgument,
    );
    execution.project_root = root.path().into();
    let AgentSpawnLaunchExecution::NativeCli {
        provider_executable,
        provider_arguments,
        ..
    } = &mut execution.launch
    else {
        unreachable!()
    };
    let mut command = if cfg!(windows) {
        Vec::new()
    } else {
        dure_provider_adapter::managed_environment::unix_managed_launch_prefix("stable", None)
    };
    command.push(executable.to_str().unwrap().into());
    *provider_executable = command.remove(0);
    *provider_arguments = command;
    let result = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(root.path().join("checked")).unwrap(),
        b"usage"
    );
    assert!(
        std::fs::read(root.path().join("received"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 0);
    assert_eq!(deliverer.calls.load(Ordering::SeqCst), 0);
    let AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage: AgentSpawnStageV1::RuntimeLaunch,
        error_code,
        error_detail: Some(detail),
        ..
    } = result.recovery
    else {
        panic!("expected sign-in refusal")
    };
    assert_eq!(error_code, "managed_provider_credential_unavailable");
    assert!(detail.contains("default amp account") && detail.contains("amp login"));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn launch_argument_prompt_never_crosses_the_pty_delivery_path() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(
        *launcher.initial_prompts.lock().unwrap(),
        vec![Some("private prompt".to_string())],
    );
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
    assert!(succeeded.completed.iter().any(|stage| matches!(
        stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: true,
            ..
        }
    )));
    assert!(
        !serde_json::to_string(&succeeded)
            .unwrap()
            .contains("private prompt")
    );

    let replay = authorize(&store, "dure-local", &body).await.unwrap();
    assert_eq!(apply(&store, replay, &body, None).await.unwrap(), succeeded);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn launch_argument_prompt_enforces_the_current_byte_boundary() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let prompt = "x".repeat(16 * 1024);
    let planned = planned_prompt_spawn_for(&store, &prompt).await;
    let body = apply_body(&planned, &prompt);
    let oversized_body = apply_body(&planned, &format!("{prompt}x"));
    assert_eq!(
        authorize(&store, "dure-local", &oversized_body)
            .await
            .unwrap_err(),
        "agent_spawn_apply_request_invalid"
    );
    assert_eq!(
        store
            .agent_spawn_receipt(&planned.plan.operation_id)
            .await
            .unwrap()
            .unwrap(),
        planned
    );
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(
        *launcher.initial_prompts.lock().unwrap(),
        vec![Some(prompt)]
    );
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
    assert!(succeeded.completed.iter().any(|stage| matches!(
        stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: true,
            ..
        }
    )));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn authority_divergence_is_rejected_before_journal_progress() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;

    let mut wrong_token = apply_body(&planned, "private prompt");
    wrong_token.plan_token =
        AgentSpawnPlanTokenV1::new(format!("sha256:{}", "0".repeat(64))).unwrap();
    assert_eq!(
        authorize(&store, "dure-local", &wrong_token)
            .await
            .unwrap_err(),
        "agent_spawn_apply_authority_mismatch"
    );

    let stale = AgentSpawnApplyBody {
        expected_last_sequence: planned.last_sequence + 1,
        ..apply_body(&planned, "private prompt")
    };
    assert_eq!(
        authorize(&store, "dure-local", &stale).await.unwrap_err(),
        "agent_spawn_revision_conflict"
    );
    assert_eq!(
        authorize(
            &store,
            "different-backend",
            &apply_body(&planned, "private prompt"),
        )
        .await
        .unwrap_err(),
        "agent_spawn_apply_authority_mismatch"
    );
    assert_eq!(
        authorize(
            &store,
            "dure-local",
            &apply_body(&planned, "different prompt"),
        )
        .await
        .unwrap_err(),
        "agent_spawn_prompt_mismatch"
    );
    let unchanged = store
        .agent_spawn_receipt(&planned.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unchanged, planned);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn backend_successor_can_resume_the_exact_persisted_operation() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;

    assert_eq!(planned.plan.authority.backend_generation, "generation-1");
    let resumed = authorize(
        &store,
        "dure-local",
        &apply_body(&planned, "private prompt"),
    )
    .await
    .unwrap();

    assert_eq!(resumed, planned);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn runtime_response_loss_reconciles_one_advanced_successor() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let requested_session_id = native_launch(&planned.plan).unwrap().0.to_owned();
    let successor_session_id = format!("{requested_session_id}-advanced");
    let body = apply_body(&planned, "private prompt");
    let launcher = ResponseLossLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };

    let inspect = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(inspect.state, AgentSpawnJournalStateV1::RetryRequired);
    assert!(matches!(
        inspect.recovery,
        AgentSpawnRecoveryDirectiveV1::RetryRequired {
            stage: AgentSpawnStageV1::RuntimeLaunch,
            failed_attempt: 1,
            ref error_code,
            ..
        } if error_code == "fixture_launch_response_lost"
    ));
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.effects.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);

    let mut retry = body.clone();
    retry.expected_last_sequence = inspect.last_sequence;
    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 2);
    assert_eq!(launcher.effects.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
    let (session, launch_idempotency_key) = succeeded
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                session,
                launch_idempotency_key,
                ..
            } => Some((session, launch_idempotency_key.as_deref())),
            _ => None,
        })
        .unwrap();
    assert_ne!(session.session_id, requested_session_id);
    assert_eq!(session.session_id, successor_session_id);
    let successor_launch_idempotency_key =
        format!("spawn-runtime:{}-advanced", planned.operation_id.as_str());
    assert_eq!(
        launch_idempotency_key,
        Some(successor_launch_idempotency_key.as_str())
    );
    let authority = store
        .agent_checkpoint_binding_authority(&succeeded.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.session_id, session.session_id);
    assert_eq!(authority.runtime_workspace_id, session.workspace_id);
    assert_eq!(authority.runner_principal, session.runner_principal);
    assert_eq!(authority.runner_instance, session.runner_instance);
    assert_eq!(authority.channel_epoch, session.channel_epoch);
    assert_eq!(authority.host_instance_id, session.host_instance_id);
    assert_eq!(authority.terminal_epoch, session.terminal_epoch);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn runtime_launch_failure_is_journaled_before_client_retry() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launch_calls = Arc::new(AtomicUsize::new(0));
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let launcher = FixtureFailureLauncher {
        calls: Arc::clone(&launch_calls),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };

    let failed = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();

    assert_eq!(failed.state, AgentSpawnJournalStateV1::RetryRequired);
    assert_eq!(failed.last_sequence, 5);
    assert!(matches!(
        failed.recovery,
        AgentSpawnRecoveryDirectiveV1::RetryRequired {
            stage: AgentSpawnStageV1::RuntimeLaunch,
            failed_attempt: 1,
            ref error_code,
            ..
        } if error_code == "fixture_runtime_unavailable"
    ));
    assert_eq!(launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        store
            .agent_spawn_receipt(&planned.operation_id)
            .await
            .unwrap()
            .unwrap(),
        failed
    );
}

/// The Host started the provider with the prompt, then the Agent binding could
/// not be recorded. The receipt names the running session and the store's
/// cause, and a retry with the same request binds that session through its
/// launch key instead of leaving it orphaned.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_binding_lost_after_launch_names_the_running_session_and_binds_it_on_retry() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let session_id = native_launch(&planned.plan).unwrap().0.to_owned();
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let prompt_activity = FixturePromptActivityObserver::observed();
    let launch_argument = || {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &prompt_activity,
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )
    };
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_spawn_binding BEFORE INSERT ON session_bindings \
         BEGIN SELECT RAISE(ABORT, 'fault-injected binding publication'); END",
    )
    .execute(&fault_pool)
    .await
    .unwrap();

    let unbound = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(launch_argument()),
    )
    .await
    .unwrap();

    assert_eq!(unbound.state, AgentSpawnJournalStateV1::RetryRequired);
    let AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage: AgentSpawnStageV1::RuntimeLaunch,
        ref error_code,
        error_detail: Some(ref detail),
        ..
    } = unbound.recovery
    else {
        panic!(
            "expected a runtime launch retry, got {:?}",
            unbound.recovery
        );
    };
    assert_eq!(error_code, "agent_spawn_native_binding_failed");
    assert!(detail.contains(&session_id), "{detail}");
    assert!(
        detail.contains("fault-injected binding publication"),
        "{detail}"
    );
    assert!(!detail.contains("private prompt"), "{detail}");
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&planned.plan.agent_id)
            .await
            .unwrap(),
        None
    );

    sqlx::query("DROP TRIGGER fail_spawn_binding")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;
    let mut retry = body.clone();
    retry.expected_last_sequence = unbound.last_sequence;
    let bound = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(launch_argument()),
    )
    .await
    .unwrap();

    assert_eq!(bound.state, AgentSpawnJournalStateV1::Succeeded);
    let (session, launch_idempotency_key) = bound
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                session,
                launch_idempotency_key,
                initial_prompt_accepted: true,
                ..
            } => Some((session, launch_idempotency_key.as_deref())),
            _ => None,
        })
        .unwrap();
    // The retry asks the Host for the same launch, which reconciles the
    // running session rather than starting another provider.
    assert_eq!(session.session_id, session_id);
    assert_eq!(
        launch_idempotency_key,
        Some(format!("spawn-runtime:{}", planned.operation_id.as_str()).as_str())
    );
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&bound.plan.agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        session_id
    );
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
    // The provider runs since the first try, and the retry doesn't say that it
    // started the Agent, or when (#3249).
    let runtime = dure_app::native_runtime_ref(&session.session_id, &session.terminal_epoch);
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let start = store.agent_last_start(&bound.plan.agent_id, &runtime).await;
        assert_eq!(start.unwrap(), None);
    }
}

/// A single transient `Busy` on the checkpoint binding read after the provider
/// has started retries that read once and binds the exact returned generation
/// without relaunching the provider or resending its prompt (#2884).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_single_busy_binding_read_after_launch_binds_the_session_without_relaunching() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let session_id = native_launch(&planned.plan).unwrap().0.to_owned();
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let prompt_activity = FixturePromptActivityObserver::observed();

    super::binding_read_fault::inject_busy(planned.plan.agent_id.as_str(), 1);
    let bound = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &prompt_activity,
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();

    assert_eq!(bound.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);
    let authority = store
        .agent_checkpoint_binding_authority(&planned.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(authority.binding.session_id, session_id);
    assert_eq!(authority.binding.binding_generation, 1);
}

/// When both the initial binding read and its single bounded retry see `Busy`,
/// the spawn still reports `RetryRequired` so a retry with the original launch
/// key can finish binding (#2884).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_sustained_busy_binding_read_still_offers_recovery_with_the_original_launch_key() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let session_id = native_launch(&planned.plan).unwrap().0.to_owned();
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let prompt_activity = FixturePromptActivityObserver::observed();
    let launch_argument = || {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &prompt_activity,
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )
    };

    super::binding_read_fault::inject_busy(planned.plan.agent_id.as_str(), 2);
    let unbound = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(launch_argument()),
    )
    .await
    .unwrap();

    assert_eq!(unbound.state, AgentSpawnJournalStateV1::RetryRequired);
    let AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage: AgentSpawnStageV1::RuntimeLaunch,
        ref error_code,
        error_detail: Some(ref detail),
        ..
    } = unbound.recovery
    else {
        panic!(
            "expected a runtime launch retry, got {:?}",
            unbound.recovery
        );
    };
    assert_eq!(error_code, "agent_spawn_native_binding_failed");
    assert!(detail.contains(&session_id), "{detail}");
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&planned.plan.agent_id)
            .await
            .unwrap(),
        None
    );

    let mut retry = body.clone();
    retry.expected_last_sequence = unbound.last_sequence;
    let bound = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(launch_argument()),
    )
    .await
    .unwrap();

    assert_eq!(bound.state, AgentSpawnJournalStateV1::Succeeded);
    let launch_idempotency_key = bound
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                launch_idempotency_key,
                ..
            } => launch_idempotency_key.as_deref(),
            _ => None,
        });
    assert_eq!(
        launch_idempotency_key,
        Some(format!("spawn-runtime:{}", planned.operation_id.as_str()).as_str())
    );
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&planned.plan.agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        session_id
    );
}

/// Retrying a transient busy read still enforces existing ownership checks and
/// never overwrites a conflicting owner of the exact session generation (#2884).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_busy_binding_read_retry_never_overwrites_another_owner_of_the_exact_session() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let (session_id, runtime) = native_launch(&planned.plan).unwrap();
    let other_project = dure_app::ProjectIdV1::new("other-owner-project").unwrap();
    let other_workspace = dure_app::WorkspaceIdV1::new("other-owner-workspace").unwrap();
    let other_agent = AgentIdV1::new("other-owner-agent").unwrap();
    store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: other_project.clone(),
            display_name: "Other owner project".into(),
            root_path: root.path().to_string_lossy().into_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: other_workspace.clone(),
            project_id: other_project,
            root_path: root.path().to_string_lossy().into_owned(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: other_agent.clone(),
            workspace_id: other_workspace,
            provider_id: planned.plan.request.provider_id.clone(),
            display_name: "Other owner".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let other_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: other_agent.clone(),
            runtime_kind_id: runtime.runtime_kind_id.clone(),
            session_id: session_id.to_owned(),
            provider_conversation_id: None,
            credential_reference_id: None,
            binding_generation: 1,
            bound_at_ms: 1,
        },
        runtime_workspace_id: planned.plan.workspace_id.as_str().to_owned(),
        runner_principal: "runner-principal-1".into(),
        runner_instance: "runner-instance-1".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host-instance-1".into(),
        terminal_epoch: "terminal-epoch-1".into(),
        updated_at_ms: 1,
    };
    store
        .upsert_agent_checkpoint_binding_authority(&other_authority)
        .await
        .unwrap();

    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let prompt_activity = FixturePromptActivityObserver::observed();

    super::binding_read_fault::inject_busy(planned.plan.agent_id.as_str(), 1);
    let refused = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &prompt_activity,
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();

    assert_eq!(refused.state, AgentSpawnJournalStateV1::RetryRequired);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&other_agent)
            .await
            .unwrap()
            .as_ref(),
        Some(&other_authority)
    );
    assert_eq!(
        store
            .agent_checkpoint_binding_authority(&planned.plan.agent_id)
            .await
            .unwrap(),
        None
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn concurrent_apply_uses_the_journal_fence_and_crosses_each_boundary_once() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let first = authorize(&store, "dure-local", &body).await.unwrap();
    let second = authorize(&store, "dure-local", &body).await.unwrap();
    let launch_calls = Arc::new(AtomicUsize::new(0));
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let launcher = FixtureLauncher {
        calls: Arc::clone(&launch_calls),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: false,
    };
    let activity_observer = FixturePromptActivityObserver::observed();

    let first_apply = apply(
        &store,
        first,
        &body,
        Some(execution(&launcher, &prompt_deliverer, &activity_observer)),
    );
    let second_apply = apply(
        &store,
        second,
        &body,
        Some(execution(&launcher, &prompt_deliverer, &activity_observer)),
    );
    let (first_result, second_result) = tokio::join!(first_apply, second_apply);
    assert_eq!(
        usize::from(first_result.is_ok()) + usize::from(second_result.is_ok()),
        1
    );
    assert_eq!(launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
    let stored = store
        .agent_spawn_receipt(&planned.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, AgentSpawnJournalStateV1::Succeeded);
}

/// A prompt that reached the PTY is not a task the provider took up. When the
/// provider stays silent the spawn must say so — 2026-09-01 it reported
/// `succeeded` for an agent that had been handed nothing, because the stage
/// committed on the write receipt alone.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_prompt_the_provider_never_answered_is_not_a_successful_spawn() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = FixtureLauncher {
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };

    let unanswered = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::stalled(),
        )),
    )
    .await
    .unwrap();

    assert_ne!(unanswered.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(
        unanswered.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    // The bytes did reach the PTY, so the prompt must never be replayed — the
    // recovery says "do not resend", not "retry".
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = unanswered.recovery
    else {
        panic!("an unanswered prompt must not be replayed, got {unanswered:?}");
    };
    assert_eq!(error_code.as_deref(), Some("agent_spawn_prompt_unanswered"));
    // The receipt says what was observed, not only that something went wrong.
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("no output")),
        "the failure must carry its evidence, got {error_detail:?}"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn uncertain_prompt_delivery_is_durable_and_never_replayed() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launch_calls = Arc::new(AtomicUsize::new(0));
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let launcher = FixtureLauncher {
        calls: Arc::clone(&launch_calls),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::clone(&prompt_calls),
        uncertain: true,
    };
    let uncertain = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        uncertain.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    assert_eq!(uncertain.last_sequence, 7);
    assert!(matches!(
        uncertain.recovery,
        AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
            error_code: Some(ref code),
            ..
        } if code == "fixture_prompt_uncertain"
    ));
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);

    let mut retry = body.clone();
    retry.expected_last_sequence = uncertain.last_sequence;
    let replayed = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        None,
    )
    .await
    .unwrap();
    assert_eq!(replayed, uncertain);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn prompt_failure_before_any_write_can_retry_the_persisted_stage() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launch_calls = Arc::new(AtomicUsize::new(0));
    let prompt_calls = Arc::new(AtomicUsize::new(0));
    let launcher = FixtureLauncher {
        calls: Arc::clone(&launch_calls),
    };
    let prompt_deliverer = NoWriteThenSuccessPromptDeliverer {
        calls: Arc::clone(&prompt_calls),
    };
    let provider_state_preparer = RecordingProviderStatePreparer::default();

    let retry_required = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_provider_state_preparer(
            &launcher,
            &prompt_deliverer,
            &provider_state_preparer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        retry_required.state,
        AgentSpawnJournalStateV1::RetryRequired
    );
    assert!(matches!(
        retry_required.recovery,
        AgentSpawnRecoveryDirectiveV1::RetryRequired {
            stage: AgentSpawnStageV1::PromptDelivery,
            failed_attempt: 1,
            ref error_code,
            ..
        } if error_code == "fixture_prompt_not_written"
    ));

    let mut retry = body.clone();
    retry.expected_last_sequence = retry_required.last_sequence;
    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution_with_provider_state_preparer(
            &launcher,
            &prompt_deliverer,
            &provider_state_preparer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();
    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_calls.load(Ordering::SeqCst), 2);
    assert_eq!(provider_state_preparer.calls.load(Ordering::SeqCst), 1);
}

/// A provider stops at its folder-trust prompt before it reads anything,
/// including the prompt handed to its launch command, and runs no hook until
/// the person answers (observed on Claude Code 2.1.316, whose prompt still
/// rode its launch command). The Hub reads the trust decision from the
/// selected profile, so for a launch that carries its prompt, as
/// Antigravity's does, it tells the Host the agent needs input instead of
/// leaving `dure ls` to show a merely waiting agent.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_spawn_into_an_untrusted_folder_reports_the_trust_prompt_to_the_host() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };

    let applied = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &UNTRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();

    let (session_id, _) = native_launch(&applied.plan).unwrap();
    assert_eq!(
        *launcher.startup_gates.lock().unwrap(),
        vec![(
            session_id.to_string(),
            AgentSpawnStartupGateKindV1::WorkspaceTrust
        )]
    );
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);

    // The prompt rode the launch command, so Claude submits it once the folder
    // is trusted; until then nothing proves it was read, and typing it again
    // would answer the dialog. The receipt says exactly that.
    assert_eq!(
        *launcher.initial_prompts.lock().unwrap(),
        vec![Some("private prompt".to_string())]
    );
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
    assert!(applied.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: Some(AgentSpawnStartupGateV1 {
                kind: AgentSpawnStartupGateKindV1::WorkspaceTrust,
                launch_prompt_carried: true,
            }),
            ..
        }
    )));
    assert_eq!(
        applied.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &applied.recovery
    else {
        panic!("a prompt queued behind the trust gate must never be replayed, got {applied:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_workspace_trust")
    );
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("trust")),
        "the failure must say what the person has to do, got {error_detail:?}"
    );
    assert!(
        !serde_json::to_string(&applied)
            .unwrap()
            .contains("private prompt")
    );

    // A retry sees the same receipt: the prompt is neither relaunched nor typed.
    let mut retry = apply_body(&planned, "private prompt");
    retry.expected_last_sequence = applied.last_sequence;
    let replayed = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &UNTRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();
    assert_eq!(replayed, applied);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
}

/// A provider that trusts the repository, and a worktree only once that trust
/// was carried to it.
#[derive(Default)]
struct RepositoryTrustPreparer {
    carried: Mutex<Vec<PathBuf>>,
    from_accounts: Mutex<Vec<PathBuf>>,
}

impl AgentSpawnProviderStatePreparer for RepositoryTrustPreparer {
    fn prepare<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
    ) -> ProviderStatePreparationFuture<'a> {
        Box::pin(async { Ok(provider_default_state_environment()) })
    }

    fn workspace_trusted<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        workspace: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        assert_eq!(*self.from_accounts.lock().unwrap(), [workspace]);
        let trusted = self
            .carried
            .lock()
            .unwrap()
            .iter()
            .any(|it| it == workspace);
        Box::pin(async move { Ok(trusted) })
    }

    fn carry_account_trust<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        folder: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        self.from_accounts.lock().unwrap().push(folder.into());
        // The launch goes on without it.
        Box::pin(async { Err("workspace_trust_unavailable".to_string()) })
    }

    fn carry_repository_trust<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _execution_profile: &'a AgentExecutionProfileV1,
        worktree: &'a Path,
    ) -> WorkspaceTrustFuture<'a> {
        self.carried.lock().unwrap().push(worktree.into());
        Box::pin(async { Ok(true) })
    }
}

/// The trust reaches the provider's record before the launch reads it, so the
/// receipt names no question. A folder Dure did not make takes on nothing.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_worktree_dure_made_is_trusted_before_its_agent_starts() {
    let dedicated = dedicated_request().worktree;
    for (worktree, made_by_dure) in [
        (dedicated, true),
        (AgentSpawnWorktreePolicyV1::ProjectRoot, false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let planned = planned_native_claude_prompt_spawn_in(&store, worktree).await;
        let body = apply_body(&planned, "private prompt");
        let launcher = RecordingLauncher::default();
        let prompt_deliverer = FixturePromptDeliverer {
            calls: Arc::new(AtomicUsize::new(0)),
            uncertain: false,
        };
        let preparer = RepositoryTrustPreparer::default();
        let applied = apply(
            &store,
            authorize(&store, "dure-local", &body).await.unwrap(),
            &body,
            Some(execution_with_prompt_target(
                &launcher,
                &prompt_deliverer,
                &preparer,
                &FixturePromptActivityObserver::observed(),
                dure_app::AgentProviderPromptTargetV1::LaunchArgument,
            )),
        )
        .await
        .unwrap();
        assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(preparer.from_accounts.lock().unwrap().len(), 1);
        assert_eq!(
            preparer.carried.lock().unwrap().len(),
            usize::from(made_by_dure)
        );
        assert_eq!(
            runtime_launch_startup_gate(&applied).map(|gate| gate.kind),
            (!made_by_dure).then_some(AgentSpawnStartupGateKindV1::WorkspaceTrust)
        );
    }
}

/// Claude's brief never rides its launch command (#865), so behind the trust
/// prompt the Host holds it: Claude fires no SessionStart until the person
/// trusts the folder, and the Host types the brief only after that. The Hub
/// reports nothing to the Host, where a report that input is required would
/// read as Claude's own stop at sign-in and refuse the brief; Claude reports
/// the dialog itself. It sends the brief, records the gate with where the
/// brief stands, and never sends it again.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_leaves_its_brief_with_the_host_behind_the_trust_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_deliverer = HoldingPromptDeliverer::default();
    let prompt_activity_observer = FixturePromptActivityObserver::observed();
    let execution = || {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &UNTRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &prompt_activity_observer,
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )
    };

    let held = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution()),
    )
    .await
    .unwrap();

    assert_eq!(*launcher.initial_prompts.lock().unwrap(), vec![None]);
    assert!(launcher.startup_gates.lock().unwrap().is_empty());
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
    assert!(held.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: Some(AgentSpawnStartupGateV1 {
                kind: AgentSpawnStartupGateKindV1::WorkspaceTrust,
                launch_prompt_carried: false,
            }),
            ..
        }
    )));
    assert_eq!(
        held.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &held.recovery
    else {
        panic!("a brief the Host holds must never be sent again, got {held:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_workspace_trust")
    );
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Dure holds the prompt")),
        "the failure must say the brief waits for the folder's trust, got {error_detail:?}"
    );
    assert!(launcher.launch_prompt_watches.lock().unwrap().is_empty());

    // A retry sees the same receipt: the brief is neither relaunched nor sent.
    let mut retry = apply_body(&planned, "private prompt");
    retry.expected_last_sequence = held.last_sequence;
    let replayed = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution()),
    )
    .await
    .unwrap();
    assert_eq!(replayed, held);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
}

/// A Host that predates the hold writes nothing behind the trust prompt and
/// says so. The delivery stays retryable, and once the person trusts the
/// folder the retry types the brief into the same session.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_retries_its_brief_after_trust_on_a_host_that_cannot_hold_it() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_deliverer = NoWriteThenSuccessPromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let prompt_activity_observer = FixturePromptActivityObserver::observed();
    let execution = |preparer| {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            preparer,
            &prompt_activity_observer,
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )
    };

    let blocked = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(&UNTRUSTED_CLAUDE_WORKSPACE_PREPARER)),
    )
    .await
    .unwrap();
    assert_eq!(blocked.state, AgentSpawnJournalStateV1::RetryRequired);
    let AgentSpawnRecoveryDirectiveV1::RetryRequired {
        error_code,
        error_detail,
        ..
    } = &blocked.recovery
    else {
        panic!("an unwritten brief stays retryable, got {blocked:?}");
    };
    assert_eq!(error_code, "agent_spawn_prompt_behind_workspace_trust");
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.ends_with("trust the folder in the session and retry")),
        "{error_detail:?}"
    );

    let (session_id, _) = native_launch(&blocked.plan).unwrap();
    let mut retry = apply_body(&planned, "private prompt");
    retry.expected_last_sequence = blocked.last_sequence;
    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution(&TRUSTED_CLAUDE_WORKSPACE_PREPARER)),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *launcher.launch_prompt_watches.lock().unwrap(),
        vec![(
            session_id.to_string(),
            LaunchPromptWatch::TurnStartUnrefusedFor(CLAUDE_SIGN_IN_REFUSAL_WINDOW)
        )]
    );
}

/// Behind Claude's one-time Code Mode question a typed brief is held the same
/// way: the receipt names the question and says Dure types the brief once it
/// is answered. The launch names the question for the Host, which reads the
/// account's answer where Claude runs and raises the person's wait while
/// Claude is silent behind it; the Hub watches for that wait once the Host
/// holds the brief, and reports nothing itself.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_leaves_its_brief_with_the_host_behind_the_code_mode_question() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::FirstRunPrompt);
    let prompt_deliverer = HoldingPromptDeliverer::default();
    let observer = FixturePromptActivityObserver::observed();
    let mut execution = execution_with_prompt_target(
        &launcher,
        &prompt_deliverer,
        &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
        &observer,
        dure_app::AgentProviderPromptTargetV1::ProviderEvent,
    );
    let code_mode = ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap();
    let AgentSpawnLaunchExecution::NativeCli {
        first_run_prompts, ..
    } = &mut execution.launch
    else {
        unreachable!("a native launch");
    };
    *first_run_prompts = vec![code_mode.clone()];
    let held = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    let (session_id, _) = native_launch(&held.plan).unwrap();
    assert_eq!(*launcher.initial_prompts.lock().unwrap(), vec![None]);
    assert_eq!(
        *launcher.first_run_prompts.lock().unwrap(),
        vec![vec![code_mode]]
    );
    assert!(launcher.startup_gates.lock().unwrap().is_empty());
    assert_eq!(
        *launcher.launch_prompt_watches.lock().unwrap(),
        vec![(
            session_id.to_string(),
            LaunchPromptWatch::StartWaitWithin(super::START_WAIT_RAISE_WINDOW)
        )]
    );
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
    assert!(held.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: None,
            ..
        }
    )));
    assert_eq!(
        held.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &held.recovery
    else {
        panic!("a brief the Host holds must never be sent again, got {held:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_code_mode")
    );
    assert!(
        error_detail.as_deref().is_some_and(|detail| detail
            .contains("Dure holds the prompt and types it once the question is answered")),
        "{error_detail:?}"
    );
}

/// Behind Claude's own sign-in, which it shows before it reads anything on an
/// account never signed in, a typed brief is held the same way: the receipt
/// names the sign-in, and Claude never read the brief, so Dure types it later.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_leaves_its_brief_with_the_host_behind_a_sign_in() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(Some(
        hmux_client::AgentStartupGate::Login,
    )));
    let prompt_deliverer = HoldingPromptDeliverer::default();
    let held = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )),
    )
    .await
    .unwrap();

    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &held.recovery
    else {
        panic!("a brief the Host holds must never be sent again, got {held:?}");
    };
    // The code of a turn that failed at sign-in asks for the prompt again.
    assert_eq!(error_code.as_deref(), Some("agent_spawn_prompt_held"));
    assert!(
        error_detail.as_deref().is_some_and(|detail| {
            detail.contains("Claude Code is asking for a sign-in")
                && detail.contains("Dure holds the prompt and types it once someone signs in")
                && !detail.contains("first turn")
        }),
        "{error_detail:?}"
    );
    assert!(!terminal_prompt_taken(&held, None));
    assert!(
        terminal_prompt_taken(&held, held.plan.request.prompt_digest.as_ref()),
        "typed after the sign-in, it is the conversation's first prompt"
    );
}

/// A launch that names the Code Mode question, held while the Host shows no
/// wait for it within the watch (a long setup command, say), keeps the plain
/// hold: still never sent again, and naming no question it did not see.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_held_brief_names_no_question_the_host_did_not_show() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_deliverer = HoldingPromptDeliverer::default();
    let observer = FixturePromptActivityObserver::observed();
    let mut execution = execution_with_prompt_target(
        &launcher,
        &prompt_deliverer,
        &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
        &observer,
        dure_app::AgentProviderPromptTargetV1::ProviderEvent,
    );
    let AgentSpawnLaunchExecution::NativeCli {
        first_run_prompts, ..
    } = &mut execution.launch
    else {
        unreachable!("a native launch");
    };
    *first_run_prompts = vec![ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap()];
    let held = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution),
    )
    .await
    .unwrap();

    assert_eq!(launcher.launch_prompt_watches.lock().unwrap().len(), 1);
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &held.recovery
    else {
        panic!("a held brief must never be sent again, got {held:?}");
    };
    assert_eq!(error_code.as_deref(), Some("agent_spawn_prompt_held"));
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Dure holds the prompt")),
        "{error_detail:?}"
    );
}

/// A brief the Host holds while no gate the Hub knows of stops the agent,
/// such as a dialog open in its terminal, is never sent again either.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_brief_the_host_holds_without_a_known_gate_is_never_sent_again() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::default();
    let prompt_deliverer = HoldingPromptDeliverer::default();
    let held = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        held.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &held.recovery
    else {
        panic!("a held brief must never be sent again, got {held:?}");
    };
    assert_eq!(error_code.as_deref(), Some("agent_spawn_prompt_held"));
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Dure holds the prompt")),
        "{error_detail:?}"
    );
    assert_eq!(launcher.launch_prompt_watches.lock().unwrap().len(), 1);
}

/// A trusted folder has no gate before launch, so the brief is typed once
/// Claude reports it ready. Whether the login holds shows only once Claude
/// runs the brief: a turn that got past sign-in, or a Host that shows nothing
/// in time, keeps the delivery's own claim.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_spawn_into_a_trusted_folder_claims_the_prompt_unless_sign_in_fails() {
    for launcher in [
        RecordingLauncher::showing(LaunchPromptObservation::TakenUp),
        RecordingLauncher::default(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let planned = planned_native_claude_prompt_spawn(&store).await;
        let body = apply_body(&planned, "private prompt");
        let prompt_deliverer = FixturePromptDeliverer {
            calls: Arc::new(AtomicUsize::new(0)),
            uncertain: false,
        };

        let succeeded = apply(
            &store,
            authorize(&store, "dure-local", &body).await.unwrap(),
            &body,
            Some(execution_with_prompt_target(
                &launcher,
                &prompt_deliverer,
                &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
                &FixturePromptActivityObserver::observed(),
                dure_app::AgentProviderPromptTargetV1::ProviderEvent,
            )),
        )
        .await
        .unwrap();

        assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
        assert!(launcher.startup_gates.lock().unwrap().is_empty());
        let (session_id, _) = native_launch(&succeeded.plan).unwrap();
        assert_eq!(
            *launcher.launch_prompt_watches.lock().unwrap(),
            vec![(
                session_id.to_string(),
                LaunchPromptWatch::TurnStartUnrefusedFor(CLAUDE_SIGN_IN_REFUSAL_WINDOW)
            )]
        );
        assert_eq!(*launcher.initial_prompts.lock().unwrap(), vec![None]);
        assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
        assert!(succeeded.completed.iter().any(|stage| matches!(
            stage.evidence,
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                initial_prompt_accepted: false,
                startup_gate: None,
                ..
            }
        )));
    }
}

/// Claude runs its session-start hook, which opens the Session's durable
/// inbox, before the Hub types its brief and watches the first turn (up to
/// 8 s). The inbox opens only for a Session an Agent binds, so a
/// binding recorded after the watch left every such Run without an inbox and
/// `dure send --track` refused it (f-XHEFD).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_spawn_binds_its_agent_before_watching_the_launch_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = EnrollmentProbeLauncher {
        launcher: RecordingLauncher::showing(LaunchPromptObservation::TakenUp),
        store: store.clone(),
        bound_during_watch: Mutex::new(Vec::new()),
    };
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(*launcher.bound_during_watch.lock().unwrap(), vec![true]);
}

/// Claude's first act can be a question to the person, seconds after its
/// brief. That is no missing sign-in: the agent is at work on the brief.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_spawn_that_asks_the_person_first_claims_the_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(None));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };
    let applied = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )),
    )
    .await
    .unwrap();

    assert_eq!(applied.state, AgentSpawnJournalStateV1::Succeeded);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
}

/// Claude Code with a missing or expired login submits its brief, then ends
/// that turn at sign-in ("Not logged in",
/// "Login reached its time limit") and sits idle (#568; reproduced on Claude
/// Code 2.1.325). Its hook reports the failure to the Host as
/// `input_required`. The Run must not end `succeeded` for an agent that did
/// nothing, and the Hub must not type the brief again into a session that
/// cannot run it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_spawn_whose_first_turn_failed_at_sign_in_does_not_claim_the_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_native_claude_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(Some(
        hmux_client::AgentStartupGate::Login,
    )));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };
    let prompt_activity_observer = FixturePromptActivityObserver::observed();
    let execution = || {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &TRUSTED_CLAUDE_WORKSPACE_PREPARER,
            &prompt_activity_observer,
            dure_app::AgentProviderPromptTargetV1::ProviderEvent,
        )
    };

    let applied = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution()),
    )
    .await
    .unwrap();

    let (session_id, _) = native_launch(&applied.plan).unwrap();
    assert_eq!(
        *launcher.launch_prompt_watches.lock().unwrap(),
        vec![(
            session_id.to_string(),
            LaunchPromptWatch::TurnStartUnrefusedFor(CLAUDE_SIGN_IN_REFUSAL_WINDOW)
        )]
    );
    // Claude's hook already told the Host; the Hub adds no second report.
    assert!(launcher.startup_gates.lock().unwrap().is_empty());
    assert_eq!(*launcher.initial_prompts.lock().unwrap(), vec![None]);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
    assert!(applied.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: None,
            ..
        }
    )));
    assert_eq!(
        applied.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &applied.recovery
    else {
        panic!("a brief Claude failed at sign-in must never be replayed, got {applied:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_login")
    );
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.starts_with("Claude Code")
                && detail.contains("/login")
                && detail.contains("send the prompt again")),
        "the failure must say what the person has to do, got {error_detail:?}"
    );
    assert!(
        !serde_json::to_string(&applied)
            .unwrap()
            .contains("private prompt")
    );

    // A retry sees the same receipt: Claude is neither relaunched nor typed into.
    let mut retry = apply_body(&planned, "private prompt");
    retry.expected_last_sequence = applied.last_sequence;
    let replayed = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution()),
    )
    .await
    .unwrap();
    assert_eq!(replayed, applied);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
}

/// Codex shows its sign-in screen and starts no session when the selected
/// account's login is missing or expired (#388; reproduced on Codex 0.166.0
/// with an expired refresh token, which leaves the login on disk). Its native
/// driver reports that screen to the Host as `input_required` before any
/// turn. A Run whose brief rode the launch command must not end `succeeded`
/// while Codex has read nothing.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn codex_spawn_stopped_at_the_sign_in_screen_does_not_claim_the_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(Some(
        hmux_client::AgentStartupGate::Login,
    )));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };
    let prompt_activity_observer = FixturePromptActivityObserver::observed();
    let execution = || {
        execution_with_prompt_target(
            &launcher,
            &prompt_deliverer,
            &FIXTURE_PROVIDER_STATE_PREPARER,
            &prompt_activity_observer,
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )
    };

    let applied = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution()),
    )
    .await
    .unwrap();

    let (session_id, _) = native_launch(&applied.plan).unwrap();
    assert_eq!(
        *launcher.launch_prompt_watches.lock().unwrap(),
        vec![(session_id.to_string(), LaunchPromptWatch::TurnStart)]
    );
    // The driver already told the Host; the Hub adds no second report.
    assert!(launcher.startup_gates.lock().unwrap().is_empty());
    assert_eq!(
        *launcher.initial_prompts.lock().unwrap(),
        vec![Some("private prompt".to_string())]
    );
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
    assert!(applied.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: Some(AgentSpawnStartupGateV1 {
                kind: AgentSpawnStartupGateKindV1::Login,
                launch_prompt_carried: true,
            }),
            ..
        }
    )));
    assert_eq!(
        applied.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &applied.recovery
    else {
        panic!("a prompt queued behind the sign-in screen must never be replayed, got {applied:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_login")
    );
    assert!(
        error_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("sign")),
        "the failure must say what the person has to do, got {error_detail:?}"
    );
    assert!(
        !serde_json::to_string(&applied)
            .unwrap()
            .contains("private prompt")
    );

    // A retry sees the same receipt: Codex is neither relaunched nor typed into.
    let mut retry = apply_body(&planned, "private prompt");
    retry.expected_last_sequence = applied.last_sequence;
    let replayed = apply(
        &store,
        authorize(&store, "dure-local", &retry).await.unwrap(),
        &retry,
        Some(execution()),
    )
    .await
    .unwrap();
    assert_eq!(replayed, applied);
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
}

/// Codex asks about hooks that are new or changed before it reads the prompt
/// its launch command carried (#2613). The Run says so by the delivery's error
/// code alone: the launch stage keeps the shape released readers know.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn codex_spawn_stopped_at_its_question_about_hooks_neither_claims_nor_retypes_the_prompt() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(None));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };
    let observer = FixturePromptActivityObserver::observed();
    let mut expected_last_sequence = None;
    let mut applied = None;
    // The second time is a retry of the same Run.
    for _ in 0..2 {
        let mut body = apply_body(&planned, "private prompt");
        body.expected_last_sequence = expected_last_sequence.unwrap_or(body.expected_last_sequence);
        let receipt = apply(
            &store,
            authorize(&store, "dure-local", &body).await.unwrap(),
            &body,
            Some(execution_with_prompt_target(
                &launcher,
                &prompt_deliverer,
                &FIXTURE_PROVIDER_STATE_PREPARER,
                &observer,
                dure_app::AgentProviderPromptTargetV1::LaunchArgument,
            )),
        )
        .await
        .unwrap();
        assert!(applied.is_none() || applied.as_ref() == Some(&receipt));
        expected_last_sequence = Some(receipt.last_sequence);
        applied = Some(receipt);
    }
    let applied = applied.unwrap();
    assert_eq!(launcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
    assert!(applied.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: None,
            ..
        }
    )));
    assert_eq!(
        applied.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
        error_code,
        error_detail,
        ..
    } = &applied.recovery
    else {
        panic!("a prompt behind the question must never be replayed, got {applied:?}");
    };
    assert_eq!(
        error_code.as_deref(),
        Some("agent_spawn_prompt_behind_hook_review")
    );
    let detail = error_detail.as_deref().unwrap();
    assert!(
        detail.contains("hooks") && detail.contains("must not be sent again"),
        "{detail}"
    );
}

/// A Codex that starts its first turn took the brief up. A Host that shows
/// neither a turn nor the sign-in screen in time proves nothing either way,
/// so the receipt keeps the launch's own claim rather than inventing a gate.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn codex_spawn_claims_the_launch_prompt_unless_the_host_shows_the_sign_in_screen() {
    for launcher in [
        RecordingLauncher::showing(LaunchPromptObservation::TakenUp),
        RecordingLauncher::default(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let planned = planned_prompt_spawn(&store).await;
        let body = apply_body(&planned, "private prompt");
        let prompt_deliverer = FixturePromptDeliverer {
            calls: Arc::new(AtomicUsize::new(0)),
            uncertain: false,
        };

        let succeeded = apply(
            &store,
            authorize(&store, "dure-local", &body).await.unwrap(),
            &body,
            Some(execution_with_prompt_target(
                &launcher,
                &prompt_deliverer,
                &FIXTURE_PROVIDER_STATE_PREPARER,
                &FixturePromptActivityObserver::observed(),
                dure_app::AgentProviderPromptTargetV1::LaunchArgument,
            )),
        )
        .await
        .unwrap();

        assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
        assert_eq!(launcher.launch_prompt_watches.lock().unwrap().len(), 1);
        assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 0);
        assert!(succeeded.completed.iter().any(|stage| matches!(
            stage.evidence,
            AgentSpawnStageEvidenceV1::RuntimeLaunch {
                initial_prompt_accepted: true,
                startup_gate: None,
                ..
            }
        )));
    }
}

/// A prompt that could not ride the launch is typed and confirmed through the
/// prompt-activity path; the launch has no carried prompt to watch for.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn codex_spawn_without_a_carried_prompt_does_not_wait_on_the_host() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let planned = planned_prompt_spawn(&store).await;
    let body = apply_body(&planned, "private prompt");
    let launcher = RecordingLauncher::showing(LaunchPromptObservation::InputRequired(Some(
        hmux_client::AgentStartupGate::Login,
    )));
    let prompt_deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };

    let succeeded = apply(
        &store,
        authorize(&store, "dure-local", &body).await.unwrap(),
        &body,
        Some(execution(
            &launcher,
            &prompt_deliverer,
            &FixturePromptActivityObserver::observed(),
        )),
    )
    .await
    .unwrap();

    assert_eq!(succeeded.state, AgentSpawnJournalStateV1::Succeeded);
    assert!(launcher.launch_prompt_watches.lock().unwrap().is_empty());
    assert_eq!(prompt_deliverer.calls.load(Ordering::SeqCst), 1);
}

/// Behind a recorded first-run gate a prompt the launch carried is never
/// typed. One the Host holds for the provider's own start report is sent at
/// once. One the Host would admit on the agent's process alone could reach
/// the question, so it waits until the gate reads answered.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn a_gated_prompt_is_sent_only_where_the_host_holds_it_or_the_gate_is_answered() {
    let gate = |launch_prompt_carried| AgentSpawnStartupGateV1 {
        kind: AgentSpawnStartupGateKindV1::WorkspaceTrust,
        launch_prompt_carried,
    };
    assert_eq!(
        prompt_stopped_at_gate(&gate(true), true, true),
        Some(GatedPrompt::Carried)
    );
    assert_eq!(prompt_stopped_at_gate(&gate(false), true, false), None);
    assert_eq!(
        prompt_stopped_at_gate(&gate(false), false, false),
        Some(GatedPrompt::NotWritten)
    );
    assert_eq!(prompt_stopped_at_gate(&gate(false), false, true), None);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn each_provider_names_its_own_folder_trust_question() {
    for (provider, lead) in [
        (
            "antigravity",
            "Antigravity is asking whether to trust this folder",
        ),
        (
            "claude",
            "Claude Code is asking whether to trust this folder",
        ),
        ("codex", "Codex is asking whether to trust this folder"),
    ] {
        for (prompt, sent_again) in [
            (GatedPrompt::Carried, false),
            (GatedPrompt::Held, false),
            (GatedPrompt::Taken, false),
            (GatedPrompt::NotWritten, true),
        ] {
            let (code, detail) = startup_gate_prompt_failure(
                provider,
                &AgentSpawnStartupGateV1 {
                    kind: AgentSpawnStartupGateKindV1::WorkspaceTrust,
                    launch_prompt_carried: prompt == GatedPrompt::Carried,
                },
                prompt,
            );
            assert_eq!(code, "agent_spawn_prompt_behind_workspace_trust");
            assert!(detail.starts_with(lead), "{provider}: {detail}");
            assert_eq!(
                !detail.contains("must not be sent again"),
                sent_again,
                "{provider}: {detail}"
            );
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn spawn_preparation_preserves_the_windows_account_refusal() {
    use crate::provider_credential_profile::{
        ProviderCredentialLaunchFailureV1, ProviderCredentialProfileErrorV1,
    };

    let check = crate::runtime_login_failures::WINDOWS_ACCOUNT_REFUSAL;
    let failure = ProviderCredentialLaunchFailureV1 {
        error: ProviderCredentialProfileErrorV1::Unavailable,
        detail: Some(format!(
            "codex account work could not be prepared for launch: {check}"
        )),
    };
    assert_eq!(failure.spawn_preparation_error(), check);
    let refused = crate::BackendDispatchError::from(failure);
    assert_eq!(refused.code, "provider_credential_profile_unavailable");
    assert_eq!(refused.message, check);
    assert_eq!(refused.details, None);
}

/// A spawn refused because an account's login is readable by others says so,
/// instead of a bare "unavailable"; other failures keep their code.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn a_refused_account_login_names_its_check() {
    use crate::provider_credential_profile::{
        ProviderCredentialLaunchFailureV1, ProviderCredentialProfileErrorV1,
    };
    let exposed = ProviderCredentialLaunchFailureV1 {
        error: ProviderCredentialProfileErrorV1::Unavailable,
        detail: Some("provider_account_login_exposed: This account's sign-in can be read by other users of this computer.".into()),
    };
    let error = exposed.spawn_preparation_error();
    assert!(
        error.starts_with("provider_account_login_exposed: "),
        "{error}"
    );
    assert_eq!(
        crate::BackendDispatchError::from(error).code,
        "provider_account_login_exposed"
    );
    // As the backend reports it, with the account in front of the check.
    let unwritable = "credential_overlay_unwritable: write the new file: No space left on device";
    let unwritable_account = ProviderCredentialLaunchFailureV1 {
        error: ProviderCredentialProfileErrorV1::Unavailable,
        detail: Some(format!(
            "codex account codex-work could not be prepared for launch: {unwritable}"
        )),
    };
    assert_eq!(unwritable_account.spawn_preparation_error(), unwritable);
    let other = ProviderCredentialLaunchFailureV1 {
        error: ProviderCredentialProfileErrorV1::Unavailable,
        detail: Some(
            "credential_directory_untrusted: profile changed while it was prepared".into(),
        ),
    };
    assert_eq!(
        other.spawn_preparation_error(),
        "provider_credential_profile_unavailable"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_late_first_setup_is_named_only_by_prompt_delivery() {
    launch_at_first_setup(true).await;
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn first_setup_without_a_task_leaves_the_question_to_antigravity() {
    launch_at_first_setup(false).await;
}

async fn launch_at_first_setup(task: bool) {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap(),
    );
    let profiles = ProviderCredentialProfileRegistry::with_platform_home(
        root.path().join("dure"),
        Some(root.path().into()),
        store.clone(),
    );
    let cache = root.path().join(".gemini/antigravity-cli/cache");
    std::fs::create_dir_all(&cache).unwrap();
    let file = cache.join("onboarding.json");
    std::fs::write(&file, "{").unwrap();
    register_project(&store).await;
    let providers =
        crate::provider_extension::test_launcher_provider_registry("antigravity", "/bin/sh");
    let mut request = request();
    request.provider_id = ProviderIdV1::new("antigravity").unwrap();
    request.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
    if !task {
        request.prompt_digest = None;
    }
    let planned = agent_spawn_api::preview(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        request,
        1,
    )
    .await
    .unwrap();
    let mut body = apply_body(&planned, "private prompt");
    if !task {
        body.prompt = None;
    }
    let launcher = RecordingLauncher::default();
    let deliverer = FixturePromptDeliverer {
        calls: Arc::new(AtomicUsize::new(0)),
        uncertain: false,
    };
    std::fs::write(&file, r#"{"onboardingComplete":false}"#).unwrap();
    let applied = apply(
        &store,
        planned,
        &body,
        Some(execution_with_prompt_target(
            &launcher,
            &deliverer,
            &profiles,
            &FixturePromptActivityObserver::observed(),
            dure_app::AgentProviderPromptTargetV1::LaunchArgument,
        )),
    )
    .await
    .unwrap();
    if task {
        assert!(
            matches!(
                &applied.recovery,
                AgentSpawnRecoveryDirectiveV1::DoNotReplayPrompt {
                    error_code: Some(code), ..
                } if code == "antigravity_first_setup_open"
            ),
            "{:?}",
            applied.recovery
        );
    } else {
        assert_eq!(applied.state, AgentSpawnJournalStateV1::Succeeded);
    }
    assert!(applied.completed.iter().any(|stage| matches!(
        &stage.evidence,
        AgentSpawnStageEvidenceV1::RuntimeLaunch {
            initial_prompt_accepted: false,
            startup_gate: None,
            ..
        }
    )));
    assert!(launcher.startup_gates.lock().unwrap().is_empty());
    assert_eq!(deliverer.calls.load(Ordering::SeqCst), 0);
}
