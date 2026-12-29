use super::*;
use dure_app::AgentSpawnJournalStore;
mod claude;
pub(super) mod conversation;
pub(super) mod late_prompt;
mod lifecycle;
mod progress;
mod target;

#[tokio::test]
async fn schedule_permission_defaults_are_inherited_only_without_an_override() {
    for permission in [None, Some("default"), Some("skip_permissions")] {
        let (root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        prepare_project(&root, &state).await;
        state
            .store
            .put_provider_launch_defaults(
                &ProviderLaunchDefaultsPutRequestV1 {
                    schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                    idempotency_key: "schedule-defaults".into(),
                    expected_revision: 0,
                    defaults: BTreeMap::from([(
                        ProviderIdV1::new("codex").unwrap(),
                        ProviderLaunchDefaultV1::new(
                            ProviderLaunchPermissionModeV1::BypassApprovals,
                        ),
                    )]),
                },
                1,
            )
            .await
            .unwrap();
        let mut template = json!({"projectId": "project-1", "providerId": "codex", "prompt": "Run the scheduled task"});
        if let Some(permission) = permission {
            template["permissionMode"] = json!(permission);
        }
        let request: SchedulePutRequestV1 = serde_json::from_value(json!({
            "schemaVersion": 1, "scheduleId": "permissions", "expectedRevision": 0,
            "idempotencyKey": "schedule-create", "name": "Permissions", "enabled": true,
            "expression": "* * * * *", "timezone": "UTC", "runTemplate": template,
        }))
        .unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        schedule_runtime::tick(&state, 120_000).await.unwrap();
        let requests = launcher.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].permission_mode,
            if permission == Some("default") {
                AgentSpawnPermissionModeV1::Default
            } else {
                AgentSpawnPermissionModeV1::SkipPermissions
            },
            "omitted permissions must resolve at the existing provider defaults authority"
        );
    }
}

#[tokio::test]
async fn schedule_starts_on_the_chat_runtime_wherever_the_provider_has_one() {
    type Registry = fn() -> AgentProviderRegistry;
    // Whether the launch is planned on the terminal; `None` means refused.
    let cases: [(Registry, &str, Option<bool>); 4] = [
        // Next to the app, a provider with a chat runtime starts there, like a
        // new agent under the app's Chat default (#552).
        (
            provider_extension::test_codex_structured_agent_provider_registry,
            "codex",
            Some(false),
        ),
        // A provider without one falls back to its terminal session.
        (
            provider_extension::test_codex_structured_agent_provider_registry,
            "claude",
            Some(true),
        ),
        // Without the app, a provider with a chat runtime starts there too
        // instead of being refused at preflight.
        (
            provider_extension::test_unintegrated_provider_registry,
            "codex",
            Some(false),
        ),
        // A provider with neither is still refused, for the same reason.
        (
            provider_extension::test_unintegrated_provider_registry,
            "claude",
            None,
        ),
    ];
    for (registry, provider, native) in cases {
        let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        prepare_project(&root, &state).await;
        state.agent_providers = Arc::new(registry());
        // Folder trust is a scheduled Claude requirement on either runtime.
        trust_in_claude(root.path(), root.path());
        let request: SchedulePutRequestV1 = serde_json::from_value(json!({
            "schemaVersion": 1, "scheduleId": "headless", "expectedRevision": 0,
            "idempotencyKey": "schedule-create", "name": "Headless", "enabled": true,
            "expression": "* * * * *", "timezone": "UTC",
            "runTemplate": {"projectId": "project-1", "providerId": provider, "prompt": "Run the scheduled task"},
        }))
        .unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        schedule_runtime::tick(&state, 120_000).await.unwrap();
        let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
        assert_eq!(occurrences.len(), 1, "{provider}");
        let spawn = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&occurrences[0].idempotency_key)
            .await
            .unwrap();
        let Some(native) = native else {
            assert_eq!(
                occurrences[0].error_code.as_deref(),
                Some("agent_spawn_provider_preflight_failed"),
                "{provider}"
            );
            assert!(spawn.is_none(), "{provider}");
            continue;
        };
        let spawn = spawn.unwrap_or_else(|| panic!("{provider}: {:?}", occurrences[0]));
        assert_eq!(
            occurrences[0].operation_id.as_deref(),
            Some(spawn.operation_id.as_str())
        );
        assert_eq!(
            matches!(spawn.plan.launch, AgentSpawnLaunchPlanV1::NativeCli { .. }),
            native,
            "{provider}: {:?}",
            spawn.plan.launch
        );
        assert_eq!(
            spawn.plan.request.interaction_preference, None,
            "{provider}"
        );
    }
}

#[tokio::test]
async fn failed_schedule_launch_records_the_failed_stage_code() {
    let (root, state, launcher, _) =
        fixture(vec![LaunchOutcome::Reject("hmux_managed_runtime_failed")]).await;
    prepare_schedule(&root, &state).await;
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    let spawn = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&occurrences[0].idempotency_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        spawn.state,
        dure_app::AgentSpawnJournalStateV1::RetryRequired
    );
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Failed
    );
    assert_eq!(
        occurrences[0].operation_id.as_deref(),
        Some(spawn.operation_id.as_str())
    );
    // The stage's own code says what to fix; a generic one does not.
    assert_eq!(
        occurrences[0].error_code.as_deref(),
        Some("hmux_managed_runtime_failed")
    );
}

/// Without the app, the chat runtime opens the provider; one with no login on
/// that host refuses there, and the occurrence must say so.
#[tokio::test]
async fn headless_schedule_records_the_chat_runtime_refusal() {
    let (root, mut state, launcher, _) = fixture(Vec::new()).await;
    prepare_schedule(&root, &state).await;
    state.agent_providers = Arc::new(provider_extension::test_unintegrated_provider_registry());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: true,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert!(launcher.requests().is_empty(), "no terminal session");
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    let spawn = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&occurrences[0].idempotency_key)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        spawn.plan.launch,
        AgentSpawnLaunchPlanV1::StructuredProtocol
    ));
    assert_eq!(
        occurrences[0].operation_id.as_deref(),
        Some(spawn.operation_id.as_str())
    );
    assert_eq!(
        occurrences[0].error_code.as_deref(),
        Some("counting_structured_runtime_unavailable")
    );
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME; run pnpm test:hmux-schedule"]
async fn schedule_run_uses_real_hmux() {
    assert_schedule_run_uses_real_hmux(false).await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME; run pnpm test:hmux-schedule"]
async fn project_root_schedule_run_uses_real_hmux() {
    assert_schedule_run_uses_real_hmux(true).await;
}

async fn assert_schedule_run_uses_real_hmux(project_root: bool) {
    let (root, mut state, _, _) = fixture(vec![]).await;
    if project_root {
        prepare_plain_schedule(&root, &state).await;
    } else {
        prepare_schedule(&root, &state).await;
    }
    let hmux = real_hmux::RealHmux::install(root, &mut state);
    let marker = hmux.root.join("provider-start.txt");
    let marker_quoted = format!("'{}'", marker.to_str().unwrap().replace('\'', "'\\''"));
    // Publish the complete startup evidence atomically, not a partially written argv.
    write_fixture_executable(
        hmux.root.join("codex-fixture"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\" > {marker_quoted}.tmp\nmv {marker_quoted}.tmp {marker_quoted}\nexec sleep 60\n"
        ),
    );
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    let operation = OperationIdV1::new(occurrences[0].operation_id.clone().unwrap()).unwrap();
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        spawn
            .plan
            .request
            .model
            .as_ref()
            .map(|value| value.as_str()),
        Some("gpt-6-astra")
    );
    assert_eq!(
        spawn
            .plan
            .request
            .effort
            .as_ref()
            .map(|value| value.as_str()),
        Some("xhigh")
    );
    let session = spawn
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("real runtime launch did not commit: {spawn:?}"));
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Started,
        "{spawn:?}"
    );
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(
        state
            .store
            .schedule_occurrences(None, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    let started = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(value) = fs::read_to_string(&marker) {
                break value;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let cwd = PathBuf::from(started.lines().next().unwrap());
    if project_root {
        assert_eq!(cwd, dunce::canonicalize(&hmux.root).unwrap());
        assert!(!cwd.join(".git").exists());
    } else {
        assert_ne!(cwd, dunce::canonicalize(&hmux.root).unwrap());
        assert!(cwd.join(".git").is_file());
    }
    assert_eq!(
        started.matches("Run the scheduled task").count(),
        1,
        "{started}"
    );
    assert!(
        started.lines().any(|line| line == "gpt-6-astra"),
        "{started}"
    );
    assert!(
        started
            .lines()
            .any(|line| line == "model_reasoning_effort=xhigh"),
        "{started}"
    );

    let mut body = existing_session_run_body();
    body["session"] = json!(session);
    let created = invoke_orchestration(&state, "real-schedule-enroll", "run.create", body).await;
    complete_report(
        &state,
        &created["receipt"]["context"],
        "real-schedule-complete",
        "Retained from a real Hmux run.",
    )
    .await;
    hmux.stop(&session);
    let (_, result) = state
        .store
        .schedule_occurrence(&occurrences[0].idempotency_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.as_deref(), Some("Retained from a real Hmux run."));
}

#[tokio::test]
async fn due_schedule_reuses_the_spawn_saga_once_per_minute() {
    let (root, state, launcher, prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_schedule(&root, &state).await;
    let project_root = dunce::canonicalize(root.path()).unwrap();
    let scheduled_for_ms = 120_000;

    schedule_runtime::tick(&state, scheduled_for_ms)
        .await
        .unwrap();
    schedule_runtime::tick(&state, scheduled_for_ms)
        .await
        .unwrap();

    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    let output = serde_json::to_value(&occurrences[0]).unwrap();
    assert_eq!(
        output
            .get("launchState")
            .or_else(|| output.get("state"))
            .unwrap(),
        "started",
        "launch acceptance must not report task success"
    );
    assert!(
        output.get("run").is_none(),
        "no completion report exists yet"
    );
    assert!(occurrences[0].operation_id.is_some());
    assert_eq!(launcher.requests().len(), 1);
    assert!(launcher.requests()[0].unattended, "nobody attends it");
    assert_ne!(
        Path::new(&launcher.requests()[0].working_directory),
        project_root
    );
    assert!(
        Path::new(&launcher.requests()[0].working_directory)
            .join(".git")
            .is_file()
    );
    assert_eq!(
        prompt_deliverer.requests().len()
            + launcher
                .requests()
                .iter()
                .filter(|request| request.initial_prompt.is_some())
                .count(),
        1
    );

    let operation = OperationIdV1::new(occurrences[0].operation_id.clone().unwrap()).unwrap();
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        spawn
            .plan
            .request
            .model
            .as_ref()
            .map(|value| value.as_str()),
        Some("gpt-6-astra")
    );
    assert_eq!(
        spawn
            .plan
            .request
            .effort
            .as_ref()
            .map(|value| value.as_str()),
        Some("xhigh")
    );
    let session = spawn
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.clone())
            }
            _ => None,
        })
        .unwrap();
    fs::write(state.hmux_identity.discovery_root.join("current-session.json"), serde_json::to_vec(&json!({
        "schema_version": 1, "session_class": "managed", "lifecycle": "ready", "health": "healthy",
        "session_id": session.session_id, "workspace_id": session.workspace_id, "provider_id": session.provider_id,
        "runner_principal": session.runner_principal, "runner_instance": session.runner_instance,
        "channel_epoch": session.channel_epoch, "host_instance_id": session.host_instance_id,
        "terminal_epoch": session.terminal_epoch,
    })).unwrap()).unwrap();
    let mut body = existing_session_run_body();
    body["session"] = json!(session);
    let created = invoke_orchestration(
        &state,
        "scheduled-report-enroll",
        "run.create",
        body.clone(),
    )
    .await;
    let context = &created["receipt"]["context"];
    let key = &occurrences[0].idempotency_key;
    let (active, result) = state.store.schedule_occurrence(key).await.unwrap().unwrap();
    assert_eq!(
        active.run.as_ref().unwrap().run_id,
        context["target"]["runId"]
    );
    assert!(!active.run.as_ref().unwrap().completed);
    assert!(result.is_none());

    complete_report(
        &state,
        context,
        "scheduled-report-complete",
        "Daily review: two findings retained.",
    )
    .await;
    let (completed, result) = state.store.schedule_occurrence(key).await.unwrap().unwrap();
    assert!(completed.run.as_ref().unwrap().completed);
    assert_eq!(
        result.as_deref(),
        Some("Daily review: two findings retained.")
    );

    // Later work in the same session is a distinct Run, never the result of this trigger.
    body["idempotencyKey"] = json!("scheduled-report-successor");
    let successor =
        invoke_orchestration(&state, "scheduled-report-successor", "run.create", body).await;
    assert_ne!(successor["receipt"]["context"]["target"], context["target"]);
    complete_report(
        &state,
        &successor["receipt"]["context"],
        "scheduled-successor-complete",
        "Unrelated later report.",
    )
    .await;
    assert_eq!(
        state.store.schedule_occurrence(key).await.unwrap().unwrap(),
        (completed.clone(), result.clone())
    );

    // Inspect the result after runtime discovery and the checkout are unavailable.
    fs::rename(
        root.path().join("hmux-fixture"),
        root.path().join("hmux-fixture-closed"),
    )
    .unwrap();
    fs::rename(
        &launcher.requests()[0].working_directory,
        root.path().join("closed-checkout"),
    )
    .unwrap();
    state.store.close().await;
    let reopened = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        reopened.schedule_occurrence(key).await.unwrap().unwrap(),
        (completed, result)
    );
}

pub(super) async fn complete_report(
    state: &ServiceState,
    context: &Value,
    key: &str,
    result: &str,
) {
    invoke_orchestration(
        state,
        key,
        "dispatch.complete",
        json!({
            "schemaVersion": 1, "idempotencyKey": key, "messageId": key,
            "target": context["target"], "expectedDispatchRevision": 1,
            "completedBy": context["participant"], "endpointFence": context["endpointFence"],
            "audience": { "grants": [context["coordinatorGrant"].clone()] },
            "completionCapability": context["completionCapability"], "title": "Automation report",
            "resultMarkdown": result, "completedAtMs": 1_100,
        }),
    )
    .await;
}

pub(super) async fn prepare_project(root: &TempDir, state: &ServiceState) {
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

#[tokio::test]
async fn schedule_launch_replay_survives_a_new_backend_generation_and_head() {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_schedule(&root, &state).await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"CREATE TRIGGER lose_schedule_finish BEFORE UPDATE OF state ON schedule_occurrences
        WHEN NEW.state = 'started' BEGIN SELECT RAISE(ABORT, 'injected lost finish'); END"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let pending = state.store.pending_schedule_occurrences(10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].0.operation_id.is_some());
    assert_eq!(launcher.requests().len(), 1);
    sqlx::query("DROP TRIGGER lose_schedule_finish")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    state.store.close().await;
    state.store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    state.descriptor.generation = "schedule-restarted-generation".into();
    assert!(
        std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "New HEAD"
            ])
            .current_dir(root.path())
            .status()
            .unwrap()
            .success()
    );
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Started
    );
    assert_eq!(occurrences[0].operation_id, pending[0].0.operation_id);
    assert_eq!(launcher.requests().len(), 1);
}

async fn prepare_plain_schedule(root: &TempDir, state: &ServiceState) {
    register_project(
        &state.projects_catalog_path,
        "project-1".into(),
        "Operations".into(),
        dunce::canonicalize(root.path())
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    let body = json!({
        "schemaVersion": 1, "scheduleId": "plain", "expectedRevision": 0,
        "idempotencyKey": "plain-create", "name": "Operations", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": { "projectId": "project-1", "providerId": "codex", "prompt": "Run the scheduled task", "model": "gpt-6-astra", "effort": "xhigh", "worktree": { "kind": "project_root" } }
    });
    let form = schedule_runtime::ScheduleForm::default();
    let created = schedule_runtime::invoke(state, form, "schedule.put", &body)
        .await
        .unwrap();
    assert_eq!(
        created["schedule"]["runTemplate"]["worktree"]["kind"],
        "project_root"
    );
    assert_eq!(
        schedule_runtime::invoke(state, form, "schedule.put", &body)
            .await
            .unwrap(),
        created
    );
}

#[tokio::test]
async fn plain_directory_schedule_reuses_launch_after_restart_and_response_loss() {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_plain_schedule(&root, &state).await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER lose_plain_finish BEFORE UPDATE OF state ON schedule_occurrences WHEN NEW.state = 'started' BEGIN SELECT RAISE(ABORT, 'lost finish'); END").execute(&pool).await.unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        Path::new(&launcher.requests()[0].working_directory),
        dunce::canonicalize(root.path()).unwrap()
    );
    assert!(!root.path().join(".git").exists());
    let pending = state.store.pending_schedule_occurrences(10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].0.operation_id.is_some());
    sqlx::query("DROP TRIGGER lose_plain_finish")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    state.store.close().await;
    state.store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    state.descriptor.generation = "plain-restarted-generation".into();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Started
    );
    assert_eq!(launcher.requests().len(), 1);
    assert!(!root.path().join(".git").exists());
}

#[tokio::test]
async fn project_resolve_uses_the_run_catalog_without_registering_an_app_identity() {
    let (root, state, _, _) = fixture(vec![]).await;
    let path = dunce::canonicalize(root.path()).unwrap();
    fs::create_dir(path.join("child")).unwrap();
    // The canonical catalog treats a fresh backend as empty, without writing a file.
    let empty = project_resolve::resolve(&state, &json!({ "schemaVersion": 1, "path": path }))
        .await
        .unwrap();
    assert!(empty["project"].is_null());
    assert!(!state.projects_catalog_path.exists());
    // A corrupt catalog is unavailable, never an unregistered result.
    crate::fixture_files::write_private(&state.projects_catalog_path, "invalid");
    assert!(
        project_resolve::resolve(&state, &json!({ "schemaVersion": 1, "path": path }))
            .await
            .is_err()
    );
    fs::remove_file(&state.projects_catalog_path).unwrap();
    register_project(
        &state.projects_catalog_path,
        "operations".into(),
        "Operations".into(),
        path.to_string_lossy().into_owned(),
    )
    .unwrap();
    let catalog_before = fs::read(&state.projects_catalog_path).unwrap();
    let found = project_resolve::resolve(
        &state,
        &json!({ "schemaVersion": 1, "path": path.join("child") }),
    )
    .await
    .unwrap();
    assert_eq!(found["project"]["id"], "operations");
    assert_eq!(found["root"], json!(path));
    assert_eq!(
        fs::read(&state.projects_catalog_path).unwrap(),
        catalog_before
    );
    let unregistered = tempfile::tempdir().unwrap();
    let absent = project_resolve::resolve(
        &state,
        &json!({ "schemaVersion": 1, "path": unregistered.path() }),
    )
    .await
    .unwrap();
    assert!(absent["project"].is_null());
}

#[tokio::test]
async fn first_setup_records_why_a_terminal_schedule_did_not_start() {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_project(&root, &state).await;
    state.agent_providers = Arc::new(provider_extension::test_launcher_provider_registry(
        "antigravity",
        "/bin/sh",
    ));
    let request: SchedulePutRequestV1 = serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": "setup", "expectedRevision": 0,
        "idempotencyKey": "schedule-create", "name": "Setup", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": {"projectId": "project-1", "providerId": "antigravity", "prompt": "Run the scheduled task"},
    })).unwrap();
    state.store.put_schedule(&request, 60_000).await.unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 1);
    assert_eq!(
        occurrences[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Failed
    );
    assert_eq!(
        occurrences[0].error_code.as_deref(),
        Some("antigravity_first_setup_open")
    );
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn shutdown_refuses_schedule_creation_but_keeps_old_schedules_editable() {
    use schedule_runtime::{ScheduleForm, invoke};
    let (root, state, launcher, _) = fixture(Vec::new()).await;
    prepare_project(&root, &state).await;
    let mut body = json!({
        "schemaVersion": 1, "scheduleId": "closed", "expectedRevision": 0,
        "idempotencyKey": "create-closed", "name": "Old", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": {"projectId": "project-1", "providerId": "codebuff", "prompt": "Review"},
    });
    let form = ScheduleForm::default();
    let error = invoke(&state, form, "schedule.put", &body)
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "Codebuff shut down on December 1, 2026. Choose another agent."
    );
    assert_eq!(
        error.details.unwrap()["reasonCode"],
        "provider_service_ended"
    );
    let request: SchedulePutRequestV1 = serde_json::from_value(body.clone()).unwrap();
    assert!(
        state
            .store
            .schedule(&request.schedule_id)
            .await
            .unwrap()
            .is_none()
    );
    state.store.put_schedule(&request, 60_000).await.unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let runs = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(
        runs[0].error_code.as_deref(),
        Some("provider_service_ended.codebuff")
    );
    assert!(runs[0].operation_id.is_none());
    body["expectedRevision"] = json!(1);
    body["idempotencyKey"] = json!("edit-closed");
    body["enabled"] = json!(false);
    body["name"] = json!("Archived");
    let edited = invoke(&state, form, "schedule.put", &body).await.unwrap();
    assert_eq!(edited["schedule"]["enabled"], false);
    assert_eq!(edited["schedule"]["name"], "Archived");
    invoke(&state, form, "schedule.delete", &json!({
        "schemaVersion": 1, "scheduleId": "closed", "expectedRevision": 2, "idempotencyKey": "delete-closed"
    })).await.unwrap();
    assert!(launcher.requests().is_empty());
}

fn schedule_model_body(provider: &str) -> Value {
    json!({
        "schemaVersion": 1, "scheduleId": "configured", "expectedRevision": 0,
        "idempotencyKey": "configured-create", "name": "Review", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": { "projectId": "project-1", "providerId": provider,
                         "prompt": "review", "model": "other" }
    })
}

#[tokio::test]
async fn unsupported_schedule_models_can_be_kept_on_rename_or_pause_but_not_enabled_or_changed() {
    for provider in ["amp", "continue"] {
        let (root, state, _, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        let form = schedule_runtime::ScheduleForm::default();
        let mut body = schedule_model_body(provider);
        // An older writer could save this model. Both clients echo it on edits.
        let request: SchedulePutRequestV1 = serde_json::from_value(body.clone()).unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        for (revision, name, enabled) in [
            (1, "Renamed", true),
            (2, "Renamed", false),
            (3, "Paused review", false),
        ] {
            body["expectedRevision"] = json!(revision);
            body["idempotencyKey"] = json!(format!("edit-{revision}"));
            body["enabled"] = json!(enabled);
            body["name"] = json!(name);
            let saved = schedule_runtime::invoke(&state, form, "schedule.put", &body)
                .await
                .unwrap();
            assert_eq!(saved["schedule"]["name"], name);
            assert_eq!(saved["schedule"]["enabled"], enabled);
            assert_eq!(saved["schedule"]["runTemplate"]["model"], "other");
        }
        body["expectedRevision"] = json!(4);
        for (key, enabled, model) in [("enable", true, "other"), ("change", false, "new")] {
            let mut edit = body.clone();
            edit["idempotencyKey"] = json!(key);
            edit["enabled"] = json!(enabled);
            edit["runTemplate"]["model"] = json!(model);
            let error = schedule_runtime::invoke(&state, form, "schedule.put", &edit)
                .await
                .unwrap_err();
            assert_eq!(
                error.code, "model_selection_unsupported",
                "{provider} {key}"
            );
        }
        schedule_runtime::invoke(
            &state,
            form,
            "schedule.delete",
            &json!({
                "schemaVersion": 1, "scheduleId": "configured", "expectedRevision": 4,
                "idempotencyKey": "delete"
            }),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn schedule_model_is_checked_on_create_even_when_disabled() {
    for provider in ["amp", "continue", "opencode"] {
        let (root, state, _, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        let form = schedule_runtime::ScheduleForm::default();
        let mut body = schedule_model_body(provider);
        body["enabled"] = json!(false);
        let result = schedule_runtime::invoke(&state, form, "schedule.put", &body).await;
        if provider == "opencode" {
            result.unwrap(); // A fresh launch accepts a model even when resume does not.
        } else {
            assert_eq!(
                result.unwrap_err().code,
                "model_selection_unsupported",
                "{provider}"
            );
            body["runTemplate"]["model"] = Value::Null;
            schedule_runtime::invoke(&state, form, "schedule.put", &body)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn legacy_schedule_model_failure_keeps_the_preflight_reason() {
    for provider in ["amp", "continue"] {
        let (root, mut state, launcher, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
            provider,
            "/bin/true",
            false,
        ));
        let request: SchedulePutRequestV1 =
            serde_json::from_value(schedule_model_body(provider)).unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        schedule_runtime::tick(&state, 120_000).await.unwrap();
        let rows = state.store.schedule_occurrences(None, 1).await.unwrap();
        assert_eq!(
            rows[0].error_code.as_deref(),
            Some("model_selection_unsupported"),
            "{provider}"
        );
        assert!(launcher.requests().is_empty());
    }
}
