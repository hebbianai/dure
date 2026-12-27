use std::os::unix::fs::PermissionsExt as _;

use super::*;
use dure_app::{
    AgentIdV1, AgentRecordV1, ProjectIdV1, ProjectRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use tempfile::TempDir;

use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use crate::claude_sdk_host_supervisor::ClaudeSdkHostSupervisorConfiguration;
use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntime,
    StructuredProviderRuntimeErrorKindV1,
};

/// A Claude manager over one Agent in its own workspace, with no account
/// registered.
struct Fixture {
    root: TempDir,
    _runtime_state: TempDir,
    store: Arc<SqliteDomainStore>,
    conversation_service: Arc<AgentConversationService<SqliteDomainStore>>,
    manager: ClaudeStructuredRuntimeManager<SqliteDomainStore>,
    agent_id: AgentIdV1,
}

async fn fixture() -> Fixture {
    let root = TempDir::new().unwrap();
    let runtime_state = TempDir::new_in("/tmp").unwrap();
    let workspace = root.path().join("workspace");
    let discovery_root = root.path().join("discovery");
    let host_state_root = root.path().join("host-state");
    let host_runtime_root = root.path().join("host-runtime");
    for directory in [
        &workspace,
        &discovery_root,
        &host_state_root,
        &host_runtime_root,
    ] {
        fs::create_dir(directory).unwrap();
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let workspace = workspace.canonicalize().unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let project_id = ProjectIdV1::new("project-credential-detail").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-credential-detail").unwrap();
    let agent_id = AgentIdV1::new("agent-credential-detail").unwrap();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: workspace.to_string_lossy().into_owned(),
            display_name: "Credential detail".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: workspace.to_string_lossy().into_owned(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: ProviderIdV1::new(CLAUDE_PROVIDER_ID).unwrap(),
            display_name: "Claude".into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();

    let executable = std::env::current_exe().unwrap();
    let conversation_service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let host = Arc::new(
        ClaudeConversationHost::new(
            ClaudeSdkHostSupervisorConfiguration::new(
                &executable,
                &executable,
                &host_state_root,
                &host_runtime_root,
                "host-credential-detail",
                Vec::new(),
            )
            .unwrap(),
            "client-credential-detail",
            Arc::clone(&conversation_service),
            Arc::new(AgentConversationRuntimeRegistry::default()),
        )
        .unwrap(),
    );
    let manager = ClaudeStructuredRuntimeManager::new(
        ClaudeStructuredRuntimeConfiguration {
            backend_generation: "backend-credential-detail".into(),
            hmux_runtime: executable.clone(),
            discovery_root,
            relay_executable: executable,
            address_root: runtime_state.path().to_path_buf(),
            state_root: runtime_state.path().to_path_buf(),
            environment: BTreeMap::new(),
        },
        Arc::new(ProviderCredentialProfileRegistry::new(
            root.path().to_path_buf(),
            Arc::clone(&store),
        )),
        Arc::clone(&conversation_service),
        host,
        Arc::clone(&store),
    );
    Fixture {
        root,
        _runtime_state: runtime_state,
        store,
        conversation_service,
        manager,
        agent_id,
    }
}

fn open_request(
    agent_id: &AgentIdV1,
    execution_profile: AgentExecutionProfileV1,
) -> StructuredProviderOpenRequestV1 {
    StructuredProviderOpenRequestV1 {
        agent_id: agent_id.clone(),
        execution_profile,
        provider_conversation_ref: None,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
    }
}

fn unregistered() -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::CredentialReference {
        reference_id: "acc-unregistered".into(),
        credential_generation: Some("credential-v1-unregistered".into()),
    }
}

/// The project of a cloud start can change while the start waits for the
/// person's answer, and the app that asks can quit.
#[tokio::test]
async fn a_cloud_start_checks_its_project_again_before_its_conversation() {
    let fixture = fixture().await;
    let home = fixture.root.path();
    let folder = home.canonicalize().unwrap().join("workspace");
    let agent = fixture.store.agent(&fixture.agent_id).await.unwrap();
    let agent = agent.unwrap();
    // An account that is gone is named as that, not as a folder to trust.
    let gone = fixture
        .manager
        .ready_for_cloud(&agent, &unregistered())
        .await;
    assert_ne!(gone.unwrap_err().code, "cloud_claude_trust");
    let mut codes = Vec::new();
    for trusted in [false, true] {
        let record = serde_json::json!({"projects": {
            (folder.to_str().unwrap()): {"hasTrustDialogAccepted": trusted}
        }});
        fs::write(home.join(".claude.json"), record.to_string()).unwrap();
        let ready = fixture
            .manager
            .ready_for_cloud(&agent, &AgentExecutionProfileV1::ProviderDefault)
            .await;
        codes.push(ready.unwrap_err().code);
    }
    // Trusted, the folder is still no checkout that GitHub has.
    assert_eq!(codes, ["cloud_claude_trust", "cloud_claude_checkout"]);
}

/// The Agent's conversation, made as its first open makes it.
async fn conversation(
    fixture: &Fixture,
    execution_profile: &AgentExecutionProfileV1,
) -> AgentInteractionBindingV1 {
    let agent = fixture
        .store
        .agent(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    let request = ClaudeStructuredOpenRequestV1 {
        agent_id: fixture.agent_id.clone(),
        execution_profile: execution_profile.clone(),
        provider_conversation_ref: None,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
    };
    let binding = open::initial_binding(&agent, &request, "backend-credential-detail").unwrap();
    fixture.conversation_service.create(&binding).await.unwrap()
}

/// A Run whose account cannot be prepared stops at structured launch. The
/// failure reaching the spawn journal names the account and what was missing,
/// not only `claude_conversation_credential_unavailable`.
#[tokio::test]
async fn an_unavailable_account_reaches_the_spawn_boundary_with_what_was_missing() {
    let fixture = fixture().await;
    let root = &fixture.root;
    let error = StructuredProviderRuntime::open(
        &fixture.manager,
        open_request(&fixture.agent_id, unregistered()),
    )
    .await
    .unwrap_err();

    assert_eq!(
        error.kind,
        StructuredProviderRuntimeErrorKindV1::CredentialUnavailable
    );
    assert_eq!(error.code, "claude_conversation_credential_unavailable");
    let detail = error.detail.expect("the refusal says what was missing");
    assert!(
        detail.contains("claude account acc-unregistered is not registered on this backend"),
        "{detail}"
    );
    assert!(!detail.contains(root.path().to_str().unwrap()), "{detail}");
}

/// A start on a forgotten account that made its conversation, then stopped
/// before it committed, is a new Agent's start when retried: it takes only a
/// registered account (#3202).
#[tokio::test]
async fn a_retried_start_on_a_forgotten_account_takes_only_a_registered_one() {
    let fixture = fixture().await;
    let accounts = fixture.root.path().join("accounts");
    for directory in [&accounts, &accounts.join("claude-forgotten")] {
        fs::create_dir(directory).unwrap();
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let claude = ProviderIdV1::new(CLAUDE_PROVIDER_ID).unwrap();
    let profile = fixture
        .manager
        .credential_profiles
        .register(
            crate::provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: CLAUDE_PROVIDER_ID.into(),
                reference_id: "acc-forgotten".into(),
                profile_directory_name: "claude-forgotten".into(),
            },
        )
        .await
        .unwrap();
    assert!(
        fixture
            .store
            .forget_provider_credential_profile_reference(&claude, "acc-forgotten")
            .await
            .unwrap()
    );
    let login = AgentExecutionProfileV1::CredentialReference {
        reference_id: profile.reference_id,
        credential_generation: Some(profile.credential_generation),
    };
    conversation(&fixture, &login).await;

    let error =
        StructuredProviderRuntime::open(&fixture.manager, open_request(&fixture.agent_id, login))
            .await
            .unwrap_err();

    assert_eq!(
        error.kind,
        StructuredProviderRuntimeErrorKindV1::CredentialUnavailable
    );
    let detail = error.detail.expect("the refusal names the account");
    assert!(
        detail.contains("claude account acc-forgotten is not registered on this backend"),
        "{detail}"
    );
}

/// Reattaching a Chat whose account is gone names the account, not only
/// `claude_conversation_credential_unavailable` (#3202).
#[tokio::test]
async fn reattaching_names_the_account_it_cannot_find() {
    let fixture = fixture().await;
    let binding = conversation(&fixture, &unregistered()).await;
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: fixture.agent_id.clone(),
        provider_id: ProviderIdV1::new(CLAUDE_PROVIDER_ID).unwrap(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: unregistered(),
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 40,
    };

    let error = StructuredProviderRuntime::attach_existing(&fixture.manager, &selection, &binding)
        .await
        .unwrap_err();

    assert_eq!(
        error.kind,
        StructuredProviderRuntimeErrorKindV1::CredentialUnavailable
    );
    let detail = error.detail.expect("the refusal names the account");
    assert!(
        detail
            .starts_with("provider_credential_profile_forgotten: claude account acc-unregistered"),
        "{detail}"
    );
}
