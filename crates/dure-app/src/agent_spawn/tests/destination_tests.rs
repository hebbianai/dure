use super::*;

#[test]
fn explicit_destination_binds_the_plan_without_changing_legacy_wire_or_token() {
    let legacy = create_agent_spawn_plan_v1(draft()).unwrap();
    assert_eq!(
        legacy.plan_token.as_str(),
        "sha256:86c1d20b95b068995c144845e8412f718a18493528b6d140ede705e6ae681b08"
    );
    let document = serde_json::to_value(&legacy).unwrap();
    assert!(
        document["request"]["worktree"]
            .get("checkout_path")
            .is_none()
    );
    assert!(document["request"]["worktree"].get("branch_mode").is_none());
    assert_eq!(
        serde_json::from_value::<AgentSpawnPlanV1>(document).unwrap(),
        legacy
    );

    let drive = if cfg!(windows) { "C:" } else { "" };
    let mut selected = draft();
    if let AgentSpawnWorktreePolicyV1::Dedicated { checkout_path, .. } =
        &mut selected.request.worktree
    {
        *checkout_path = Some(format!("{drive}/selected/work/codex-1"));
    }
    let selected = create_agent_spawn_plan_v1(selected).unwrap();
    assert_ne!(selected.plan_token, legacy.plan_token);
    let mut document = serde_json::to_value(&selected).unwrap();
    assert_eq!(
        serde_json::from_value::<AgentSpawnPlanV1>(document.clone()).unwrap(),
        selected
    );
    document["request"]["worktree"]["checkout_path"] = json!(format!("{drive}/another/codex-1"));
    assert!(serde_json::from_value::<AgentSpawnPlanV1>(document).is_err());
}

#[test]
fn existing_branch_mode_binds_the_plan_without_changing_legacy_defaults() {
    let legacy = create_agent_spawn_plan_v1(draft()).unwrap();
    let mut selected = draft();
    if let AgentSpawnWorktreePolicyV1::Dedicated { branch_mode, .. } =
        &mut selected.request.worktree
    {
        *branch_mode = AgentSpawnBranchModeV1::Existing;
    }
    let selected = create_agent_spawn_plan_v1(selected).unwrap();
    assert_ne!(selected.plan_token, legacy.plan_token);
    let mut document = serde_json::to_value(&selected).unwrap();
    assert_eq!(
        serde_json::from_value::<AgentSpawnPlanV1>(document.clone()).unwrap(),
        selected
    );
    document["request"]["worktree"]["branch_mode"] = json!("create");
    assert!(serde_json::from_value::<AgentSpawnPlanV1>(document).is_err());
}

#[test]
fn cloud_environment_is_bounded_and_bound_to_the_plan() {
    let mut selected = draft();
    selected.launch = AgentSpawnLaunchPlanV1::StructuredProtocol;
    selected.request.worktree = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: None,
    };
    let default = create_agent_spawn_plan_v1(selected.clone()).unwrap();
    for id in [
        "",
        "https://example.com",
        "--option",
        "two words",
        &"a".repeat(257),
    ] {
        selected.request.worktree = AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: Some(id.into()),
        };
        assert!(create_agent_spawn_plan_v1(selected.clone()).is_err());
    }
    selected.request.worktree = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: Some("ws~asenvcfg_saved".into()),
    };
    let plan = create_agent_spawn_plan_v1(selected).unwrap();
    assert_ne!(default.plan_token, plan.plan_token);
    let mut wire = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        serde_json::from_value::<AgentSpawnPlanV1>(wire.clone()).unwrap(),
        plan
    );
    wire["request"]["worktree"]["environmentId"] = json!("ws~asenvcfg_other");
    assert!(serde_json::from_value::<AgentSpawnPlanV1>(wire).is_err());
}
