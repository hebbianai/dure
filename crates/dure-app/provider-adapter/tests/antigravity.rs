use dure_app::{
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1, ProviderPermissionModeV1,
};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_accepts_input_while_working,
    native_provider_launch_plan_with_initial_prompt,
};

fn plan(
    permission: ProviderPermissionModeV1,
    conversation: NativeProviderConversationReference<'_>,
) -> Vec<String> {
    native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("antigravity").unwrap(),
        &permission,
        Some(&AgentSpawnModelSelectionV1::parse("gemini-4-neon").unwrap()),
        Some(&AgentSpawnEffortSelectionV1::parse("high").unwrap()),
        conversation,
        Some("Review 'quoted'\n한글"),
    )
    .unwrap()
    .unwrap()
    .arguments
}

/// agy 1.5.30 `--help`: `--mode` (accept-edits, auto, plan),
/// `--dangerously-skip-permissions`, `--model`, `--effort`
/// (none|low|medium|high|xhigh|max), `--conversation`, `--prompt-interactive`.
/// Without a mode it starts in Auto, which approves on its own, so Default
/// selects the mode that asks first through the session-only settings.
#[test]
fn antigravity_runs_the_selected_permission_model_and_effort() {
    let selection = [
        "--model",
        "gemini-4-neon",
        "--effort",
        "high",
        "--prompt-interactive",
        "Review 'quoted'\n한글",
    ];
    for (permission, flags) in [
        (
            ProviderPermissionModeV1::Default,
            &["--settings", "{\"agentMode\":\"\"}"][..],
        ),
        (
            ProviderPermissionModeV1::AutoEdit,
            &["--mode", "accept-edits"][..],
        ),
        (ProviderPermissionModeV1::Plan, &["--mode", "plan"][..]),
        (
            ProviderPermissionModeV1::SkipPermissions,
            &["--dangerously-skip-permissions"][..],
        ),
    ] {
        assert_eq!(
            plan(permission, NativeProviderConversationReference::Fresh),
            [flags, &selection[..]].concat(),
        );
    }
}

#[test]
fn antigravity_resumes_the_exact_conversation_with_its_selection() {
    assert_eq!(
        plan(
            ProviderPermissionModeV1::AutoEdit,
            NativeProviderConversationReference::Exact("conversation-1"),
        ),
        [
            "--mode",
            "accept-edits",
            "--model",
            "gemini-4-neon",
            "--effort",
            "high",
            "--conversation",
            "conversation-1",
            "--prompt-interactive",
            "Review 'quoted'\n한글",
        ]
    );
}

#[test]
fn antigravity_accepts_input_while_working() {
    assert!(native_provider_accepts_input_while_working(
        &ProviderIdV1::new("antigravity").unwrap()
    ));
}
