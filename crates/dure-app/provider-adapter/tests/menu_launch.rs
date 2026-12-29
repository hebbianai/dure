use dure_app::{AgentProviderPromptTargetV1, ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, NativeProviderLaunch,
    native_provider_launch_plan_with_initial_prompt, provider_shutdown_message,
};

#[test]
fn installed_menu_providers_deliver_the_first_turn_at_launch() {
    let prompt = "Describe /tmp/image with spaces.png\n한글 'quoted'";
    let framed = format!("\n{prompt}");
    let goose_prompt = format!("--text={prompt}");
    for id in [
        "goose",
        "hermes",
        "gemini",
        "cursor",
        "copilot",
        "grok",
        "droid",
        "auggie",
        "qwen-code",
        "cline",
        "continue",
        "kilocode",
        "mistral-vibe",
        "antigravity",
        "openclaude",
        "oh-my-pi",
        "command-code",
    ] {
        if provider_shutdown_message(id).is_some() {
            assert_shutdown(id);
            continue;
        }
        let provider = ProviderIdV1::new(id).unwrap();
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some(prompt),
        )
        .unwrap();
        let plan =
            plan.unwrap_or_else(|| panic!("{id}: installed menu provider has no launch plan"));
        assert_eq!(
            plan.arguments.last().map(String::as_str),
            Some(if id == "goose" {
                goose_prompt.as_str()
            } else if matches!(
                id,
                "droid" | "auggie" | "cline" | "continue" | "openclaude" | "command-code"
            ) {
                framed.as_str()
            } else {
                prompt
            }),
            "{id}: prompt must be preserved as one argument"
        );
        assert_eq!(
            NativeProviderLaunch::Direct.prompt_target(&provider, None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
            "{id}"
        );
    }
}

#[test]
fn auggie_delivers_one_literal_message_even_for_commands_and_file_references() {
    let provider = ProviderIdV1::new("auggie").unwrap();
    for prompt in [
        "--help",
        "-p",
        "/review changes",
        "@notes.md",
        "first\n한글 'quoted'",
    ] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some(prompt),
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.executable, "auggie");
        assert_eq!(plan.arguments, ["--", &format!("\n{prompt}")]);
    }
}

#[test]
fn auggie_resumes_by_session_id_and_keeps_the_model_before_the_prompt() {
    let provider = ProviderIdV1::new("auggie").unwrap();
    let model = dure_app::AgentSpawnModelSelectionV1::parse("fixture-model").unwrap();
    let placeholder = "__DURE_CONVERSATION__";
    for id in [
        "2559c882-de3f-499c-af76-5caac7aa1f07",
        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
    ] {
        let plan = dure_provider_adapter::native_provider_session_launch_plan(
            &provider,
            &ProviderPermissionModeV1::Default,
            Some(&model),
            None,
            NativeProviderConversationReference::Exact(id),
            placeholder,
        )
        .unwrap()
        .unwrap();
        let args = ["--model", "fixture-model", "--session", id];
        assert_eq!(plan.launch.arguments, args);
        assert_eq!(
            plan.resume_arguments.unwrap(),
            ["--model", "fixture-model", "--session", placeholder]
        );
        let command = dure_provider_adapter::native_provider_command_with_initial_prompt(
            &provider,
            Some(id),
            std::iter::once(plan.launch.executable)
                .chain(plan.launch.arguments)
                .collect(),
            "/review",
        )
        .unwrap();
        assert_eq!(
            command,
            [
                "auggie",
                "--model",
                "fixture-model",
                "--session",
                id,
                "--",
                "\n/review"
            ]
        );
    }
}

#[test]
fn auggie_rejects_session_prefixes_and_paths_for_exact_resume() {
    for id in [
        "2559c882",
        "2559c882-de3f-499c-af76-5caac7aa1f0",
        "01ARZ3NDEKTSV4RRFFQ69G5FA",
        "session.jsonl",
    ] {
        assert_eq!(
            dure_provider_adapter::native_provider_launch_plan(
                &ProviderIdV1::new("auggie").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Exact(id),
            )
            .unwrap_err()
            .as_str(),
            "conversation_resume_identity_invalid"
        );
    }
}

#[test]
fn continue_does_not_fabricate_an_exact_resume_command() {
    let provider = ProviderIdV1::new("continue").unwrap();
    let plan = dure_provider_adapter::native_provider_session_launch_plan(
        &provider,
        &ProviderPermissionModeV1::Default,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        "__DURE_CONVERSATION__",
    )
    .unwrap()
    .unwrap();
    assert!(plan.resume_arguments.is_none());
    assert_eq!(
        native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact("existing"),
            None
        )
        .unwrap_err()
        .as_str(),
        "conversation_resume_unsupported"
    );
}

#[test]
fn cline_keeps_the_chosen_approval_mode_in_the_restart_recipe() {
    let provider = ProviderIdV1::new("cline").unwrap();
    for (mode, flag) in [
        (ProviderPermissionModeV1::Default, "--auto-approve=false"),
        (
            ProviderPermissionModeV1::SkipPermissions,
            "--auto-approve=true",
        ),
    ] {
        let plan = dure_provider_adapter::native_provider_session_launch_plan(
            &provider,
            &mode,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            "__DURE_CONVERSATION__",
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.launch.arguments, ["--tui", flag]);
        assert_eq!(
            plan.resume_arguments.unwrap(),
            ["--tui", flag, "--id", "__DURE_CONVERSATION__"]
        );
    }
}

#[test]
fn cline_keeps_the_initial_prompt_in_interactive_mode() {
    let provider = ProviderIdV1::new("cline").unwrap();
    let plan = native_provider_launch_plan_with_initial_prompt(
        &provider,
        &ProviderPermissionModeV1::Default,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        Some("describe the image"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        plan.arguments,
        [
            "--tui",
            "--auto-approve=false",
            "--",
            "\ndescribe the image"
        ]
    );
}

/// Qualify the actual launch argv against installed CLI parsers without starting
/// a conversation; the optional output is consumed by isolated PTY QA.
#[test]
#[ignore = "requires the installed menu CLIs under qualification"]
fn installed_clis_accept_interactive_first_turn_arguments() {
    let mut plans = Vec::new();
    for id in [
        "goose",
        "hermes",
        "gemini",
        "cursor",
        "copilot",
        "grok",
        "droid",
        "auggie",
        "qwen-code",
        "cline",
        "continue",
        "kilocode",
        "mistral-vibe",
        "antigravity",
        "openclaude",
        "oh-my-pi",
        "command-code",
    ] {
        if provider_shutdown_message(id).is_some() {
            assert_shutdown(id);
            continue;
        }
        let provider = ProviderIdV1::new(id).unwrap();
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some("Describe /tmp/image with spaces.png\n한글 'quoted'"),
        )
        .unwrap()
        .unwrap();
        let output = std::process::Command::new(&plan.executable)
            .arg("--help")
            .args(&plan.arguments)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{id}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        plans.push(serde_json::json!({"provider": id, "executable": plan.executable, "arguments": plan.arguments}));
    }
    if let Some(path) = std::env::var_os("DURE_QA_MENU_PLANS") {
        std::fs::write(path, serde_json::to_vec_pretty(&plans).unwrap()).unwrap();
    }
}

#[test]
fn positional_first_turn_text_cannot_become_a_cli_option() {
    for id in [
        "codex",
        "cursor",
        "grok",
        "droid",
        "cline",
        "continue",
        "mistral-vibe",
        "openclaude",
        "oh-my-pi",
        "command-code",
    ] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &ProviderIdV1::new(id).unwrap(),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some("--help"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            &plan.arguments[plan.arguments.len() - 2..],
            [
                "--",
                if matches!(
                    id,
                    "droid" | "cline" | "continue" | "openclaude" | "command-code" | "oh-my-pi"
                ) {
                    "\n--help"
                } else {
                    "--help"
                }
            ],
            "{id}"
        );
    }
}

#[test]
#[cfg(unix)]
fn amp_initial_input_uses_finite_stdin_without_interpreting_text_or_arguments() {
    let prompt = "한글 'quoted'\n$(exit 99) `exit 98` --help";
    let script = "printf '%s\\n' \"$1\" \"$2\"; /bin/cat";
    let command = dure_provider_adapter::native_provider_command_with_initial_prompt(
        &ProviderIdV1::new("amp").unwrap(),
        None,
        [
            "/bin/sh",
            "-c",
            script,
            "dure-fixture",
            "thread with spaces",
            "$(exit 97)",
        ]
        .map(str::to_string)
        .into(),
        prompt,
    )
    .unwrap();
    let output = std::process::Command::new(&command[0])
        .args(&command[1..])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("thread with spaces\n$(exit 97)\n{prompt}")
    );
}

#[test]
fn goose_only_runs_a_turn_when_given_input() {
    if provider_shutdown_message("goose").is_some() {
        return assert_shutdown("goose");
    }
    let provider = ProviderIdV1::new("goose").unwrap();
    for prompt in [None, Some("inspect this image")] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            prompt,
        )
        .unwrap()
        .unwrap();
        match prompt {
            None => assert_eq!(plan.arguments, ["session"]),
            Some(text) => assert_eq!(
                plan.arguments,
                ["run", "--interactive", &format!("--text={text}")]
            ),
        }
    }
}

#[test]
fn launch_input_accepts_the_composer_byte_limit_and_rejects_invalid_input() {
    let provider = ProviderIdV1::new("gemini").unwrap();
    for prompt in ["x".repeat(16 * 1024), "한".repeat(5461)] {
        assert!(
            native_provider_launch_plan_with_initial_prompt(
                &provider,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Fresh,
                Some(&prompt)
            )
            .is_ok()
        );
    }
    for prompt in [
        "x".repeat(16 * 1024 + 1),
        "한".repeat(5462),
        "a\0b".into(),
        String::new(),
    ] {
        assert_eq!(
            native_provider_launch_plan_with_initial_prompt(
                &provider,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                NativeProviderConversationReference::Fresh,
                Some(&prompt)
            )
            .unwrap_err()
            .as_str(),
            "initial_prompt_invalid"
        );
    }
}

#[test]
fn cline_only_takes_the_brief_on_the_command_line_when_fresh() {
    let provider = ProviderIdV1::new("cline").unwrap();
    for launch in [NativeProviderLaunch::Managed, NativeProviderLaunch::Direct] {
        assert_eq!(
            launch.prompt_target(&provider, None),
            Some(AgentProviderPromptTargetV1::LaunchArgument)
        );
        assert_eq!(
            launch.prompt_target(&provider, Some("conversation-1")),
            Some(AgentProviderPromptTargetV1::ProviderEvent)
        );
    }
    let resume = |prompt| {
        native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact("conversation-1"),
            prompt,
        )
    };
    assert_eq!(
        resume(None).unwrap().unwrap().arguments,
        ["--tui", "--auto-approve=false", "--id", "conversation-1"]
    );
    assert_eq!(
        resume(Some("follow up")).unwrap_err().as_str(),
        "initial_prompt_launch_unsupported"
    );
}

#[test]
fn command_code_resume_does_not_claim_to_deliver_an_ignored_prompt() {
    assert_eq!(
        NativeProviderLaunch::Direct
            .prompt_target(&ProviderIdV1::new("command-code").unwrap(), Some("session")),
        Some(AgentProviderPromptTargetV1::ProviderEvent)
    );
}

/// Exercise the installed parser library with inert subcommand actions, never
/// invoke a provider's login/logout handlers during transport qualification.
#[test]
#[ignore = "requires DURE_QA_COMMANDER pointing to Command Code's installed commander module"]
fn framed_prompts_remain_input_through_the_installed_commander_parser() {
    let module = std::env::var_os("DURE_QA_COMMANDER").expect("DURE_QA_COMMANDER");
    let script = r#"const {Command}=require(process.argv[1]); const p=new Command(); let result;
p.argument('[prompt]').action(value=>{result=['prompt',value]});
for(const name of ['login','logout','publish','review']) p.command(name).action(()=>{result=['command',name]});
p.parse(['node','fixture',...process.argv.slice(2)]); process.stdout.write(JSON.stringify(result));"#;
    for prompt in [
        "login",
        "logout",
        "publish",
        "review",
        "--help",
        "-p",
        "hello\n한글",
    ] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &ProviderIdV1::new("command-code").unwrap(),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some(prompt),
        )
        .unwrap()
        .unwrap();
        let output = std::process::Command::new("node")
            .arg("-e")
            .arg(script)
            .arg(&module)
            .args(plan.arguments)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
            serde_json::json!(["prompt", format!("\n{prompt}")])
        );
    }
}

#[test]
#[ignore = "requires Python argparse to qualify named prompt syntax"]
fn named_initial_input_cannot_be_interpreted_as_a_help_flag() {
    let script = "import argparse,json; p=argparse.ArgumentParser(); p.add_argument('--text', '-q', dest='prompt'); print(json.dumps(p.parse_args().prompt))";
    for id in ["goose", "hermes"] {
        if provider_shutdown_message(id).is_some() {
            assert_shutdown(id);
            continue;
        }
        let plan = native_provider_launch_plan_with_initial_prompt(
            &ProviderIdV1::new(id).unwrap(),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some("--help"),
        )
        .unwrap()
        .unwrap();
        let output = std::process::Command::new("/usr/bin/python3")
            .arg("-c")
            .arg(script)
            .args(&plan.arguments[2..])
            .output()
            .unwrap();
        assert!(output.status.success(), "{id}");
        assert_eq!(
            serde_json::from_slice::<String>(&output.stdout).unwrap(),
            "--help",
            "{id}"
        );
    }
}

#[test]
fn goose_empty_launch_and_resume_are_valid_managed_command_arguments() {
    if provider_shutdown_message("goose").is_some() {
        return assert_shutdown("goose");
    }
    let plan = dure_provider_adapter::native_provider_session_launch_plan(
        &ProviderIdV1::new("goose").unwrap(),
        &ProviderPermissionModeV1::Default,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        "__DURE_CONVERSATION__",
    )
    .unwrap()
    .unwrap();
    assert!(
        plan.launch
            .arguments
            .iter()
            .all(|argument| !argument.is_empty())
    );
    assert!(
        plan.resume_arguments
            .unwrap()
            .iter()
            .all(|argument| !argument.is_empty())
    );
}

/// Claude's first prompt never rides its command line, where any process
/// listing reads it and a `pkill -f` matching its text stops the agent
/// (#865). The Host types it once Claude reports ready, so every launch path
/// falls back to its typed delivery instead of carrying the text.
#[test]
fn claude_initial_prompt_never_rides_the_command_line() {
    use dure_provider_adapter::native_provider_command_with_initial_prompt;

    let provider = ProviderIdV1::new("claude").unwrap();
    let prompt = "QA-CLAUDE-865\ncorepack pnpm exec vitest run src/lib/example.test.ts";
    for conversation in [None, Some("conversation-865")] {
        assert_eq!(
            NativeProviderLaunch::Direct.prompt_target(&provider, conversation),
            Some(AgentProviderPromptTargetV1::ProviderEvent)
        );
        let reference = conversation.map_or(
            NativeProviderConversationReference::Fresh,
            NativeProviderConversationReference::Exact,
        );
        assert_eq!(
            native_provider_launch_plan_with_initial_prompt(
                &provider,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                reference,
                Some(prompt),
            )
            .unwrap_err()
            .as_str(),
            "initial_prompt_launch_unsupported"
        );
        let prepared = vec![
            "/pinned/claude".to_string(),
            "--settings".to_string(),
            "/fixture/hook-settings.json".to_string(),
        ];
        assert_eq!(
            native_provider_command_with_initial_prompt(&provider, conversation, prepared, prompt)
                .unwrap_err()
                .as_str(),
            "initial_prompt_launch_unsupported"
        );
    }
}

#[test]
fn shutdown_removes_native_offers_and_refuses_fresh_and_exact_plans() {
    assert_shutdown("codebuff");
}

fn assert_shutdown(id: &str) {
    let provider = ProviderIdV1::new(id).unwrap();
    assert!(!dure_provider_adapter::reviewed_native_provider_ids().any(|offered| offered == id));
    assert!(dure_provider_adapter::native_provider_preflight_plan(&provider).is_none());
    for conversation in [
        NativeProviderConversationReference::Fresh,
        NativeProviderConversationReference::Exact("previous"),
    ] {
        let failure = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            conversation,
            None,
        )
        .unwrap_err();
        assert_eq!(failure.as_str(), "provider_service_ended");
    }
}

#[test]
fn shutdown_projection_covers_providers_without_native_adapters() {
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../src/contracts/generated/providerShutdowns.json"
    ))
    .unwrap();
    for (id, entry) in data.as_object().unwrap() {
        let message = dure_provider_adapter::provider_shutdown_message(id).unwrap();
        assert!(message.starts_with(entry["label"].as_str().unwrap()));
        assert_shutdown(id);
    }
    assert_eq!(
        dure_provider_adapter::provider_shutdown_message("codebuff"),
        Some("Codebuff shut down on December 1, 2026. Choose another agent.")
    );
}

#[test]
fn oh_my_pi_asks_before_writes_and_resumes_only_complete_ids() {
    let provider = ProviderIdV1::new("oh-my-pi").unwrap();
    let launch = |conversation| {
        native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            conversation,
            None,
        )
    };
    let flag = "--approval-mode=always-ask";
    assert_eq!(
        launch(NativeProviderConversationReference::Fresh)
            .unwrap()
            .unwrap()
            .arguments,
        [flag]
    );
    let id = "01a2bedc-f0d1-768e-a905-5a8d2e10267e";
    assert_eq!(
        launch(NativeProviderConversationReference::Exact(id))
            .unwrap()
            .unwrap()
            .arguments,
        [flag, "--resume", id]
    );
    for partial in [&id[..8], "session.jsonl"] {
        assert_eq!(
            launch(NativeProviderConversationReference::Exact(partial))
                .unwrap_err()
                .as_str(),
            "conversation_resume_identity_invalid"
        );
    }
}

#[test]
fn oh_my_pi_keeps_skipped_approvals_on_start_and_restart() {
    let plan = dure_provider_adapter::native_provider_session_launch_plan(
        &ProviderIdV1::new("oh-my-pi").unwrap(),
        &ProviderPermissionModeV1::SkipPermissions,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        "__DURE_CONVERSATION__",
    )
    .unwrap()
    .unwrap();
    let flag = "--approval-mode=yolo";
    assert_eq!(plan.launch.arguments, [flag]);
    assert_eq!(
        plan.resume_arguments.unwrap(),
        [flag, "--resume", "__DURE_CONVERSATION__"]
    );
}

#[test]
fn oh_my_pi_only_frames_the_two_help_switches() {
    let provider = ProviderIdV1::new("oh-my-pi").unwrap();
    for (prompt, argument) in [
        ("-h", "\n-h"),
        ("--help", "\n--help"),
        ("--help me", "--help me"),
        ("/help", "/help"),
        ("@notes.md", "@notes.md"),
    ] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Fresh,
            Some(prompt),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            plan.arguments,
            ["--approval-mode=always-ask", "--", argument]
        );
    }
}

#[test]
fn goose_opens_saved_history_without_sending_an_empty_turn() {
    use dure_app::AgentSpawnModelSelectionV1;
    use dure_provider_adapter::native_provider_command_with_initial_prompt;

    let provider = ProviderIdV1::new("goose").unwrap();
    let plan = native_provider_launch_plan_with_initial_prompt(
        &provider,
        &ProviderPermissionModeV1::Default,
        Some(&AgentSpawnModelSelectionV1::parse("gpt-4o").unwrap()),
        None,
        NativeProviderConversationReference::Exact("20261228_1"),
        None,
    )
    .unwrap()
    .unwrap();
    let options = [
        "--model",
        "gpt-4o",
        "--resume",
        "--session-id",
        "20261228_1",
    ];
    assert_eq!(plan.arguments[0], "session");
    assert_eq!(plan.arguments[1..], options);
    let mut command = vec!["/opt/goose".to_owned()];
    command.extend(plan.arguments);
    let with_message = native_provider_command_with_initial_prompt(
        &provider,
        Some("20261228_1"),
        command,
        "--help",
    )
    .unwrap();
    assert_eq!(
        with_message[..4],
        ["/opt/goose", "run", "--interactive", "--text=--help"]
    );
    assert_eq!(with_message[4..], options);
}

#[test]
fn continue_does_not_use_a_hub_package_as_a_model_override() {
    let error = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("continue").unwrap(),
        &ProviderPermissionModeV1::Default,
        Some(&dure_app::AgentSpawnModelSelectionV1::parse("local/fixture").unwrap()),
        None,
        NativeProviderConversationReference::Fresh,
        Some("Review the changes"),
    )
    .unwrap_err();
    assert_eq!(error.as_str(), "model_selection_unsupported");
}

#[test]
fn oh_my_pi_accepts_a_complete_legacy_snowflake_but_not_a_prefix_or_path() {
    let provider = ProviderIdV1::new("oh-my-pi").unwrap();
    let resume = |id| {
        native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact(id),
            None,
        )
    };
    let id = "15c6e93bd08a03fc";
    let plan = resume(id).unwrap().unwrap();
    assert!(
        plan.arguments
            .ends_with(&["--resume".to_owned(), id.to_owned()])
    );
    for invalid in [
        &id[..15],
        "15c6e93bd08a03fc0",
        "15C6E93BD08A03FC",
        "sessions/15c6e93bd08a03fc.jsonl",
    ] {
        assert_eq!(
            resume(invalid).unwrap_err().as_str(),
            "conversation_resume_identity_invalid"
        );
    }
}

#[test]
fn only_a_complete_oh_my_pi_version_can_confirm_approval_support() {
    use dure_provider_adapter::oh_my_pi_supports_approvals as supports;
    assert_eq!(supports("omp/15.4.3\r\n"), Some(false));
    assert_eq!(supports("omp/14.10.0"), Some(false));
    for version in ["omp/15.5.0", "omp/15.10.1", "omp/19.8.15"] {
        assert_eq!(supports(version), Some(true));
    }
    for version in [
        "15.4.3",
        "omp/15.4",
        "omp/15.4.x",
        "omp/15.4.3\nerror",
        "",
        "omp/15.4.3.1",
    ] {
        assert_eq!(supports(version), None, "{version}");
    }
}
