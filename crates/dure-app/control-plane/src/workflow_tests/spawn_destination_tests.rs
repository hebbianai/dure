use super::*;
use dure_app::AgentSpawnJournalStore;

#[tokio::test]
async fn unregistered_spawn_path_requires_explicit_project_registration() {
    let (root, state, launcher, _) = fixture(vec![]).await;
    let project_root = root.path().join("unregistered-project");
    fs::create_dir(&project_root).unwrap();
    let project_root = dunce::canonicalize(&project_root).unwrap();
    let child = project_root.join("child");
    fs::create_dir(&child).unwrap();
    let mut wire = orchestration_backend_request(&state, "project-preview", "", Value::Null);
    wire.operation = "agent_spawn.preview".into();
    wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    wire.body = json!({
        "schemaVersion": 1,
        "idempotencyKey": "unregistered-project",
        "projectPath": project_root,
        "providerId": "codex",
        "agentName": "project-registration",
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    });
    for _ in 0..2 {
        let failure = dispatch(&state, &wire).await.unwrap_err();
        assert_eq!(failure.code, "agent_spawn_project_not_found");
        assert_eq!(failure.disposition, BackendFailureDispositionV1::Terminal);
        assert!(
            projects_catalog(&state)
                .await
                .unwrap()
                .projections()
                .is_empty()
        );
        assert!(launcher.requests().is_empty());
    }
    let mut registration = wire.clone();
    registration.operation = "projects.register".into();
    registration.expected.required_capabilities = vec!["projects.register".into()];
    registration.body = json!({
        "schemaVersion": 1,
        "projectId": "registered-project",
        "displayName": "Registered project",
        "root": project_root,
    });
    dispatch(&state, &registration).await.unwrap();
    let preview = dispatch(&state, &wire).await.unwrap();
    assert_eq!(
        preview["receipt"]["plan"]["request"]["projectId"],
        "registered-project"
    );
    // A child directory selects the containing project and the same durable plan.
    wire.body["projectPath"] = json!(child);
    assert_eq!(dispatch(&state, &wire).await.unwrap(), preview);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Claude's integration yet (#1954)")]
async fn provider_preflight_preview_failure_names_the_refused_check_on_the_wire() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    // A host where no Dure app published the managed integration.
    state.provider_runtime_integrations =
        provider_extension::test_provider_runtime_integrations("stable", root.path().join("app"));
    let body = json!({ "providerId": "claude" });
    let wire = backend_error_body(
        agent_spawn_preview_failure(
            &state,
            &body,
            "agent_spawn_provider_preflight_failed:provider_runtime_integration_unavailable".into(),
        )
        .await,
    );
    assert_eq!(wire["code"], "agent_spawn_provider_preflight_failed");
    assert_eq!(
        wire["details"]["reasonCode"],
        "provider_runtime_integration_unavailable"
    );
    assert_eq!(wire["details"]["disposition"], "retry_same");
    // The unmet requirement and the document, relative to the Dure home,
    // tell the caller what to fix without exposing host paths.
    assert_eq!(
        wire["details"]["requirement"],
        "integration_document_missing"
    );
    assert_eq!(
        wire["details"]["integrationFile"],
        "managed-provider-integrations-v1.json"
    );
    assert!(!wire.to_string().contains(root.path().to_str().unwrap()));
    assert!(wire["details"].get("integrationFault").is_none());

    // One its backend left out also names the file, and what is wrong.
    state.provider_runtime_integrations = provider_extension::test_left_out_integrations(
        root.path().join("left-out"),
        root.path().join(".codex"),
    );
    let left_out = backend_error_body(
        agent_spawn_preview_failure(
            &state,
            &json!({ "providerId": "codex" }),
            "agent_spawn_provider_preflight_failed:provider_runtime_integration_unavailable".into(),
        )
        .await,
    );
    assert_eq!(
        left_out["details"]["requirement"],
        "integration_provider_unpublished"
    );
    assert_eq!(
        left_out["details"]["integrationFault"],
        json!({ "file": "~/.codex/config.toml", "problem": "invalid" })
    );
    assert!(!left_out.to_string().contains(root.path().to_str().unwrap()));

    // Other provider checks carry no integration detail.
    let executable = backend_error_body(
        agent_spawn_preview_failure(
            &state,
            &body,
            "agent_spawn_provider_preflight_failed:provider_executable_unavailable".into(),
        )
        .await,
    );
    assert_eq!(
        executable["details"]["reasonCode"],
        "provider_executable_unavailable"
    );
    assert!(executable["details"].get("requirement").is_none());

    // Other preview failures keep their existing projection.
    let bare = backend_error_body(
        agent_spawn_preview_failure(&state, &body, "agent_spawn_runtime_unavailable".into()).await,
    );
    assert_eq!(bare["code"], "agent_spawn_runtime_unavailable");
    assert!(bare["details"].get("reasonCode").is_none());
    for code in [
        "agent_spawn_project_not_found",
        "agent_spawn_setup_git_for_windows_missing",
    ] {
        let missing = agent_spawn_preview_failure(&state, &body, code.into()).await;
        assert_eq!(missing.disposition, BackendFailureDispositionV1::Terminal);
        assert_eq!(missing.code, code);
    }
    // One that already says in words what to do keeps its code beside them.
    let worded = BackendDispatchError::terminal("backend_project_root_writable_by_others")
        .with_message("Choose the folder in the window.");
    // What a schedule records of it, and of one that names its reason.
    let coded = worded.clone().into_coded();
    assert_eq!(coded, "backend_project_root_writable_by_others");
    let reason = "agent_spawn_provider_preflight_failed:model_selection_unsupported";
    assert_eq!(BackendDispatchError::from(reason).into_coded(), reason);
    let worded = backend_error_body(agent_spawn_preview_failure(&state, &body, worded).await);
    assert_eq!(worded["code"], "backend_project_root_writable_by_others");
    assert_eq!(worded["message"], "Choose the folder in the window.");
    assert_eq!(worded["details"]["disposition"], "terminal");
}

#[tokio::test]
async fn missing_provider_setup_preserves_the_plan_and_retries_without_duplicate_launch() {
    missing_provider_setup(false).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-provider-setup"]
async fn missing_provider_setup_uses_real_hmux() {
    missing_provider_setup(true).await;
}

async fn missing_provider_setup(native: bool) {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let executable = root.path().join("provider-installed-later");
    state.agent_providers = Arc::new(provider_extension::test_agent_provider_registry(
        executable.to_str().unwrap(),
    ));
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "provider-setup-project".into(),
        "Provider setup fixture".into(),
        dunce::canonicalize(repository.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let hmux = if native {
        Some(real_hmux::RealHmux::install(root, &mut state))
    } else {
        None
    };
    let launches = || {
        hmux.as_ref()
            .map_or_else(|| launcher.requests(), |runtime| runtime.requests())
    };
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let request = json!({
        "schemaVersion": 1,
        "idempotencyKey": "missing-provider-setup",
        "projectId": "provider-setup-project",
        "providerId": "codex",
        "agentName": "provider-setup",
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    });
    let preview = preview_agent_spawn(&state, &authority, &request)
        .await
        .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let mut wire = orchestration_backend_request(&state, "missing-provider-apply", "", Value::Null);
    wire.operation = "agent_spawn.apply".into();
    wire.expected.required_capabilities = vec!["agent_spawn.apply".into()];
    wire.body = json!({
        "schemaVersion": 1,
        "operationId": planned.operation_id,
        "planToken": planned.plan.plan_token,
        "expectedLastSequence": planned.last_sequence,
        "prompt": null,
    });
    let failure = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(failure.code, "agent_spawn_provider_unavailable");
    assert_eq!(failure.disposition, BackendFailureDispositionV1::RetrySame);
    assert_eq!(
        failure.details,
        Some(json!({"reasonCode": "provider_executable_not_found"}))
    );
    assert!(launches().is_empty());
    assert!(
        state
            .store
            .agent(&planned.plan.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state
            .store
            .workspace(&planned.plan.workspace_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        preview_agent_spawn(&state, &authority, &request)
            .await
            .unwrap(),
        preview
    );
    let reopened = SqliteDomainStore::open(&state.descriptor.database_path)
        .await
        .unwrap();
    assert_eq!(
        reopened
            .agent_spawn_receipt(&planned.operation_id)
            .await
            .unwrap()
            .unwrap(),
        planned
    );

    // Repair only the owned fixture executable; neither the plan nor the request changes.
    let started = executable.with_extension("started");
    write_fixture_executable(
        &executable,
        "#!/bin/sh\nprintf 'started\\n' >> \"$0.started\"\nexec sleep 120\n",
    );
    let applied = dispatch(&state, &wire).await.unwrap();
    assert_eq!(applied["receipt"]["state"], "succeeded");
    assert_eq!(
        applied["receipt"]["operationId"],
        preview["receipt"]["operationId"]
    );
    assert_eq!(launches().len(), 1);
    // Replaying after losing the successful response must not create another process.
    assert_eq!(dispatch(&state, &wire).await.unwrap(), applied);
    assert_eq!(launches().len(), 1);
    if let Some(hmux) = hmux {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !started.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the repaired fixture executable must actually start");
        assert_eq!(fs::read_to_string(started).unwrap(), "started\n");
        let launched = hmux.requests();
        let session = hmux_client::LocalSessionCatalog::new(&hmux.discovery)
            .find(&hmux_client::SessionSelector::new(
                &launched[0].session_id,
                Some(launched[0].workspace_id.clone()),
            ))
            .unwrap();
        hmux.stop(&WorkflowSessionGenerationV1 {
            session_id: session.session_id,
            workspace_id: session.workspace_id,
            provider_id: ProviderIdV1::new(&session.provider_id).unwrap(),
            runner_principal: session.runner_principal,
            runner_instance: session.runner_instance,
            channel_epoch: session.channel_epoch,
            host_instance_id: session.host_instance_id,
            terminal_epoch: session.terminal_epoch,
        });
    }
}

#[tokio::test]
async fn existing_checkout_crosses_preview_wire_and_replays_without_recapturing_mutable_work() {
    let (_state_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let repository = crate::workspace_git::tests::repository().await;
    let project_root = dunce::canonicalize(repository.path()).unwrap();
    let reference =
        crate::workspace_git::tests::existing_checkout_tests::selected_checkout(&project_root)
            .await;
    register_project(
        &state.projects_catalog_path,
        "project-existing".into(),
        "Original project".into(),
        project_root.to_str().unwrap().into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let request = json!({
        "schemaVersion": 1,
        "idempotencyKey": "selected-existing-checkout-wire",
        "projectId": "project-existing",
        "providerId": "codex",
        "agentName": "new-agent-in-existing-checkout",
        "interactionPreference": "native_cli",
        "worktree": { "kind": "existing_checkout", "reference": reference },
        "promptDigest": null,
    });
    let preview = preview_agent_spawn(&state, &authority, &request)
        .await
        .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    assert!(
        planned
            .plan
            .request
            .provider_conversation_ref
            .as_option()
            .is_none()
    );
    let applied = apply_agent_spawn(
        &state,
        &authority,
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
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let workspace = state
        .store
        .workspace(&planned.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(workspace.project_id.as_str(), "project-existing");
    assert_eq!(workspace.root_path, reference.canonical_path);
    assert_eq!(
        workspace.base_commit_sha.as_deref(),
        Some(reference.head.as_str())
    );
    let project = state
        .store
        .project(&workspace.project_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(project.root_path, project_root.to_str().unwrap());
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].working_directory, reference.canonical_path);

    let checkout = std::path::Path::new(&reference.canonical_path);
    std::fs::write(checkout.join("untracked.txt"), "retained work\n").unwrap();
    crate::workspace_git::tests::branch_behind_head(checkout, "user/later-work").await;
    let replay = preview_agent_spawn(&state, &authority, &request)
        .await
        .unwrap();
    assert_eq!(replay["receipt"], applied["receipt"]);
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        std::fs::read_to_string(checkout.join("untracked.txt")).unwrap(),
        "retained work\n"
    );
    let mut changed = request;
    changed["worktree"]["reference"]["head"] = json!(
        crate::workspace_git::resolve_base_commit(checkout, None)
            .await
            .unwrap()
    );
    assert_eq!(
        preview_agent_spawn(&state, &authority, &changed)
            .await
            .unwrap_err()
            .code,
        "agent_spawn_idempotency_conflict"
    );
}

#[tokio::test]
async fn explicit_destination_crosses_preview_wire_and_launches_in_the_registered_checkout() {
    spawn_at_destination(false).await;
}

#[tokio::test]
async fn existing_branch_crosses_preview_wire_and_launches_at_its_own_commit() {
    spawn_at_destination(true).await;
}

async fn spawn_at_destination(existing_branch: bool) {
    let (_state_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let repository = crate::workspace_git::tests::repository().await;
    let project_root = dunce::canonicalize(repository.path()).unwrap();
    let destination = project_root.join("custom").join("work").join("feature-x");
    let expected_base = if existing_branch {
        crate::workspace_git::tests::branch_behind_head(&project_root, "agent/feature-x").await
    } else {
        crate::workspace_git::resolve_base_commit(&project_root, None)
            .await
            .unwrap()
    };
    register_project(
        &state.projects_catalog_path,
        "project-custom".into(),
        "Custom checkout fixture".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "custom-destination-wire",
            "projectId": "project-custom",
            "providerId": "codex",
            "agentName": "custom-checkout",
            "interactionPreference": "native_cli",
            "worktree": {
                "kind": "dedicated",
                "branch": "agent/feature-x",
                "branch_mode": if existing_branch { "existing" } else { "create" },
                "checkout_path": destination,
            },
            "promptDigest": null,
        }),
    )
    .await
    .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    assert_eq!(
        preview["receipt"]["plan"]["request"]["worktree"]["base_commit_sha"],
        expected_base
    );
    assert_eq!(
        preview["receipt"]["plan"]["request"]["worktree"]["checkout_path"],
        destination.to_string_lossy().as_ref()
    );
    let applied = apply_agent_spawn(
        &state,
        &authority,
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
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    assert_eq!(
        applied["receipt"]["checkoutRegistration"]["instance"]["canonicalPath"],
        destination.to_string_lossy().as_ref()
    );
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].working_directory, destination.to_string_lossy());
    assert!(destination.join(".git").is_file());
    assert_eq!(
        crate::workspace_git::resolve_base_commit(&destination, None)
            .await
            .unwrap(),
        expected_base
    );
    assert!(!project_root.join(".worktrees").join("feature-x").exists());
}

#[tokio::test]
async fn existing_branch_refuses_a_new_create_plan_before_recording_a_run() {
    let (_state_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let repository = crate::workspace_git::tests::repository().await;
    let project_root = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "project-branch-taken".into(),
        "Taken branch fixture".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let body = |idempotency_key: &str, agent_name: &str| {
        json!({
            "schemaVersion": 1,
            "idempotencyKey": idempotency_key,
            "projectId": "project-branch-taken",
            "providerId": "codex",
            "agentName": agent_name,
            "interactionPreference": "native_cli",
            "worktree": { "kind": "dedicated", "branch": "agent/feature-x" },
            "promptDigest": null,
        })
    };

    // The first Run creates the branch and launches.
    let owner = body("branch-owner", "feature-x");
    let preview = preview_agent_spawn(&state, &authority, &owner)
        .await
        .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let applied = apply_agent_spawn(
        &state,
        &authority,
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
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    assert_eq!(launcher.requests().len(), 1);

    // Its own key still replays the recorded plan although the branch now exists.
    let replayed = preview_agent_spawn(&state, &authority, &owner)
        .await
        .unwrap();
    assert_eq!(
        replayed["receipt"]["operationId"],
        preview["receipt"]["operationId"]
    );

    // A new Run asking to create the same branch is refused at preview, so no
    // second Run is recorded under the reused name and nothing launches.
    let mut wire =
        orchestration_backend_request(&state, "branch-collision-preview", "", Value::Null);
    wire.operation = "agent_spawn.preview".into();
    wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    wire.body = body("branch-collision", "feature-x");
    for _ in 0..2 {
        let failure = dispatch(&state, &wire).await.unwrap_err();
        assert_eq!(failure.code, "agent_spawn_worktree_branch_exists");
        assert_eq!(failure.disposition, BackendFailureDispositionV1::Terminal);
    }
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("branch-collision")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(launcher.requests().len(), 1);

    // Adopting the existing branch stays available.
    wire.body["worktree"]["branch_mode"] = json!("existing");
    wire.body["worktree"]["checkout_path"] = json!(project_root.join("custom/adopted"));
    let adopted = dispatch(&state, &wire).await.unwrap();
    assert_eq!(
        adopted["receipt"]["plan"]["request"]["worktree"]["branch_mode"],
        "existing"
    );
}

#[tokio::test]
async fn blocked_profile_refuses_both_launch_modes_before_a_run_is_recorded() {
    let (root, mut state, launcher, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "links".into(),
        "Links".into(),
        dunce::canonicalize(repository.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let account = root.path().join("accounts/codex-work");
    dure_private_files::create_private_folders(&account).unwrap();
    fs::create_dir(account.join("sessions")).unwrap();
    fs::write(account.join("sessions/own"), b"keep").unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "work".into(),
                profile_directory_name: "codex-work".into(),
            },
        )
        .await
        .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    for mode in ["terminal", "chat"] {
        if mode == "chat" {
            state.agent_providers =
                Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
            let mut runtimes =
                structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
            runtimes
                .register(
                    ProviderIdV1::new("codex").unwrap(),
                    Arc::new(CountingStructuredRuntime {
                        supports_new_sessions: true,
                        attach_count: Arc::new(AtomicUsize::new(0)),
                        attach_error: None,
                    }),
                )
                .unwrap();
            state.structured_runtimes = Arc::new(runtimes);
        }
        let request = json!({
            "schemaVersion": 1,
            "idempotencyKey": format!("profile-{mode}"),
            "projectId": "links",
            "providerId": "codex",
            "executionProfile": {
                "kind": "credential_reference",
                "reference_id": registered.reference_id,
                "credential_generation": registered.credential_generation,
            },
            "agentName": mode,
            "interactionPreference": (mode == "terminal").then_some("native_cli"),
            "worktree": { "kind": "dedicated", "branch": "agent/links" },
            "promptDigest": null,
        });
        let blocked = agent_spawn_preview_failure(
            &state,
            &request,
            preview_agent_spawn(&state, &authority, &request)
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(blocked.code, "credential_overlay_wrong_type");
        assert_eq!(blocked.disposition, BackendFailureDispositionV1::Terminal);
        assert_eq!(
            blocked.details,
            Some(json!({ "accountId": registered.reference_id }))
        );
        assert!(blocked.message.contains("sessions"));
        assert!(!blocked.message.contains(root.path().to_str().unwrap()));
        assert!(
            state
                .store
                .agent_spawn_receipt_by_idempotency_key(&format!("profile-{mode}"))
                .await
                .unwrap()
                .is_none(),
            "a refused start records no Run"
        );

        // A folder that blocks the links only after the Run was recorded is
        // still refused before the checkout.
        let moved = root.path().join("moved-sessions");
        fs::rename(account.join("sessions"), &moved).unwrap();
        let preview = preview_agent_spawn(&state, &authority, &request)
            .await
            .unwrap();
        fs::rename(&moved, account.join("sessions")).unwrap();
        let planned: dure_app::AgentSpawnJournalReceiptV1 =
            serde_json::from_value(preview["receipt"].clone()).unwrap();
        assert_eq!(
            matches!(
                planned.plan.launch,
                AgentSpawnLaunchPlanV1::StructuredProtocol
            ),
            mode == "chat"
        );
        let refused = apply_agent_spawn(
            &state,
            &authority,
            agent_spawn_apply::AgentSpawnApplyBody {
                schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
                operation_id: planned.operation_id.clone(),
                plan_token: planned.plan.plan_token.clone(),
                expected_last_sequence: planned.last_sequence,
                prompt: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "credential_overlay_wrong_type");
        assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
        assert_eq!(
            refused.details,
            Some(json!({ "accountId": registered.reference_id }))
        );
        assert!(refused.message.contains("sessions"));
        assert!(!refused.message.contains(root.path().to_str().unwrap()));
        assert_eq!(
            preview_agent_spawn(&state, &authority, &request)
                .await
                .unwrap(),
            preview
        );
        assert!(
            state
                .store
                .workspace(&planned.plan.workspace_id)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(launcher.requests().is_empty());
    assert_eq!(fs::read(account.join("sessions/own")).unwrap(), b"keep");
}

/// A Git listing that timed out once during the checkout is asked again: the
/// agent starts once, in one checkout, without a retry from the person.
#[tokio::test]
async fn a_git_read_that_timed_out_once_still_starts_the_agent_once() {
    let (_state_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let repository = crate::workspace_git::tests::repository().await;
    let project_root = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "project-slow-git".into(),
        "Slow Git fixture".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "slow-git-read",
            "projectId": "project-slow-git",
            "providerId": "codex",
            "agentName": "slow-git",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "dedicated", "branch": "agent/feature-x" },
            "promptDigest": null,
        }),
    )
    .await
    .unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let timed_out = Arc::new(AtomicBool::new(false));
    let first = Arc::clone(&timed_out);

    let applied = crate::workspace_git::slow_reads::with(
        move |arguments: &[&str]| {
            arguments.starts_with(&["worktree", "list"]) && !first.swap(true, Ordering::SeqCst)
        },
        apply_agent_spawn(
            &state,
            &authority,
            agent_spawn_apply::AgentSpawnApplyBody {
                schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
                operation_id: planned.operation_id.clone(),
                plan_token: planned.plan.plan_token.clone(),
                expected_last_sequence: planned.last_sequence,
                prompt: None,
            },
        ),
    )
    .await
    .unwrap();

    assert!(timed_out.load(Ordering::SeqCst));
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    let checkout = project_root.join(".worktrees").join("feature-x");
    assert_eq!(launches[0].working_directory, checkout.to_string_lossy());
    assert!(checkout.join(".git").is_file());
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn agent_spawn_first_setup_refuses_before_checkout_and_retries_the_same_start() {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    state.agent_providers = Arc::new(provider_extension::test_launcher_provider_registry(
        "antigravity",
        "/bin/sh",
    ));
    let repository = crate::workspace_git::tests::repository().await;
    let project = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "setup".into(),
        "Setup".into(),
        project.to_string_lossy().into_owned(),
    )
    .unwrap();
    let mut folder = root.path().to_path_buf();
    for name in [
        "accounts",
        "antigravity-work",
        ".gemini",
        "antigravity-cli",
        "cache",
    ] {
        folder.push(name);
        dure_private_files::create_private_directory(&folder).unwrap();
    }
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "antigravity".into(),
                reference_id: "work".into(),
                profile_directory_name: "antigravity-work".into(),
            },
        )
        .await
        .unwrap();
    state
        .store
        .rename_provider_account(
            &registered.provider_id,
            "work",
            &dure_app::ProviderAccountNameInputV1::new("Work login").unwrap(),
        )
        .await
        .unwrap();
    let key = "first-setup";
    let mut wire = orchestration_backend_request(&state, "setup-preview", "", Value::Null);
    wire.operation = "agent_spawn.preview".into();
    wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    wire.body = json!({
        "schemaVersion":1, "idempotencyKey":key, "projectId":"setup",
        "providerId":"antigravity", "agentName":"worker", "interactionPreference":"native_cli",
        "executionProfile":{"kind":"credential_reference", "reference_id":"work", "credential_generation":registered.credential_generation},
        "worktree":{"kind":"dedicated", "branch":"agent/setup"}, "promptDigest":dure_app::AgentSpawnPromptDigestV1::sha256("task"),
    });
    // A real task also requires the repository's independent folder trust.
    fs::write(
        folder.parent().unwrap().join("settings.json"),
        json!({"trustedWorkspaces":[project]}).to_string(),
    )
    .unwrap();
    let file = folder.join("onboarding.json");
    let refused = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(refused.code, "antigravity_first_setup_open");
    assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(refused.details.as_ref().unwrap()["accountId"], "work");
    assert_eq!(refused.details.unwrap()["accountName"], "Work login");
    assert!(refused.message.contains("for Work login."));
    assert!(!file.exists());
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key(key)
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());
    assert!(!project.join(".worktrees/setup").exists());
    assert!(!project.join(".git/refs/heads/agent/setup").exists());

    let mut empty = wire.clone();
    empty.body["promptDigest"] = Value::Null;
    empty.body["idempotencyKey"] = json!("without-task");
    empty.body["agentName"] = json!("setup-terminal");
    empty.body["worktree"] = json!({"kind":"project_root"});
    dispatch(&state, &empty).await.unwrap();

    fs::write(&file, r#"{"onboardingComplete":true}"#).unwrap();
    let preview = dispatch(&state, &wire).await.unwrap();
    let planned: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let apply = || {
        apply_agent_spawn(
            &state,
            &authority,
            agent_spawn_apply::AgentSpawnApplyBody {
                schema_version: 1,
                operation_id: planned.operation_id.clone(),
                plan_token: planned.plan.plan_token.clone(),
                expected_last_sequence: planned.last_sequence,
                prompt: Some("task".into()),
            },
        )
    };
    fs::write(&file, r#"{"onboardingComplete":false}"#).unwrap();
    assert_eq!(
        apply().await.unwrap_err().code,
        "antigravity_first_setup_open"
    );
    assert!(
        state
            .store
            .workspace(&planned.plan.workspace_id)
            .await
            .unwrap()
            .is_none()
    );
    fs::write(&file, r#"{"onboardingComplete":true}"#).unwrap();
    let applied = apply().await.unwrap();
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    assert!(project.join(".worktrees/setup/.git").is_file());
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_checks_the_actual_shared_account_and_its_default_login() {
    let (root, _, _, _) = fixture(vec![]).await;
    let home = root.path();
    let account = dure_provider_profile::create_account_profile_directory(
        "antigravity",
        home.to_str().unwrap(),
        "new",
    )
    .unwrap();
    let open = |home: &Path| {
        let [folder, login] = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.login_directories(home);
        dure_provider_hooks::start::first_setup_status("antigravity", [&folder, &login], None)
            == Some(true)
    };
    let [_, login] = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.login_directories(home);
    assert!(open(home), "adding a login leaves the default unused");
    fs::write(login.join("conversations/previous"), "").unwrap();
    assert!(!open(home));
    assert!(
        open(&account),
        "a link to the default history proves no use"
    );
}

#[tokio::test]
async fn first_setup_does_not_guess_the_default_when_the_launcher_selects_another_home() {
    let variable = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.state_variable();
    if std::env::var_os(variable).as_deref() != Some(std::ffi::OsStr::new("test-override")) {
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .arg("first_setup_does_not_guess_the_default")
                .env(variable, "test-override")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let (_root, state, _, _) = fixture(vec![]).await;
    assert!(
        !state
            .credential_profiles
            .first_setup_open(
                &ProviderIdV1::new("antigravity").unwrap(),
                &AgentExecutionProfileV1::ProviderDefault
            )
            .await
    );
}
