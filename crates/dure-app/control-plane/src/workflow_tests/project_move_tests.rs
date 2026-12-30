use super::*;
use agent_runtime_transition_apply::project_move;
#[cfg(unix)]
pub(super) use std::os::unix::fs::symlink as link_directory;
#[cfg(windows)]
pub(super) use std::os::windows::fs::symlink_dir as link_directory;

const CONVERSATION: &str = "019f0000-0000-7000-8000-000000000185";

async fn setup(outcomes: Vec<LaunchOutcome>) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    setup_provider(outcomes, "codex").await
}

async fn setup_provider(
    outcomes: Vec<LaunchOutcome>,
    provider: &'static str,
) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    setup_provider_mode(outcomes, provider, AgentInteractionProfileV1::NativeCli).await
}

pub(super) async fn setup_provider_mode(
    outcomes: Vec<LaunchOutcome>,
    provider: &'static str,
    mode: AgentInteractionProfileV1,
) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    setup_provider_running(outcomes, provider, mode, None, CONVERSATION).await
}

/// As `setup_provider_mode`, with the Agent selecting `model`.
pub(super) async fn setup_provider_running(
    outcomes: Vec<LaunchOutcome>,
    provider: &'static str,
    mode: AgentInteractionProfileV1,
    model: Option<&str>,
    conversation: &str,
) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    let (root, mut state, launcher, _, _) = fixture_with_source_launch_authority(
        outcomes,
        Vec::new(),
        Vec::new(),
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_provider_id: ProviderIdV1::new(provider).unwrap(),
            source_provider_id: provider,
            conversation_id: Some(conversation.into()),
            credential_reference_id: Some("move-account".into()),
            ..Default::default()
        },
    )
    .await;
    let executable = root.path().join("codex-fixture");
    let executable = executable.to_str().unwrap();
    state.agent_providers = Arc::new(if provider == "antigravity" {
        provider_extension::test_launcher_provider_registry(provider, executable)
    } else {
        provider_extension::test_bundled_provider_registry(provider, executable, false)
    });
    let accounts = root.path().join("accounts");
    dure_private_files::create_private_directory(&accounts).unwrap();
    let profile_name = format!("{provider}-move");
    let profile = accounts.join(&profile_name);
    dure_private_files::create_private_directory(&profile).unwrap();
    if provider == "claude" {
        write_fixture_executable(
            root.path().join("codex-fixture"),
            "#!/bin/sh\nprintf '2.1.223 (Claude Code)\\n'\n",
        );
        let projects = root.path().join(".claude/projects");
        fs::create_dir_all(projects.join("original-project")).unwrap();
        link_directory(
            dunce::canonicalize(projects).unwrap(),
            profile.join("projects"),
        )
        .unwrap();
        fs::write(profile.join(format!("projects/original-project/{conversation}.jsonl")),
            format!("{{\"type\":\"user\",\"sessionId\":\"{conversation}\",\"message\":{{\"content\":\"retained context\"}}}}\n")).unwrap();
    } else {
        let sessions = root.path().join(".codex/sessions");
        fs::create_dir_all(&sessions).unwrap();
        link_directory(
            dunce::canonicalize(sessions).unwrap(),
            profile.join("sessions"),
        )
        .unwrap();
        fs::write(
            profile.join(format!("sessions/rollout-{conversation}.jsonl")),
            format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{conversation}\"}}}}\n"),
        )
        .unwrap();
    }
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.into(),
                reference_id: "move-account".into(),
                profile_directory_name: profile_name,
            },
        )
        .await
        .unwrap();
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let mut authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    authority.binding.credential_reference_id = Some("move-account".into());
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            provider_id: ProviderIdV1::new(provider).unwrap(),
            interaction_profile: mode,
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: registered.reference_id,
                credential_generation: Some(registered.credential_generation),
            },
            permission_mode: ProviderPermissionModeV1::Default,
            model: model.map(|model| dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    if mode == AgentInteractionProfileV1::StructuredProtocol {
        let selection = state
            .store
            .agent_runtime_selection(&agent)
            .await
            .unwrap()
            .unwrap();
        state
            .store
            .create_agent_interaction(&AgentInteractionBindingV1 {
                schema_version: 1,
                interaction_session_id: AgentInteractionSessionIdV1::new("move-interaction")
                    .unwrap(),
                agent_id: agent,
                provider_id: ProviderIdV1::new(provider).unwrap(),
                execution_profile: selection.execution_profile,
                provider_conversation_ref: Some(conversation.into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "move-source".into(),
                    provider_epoch: "source-epoch".into(),
                },
                timeline_epoch: AgentTimelineEpochV1::new("move-timeline").unwrap(),
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        state.agent_providers = Arc::new(
            provider_extension::test_structured_agent_provider_registry(provider),
        );
    }
    let destination = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "destination".into(),
        "Destination".into(),
        dunce::canonicalize(destination.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    write_provider_inspection(&state, provider, conversation, "exited", None, None);
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    (root, destination, state, launcher)
}

/// Rewriting the fixture executable changes its identity; pins the new one.
fn repin(state: &mut ServiceState) {
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

fn write_inspection(state: &ServiceState, lifecycle: &str, plan: Option<&Value>) {
    write_observed_inspection(state, lifecycle, plan, None);
}

fn write_observed_inspection(
    state: &ServiceState,
    lifecycle: &str,
    plan: Option<&Value>,
    observed: Option<Value>,
) {
    write_provider_inspection(state, "codex", CONVERSATION, lifecycle, plan, observed);
}

fn write_provider_inspection(
    state: &ServiceState,
    provider: &str,
    conversation: &str,
    lifecycle: &str,
    plan: Option<&Value>,
    observed: Option<Value>,
) {
    let source = source_inspection(provider, lifecycle, observed);
    let target = plan.map(|plan| {
        let operation: OperationIdV1 = serde_json::from_value(plan["operationId"].clone()).unwrap();
        let identity = dure_app::agent_runtime_native_launch_identity_v1(&operation);
        let workspace = &plan["workspaceMove"]["targetWorkspace"];
        let generation = json!({"session_id": identity.session_id, "workspace_id": workspace["workspaceId"], "runner_principal": "worker-runner", "runner_instance": "worker-instance", "channel_epoch": "2", "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "provider_id": provider, "conversation_id": conversation});
        let mut target = generation.clone();
        target.as_object_mut().unwrap().extend(json!({"schema_version": 1, "session_class": "managed", "lifecycle": "ready", "health": "healthy", "output_seq": "0", "providerConversationIdentity": generation,
            "workingDirectory": {"path": workspace["rootPath"], "terminal_epoch": "worker-terminal", "observed_through_output_seq": "0", "source": "launch_fallback"}}).as_object().unwrap().clone());
        target
    }).unwrap_or(Value::Null);
    write_session_inspections(state, &source, &target);
}

/// The source session as the fake Host shows it, with what it `observed`.
pub(super) fn source_inspection(provider: &str, lifecycle: &str, observed: Option<Value>) -> Value {
    let mut source = json!({"schema_version": 1, "session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
        "session_class": "managed", "provider_id": provider, "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance",
        "channel_epoch": "1", "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "output_seq": "0", "lifecycle": lifecycle,
        "health": if lifecycle == "exited" {"exited"} else {"healthy"}});
    if let Some(observed) = observed {
        source
            .as_object_mut()
            .unwrap()
            .extend(observed.as_object().unwrap().clone());
    }
    source
}

/// The fake Host answers `session show` with `source` for the source session
/// and with `target` for any other.
fn write_session_inspections(state: &ServiceState, source: &Value, target: &Value) {
    write_fixture_executable(
        &state.hmux_identity.executable_path,
        format!(
            "#!/bin/sh\nif [ -f \"{root}/session-${{6:-}}.json\" ]; then cat \"{root}/session-${{6:-}}.json\"; elif [ \"${{6:-}}\" = coordinator-session ]; then printf '%s' '{source}'; else printf '%s' '{target}'; fi\n",
            root = state.hmux_identity.discovery_root.display(),
        ),
    );
}

async fn preview(state: &ServiceState, key: &str) -> Result<Value, BackendDispatchError> {
    project_move::preview(state, serde_json::from_value(json!({"schemaVersion": 1, "agentId": "coordinator-1", "projectId": "destination", "idempotencyKey": key})).unwrap()).await
}
async fn availability(state: &ServiceState) -> Value {
    project_move::availability(
        state,
        serde_json::from_value(json!({"schemaVersion": 1, "agentId": "coordinator-1"})).unwrap(),
    )
    .await
    .unwrap()["refusal"]
        .clone()
}
async fn apply(state: &ServiceState, plan: Value) -> Result<Value, BackendDispatchError> {
    project_move::apply(
        state,
        serde_json::from_value(json!({"schemaVersion": 1, "plan": plan, "confirmRestart": true}))
            .unwrap(),
    )
    .await
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn project_move_resumes_exact_history_at_destination_and_replays_one_writer() {
    let (root, destination, mut state, launcher) = setup(vec![LaunchOutcome::Succeed]).await;
    let original = fs::read(destination.path().join(".git/HEAD")).unwrap();
    let planned = preview(&state, "move-success").await.unwrap();
    let plan = planned["plan"].clone();
    assert!(launcher.requests().is_empty());
    write_inspection(&state, "exited", Some(&plan));
    // Rewriting only the fixture executable changes its identity; pin the new fixture before invocation.
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let result = apply(&state, plan.clone()).await.unwrap();
    assert_eq!(result["receipt"]["providerConversationRef"], CONVERSATION);
    let requests = launcher.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].working_directory,
        dunce::canonicalize(destination.path())
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(
        requests[0].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    assert!(
        requests[0]
            .provider_arguments
            .windows(2)
            .any(|pair| pair == ["--cd", requests[0].working_directory.as_str()])
    );
    assert!(requests[0].initial_prompt.is_none());
    assert_eq!(
        fs::read(destination.path().join(".git/HEAD")).unwrap(),
        original
    );
    state.store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    assert_eq!(apply(&state, plan.clone()).await.unwrap(), result);
    assert_eq!(launcher.requests().len(), 1);
    let context = serde_json::to_value(
        crate::agent_runtime_projection_context::read_agent(
            &state,
            &AgentIdV1::new("coordinator-1").unwrap(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(context["workspaceMove"]["operationId"], plan["operationId"]);
    assert_eq!(
        context["workspaceMove"]["sourceAuthority"],
        plan["sourceAuthority"]["authority"]
    );
    state
        .store
        .ensure_agent_identity(
            &dure_app::AgentBootstrapV1 {
                agent_id: AgentIdV1::new("coordinator-1").unwrap(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                runtime_workspace_id: serde_json::from_value(
                    plan["workspaceMove"]["targetWorkspace"]["workspaceId"].clone(),
                )
                .unwrap(),
                working_directory: plan["workspaceMove"]["targetWorkspace"]["rootPath"]
                    .as_str()
                    .unwrap()
                    .into(),
                display_name: "Moved pane".into(),
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let agent = state
        .store
        .agent(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        agent.workspace_id.as_str(),
        plan["workspaceMove"]["targetWorkspace"]["workspaceId"]
            .as_str()
            .unwrap()
    );

    // Agent access follows the committed move, never a new registration
    // using the same name and path after the repository was replaced.
    let workspace = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        crate::apps::project_of(&state, &agent.agent_id, &workspace)
            .await
            .is_some()
    );
    fs::rename(
        destination.path().join(".git"),
        destination.path().join("old.git"),
    )
    .unwrap();
    register_project(
        &state.projects_catalog_path,
        "destination".into(),
        "Destination".into(),
        workspace.root_path.clone(),
    )
    .unwrap();
    assert!(
        crate::apps::project_of(&state, &agent.agent_id, &workspace)
            .await
            .is_none()
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn project_move_rejects_stale_preview_missing_history_and_unproven_stop_before_launch() {
    for boundary in [
        "busy",
        "unknown",
        "history",
        "revision",
        "destination",
        "confirmation",
    ] {
        let (root, destination, mut state, launcher) = setup(Vec::new()).await;
        let planned = preview(&state, "move-refused").await.unwrap();
        let mut plan = planned["plan"].clone();
        match boundary {
            "busy" | "unknown" => {
                write_inspection(
                    &state,
                    if boundary == "busy" {
                        "ready"
                    } else {
                        "unknown"
                    },
                    None,
                );
                state.hmux_identity = resolve_hmux_toolchain_identity(
                    &state.hmux_identity.executable_path,
                    &state.hmux_identity.runtime_executable_path,
                    &state.hmux_identity.discovery_root,
                )
                .unwrap();
            }
            "history" => {
                fs::remove_dir_all(root.path().join("accounts/codex-move/sessions")).unwrap()
            }
            "revision" => plan["source"]["revision"] = json!(9),
            "destination" => {
                fs::rename(destination.path(), root.path().join("retained-destination")).unwrap();
                dure_private_files::create_private_directory(destination.path()).unwrap();
            }
            _ => {}
        }
        let result = if boundary == "confirmation" {
            project_move::apply(
                &state,
                serde_json::from_value(
                    json!({"schemaVersion": 1, "plan": plan, "confirmRestart": false}),
                )
                .unwrap(),
            )
            .await
        } else {
            apply(&state, plan).await
        };
        assert!(result.is_err(), "{boundary}");
        assert!(launcher.requests().is_empty());
        assert_eq!(
            state
                .store
                .agent(&AgentIdV1::new("coordinator-1").unwrap())
                .await
                .unwrap()
                .unwrap()
                .workspace_id
                .as_str(),
            "workspace-1"
        );
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn project_move_failed_start_keeps_source_workspace_and_journaled_repair() {
    let (_root, _destination, state, launcher) =
        setup(vec![LaunchOutcome::Reject("fixture_start_failed")]).await;
    let plan = preview(&state, "move-failed").await.unwrap()["plan"].clone();
    let error = apply(&state, plan.clone()).await.unwrap_err();
    assert_eq!(error.code, "agent_runtime_repair_required");
    assert_eq!(launcher.requests().len(), 1);
    let operation: OperationIdV1 = serde_json::from_value(plan["operationId"].clone()).unwrap();
    let journal = state
        .store
        .agent_runtime_transition(&operation)
        .await
        .unwrap()
        .unwrap();
    let inspected = agent_runtime_transition_apply::inspect_repair_intent(
        &state,
        serde_json::from_value(json!({
            "schemaVersion": 1, "agentId": "coordinator-1", "operationId": operation,
            "expectedJournalRevision": journal.journal_revision
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(inspected).unwrap()["workspaceMovePlan"],
        plan
    );
    assert_eq!(
        apply(&state, plan).await.unwrap_err().code,
        "agent_runtime_repair_required"
    );
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        state
            .store
            .agent(&AgentIdV1::new("coordinator-1").unwrap())
            .await
            .unwrap()
            .unwrap()
            .workspace_id
            .as_str(),
        "workspace-1"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn project_move_failed_start_rolls_back_through_existing_runtime_repair() {
    let (_root, _destination, mut state, launcher) = setup(vec![
        LaunchOutcome::Reject("fixture_start_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let plan = preview(&state, "move-to-rollback").await.unwrap()["plan"].clone();
    assert!(apply(&state, plan.clone()).await.is_err());
    let source = state
        .store
        .agent(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let workspace = state
        .store
        .workspace(&source.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let (operation, _) =
        agent_runtime_transition_apply::runtime_transition_identity("move-rollback").unwrap();
    // The fixture reports the repair's replacement at the original source cwd.
    write_inspection(
        &state,
        "exited",
        Some(&json!({"operationId": operation, "workspaceMove": {"targetWorkspace": workspace}})),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let receipt = agent_runtime_transition_apply::apply(&state, "move-rollback", serde_json::from_value(json!({"schemaVersion": 1, "agentId": "coordinator-1", "targetInteractionProfile": "native_cli", "expectedSourceRevision": 1})).unwrap()).await.unwrap();
    assert_eq!(
        serde_json::to_value(receipt).unwrap()["providerConversationRef"],
        CONVERSATION
    );
    assert_eq!(launcher.requests().len(), 2);
    assert_eq!(
        launcher.requests()[1].working_directory,
        workspace.root_path
    );
    assert_eq!(
        state
            .store
            .agent(&source.agent_id)
            .await
            .unwrap()
            .unwrap()
            .workspace_id,
        source.workspace_id
    );
    assert_eq!(
        apply(&state, plan).await.unwrap_err().code,
        "agent_runtime_transition_superseded"
    );
    assert_eq!(launcher.requests().len(), 2);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn project_move_post_start_rejection_retains_target_before_uncertain_cleanup() {
    for boundary in ["registration", "source"] {
        let (_root, _destination, mut state, launcher) = setup(vec![LaunchOutcome::Succeed]).await;
        state.stop_patience = UNKNOWN_STOP_PATIENCE;
        let plan = preview(&state, "move-post-start").await.unwrap()["plan"].clone();
        write_inspection(&state, "exited", Some(&plan));
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TRIGGER fail_move_commit BEFORE UPDATE ON agent_runtime_transitions WHEN NEW.state = 'committed' BEGIN SELECT RAISE(ABORT, 'fixture commit failure'); END")
        .execute(&pool).await.unwrap();
        assert!(apply(&state, plan.clone()).await.is_err());
        let operation: OperationIdV1 = serde_json::from_value(plan["operationId"].clone()).unwrap();
        let started = state
            .store
            .agent_runtime_transition(&operation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            started.state,
            dure_app::AgentRuntimeTransitionStateV1::TargetStarted
        );
        if boundary == "registration" {
            fs::remove_file(&state.projects_catalog_path).unwrap();
        } else {
            sqlx::query("DROP TRIGGER fail_move_commit")
                .execute(&pool)
                .await
                .unwrap();
            let mut agent = state
                .store
                .agent(&started.intent.source.agent_id)
                .await
                .unwrap()
                .unwrap();
            agent.display_name = "Changed source".into();
            state.store.upsert_agent(&agent).await.unwrap();
        }
        for _ in 0..2 {
            assert_eq!(
                apply(&state, plan.clone()).await.unwrap_err().code,
                "agent_runtime_native_target_cleanup_failed"
            );
            let rejected = state
                .store
                .agent_runtime_transition(&operation)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                rejected.state,
                dure_app::AgentRuntimeTransitionStateV1::RepairRequired
            );
            assert_eq!(
                rejected.replacement_authority.unwrap().0,
                started.target_authority.clone().unwrap()
            );
            assert_eq!(
                state
                    .store
                    .agent(&started.intent.source.agent_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .workspace_id,
                started
                    .intent
                    .workspace_move
                    .as_ref()
                    .unwrap()
                    .source_agent
                    .workspace_id
            );
            assert_eq!(launcher.requests().len(), 1);
        }
    }
}

fn write_idle_inspection(state: &mut ServiceState, revision: &str, output: &str, pending: bool) {
    write_observed_inspection(
        state,
        "ready",
        None,
        Some(json!({
            "output_seq": output,
            "controllerInputPending": pending,
            "agentRuntimeState": {"terminal_epoch": "coordinator-terminal", "revision": revision,
                "observed_through_output_seq": output, "lifecycle": "running", "activity": "waiting",
                "attention": "none", "attention_id": null, "source": "provider_event", "turn_completed_count": "1"},
            "providerConversationIdentity": {"session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
                "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance", "channel_epoch": "1",
                "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "revision": "1",
                "observed_through_output_seq": output, "provider_id": "codex", "conversation_id": CONVERSATION, "source": "provider_event"}
        })),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn project_move_live_preview_pins_idle_revision_and_output_without_stopping() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    write_idle_inspection(&mut state, "3", "9", false);
    let plan = preview(&state, "move-idle").await.unwrap()["plan"].clone();
    let intent: dure_app::AgentRuntimeTransitionIntentV1 = serde_json::from_value(plan).unwrap();
    assert_eq!(
        intent.source_stop_policy,
        dure_app::AgentRuntimeSourceStopPolicyV1::PreserveObserved {
            runtime_revision: 3,
            observed_through_output_seq: 9,
        }
    );
    assert!(
        state
            .store
            .agent_runtime_transition(&intent.operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());
    write_idle_inspection(&mut state, "3", "9", true);
    assert_eq!(
        preview(&state, "move-pending").await.unwrap_err().code,
        "agent_runtime_source_busy"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn project_move_does_not_substitute_a_later_idle_observation_before_or_after_admission() {
    for admitted in [false, true] {
        for (revision, output) in [("4", "9"), ("3", "10")] {
            let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
            write_idle_inspection(&mut state, "3", "9", false);
            let plan = preview(&state, "move-idle-stale").await.unwrap()["plan"].clone();
            let intent: dure_app::AgentRuntimeTransitionIntentV1 =
                serde_json::from_value(plan.clone()).unwrap();
            if admitted {
                state
                    .store
                    .admit_agent_runtime_transition(&intent)
                    .await
                    .unwrap();
            }
            write_idle_inspection(&mut state, revision, output, false);
            assert_eq!(
                apply(&state, plan.clone()).await.unwrap_err().code,
                if admitted {
                    "agent_runtime_source_retained"
                } else {
                    "agent_project_move_preview_stale"
                }
            );
            assert!(launcher.requests().is_empty());
            if admitted {
                assert_eq!(
                    apply(&state, plan).await.unwrap_err().code,
                    "agent_runtime_source_retained"
                );
            }
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn claude_project_move_keeps_exact_history_and_account_at_destination_after_reconnect() {
    let (root, destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    let history = root.path().join(format!(
        "accounts/claude-move/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let original = fs::read(&history).unwrap();
    let plan = preview(&state, "claude-move-success").await.unwrap()["plan"].clone();
    assert_eq!(
        plan["source"]["executionProfile"],
        plan["targetExecutionProfile"]
    );
    write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let result = apply(&state, plan.clone()).await.unwrap();
    let requests = launcher.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].provider_id.as_str(), "claude");
    assert_eq!(
        requests[0].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    assert_eq!(
        requests[0].working_directory,
        dunce::canonicalize(destination.path())
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert!(
        requests[0]
            .provider_arguments
            .windows(2)
            .any(|pair| pair == ["--resume", CONVERSATION])
    );
    assert!(
        !requests[0]
            .provider_arguments
            .iter()
            .any(|argument| argument == "--fork-session")
    );
    assert!(requests[0].initial_prompt.is_none());
    assert_eq!(fs::read(&history).unwrap(), original);
    state.store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    assert_eq!(apply(&state, plan).await.unwrap(), result);
    assert_eq!(launcher.requests().len(), 1);
}

/// A move leaves Claude's record under the folder the conversation started in.
/// Only the folder Hmux recorded for the ended session says where the next one
/// starts, and without that it starts at the root (#2062).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_restart_goes_on_where_the_ended_claude_session_ran() {
    for (recorded, expected) in [
        (Some(""), ""),
        (Some("packages/app"), "packages/app"),
        (None, ""),
    ] {
        let (root, destination, mut state, launcher) = setup_provider(
            vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed],
            "claude",
        )
        .await;
        let parent = dunce::canonicalize(destination.path()).unwrap();
        let subproject = parent.join("packages/app");
        fs::create_dir_all(&subproject).unwrap();
        let projects = root.path().join(".claude/projects");
        fs::remove_dir_all(projects.join("original-project")).unwrap();
        super::conversation_resume_tests::record_claude_conversation(
            &projects,
            CONVERSATION,
            &subproject,
        );
        let id = WorkspaceIdV1::new("workspace-1").unwrap();
        let mut source = state.store.workspace(&id).await.unwrap().unwrap();
        source.root_path = subproject.to_str().unwrap().into();
        state.store.upsert_workspace(&source).await.unwrap();

        let plan = preview(&state, "to-the-parent").await.unwrap()["plan"].clone();
        write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
        repin(&mut state);
        apply(&state, plan).await.unwrap();
        let mut moved = launcher.requests().remove(0);
        assert_eq!(Path::new(&moved.working_directory), parent);
        if let Some(folder) = recorded {
            // The launch as Hmux records it; this launcher starts no Host.
            let folder = dunce::canonicalize(parent.join(folder)).unwrap();
            moved.working_directory = folder.to_str().unwrap().into();
            let create =
                crate::workflow_launch::managed_create_request(&moved, Default::default(), None)
                    .unwrap();
            hmux_client::recovery_journal::managed_create_ledger::prepare_root_request(
                &state.hmux_identity.discovery_root,
                &create,
            )
            .unwrap();
        }
        let ended = json!({"schema_version": 1, "session_id": moved.session_id, "workspace_id": moved.workspace_id,
            "session_class": "managed", "provider_id": "claude", "runner_principal": "worker-runner", "runner_instance": "worker-instance",
            "channel_epoch": "2", "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "output_seq": "0",
            "lifecycle": "exited", "health": "exited"});
        write_session_inspections(&state, &Value::Null, &ended);
        repin(&mut state);
        let restarted = agent_runtime_transition_apply::apply(
            &state,
            "restart-after-move",
            serde_json::from_value(json!({"schemaVersion": 1, "agentId": "coordinator-1",
                "targetInteractionProfile": "native_cli", "expectedSourceRevision": 2,
                "targetLaunchSelection": {"permissionMode": "default", "model": "opus"}}))
            .unwrap(),
        )
        .await;
        let launches = launcher.requests();
        assert_eq!(launches.len(), 2, "{restarted:?}");
        let expected = dunce::canonicalize(parent.join(expected)).unwrap();
        assert_eq!(Path::new(&launches[1].working_directory), expected);
    }
}

/// Retrying a restart after an uncertain target launch keeps the subfolder
/// frozen at transition admission even if that subfolder is removed before the
/// retry (#2062).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_restart_retry_keeps_its_admitted_subfolder_when_the_folder_disappears() {
    let (root, destination, mut state, launcher) = setup_provider(
        vec![
            LaunchOutcome::Succeed,
            LaunchOutcome::Fail("hmux_managed_create_pending"),
            LaunchOutcome::Succeed,
        ],
        "claude",
    )
    .await;
    let parent = dunce::canonicalize(destination.path()).unwrap();
    let subfolder = parent.join("packages/app");
    fs::create_dir_all(&subfolder).unwrap();
    let projects = root.path().join(".claude/projects");
    fs::remove_dir_all(projects.join("original-project")).unwrap();
    super::conversation_resume_tests::record_claude_conversation(
        &projects,
        CONVERSATION,
        &subfolder,
    );
    let id = WorkspaceIdV1::new("workspace-1").unwrap();
    let mut source = state.store.workspace(&id).await.unwrap().unwrap();
    source.root_path = subfolder.to_str().unwrap().into();
    state.store.upsert_workspace(&source).await.unwrap();

    let plan = preview(&state, "to-the-parent-retry").await.unwrap()["plan"].clone();
    write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
    repin(&mut state);
    apply(&state, plan).await.unwrap();
    let mut moved = launcher.requests().remove(0);
    moved.working_directory = subfolder.to_str().unwrap().into();
    let create =
        crate::workflow_launch::managed_create_request(&moved, Default::default(), None).unwrap();
    hmux_client::recovery_journal::managed_create_ledger::prepare_root_request(
        &state.hmux_identity.discovery_root,
        &create,
    )
    .unwrap();
    let ended = json!({"schema_version": 1, "session_id": moved.session_id, "workspace_id": moved.workspace_id,
        "session_class": "managed", "provider_id": "claude", "runner_principal": "worker-runner", "runner_instance": "worker-instance",
        "channel_epoch": "2", "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "output_seq": "0",
        "lifecycle": "exited", "health": "exited"});
    write_session_inspections(&state, &Value::Null, &ended);
    repin(&mut state);

    let restart_body: agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 =
        serde_json::from_value(json!({"schemaVersion": 1, "agentId": "coordinator-1",
            "targetInteractionProfile": "native_cli", "expectedSourceRevision": 2,
            "targetLaunchSelection": {"permissionMode": "default", "model": "opus"}}))
        .unwrap();
    let first = agent_runtime_transition_apply::apply(
        &state,
        "restart-retry-subfolder",
        restart_body.clone(),
    )
    .await;
    assert!(first.is_err(), "first target launch must fail retryably");
    // Remove the subfolder before retrying the same transition.
    fs::remove_dir(&subfolder).unwrap();
    let _second =
        agent_runtime_transition_apply::apply(&state, "restart-retry-subfolder", restart_body)
            .await;
    let launches = launcher.requests();
    assert_eq!(launches.len(), 3);
    assert_eq!(Path::new(&launches[1].working_directory), subfolder);
    assert_eq!(
        launches[2].working_directory, launches[1].working_directory,
        "transition retry must keep the admitted subfolder instead of switching to the root"
    );
    assert_eq!(
        launches[2].launch_idempotency_key,
        launches[1].launch_idempotency_key
    );
}

/// Sets up a resting Claude terminal Agent whose previous session ran in
/// `packages/app`, returning `(root, destination, state, launcher, parent,
/// subfolder, sleeping_transition)`.
async fn setup_sleeping_claude_subfolder_agent(
    outcomes: Vec<LaunchOutcome>,
) -> (
    TempDir,
    TempDir,
    ServiceState,
    FakeLauncher,
    PathBuf,
    PathBuf,
    dure_app::AgentRuntimeTransitionRecordV1,
) {
    let mut all_outcomes = vec![LaunchOutcome::Succeed];
    all_outcomes.extend(outcomes);
    let (root, destination, mut state, launcher) = setup_provider(all_outcomes, "claude").await;
    let parent = dunce::canonicalize(destination.path()).unwrap();
    let subfolder = parent.join("packages/app");
    fs::create_dir_all(&subfolder).unwrap();
    let projects = root.path().join(".claude/projects");
    fs::remove_dir_all(projects.join("original-project")).unwrap();
    super::conversation_resume_tests::record_claude_conversation(
        &projects,
        CONVERSATION,
        &subfolder,
    );
    let id = WorkspaceIdV1::new("workspace-1").unwrap();
    let mut source = state.store.workspace(&id).await.unwrap().unwrap();
    source.root_path = subfolder.to_str().unwrap().into();
    state.store.upsert_workspace(&source).await.unwrap();

    let plan = preview(&state, "to-the-parent-sleep").await.unwrap()["plan"].clone();
    write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
    repin(&mut state);
    apply(&state, plan).await.unwrap();
    let mut moved = launcher.requests().remove(0);
    moved.working_directory = subfolder.to_str().unwrap().into();
    let create =
        crate::workflow_launch::managed_create_request(&moved, Default::default(), None).unwrap();
    hmux_client::recovery_journal::managed_create_ledger::prepare_root_request(
        &state.hmux_identity.discovery_root,
        &create,
    )
    .unwrap();
    let ended = json!({"schema_version": 1, "session_id": moved.session_id, "workspace_id": moved.workspace_id,
        "session_class": "managed", "provider_id": "claude", "runner_principal": "worker-runner", "runner_instance": "worker-instance",
        "channel_epoch": "2", "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "output_seq": "0",
        "lifecycle": "exited", "health": "exited"});
    write_session_inspections(&state, &Value::Null, &ended);
    repin(&mut state);
    make_fixture_mutation_authority(&mut state);

    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    agent_runtime_transition_apply::deferred::hibernate(
        &state,
        "sleep-in-subfolder",
        serde_json::from_value(json!({
            "schemaVersion": 1,
            "agentId": agent_id,
            "expectedSourceRevision": 2,
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let sleeping = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_transition_start_folder(&sleeping.intent.operation_id)
            .await
            .unwrap()
            .as_deref(),
        subfolder.to_str()
    );
    (
        root,
        destination,
        state,
        launcher,
        parent,
        subfolder,
        sleeping,
    )
}

/// A sleeping Agent whose frozen subfolder disappeared while it rested clears
/// that folder when its wake is authorized and wakes at the checkout root
/// (#2062).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_sleeping_agent_whose_subfolder_disappeared_wakes_at_the_root() {
    let (_root, _destination, state, launcher, parent, subfolder, sleeping) =
        setup_sleeping_claude_subfolder_agent(vec![LaunchOutcome::Succeed]).await;
    fs::remove_dir(&subfolder).unwrap();
    let awake = agent_runtime_transition_apply::deferred::wake(
        &state,
        "wake-after-subfolder-gone",
        agent_runtime_transition_apply::deferred::WakeBodyV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("coordinator-1").unwrap(),
            operation_id: sleeping.intent.operation_id.clone(),
            expected_journal_revision: sleeping.journal_revision,
            expected_provider_conversation_ref: Some(CONVERSATION.into()),
            message: None,
        },
    )
    .await;
    assert_eq!(
        state
            .store
            .agent_runtime_transition_start_folder(&sleeping.intent.operation_id)
            .await
            .unwrap(),
        None,
        "{awake:?}"
    );
    let launches = launcher.requests();
    assert_eq!(launches.len(), 2, "{awake:?}");
    assert_eq!(Path::new(&launches[1].working_directory), parent);
}

/// Once wake authorization clears a missing subfolder, a retry after an
/// uncertain first launch still sends the checkout root even if the subfolder
/// is recreated before the retry (#2062).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_sleeping_agent_wake_retry_stays_at_the_root_when_the_subfolder_returns() {
    let (_root, _destination, state, launcher, parent, subfolder, sleeping) =
        setup_sleeping_claude_subfolder_agent(vec![
            LaunchOutcome::Fail("hmux_managed_create_pending"),
            LaunchOutcome::Succeed,
        ])
        .await;
    fs::remove_dir(&subfolder).unwrap();
    let wake_body = agent_runtime_transition_apply::deferred::WakeBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        operation_id: sleeping.intent.operation_id.clone(),
        expected_journal_revision: sleeping.journal_revision,
        expected_provider_conversation_ref: Some(CONVERSATION.into()),
        message: None,
    };
    let first = agent_runtime_transition_apply::deferred::wake(
        &state,
        "wake-uncertain-first",
        wake_body.clone(),
    )
    .await;
    assert!(first.is_err(), "first wake launch must fail retryably");
    assert_eq!(
        state
            .store
            .agent_runtime_transition_start_folder(&sleeping.intent.operation_id)
            .await
            .unwrap(),
        None
    );

    // Subfolder returns before the wake replay / recovery retry.
    fs::create_dir_all(&subfolder).unwrap();
    let _replayed =
        agent_runtime_transition_apply::deferred::wake(&state, "wake-uncertain-first", wake_body)
            .await
            .unwrap();
    let woken = state
        .store
        .agent_runtime_transition(&sleeping.intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    let retried = agent_runtime_transition_apply::drive_locked(&state, woken, None).await;
    let launches = launcher.requests();
    assert_eq!(launches.len(), 3, "{retried:?}");
    assert_eq!(Path::new(&launches[1].working_directory), parent);
    assert_eq!(
        launches[2].working_directory, launches[1].working_directory,
        "wake retry must stay at the root even after the subfolder returns"
    );
    assert_eq!(
        launches[2].launch_idempotency_key,
        launches[1].launch_idempotency_key
    );
    assert_eq!(
        launches[2].launch_idempotency_key,
        launches[1].launch_idempotency_key
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn claude_project_move_refuses_old_cli_before_any_stop_or_launch() {
    let (root, _destination, state, launcher) = setup_provider(Vec::new(), "claude").await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nprintf '2.1.222 (Claude Code)\\n'\n",
    );
    assert_eq!(
        preview(&state, "old-claude").await.unwrap_err().code,
        "agent_project_move_provider_version_unsupported"
    );
    assert!(launcher.requests().is_empty());
}

/// Claude Code 2.1.285 with `list` as what `claude agents` runs. The launch
/// carries the managed settings, as every installed one does.
fn background_claude(root: &Path, state: &mut ServiceState, list: &str) {
    let fixture = root.join("codex-fixture");
    write_fixture_executable(
        &fixture,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.285 (Claude Code)'; exit; fi\n\
             [ \"$*\" = 'agents --json --all' ] || exit 9\n\
             printf '%s|' \"$PWD\" \"$CLAUDE_CONFIG_DIR\" \"$DURE_HOME\" >> '{calls}'\n\
             printf x >> '{calls}.count'\n{list}\n",
            calls = root.join("lists").display()
        ),
    );
    state.agent_providers = Arc::new(provider_extension::test_installed_provider_registry(
        "claude",
        fixture.to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: "/fixture/managed-claude-settings.json".into(),
        },
    ));
}

/// The process check sees other tests' short-lived fixture writers, whose
/// arguments include their scripts. None may name this conversation (#4030).
struct BackgroundConversation(String);

impl BackgroundConversation {
    fn new() -> Self {
        let nonce = crate::agent_spawn_support::random_nonce().unwrap();
        Self(format!("{}-0000-7000-8000-{}", &nonce[..8], &nonce[8..20]))
    }

    async fn setup(
        &self,
        outcomes: Vec<LaunchOutcome>,
    ) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
        setup_provider_running(
            outcomes,
            "claude",
            AgentInteractionProfileV1::NativeCli,
            None,
            &self.0,
        )
        .await
    }

    fn entry(&self, state: &str) -> String {
        json!([{"kind": "background", "sessionId": self.0, "id": &self.0[..8], "state": state,
            "cwd": "/private/folder", "name": "private words", "startedAt": 1}])
        .to_string()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn project_move_logs_why_a_probe_failed_without_changing_the_refusal() {
    let (root, _destination, mut state, _) = BackgroundConversation::new().setup(Vec::new()).await;
    for (script, step, reason, code) in [
        (
            "#!/missing/interpreter",
            "version",
            "spawn",
            // Windows gives no code along.
            cfg!(unix).then_some(libc::ENOENT),
        ),
        ("#!/bin/sh\nsleep 10", "version", "timed_out", None),
        (
            "#!/bin/sh\necho private-output",
            "version",
            "unreadable",
            None,
        ),
        (
            "echo private-output; exit 7",
            "session_list",
            "exited",
            Some(7),
        ),
        ("echo private-output", "session_list", "unreadable", None),
        (
            "echo private-error >&2; kill -TERM $$",
            "session_list",
            "signaled",
            Some(libc::SIGTERM),
        ),
    ] {
        if cfg!(windows) && step == "session_list" {
            // Its lists aren't asked for there yet (#1954).
            continue;
        }
        if step == "version" {
            write_fixture_executable(root.path().join("codex-fixture"), format!("{script}\n"));
        } else {
            background_claude(root.path(), &mut state, script);
        }
        let _ = crate::backend_log::take_recorded();
        let refused = preview(&state, "probe-failed").await.unwrap_err();
        assert_eq!(
            refused.code,
            "agent_project_move_provider_version_unavailable"
        );
        assert_eq!(refused.message, refused.code);
        assert_eq!(refused.disposition, BackendFailureDispositionV1::RetrySame);
        assert_eq!(refused.details, None);
        let events = crate::backend_log::take_recorded();
        let failed: Vec<_> = events
            .iter()
            .filter(|event| event.name() == "project_move_probe_failed")
            .collect();
        let [event] = failed[..] else {
            panic!("the log must say once which probe failed: {failed:?}");
        };
        assert_eq!(event.field("step"), Some(&json!(step)));
        assert_eq!(event.field("reason"), Some(&json!(reason)));
        assert_eq!(event.field("code"), Some(&json!(code)));
        let line = format!("{event:?}");
        for private in [
            "private-output",
            "private-error",
            "claude-move",
            root.path().to_str().unwrap(),
        ] {
            assert!(!line.contains(private));
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn background_previews_have_their_own_conversation_to_find_in_the_process_table() {
    let mut seen = vec![CONVERSATION.to_owned()];
    for _ in 0..2 {
        let (root, _destination, mut state, _) =
            BackgroundConversation::new().setup(Vec::new()).await;
        background_claude(root.path(), &mut state, "echo '[]'");
        let answer = preview(&state, "separate-conversation").await.unwrap();
        let id = answer["plan"]["providerConversationRef"].as_str().unwrap();
        assert!(!seen.iter().any(|other| other == id));
        seen.push(id.to_owned());
    }
}

/// From 2.1.285 `--resume` can open Claude's own background session in its old
/// folder, so a move needs proof that none runs (#3893).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn a_claude_terminal_moves_only_when_no_background_session_runs_its_conversation() {
    let conversation = BackgroundConversation::new();
    let running = conversation.entry("working");
    for (list, refusal) in [
        ("echo '[]'".to_owned(), None),
        (format!("echo '{}'", conversation.entry("stopped")), None),
        (
            format!("echo '{running}'"),
            Some(("agent_project_move_background_session", Some(json!({})))),
        ),
        // Agent view turned off, a changed answer and no answer prove nothing.
        (
            "echo disabled; exit 1".to_owned(),
            Some(("agent_project_move_provider_version_unavailable", None)),
        ),
        (
            r#"echo '[{"kind":"background"}]'"#.to_owned(),
            Some(("agent_project_move_provider_version_unavailable", None)),
        ),
        (
            "sleep 30".to_owned(),
            Some(("agent_project_move_provider_version_unavailable", None)),
        ),
    ] {
        let (root, _destination, mut state, launcher) = conversation.setup(Vec::new()).await;
        background_claude(root.path(), &mut state, &list);
        let answer = preview(&state, "background-claude").await;
        match refusal {
            None => drop(answer.unwrap()),
            Some((code, details)) => {
                let refused = answer.unwrap_err();
                // `claude stop` finds the session only in the account's folder.
                let folder = root.path().join("accounts/claude-move");
                let agent = state
                    .store
                    .agent(&AgentIdV1::new("coordinator-1").unwrap())
                    .await
                    .unwrap()
                    .unwrap();
                let source = state.store.workspace(&agent.workspace_id).await.unwrap();
                let works_in = source.unwrap().root_path;
                let details = details.map(|mut details: serde_json::Value| {
                    details["accountFolder"] = json!(folder);
                    details["agentFolder"] = json!(works_in.rsplit('/').next());
                    details
                });
                assert_eq!(
                    (refused.code.as_str(), refused.details),
                    (code, details),
                    "{list}"
                );
            }
        }
        let account = root.path().join("accounts/claude-move");
        let called = fs::read_to_string(root.path().join("lists")).unwrap();
        assert_eq!(
            called,
            format!("/|{}||", dunce::canonicalize(&account).unwrap().display()),
            "the list runs in the agent's account folder, without the backend's environment"
        );
        // It changes when the person stops that session, so no client hides
        // the move for it.
        assert_eq!(availability(&state).await, Value::Null, "{list}");
        assert!(launcher.requests().is_empty());
        assert!(
            state
                .store
                .active_agent_runtime_transition(&AgentIdV1::new("coordinator-1").unwrap())
                .await
                .unwrap()
                .is_none()
        );
    }
}

/// A session goes on in the account it began on after Dure switched the
/// conversation to another one, and only that account's list shows it (#3893).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn a_background_session_on_an_account_the_conversation_left_holds_the_move_back() {
    let conversation = BackgroundConversation::new();
    let (root, _destination, mut state, launcher) = conversation.setup(Vec::new()).await;
    let left = root.path().join("accounts/claude-left");
    dure_private_files::create_private_directory(&left).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "left-account".into(),
                profile_directory_name: "claude-left".into(),
            },
        )
        .await
        .unwrap();
    let answers = root.path().join("left-list");
    fs::write(&answers, conversation.entry("working")).unwrap();
    background_claude(
        root.path(),
        &mut state,
        &format!(
            "case \"$CLAUDE_CONFIG_DIR\" in */claude-left) cat '{}';; *) echo '[]';; esac",
            answers.display()
        ),
    );
    // Nothing is known of the other account until a switch left it. Which login
    // it had then may be unrecorded, or another one than its folder has now.
    let mut switch = preview(&state, "before-the-switch").await.unwrap()["plan"].clone();
    switch["source"]["executionProfile"] = json!({"kind": "credential_reference",
        "reference_id": registered.reference_id, "credential_generation": null});
    let committed = json!({"schemaVersion": 1, "intent": switch, "state": "committed",
        "targetAuthority": null, "journalRevision": 4, "createdAtMs": 1, "updatedAtMs": 1});
    let _: dure_app::AgentRuntimeTransitionRecordV1 =
        serde_json::from_value(committed.clone()).unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('left-switch', 'left-switch', 'coordinator-1', 'committed', 4, ?1, 1, 1)",
    )
    .bind(committed.to_string())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let refused = preview(&state, "left-account-runs").await.unwrap_err();
    assert_eq!(refused.code, "agent_project_move_background_session");
    // `claude stop` finds it only in that account's folder.
    assert_eq!(
        refused.details.unwrap()["accountFolder"],
        json!(dunce::canonicalize(&left).unwrap())
    );
    fs::write(&answers, conversation.entry("stopped")).unwrap();
    preview(&state, "left-account-stopped").await.unwrap();
    // A folder that is gone lists nothing, and holds no later move back.
    fs::write(&answers, conversation.entry("working")).unwrap();
    fs::rename(&left, root.path().join("claude-left-gone")).unwrap();
    preview(&state, "left-account-gone").await.unwrap();
    assert!(launcher.requests().is_empty());
}

/// The person can send the conversation to the background between the preview
/// and the stop, which then keeps the running source.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn a_background_session_that_starts_before_the_stop_keeps_the_source() {
    let conversation = BackgroundConversation::new();
    let (root, _destination, mut state, launcher) = conversation.setup(Vec::new()).await;
    let count = root.path().join("lists.count");
    background_claude(
        root.path(),
        &mut state,
        &format!(
            "if [ \"$(wc -c < '{}')\" -gt 2 ]; then echo '{}'; else echo '[]'; fi",
            count.display(),
            conversation.entry("working")
        ),
    );
    // It runs, at rest.
    source_busy::write_restart_inspection_for(
        &mut state,
        "claude",
        json!({}),
        false,
        None,
        &conversation.0,
    );
    let plan = preview(&state, "early-background-claude").await.unwrap()["plan"].clone();
    // A replay of the kept move answers the same, and stops nothing either.
    for _ in 0..2 {
        assert_eq!(
            apply(&state, plan.clone()).await.unwrap_err().code,
            "agent_project_move_preview_stale"
        );
        assert_eq!(
            fs::read_to_string(&count).unwrap(),
            "xxx",
            "preview, apply and stop"
        );
    }
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent)
            .await
            .unwrap()
            .is_none()
    );
    let selection = state.store.agent_runtime_selection(&agent).await.unwrap();
    assert_eq!(json!(selection), plan["source"]);
    assert!(launcher.requests().is_empty());
}

/// Or while it is stopped, before the launch.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn a_background_session_that_starts_after_the_stop_keeps_the_target_from_starting() {
    // A refusal is looked at again, as it may be the launch's own target.
    for (clear_lists, launches, lists) in [(9, 1, "xxx"), (2, 0, "xxxxx")] {
        let conversation = BackgroundConversation::new();
        let (root, _destination, mut state, launcher) =
            conversation.setup(vec![LaunchOutcome::Succeed]).await;
        let count = root.path().join("lists.count");
        background_claude(
            root.path(),
            &mut state,
            &format!(
                "if [ \"$(wc -c < '{}')\" -gt {clear_lists} ]; then echo '{}'; else echo '[]'; fi",
                count.display(),
                conversation.entry("working")
            ),
        );
        let plan = preview(&state, "late-background-claude").await.unwrap()["plan"].clone();
        write_provider_inspection(
            &state,
            "claude",
            &conversation.0,
            "exited",
            Some(&plan),
            None,
        );
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
        let applied = apply(&state, plan).await;
        assert_eq!(applied.is_ok(), launches == 1, "{:?}", applied.err());
        assert_eq!(
            fs::read_to_string(&count).unwrap(),
            lists,
            "preview, apply and launch"
        );
        assert_eq!(launcher.requests().len(), launches);
    }
}

/// A client asks before it offers a move, and hears the preview's own refusal
/// (#3893). A version that can't be read is no reason to withhold the move.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "background sessions aren't seen yet (#1954)")]
async fn a_claude_terminal_says_before_a_preview_that_its_version_cannot_move() {
    for (script, refusal) in [
        ("printf '2.1.223 (Claude Code)\\n'", Value::Null),
        ("printf '2.1.285 (Claude Code)\\n'", Value::Null),
        (
            "printf '2.1.222 (Claude Code)\\n'",
            json!("agent_project_move_provider_version_unsupported"),
        ),
        ("sleep 10", Value::Null),
        ("exit 1", Value::Null),
        ("echo unknown", Value::Null),
    ] {
        let (root, _destination, state, launcher) = setup_provider(Vec::new(), "claude").await;
        write_fixture_executable(
            root.path().join("codex-fixture"),
            format!("#!/bin/sh\n{script}\n"),
        );
        assert_eq!(availability(&state).await, refusal, "{script}");
        assert!(launcher.requests().is_empty());
    }
    let (root, _destination, state, _) = setup_provider(Vec::new(), "claude").await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nprintf '2.1.222 (Claude Code)\\n'\n",
    );
    let changing = state
        .agent_operations
        .acquire(&AgentIdV1::new("coordinator-1").unwrap())
        .await;
    assert_eq!(availability(&state).await, Value::Null, "it is changing");
    drop(changing);
    let (root, _destination, state, _) = setup_provider(Vec::new(), "codex").await;
    write_fixture_executable(root.path().join("codex-fixture"), "#!/bin/sh\nexit 1\n");
    assert_eq!(
        availability(&state).await,
        Value::Null,
        "codex has no range"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn concurrent_asks_whether_an_agent_can_move_share_one_version_probe() {
    let (root, _destination, state, _) = setup_provider(Vec::new(), "claude").await;
    let probes = root.path().join("probes");
    write_fixture_executable(
        root.path().join("codex-fixture"),
        format!(
            "#!/bin/sh\nprintf x >> '{}'\nprintf '2.1.222 (Claude Code)\\n'\n",
            probes.display()
        ),
    );
    let refusal = json!("agent_project_move_provider_version_unsupported");
    let answers = tokio::join!(
        availability(&state),
        availability(&state),
        availability(&state)
    );
    assert_eq!(answers, (refusal.clone(), refusal.clone(), refusal));
    assert_eq!(fs::read_to_string(probes).unwrap(), "x");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn installed_launch_wrappers_keep_the_project_move_in_the_provider_argv() {
    for provider in ["claude", "codex"] {
        let (root, destination, mut state, launcher) =
            setup_provider(vec![LaunchOutcome::Succeed], provider).await;
        let fixture = root.path().join("codex-fixture");
        write_fixture_executable(
            &fixture,
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '2.1.223 (Claude Code)\\n'; else printf '%s\\n' \"$@\"; fi\n",
        );
        let integration = if provider == "claude" {
            dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
                path: "/fixture/managed-claude-settings.json".into(),
            }
        } else {
            let wrapper = root.path().join("managed-codex-native.sh");
            write_fixture_executable(&wrapper, "#!/bin/sh\nexec \"$@\"\n");
            dure_app::ProviderRuntimeIntegrationV1::CommandWrapper {
                path: wrapper.to_str().unwrap().into(),
            }
        };
        state.agent_providers = Arc::new(provider_extension::test_installed_provider_registry(
            provider,
            fixture.to_str().unwrap(),
            integration,
        ));
        let plan = preview(&state, &format!("{provider}-installed-move"))
            .await
            .unwrap()["plan"]
            .clone();
        write_provider_inspection(&state, provider, CONVERSATION, "exited", Some(&plan), None);
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
        apply(&state, plan).await.unwrap();
        let requests = launcher.requests();
        assert_eq!(requests.len(), 1);
        let output = std::process::Command::new(&requests[0].provider_executable)
            .args(&requests[0].provider_arguments)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{provider}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = String::from_utf8(output.stdout).unwrap();
        let argv = argv.lines().collect::<Vec<_>>();
        let destination = dunce::canonicalize(destination.path()).unwrap();
        let expected = if provider == "claude" {
            ["--resume", CONVERSATION]
        } else {
            ["--cd", destination.to_str().unwrap()]
        };
        assert!(
            argv.windows(2).any(|pair| pair == expected),
            "{provider} argv: {argv:?}"
        );
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
mod chat_move;
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
mod occupied_target;
pub(super) use source_busy::write_restart_inspection_for;
mod source_busy;
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
mod structured;
