//! A new Agent on an exact provider conversation the backend no longer holds an
//! Agent for (`dure runs resume --conversation`). The Run creation is the
//! existing spawn path; these tests pin that the conversation reaches the
//! provider's resume launch and the Hmux create as its single writer, and that
//! a conversation another session holds is refused without touching it.

#[cfg(unix)]
mod claude_wake;
mod conversation_fork;

use super::project_move_tests::link_directory;
use super::*;
use dure_app::AgentQueuedTurnStore;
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
        dunce::canonicalize(repository.path())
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
    let project_root = dunce::canonicalize(repository.path()).unwrap();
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
        .unwrap_err()
        .code,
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
            .unwrap_err()
            .code,
            code,
            "{}",
            path.display()
        );
    }
    assert_eq!(launcher.requests().len(), 1);
}

/// Claude's record of `conversation`, started in `folder`.
pub(super) fn record_claude_conversation(projects: &Path, conversation: &str, folder: &Path) {
    let folder = folder.to_str().unwrap();
    let key = dure_provider_profile::transcript::claude_project_key(folder);
    fs::create_dir(projects.join(&key)).unwrap();
    let record = json!({ "type": "user", "sessionId": conversation, "cwd": folder });
    let file = projects.join(key).join(format!("{conversation}.jsonl"));
    fs::write(file, format!("{record}\n")).unwrap();
}

/// A Claude account whose conversations a test writes as Claude does, and a
/// registered project with the subfolder `packages/app`.
pub(super) struct ClaudeProject {
    _repository: TempDir,
    pub(super) root: PathBuf,
    projects: PathBuf,
    profile: Value,
}

impl ClaudeProject {
    pub(super) async fn new(home: &Path, state: &mut ServiceState) -> Self {
        let repository = register_resume_project(state).await;
        let root = dunce::canonicalize(repository.path()).unwrap();
        fs::create_dir_all(root.join("packages").join("app")).unwrap();
        // Its launch adds to a settings file.
        let settings = home.join("managed-claude-settings.json");
        crate::fixture_files::write_private(&settings, "{}");
        state.agent_providers = Arc::new(provider_extension::test_integrated_provider_registry(
            "claude",
            home.join("codex-fixture").to_str().unwrap(),
            dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
                path: settings.to_str().unwrap().into(),
            },
            None,
        ));
        let accounts = home.join("accounts");
        let account = accounts.join("claude-work");
        let shared = home.join(".claude/projects");
        fs::create_dir_all(&shared).unwrap();
        for folder in [&accounts, &account] {
            dure_private_files::create_private_folders(folder).unwrap();
        }
        let projects = account.join("projects");
        link_directory(dunce::canonicalize(shared).unwrap(), &projects).unwrap();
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
    pub(super) fn started_in(&self, folder: &Path) {
        for project in fs::read_dir(&self.projects).unwrap() {
            fs::remove_dir_all(project.unwrap().path()).unwrap();
        }
        record_claude_conversation(&self.projects, CONVERSATION, folder);
    }

    pub(super) fn request(&self, key: &str) -> Value {
        let mut request = resume_request(key);
        request["providerId"] = json!("claude");
        request["executionProfile"] = self.profile.clone();
        request
    }
}

fn succeeding(starts: usize) -> Vec<LaunchOutcome> {
    std::iter::repeat_with(|| LaunchOutcome::Succeed)
        .take(starts)
        .collect()
}

/// The start finds the folder once at preview and names it when asked, while
/// the Agent's workspace stays the checkout.
#[tokio::test]
async fn spawn_resumes_a_claude_conversation_in_the_subfolder_it_started_in() {
    let (root, mut state, launcher, _) = fixture(succeeding(2)).await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let started = project.root.join("packages").join("app");
    project.started_in(&started);
    let mut request = project.request("resume-subfolder");
    request["includeStartFolder"] = json!(true);
    let (preview, applied) = preview_and_apply_request(&state, &request).await;
    assert_eq!(preview["startFolder"], json!(started), "{preview}");
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let launched = |index: usize| PathBuf::from(&launcher.requests()[index].working_directory);
    assert_eq!(launched(0), started);
    let workspace = preview["receipt"]["plan"]["workspaceId"].as_str().unwrap();
    let workspace = WorkspaceIdV1::new(workspace).unwrap();
    let workspace = state.store.workspace(&workspace).await.unwrap().unwrap();
    assert_eq!(Path::new(&workspace.root_path), project.root);
    // A replay starts nothing again and keeps naming the frozen folder, even
    // once the folder is gone.
    fs::remove_dir(&started).unwrap();
    let (replayed_preview, replayed_apply) = preview_and_apply_request(&state, &request).await;
    assert_eq!(replayed_preview["startFolder"], json!(started));
    assert_eq!(replayed_apply, applied);
    assert_eq!(launcher.requests().len(), 1);

    // So does one from a subfolder of the worktree the request names; without
    // `includeStartFolder`, older clients receive no `startFolder` field.
    let checkout =
        crate::workspace_git::tests::existing_checkout_tests::selected_checkout(&project.root)
            .await;
    let nested = Path::new(&checkout.canonical_path)
        .join("packages")
        .join("app");
    fs::create_dir_all(&nested).unwrap();
    project.started_in(&nested);
    let mut in_worktree = project.request("resume-worktree-subfolder");
    in_worktree["worktree"] =
        json!({ "kind": "existing_checkout_path", "path": checkout.canonical_path });
    let (worktree_preview, _) = preview_and_apply_request(&state, &in_worktree).await;
    assert!(worktree_preview.get("startFolder").is_none());
    assert_eq!(launched(1), nested);
}

/// A retry after an uncertain launch must send the exact same Hmux working
/// directory even when the subfolder disappears or appears between tries, so
/// Hmux reconciles to the running session instead of stopping it (#2062).
#[tokio::test]
async fn spawn_retry_after_uncertain_launch_keeps_frozen_subfolder_even_when_folder_is_gone() {
    let (root, mut state, launcher, _) = fixture(vec![
        LaunchOutcome::Fail("hmux_managed_create_pending"),
        LaunchOutcome::Succeed,
        LaunchOutcome::Fail("hmux_managed_create_pending"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let started = project.root.join("packages").join("app");
    project.started_in(&started);

    let mut request = project.request("retry-with-folder-gone");
    request["includeStartFolder"] = json!(true);
    let (preview, uncertain) = preview_and_apply_request(&state, &request).await;
    assert_eq!(preview["startFolder"], json!(started));
    assert_eq!(
        uncertain["receipt"]["state"], "retry_required",
        "{uncertain}"
    );
    // Folder disappears between the uncertain first launch and the retry.
    fs::remove_dir(&started).unwrap();
    let (replayed_preview, retried) = preview_and_apply_request(&state, &request).await;
    assert_eq!(replayed_preview["startFolder"], json!(started));
    assert_eq!(retried["receipt"]["state"], "succeeded", "{retried}");
    let launches = launcher.requests();
    assert_eq!(launches.len(), 2);
    assert_eq!(Path::new(&launches[0].working_directory), started);
    assert_eq!(
        launches[1].working_directory, launches[0].working_directory,
        "retry must keep the preview-frozen subfolder instead of switching to the root"
    );
    assert_eq!(
        launches[1].launch_idempotency_key,
        launches[0].launch_idempotency_key
    );

    // Opposite direction: planned while the folder was missing (or under an
    // older backend), then the folder appears before retry -> retry stays at
    // the checkout root.
    let mut at_root = project.request("retry-with-folder-appearing");
    at_root["includeStartFolder"] = json!(true);
    let (root_preview, root_uncertain) = preview_and_apply_request(&state, &at_root).await;
    assert_eq!(root_preview["startFolder"], Value::Null);
    assert_eq!(root_uncertain["receipt"]["state"], "retry_required");
    fs::create_dir_all(&started).unwrap();
    let (_, root_retried) = preview_and_apply_request(&state, &at_root).await;
    assert_eq!(root_retried["receipt"]["state"], "succeeded");
    let launches = launcher.requests();
    assert_eq!(launches.len(), 4);
    assert_eq!(Path::new(&launches[2].working_directory), project.root);
    assert_eq!(Path::new(&launches[3].working_directory), project.root);
}

/// Claude finds a conversation by its ID from the root too, so a start that
/// can't use the recorded folder is neither refused nor put anywhere else.
#[tokio::test]
async fn spawn_resumes_any_other_claude_conversation_at_the_root() {
    let (root, mut state, launcher, _) = fixture(succeeding(7)).await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let app = project.root.join("packages").join("app");
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere = dunce::canonicalize(elsewhere.path()).unwrap();
    let starts_at = async |expected: &Path, request: Value| {
        let (_, applied) = preview_and_apply_request(&state, &request).await;
        assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
        let launched = launcher.requests().pop().unwrap().working_directory;
        assert_eq!(Path::new(&launched), expected, "{}", request["agentName"]);
    };

    starts_at(&project.root, project.request("no-record")).await;
    project.started_in(&elsewhere);
    starts_at(&project.root, project.request("outside")).await;
    project.started_in(&app);
    fs::remove_dir(&app).unwrap();
    starts_at(&project.root, project.request("gone")).await;
    link_directory(&elsewhere, &app).unwrap();
    starts_at(&project.root, project.request("link-outside")).await;
    // On Windows a link to a folder goes as a folder does.
    if cfg!(windows) {
        fs::remove_dir(&app).unwrap();
    } else {
        fs::remove_file(&app).unwrap();
    }
    fs::create_dir(project.root.join("other")).unwrap();
    link_directory(project.root.join("other"), &app).unwrap();
    starts_at(&project.root, project.request("link-inside")).await;

    let checkout =
        crate::workspace_git::tests::existing_checkout_tests::selected_checkout(&project.root)
            .await;
    let nested = Path::new(&checkout.canonical_path)
        .join("packages")
        .join("app");
    assert!(nested.starts_with(&project.root));
    fs::create_dir_all(&nested).unwrap();
    project.started_in(&nested);
    starts_at(&project.root, project.request("other-worktree")).await;

    // The project can also be a folder without a `.git` of its own.
    let below = project.root.join("packages/web");
    let nested = below.join(".worktrees/x/src");
    fs::create_dir_all(&nested).unwrap();
    fs::write(below.join(".worktrees/x/.git"), "gitdir: elsewhere\n").unwrap();
    let path = below.to_str().unwrap().to_owned();
    register_project(
        &state.projects_catalog_path,
        "below".into(),
        "Below".into(),
        path,
    )
    .unwrap();
    project.started_in(&nested);
    let mut request = project.request("worktree-below-the-repository-root");
    request["projectId"] = json!("below");
    starts_at(&below, request).await;
}

async fn request_chat_wake(state: &ServiceState) -> AgentIdV1 {
    request_chat_wake_at(state, 0).await
}

async fn request_chat_wake_at(state: &ServiceState, at: i64) -> AgentIdV1 {
    request_chat_wake_in(
        state,
        at,
        WorkspaceIdV1::new("workspace-1").unwrap(),
        "rest",
    )
    .await
}

async fn request_chat_wake_in(
    state: &ServiceState,
    at: i64,
    workspace_id: WorkspaceIdV1,
    operation: &str,
) -> AgentIdV1 {
    let agent = AgentIdV1::new(format!("agent-{operation}")).unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            display_name: "Earlier".into(),
            workspace_id,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    crate::service_fixture::initialize_structured_source_as(
        state,
        agent.clone(),
        provider,
        Some(CONVERSATION),
        None,
        dure_app::AgentExecutionProfileV1::ProviderDefault,
        &format!("interaction-{operation}"),
    )
    .await;
    let asleep = put_to_rest(state, &agent, operation).await;
    state
        .store
        .authorize_agent_runtime_transition_wake(&dure_app::AgentRuntimeTransitionWakeRequestV1 {
            schema_version: 1,
            operation_id: asleep.intent.operation_id,
            expected_journal_revision: asleep.journal_revision,
            wake_operation_id: OperationIdV1::new(format!("wake-{operation}")).unwrap(),
            woken_at_ms: at.max(asleep.updated_at_ms + 1),
        })
        .await
        .unwrap();
    agent
}

async fn assert_wake_ended(state: &ServiceState, earlier: &AgentIdV1, resumed: &Value) {
    assert!(
        !state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(earlier)
    );
    assert!(
        !state
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .contains(earlier)
    );
    let ended = state
        .store
        .agent_runtime_transition(&OperationIdV1::new("rest").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(ended.conversation_continued());
    assert_eq!(
        ended.rest_outcome(),
        Some(dure_app::AgentRestOutcomeV1::Rests)
    );
    let observation = agent_runtime_transition_apply::inspect_projection(
        state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id: earlier.clone(),
        },
    )
    .await
    .unwrap();
    let observed = serde_json::to_value(observation).unwrap();
    assert_eq!(observed["state"], "closed");
    assert_eq!(observed["stage"], "stopped");
    assert_eq!(observed["providerConversationRef"], CONVERSATION);
    assert_eq!(
        observed["continuedIn"]["agentId"],
        resumed["receipt"]["plan"]["agentId"]
    );
    assert_eq!(
        observed["continuedIn"]["name"],
        resumed["receipt"]["plan"]["request"]["agentName"]
    );
}

#[tokio::test]
async fn spawn_refuses_a_held_conversation_and_the_same_apply_resumes_after_it_exits() {
    let (_root, state, launcher, _) = fixture(vec![
        LaunchOutcome::Reject(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE),
        LaunchOutcome::Succeed,
    ])
    .await;
    let _repository = register_resume_project(&state).await;

    let earlier = request_chat_wake(&state).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&earlier)
        .await
        .unwrap()
        .unwrap();
    let session = binding.interaction_session_id;
    state
        .store
        .enqueue_agent_turn(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: binding.runtime,
                turn_id: dure_app::AgentTurnIdV1::new("waiting").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("waiting").unwrap(),
                input: "Still unsent".into(),
                requested_at_ms: now_ms().unwrap(),
            },
            None,
        )
        .await
        .unwrap();
    let queued = state
        .store
        .read_queued_agent_turns(&session, 0)
        .await
        .unwrap();
    assert_eq!(queued.inputs.len(), 1);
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

    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(&earlier)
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
    assert_wake_ended(&state, &earlier, &resumed).await;
    assert_eq!(
        state
            .store
            .read_queued_agent_turns(&session, 0)
            .await
            .unwrap(),
        queued
    );
    assert!(
        !state
            .store
            .agents_with_queued_turns()
            .await
            .unwrap()
            .contains(&earlier)
    );
    assert_eq!(launches[0].session_id, launches[1].session_id);
    assert!(
        launches
            .iter()
            .all(|launch| launch.provider_conversation_ref.as_deref() == Some(CONVERSATION))
    );
}

#[tokio::test]
async fn recovery_ends_an_unreadable_wake_missed_at_launch() {
    let (_root, state, _, _) = fixture(succeeding(1)).await;
    let _repository = register_resume_project(&state).await;
    let earlier = request_chat_wake(&state).await;
    let step = state
        .store
        .active_agent_runtime_transition(&earlier)
        .await
        .unwrap()
        .unwrap();
    // A newer version's record cannot be read. The launch must survive,
    // just as it did on backends that left every requested wake pending.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let set_record = async |record: &str| {
        sqlx::query(
            "UPDATE agent_runtime_transitions SET record_json = ?1 WHERE operation_id = 'rest'",
        )
        .bind(record)
        .execute(&pool)
        .await
        .unwrap();
    };
    set_record("{}").await;
    let (_, resumed) = preview_and_apply(&state, "resume-unreadable").await;
    assert_eq!(resumed["receipt"]["state"], "succeeded", "{resumed}");
    set_record(&serde_json::to_string(&step).unwrap()).await;
    pool.close().await;
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, step, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Superseded
    ));
    assert_wake_ended(&state, &earlier, &resumed).await;
}

#[tokio::test]
async fn neither_replaying_a_launch_nor_recovery_ends_a_later_wake() {
    let (_root, state, _, _) = fixture(succeeding(1)).await;
    let _repository = register_resume_project(&state).await;
    let (_, resumed) = preview_and_apply(&state, "resume-before-wake").await;
    let earlier = request_chat_wake_at(
        &state,
        resumed["receipt"]["updatedAtMs"].as_i64().unwrap() + 1,
    )
    .await;
    let step = state
        .store
        .active_agent_runtime_transition(&earlier)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        preview_and_apply(&state, "resume-before-wake").await.1,
        resumed
    );
    assert!(!state.store.reconcile_chat_wake(&step).await.unwrap());
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&earlier)
            .await
            .unwrap(),
        Some(step)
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
    let repository = register_resume_project(&state).await;
    crate::service_fixture::trust_in_codex(&state.home, repository.path());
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

    // The waiting Chat and the live holder share the same folder and
    // conversation. Remove must leave the writer and its trust alone.
    let folder = PathBuf::from(&hmux.requests()[0].working_directory);
    let trust = state.home.join(".codex/config.toml");
    let before = fs::read(&trust).unwrap();
    let marker = folder.join("kept.txt");
    fs::write(&marker, "keep").unwrap();
    let workspace =
        WorkspaceIdV1::new(holder["receipt"]["plan"]["workspaceId"].as_str().unwrap()).unwrap();
    let removed = request_chat_wake_in(&state, 0, workspace, "removed").await;
    Box::pin(crate::agent_runtime_remove_apply::apply(
        &state,
        "remove-waiting",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: removed.clone(),
        },
    ))
    .await
    .unwrap();
    assert_eq!(fs::read(&trust).unwrap(), before);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "keep");

    let earlier = request_chat_wake(&state).await;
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

    // A fork takes the same history into a conversation of its own, so it
    // starts beside the holder (#1176).
    let mut fork = resume_request("fork-beside-holder");
    fork.as_object_mut()
        .unwrap()
        .remove("providerConversationRef");
    fork["providerConversationFork"] = json!({ "sourceConversationRef": CONVERSATION });
    fork["worktree"] = json!({ "kind": "dedicated", "branch": "agent/fork-beside-holder" });
    let (_, forked) = preview_and_apply_request(&state, &fork).await;
    assert_eq!(forked["receipt"]["state"], "succeeded", "{forked}");
    let (fork_generation, fork_session) = generation(hmux.requests().last().unwrap());
    let started = started_providers(&arguments, 2).await;
    assert!(
        started
            .lines()
            .last()
            .unwrap()
            .ends_with(&format!("fork {CONVERSATION}")),
        "{started}"
    );
    assert_eq!(
        hmux_client::probe_local_process_generation(&holder_session.provider_process).unwrap(),
        hmux_client::LocalProcessGenerationStatus::Live,
        "a fork must leave its source running"
    );
    hmux.stop(&fork_generation);
    real_hmux::RealHmux::assert_exited(&fork_session).await;

    hmux.stop(&holder_generation);
    real_hmux::RealHmux::assert_exited(&holder_session).await;
    assert!(
        !state
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .contains(&removed)
    );
    let (_, resumed) = preview_and_apply(&state, "resume-contender").await;
    assert_eq!(resumed["receipt"]["state"], "succeeded", "{resumed}");
    assert_eq!(
        resumed["receipt"]["operationId"],
        contender_preview["receipt"]["operationId"]
    );
    let launches = hmux.requests();
    let (contender_generation, contender_session) = generation(launches.last().unwrap());
    // Every started provider was handed the exact conversation.
    let started = started_providers(&arguments, 3).await;
    assert!(
        started.lines().all(|line| line.contains(CONVERSATION)),
        "{started}"
    );
    hmux.stop(&contender_generation);
    real_hmux::RealHmux::assert_exited(&contender_session).await;
    assert_wake_ended(&state, &earlier, &resumed).await;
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

#[tokio::test]
async fn shutdown_refuses_an_exact_resume_before_launch() {
    let (_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repository = register_resume_project(&state).await;
    let mut wire = orchestration_backend_request(&state, "resume-shutdown", "", Value::Null);
    wire.operation = "agent_spawn.preview".into();
    wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    wire.body = resume_request("resume-shutdown");
    wire.body["providerId"] = json!("codebuff");
    let failure = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(
        failure.details.unwrap()["reasonCode"],
        "provider_service_ended"
    );
    assert_eq!(
        failure.message,
        "Codebuff shut down on December 1, 2026. Choose another agent."
    );
    assert!(launcher.requests().is_empty());
}
