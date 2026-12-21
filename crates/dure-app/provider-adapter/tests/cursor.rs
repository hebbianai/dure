use dure_app::{AgentSpawnModelSelectionV1, ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
    native_provider_permission_arguments,
};

#[test]
fn cursor_plan_preserves_the_model_exact_conversation_and_prompt() {
    let provider = ProviderIdV1::new("cursor").unwrap();
    let model = AgentSpawnModelSelectionV1::parse("fixture-model").unwrap();
    let id = "905bbb07-fb59-4cde-b9ae-ed4af5368299";
    let prompt = "Review 'quoted'\ntext";
    let plan = native_provider_launch_plan_with_initial_prompt(
        &provider,
        &ProviderPermissionModeV1::Plan,
        Some(&model),
        None,
        NativeProviderConversationReference::Exact(id),
        Some(prompt),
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
            "fixture-model",
            "--resume=905bbb07-fb59-4cde-b9ae-ed4af5368299",
            "--",
            prompt,
        ]
    );
}

#[test]
fn cursor_does_not_substitute_auto_review_for_auto_edits_or_bypass_default() {
    let provider = ProviderIdV1::new("cursor").unwrap();
    assert!(
        native_provider_permission_arguments(&provider, &ProviderPermissionModeV1::Default)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        native_provider_permission_arguments(&provider, &ProviderPermissionModeV1::AutoEdit)
            .unwrap_err()
            .as_str(),
        "permission_mode_unsupported"
    );
    assert_eq!(
        native_provider_permission_arguments(&provider, &ProviderPermissionModeV1::SkipPermissions)
            .unwrap(),
        ["--force"]
    );
}
