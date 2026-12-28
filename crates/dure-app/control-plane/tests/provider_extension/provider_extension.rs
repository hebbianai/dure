include!("../../src/provider_extension.rs");

mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use dure_app::AgentExecutionProfileV1;
    fn write_fixture_file(path: &Path, contents: &[u8]) {
        let mut file = dure_private_files::create_private_file(path).unwrap();
        std::io::Write::write_all(&mut file, contents).unwrap();
    }

    fn write_fixture_document(
        path: &Path,
        channel: &str,
        codex_command: Vec<String>,
        claude_settings: String,
    ) {
        let document = ProviderRuntimeIntegrationsV1 {
            schema_version: dure_app::PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
            channel: channel.into(),
            integrations: BTreeMap::from([
                (
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderRuntimeIntegrationV1::NotificationCommand {
                        command: codex_command,
                    },
                ),
                (
                    ProviderIdV1::new("claude").unwrap(),
                    ProviderRuntimeIntegrationV1::SettingsFile {
                        path: claude_settings,
                    },
                ),
            ]),
        };
        write_fixture_file(path, &serde_json::to_vec(&document).unwrap());
    }

    #[test]
    fn every_reviewed_provider_resolves_through_one_registry() {
        let registry = test_local_agent_provider_registry();
        assert_eq!(registry.provider_count(), 24);
        for (provider, executable) in [
            ("claude", "claude"),
            ("codex", "codex"),
            ("kimi", "kimi"),
            ("gemini", "gemini"),
            ("cursor", "cursor-agent"),
            ("copilot", "copilot"),
            ("opencode", "opencode"),
            ("grok", "grok"),
            ("pi", "pi"),
            ("amp", "amp"),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            assert_eq!(
                registry
                    .preflight_plan(&provider_id)
                    .unwrap()
                    .unwrap()
                    .executable,
                executable
            );
        }
    }

    #[test]
    fn prompt_target_is_owned_by_the_registered_provider_adapter() {
        let registry = test_local_agent_provider_registry();
        let opencode = ProviderIdV1::new("opencode").unwrap();
        assert_eq!(
            registry.prompt_target(&opencode, None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
        );
        assert_eq!(
            registry.prompt_target(&opencode, Some("ses_exact_fixture")),
            Some(AgentProviderPromptTargetV1::ProviderEvent),
        );
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("codex").unwrap(), None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
        );
        // Nothing on Windows would report that these take a prompt.
        for provider in ["qwen-code", "pi"] {
            assert_eq!(
                registry.prompt_target(&ProviderIdV1::new(provider).unwrap(), None),
                Some(if cfg!(windows) {
                    AgentProviderPromptTargetV1::LaunchArgument
                } else {
                    AgentProviderPromptTargetV1::ProviderEvent
                }),
                "{provider}"
            );
        }
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("claude").unwrap(), None),
            Some(AgentProviderPromptTargetV1::ProviderEvent),
        );
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("unknown").unwrap(), None),
            None,
        );
    }

    #[test]
    fn codex_structured_capability_is_advertised_only_by_its_registered_runtime() {
        let registry = test_codex_structured_agent_provider_registry();
        let codex = ProviderIdV1::new("codex").unwrap();
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &codex,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_some()
        );
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &ProviderIdV1::new("claude").unwrap(),
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_none()
        );

        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap();
        let effort = AgentSpawnEffortSelectionV1::parse("ultra").unwrap();
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &codex,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::SkipPermissions,
                    model: Some(&model),
                    effort: Some(&effort),
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_provider_installed_while_the_backend_runs_gets_a_structured_plan() {
        struct Host(std::sync::atomic::AtomicBool);
        impl StructuredSessionSource for Host {
            fn supports_new_sessions(&self, _: &ProviderIdV1) -> bool {
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            }
        }
        let host = Arc::new(Host(false.into()));
        let registry = provider_registry(
            test_integration_source(),
            Arc::clone(&host) as Arc<dyn StructuredSessionSource>,
        );
        // Codex and OpenCode come from the two kinds of bundled provider.
        let planned = || {
            ["codex", "opencode"].map(|provider| {
                registry
                    .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                        provider_id: &ProviderIdV1::new(provider).unwrap(),
                        execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                        permission_mode: &ProviderPermissionModeV1::Default,
                        model: None,
                        effort: None,
                        has_setup_command: false,
                        provider_conversation_ref: &Default::default(),
                    })
                    .unwrap()
                    .is_some()
            })
        };

        assert_eq!(planned(), [false, false]);
        host.0.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(planned(), [true, true]);
    }

    #[test]
    fn pi_structured_plan_refuses_permission_modes_without_a_provider_contract() {
        let provider = ProviderIdV1::new("pi").unwrap();
        let registry =
            provider_registry(test_integration_source(), test_structured_sessions(["pi"]));
        for permission in [
            ProviderPermissionModeV1::AutoEdit,
            ProviderPermissionModeV1::SkipPermissions,
        ] {
            let result =
                registry.structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &provider,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &permission,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                });
            assert!(
                result.is_err(),
                "Pi must not advertise an approval policy it does not implement: {permission:?}"
            );
        }
    }

    #[test]
    fn structured_plan_mode_is_admitted_only_where_the_adapter_declares_it() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let codex = ProviderIdV1::new("codex").unwrap();
        let registry = provider_registry(
            test_integration_source(),
            test_structured_sessions(["claude", "codex"]),
        );
        let plan = |provider_id: &ProviderIdV1| {
            registry.structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id,
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Plan,
                model: None,
                effort: None,
                has_setup_command: false,
                provider_conversation_ref: &Default::default(),
            })
        };
        assert!(plan(&claude).unwrap().is_some());
        assert_eq!(
            plan(&codex).unwrap_err().code.as_str(),
            "permission_mode_unsupported",
            "a Codex thread must never receive a plan posture it cannot honour"
        );
    }

    #[test]
    fn opencode_structured_plans_follow_registered_runtime_capability() {
        let provider = ProviderIdV1::new("opencode").unwrap();
        for available in [false, true] {
            let registry = provider_registry(
                test_integration_source(),
                test_structured_sessions(available.then_some("opencode")),
            );
            for setup in [false, true] {
                let plan =
                    registry
                        .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                            provider_id: &provider,
                            execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                            permission_mode: &ProviderPermissionModeV1::AutoEdit,
                            model: Some(
                                &AgentSpawnModelSelectionV1::parse("fixture/model").unwrap(),
                            ),
                            effort: Some(&AgentSpawnEffortSelectionV1::parse("high").unwrap()),
                            has_setup_command: setup,
                            provider_conversation_ref:
                                &dure_app::AgentProviderConversationPlanV1::resume("ses_exact")
                                    .unwrap(),
                        })
                        .unwrap();
                assert_eq!(plan.is_some(), available && !setup);
            }
        }
    }

    #[test]
    fn bundled_provider_adapters_own_the_permission_arguments() {
        let registry = test_local_agent_provider_registry();
        for (provider, argument) in [
            ("codex", "--dangerously-bypass-approvals-and-sandbox"),
            ("claude", "--dangerously-skip-permissions"),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let default = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert!(!default.arguments.contains(&argument.to_string()));
            let bypass = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::SkipPermissions,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                bypass
                    .arguments
                    .iter()
                    .filter(|value| *value == argument)
                    .count(),
                1
            );
            assert_eq!(
                bypass
                    .arguments
                    .into_iter()
                    .filter(|value| value != argument)
                    .collect::<Vec<_>>(),
                default.arguments
            );
        }
    }

    #[test]
    fn bundled_provider_adapters_own_the_auto_edit_arguments() {
        let registry = test_local_agent_provider_registry();
        for (provider, expected, bypass) in [
            (
                "claude",
                &["--permission-mode", "acceptEdits"][..],
                "--dangerously-skip-permissions",
            ),
            (
                "codex",
                &[
                    "--sandbox",
                    "workspace-write",
                    "--ask-for-approval",
                    "on-request",
                ][..],
                "--dangerously-bypass-approvals-and-sandbox",
            ),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let plan = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::AutoEdit,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert!(
                plan.arguments
                    .windows(expected.len())
                    .any(|window| window == expected),
                "{provider} arguments missing {expected:?}: {:?}",
                plan.arguments
            );
            assert!(
                !plan.arguments.iter().any(|argument| argument == bypass),
                "auto-edit must never bypass permissions or sandboxing"
            );
            let default = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            let mut without_auto_edit = plan.arguments;
            let position = without_auto_edit
                .windows(expected.len())
                .position(|window| window == expected)
                .unwrap();
            without_auto_edit.drain(position..position + expected.len());
            assert_eq!(without_auto_edit, default.arguments);
        }
    }

    #[test]
    fn bundled_codex_launch_carries_the_semantic_lifecycle_adapter() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        let plan = registry
            .launch_plan(
                &provider_id,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();

        assert!(
            plan.arguments
                .windows(2)
                .any(|pair| { pair == ["-c", "notify=[\"/fixture/managed-codex-notify.sh\"]"] })
        );
        assert!(!plan.arguments.iter().any(|value| value.contains("hook")));
        assert!(
            !plan
                .arguments
                .iter()
                .any(|argument| argument.starts_with("tui.alternate_screen="))
        );
    }

    #[test]
    fn bundled_claude_launch_preserves_the_completion_hook_contract() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let plan = registry
            .launch_plan(
                &provider_id,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            plan.arguments,
            vec!["--settings", "/fixture/managed-claude-settings.json"]
        );
    }

    fn bundled_argv_table() -> [(&'static str, Vec<String>); 2] {
        [
            (
                "codex",
                test_codex_provider_arguments(ProviderPermissionModeV1::Default),
            ),
            (
                "claude",
                vec![
                    "--settings".into(),
                    "/fixture/managed-claude-settings.json".into(),
                ],
            ),
        ]
    }

    #[test]
    fn model_selection_appends_the_model_flag_for_both_bundled_providers() {
        let registry = test_local_agent_provider_registry();
        let model = AgentSpawnModelSelectionV1::parse("opus").unwrap();
        for (provider, arguments) in bundled_argv_table() {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let plan = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    Some(&model),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            let position = plan
                .arguments
                .iter()
                .position(|argument| argument == "--model")
                .unwrap();
            assert_eq!(plan.arguments[position + 1], "opus");
            assert_eq!(plan.arguments[..position], arguments[..]);

            let bypass = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::SkipPermissions,
                    Some(&model),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                bypass.arguments.last().map(String::as_str),
                Some("opus"),
                "the model selection must survive the permission argument"
            );
        }
    }

    #[test]
    fn absent_model_leaves_argv_unchanged() {
        let registry = test_local_agent_provider_registry();
        for (provider, arguments) in bundled_argv_table() {
            let plan = registry
                .launch_plan(
                    &ProviderIdV1::new(provider).unwrap(),
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(plan.arguments, arguments);
        }
    }

    #[test]
    fn structured_claude_admits_both_permissions_opaque_models_and_supported_effort() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let model = AgentSpawnModelSelectionV1::parse("future.model-v9").unwrap();

        for permission_mode in [
            ProviderPermissionModeV1::Default,
            ProviderPermissionModeV1::SkipPermissions,
        ] {
            for effort in ["low", "medium", "high", "xhigh", "max"] {
                let effort = AgentSpawnEffortSelectionV1::parse(effort).unwrap();
                let plan = registry
                    .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                        provider_id: &provider_id,
                        execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                        permission_mode: &permission_mode,
                        model: Some(&model),
                        effort: Some(&effort),
                        has_setup_command: false,
                        provider_conversation_ref: &Default::default(),
                    })
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    plan.interaction_profile,
                    AgentInteractionProfileV1::StructuredProtocol
                );
            }
        }
    }

    #[test]
    fn structured_claude_passes_unlisted_effort_tokens_to_the_runtime() {
        // Which efforts exist is the provider runtime's catalog to decide —
        // it downgrades unsupported levels itself — so a shape-valid token
        // the local list never heard of still gets a structured plan.
        let registry = test_local_agent_provider_registry();
        let plan = registry
            .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id: &ProviderIdV1::new("claude").unwrap(),
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&AgentSpawnEffortSelectionV1::parse("ultra").unwrap()),
                has_setup_command: false,
                provider_conversation_ref: &Default::default(),
            })
            .unwrap();

        assert!(plan.is_some());
    }

    #[test]
    fn native_only_setup_does_not_apply_structured_effort_constraints() {
        let registry = test_local_agent_provider_registry();
        let plan = registry
            .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id: &ProviderIdV1::new("claude").unwrap(),
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&AgentSpawnEffortSelectionV1::parse("ultra").unwrap()),
                has_setup_command: true,
                provider_conversation_ref: &Default::default(),
            })
            .unwrap();

        assert!(plan.is_none());
    }

    #[test]
    fn effort_selection_maps_to_each_bundled_adapter_launch_argument() {
        let registry = test_local_agent_provider_registry();
        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap();
        let effort = AgentSpawnEffortSelectionV1::parse("xhigh").unwrap();
        let plan = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                Some(&model),
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        let position = plan
            .arguments
            .iter()
            .position(|argument| argument == "model_reasoning_effort=xhigh")
            .unwrap();
        assert_eq!(plan.arguments[position - 1], "-c");
        assert!(plan.arguments.contains(&"gpt-5.6-sol".to_string()));

        // Effort alone must work too: Auto model keeps the provider default.
        let effort_only = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        assert!(!effort_only.arguments.contains(&"--model".to_string()));
        assert!(
            effort_only
                .arguments
                .contains(&"model_reasoning_effort=xhigh".to_string())
        );

        // Claude spells the same selection as a dedicated flag.
        let claude = registry
            .launch_plan(
                &ProviderIdV1::new("claude").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        let position = claude
            .arguments
            .iter()
            .position(|argument| argument == "--effort")
            .unwrap();
        assert_eq!(claude.arguments[position + 1], "xhigh");
    }

    #[test]
    fn bundled_adapters_resume_one_exact_provider_conversation() {
        let registry = test_local_agent_provider_registry();
        for (provider, expected_tail) in [
            ("codex", ["resume", "conversation-1"]),
            ("claude", ["--resume", "conversation-1"]),
        ] {
            let plan = registry
                .launch_plan(
                    &ProviderIdV1::new(provider).unwrap(),
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    Some("conversation-1"),
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                &plan.arguments[plan.arguments.len() - expected_tail.len()..],
                expected_tail
            );
        }
    }

    #[test]
    fn channel_contract_drives_both_adapters_and_rejects_outside_references() {
        let fixture = tempfile::tempdir().unwrap();
        let channel = "dev-completion-fixture-a1b2c3d4";
        let control_dir = fixture.path().join("channels").join(channel);
        dure_private_files::create_private_folders(&control_dir).unwrap();

        let codex_notify = control_dir.join("managed-codex-notify.sh");
        let claude_settings = control_dir.join("managed-claude-settings.json");
        write_fixture_executable(&codex_notify, b"#!/bin/sh\nexit 0\n");
        write_fixture_file(&claude_settings, b"{}\n");
        let document_path = control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
        write_fixture_document(
            &document_path,
            channel,
            vec![codex_notify.to_string_lossy().into_owned()],
            claude_settings.to_string_lossy().into_owned(),
        );

        let integrations: Arc<dyn ProviderRuntimeIntegrationSource> = Arc::new(
            ChannelProviderRuntimeIntegrationSource::at(channel, control_dir.clone()),
        );
        let fixture_executable = std::env::current_exe().unwrap();
        let mut registry = AgentProviderRegistry::default();
        for provider in ["codex", "claude"] {
            register_provider(
                &mut registry,
                BundledAgentProvider::new(
                    &format!("fixture.{provider}"),
                    "Fixture provider",
                    provider,
                    fixture_executable.to_str().unwrap(),
                    Arc::clone(&integrations),
                    test_structured_sessions([]),
                ),
            );
        }
        let codex = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(codex.arguments[0], "-c");
        assert!(codex.arguments.windows(2).any(|arguments| {
            arguments[0] == "-c" && arguments[1].contains("managed-codex-notify.sh")
        }));
        assert!(
            !codex
                .arguments
                .iter()
                .any(|argument| argument.starts_with("tui.alternate_screen="))
        );
        let claude = registry
            .launch_plan(
                &ProviderIdV1::new("claude").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            &claude.arguments[claude.arguments.len() - 2..],
            ["--settings", claude_settings.to_str().unwrap()]
        );

        fs::remove_file(&document_path).unwrap();
        let outside_notify = fixture.path().join("outside-notify.sh");
        write_fixture_executable(&outside_notify, b"#!/bin/sh\nexit 0\n");
        write_fixture_document(
            &document_path,
            channel,
            vec![outside_notify.to_string_lossy().into_owned()],
            claude_settings.to_string_lossy().into_owned(),
        );
        let error = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(
            error.code.as_str(),
            "provider_runtime_integration_unavailable"
        );
    }
}
