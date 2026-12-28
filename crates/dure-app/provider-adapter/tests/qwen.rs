use dure_app::{ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
};

#[test]
fn qwen_auto_edit_preserves_exact_resume_and_prompt_without_bypassing_shell_approval() {
    let plan = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("qwen-code").unwrap(),
        &ProviderPermissionModeV1::AutoEdit,
        None,
        None,
        NativeProviderConversationReference::Exact("conversation-1"),
        Some("Review 'quoted'\n한글"),
    )
    .expect("Qwen supports auto_edit independently of yolo")
    .unwrap();
    assert_eq!(plan.executable, "qwen");
    assert_eq!(
        plan.arguments,
        [
            "--approval-mode=auto-edit",
            "--resume",
            "conversation-1",
            "--prompt-interactive",
            "Review 'quoted'\n한글",
        ]
    );
}

#[test]
fn qwen_default_requires_approval_instead_of_inheriting_auto_mode() {
    let plan = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("qwen-code").unwrap(),
        &ProviderPermissionModeV1::Default,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.arguments, ["--approval-mode=default"]);
}

#[test]
#[cfg(not(windows))]
fn managed_briefs_wait_for_the_editor_on_fresh_and_resumed_launches() {
    use dure_provider_adapter::{
        NativeProviderLaunch, native_provider_command_with_initial_prompt,
    };
    for provider in ["qwen-code", "pi"] {
        let provider = ProviderIdV1::new(provider).unwrap();
        for conversation in [None, Some("conversation-1")] {
            assert_eq!(
                NativeProviderLaunch::Managed.prompt_target(&provider, conversation),
                Some(dure_app::AgentProviderPromptTargetV1::ProviderEvent)
            );
            let command = vec!["/fixture/launcher".into(), "/fixture/program".into()];
            assert_eq!(
                native_provider_command_with_initial_prompt(
                    &provider,
                    conversation,
                    command,
                    "Review 'quoted'\n한글"
                )
                .unwrap_err()
                .as_str(),
                "initial_prompt_launch_unsupported"
            );
        }
    }
}

/// Without the hook nobody says when the editor takes a brief, so the Host
/// would hold it for good.
#[test]
#[cfg(windows)]
fn a_managed_launch_without_the_hook_carries_the_brief() {
    use dure_provider_adapter::{
        NativeProviderLaunch, native_provider_command_with_initial_prompt,
    };
    let prompt = "Review 'quoted'\n한글";
    for (provider, tail) in [
        ("qwen-code", vec!["--prompt-interactive", prompt]),
        ("pi", vec!["\nReview 'quoted'\n한글"]),
    ] {
        let provider = ProviderIdV1::new(provider).unwrap();
        for conversation in [None, Some("conversation-1")] {
            assert_eq!(
                NativeProviderLaunch::Managed.prompt_target(&provider, conversation),
                Some(dure_app::AgentProviderPromptTargetV1::LaunchArgument)
            );
            let command = vec!["program".to_string()];
            let command = native_provider_command_with_initial_prompt(
                &provider,
                conversation,
                command,
                prompt,
            )
            .unwrap();
            assert_eq!(command[1..], tail);
        }
    }
}

/// Pi reads the first letter of an argument to tell an option, a file and a
/// message apart, and a message that is one word could name a command.
#[test]
fn a_brief_on_pis_command_line_is_only_ever_a_message() {
    for prompt in ["-v", "--help", "@README.md explain", "install", "say hello"] {
        let plan = native_provider_launch_plan_with_initial_prompt(
            &ProviderIdV1::new("pi").unwrap(),
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact("conversation-1"),
            Some(prompt),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            plan.arguments,
            ["--session", "conversation-1", &format!("\n{prompt}")]
        );
    }
}

/// The native smoke consumes actual product launch plans, not duplicated flags.
#[test]
#[ignore = "materialized by the isolated Qwen Hmux conformance runner"]
fn publish_qwen_conformance_launches() {
    use dure_provider_adapter::NativeProviderLaunch;
    let output = std::env::var("DURE_QA_QWEN_PLANS").expect("fixture-owned output path");
    let provider = ProviderIdV1::new("qwen-code").unwrap();
    let model = "qwen-fixture";
    let mut plans = serde_json::Map::new();
    for (name, permission, conversation, prompt) in [
        (
            "initial",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_QWEN_INITIAL 한글 'quoted'\nSecond line",
        ),
        (
            "default",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_QWEN_DEFAULT",
        ),
        (
            "auto_edit",
            ProviderPermissionModeV1::AutoEdit,
            None,
            "DURE_QWEN_AUTO_EDIT",
        ),
        (
            "yolo",
            ProviderPermissionModeV1::SkipPermissions,
            None,
            "DURE_QWEN_YOLO",
        ),
        (
            "decoy",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_QWEN_DECOY",
        ),
        (
            "resume",
            ProviderPermissionModeV1::Default,
            Some("__DURE_RESUME__"),
            "DURE_QWEN_RESUME",
        ),
    ] {
        assert_eq!(
            NativeProviderLaunch::Managed.prompt_target(&provider, conversation),
            Some(dure_app::AgentProviderPromptTargetV1::ProviderEvent)
        );
        let plan = dure_provider_adapter::native_provider_launch_plan(
            &provider,
            &permission,
            Some(&dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            None,
            conversation.map_or(
                NativeProviderConversationReference::Fresh,
                NativeProviderConversationReference::Exact,
            ),
        )
        .unwrap()
        .unwrap();
        plans.insert(name.into(), serde_json::json!({"executable": plan.executable, "arguments": plan.arguments, "prompt": prompt, "model": model}));
    }
    std::fs::write(output, serde_json::to_vec(&plans).unwrap()).unwrap();
}
