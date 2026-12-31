use super::*;

const SOURCE: &str = "019a4c2e-7d3b-7f00-9c11-abcdef123456";

fn fork_request() -> Value {
    let mut body = resume_request("conversation-fork");
    body.as_object_mut()
        .unwrap()
        .remove("providerConversationRef");
    body["providerConversationFork"] = json!({"sourceConversationRef": SOURCE});
    body["worktree"] = json!({"kind":"dedicated","branch":"agent/conversation-fork"});
    body
}

#[tokio::test]
async fn conversation_fork_refuses_incompatible_requests_before_admission() {
    let (_root, state, launcher, _) = fixture(vec![]).await;
    let repository = register_resume_project(&state).await;
    let invalid = "agent_spawn_request_invalid";
    for (key, value, code) in [
        ("providerConversationFork", Value::Null, invalid),
        ("providerConversationRef", json!(SOURCE), invalid),
        ("worktree", json!({"kind":"project_root"}), invalid),
        (
            "worktree",
            json!({"kind":"existing_workspace","source_agent_id":"other","workspace_id":"workspace"}),
            invalid,
        ),
        (
            "worktree",
            json!({"kind":"existing_checkout_path","path":repository.path()}),
            invalid,
        ),
        ("worktree", json!({"kind":"cloud"}), invalid),
        ("interactionPreference", Value::Null, invalid),
        (
            "providerId",
            json!("gemini"),
            "conversation_fork_unsupported",
        ),
        (
            "providerConversationFork",
            json!({"sourceConversationRef":"-option"}),
            "conversation_resume_identity_invalid",
        ),
        (
            "providerConversationFork",
            json!({"sourceConversationRef":SOURCE,"conversationRef":SOURCE}),
            invalid,
        ),
    ] {
        let mut body = fork_request();
        body[key] = value;
        assert_eq!(
            preview_agent_spawn(&state, &authority(&state), &body)
                .await
                .unwrap_err()
                .code,
            code,
            "{body}"
        );
    }
    assert!(launcher.requests().is_empty());
    assert!(!repository.path().join(".worktrees").exists());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn conversation_fork_refuses_a_missing_claude_record_before_creating_the_checkout() {
    let (root, mut state, launcher, _) = fixture(vec![]).await;
    let project = ClaudeProject::new(root.path(), &mut state).await;
    let mut body = fork_request();
    body["providerId"] = json!("claude");
    body["executionProfile"] = project.profile;
    assert_eq!(
        preview_agent_spawn(&state, &authority(&state), &body)
            .await
            .unwrap_err()
            .code,
        "conversation_resume_identity_invalid"
    );
    assert!(launcher.requests().is_empty());
    assert!(!project.root.join(".worktrees").exists());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn conversation_fork_launches_once_and_recovers_only_the_child() {
    // Grok uses its own executable on PATH. Isolate this provider and Claude's
    // personal projects directory from other tests and the real login.
    const CHILD: &str = "DURE_FORK_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        write_fixture_executable(home.path().join("grok"), "#!/bin/sh\nexit 0\n");
        let path = std::env::var_os("PATH").unwrap();
        let folders = std::iter::once(home.path().to_owned()).chain(std::env::split_paths(&path));
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("PATH", std::env::join_paths(folders).unwrap())
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    // Even when an account has its own projects, the personal store can
    // hold the only copy. Claude also accepts records with no usable cwd.
    let (home, mut shared_state, _, _) = fixture(vec![]).await;
    let shared_project = ClaudeProject::new(home.path(), &mut shared_state).await;
    let shared = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude/projects/other");
    fs::create_dir_all(&shared).unwrap();
    let shared_id = "019a4c2e-7d3b-7f00-9c11-abcdef123458";
    fs::write(shared.join(format!("{shared_id}.jsonl")), "{}").unwrap();
    let mut shared_request = fork_request();
    shared_request["providerId"] = json!("claude");
    shared_request["executionProfile"] = shared_project.profile;
    shared_request["providerConversationFork"]["sourceConversationRef"] = json!(shared_id);
    preview_agent_spawn(&shared_state, &authority(&shared_state), &shared_request)
        .await
        .unwrap();

    for provider in ["codex", "claude", "grok", "pi"] {
        let (root, mut state, launcher, _) = fixture(vec![
            LaunchOutcome::Fail("hmux_managed_create_pending"),
            LaunchOutcome::Succeed,
            LaunchOutcome::Succeed,
        ])
        .await;
        let mut body = fork_request();
        let repository;
        let project = if provider == "claude" {
            Some(ClaudeProject::new(root.path(), &mut state).await)
        } else {
            None
        };
        let repo = if let Some(project) = &project {
            record_claude_conversation(
                &project.projects,
                SOURCE,
                &project.root.join("packages/app"),
            );
            body["executionProfile"] = project.profile.clone();
            project.root.clone()
        } else {
            repository = register_resume_project(&state).await;
            if provider == "pi" {
                state.agent_providers =
                    Arc::new(provider_extension::test_launcher_provider_registry(
                        provider,
                        root.path().join("codex-fixture").to_str().unwrap(),
                    ));
            } else if provider == "grok" {
                state.agent_providers =
                    Arc::new(provider_extension::test_local_agent_provider_registry());
            }
            dunce::canonicalize(repository.path()).unwrap()
        };
        let base = crate::workspace_git::tests::branch_behind_head(&repo, "agent/source").await;
        body["worktree"]["base_commit_sha"] = json!(base);
        body["providerId"] = json!(provider);
        body["includeStartFolder"] = json!(true);
        let (preview, failed) = preview_and_apply_request(&state, &body).await;
        assert_eq!(preview["startFolder"], Value::Null);
        assert_eq!(failed["receipt"]["state"], "retry_required", "{failed}");
        let plan = &preview["receipt"]["plan"];
        let request = &plan["request"];
        assert!(request["providerConversationRef"].is_null());
        let fork = &request["providerConversationFork"];
        assert_eq!(fork["sourceConversationRef"], SOURCE);
        let own = fork["conversationRef"].as_str();
        assert_eq!(own.is_some(), matches!(provider, "pi" | "grok"));
        if let Some(id) = own {
            assert!(dure_provider_adapter::exact_uuid_identity(id));
            assert_ne!(id, SOURCE);
        }
        let mut changed = body.clone();
        changed["providerConversationFork"]["sourceConversationRef"] =
            json!("019a4c2e-7d3b-7f00-9c11-abcdef123457");
        assert_eq!(
            preview_agent_spawn(&state, &authority(&state), &changed)
                .await
                .unwrap_err()
                .code,
            "agent_spawn_idempotency_conflict"
        );
        let (retry, applied) = preview_and_apply_request(&state, &body).await;
        assert_eq!(&retry["receipt"]["plan"], plan);
        assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
        let launches = launcher.requests();
        assert_eq!(launches.len(), 2);
        assert_eq!(launches[0], launches[1]);
        let launch = &launches[1];
        assert_eq!(launch.provider_conversation_ref.as_deref(), own);
        let checkout = repo.join(".worktrees/conversation-fork");
        assert_eq!(Path::new(&launch.working_directory), checkout);
        assert_eq!(
            crate::workspace_git::resolve_base_commit(&checkout, None)
                .await
                .unwrap(),
            base
        );
        let expected = dure_provider_adapter::native_provider_launch_plan(
            &launch.provider_id,
            &launch.permission_mode,
            None,
            None,
            dure_provider_adapter::NativeProviderConversationReference::Fork {
                source: SOURCE,
                conversation: own,
            },
        )
        .unwrap()
        .unwrap();
        assert!(
            launch.provider_arguments.ends_with(&expected.arguments),
            "{launch:?}"
        );
        let agent = AgentIdV1::new(plan["agentId"].as_str().unwrap()).unwrap();
        let binding = state
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(binding.binding.provider_conversation_id.as_deref(), own);
        // A provider reporting the resume argument instead of its new session
        // must never join these two writers, even during identity discovery.
        assert!(
            agent_runtime_transition_apply::record_native_provider_conversation_id(
                &state,
                binding.clone(),
                SOURCE
            )
            .await
            .is_err()
        );
        assert_eq!(
            state
                .store
                .agent_checkpoint_binding_authority(&agent)
                .await
                .unwrap(),
            Some(binding.clone())
        );
        let announced = own.unwrap_or("019a4c2e-7d3b-7f00-9c11-abcdef654321");
        let binding = agent_runtime_transition_apply::record_native_provider_conversation_id(
            &state, binding, announced,
        )
        .await
        .unwrap();
        assert_eq!(
            binding.binding.provider_conversation_id.as_deref(),
            Some(announced)
        );
        let restart: Vec<_> = launch
            .provider_resume
            .as_ref()
            .unwrap()
            .arguments
            .iter()
            .map(|arg| {
                arg.replace(
                    hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    announced,
                )
            })
            .collect();
        let resume = dure_provider_adapter::native_provider_launch_plan(
            &launch.provider_id,
            &launch.permission_mode,
            None,
            None,
            dure_provider_adapter::NativeProviderConversationReference::Exact(announced),
        )
        .unwrap()
        .unwrap();
        assert!(restart.ends_with(&resume.arguments), "{restart:?}");
        assert!(
            !restart
                .iter()
                .any(|arg| arg.contains("fork") || arg == SOURCE)
        );
        assert_eq!(preview_and_apply_request(&state, &body).await.1, applied);
        assert_eq!(launcher.requests().len(), 2);

        if let Some(project) = &project {
            // Without its first record Claude would start with --session-id.
            record_claude_conversation(&project.projects, announced, &checkout);
        }
        restart_agent(&state, binding, announced).await;
        let restarted = &launcher.requests()[2];
        assert_eq!(
            restarted.provider_conversation_ref.as_deref(),
            Some(announced)
        );
        if project.is_some() {
            // The source needed the chosen login's settings overlay. The
            // child was born on that login and uses its ordinary settings.
            let ordinary = state
                .agent_providers
                .session_launch_plan(dure_app::AgentProviderSessionLaunchRequestV1 {
                    provider_id: &launch.provider_id,
                    permission_mode: &launch.permission_mode,
                    model: None,
                    effort: None,
                    provider_conversation_ref: Some(announced),
                    provider_conversation_fork: None,
                    conversation_placeholder:
                        hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    account_moved: false,
                    launch_features: &Default::default(),
                    names_default_mode: false,
                })
                .unwrap()
                .unwrap();
            assert_eq!(restarted.provider_arguments, ordinary.launch.arguments);
            assert!(restarted.provider_arguments.ends_with(&resume.arguments));
        } else {
            assert_eq!(restarted.provider_arguments, restart);
        }
    }
}

async fn restart_agent(
    state: &ServiceState,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    announced: &str,
) {
    use crate::service_fixture::rehost::{apply_on_heap, write_ready_hmux_session};
    let agent_id = authority.binding.agent_id.clone();
    let source = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let operation_id = OperationIdV1::new("stop-fork").unwrap();
    let time = source.updated_at_ms;
    let closed = state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "stop-fork".into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: authority.clone(),
            },
            stopped_transition: None,
            requested_at_ms: time + 1,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: closed.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: time + 2,
        })
        .await
        .unwrap();
    let (operation, _) =
        agent_runtime_transition_apply::runtime_transition_identity("restart-fork").unwrap();
    let target = dure_app::agent_runtime_native_launch_identity_v1(&operation);
    write_ready_hmux_session(
        state,
        &WorkflowSessionGenerationV1 {
            session_id: target.session_id,
            workspace_id: authority.runtime_workspace_id,
            provider_id: source.provider_id,
            runner_principal: authority.runner_principal,
            runner_instance: authority.runner_instance,
            channel_epoch: authority.channel_epoch,
            host_instance_id: authority.host_instance_id,
            terminal_epoch: authority.terminal_epoch,
        },
        announced,
    );
    apply_on_heap(
        state,
        "restart-fork",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id,
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(source.revision),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: true,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap();
}
