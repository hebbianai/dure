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

pub(in crate::workflow_tests) fn write_restart_inspection_for(
    state: &mut ServiceState,
    provider: &str,
    runtime: Value,
    pending: bool,
    target: Option<&OperationIdV1>,
    conversation: &str,
) {
    write_restart_inspection_of(
        state,
        provider,
        runtime,
        pending,
        target,
        conversation,
        None,
    );
}

/// As `write_restart_inspection_for`, with the process the Host shows the
/// provider running in.
fn write_restart_inspection_of(
    state: &mut ServiceState,
    provider: &str,
    runtime: Value,
    pending: bool,
    target: Option<&OperationIdV1>,
    conversation: &str,
    process: Option<u32>,
) {
    let mut runtime = runtime;
    let target_state = runtime.as_object_mut().unwrap().remove("target");
    let mut agent_state = json!({"terminal_epoch": "coordinator-terminal", "revision": "3",
        "observed_through_output_seq": "9", "lifecycle": "running", "activity": "waiting",
        "attention": "none", "attention_id": null, "source": "provider_event", "turn_completed_count": "1"});
    agent_state
        .as_object_mut()
        .unwrap()
        .extend(runtime.as_object().unwrap().clone());
    let source = source_inspection(
        provider,
        "ready",
        Some(json!({
            "output_seq": "9",
            "created_unix_ms": "1",
            "provider_process": process.map(|process_id| json!({"process_id": process_id})),
            "semanticIdleMs": "120000",
            "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY,
                hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY],
            "controllerInputPending": pending,
            "agentRuntimeState": agent_state,
            "providerConversationIdentity": {"session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
                "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance", "channel_epoch": "1",
                "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "revision": "1",
                "observed_through_output_seq": "9", "provider_id": provider, "conversation_id": conversation, "source": "provider_event"}
        })),
    );
    let target = target.map_or(Value::Null, |operation| {
        let identity = dure_app::agent_runtime_native_launch_identity_v1(operation);
        let generation = json!({"session_id": identity.session_id, "workspace_id": "workspace-1",
            "runner_principal": "worker-runner", "runner_instance": "worker-instance", "channel_epoch": "2",
            "host_instance_id": "worker-host", "terminal_epoch": "worker-terminal", "provider_id": provider,
            "conversation_id": conversation});
        let mut target = generation.clone();
        target.as_object_mut().unwrap().extend(
            json!({"schema_version": 1, "session_class": "managed", "lifecycle": "ready", "health": "healthy",
                "output_seq": "0", "providerConversationIdentity": generation})
            .as_object()
            .unwrap()
            .clone(),
        );
        if let Some(extra) = target_state {
            target.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        }
        target
    });
    write_session_inspections(state, &source, &target);
    state.stop_patience = UNKNOWN_STOP_PATIENCE;
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}
