use super::*;
use hmux_client::{
    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostRecipe, ManagedRehostReplacement,
    ManagedRehostRequest, ManagedRehostResolution, ManagedSessionRehoster, PermissionMode,
    TerminalEnvironment,
};

mod account_switch;
pub(super) use account_switch::record_in_session_settings;
mod deferred_resume;
mod resume_all;

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn native_rehost_publication_uses_real_hmux() {
    publication_uses_real_hmux(false).await;
    publication_uses_real_hmux(true).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; verifies exact Resume during Admitted (#2381)"]
async fn exact_resume_during_admitted_transition_uses_real_hmux() {
    use hmux_client::{
        ManagedCreateAdvanceResolution, ManagedCreateRequest, ManagedSessionCreator,
        ProviderConversationIdentitySeed,
    };

    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let starts = root.path().join("provider-starts");
    let provider = root.path().join("codex-fixture");
    write_fixture_executable(
        &provider,
        format!(
            "#!/bin/sh\nprintf 'started\\n' >> '{}'\nexec sleep 120\n",
            starts.display()
        ),
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("real-hmux-admitted-resume-agent").unwrap();
    let source = launch(&state, &hmux, "real-hmux-admitted-resume-source").await;
    wait_for_provider_starts(&starts, 1).await;
    bind_source(&state, &agent_id, &source).await;

    // Admit an immediate non-deferred transition at rev 1 (matching an in-flight
    // account switch whose source has not yet stopped).
    let source_selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let admitted_operation = OperationIdV1::new("real-hmux-admitted-switch").unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: admitted_operation.clone(),
            idempotency_key: "real-hmux-admitted-switch-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                CONVERSATION,
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-next".into(),
                credential_generation: Some("gen-next".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    // Perform a real exact Resume replacement on the live Hmux Host while the
    // transition is Admitted.
    let default_env = provider_credential_profile::native_provider_state_environment(
        &ProviderIdV1::new("codex").unwrap(),
        None,
    )
    .unwrap();
    let create_request = ManagedCreateRequest::new(
        &hmux.requests()[0].launch_idempotency_key,
        &source.session_id,
        &source.workspace_id,
        source.provider_id.as_str(),
        PermissionMode::Default,
        &hmux.root,
        vec![
            provider.to_str().unwrap().into(),
            "resume".into(),
            CONVERSATION.into(),
        ],
        24,
        80,
    )
    .unwrap()
    .with_conversation_identity(
        ProviderConversationIdentitySeed::new("codex", CONVERSATION).unwrap(),
    )
    .unwrap()
    .with_provider_state_environment(default_env)
    .unwrap();
    let resumed = ManagedSessionCreator::new(&state.hmux_identity.runtime_executable_path)
        .with_discovery_root(&hmux.discovery)
        .replace_current_and_advance(create_request)
        .unwrap();
    let (ManagedCreateAdvanceResolution::Advanced(created)
    | ManagedCreateAdvanceResolution::Current(created)) = resumed
    else {
        panic!("real Hmux exact Resume must produce a Ready target");
    };
    let target = created.session().descriptor().clone();
    assert_eq!(target.lifecycle, hmux_client::SessionLifecycle::Ready);
    assert_ne!(target.session_id, source.session_id);
    wait_for_provider_starts(&starts, 2).await;

    let body = json!({
        "schemaVersion": 1,
        "agentId": agent_id,
        "operationId": created.receipt().idempotency_key(),
        "providerId": "codex",
        "targetCredential": { "kind": "provider_default" },
        "providerConversationRef": CONVERSATION,
        "permissionMode": "default",
        "launchIdempotencyKey": created.receipt().idempotency_key(),
        "target": {
            "sessionId": target.session_id,
            "workspaceId": target.workspace_id,
            "runnerPrincipal": target.runner_principal,
            "runnerInstance": target.runner_instance,
            "channelEpoch": target.channel_epoch,
            "hostInstanceId": target.host_instance_id,
            "terminalEpoch": target.terminal_epoch,
        },
    });
    let published = agent_runtime_native_rehost::apply_resume(
        &state,
        serde_json::from_value(body.clone()).unwrap(),
    )
    .await
    .expect("exact Resume must supersede the Admitted transition on a real Host");
    assert_eq!(
        agent_runtime_native_rehost::apply_resume(&state, serde_json::from_value(body).unwrap())
            .await
            .unwrap(),
        published
    );
    let published_json = serde_json::to_value(&published).unwrap();
    assert_eq!(published_json["selectionRevision"], 2);
    assert_eq!(
        published_json["authority"]["authority"]["binding"]["sessionId"],
        target.session_id
    );

    let retired = state
        .store
        .agent_runtime_transition(&admitted_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired.state, AgentRuntimeTransitionStateV1::Superseded);
    assert_eq!(retired.journal_revision, 2);
    assert_eq!(
        retired
            .superseded_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
        Some(created.receipt().idempotency_key())
    );
    assert_eq!(inspect(&state, &agent_id).await["state"], "stable");
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 2);

    let target_gen = WorkflowSessionGenerationV1 {
        session_id: target.session_id,
        workspace_id: target.workspace_id,
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: target.runner_principal,
        runner_instance: target.runner_instance,
        channel_epoch: target.channel_epoch,
        host_instance_id: target.host_instance_id,
        terminal_epoch: target.terminal_epoch,
    };
    hmux.stop(&target_gen);
}

/// Claude as `executable`, with the settings file a launch on another account
/// adds to.
fn claude_with_settings(root: &Path, executable: &Path) -> Arc<dure_app::AgentProviderRegistry> {
    let settings_file = root.join("managed-claude-settings.json");
    fs::write(&settings_file, b"{}\n").unwrap();
    fs::set_permissions(&settings_file, fs::Permissions::from_mode(0o600)).unwrap();
    Arc::new(provider_extension::test_integrated_provider_registry(
        "claude",
        executable.to_str().unwrap(),
        dure_app::ProviderRuntimeIntegrationV1::SettingsFile {
            path: settings_file.to_str().unwrap().into(),
        },
        None,
    ))
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; verifies stuck writer-conflict account switch recovery (#2381)"]
async fn stuck_writer_conflict_account_switch_recovers_on_real_hmux() {
    use hmux_client::{
        AgentRuntimeActivity, AgentRuntimeAttention, ManagedCreateAdvanceResolution,
        ManagedCreateRequest, ManagedSessionCreator, ProviderConversationIdentitySeed,
    };

    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let starts = root.path().join("provider-starts");
    let config_log = root.path().join("provider-config-dir");
    let provider = root.path().join("claude-fixture");
    write_fixture_executable(
        &provider,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CLAUDE_CONFIG_DIR\" > '{}'\nprintf 'started\\n' >> '{}'\nexec sleep 120\n",
            config_log.display(),
            starts.display(),
        ),
    );
    state.agent_providers = claude_with_settings(root.path(), &provider);
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_platform_home(
            root.path().to_path_buf(),
            std::env::var_os("HOME").map(PathBuf::from),
            Arc::clone(&state.store),
        ),
    );
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    for dir in ["claude-account-a", "claude-account-b"] {
        let path = accounts.join(dir);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let account_a = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-a".into(),
                profile_directory_name: "claude-account-a".into(),
            },
        )
        .await
        .unwrap();
    let account_b = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "claude-account-b".into(),
            },
        )
        .await
        .unwrap();
    let account_a_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-a".into(),
        credential_generation: Some(account_a.credential_generation.clone()),
    };
    let account_b_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some(account_b.credential_generation.clone()),
    };
    let claude = ProviderIdV1::new("claude").unwrap();
    let account_a_env = state
        .credential_profiles
        .prepare_for_launch(&claude, &account_a_profile)
        .await
        .unwrap()
        .environment();
    let repository = crate::workspace_git::tests::repository().await;
    let repo_root = repository.path().canonicalize().unwrap();
    let repo_root_text = repo_root.to_str().unwrap().to_owned();
    let project_id = ProjectIdV1::new("project-claude-writer-conflict").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-claude-writer-conflict").unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: repo_root_text.clone(),
            display_name: "Claude writer-conflict repo".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: repo_root_text.clone(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("real-hmux-writer-conflict-agent").unwrap();
    let source = state
        .credential_aware_workflow_launcher
        .launch_with_provider_state(
            WorkflowSessionLaunchRequestV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                launch_idempotency_key: "real-hmux-claude-source".into(),
                session_id: "real-hmux-claude-source".into(),
                workspace_id: workspace_id.as_str().into(),
                provider_id: claude.clone(),
                provider_conversation_ref: Some(CONVERSATION.into()),
                permission_mode: ProviderPermissionModeV1::Default,
                provider_executable: provider.to_str().unwrap().into(),
                provider_arguments: vec!["--resume".into(), CONVERSATION.into()],
                provider_resume: None,
                initial_prompt: None,
                working_directory: repo_root_text.clone(),
                prelaunch_command: None,
                first_run_prompts: Vec::new(),
                unattended: false,
            },
            account_a_env.clone(),
            None,
        )
        .await
        .unwrap()
        .session;
    wait_for_provider_starts(&starts, 1).await;

    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: workspace_id.clone(),
            provider_id: claude.clone(),
            display_name: "Claude writer-conflict fixture".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: source.session_id.clone(),
            provider_conversation_id: Some(CONVERSATION.into()),
            credential_reference_id: Some("account-a".into()),
            binding_generation: 1,
            bound_at_ms: 10,
        },
        runtime_workspace_id: source.workspace_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: source.runner_instance.clone(),
        channel_epoch: source.channel_epoch.clone(),
        host_instance_id: source.host_instance_id.clone(),
        terminal_epoch: source.terminal_epoch.clone(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let source_selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: claude.clone(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: account_a_profile.clone(),
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source_selection)
        .await
        .unwrap();

    // Perform a real managed_replace_current_v1 replacement on the real Hmux Host
    // without publishing it to the control plane, then park RepairRequired with
    // hmux_managed_conversation_writer_conflict pointing at the stale source.
    let replace_request = ManagedCreateRequest::new(
        &hmux.requests()[0].launch_idempotency_key,
        &source.session_id,
        &source.workspace_id,
        "claude",
        PermissionMode::Default,
        &repo_root,
        vec![
            provider.to_str().unwrap().into(),
            "--resume".into(),
            CONVERSATION.into(),
        ],
        24,
        80,
    )
    .unwrap()
    .with_conversation_identity(
        ProviderConversationIdentitySeed::new("claude", CONVERSATION).unwrap(),
    )
    .unwrap()
    .with_provider_state_environment(account_a_env)
    .unwrap();
    let resumed = ManagedSessionCreator::new(&state.hmux_identity.runtime_executable_path)
        .with_discovery_root(&hmux.discovery)
        .replace_current_and_advance(replace_request)
        .unwrap();
    let (ManagedCreateAdvanceResolution::Advanced(created)
    | ManagedCreateAdvanceResolution::Current(created)) = resumed
    else {
        panic!("real Hmux replacement must produce a Ready session");
    };
    let resumed_desc = created.session().descriptor().clone();
    assert_ne!(resumed_desc.session_id, source.session_id);
    wait_for_provider_starts(&starts, 2).await;
    let resumed_live = WorkflowSessionGenerationV1 {
        session_id: resumed_desc.session_id.clone(),
        workspace_id: resumed_desc.workspace_id.clone(),
        provider_id: claude.clone(),
        runner_principal: resumed_desc.runner_principal.clone(),
        runner_instance: resumed_desc.runner_instance.clone(),
        channel_epoch: resumed_desc.channel_epoch.clone(),
        host_instance_id: resumed_desc.host_instance_id.clone(),
        terminal_epoch: resumed_desc.terminal_epoch.clone(),
    };
    state_reporter::report(
        &hmux,
        &resumed_live,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );

    let stuck_operation = OperationIdV1::new("real-hmux-stuck-writer-conflict").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: stuck_operation.clone(),
            idempotency_key: "real-hmux-stuck-writer-conflict-key".into(),
            source: source_selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                CONVERSATION,
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: account_b_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: stuck_operation.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: stuck_operation.clone(),
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "hmux_managed_conversation_writer_conflict",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    // Retrying the account switch to account-b must self-heal from the real
    // Host's managed_replace_current_v1 journal, stop resumed_live, and launch
    // account-b cleanly on the real Host.
    let switch_body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: Some(stuck_operation.clone()),
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(account_b_profile),
        target_launch_selection: None,
        target_provider_id: None,
    };
    let switched = agent_runtime_transition_apply::apply(
        &state,
        "real-hmux-recover-and-switch-to-b",
        switch_body.clone(),
    )
    .await
    .expect("stuck writer-conflict switch must self-heal and switch to account-b on a real Host");
    let replayed = agent_runtime_transition_apply::apply(
        &state,
        "real-hmux-recover-and-switch-to-b",
        switch_body,
    )
    .await
    .expect("replaying the exact converged switch attempt must succeed idempotently");
    assert_eq!(replayed, switched);
    let switched_json = serde_json::to_value(&switched).unwrap();
    assert_eq!(switched_json["selectionRevision"], 3, "{switched_json}");
    assert_eq!(
        switched_json["executionProfile"]["reference_id"], "account-b",
        "{switched_json}"
    );
    wait_for_provider_starts(&starts, 3).await;
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 3);
    assert_eq!(
        hmux.session(&resumed_live).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    let launched_config = fs::read_to_string(&config_log).unwrap();
    assert!(
        launched_config.contains("claude-account-b"),
        "switched provider must run under account-b's folder: {launched_config}"
    );
    let retired = state
        .store
        .agent_runtime_transition(&stuck_operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired.state, AgentRuntimeTransitionStateV1::Superseded);
    assert!(
        retired
            .superseded_by_operation_id
            .as_ref()
            .is_some_and(|op| op.as_str().starts_with("managed-replacement-")),
        "{retired:?}"
    );
    let observation = inspect(&state, &agent_id).await;
    assert_eq!(observation["state"], "stable");
    assert_eq!(
        observation["receipt"]["executionProfile"]["reference_id"],
        "account-b"
    );

    let final_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let final_gen =
        WorkflowSessionGenerationV1::from_checkpoint_authority(&final_authority, &claude);
    hmux.stop(&final_gen);
}

async fn publication_uses_real_hmux(automatic: bool) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let starts = root.path().join("provider-starts");
    let provider = root.path().join("codex-fixture");
    write_fixture_executable(
        &provider,
        format!(
            "#!/bin/sh\nprintf 'started\\n' >> '{}'\nexec sleep 120\n",
            starts.display()
        ),
    );
    let hmux = RealHmux::install(root, &mut state);
    let native_launcher = Arc::clone(&state.credential_aware_workflow_launcher);
    let agent_id = AgentIdV1::new("native-publication-agent").unwrap();
    let source = launch(&state, &hmux, "native-publication-source").await;
    wait_for_provider_starts(&starts, 1).await;
    bind_source(&state, &agent_id, &source).await;
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let rehost = ManagedRehostRequest::new(
        "native-publication-operation",
        &source.session_id,
        &source.workspace_id,
        &source.runner_principal,
        &source.runner_instance,
        source.channel_epoch.parse().unwrap(),
        &source.host_instance_id,
        &source.terminal_epoch,
        true,
    )
    .unwrap()
    .with_replacement(
        ManagedRehostReplacement::new(
            "codex",
            PermissionMode::Default,
            &hmux.root,
            24,
            80,
            TerminalEnvironment::default(),
            None,
            ProviderStateEnvironment::default(),
            ManagedRehostRecipe::new(
                vec![
                    provider.to_str().unwrap().into(),
                    "resume".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                None,
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let receipt = ManagedSessionRehoster::new(&runtime, &hmux.root)
        .with_discovery_root(&hmux.discovery)
        .rehost(rehost)
        .unwrap();
    let target = replacement_session(&receipt);
    let before = hmux.session(&target);
    wait_for_provider_starts(&starts, 2).await;
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 2);
    assert_eq!(receipt.conversation_id(), Some(CONVERSATION));
    // Native execution is complete. Publication has no authority to invoke it again.
    let invoked = hmux.root.join("publication-invoked-runtime");
    let unavailable_runtime = hmux.root.join("unavailable-runtime");
    write_fixture_executable(
        &unavailable_runtime,
        format!(
            "#!/bin/sh\nprintf invoked > '{}'\nexit 91\n",
            invoked.display()
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &unavailable_runtime,
        &hmux.discovery,
    )
    .unwrap();
    let database = hmux.root.join("application-state.sqlite3");
    // The direct-dispatch fixture uses a non-serving database/descriptor. Give
    // the real transport a coherent canonical service without relaxing admission.
    let original = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(hmux.root.join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("VACUUM INTO ?1")
        .bind(database.to_str().unwrap())
        .execute(&original)
        .await
        .unwrap();
    original.close().await;
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (mut state, _) = reopen_fixture_service_state(&state, &database).await;
    state.descriptor.database_path = database.clone();
    publish_fixture_descriptor(&mut state);
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&database),
    )
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_native_publication BEFORE UPDATE ON agent_runtime_selections
        BEGIN SELECT RAISE(ABORT, 'fault-injected publication'); END",
    )
    .execute(&fault_pool)
    .await
    .unwrap();
    let state = publication_state(state);
    let server = PublicationServer::start(Arc::clone(&state));
    let failed = publish_cli(Arc::clone(&state), &hmux.root, &agent_id, &receipt).await;
    assert_eq!(failed["ok"], false);
    assert_eq!(
        failed["error"]["remoteCode"],
        "agent_runtime_native_rehost_store_failed"
    );
    assert_eq!(failed["nativeExecution"], "not_requested");
    assert!(!invoked.exists());
    assert!(before.same_generation(&hmux.session(&target)));
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        source.session_id
    );
    sqlx::query("DROP TRIGGER fail_native_publication")
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;
    drop(server);
    let (recovered, _) = reopen_fixture_service_state(&state, &database).await;
    let recovered = publication_state(recovered);
    let server = PublicationServer::start(Arc::clone(&recovered));
    if automatic {
        recovered
            .runtime_idle
            .configure(
                &recovered,
                serde_json::from_value(json!({
                    "schemaVersion": 1, "expectedRevision": 0,
                    "policy": {"mode": "enabled", "afterMs": 86400000},
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let status = observe_automatic_publication(Arc::clone(&recovered)).await;
        assert!(!invoked.exists(), "Publication invoked the native runtime");
        assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 2);
        assert!(before.same_generation(&hmux.session(&target)));
        assert_eq!(
            recovered
                .store
                .agent_checkpoint_binding_authority(&agent_id)
                .await
                .unwrap()
                .unwrap()
                .binding
                .session_id,
            target.session_id,
            "The idle coordinator inspected a retired source instead of its completed successor: {status}"
        );
        assert_eq!(inspect(&recovered, &agent_id).await["state"], "stable");
        let selection = recovered
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let authority = recovered
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap();
        {
            let _guard = recovered.agent_operations.acquire(&agent_id).await;
            assert!(
                !agent_runtime_native_rehost::request::publish_completed_successor_locked(
                    &recovered, &selection, &authority,
                )
                .await
                .unwrap(),
                "No lineage must not invent a successor"
            );
            let mut stale = authority.clone();
            stale.host_instance_id = "different-host".into();
            assert_eq!(
                agent_runtime_native_rehost::request::publish_completed_successor_locked(
                    &recovered, &selection, &stale,
                )
                .await
                .unwrap_err()
                .code,
                "agent_runtime_native_rehost_conflict"
            );
        }

        // Leave two more completed edges unpublished. The coordinator must
        // publish the final target once, not replay either native operation.
        let mut latest = target;
        for index in 0..2 {
            let request = ManagedRehostRequest::new(
                format!("automatic-publication-chain-{index}"),
                &latest.session_id,
                &latest.workspace_id,
                &latest.runner_principal,
                &latest.runner_instance,
                latest.channel_epoch.parse().unwrap(),
                &latest.host_instance_id,
                &latest.terminal_epoch,
                true,
            )
            .unwrap();
            let next = ManagedSessionRehoster::new(&runtime, &hmux.root)
                .with_discovery_root(&hmux.discovery)
                .rehost(request)
                .unwrap();
            latest = replacement_session(&next);
            wait_for_provider_starts(&starts, index + 3).await;
        }
        state_reporter::report(
            &hmux,
            &latest,
            hmux_client::AgentRuntimeActivity::Working,
            hmux_client::AgentRuntimeAttention::None,
            false,
        );
        let current = hmux.session(&latest);
        drop(server);
        let (reopened, _) = reopen_fixture_service_state(&recovered, &database).await;
        let reopened = publication_state(reopened);
        let _server = PublicationServer::start(Arc::clone(&reopened));
        for _ in 0..2 {
            let status = observe_automatic_publication(Arc::clone(&reopened)).await;
            assert_eq!(status["agents"][0]["state"], "protected", "{status}");
            let projection = inspect(&reopened, &agent_id).await;
            assert_eq!(
                projection["receipt"]["selectionRevision"], 3,
                "{projection}"
            );
            assert_eq!(
                reopened
                    .store
                    .agent_checkpoint_binding_authority(&agent_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .binding
                    .session_id,
                latest.session_id
            );
            assert!(current.same_generation(&hmux.session(&latest)));
            assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 4);
            assert!(!invoked.exists());
        }
        // Publication is now proven not to execute the runtime. Restore the
        // exact fixture runtime for a separate natural idle-stop/wake phase.
        drop(_server);
        let (mut resumed, _) = reopen_fixture_service_state(&reopened, &database).await;
        resumed.hmux_identity = resolve_hmux_toolchain_identity(
            &resumed.hmux_identity.executable_path,
            &runtime,
            &hmux.discovery,
        )
        .unwrap();
        resumed.runtime_adapters = Arc::new(runtime_extension::local_hmux_runtime_registry(
            resumed.hmux_identity.clone(),
        ));
        resumed.credential_aware_workflow_launcher = native_launcher;
        publish_fixture_descriptor(&mut resumed);
        let resumed = publication_state(resumed);
        let _server = PublicationServer::start(Arc::clone(&resumed));
        resumed
            .runtime_idle
            .configure(
                &resumed,
                serde_json::from_value(json!({
                    "schemaVersion": 1, "expectedRevision": 1,
                    "policy": {"mode": "enabled", "afterMs": 1000},
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        state_reporter::report(
            &hmux,
            &latest,
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::None,
            true,
        );
        let mut workers = tokio::task::JoinSet::new();
        workers.spawn(agent_runtime_transition_apply::deferred::idle::run(
            Arc::clone(&resumed),
        ));
        let asleep = tokio::time::timeout(std::time::Duration::from_secs(40), async {
            loop {
                let projection = inspect(&resumed, &agent_id).await;
                if projection["deferredTarget"]["state"] == "waiting" {
                    break projection;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await;
        workers.abort_all();
        while workers.join_next().await.is_some() {}
        let asleep = asleep.unwrap_or_else(|error| {
            panic!("The recovered successor was not automatically hibernated: {error}")
        });
        assert_eq!(asleep["stage"], "source_stopped");
        RealHmux::assert_exited(&current).await;
        assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 4);
        let body = serde_json::from_value(json!({
            "schemaVersion": 1, "agentId": agent_id,
            "operationId": asleep["operationId"],
            "expectedJournalRevision": asleep["journalRevision"],
            "expectedProviderConversationRef": CONVERSATION,
        }))
        .unwrap();
        let awake = agent_runtime_transition_apply::deferred::wake(
            &resumed,
            "wake-published-successor",
            body,
        )
        .await
        .unwrap();
        let awake = serde_json::to_value(awake).unwrap();
        assert_eq!(awake["receipt"]["providerConversationRef"], CONVERSATION);
        wait_for_provider_starts(&starts, 5).await;
        assert_eq!(
            hmux.requests().len(),
            2,
            "Only the explicit wake creates a new provider"
        );
        agent_runtime_close_apply::apply(
            &resumed,
            "close-published-successor",
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id,
            },
        )
        .await
        .unwrap();
        return;
    }
    // Discard the successful client's output, then reopen the service and replay.
    let published = publish_cli(Arc::clone(&recovered), &hmux.root, &agent_id, &receipt).await;
    assert_eq!(published["ok"], true, "{published}");
    assert_eq!(published["result"]["receipt"]["selectionRevision"], 2);
    drop(server);
    let (reopened, launcher) = reopen_fixture_service_state(&recovered, &database).await;
    let reopened = publication_state(reopened);
    let _server = PublicationServer::start(Arc::clone(&reopened));
    let (left, right) = tokio::join!(
        publish_cli(Arc::clone(&reopened), &hmux.root, &agent_id, &receipt),
        publish_cli(Arc::clone(&reopened), &hmux.root, &agent_id, &receipt),
    );
    for replay in [left, right] {
        assert_eq!(replay["ok"], true, "{replay}");
        assert_eq!(replay["result"], published["result"]);
    }
    assert!(!invoked.exists());
    assert!(launcher.requests().is_empty());
    assert_eq!(hmux.requests().len(), 1);
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 2);
    let after = hmux.session(&target);
    assert!(before.same_generation(&after));
    assert_eq!(before.provider_process, after.provider_process);
    assert_eq!(after.lifecycle, hmux_client::SessionLifecycle::Ready);
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    assert_eq!(
        reopened
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        target.session_id,
    );
    // A name is only an initial selector. Its stale session projection cannot
    // replace the backend source, and preview cannot execute the runtime.
    let (succeeded, preview) = run_cli(
        &reopened,
        &hmux.root,
        &[
            "hmux",
            "rehost",
            "--name",
            "worker",
            "--backend",
            "fixture",
            "--json",
        ],
        Some(
            json!({"agents": [{"id": agent_id, "name": "worker", "sessionId": source.session_id}]}),
        ),
        None,
    )
    .await;
    assert!(succeeded, "{preview}");
    assert_eq!(preview["state"], "preview");
    assert_eq!(preview["nativeExecution"], "not_requested");
    assert_eq!(
        preview["continuation"]["sourceSessionId"],
        target.session_id
    );
    assert!(!invoked.exists());
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 2);

    // Explicitly execute the saved continuation after the name points elsewhere.
    // A later old publication must not move this next generation back or restart it.
    let args: Vec<&str> = preview["continuation"]["start"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let (succeeded, next) = run_cli(
        &reopened,
        &hmux.root,
        &args,
        Some(json!({"agents": [{"id": "different-agent", "name": "worker", "sessionId": "unrelated"}]})),
        Some(&runtime),
    )
    .await;
    assert!(succeeded, "{next}");
    let next: hmux_client::ManagedRehostReceipt = serde_json::from_value(next).unwrap();
    let latest = replacement_session(&next);
    wait_for_provider_starts(&starts, 3).await;
    let latest_process = hmux.session(&latest);
    let latest_publication = publish_cli(Arc::clone(&reopened), &hmux.root, &agent_id, &next).await;
    assert_eq!(latest_publication["ok"], true, "{latest_publication}");
    assert_eq!(
        latest_publication["result"]["receipt"]["selectionRevision"],
        3
    );
    let stale = publish_cli(Arc::clone(&reopened), &hmux.root, &agent_id, &receipt).await;
    assert_eq!(stale["ok"], false, "{stale}");
    assert_eq!(
        stale["error"]["remoteCode"],
        "agent_runtime_native_rehost_conflict"
    );
    assert_eq!(
        reopened
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .session_id,
        latest.session_id
    );
    assert_eq!(
        reopened
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        3
    );
    assert!(latest_process.same_generation(&hmux.session(&latest)));
    assert_eq!(
        latest_process.provider_process,
        hmux.session(&latest).provider_process
    );
    assert_eq!(fs::read_to_string(&starts).unwrap().lines().count(), 3);
    assert!(!invoked.exists());
    hmux.stop(&latest);
}

async fn observe_automatic_publication(state: Arc<ServiceState>) -> Value {
    let previous = serde_json::to_value(state.runtime_idle.inspect().await).unwrap();
    let mut workers = tokio::task::JoinSet::new();
    workers.spawn(agent_runtime_transition_apply::deferred::idle::run(
        Arc::clone(&state),
    ));
    let sampled = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let status = serde_json::to_value(state.runtime_idle.inspect().await).unwrap();
            if !status["observedAtMs"].is_null()
                && status["observedAtMs"] != previous["observedAtMs"]
                && !status["agents"].as_array().unwrap().is_empty()
            {
                break status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    workers.abort_all();
    while workers.join_next().await.is_some() {}
    sampled.expect("The actual idle coordinator did not publish its first scan")
}

fn replacement_session(receipt: &hmux_client::ManagedRehostReceipt) -> WorkflowSessionGenerationV1 {
    let resolution = ManagedRehostResolution::from_receipts(
        receipt.operation_id(),
        receipt.source_stop_receipt(),
        receipt.replacement_receipt(),
    )
    .unwrap();
    let generation = resolution.current_generation();
    WorkflowSessionGenerationV1 {
        session_id: generation.session_id().into(),
        workspace_id: generation.workspace_id().into(),
        provider_id: ProviderIdV1::new(receipt.replacement_receipt().provider_id()).unwrap(),
        runner_principal: generation.runner_principal().into(),
        runner_instance: generation.runner_instance().into(),
        channel_epoch: generation.channel_epoch().to_string(),
        host_instance_id: generation.host_instance_id().into(),
        terminal_epoch: generation.terminal_epoch().into(),
    }
}

async fn publish_cli(
    state: Arc<ServiceState>,
    root: &std::path::Path,
    agent_id: &AgentIdV1,
    receipt: &hmux_client::ManagedRehostReceipt,
) -> Value {
    let (succeeded, report) = run_cli(
        &state,
        root,
        &[
            "hmux",
            "rehost",
            "publish",
            agent_id.as_str(),
            "--from-session",
            receipt.source_stop_receipt().session_id(),
            "--workspace",
            receipt.source_stop_receipt().workspace_id(),
            "--operation-id",
            receipt.operation_id(),
            "--backend",
            "fixture",
            "--json",
        ],
        None,
        None,
    )
    .await;
    assert_eq!(succeeded, report["ok"].as_bool().unwrap());
    report
}

pub(super) async fn run_cli(
    state: &ServiceState,
    root: &std::path::Path,
    args: &[&str],
    registry: Option<Value>,
    runtime: Option<&std::path::Path>,
) -> (bool, Value) {
    let client = tempfile::tempdir_in(root).unwrap();
    let socket = &state.descriptor.socket_path;
    let profiles = client.path().join("backend-profiles.json");
    fs::write(&profiles, serde_json::to_vec(&json!({
        "schemaVersion": 1, "kind": "dure.backend_profiles", "profiles": [{
            "id": "fixture", "default": true,
            "transport": { "kind": "local", "endpoint": { "kind": "unix_socket", "path": socket } },
            "auth": { "kind": "peer" }, "trust": { "kind": "local_peer" },
            "expected": {
                "backendId": state.descriptor.backend_id, "generation": state.descriptor.generation,
                "protocol": { "minimum": { "major": 1, "minor": 0 }, "maximum": { "major": 1, "minor": 0 } },
                "capabilities": ["agent_runtime.native_rehost.reconcile", "agent_runtime.projection.inspect", "agent_runtime.hibernate", "agent_runtime.wake", "agent_runtime.transition", "agent_runtime.transition.only_if_ended.v1", "agent_runtime.conversation.resolve.v1", "agent_runtime.native_session.resolve.v1", "agent_runtime.stake.inspect.v1", "agent_runtime.stop", "account_recovery.v1", "agent_spawn.list", "agent_spawn.preview.v2", "agent_spawn.apply", "agent_spawn.status"],
            }, "deadlineMs": 15000,
        }],
    })).unwrap()).unwrap();
    fs::set_permissions(profiles, fs::Permissions::from_mode(0o600)).unwrap();
    if let Some(registry) = &registry {
        fs::write(
            client.path().join("agents.json"),
            serde_json::to_vec(registry).unwrap(),
        )
        .unwrap();
    }
    let mut command = tokio::process::Command::new("node");
    command
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../cli/dure.mjs"))
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", client.path())
        .env("DURE_HOME", client.path())
        .env("DURE_APP_CHANNEL", "stable")
        .env("DURE_HMUX_BIN", client.path().join("must-not-execute-hmux"))
        .current_dir(client.path())
        .kill_on_drop(true);
    if let Some(runtime) = runtime {
        // A Host this starts keeps its socket under HOME and outlives the
        // command, so HOME outlives it too.
        command
            .env("HOME", root)
            .env("DURE_HMUX_BIN", &state.hmux_identity.executable_path)
            .env("HMUX_RUNTIME", runtime)
            .env("HMUX_DISCOVERY_ROOT", &state.hmux_identity.discovery_root);
        if let Some(control_plane) = std::env::var_os("DURE_QA_CONTROL_PLANE_BIN") {
            command.env("DURE_CONTROL_PLANE_BIN", control_plane);
        }
    }
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .expect("CLI request did not complete");
    let output = output.unwrap();
    let response = if !output.stdout.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    let report: Value = serde_json::from_slice(response).unwrap_or_else(|error| {
        panic!(
            "CLI request returned invalid JSON: {error}: {}",
            String::from_utf8_lossy(response)
        )
    });
    assert!(!client.path().join("server.json").exists());
    let observed = fs::read(client.path().join("agents.json"))
        .ok()
        .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap());
    assert_eq!(observed, registry);
    (output.status.success(), report)
}

pub(super) struct PublicationServer {
    task: tokio::task::JoinHandle<()>,
    socket: PathBuf,
}

pub(super) fn publication_state(mut state: ServiceState) -> Arc<ServiceState> {
    // Match serving capacity; the direct-dispatch fixture reserves just one slot.
    state.request_slots = Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS));
    Arc::new(state)
}

impl PublicationServer {
    pub(super) fn start(state: Arc<ServiceState>) -> Self {
        assert!(state.is_mutation_authority());
        let socket = state.descriptor.socket_path.clone();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        let task = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let state = Arc::clone(&state);
                        requests.spawn(async move { handle_connection(state, stream.into()).await.unwrap() });
                    }
                    Some(result) = requests.join_next(), if !requests.is_empty() => { result.unwrap(); }
                }
            }
        });
        Self { task, socket }
    }
}

impl Drop for PublicationServer {
    fn drop(&mut self) {
        self.task.abort();
        fs::remove_file(&self.socket).unwrap();
    }
}

pub(super) fn publish_fixture_descriptor(state: &mut ServiceState) {
    let identity = &state.hmux_identity;
    let descriptor = &mut state.descriptor;
    descriptor.hmux_executable_path = Some(identity.executable_path.clone());
    descriptor.hmux_executable_device = Some(identity.executable_device.clone());
    descriptor.hmux_executable_inode = Some(identity.executable_inode.clone());
    descriptor.hmux_executable_size = Some(identity.executable_size.clone());
    descriptor.hmux_executable_modified = Some(identity.executable_modified.clone());
    descriptor.hmux_executable_sha256 = Some(identity.executable_sha256.clone());
    descriptor.hmux_runtime_executable_path = Some(identity.runtime_executable_path.clone());
    descriptor.hmux_runtime_executable_device = Some(identity.runtime_executable_device.clone());
    descriptor.hmux_runtime_executable_inode = Some(identity.runtime_executable_inode.clone());
    descriptor.hmux_runtime_executable_size = Some(identity.runtime_executable_size.clone());
    descriptor.hmux_runtime_executable_modified =
        Some(identity.runtime_executable_modified.clone());
    descriptor.hmux_runtime_executable_sha256 = Some(identity.runtime_executable_sha256.clone());
    descriptor.hmux_discovery_root = Some(identity.discovery_root.clone());
    descriptor.hmux_discovery_device = Some(identity.discovery_device.clone());
    descriptor.hmux_discovery_inode = Some(identity.discovery_inode.clone());
    write_descriptor(&state.canonical_descriptor_path, descriptor).unwrap();
    assert_eq!(
        read_descriptor(&state.canonical_descriptor_path)
            .unwrap()
            .as_ref(),
        Some(&*descriptor)
    );
}

async fn wait_for_provider_starts(path: &std::path::Path, expected: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let count = match fs::read_to_string(path) {
                Ok(starts) => starts.lines().count(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
                Err(error) => panic!("fixture start marker: {error}"),
            };
            if count >= expected {
                assert_eq!(count, expected);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture provider did not reach its startup marker");
}
