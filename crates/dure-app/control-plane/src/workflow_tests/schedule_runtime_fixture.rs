use super::*;
use dure_app::AgentSpawnJournalStore;

pub(crate) async fn prepare_project(root: &TempDir, state: &ServiceState) {
    // An existing user branch must not reserve the namespace automated runs need.
    for args in [
        vec!["init", "--quiet", "--initial-branch=automation"],
        vec![
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Initial",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
    }
    let project_root = dunce::canonicalize(root.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "project-1".into(),
        "Fixture project".into(),
        project_root.to_string_lossy().into_owned(),
    )
    .unwrap();
}

pub(super) async fn prepare_schedule(root: &TempDir, state: &ServiceState) {
    prepare_project(root, state).await;
    state
        .store
        .put_schedule(
            &SchedulePutRequestV1 {
                schema_version: SCHEDULE_SCHEMA_VERSION_V1,
                schedule_id: ScheduleIdV1::new("every-minute").unwrap(),
                expected_revision: 0,
                idempotency_key: "schedule-create-every-minute".into(),
                name: "Every minute".into(),
                enabled: true,
                paused_by_removal: false,
                expression: "* * * * *".into(),
                timezone: "UTC".into(),
                target: dure_app::ScheduleTargetV1::RunTemplate(ScheduleRunTemplateV1 {
                    project_id: ProjectIdV1::new("project-1").unwrap(),
                    provider_id: ProviderIdV1::new("codex").unwrap(),
                    prompt: "Run the scheduled task".into(),
                    model: Some(
                        dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap(),
                    ),
                    effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse("xhigh").unwrap()),
                    permission_mode: Some(AgentSpawnPermissionModeV1::Default),
                    execution_profile: AgentExecutionProfileV1::ProviderDefault,
                    worktree: dure_app::ScheduleWorkspacePolicyV1::default(),
                    interaction_preference: None,
                }),
            },
            60_000,
        )
        .await
        .unwrap();
}
