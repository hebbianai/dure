use dure_app::{
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1, ProviderPermissionModeV1,
};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
    native_provider_resume_command_with_selection, native_provider_session_launch_plan,
};
use hmux_runtime_contract::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;

const UUID: &str = "11111111-2222-3333-4444-555555555555";

fn model(value: &str) -> AgentSpawnModelSelectionV1 {
    AgentSpawnModelSelectionV1::parse(value).unwrap()
}

fn effort(value: &str) -> AgentSpawnEffortSelectionV1 {
    AgentSpawnEffortSelectionV1::parse(value).unwrap()
}

/// Grok Build 2.0.25 `--help` documents `--model <MODEL>` and
/// `--reasoning-effort <EFFORT>` (alias `--effort`) for both `grok` and
/// `cursor-agent agent`.
#[test]
fn grok_runs_the_selected_model_effort_and_permission_mode() {
    let plan = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("grok").unwrap(),
        &ProviderPermissionModeV1::SkipPermissions,
        Some(&model("grok-4.6")),
        Some(&effort("medium")),
        NativeProviderConversationReference::Fresh,
        Some("Review 'quoted'\n한글"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.executable, "grok");
    assert_eq!(
        plan.arguments,
        [
            "--always-approve",
            "--model",
            "grok-4.6",
            "--reasoning-effort",
            "medium",
            "--",
            "Review 'quoted'\n한글",
        ]
    );
}

#[test]
fn grok_session_and_recorded_resume_carry_model_and_reasoning_effort() {
    let grok = ProviderIdV1::new("grok").unwrap();
    let session = native_provider_session_launch_plan(
        &grok,
        &ProviderPermissionModeV1::Default,
        Some(&model("grok-4.6")),
        Some(&effort("xhigh")),
        NativeProviderConversationReference::Exact(UUID),
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        session.launch.arguments,
        [
            "--model",
            "grok-4.6",
            "--reasoning-effort",
            "xhigh",
            "--resume",
            UUID,
        ]
    );
    assert_eq!(
        session.resume_arguments.unwrap(),
        [
            "--model",
            "grok-4.6",
            "--reasoning-effort",
            "xhigh",
            "--resume",
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
        ]
    );

    let recorded = [
        "/bin/grok",
        "--model",
        "grok-4.6",
        "--reasoning-effort",
        "high",
        "--resume",
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
    ]
    .map(str::to_string);
    assert_eq!(
        native_provider_resume_command_with_selection(
            &grok,
            &recorded,
            Some(&model("grok-4.5")),
            Some(&effort("low")),
        )
        .unwrap(),
        [
            "/bin/grok",
            "--model",
            "grok-4.5",
            "--reasoning-effort",
            "low",
            "--resume",
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
        ]
    );
}

#[test]
fn cursor_runs_the_selected_model_and_reasoning_effort() {
    let plan = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("cursor").unwrap(),
        &ProviderPermissionModeV1::Plan,
        Some(&model("grok-4.6")),
        Some(&effort("high")),
        NativeProviderConversationReference::Exact(UUID),
        Some("Plan this change"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.executable, "cursor-agent");
    assert_eq!(
        plan.arguments,
        [
            "agent",
            "--mode",
            "plan",
            "--model",
            "grok-4.6",
            "--reasoning-effort",
            "high",
            &format!("--resume={UUID}"),
            "--",
            "Plan this change",
        ]
    );
}
