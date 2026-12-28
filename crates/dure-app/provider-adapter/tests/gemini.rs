use dure_app::{AgentProviderPromptTargetV1, ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, NativeProviderLaunch,
    native_provider_command_with_initial_prompt, native_provider_launch_plan_with_initial_prompt,
};

#[test]
fn gemini_carries_the_prompt_on_fresh_launches_and_windows_resumes() {
    let provider = ProviderIdV1::new("gemini").unwrap();
    let prompt = "Review 'quoted'\n한글";
    let plan = native_provider_launch_plan_with_initial_prompt(
        &provider,
        &ProviderPermissionModeV1::AutoEdit,
        None,
        None,
        NativeProviderConversationReference::Fresh,
        Some(prompt),
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.executable, "gemini");
    assert_eq!(
        plan.arguments,
        ["--approval-mode=auto_edit", "--prompt-interactive", prompt]
    );
    for launch in [NativeProviderLaunch::Managed, NativeProviderLaunch::Direct] {
        assert_eq!(
            launch.prompt_target(&provider, None),
            Some(AgentProviderPromptTargetV1::LaunchArgument)
        );
        assert_eq!(
            launch.prompt_target(&provider, Some("conversation-1")),
            Some(if cfg!(windows) {
                AgentProviderPromptTargetV1::LaunchArgument
            } else {
                AgentProviderPromptTargetV1::ProviderEvent
            })
        );
    }
}

#[test]
fn gemini_resumes_the_exact_conversation_with_the_runners_prompt_delivery() {
    let provider = ProviderIdV1::new("gemini").unwrap();
    let resume = |prompt| {
        native_provider_launch_plan_with_initial_prompt(
            &provider,
            &ProviderPermissionModeV1::AutoEdit,
            Some(&dure_app::AgentSpawnModelSelectionV1::parse("gemini-3.8-flash").unwrap()),
            None,
            NativeProviderConversationReference::Exact("conversation-1"),
            prompt,
        )
    };
    let plan = resume(None).unwrap().unwrap();
    assert_eq!(plan.executable, "gemini");
    assert_eq!(
        plan.arguments,
        [
            "--approval-mode=auto_edit",
            "--model",
            "gemini-3.8-flash",
            "--resume",
            "conversation-1"
        ]
    );
    let prompt = "Review 'quoted'\n한글";
    let prepared: Vec<_> = std::iter::once(plan.executable)
        .chain(plan.arguments)
        .collect();
    if cfg!(windows) {
        let mut expected = prepared.clone();
        expected.extend(["--prompt-interactive".to_owned(), prompt.to_owned()]);
        let plan = resume(Some(prompt)).unwrap().unwrap();
        assert_eq!(
            std::iter::once(plan.executable)
                .chain(plan.arguments)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            native_provider_command_with_initial_prompt(
                &provider,
                Some("conversation-1"),
                prepared,
                prompt
            )
            .unwrap(),
            expected
        );
        return;
    }
    assert_eq!(
        resume(Some(prompt)).unwrap_err().as_str(),
        "initial_prompt_launch_unsupported"
    );
    assert_eq!(
        native_provider_command_with_initial_prompt(
            &provider,
            Some("conversation-1"),
            prepared,
            prompt
        )
        .unwrap_err()
        .as_str(),
        "initial_prompt_launch_unsupported"
    );
}

/// The native smoke consumes actual product launch plans, not duplicated flags.
#[test]
#[ignore = "materialized by the isolated Gemini Hmux conformance runner"]
fn publish_gemini_conformance_launches() {
    let output = std::env::var("DURE_QA_GEMINI_PLANS").expect("fixture-owned output path");
    let provider = ProviderIdV1::new("gemini").unwrap();
    let model = "gemini-3.8-flash";
    let mut plans = serde_json::Map::new();
    for (name, permission, conversation, prompt) in [
        (
            "initial",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_GEMINI_INITIAL 한글 'quoted'\nSecond line",
        ),
        (
            "default",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_GEMINI_DEFAULT",
        ),
        (
            "auto_edit",
            ProviderPermissionModeV1::AutoEdit,
            None,
            "DURE_GEMINI_AUTO_EDIT",
        ),
        (
            "yolo",
            ProviderPermissionModeV1::SkipPermissions,
            None,
            "DURE_GEMINI_YOLO",
        ),
        (
            "decoy",
            ProviderPermissionModeV1::Default,
            None,
            "DURE_GEMINI_DECOY",
        ),
        (
            "resume",
            ProviderPermissionModeV1::Default,
            Some("__DURE_RESUME__"),
            "DURE_GEMINI_RESUME",
        ),
        (
            "resume_no_hooks",
            ProviderPermissionModeV1::Default,
            Some("__DURE_RESUME__"),
            "DURE_GEMINI_RESUME_NO_HOOKS",
        ),
    ] {
        let brief = NativeProviderLaunch::Managed
            .prompt_target(&provider, conversation)
            .unwrap()
            == AgentProviderPromptTargetV1::ProviderEvent;
        let plan = native_provider_launch_plan_with_initial_prompt(
            &provider,
            &permission,
            Some(&dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            None,
            conversation.map_or(
                NativeProviderConversationReference::Fresh,
                NativeProviderConversationReference::Exact,
            ),
            (!brief).then_some(prompt),
        )
        .unwrap()
        .unwrap();
        plans.insert(name.into(), serde_json::json!({"executable": plan.executable, "arguments": plan.arguments, "prompt": prompt, "model": model, "brief": brief}));
    }
    std::fs::write(output, serde_json::to_vec(&plans).unwrap()).unwrap();
}
