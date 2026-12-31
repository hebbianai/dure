use super::*;
use crate::fixture_executable::write_fixture_executable;
use dure_app::AgentProviderSessionLaunchRequestV1;
use hmux_client::{MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostRecipe};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

const CONVERSATION: &str = "019f0000-0000-7000-8000-000000000001";

#[test]
fn session_launch_and_resume_conform_to_the_existing_provider_adapter() {
    let registry = test_local_agent_provider_registry();
    let cases = reviewed_native_provider_ids()
        .map(|provider| (provider, ProviderPermissionModeV1::Default, None, None))
        .chain([
            (
                "cline",
                ProviderPermissionModeV1::SkipPermissions,
                None,
                None,
            ),
            (
                "oh-my-pi",
                ProviderPermissionModeV1::SkipPermissions,
                None,
                None,
            ),
            (
                "codex",
                ProviderPermissionModeV1::AutoEdit,
                Some("gpt-6-astra"),
                Some("high"),
            ),
            (
                "codex",
                ProviderPermissionModeV1::SkipPermissions,
                Some("gpt-5.6-sol"),
                Some("ultra"),
            ),
            (
                "claude",
                ProviderPermissionModeV1::AutoEdit,
                Some("opus"),
                Some("high"),
            ),
            (
                "claude",
                ProviderPermissionModeV1::SkipPermissions,
                Some("ultracode"),
                None,
            ),
        ]);
    for (provider, permission, model, effort) in cases {
        let provider = ProviderIdV1::new(provider).unwrap();
        let model = model.map(|model| AgentSpawnModelSelectionV1::parse(model).unwrap());
        let effort = effort.map(|effort| AgentSpawnEffortSelectionV1::parse(effort).unwrap());
        let moved =
            matches!(provider.as_str(), "cline" | "oh-my-pi").then_some((Some(CONVERSATION), true));
        for (conversation, account_moved) in [(None, false), (Some(CONVERSATION), false)]
            .into_iter()
            .chain(moved)
        {
            if provider.as_str() == "continue" && conversation.is_some() {
                assert!(
                    registry
                        .launch_plan(
                            &provider,
                            &permission,
                            model.as_ref(),
                            effort.as_ref(),
                            conversation
                        )
                        .is_err()
                );
                continue;
            }
            let plan = registry
                .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                    provider_id: &provider,
                    permission_mode: &permission,
                    model: model.as_ref(),
                    effort: effort.as_ref(),
                    provider_conversation_fork: None,
                    provider_conversation_ref: conversation,
                    conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    account_moved,
                    launch_features: &BTreeSet::new(),
                    names_default_mode: false,
                })
                .unwrap()
                .unwrap();
            let expected_launch = registry
                .launch_plan(
                    &provider,
                    &permission,
                    model.as_ref(),
                    effort.as_ref(),
                    conversation,
                )
                .unwrap()
                .unwrap();
            assert_eq!(plan.launch, expected_launch);
            if provider.as_str() == "continue" {
                assert!(plan.resume_arguments.is_none());
                continue;
            }
            let exact = registry
                .launch_plan(
                    &provider,
                    &permission,
                    model.as_ref(),
                    effort.as_ref(),
                    Some(CONVERSATION),
                )
                .unwrap()
                .unwrap();
            let recipe = ManagedRehostRecipe::new(
                std::iter::once(plan.launch.executable)
                    .chain(plan.resume_arguments.unwrap())
                    .collect(),
                None,
            )
            .unwrap();
            assert_eq!(
                recipe.render_command(CONVERSATION).unwrap(),
                std::iter::once(exact.executable)
                    .chain(exact.arguments)
                    .collect::<Vec<_>>(),
                "resume must preserve the provider's selection: {}",
                provider.as_str(),
            );
        }
    }
}

/// Only agy's launcher moves a launch onto a Dure account, so without it an
/// agy launch is refused, while a provider whose integration only reports
/// activity still starts.
#[test]
fn antigravity_and_codex_need_their_launcher_and_an_activity_only_one_does_not() {
    let registry = crate::provider_extension::test_unintegrated_provider_registry();
    let launch = |provider: &str| {
        registry.session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &ProviderIdV1::new(provider).unwrap(),
            permission_mode: &ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        })
    };
    // Codex runs under Dure's launcher or driver, or not at all.
    for provider in ["antigravity", "codex"] {
        assert_eq!(
            launch(provider).unwrap_err().code.as_str(),
            "provider_runtime_integration_unavailable"
        );
    }
    assert!(launch("opencode").unwrap().is_some());
    let gemini = launch("gemini").unwrap().unwrap();
    assert_eq!(gemini.launch.executable, "gemini");
    assert_eq!(
        gemini.resume_arguments.unwrap(),
        ["--resume", MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER]
    );
}

struct ChangingIntegration(AtomicUsize);

// The fixture publishes Unix wrappers without a channel. Windows ignores those
// wrappers, including when it rebuilds the command for an exact resume.
fn assert_native_command(command: &str, args: &[String], wrapper: &str, program: &str) {
    if cfg!(windows) {
        assert_eq!(command, program);
        assert!(!args.iter().any(|arg| arg == wrapper));
        assert_ne!(args.first().map(String::as_str), Some(program));
    } else {
        assert_eq!(command, wrapper);
        assert_eq!(args[0], program);
    }
}

#[test]
fn pi_native_launch_keeps_the_exact_selection_with_or_without_a_wrapper() {
    let registry = test_local_agent_provider_registry();
    let plan = registry
        .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &ProviderIdV1::new("pi").unwrap(),
            permission_mode: &ProviderPermissionModeV1::Default,
            model: Some(&AgentSpawnModelSelectionV1::parse("fixture/model-b").unwrap()),
            effort: Some(&AgentSpawnEffortSelectionV1::parse("low").unwrap()),
            provider_conversation_fork: None,
            provider_conversation_ref: Some(CONVERSATION),
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        })
        .unwrap()
        .unwrap();
    assert_native_command(
        &plan.launch.executable,
        &plan.launch.arguments,
        "/fixture/managed-pi-launch.sh",
        "pi",
    );
    for pair in [
        ["--session", CONVERSATION],
        ["--model", "fixture/model-b"],
        ["--thinking", "low"],
    ] {
        assert!(plan.launch.arguments.windows(2).any(|args| args == pair));
    }
    let recipe = ManagedRehostRecipe::new(
        std::iter::once(plan.launch.executable.clone())
            .chain(plan.resume_arguments.unwrap())
            .collect(),
        None,
    )
    .unwrap();
    assert_eq!(
        recipe.render_command(CONVERSATION).unwrap(),
        std::iter::once(plan.launch.executable)
            .chain(plan.launch.arguments)
            .collect::<Vec<_>>(),
    );
}

struct NativeWrapperIntegration;

#[test]
fn gemini_and_qwen_use_the_same_native_command_for_fresh_and_exact_resume() {
    let registry = test_local_agent_provider_registry();
    for (provider, executable, launcher, auto_edit, model) in [
        (
            "gemini",
            "gemini",
            "/fixture/managed-gemini-launch.sh",
            "--approval-mode=auto_edit",
            "gemini-3.5-flash",
        ),
        (
            "qwen-code",
            "qwen",
            "/fixture/managed-qwen-launch.sh",
            "--approval-mode=auto-edit",
            "qwen3-coder-plus",
        ),
    ] {
        let provider = ProviderIdV1::new(provider).unwrap();
        for conversation in [None, Some(CONVERSATION)] {
            let plan = registry
                .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                    provider_id: &provider,
                    permission_mode: &ProviderPermissionModeV1::AutoEdit,
                    model: Some(&AgentSpawnModelSelectionV1::parse(model).unwrap()),
                    effort: None,
                    provider_conversation_fork: None,
                    provider_conversation_ref: conversation,
                    conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    account_moved: false,
                    launch_features: &BTreeSet::new(),
                    names_default_mode: false,
                })
                .unwrap()
                .unwrap();
            assert_native_command(
                &plan.launch.executable,
                &plan.launch.arguments,
                launcher,
                executable,
            );
            assert!(plan.launch.arguments.contains(&auto_edit.into()));
            let recipe = ManagedRehostRecipe::new(
                std::iter::once(plan.launch.executable)
                    .chain(plan.resume_arguments.unwrap())
                    .collect(),
                None,
            )
            .unwrap();
            let resumed = recipe.render_command(CONVERSATION).unwrap();
            assert_native_command(&resumed[0], &resumed[1..], launcher, executable);
            assert!(
                resumed
                    .windows(2)
                    .any(|pair| pair == ["--resume", CONVERSATION])
            );
        }
        let missing = NativeAgentProviders::new(
            test_structured_sessions([]),
            Arc::new(StaticProviderRuntimeIntegrationSource {
                integrations: BTreeMap::new(),
            }),
        );
        let without = missing.launch_plan(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            None,
        );
        if cfg!(windows) || provider.as_str() == "gemini" {
            // Windows launches and Gemini on every platform can start without reporting.
            assert_eq!(without.unwrap().executable, executable);
        } else {
            assert_eq!(
                without.unwrap_err().as_str(),
                "provider_runtime_integration_unavailable"
            );
        }
    }
}

#[test]
fn openclaude_launch_and_resume_use_a_published_shell_wrapper_only_on_unix() {
    let registry = test_local_agent_provider_registry();
    let provider = ProviderIdV1::new("openclaude").unwrap();
    for conversation in [None, Some(CONVERSATION)] {
        let plan = registry
            .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                provider_id: &provider,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                provider_conversation_fork: None,
                provider_conversation_ref: conversation,
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved: false,
                launch_features: &BTreeSet::new(),
                names_default_mode: false,
            })
            .unwrap()
            .unwrap();
        let wrapper = "/fixture/managed-openclaude-launch.sh";
        assert_native_command(
            &plan.launch.executable,
            &plan.launch.arguments,
            wrapper,
            "openclaude",
        );
        let recipe = ManagedRehostRecipe::new(
            std::iter::once(plan.launch.executable)
                .chain(plan.resume_arguments.unwrap())
                .collect(),
            None,
        )
        .unwrap();
        let resumed = recipe.render_command(CONVERSATION).unwrap();
        assert_native_command(&resumed[0], &resumed[1..], wrapper, "openclaude");
        assert!(
            resumed
                .windows(2)
                .any(|pair| pair == ["--resume", CONVERSATION])
        );
    }
    // Activity reporting is optional: without it the provider still starts.
    let unpublished = NativeAgentProviders::new(
        test_structured_sessions([]),
        Arc::new(StaticProviderRuntimeIntegrationSource {
            integrations: BTreeMap::new(),
        }),
    );
    let plan = unpublished
        .launch_plan(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            Some(CONVERSATION),
        )
        .unwrap();
    assert_eq!(plan.executable, "openclaude");
    assert_eq!(plan.arguments, ["--resume", CONVERSATION]);
}

#[test]
fn opencode_family_terminal_launches_use_a_published_shell_wrapper_only_on_unix() {
    for (provider, executable, launcher) in [
        (
            "opencode",
            "opencode",
            "/fixture/managed-opencode-launch.sh",
        ),
        ("kilocode", "kilo", "/fixture/managed-kilo-launch.sh"),
    ] {
        let provider = ProviderIdV1::new(provider).unwrap();
        let published = NativeAgentProviders::new(
            test_structured_sessions([]),
            Arc::new(StaticProviderRuntimeIntegrationSource {
                integrations: BTreeMap::from([(
                    provider.clone(),
                    ProviderRuntimeIntegrationV1::CommandWrapper {
                        path: launcher.into(),
                    },
                )]),
            }),
        );
        let plan = published
            .launch_plan(
                &provider,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                Some(CONVERSATION),
            )
            .unwrap();
        assert_native_command(&plan.executable, &plan.arguments, launcher, executable);
        assert!(
            plan.arguments
                .windows(2)
                .any(|pair| pair == ["--session", CONVERSATION])
        );
        // Activity reporting is optional: without it the provider still starts.
        let unpublished = NativeAgentProviders::new(
            test_structured_sessions([]),
            Arc::new(StaticProviderRuntimeIntegrationSource {
                integrations: BTreeMap::new(),
            }),
        );
        let plan = unpublished
            .launch_plan(
                &provider,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                Some(CONVERSATION),
            )
            .unwrap();
        assert_eq!(plan.executable, executable);
        assert_eq!(plan.arguments, ["--session", CONVERSATION]);
    }
}

impl ProviderRuntimeIntegrationSource for NativeWrapperIntegration {
    fn integration(
        &self,
        _: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        Ok(test_codex_integration(
            ProviderRuntimeIntegrationV1::CommandWrapper {
                path: "/fixture/channel/native-codex.sh".into(),
            },
        ))
    }
}

#[test]
fn native_wrapper_preserves_pinned_executable_and_exact_resume_recipe() {
    let provider = BundledAgentProvider::new(
        "test.native.codex",
        "Codex",
        "codex",
        "/fixture/pinned-codex",
        Arc::new(NativeWrapperIntegration),
        test_structured_sessions([]),
    );
    let codex = ProviderIdV1::new("codex").unwrap();
    let plan = provider
        .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &codex,
            permission_mode: &ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        })
        .unwrap();
    if cfg!(windows) {
        assert_eq!(plan.launch.executable, "/fixture/pinned-codex");
    } else {
        assert_eq!(plan.launch.executable, "/fixture/channel/native-codex.sh");
        assert_eq!(plan.launch.arguments[0], "/fixture/pinned-codex");
    }
    let recipe = ManagedRehostRecipe::new(
        std::iter::once(plan.launch.executable)
            .chain(plan.resume_arguments.unwrap())
            .collect(),
        None,
    )
    .unwrap();
    let resumed = provider
        .launch_plan(
            &codex,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            Some(CONVERSATION),
        )
        .unwrap();
    assert_eq!(
        recipe.render_command(CONVERSATION).unwrap(),
        std::iter::once(resumed.executable)
            .chain(resumed.arguments)
            .collect::<Vec<_>>()
    );
}

impl ProviderRuntimeIntegrationSource for ChangingIntegration {
    fn integration(
        &self,
        _provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        let generation = self.0.fetch_add(1, Ordering::SeqCst);
        Ok(test_codex_integration(
            ProviderRuntimeIntegrationV1::NotificationCommand {
                command: vec![format!("/fixture/hook-{generation}.sh")],
            },
        ))
    }
}

#[test]
fn session_launch_reads_the_runtime_integration_once_for_both_commands() {
    let integration = Arc::new(ChangingIntegration(AtomicUsize::new(0)));
    let provider = BundledAgentProvider::new(
        "test.native.codex",
        "Test Codex",
        "codex",
        "/fixture/selected-codex",
        integration.clone(),
        test_structured_sessions([]),
    );
    let plan = provider
        .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &ProviderIdV1::new("codex").unwrap(),
            permission_mode: &ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        })
        .unwrap();
    assert_eq!(integration.0.load(Ordering::SeqCst), 1);
    assert_eq!(plan.launch.executable, "/fixture/selected-codex");
    for arguments in [
        &plan.launch.arguments,
        plan.resume_arguments.as_ref().unwrap(),
    ] {
        // On Windows its driver reports instead.
        assert_eq!(
            arguments
                .iter()
                .any(|argument| argument.contains("/fixture/hook-0.sh")),
            cfg!(not(windows))
        );
        assert!(
            !arguments
                .iter()
                .any(|argument| argument.contains("/fixture/hook-1.sh"))
        );
    }
}

struct LaunchOnlyProvider(ExtensionDescriptorV1);

impl ExtensionImplementation for LaunchOnlyProvider {
    fn descriptor(&self) -> &ExtensionDescriptorV1 {
        &self.0
    }
    fn probe(&self, _context: ExtensionProbeContextV1) -> ExtensionProbeOutcomeV1 {
        ExtensionProbeOutcomeV1::Available
    }
}

impl AgentProviderImplementation for LaunchOnlyProvider {
    fn preflight_plan(
        &self,
        _provider_id: &ProviderIdV1,
    ) -> Result<AgentProviderPreflightPlanV1, ExtensionFailureCodeV1> {
        Ok(AgentProviderPreflightPlanV1 {
            executable: "/fixture/custom-provider".into(),
        })
    }
}

#[test]
fn launch_only_provider_does_not_inherit_a_recipe_from_its_id() {
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        LaunchOnlyProvider(
            NativeAgentProviders::new(test_structured_sessions([]), test_integration_source())
                .descriptor,
        ),
    );
    let plan = registry
        .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &ProviderIdV1::new("kimi").unwrap(),
            permission_mode: &ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        })
        .unwrap()
        .unwrap();
    assert_eq!(plan.launch.executable, "/fixture/custom-provider");
    assert!(plan.launch.arguments.is_empty());
    assert!(plan.resume_arguments.is_none());
}

#[cfg(unix)]
#[test]
fn native_launch_and_resume_bind_channel_without_interpreting_provider_arguments() {
    struct Channel;
    impl ProviderRuntimeIntegrationSource for Channel {
        fn app_channel(&self) -> Option<&str> {
            Some("stable")
        }
        fn integration(
            &self,
            _: &ProviderIdV1,
        ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
            Err(integration_unavailable())
        }
    }
    let literal = "literal $HOME `false` ' quoted";
    let mut plan = dure_app::AgentProviderSessionLaunchPlanV1 {
        launch: AgentProviderLaunchPlanV1 {
            executable: "/usr/bin/printenv".into(),
            arguments: vec!["DURE_APP_CHANNEL".into()],
        },
        resume_arguments: Some(vec!["DURE_APP_CHANNEL".into()]),
        first_run_prompts: Vec::new(),
    };
    let provider = ProviderIdV1::new("claude").unwrap();
    super::launch::bind_session_channel(&provider, &Channel, None, &mut plan).unwrap();
    dure_app::WorkflowSessionLaunchRequestV1 {
        runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        launch_idempotency_key: "test-launch".into(),
        session_id: "test-session".into(),
        workspace_id: "test-workspace".into(),
        provider_id: provider,
        provider_conversation_ref: None,
        permission_mode: ProviderPermissionModeV1::Default,
        provider_executable: plan.launch.executable.clone(),
        provider_arguments: plan.launch.arguments.clone(),
        provider_resume: None,
        initial_prompt: Some("test".into()),
        working_directory: "/tmp".into(),
        prelaunch_command: None,
        first_run_prompts: Vec::new(),
        unattended: false,
    }
    .validate()
    .expect("channel binding must fit the existing runtime launch contract");
    for args in [
        &plan.launch.arguments,
        plan.resume_arguments.as_ref().unwrap(),
    ] {
        let output = std::process::Command::new(&plan.launch.executable)
            .args(args)
            .env("DURE_APP_CHANNEL", "dev-wrong")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"stable\n");
    }
    let mut echo = AgentProviderLaunchPlanV1 {
        executable: "/usr/bin/printf".into(),
        arguments: vec!["%s".into(), literal.into()],
    };
    super::launch::wrap_launch_channel(&mut echo, "stable", Some(Path::new("/fixture/space path")));
    let output = std::process::Command::new(&echo.executable)
        .args(echo.arguments)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), literal);
}

#[cfg(unix)]
#[test]
fn agent_path_exposes_dure_without_shadowing_the_user_toolchain() {
    use std::os::unix::fs::symlink;
    let executable = |path: &Path| {
        write_fixture_executable(path, "#!/bin/sh\nexit 0\n");
    };
    // A version outside a channel install with a launcher (development and QA
    // layouts): a private runtime and internal executables share the
    // version's bin directory; staging adds a commands directory for PATH.
    let root = tempfile::tempdir().unwrap();
    let version = root.path().join("versions").join("fixture");
    let bin = version.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in [
        "dure.mjs",
        "node",
        "hmux",
        "hmux-runtime",
        "dure-control-plane",
    ] {
        executable(&bin.join(name));
    }
    symlink("dure.mjs", bin.join("dure")).unwrap();
    std::fs::create_dir(version.join("commands")).unwrap();
    symlink("../bin/dure", version.join("commands").join("dure")).unwrap();
    let user = root.path().join("user-toolchain");
    std::fs::create_dir(&user).unwrap();
    for name in ["node", "hmux"] {
        executable(&user.join(name));
    }

    let directory = dure_provider_adapter::cli_channel::agent_command_directory(
        &bin.join("dure-control-plane"),
    );
    let mut plan = AgentProviderLaunchPlanV1 {
        executable: "/bin/sh".into(),
        arguments: vec![
            "-c".into(),
            "for name in dure node hmux hmux-runtime dure-control-plane; do \
             printf '%s=%s\\n' \"$name\" \"$(command -v \"$name\")\"; done"
                .into(),
        ],
    };
    super::launch::wrap_launch_channel(&mut plan, "stable", directory.as_deref());
    let output = std::process::Command::new(plan.executable)
        .args(plan.arguments)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", user.display()))
        .output()
        .unwrap();
    assert!(output.status.success());
    let resolved: std::collections::BTreeMap<String, String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, path)| (name.into(), path.into()))
        .collect();
    assert_eq!(
        resolved["dure"],
        version.join("commands").join("dure").display().to_string()
    );
    assert_eq!(resolved["node"], user.join("node").display().to_string());
    assert_eq!(resolved["hmux"], user.join("hmux").display().to_string());
    assert_eq!(resolved["hmux-runtime"], "");
    assert_eq!(resolved["dure-control-plane"], "");
    // A build without the commands directory exposes nothing rather than bin.
    std::fs::remove_dir_all(version.join("commands")).unwrap();
    assert_eq!(
        dure_provider_adapter::cli_channel::agent_command_directory(
            &bin.join("dure-control-plane")
        ),
        None
    );
}

#[cfg(unix)]
#[test]
fn an_agent_from_an_installed_channel_runs_its_current_cli_after_an_update() {
    use std::os::unix::fs::symlink;
    // The channel install `dure install` lays out: immutable versions, the
    // `current` pointer, and `bin/dure` served by the channel launcher. This
    // stand-in launcher runs the current version, as the real one does after
    // verifying it.
    let temporary = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temporary.path()).unwrap();
    for version in ["0.2.81", "0.2.85"] {
        let bin = root.join("versions").join(version).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["node", "hmux", "hmux-runtime", "dure-control-plane"] {
            write_fixture_executable(bin.join(name), "#!/bin/sh\nexit 0\n");
        }
        write_fixture_executable(
            bin.join("dure"),
            format!("#!/bin/sh\nprintf 'dure {version}\\n'\n"),
        );
        let commands = root.join("versions").join(version).join("commands");
        std::fs::create_dir(&commands).unwrap();
        symlink("../bin/dure", commands.join("dure")).unwrap();
    }
    symlink("versions/0.2.81", root.join("current")).unwrap();
    std::fs::create_dir(root.join("launcher")).unwrap();
    write_fixture_executable(
        root.join("launcher").join("dure.mjs"),
        format!(
            "#!/bin/sh\nexec '{}/current/bin/dure' \"$@\"\n",
            root.display()
        ),
    );
    std::fs::create_dir(root.join("bin")).unwrap();
    symlink("../launcher/dure.mjs", root.join("bin").join("dure")).unwrap();
    symlink(
        "../current/bin/dure-control-plane",
        root.join("bin").join("dure-control-plane"),
    )
    .unwrap();

    // The agent is launched by the control plane of the version current then.
    let control_plane = root.join("versions/0.2.81/bin/dure-control-plane");
    let directory = dure_provider_adapter::cli_channel::agent_command_directory(&control_plane);
    assert_eq!(directory, Some(root.join("bin")));
    let mut recorded = AgentProviderLaunchPlanV1 {
        executable: "/bin/sh".into(),
        arguments: vec![
            "-c".into(),
            "dure; for name in node hmux hmux-runtime; do \
             printf '%s=%s\\n' \"$name\" \"$(command -v \"$name\")\"; done"
                .into(),
        ],
    };
    super::launch::wrap_launch_channel(&mut recorded, "stable", directory.as_deref());
    let user = root.join("user-toolchain");
    std::fs::create_dir(&user).unwrap();
    for name in ["node", "hmux"] {
        write_fixture_executable(user.join(name), "#!/bin/sh\nexit 0\n");
    }
    let run = || {
        let output = std::process::Command::new(&recorded.executable)
            .args(&recorded.arguments)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", user.display()))
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let toolchain = format!(
        "node={}\nhmux={}\nhmux-runtime=\n",
        user.join("node").display(),
        user.join("hmux").display()
    );
    assert_eq!(run(), format!("dure 0.2.81\n{toolchain}"));

    // An update installs a newer version and moves `current`. The same
    // recorded launch, as a running agent or its rehost sees it, now runs the
    // newer CLI without a restart.
    std::fs::remove_file(root.join("current")).unwrap();
    symlink("versions/0.2.85", root.join("current")).unwrap();
    assert_eq!(run(), format!("dure 0.2.85\n{toolchain}"));
}

#[cfg(unix)]
#[test]
fn managed_environment_removes_build_overrides_and_preserves_isolation_and_credentials() {
    let mut plan = AgentProviderLaunchPlanV1 {
        executable: "/usr/bin/env".into(),
        arguments: vec![],
    };
    super::launch::wrap_launch_channel(&mut plan, "stable", None);
    let mut command = std::process::Command::new(plan.executable);
    command
        .args(plan.arguments)
        .env_clear()
        .env("PATH", "/usr/bin:/bin");
    for key in dure_provider_adapter::managed_environment::INHERITED_LAUNCH_KEYS {
        command.env(key, "synthetic-parent");
    }
    for key in [
        "HOME",
        "DURE_HOME",
        "HMUX_DISCOVERY_ROOT",
        "CLAUDE_CONFIG_DIR",
        "ANTHROPIC_API_KEY",
        "CARGO_HOME",
    ] {
        command.env(key, "synthetic-preserved");
    }
    let output = command.output().unwrap();
    assert!(output.status.success());
    let values: std::collections::BTreeMap<_, _> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    for key in dure_provider_adapter::managed_environment::INHERITED_LAUNCH_KEYS {
        assert_eq!(
            values.get(key).copied(),
            if *key == "DURE_APP_CHANNEL" {
                Some("stable")
            } else {
                None
            },
            "{key}"
        );
    }
    for key in [
        "HOME",
        "DURE_HOME",
        "HMUX_DISCOVERY_ROOT",
        "CLAUDE_CONFIG_DIR",
        "ANTHROPIC_API_KEY",
        "CARGO_HOME",
    ] {
        assert_eq!(values.get(key), Some(&"synthetic-preserved"));
    }
}

/// The managed Claude settings file the app publishes for its channel.
struct PublishedClaudeSettings(String);

impl ProviderRuntimeIntegrationSource for PublishedClaudeSettings {
    fn integration(
        &self,
        _: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        Ok(ProviderRuntimeIntegrationV1::SettingsFile {
            path: self.0.clone(),
        })
    }
}

/// Every `--settings` value of a Claude command, as Claude would read them.
fn claude_settings_documents(arguments: &[String]) -> Vec<serde_json::Value> {
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("--settings="))
    );
    arguments
        .iter()
        .enumerate()
        .filter(|(_, argument)| *argument == "--settings")
        .map(|(index, _)| {
            serde_json::Value::Object(
                dure_provider_profile::claude_settings::read(&arguments[index + 1]).unwrap(),
            )
        })
        .collect()
}

/// A Claude provider whose published settings hold one managed hook, and
/// those settings' path and hooks.
fn claude_with_managed_hooks(
    root: &Path,
) -> (BundledAgentProvider, std::path::PathBuf, serde_json::Value) {
    let control_dir = root.join("control");
    dure_private_files::create_private_directory(&control_dir).unwrap();
    let hooks = serde_json::json!({
        "SessionStart": [{"hooks": [{"type": "command", "command": "/fixture/managed-hook.sh"}]}],
    });
    let managed = control_dir.join("managed-claude-settings.json");
    crate::fixture_files::write_private(
        &managed,
        serde_json::to_vec(&serde_json::json!({ "hooks": hooks })).unwrap(),
    );
    let provider = BundledAgentProvider::new(
        "test.bundled.claude",
        "Test Claude",
        "claude",
        "/fixture/claude",
        Arc::new(PublishedClaudeSettings(
            managed.to_string_lossy().into_owned(),
        )),
        test_structured_sessions([]),
    );
    (provider, managed, hooks)
}

#[test]
fn ultracode_claude_launch_passes_one_settings_document_that_keeps_the_managed_hooks() {
    let root = tempfile::tempdir().unwrap();
    let (provider, managed, hooks) = claude_with_managed_hooks(root.path());
    let managed_contents = fs::read(&managed).unwrap();
    let claude = ProviderIdV1::new("claude").unwrap();

    for (effort, expected) in [
        (
            "ultracode",
            serde_json::json!({ "hooks": hooks, "ultracode": true }),
        ),
        ("xhigh", serde_json::json!({ "hooks": hooks })),
    ] {
        let effort = AgentSpawnEffortSelectionV1::parse(effort).unwrap();
        let session = provider
            .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                provider_id: &claude,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&effort),
                provider_conversation_fork: None,
                provider_conversation_ref: None,
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved: false,
                launch_features: &BTreeSet::new(),
                names_default_mode: false,
            })
            .unwrap();
        let launch = provider
            .launch_plan(
                &claude,
                &ProviderPermissionModeV1::Default,
                None,
                Some(&effort),
                None,
            )
            .unwrap();
        assert_eq!(session.launch, launch);
        for arguments in [
            &launch.arguments,
            session.resume_arguments.as_ref().unwrap(),
        ] {
            assert_eq!(
                claude_settings_documents(arguments),
                std::slice::from_ref(&expected)
            );
            assert!(
                arguments
                    .windows(2)
                    .any(|pair| pair == ["--effort", "xhigh"])
            );
        }
    }
    assert_eq!(fs::read(&managed).unwrap(), managed_contents);
}

/// Claude Code asks who continues a conversation that began on another
/// account. Only a conversation Dure moved carries the answer, in the launch
/// and in the recipe that restarts it.
#[test]
fn only_a_moved_claude_conversation_launches_without_the_account_question() {
    let root = tempfile::tempdir().unwrap();
    let (provider, _, hooks) = claude_with_managed_hooks(root.path());
    let claude = ProviderIdV1::new("claude").unwrap();
    for (account_moved, expected) in [
        (
            true,
            serde_json::json!({
                "hooks": hooks,
                "env": { "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1" },
            }),
        ),
        (false, serde_json::json!({ "hooks": hooks })),
    ] {
        let session = provider
            .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                provider_id: &claude,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                provider_conversation_fork: None,
                provider_conversation_ref: Some(CONVERSATION),
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved,
                launch_features: &BTreeSet::new(),
                names_default_mode: false,
            })
            .unwrap();
        for arguments in [
            &session.launch.arguments,
            session.resume_arguments.as_ref().unwrap(),
        ] {
            assert_eq!(
                claude_settings_documents(arguments),
                std::slice::from_ref(&expected)
            );
        }
    }
}

/// An Agent Dure put on Claude Code by itself starts and starts again in the
/// Default mode, whatever mode its account stores, until a person picks one
/// (#2857).
#[test]
fn claude_is_told_its_default_mode_where_nobody_chose_it() {
    let root = tempfile::tempdir().unwrap();
    let (provider, _, _) = claude_with_managed_hooks(root.path());
    let claude = ProviderIdV1::new("claude").unwrap();
    for (names_default_mode, permission_mode, expected) in [
        (true, ProviderPermissionModeV1::Default, Some("default")),
        (false, ProviderPermissionModeV1::Default, None),
        (
            true,
            ProviderPermissionModeV1::AutoEdit,
            Some("acceptEdits"),
        ),
        (true, ProviderPermissionModeV1::Plan, Some("plan")),
    ] {
        let session = provider
            .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                provider_id: &claude,
                permission_mode: &permission_mode,
                model: None,
                effort: None,
                provider_conversation_fork: None,
                provider_conversation_ref: Some(CONVERSATION),
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved: false,
                launch_features: &BTreeSet::new(),
                names_default_mode,
            })
            .unwrap();
        for arguments in [
            &session.launch.arguments,
            session.resume_arguments.as_ref().unwrap(),
        ] {
            let named: Vec<_> = arguments
                .windows(2)
                .filter(|pair| pair[0] == "--permission-mode")
                .map(|pair| pair[1].as_str())
                .collect();
            assert_eq!(named, expected.as_slice(), "{arguments:?}");
        }
    }
}

/// A launch feature joins the launch's one settings document beside the
/// managed hooks and a moved conversation's answer, in the launch and in the
/// recipe that restarts it, and the plan names its one-time question. With it
/// off nothing is added.
#[test]
fn claude_code_mode_joins_the_one_settings_document_of_launch_and_resume() {
    let root = tempfile::tempdir().unwrap();
    let (provider, _, hooks) = claude_with_managed_hooks(root.path());
    let claude = ProviderIdV1::new("claude").unwrap();
    let code_mode =
        BTreeSet::from([
            dure_app::ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap(),
        ]);
    for (features, account_moved, expected) in [
        (
            &code_mode,
            false,
            serde_json::json!({
                "hooks": hooks,
                "env": { "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1" },
            }),
        ),
        (
            &code_mode,
            true,
            serde_json::json!({
                "hooks": hooks,
                "env": {
                    "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1",
                    "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1",
                },
            }),
        ),
        (
            &BTreeSet::new(),
            false,
            serde_json::json!({ "hooks": hooks }),
        ),
    ] {
        let session = provider
            .session_launch_plan(AgentProviderSessionLaunchRequestV1 {
                provider_id: &claude,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                provider_conversation_fork: None,
                provider_conversation_ref: Some(CONVERSATION),
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved,
                launch_features: features,
                names_default_mode: false,
            })
            .unwrap();
        for arguments in [
            &session.launch.arguments,
            session.resume_arguments.as_ref().unwrap(),
        ] {
            assert_eq!(
                claude_settings_documents(arguments),
                std::slice::from_ref(&expected)
            );
        }
        // The plan names Code Mode's one-time question for the Host.
        assert_eq!(
            session.first_run_prompts,
            features.iter().cloned().collect::<Vec<_>>()
        );
    }
}

/// A launcher integration bound to a channel, as a host's published
/// document gives it. On Windows it is Codex's driver.
struct ChannelLauncher(String);

impl ProviderRuntimeIntegrationSource for ChannelLauncher {
    fn app_channel(&self) -> Option<&str> {
        Some("stable")
    }

    fn integration(
        &self,
        _: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        let path = self.0.clone();
        Ok(if cfg!(windows) {
            ProviderRuntimeIntegrationV1::SettingsFile { path }
        } else {
            ProviderRuntimeIntegrationV1::CommandWrapper { path }
        })
    }
}

#[test]
fn a_provider_missing_under_its_launcher_is_refused_before_admission() {
    let root = tempfile::tempdir().unwrap();
    let launcher = root.path().join(if cfg!(windows) {
        "managed-codex-driver.json"
    } else {
        "launcher.sh"
    });
    write_fixture_executable(&launcher, "#!/bin/sh\nexec \"$@\"\n");
    let installed = root.path().join("codex");
    write_fixture_executable(&installed, "#!/bin/sh\nexit 0\n");
    let codex = ProviderIdV1::new("codex").unwrap();
    for (executable, refused) in [
        (installed.to_str().unwrap(), false),
        ("dure-missing-provider-fixture", true),
    ] {
        let provider = BundledAgentProvider::new(
            "test.channel.codex",
            "Codex",
            "codex",
            executable,
            Arc::new(ChannelLauncher(launcher.to_str().unwrap().into())),
            test_structured_sessions([]),
        );
        let launch =
            provider.launch_plan(&codex, &ProviderPermissionModeV1::Default, None, None, None);
        let session = provider.session_launch_plan(AgentProviderSessionLaunchRequestV1 {
            provider_id: &codex,
            permission_mode: &ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: &BTreeSet::new(),
            names_default_mode: false,
        });
        if refused {
            assert_eq!(
                launch.unwrap_err().as_str(),
                "provider_executable_unavailable"
            );
            assert_eq!(
                session.unwrap_err().as_str(),
                "provider_executable_unavailable"
            );
        } else {
            let launch = launch.unwrap();
            assert!(
                launch
                    .arguments
                    .contains(&launcher.to_str().unwrap().into())
            );
            assert!(launch.arguments.contains(&executable.into()));
            assert!(session.is_ok());
        }
    }
}
