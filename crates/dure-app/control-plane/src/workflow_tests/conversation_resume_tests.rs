//! A new Agent on an exact provider conversation the backend no longer holds an
//! Agent for (`dure runs resume --conversation`). The Run creation is the
//! existing spawn path; these tests pin that the conversation reaches the
//! provider's resume launch and the Hmux create as its single writer, and that
//! a conversation another session holds is refused without touching it.

use super::*;
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE;

const CONVERSATION: &str = "019a4c2e-7d3b-7f00-9c11-conversation";
const PROJECT_ID: &str = "conversation-resume-project";

fn authority(state: &ServiceState) -> BackendRequestAuthority {
    BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    }
}

/// The exact body `dure runs resume --conversation` previews
/// (`scripts/dure-runs-command.test.mjs` pins the same body).
fn resume_request(key: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "projectId": PROJECT_ID,
        "providerId": "codex",
        "executionProfile": { "kind": "provider_default" },
        "agentName": key,
        "interactionPreference": "native_cli",
        "providerConversationRef": CONVERSATION,
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    })
}

async fn register_resume_project(state: &ServiceState) -> TempDir {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        PROJECT_ID.into(),
        "Conversation resume fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    repository
}

/// Preview (or replay) the plan, then apply it at its current sequence.
async fn preview_and_apply(state: &ServiceState, key: &str) -> (Value, Value) {
    preview_and_apply_request(state, &resume_request(key)).await
}

async fn preview_and_apply_request(state: &ServiceState, request: &Value) -> (Value, Value) {
    let preview = preview_agent_spawn(state, &authority(state), request)
        .await
        .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let applied = apply_agent_spawn(
        state,
        &authority(state),
        agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
            operation_id: planned.operation_id.clone(),
            plan_token: planned.plan.plan_token.clone(),
            expected_last_sequence: planned.last_sequence,
            prompt: None,
        },
    )
    .await
    .unwrap();
    (preview, applied)
}

fn stage_error(receipt: &Value) -> Option<&str> {
    receipt["terminalCode"]
        .as_str()
        .or_else(|| receipt["recovery"]["error_code"].as_str())
}

#[tokio::test]
async fn spawn_resumes_an_exact_conversation_in_a_new_terminal_agent() {
    let (_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repository = register_resume_project(&state).await;

    let (preview, applied) = preview_and_apply(&state, "resume-exact").await;
    let plan = &preview["receipt"]["plan"];
    assert_eq!(plan["request"]["providerConversationRef"], CONVERSATION);
    assert_eq!(plan["launch"]["interactionProfile"], "native_cli");
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");

    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        launches[0].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    // The provider is started on that conversation, not a fresh one, and a
    // later rehost keeps the same exact conversation recipe.
    assert!(
        launches[0]
            .provider_arguments
            .iter()
            .any(|argument| argument == CONVERSATION),
        "{:?}",
        launches[0].provider_arguments
    );
    assert!(launches[0].provider_resume.is_some());

    let agent_id = AgentIdV1::new(plan["agentId"].as_str().unwrap()).unwrap();
    let binding = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        binding.binding.provider_conversation_id.as_deref(),
        Some(CONVERSATION)
    );
    let mut inspect = orchestration_backend_request(&state, "resume-inspect", "", Value::Null);
    inspect.operation = "agent_runtime.inspect".into();
    inspect.expected.required_capabilities = Vec::new();
    inspect.body = json!({ "schemaVersion": 1, "agentId": agent_id.as_str() });
    let inspected = dispatch(&state, &inspect).await.unwrap();
    assert_eq!(inspected["state"], "stable", "{inspected}");
    assert_eq!(
        inspected["receipt"]["providerConversationRef"],
        CONVERSATION
    );

    // The retry the CLI prints replays the same plan and receipt: one launch.
    assert_eq!(preview_and_apply(&state, "resume-exact").await.1, applied);
    assert_eq!(launcher.requests().len(), 1);
}

/// A conversation that started in a worktree resumes there. The CLI names the
/// worktree only by its folder (`--worktree`); the plan freezes that checkout,
/// and its printed Apply replays the same plan after work moved the checkout.
#[tokio::test]
async fn spawn_resumes_a_conversation_in_the_worktree_its_folder_names() {
    let (_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let repository = register_resume_project(&state).await;
    let project_root = repository.path().canonicalize().unwrap();
    let checkout =
        crate::workspace_git::tests::existing_checkout_tests::selected_checkout(&project_root)
            .await;
    let worktree_request = |key: &str, path: &Path| {
        let mut request = resume_request(key);
        request["worktree"] = json!({ "kind": "existing_checkout_path", "path": path });
        request
    };
    let request = worktree_request("resume-worktree", Path::new(&checkout.canonical_path));

    let (preview, applied) = preview_and_apply_request(&state, &request).await;
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let planned = &preview["receipt"]["plan"]["request"]["worktree"];
    assert_eq!(planned["kind"], "existing_checkout");
    assert_eq!(
        planned["instance"]["canonicalPath"],
        checkout.canonical_path
    );
    assert_eq!(planned["branch"], checkout.branch);
    assert_eq!(planned["base_commit_sha"], checkout.head);
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].working_directory, checkout.canonical_path);
    assert_eq!(
        launches[0].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );

    let checkout_root = Path::new(&checkout.canonical_path);
    crate::workspace_git::tests::branch_behind_head(checkout_root, "user/later-work").await;
    assert_eq!(preview_and_apply_request(&state, &request).await.1, applied);
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        preview_agent_spawn(
            &state,
            &authority(&state),
            &worktree_request("resume-worktree", &project_root)
        )
        .await
        .unwrap_err(),
        "agent_spawn_idempotency_conflict"
    );

    // Only a linked worktree's own root folder names a checkout.
    fs::create_dir(checkout_root.join("nested")).unwrap();
    for (path, code) in [
        (project_root.clone(), "worktree_not_linked"),
        (checkout_root.join("nested"), "worktree_path_not_exact"),
        (
            PathBuf::from("relative/worktree"),
            "agent_spawn_request_invalid",
        ),
    ] {
        assert_eq!(
            preview_agent_spawn(
                &state,
                &authority(&state),
                &worktree_request("resume-worktree-refused", &path)
            )
            .await
            .unwrap_err(),
            code,
            "{}",
            path.display()
        );
    }
    assert_eq!(launcher.requests().len(), 1);
}

/// Claude with a settings file that its launch can add to.
pub(super) fn claude_providers(home: &Path) -> Arc<dure_app::AgentProviderRegistry> {
    let settings = home.join("managed-claude-settings.json");
    fs::write(&settings, "{}").unwrap();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o600)).unwrap();
    Arc::new(provider_extension::test_integrated_provider_registry(
        "claude",
        home.join("codex-fixture").to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: settings.to_str().unwrap().into(),
        },
        None,
    ))
}

/// Claude's record of `conversation`, started in `folder`.
pub(super) fn record_claude_conversation(projects: &Path, conversation: &str, folder: &Path) {
    let folder = folder.to_str().unwrap();
    let project = projects.join(dure_provider_profile::transcript::claude_project_key(
        folder,
    ));
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join(format!("{conversation}.jsonl")),
        format!("{}\n", json!({ "type": "user", "cwd": folder })),
    )
    .unwrap();
}

/// A Claude account whose conversations a test writes as Claude does, and a
/// registered project with the subfolder `packages/app`.
struct ClaudeProject {
    _repository: TempDir,
    root: PathBuf,
    projects: PathBuf,
    profile: Value,
}

impl ClaudeProject {
    async fn new(home: &Path, state: &mut ServiceState) -> Self {
        let repository = register_resume_project(state).await;
        let root = repository.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("packages/app")).unwrap();
        state.agent_providers = claude_providers(home);
        let accounts = home.join("accounts");
        let account = accounts.join("claude-work");
        let shared = home.join(".claude/projects");
        for folder in [&account, &shared] {
            fs::create_dir_all(folder).unwrap();
        }
        for folder in [&accounts, &account] {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let projects = account.join("projects");
        std::os::unix::fs::symlink(shared.canonicalize().unwrap(), &projects).unwrap();
        let registered = state
            .credential_profiles
            .register(
                provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: "claude".into(),
                    reference_id: "work".into(),
                    profile_directory_name: "claude-work".into(),
                },
            )
            .await
            .unwrap();
        Self {
            _repository: repository,
            root,
            projects,
            profile: serde_json::to_value(AgentExecutionProfileV1::CredentialReference {
                reference_id: registered.reference_id,
                credential_generation: Some(registered.credential_generation),
            })
            .unwrap(),
        }
    }

    /// Forgets every conversation, and records one as started in `folder`.
    fn started_in(&self, folder: &Path) {
        for project in fs::read_dir(&self.projects).unwrap() {
            fs::remove_dir_all(project.unwrap().path()).unwrap();
        }
        record_claude_conversation(&self.projects, CONVERSATION, folder);
    }

    fn request(&self, key: &str) -> Value {
        let mut request = resume_request(key);
        request["providerId"] = json!("claude");
        request["executionProfile"] = self.profile.clone();
        request
    }

    /// How a client is told that this start is refused.
    async fn refusal(&self, state: &ServiceState, request: Value) -> (String, String) {
        let mut wire = orchestration_backend_request(state, "resume-refused", "", Value::Null);
        wire.operation = "agent_spawn.preview".into();
        wire.expected.required_capabilities = Vec::new();
        wire.body = request;
        let refused = dispatch(state, &wire).await.unwrap_err();
        assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
        (refused.code, refused.message)
    }
}

/// Claude keeps a conversation per working folder. The start finds that folder
/// in Claude's own record, while the Agent's workspace stays the checkout.
#[tokio::test]
async fn spawn_resumes_a_claude_conversation_in_the_subfolder_it_started_in() {
    let (root, mut state, launcher, _) = fixture(vec![
        LaunchOutcome::Succeed,
        LaunchOutcome::Succeed,
        LaunchOutcome::Succeed,
    ])
    .await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let started = project.root.join("packages/app");
    project.started_in(&started);
    let request = project.request("resume-subfolder");
    let (preview, applied) = preview_and_apply_request(&state, &request).await;
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let launched = |index: usize| PathBuf::from(&launcher.requests()[index].working_directory);
    assert_eq!(launched(0), started);
    let workspace = preview["receipt"]["plan"]["workspaceId"].as_str().unwrap();
    let workspace = state
        .store
        .workspace(&WorkspaceIdV1::new(workspace).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(Path::new(&workspace.root_path), project.root);
    // A replay starts nothing again, also once the folder is gone.
    fs::remove_dir(&started).unwrap();
    assert_eq!(preview_and_apply_request(&state, &request).await.1, applied);
    assert_eq!(launcher.requests().len(), 1);

    // A conversation of the project's root still starts there.
    project.started_in(&project.root);
    preview_and_apply_request(&state, &project.request("resume-root")).await;
    assert_eq!(launched(1), project.root);

    // So does one from a subfolder of the worktree the request names.
    let checkout =
        crate::workspace_git::tests::existing_checkout_tests::selected_checkout(&project.root)
            .await;
    let nested = Path::new(&checkout.canonical_path).join("packages/app");
    fs::create_dir_all(&nested).unwrap();
    project.started_in(&nested);
    let mut in_worktree = project.request("resume-worktree-subfolder");
    in_worktree["worktree"] =
        json!({ "kind": "existing_checkout_path", "path": checkout.canonical_path });
    preview_and_apply_request(&state, &in_worktree).await;
    assert_eq!(launched(2), nested);
    // Without --worktree it is no subfolder of the project.
    let (code, message) = project
        .refusal(&state, project.request("resume-other-worktree"))
        .await;
    assert_eq!(code, crate::conversation_folder::REFUSED);
    assert!(
        message.contains(&format!("add --worktree {} ", checkout.canonical_path)),
        "{message}"
    );
    assert_eq!(launcher.requests().len(), 3);
}

#[tokio::test]
async fn spawn_never_resumes_a_claude_conversation_outside_the_project() {
    let (root, mut state, launcher, _) = fixture(Vec::new()).await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let started = project.root.join("packages/app");
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere = elsewhere.path().canonicalize().unwrap();
    let refused = async |key: &str| {
        let (code, message) = project.refusal(&state, project.request(key)).await;
        assert_eq!(code, crate::conversation_folder::REFUSED, "{message}");
        assert!(message.chars().count() <= 512, "{message}");
        assert!(message.contains("nothing was started"), "{message}");
        message
    };

    assert!(refused("never-recorded").await.contains("--account"));
    project.started_in(&elsewhere);
    let outside = refused("outside").await;
    assert!(outside.contains(elsewhere.to_str().unwrap()), "{outside}");
    assert!(outside.contains("--project"), "{outside}");
    project.started_in(&started);
    fs::remove_dir(&started).unwrap();
    assert!(refused("missing").await.contains("restore that folder"));
    std::os::unix::fs::symlink(&elsewhere, &started).unwrap();
    assert!(refused("linked-outside").await.contains("which is outside"));
    fs::remove_file(&started).unwrap();
    std::os::unix::fs::symlink(&project.root, &started).unwrap();
    assert!(refused("linked-inside").await.contains("now a link"));

    // The folder can also go away between the preview and its Apply.
    fs::remove_file(&started).unwrap();
    fs::create_dir(&started).unwrap();
    let planned = preview_agent_spawn(&state, &authority(&state), &project.request("goes-away"))
        .await
        .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(planned["receipt"].clone()).unwrap();
    fs::remove_dir(&started).unwrap();
    let body = agent_spawn_apply::AgentSpawnApplyBody {
        schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: planned.operation_id.clone(),
        plan_token: planned.plan.plan_token.clone(),
        expected_last_sequence: planned.last_sequence,
        prompt: None,
    };
    let gone = apply_agent_spawn(&state, &authority(&state), body)
        .await
        .unwrap_err();
    assert_eq!(gone.code, crate::conversation_folder::REFUSED);
    assert!(
        gone.message.starts_with("This conversation"),
        "{}",
        gone.message
    );
    assert!(launcher.requests().is_empty());
}

/// A stopped Agent's next session finds the same folder, and one whose record
/// names no folder in its checkout keeps starting at the root.
#[tokio::test]
async fn a_restart_goes_on_in_the_subfolder_its_conversation_started_in() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let home = project.projects.parent().unwrap();
    let restart = async |provider: &str, conversation: Option<&str>| {
        crate::conversation_folder::for_restart(
            Some(home.to_path_buf()),
            &ProviderIdV1::new(provider).unwrap(),
            conversation,
            project.root.clone(),
        )
        .await
    };
    let started = project.root.join("packages/app");
    project.started_in(&started);
    assert_eq!(restart("claude", Some(CONVERSATION)).await, started);
    for (provider, conversation) in [
        ("codex", Some(CONVERSATION)),
        ("claude", Some("never-written")),
        ("claude", None),
    ] {
        assert_eq!(restart(provider, conversation).await, project.root);
    }
    project.started_in(root.path());
    assert_eq!(restart("claude", Some(CONVERSATION)).await, project.root);
}

#[tokio::test]
async fn spawn_refuses_a_held_conversation_and_the_same_apply_resumes_after_it_exits() {
    let (_root, state, launcher, _) = fixture(vec![
        LaunchOutcome::Reject(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE),
        LaunchOutcome::Succeed,
    ])
    .await;
    let _repository = register_resume_project(&state).await;

    let (preview, refused) = preview_and_apply(&state, "resume-held").await;
    // The CLI reads this exact retryable shape as a refusal.
    assert_eq!(refused["receipt"]["state"], "retry_required", "{refused}");
    assert_eq!(refused["receipt"]["recovery"]["stage"], "runtime_launch");
    assert_eq!(
        stage_error(&refused["receipt"]),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE),
        "{refused}"
    );
    let agent_id = AgentIdV1::new(preview["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap();
    assert!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .is_none(),
        "a refused resume must not publish a binding for the conversation"
    );

    // Once the holder exits, the same retry key continues the same plan.
    let (_, resumed) = preview_and_apply(&state, "resume-held").await;
    assert_eq!(resumed["receipt"]["state"], "succeeded", "{resumed}");
    assert_eq!(
        resumed["receipt"]["operationId"],
        preview["receipt"]["operationId"]
    );
    let launches = launcher.requests();
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[0].session_id, launches[1].session_id);
    assert!(
        launches
            .iter()
            .all(|launch| launch.provider_conversation_ref.as_deref() == Some(CONVERSATION))
    );
}

/// Real Hmux holds the conversation's single-writer reservation: a second
/// Agent is refused while the first runs, the first keeps running, and the
/// refused Apply resumes the conversation once the first has stopped.
#[tokio::test]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-conversation-resume"]
async fn conversation_resume_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let executable = root.path().join("resumable-provider");
    write_fixture_executable(
        &executable,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.arguments\"\nexec sleep 120\n",
    );
    let arguments = executable.with_extension("arguments");
    state.agent_providers = Arc::new(provider_extension::test_agent_provider_registry(
        executable.to_str().unwrap(),
    ));
    let _repository = register_resume_project(&state).await;
    let hmux = real_hmux::RealHmux::install(root, &mut state);
    let generation = |launch: &WorkflowSessionLaunchRequestV1| {
        let session = hmux_client::LocalSessionCatalog::new(&hmux.discovery)
            .find(&hmux_client::SessionSelector::new(
                &launch.session_id,
                Some(launch.workspace_id.clone()),
            ))
            .unwrap();
        (
            WorkflowSessionGenerationV1 {
                session_id: session.session_id.clone(),
                workspace_id: session.workspace_id.clone(),
                provider_id: ProviderIdV1::new(&session.provider_id).unwrap(),
                runner_principal: session.runner_principal.clone(),
                runner_instance: session.runner_instance.clone(),
                channel_epoch: session.channel_epoch.clone(),
                host_instance_id: session.host_instance_id.clone(),
                terminal_epoch: session.terminal_epoch.clone(),
            },
            session,
        )
    };

    let (_, holder) = preview_and_apply(&state, "resume-holder").await;
    assert_eq!(holder["receipt"]["state"], "succeeded", "{holder}");
    let (holder_generation, holder_session) = generation(&hmux.requests()[0]);
    // A created session's provider process is live before its script runs, so
    // contend only once the holder's provider has really started.
    started_providers(&arguments, 1).await;

    let (contender_preview, refused) = preview_and_apply(&state, "resume-contender").await;
    assert_eq!(
        stage_error(&refused["receipt"]),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE),
        "{refused}"
    );
    for process in [
        &holder_session.host_process,
        &holder_session.provider_process,
    ] {
        assert_eq!(
            hmux_client::probe_local_process_generation(process).unwrap(),
            hmux_client::LocalProcessGenerationStatus::Live,
            "a refused resume must leave the holder running"
        );
    }

    hmux.stop(&holder_generation);
    real_hmux::RealHmux::assert_exited(&holder_session).await;
    let (_, resumed) = preview_and_apply(&state, "resume-contender").await;
    assert_eq!(resumed["receipt"]["state"], "succeeded", "{resumed}");
    assert_eq!(
        resumed["receipt"]["operationId"],
        contender_preview["receipt"]["operationId"]
    );
    let launches = hmux.requests();
    let (contender_generation, contender_session) = generation(launches.last().unwrap());
    // Both started providers were handed the exact conversation to resume.
    let started = started_providers(&arguments, 2).await;
    assert!(
        started.lines().all(|line| line.contains(CONVERSATION)),
        "{started}"
    );
    hmux.stop(&contender_generation);
    real_hmux::RealHmux::assert_exited(&contender_session).await;
}

/// Wait until `count` fixture providers have recorded their arguments.
async fn started_providers(arguments: &Path, count: usize) -> String {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let started = fs::read_to_string(arguments).unwrap_or_default();
            if started.lines().count() >= count {
                return started;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("provider {count} must actually start"))
}
