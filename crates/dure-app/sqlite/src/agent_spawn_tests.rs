mod busy_writes;
mod lookups;

use std::path::Path;
use std::sync::Arc;

use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1, AgentSpawnAuthorityV1,
    AgentSpawnCommittedWorkspaceV1, AgentSpawnJournalEventBodyV1, AgentSpawnJournalEventV1,
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnLaunchPlanV1,
    AgentSpawnPermissionModeV1, AgentSpawnPlanDraftV1, AgentSpawnPlanV1,
    AgentSpawnPreviewRequestV1, AgentSpawnPromptDigestV1, AgentSpawnRuntimePlanV1,
    AgentSpawnStageDispositionV1, AgentSpawnStageEvidenceV1, AgentSpawnStageInputsV1,
    AgentSpawnStageV1, AgentSpawnWorkspaceLeaseV1, AgentSpawnWorktreePolicyV1,
    AgentTimelineEpochV1, CURRENT_STORE_SCHEMA_VERSION, CapabilityIdV1, DomainStoreErrorV1,
    OperationEventIdV1, OperationIdV1, ProjectIdV1, ProviderIdV1, RuntimeKindIdV1,
    WorkflowSessionGenerationV1, WorkspaceIdV1, create_agent_spawn_plan_v1,
};
use sqlx::Connection;
use tempfile::TempDir;
use tokio::sync::Barrier;

use super::schema::{
    V11_SCHEMA_STATEMENTS, downgrade_workflow_launch_fixture_to_v31, execute_statements,
    writable_connect_options,
};
use super::{AgentSpawnListing, SqliteDomainStore};

fn database_path(temp_dir: &TempDir) -> std::path::PathBuf {
    temp_dir.path().join("domain.sqlite")
}

fn spawn_plan(operation: &str, idempotency_key: &str, prompt: bool) -> AgentSpawnPlanV1 {
    spawn_plan_for(
        operation,
        idempotency_key,
        prompt,
        &format!("agent-{operation}"),
        AgentSpawnWorktreePolicyV1::ProjectRoot,
    )
}

fn spawn_plan_for(
    operation: &str,
    idempotency_key: &str,
    prompt: bool,
    agent_id: &str,
    worktree: AgentSpawnWorktreePolicyV1,
) -> AgentSpawnPlanV1 {
    create_agent_spawn_plan_v1(spawn_draft(
        operation,
        idempotency_key,
        prompt,
        agent_id,
        worktree,
    ))
    .unwrap()
}

pub(crate) fn spawn_draft(
    operation: &str,
    idempotency_key: &str,
    prompt: bool,
    agent_id: &str,
    worktree: AgentSpawnWorktreePolicyV1,
) -> AgentSpawnPlanDraftV1 {
    AgentSpawnPlanDraftV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new(operation).unwrap(),
        authority: AgentSpawnAuthorityV1 {
            backend_id: "dure-backend-a".into(),
            backend_generation: "generation-1".into(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_id: "root_0123456789abcdef0123456789abcdef".into(),
            repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
        },
        request: AgentSpawnPreviewRequestV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            idempotency_key: idempotency_key.into(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            agent_name: "codex-agent".into(),
            worktree,
            provider_conversation_fork: None,
            provider_conversation_ref: Default::default(),
            permission_mode: AgentSpawnPermissionModeV1::Default,
            prompt_digest: prompt.then(|| AgentSpawnPromptDigestV1::sha256("super-secret-prompt")),
            setup_command: None,
            model: None,
            effort: None,
            interaction_preference: None,
            parent: None,
            parent_agent: None,
            parent_client: None,
            send_delivery: None,
            agent_name_supplied: false,
        },
        agent_id: AgentIdV1::new(agent_id).unwrap(),
        workspace_id: WorkspaceIdV1::new(format!("workspace-{operation}")).unwrap(),
        launch: AgentSpawnLaunchPlanV1::NativeCli {
            session_id: format!("session-{operation}"),
            runtime: AgentSpawnRuntimePlanV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                required_capabilities: vec![CapabilityIdV1::new("session.create").unwrap()],
            },
        },
        provider_launch_defaults: None,
    }
}

fn native_launch(plan: &AgentSpawnPlanV1) -> (&str, &AgentSpawnRuntimePlanV1) {
    match &plan.launch {
        AgentSpawnLaunchPlanV1::NativeCli {
            session_id,
            runtime,
        } => (session_id, runtime),
        AgentSpawnLaunchPlanV1::StructuredProtocol => panic!("expected native test plan"),
    }
}

fn event(
    plan: &AgentSpawnPlanV1,
    sequence: u32,
    body: AgentSpawnJournalEventBodyV1,
) -> AgentSpawnJournalEventV1 {
    AgentSpawnJournalEventV1 {
        event_id: OperationEventIdV1::new(format!(
            "event-{}-{sequence}",
            plan.operation_id.as_str()
        ))
        .unwrap(),
        operation_id: plan.operation_id.clone(),
        sequence,
        plan_token: plan.plan_token.clone(),
        body,
        recorded_at_ms: 100 + i64::from(sequence),
    }
}

pub(crate) fn planned(plan: &AgentSpawnPlanV1) -> AgentSpawnJournalEventV1 {
    event(
        plan,
        1,
        AgentSpawnJournalEventBodyV1::Planned {
            plan: Box::new(plan.clone()),
        },
    )
}

fn successful_events(plan: &AgentSpawnPlanV1) -> Vec<AgentSpawnJournalEventV1> {
    assert!(plan.request.prompt_digest.is_none());
    let mut events = launched_events(plan);
    events.push(event(plan, 6, AgentSpawnJournalEventBodyV1::Succeeded));
    events
}

/// A launch up to its committed worktree.
fn worktree_events(plan: &AgentSpawnPlanV1) -> Vec<AgentSpawnJournalEventV1> {
    vec![
        planned(plan),
        event(
            plan,
            2,
            AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: AgentSpawnStageInputsV1::Worktree {
                    workspace_id: plan.workspace_id.clone(),
                    project_root_id: plan.authority.root_id.clone(),
                    repository_id: plan.authority.repository_id.clone(),
                    policy: plan.request.worktree.clone(),
                },
            },
        ),
        event(
            plan,
            3,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::Worktree {
                    workspace_id: plan.workspace_id.clone(),
                    disposition: AgentSpawnStageDispositionV1::AdoptedExisting,
                    lease: None,
                },
            },
        ),
    ]
}

/// A native launch up to its running child.
fn launched_events(plan: &AgentSpawnPlanV1) -> Vec<AgentSpawnJournalEventV1> {
    let mut events = worktree_events(plan);
    events.extend([
        event(
            plan,
            4,
            AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: AgentSpawnStageInputsV1::RuntimeLaunch {
                    agent_id: plan.agent_id.clone(),
                    workspace_id: plan.workspace_id.clone(),
                    session_id: native_launch(plan).0.into(),
                    runtime_kind_id: native_launch(plan).1.runtime_kind_id.clone(),
                    provider_id: plan.request.provider_id.clone(),
                    provider_conversation_fork: plan.request.provider_conversation_fork.clone(),
                    provider_conversation_ref: plan.request.provider_conversation_ref.clone(),
                    permission_mode: plan.request.permission_mode.clone(),
                    setup_command: plan.request.setup_command.clone(),
                    model: plan.request.model.clone(),
                    effort: plan.request.effort.clone(),
                },
            },
        ),
        event(
            plan,
            5,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::RuntimeLaunch {
                    launch_idempotency_key: Some(format!(
                        "spawn-runtime:{}",
                        plan.operation_id.as_str()
                    )),
                    session: WorkflowSessionGenerationV1 {
                        session_id: native_launch(plan).0.into(),
                        workspace_id: plan.workspace_id.as_str().into(),
                        provider_id: plan.request.provider_id.clone(),
                        runner_principal: "runner-principal-1".into(),
                        runner_instance: "runner-instance-1".into(),
                        channel_epoch: "1".into(),
                        host_instance_id: "host-instance-1".into(),
                        terminal_epoch: "terminal-epoch-1".into(),
                    },
                    initial_prompt_accepted: false,
                    startup_gate: None,
                },
            },
        ),
    ]);
    events
}

/// A Chat's launch up to its running child, and the conversation it opened.
fn launched_chat_events(
    plan: &AgentSpawnPlanV1,
) -> (Vec<AgentSpawnJournalEventV1>, AgentInteractionBindingV1) {
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        agent_id: plan.agent_id.clone(),
        provider_id: plan.request.provider_id.clone(),
        execution_profile: plan.request.execution_profile.clone(),
        provider_conversation_ref: Some("thread-1".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-1".into(),
            provider_epoch: "provider-1".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 90,
        updated_at_ms: 90,
    };
    let mut events = worktree_events(plan);
    events.extend([
        event(
            plan,
            4,
            AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: AgentSpawnStageInputsV1::StructuredLaunch {
                    agent_id: plan.agent_id.clone(),
                    workspace_id: plan.workspace_id.clone(),
                    provider_id: plan.request.provider_id.clone(),
                    execution_profile: plan.request.execution_profile.clone(),
                    provider_conversation_ref: plan.request.provider_conversation_ref.clone(),
                },
            },
        ),
        event(
            plan,
            5,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::StructuredLaunch {
                    binding: binding.clone(),
                },
            },
        ),
    ]);
    (events, binding)
}

async fn create_v11_fixture(path: &Path) {
    let mut connection = sqlx::SqliteConnection::connect_with(&writable_connect_options(path))
        .await
        .unwrap();
    execute_statements(&mut connection, V11_SCHEMA_STATEMENTS, "test_fixture")
        .await
        .unwrap();
    sqlx::query(
        r#"
        INSERT INTO store_metadata (
            singleton, schema_version, min_reader_version, min_writer_version
        ) VALUES (1, 11, 1, 1)
        "#,
    )
    .execute(&mut connection)
    .await
    .unwrap();
}

#[tokio::test]
async fn recent_agent_start_reads_only_the_conversations_agent_by_index() {
    use sqlx::Row;
    let dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&dir)).await.unwrap();
    let mut conversations = Vec::new();
    for n in 0..50 {
        let key = format!("recent-{n}");
        let plan = spawn_plan(&key, &key, false);
        for next in &launched_events(&plan)[..4] {
            store.append_agent_spawn_event(next).await.unwrap();
        }
        let failed = AgentSpawnJournalEventBodyV1::StageFailed {
            stage: AgentSpawnStageV1::RuntimeLaunch,
            attempt: 1,
            error_code: "launch_failed".into(),
            error_detail: Some("private /path/to/command".into()),
            may_have_written: None,
        };
        store
            .append_agent_spawn_event(&event(&plan, 5, failed))
            .await
            .unwrap();
        conversations.push(plan.agent_id);
    }
    for next in successful_events(&spawn_plan("other", "other", false)) {
        store.append_agent_spawn_event(&next).await.unwrap();
    }
    sqlx::query("WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 4949)
        INSERT INTO agent_spawn_receipts(operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
        SELECT 'other-' || n,'other-' || n,plan_token,state,last_sequence,
          json_set(receipt_json,'$.plan.agentId','agent-other-' || n),created_at_ms,updated_at_ms
        FROM numbers JOIN agent_spawn_receipts ON operation_id='other'").execute(&store.pool).await.unwrap();
    sqlx::query("INSERT INTO agent_spawn_events(event_id,operation_id,sequence,plan_token,idempotency_key,agent_id,body_json,recorded_at_ms)
        SELECT r.operation_id,r.operation_id,1,r.plan_token,r.idempotency_key,r.planned_agent_id,e.body_json,e.recorded_at_ms
        FROM agent_spawn_receipts r JOIN agent_spawn_events e ON e.operation_id='other' AND e.sequence=1
        WHERE r.operation_id LIKE 'other-%'").execute(&store.pool).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM agent_spawn_receipts")
            .fetch_one(&store.pool)
            .await
            .unwrap(),
        5000
    );
    for analyzed in [false, true] {
        if analyzed {
            sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();
        }
        let explain = format!(
            "EXPLAIN QUERY PLAN {}",
            crate::agent_spawn::RECENT_AGENT_START
        );
        let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(explain))
            .bind(conversations[0].as_str())
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get("detail"))
            .collect();
        assert!(
            plan.iter().any(|step| step.contains("(agent_id=?)")),
            "{plan:?}"
        );
        assert!(
            plan.iter().any(|step| step.contains("(operation_id=?)")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|step| step.starts_with("SCAN e ") || step.starts_with("SCAN r ")),
            "{plan:?}"
        );
        let mut timings = Vec::new();
        for _ in 0..21 {
            let begin = std::time::Instant::now();
            for agent in &conversations {
                let start = store.recent_agent_start(agent).await.unwrap().unwrap();
                assert_eq!(start.code.as_deref(), Some("launch_failed"));
                assert_eq!(start.updated_at_ms, 105);
                assert!(!start.launched);
            }
            timings.push(begin.elapsed());
        }
        timings.sort();
        println!(
            "5000 runs, 50 failed, 50 conversation lookups, analyzed {analyzed}, median {:?}, p95 {:?}, plan {plan:?}",
            timings[10], timings[19]
        );
    }
}

#[tokio::test]
async fn recent_agent_start_never_substitutes_a_recovery_code_for_a_missing_terminal_code() {
    let dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&dir)).await.unwrap();
    let plan = spawn_plan("ended", "ended", false);
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE agent_spawn_receipts SET state = 'failed',
         receipt_json = json_set(receipt_json, '$.state', 'failed',
             '$.recovery.error_code', 'agent_spawn_folder_not_trusted')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(store.recent_agent_start(&plan.agent_id).await.is_err());
}

#[tokio::test]
async fn current_run_children_omits_old_failures_but_keeps_unanswered_folders() {
    let dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&dir)).await.unwrap();
    for (id, code) in [
        ("old", "launch_failed"),
        ("held", "agent_spawn_waiting_for_folder_trust"),
    ] {
        let mut draft = spawn_draft(id, id, false, id, AgentSpawnWorktreePolicyV1::ProjectRoot);
        draft.request.parent_agent = Some(dure_app::AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("lead").unwrap(),
        });
        let plan = create_agent_spawn_plan_v1(draft).unwrap();
        for next in successful_events(&plan).into_iter().take(4) {
            store.append_agent_spawn_event(&next).await.unwrap();
        }
        let failure = event(
            &plan,
            5,
            AgentSpawnJournalEventBodyV1::StageFailed {
                stage: dure_app::AgentSpawnStageV1::RuntimeLaunch,
                attempt: 1,
                error_code: code.into(),
                error_detail: None,
                may_have_written: None,
            },
        );
        store.append_agent_spawn_event(&failure).await.unwrap();
        if id == "held" {
            store
                .hold_agent_start(&dure_app::HeldAgentStartV1 {
                    operation_id: plan.operation_id,
                    folder: "/work".into(),
                    prompt: None,
                    held_at_ms: failure.recorded_at_ms,
                })
                .await
                .unwrap();
        }
    }
    let held = [AgentIdV1::new("held").unwrap()];
    assert_eq!(store.current_run_children().await.unwrap(), held);

    // One damaged receipt hides neither the other children nor the names in use.
    sqlx::query("UPDATE agent_spawn_receipts SET receipt_json = '{' WHERE operation_id = 'old'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert_eq!(store.current_run_children().await.unwrap(), held);
    let names = store.occupied_agent_names().await.unwrap();
    assert!(names.contains("codex-agent"), "{names:?}");
}

/// The child of a Run whose first prompt failed runs, so its parent hears of it.
#[tokio::test]
async fn a_launched_run_whose_first_prompt_failed_is_linked_to_its_parent() {
    let dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&dir)).await.unwrap();
    let plan = |id: &str, launch: Option<AgentSpawnLaunchPlanV1>| {
        let mut draft = spawn_draft(id, id, true, id, AgentSpawnWorktreePolicyV1::ProjectRoot);
        draft.request.parent_agent = Some(dure_app::AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("lead").unwrap(),
        });
        if let Some(launch) = launch {
            draft.launch = launch;
        }
        create_agent_spawn_plan_v1(draft).unwrap()
    };
    let native_prompt = |plan: &AgentSpawnPlanV1| AgentSpawnStageInputsV1::PromptDelivery {
        session_id: native_launch(plan).0.into(),
        prompt_digest: plan.request.prompt_digest.clone().unwrap(),
    };
    let mut runs = Vec::new();
    for (id, may_have_written) in [("a-refused", false), ("b-uncertain", true)] {
        let plan = plan(id, None);
        let inputs = native_prompt(&plan);
        runs.push((launched_events(&plan), plan, inputs, Some(may_have_written)));
    }
    let chat = plan("c-chat", Some(AgentSpawnLaunchPlanV1::StructuredProtocol));
    let (events, binding) = launched_chat_events(&chat);
    let (turn_id, client_message_id) =
        dure_app::structured_prompt_identity(&chat.operation_id).unwrap();
    let inputs = AgentSpawnStageInputsV1::StructuredPromptDelivery {
        interaction_session_id: binding.interaction_session_id,
        runtime: binding.runtime,
        turn_id,
        client_message_id,
        prompt_digest: chat.request.prompt_digest.clone().unwrap(),
    };
    runs.push((events, chat, inputs, None));

    let mut linked = Vec::new();
    for (events, plan, inputs, may_have_written) in runs {
        let stage = inputs.stage();
        let prompt = event(
            &plan,
            6,
            AgentSpawnJournalEventBodyV1::StagePrepared { attempt: 1, inputs },
        );
        for next in events.iter().chain([&prompt]) {
            store.append_agent_spawn_event(next).await.unwrap();
        }
        let listed = || store.parent_linked_agent_spawn_operations(None, 16);
        let before = store.launched_agent_spawn_watermark().await.unwrap();
        assert_eq!(listed().await.unwrap(), linked, "still launching");
        let failure = AgentSpawnJournalEventBodyV1::StageFailed {
            stage,
            attempt: 1,
            error_code: "provider_refused".into(),
            error_detail: None,
            may_have_written,
        };
        store
            .append_agent_spawn_event(&event(&plan, 7, failure))
            .await
            .unwrap();
        linked.push(plan.operation_id.clone());
        assert_eq!(listed().await.unwrap(), linked);
        assert_ne!(
            store.launched_agent_spawn_watermark().await.unwrap(),
            before
        );
    }

    // Nothing runs for one whose launch itself failed.
    let unlaunched = plan("d-unlaunched", None);
    for next in &launched_events(&unlaunched)[..4] {
        store.append_agent_spawn_event(next).await.unwrap();
    }
    let slow = store
        .recent_agent_start(&unlaunched.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(slow.state, AgentSpawnJournalStateV1::InspectBeforeRetry);
    assert!(!slow.launched);
    for id in &linked {
        let run = store.agent_spawn_receipt(id).await.unwrap().unwrap();
        assert!(
            store
                .recent_agent_start(&run.plan.agent_id)
                .await
                .unwrap()
                .unwrap()
                .launched
        );
    }
    let failure = AgentSpawnJournalEventBodyV1::StageFailed {
        stage: AgentSpawnStageV1::RuntimeLaunch,
        attempt: 1,
        error_code: "launch_failed".into(),
        error_detail: None,
        may_have_written: None,
    };
    store
        .append_agent_spawn_event(&event(&unlaunched, 5, failure))
        .await
        .unwrap();
    let start = store
        .recent_agent_start(&unlaunched.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(start.state, AgentSpawnJournalStateV1::RetryRequired);
    assert_eq!(start.stage, Some(AgentSpawnStageV1::RuntimeLaunch));
    assert!(!start.launched);
    assert_eq!(
        store
            .parent_linked_agent_spawn_operations(None, 16)
            .await
            .unwrap(),
        linked
    );
}

#[tokio::test]
async fn append_replay_and_both_receipt_queries_preserve_one_authoritative_stream() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", true);
    let planned = planned(&plan);

    let first = store.append_agent_spawn_event(&planned).await.unwrap();
    assert_eq!(first.state, AgentSpawnJournalStateV1::Applying);
    assert_eq!(
        store.append_agent_spawn_event(&planned).await.unwrap(),
        first
    );
    assert_eq!(
        store.agent_spawn_receipt(&plan.operation_id).await.unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        store
            .agent_spawn_receipt_by_idempotency_key("spawn-request-1")
            .await
            .unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        store
            .agent_spawn_receipt_by_agent_id(&plan.agent_id)
            .await
            .unwrap(),
        Some(first)
    );
    assert_eq!(
        store
            .agent_spawn_receipt_by_agent_id(&AgentIdV1::new("agent-unknown").unwrap())
            .await
            .unwrap(),
        None
    );

    let stored: String = sqlx::query_scalar(
        "SELECT body_json || receipt_json FROM agent_spawn_events JOIN agent_spawn_receipts USING (operation_id)",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    for forbidden in [
        "super-secret-prompt",
        "credential",
        "pane",
        "layout",
        "focus",
    ] {
        assert!(!stored.contains(forbidden));
    }
}

#[tokio::test]
async fn conflicting_replay_and_wrong_plan_token_roll_back_without_new_events() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", false);
    let planned = planned(&plan);
    store.append_agent_spawn_event(&planned).await.unwrap();

    let mut conflicting_replay = planned.clone();
    conflicting_replay.recorded_at_ms += 1;
    assert!(matches!(
        store.append_agent_spawn_event(&conflicting_replay).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));

    let other = spawn_plan("spawn-2", "spawn-request-2", false);
    let mut wrong_token = event(
        &plan,
        2,
        AgentSpawnJournalEventBodyV1::StagePrepared {
            attempt: 1,
            inputs: AgentSpawnStageInputsV1::Worktree {
                workspace_id: plan.workspace_id.clone(),
                project_root_id: plan.authority.root_id.clone(),
                repository_id: plan.authority.repository_id.clone(),
                policy: plan.request.worktree.clone(),
            },
        },
    );
    wrong_token.plan_token = other.plan_token;
    assert!(matches!(
        store.append_agent_spawn_event(&wrong_token).await,
        Err(DomainStoreErrorV1::InvalidEventStream { .. })
    ));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_spawn_events")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_starts_serialize_idempotency_key_ownership() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let first_store = SqliteDomainStore::open(&path).await.unwrap();
    let second_store = SqliteDomainStore::open(&path).await.unwrap();
    let first = planned(&spawn_plan("spawn-a", "shared-request", false));
    let second = planned(&spawn_plan("spawn-b", "shared-request", false));
    let barrier = Arc::new(Barrier::new(3));

    let first_barrier = Arc::clone(&barrier);
    let first_task = tokio::spawn(async move {
        first_barrier.wait().await;
        first_store.append_agent_spawn_event(&first).await
    });
    let second_barrier = Arc::clone(&barrier);
    let second_task = tokio::spawn(async move {
        second_barrier.wait().await;
        second_store.append_agent_spawn_event(&second).await
    });
    barrier.wait().await;
    let results = [first_task.await.unwrap(), second_task.await.unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(DomainStoreErrorV1::IdempotencyConflict { .. })))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_starts_serialize_agent_identity_ownership() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let first_store = SqliteDomainStore::open(&path).await.unwrap();
    let second_store = SqliteDomainStore::open(&path).await.unwrap();
    let first = planned(&spawn_plan_for(
        "spawn-a",
        "request-a",
        false,
        "agent-shared",
        AgentSpawnWorktreePolicyV1::ProjectRoot,
    ));
    let second = planned(&spawn_plan_for(
        "spawn-b",
        "request-b",
        false,
        "agent-shared",
        AgentSpawnWorktreePolicyV1::ProjectRoot,
    ));
    let barrier = Arc::new(Barrier::new(3));

    let first_barrier = Arc::clone(&barrier);
    let first_task = tokio::spawn(async move {
        first_barrier.wait().await;
        first_store.append_agent_spawn_event(&first).await
    });
    let second_barrier = Arc::clone(&barrier);
    let second_task = tokio::spawn(async move {
        second_barrier.wait().await;
        second_store.append_agent_spawn_event(&second).await
    });
    barrier.wait().await;
    let results = [first_task.await.unwrap(), second_task.await.unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "agent_spawn_agent",
                    ..
                })
            ))
            .count(),
        1
    );

    let store = SqliteDomainStore::open(&path).await.unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_spawn_events WHERE agent_id = ?1")
            .bind("agent-shared")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn receipt_write_failure_rolls_back_the_event_in_the_same_transaction() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    sqlx::query(
        r#"
        CREATE TRIGGER fail_agent_spawn_receipt
        BEFORE INSERT ON agent_spawn_receipts
        BEGIN
            SELECT RAISE(ABORT, 'injected receipt failure');
        END
        "#,
    )
    .execute(&store.pool)
    .await
    .unwrap();

    let planned = planned(&spawn_plan("spawn-1", "spawn-request-1", false));
    assert!(matches!(
        store.append_agent_spawn_event(&planned).await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_spawn_events")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    sqlx::query("DROP TRIGGER fail_agent_spawn_receipt")
        .execute(&store.pool)
        .await
        .unwrap();
    store.append_agent_spawn_event(&planned).await.unwrap();
}

#[tokio::test]
async fn deleted_projection_rebuilds_deterministically_from_the_event_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", false);
    let expected = store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    sqlx::query("DELETE FROM agent_spawn_receipts")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(matches!(
        store.agent_spawn_receipt(&plan.operation_id).await,
        Err(DomainStoreErrorV1::Storage {
            code: "missing_agent_spawn_receipt",
            ..
        })
    ));
    assert!(matches!(
        store.agent_spawn_receipt_by_agent_id(&plan.agent_id).await,
        Err(DomainStoreErrorV1::Storage {
            code: "missing_agent_spawn_receipt",
            ..
        })
    ));
    assert_eq!(store.rebuild_agent_spawn_receipts().await.unwrap(), 1);
    assert_eq!(
        store.agent_spawn_receipt(&plan.operation_id).await.unwrap(),
        Some(expected.clone())
    );
    assert_eq!(
        store
            .agent_spawn_receipt_by_agent_id(&plan.agent_id)
            .await
            .unwrap(),
        Some(expected)
    );
}

/// A backend's start folds every agent start again before it answers. Receipts
/// that already say the same are not written again (#4418).
#[tokio::test]
async fn a_rebuild_with_current_receipts_writes_nothing() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    for number in 1..=3 {
        let plan = spawn_plan(
            &format!("spawn-{number}"),
            &format!("spawn-request-{number}"),
            false,
        );
        for event in launched_events(&plan) {
            store.append_agent_spawn_event(&event).await.unwrap();
        }
    }
    let mut watcher = sqlx::SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    let before = data_version(&mut watcher).await;
    assert_eq!(store.rebuild_agent_spawn_receipts().await.unwrap(), 3);
    assert_eq!(data_version(&mut watcher).await, before);
}

/// Changes when another connection commits a change to the store.
pub(crate) async fn data_version(connection: &mut sqlx::SqliteConnection) -> i64 {
    sqlx::query_scalar("PRAGMA data_version")
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn reopening_a_store_repairs_receipts_that_differ_from_their_events() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    for number in 1..=2 {
        let plan = spawn_plan(
            &format!("spawn-{number}"),
            &format!("spawn-request-{number}"),
            false,
        );
        store
            .append_agent_spawn_event(&planned(&plan))
            .await
            .unwrap();
    }
    let expected = stored_receipts(&store).await;
    store.close().await;

    for damage in [
        "DELETE FROM agent_spawn_receipts WHERE operation_id = 'spawn-1'",
        "UPDATE agent_spawn_receipts SET plan_token = 'stale' WHERE operation_id = 'spawn-2'",
        "UPDATE agent_spawn_receipts SET receipt_json = receipt_json || ' '",
        "UPDATE agent_spawn_receipts SET receipt_json = x'00' WHERE operation_id = 'spawn-1'",
        "UPDATE agent_spawn_receipts SET updated_at_ms = updated_at_ms + 1",
        // Both keys change places, so no single row can be put right alone.
        "UPDATE agent_spawn_receipts SET idempotency_key = 'moving-' || operation_id; \
         UPDATE agent_spawn_receipts SET idempotency_key = 'spawn-request-' || \
             CASE operation_id WHEN 'spawn-1' THEN '2' ELSE '1' END",
        "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, \
             last_sequence, receipt_json, created_at_ms, updated_at_ms) \
         SELECT 'spawn-3', 'spawn-request-3', plan_token, state, last_sequence, receipt_json, \
             created_at_ms, updated_at_ms FROM agent_spawn_receipts LIMIT 1",
    ] {
        let mut connection = sqlx::SqliteConnection::connect_with(&writable_connect_options(&path))
            .await
            .unwrap();
        sqlx::raw_sql(damage)
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();

        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(stored_receipts(&reopened).await, expected, "{damage}");
        reopened.close().await;
    }
}

async fn stored_receipts(
    store: &SqliteDomainStore,
) -> Vec<(String, String, String, String, i64, String, i64, i64)> {
    sqlx::query_as(
        "SELECT operation_id, idempotency_key, plan_token, state, last_sequence, receipt_json, \
             created_at_ms, updated_at_ms \
         FROM agent_spawn_receipts ORDER BY operation_id",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn agent_index_body_mismatch_fails_closed_on_lookup_and_reopen() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", false);
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    let tampered = AgentIdV1::new("agent-index-tampered").unwrap();
    sqlx::query("UPDATE agent_spawn_events SET agent_id = ?1")
        .bind(tampered.as_str())
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(matches!(
        store.agent_spawn_receipt_by_agent_id(&tampered).await,
        Err(DomainStoreErrorV1::Storage {
            code: "corrupt_agent_spawn_event",
            ..
        })
    ));
    store.close().await;
    assert!(matches!(
        SqliteDomainStore::open(&path).await,
        Err(DomainStoreErrorV1::Storage {
            code: "corrupt_agent_spawn_event",
            ..
        })
    ));
}

#[tokio::test]
async fn agent_lookup_preserves_committed_workspace_ownership() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    let branch = "agent/dedicated";
    let dedicated = spawn_plan_for(
        "dedicated",
        "request-dedicated",
        false,
        "agent-dedicated",
        AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: "a".repeat(40),
            branch: branch.into(),
            branch_mode: Default::default(),
            checkout_path: None,
        },
    );
    let prepared = event(
        &dedicated,
        2,
        AgentSpawnJournalEventBodyV1::StagePrepared {
            attempt: 1,
            inputs: AgentSpawnStageInputsV1::Worktree {
                workspace_id: dedicated.workspace_id.clone(),
                project_root_id: dedicated.authority.root_id.clone(),
                repository_id: dedicated.authority.repository_id.clone(),
                policy: dedicated.request.worktree.clone(),
            },
        },
    );
    store
        .append_agent_spawn_event(&planned(&dedicated))
        .await
        .unwrap();
    store.append_agent_spawn_event(&prepared).await.unwrap();
    let receipt = store
        .agent_spawn_receipt_by_agent_id(&dedicated.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.committed_workspace_ownership(), None);

    let lease = AgentSpawnWorkspaceLeaseV1::for_dedicated(&dedicated.workspace_id, branch).unwrap();
    store
        .append_agent_spawn_event(&event(
            &dedicated,
            3,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::Worktree {
                    workspace_id: dedicated.workspace_id.clone(),
                    disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
                    lease: Some(lease.clone()),
                },
            },
        ))
        .await
        .unwrap();
    let receipt = store
        .agent_spawn_receipt_by_agent_id(&dedicated.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.committed_workspace_ownership(),
        Some(AgentSpawnCommittedWorkspaceV1::DureOwned {
            workspace_id: &dedicated.workspace_id,
            lease: &lease,
        })
    );

    let project_root = spawn_plan("project-root", "request-project-root", false);
    for next in successful_events(&project_root).into_iter().take(3) {
        store.append_agent_spawn_event(&next).await.unwrap();
    }
    let receipt = store
        .agent_spawn_receipt_by_agent_id(&project_root.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.committed_workspace_ownership(),
        Some(AgentSpawnCommittedWorkspaceV1::AdoptedProjectRoot {
            workspace_id: &project_root.workspace_id,
        })
    );
}

#[tokio::test]
async fn corrupt_event_authority_fails_closed_on_read_and_reopen() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", false);
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    sqlx::query("UPDATE agent_spawn_events SET body_json = '{}'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(matches!(
        store.agent_spawn_receipt(&plan.operation_id).await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
    store.close().await;
    assert!(matches!(
        SqliteDomainStore::open(&path).await,
        Err(DomainStoreErrorV1::Storage { .. })
    ));
}

#[tokio::test]
async fn terminal_closure_rejects_and_rolls_back_a_late_event() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(database_path(&temp_dir))
        .await
        .unwrap();
    let plan = spawn_plan("spawn-1", "spawn-request-1", false);
    for next in successful_events(&plan) {
        store.append_agent_spawn_event(&next).await.unwrap();
    }
    let receipt = store
        .agent_spawn_receipt(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.state, AgentSpawnJournalStateV1::Succeeded);

    let late = event(&plan, 7, AgentSpawnJournalEventBodyV1::Succeeded);
    assert!(matches!(
        store.append_agent_spawn_event(&late).await,
        Err(DomainStoreErrorV1::InvalidEventStream { .. })
    ));
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_spawn_events WHERE operation_id = ?1")
            .bind(plan.operation_id.as_str())
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert_eq!(count, 6);
}

#[tokio::test]
async fn schema_eleven_migrates_additively_to_agent_spawn_journal_tables() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    create_v11_fixture(&path).await;

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let table_count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM sqlite_master
        WHERE type = 'table'
          AND name IN ('agent_spawn_events', 'agent_spawn_receipts')
        "#,
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(table_count, 2);
}

#[tokio::test]
async fn schema_thirty_one_migrates_agent_identity_index_from_planned_events() {
    let temp_dir = TempDir::new().unwrap();
    let path = database_path(&temp_dir);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = spawn_plan("spawn-before-migration", "request-before-migration", false);
    let expected = store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();

    sqlx::query("ALTER TABLE agent_spawn_events RENAME TO agent_spawn_events_v32_fixture")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query(
        r#"
        CREATE TABLE agent_spawn_events (
            event_id TEXT PRIMARY KEY,
            operation_id TEXT NOT NULL,
            sequence INTEGER NOT NULL CHECK (sequence > 0),
            plan_token TEXT NOT NULL,
            idempotency_key TEXT UNIQUE,
            body_json TEXT NOT NULL,
            recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0),
            UNIQUE (operation_id, sequence),
            CHECK (
                (sequence = 1 AND idempotency_key IS NOT NULL)
                OR (sequence > 1 AND idempotency_key IS NULL)
            )
        )
        "#,
    )
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO agent_spawn_events (
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            body_json,
            recorded_at_ms
        )
        SELECT
            event_id,
            operation_id,
            sequence,
            plan_token,
            idempotency_key,
            body_json,
            recorded_at_ms
        FROM agent_spawn_events_v32_fixture
        "#,
    )
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query("DROP TABLE agent_spawn_events_v32_fixture")
        .execute(&store.pool)
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&store.pool)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&store.pool).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 31, min_reader_version = 31, min_writer_version = 31 WHERE singleton = 1",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated
            .agent_spawn_receipt_by_agent_id(&plan.agent_id)
            .await
            .unwrap(),
        Some(expected)
    );
    let indexed_agent: String = sqlx::query_scalar(
        "SELECT agent_id FROM agent_spawn_events WHERE operation_id = ?1 AND sequence = 1",
    )
    .bind(plan.operation_id.as_str())
    .fetch_one(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(indexed_agent, plan.agent_id.as_str());
    let receipt_agent_columns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('agent_spawn_receipts') WHERE name = 'agent_id'",
    )
    .fetch_one(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(receipt_agent_columns, 0);
}

#[tokio::test]
async fn durable_run_catalog_survives_reopen_and_pages_without_client_or_runtime() {
    let root = tempfile::tempdir().unwrap();
    let path = database_path(&root);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    for index in 0..66 {
        let id = format!("catalog-{index:03}");
        let plan = spawn_plan(&id, &id, false);
        for event in successful_events(&plan) {
            store.append_agent_spawn_event(&event).await.unwrap();
        }
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let first = store
        .list_agent_spawn_receipts(None, AgentSpawnListing::All)
        .await
        .unwrap();
    assert_eq!(first.len(), 65); // the service consumes one lookahead row
    let second = store
        .list_agent_spawn_receipts(Some(&first[63].operation_id), AgentSpawnListing::All)
        .await
        .unwrap();
    assert_eq!(second.len(), 2);
    assert_eq!(second[0], first[64]);
    assert!(
        first
            .iter()
            .all(|r| r.state == AgentSpawnJournalStateV1::Succeeded)
    );
    let selected = store
        .list_agent_spawn_receipts(None, AgentSpawnListing::Selected("agent-catalog-003"))
        .await
        .unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0], first[3]);
    assert_eq!(
        store
            .list_agent_spawn_receipts(None, AgentSpawnListing::Selected("catalog-003"))
            .await
            .unwrap(),
        selected
    );
    assert_eq!(
        store
            .list_agent_spawn_receipts(None, AgentSpawnListing::Selected("codex-agent"))
            .await
            .unwrap()
            .len(),
        65
    );
    assert!(
        store
            .list_agent_spawn_receipts(None, AgentSpawnListing::Selected("missing"))
            .await
            .unwrap()
            .is_empty()
    );
    // Corrupt projections must not become recovery authority through the catalog.
    sqlx::query(
        "UPDATE agent_spawn_receipts SET state = 'failed' WHERE operation_id = 'catalog-003'",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        store
            .list_agent_spawn_receipts(None, AgentSpawnListing::Selected("catalog-003"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn runs_are_listed_by_their_recorded_parent_session_agent_or_client() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    let linked = |id: &str| {
        let mut draft = spawn_draft(
            id,
            id,
            false,
            &format!("agent-{id}"),
            AgentSpawnWorktreePolicyV1::ProjectRoot,
        );
        draft.request.parent = Some(dure_app::AgentSpawnParentV1 {
            session_id: "parent-session".into(),
            workspace_id: "parent-workspace".into(),
        });
        create_agent_spawn_plan_v1(draft).unwrap()
    };
    // A Chat agent has no Session; the Run records the Agent instead.
    let agent_linked = |id: &str| {
        let mut draft = spawn_draft(
            id,
            id,
            false,
            &format!("agent-{id}"),
            AgentSpawnWorktreePolicyV1::ProjectRoot,
        );
        draft.request.parent_agent = Some(dure_app::AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("agent-coordinator").unwrap(),
        });
        create_agent_spawn_plan_v1(draft).unwrap()
    };
    // An agent of a computer that uses this backend (#1799).
    let client_linked = |id: &str| {
        let mut draft = spawn_draft(
            id,
            id,
            false,
            &format!("agent-{id}"),
            AgentSpawnWorktreePolicyV1::ProjectRoot,
        );
        draft.request.parent_client = Some(dure_app::AgentSpawnParentClientV1 {
            client_id: "laptop-0123456789abcdef".into(),
            agent_id: AgentIdV1::new("claude-1").unwrap(),
        });
        create_agent_spawn_plan_v1(draft).unwrap()
    };
    for plan in [
        linked("child-a"),
        spawn_plan("unlinked", "unlinked", false),
        agent_linked("child-ab"),
        linked("child-b"),
        client_linked("child-c-client"),
    ] {
        for event in successful_events(&plan) {
            store.append_agent_spawn_event(&event).await.unwrap();
        }
    }
    // A linked Run that is still launching is not a child to report on yet.
    store
        .append_agent_spawn_event(&planned(&linked("child-c")))
        .await
        .unwrap();

    let all = store
        .parent_linked_agent_spawn_operations(None, 16)
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(OperationIdV1::as_str).collect::<Vec<_>>(),
        ["child-a", "child-ab", "child-b", "child-c-client"]
    );
    let first = store
        .parent_linked_agent_spawn_operations(None, 1)
        .await
        .unwrap();
    assert_eq!(first, all[..1]);
    let rest = store
        .parent_linked_agent_spawn_operations(Some(&first[0]), 16)
        .await
        .unwrap();
    assert_eq!(rest, all[1..]);

    // A parent's own listing holds every Run that recorded it, also one
    // still launching, and nothing another parent started.
    let children = |listing| {
        let store = &store;
        async move {
            store
                .list_agent_spawn_receipts(None, listing)
                .await
                .unwrap()
                .into_iter()
                .map(|receipt| receipt.operation_id.as_str().to_owned())
                .collect::<Vec<_>>()
        }
    };
    let parent = dure_app::AgentSpawnParentV1 {
        session_id: "parent-session".into(),
        workspace_id: "parent-workspace".into(),
    };
    assert_eq!(
        children(AgentSpawnListing::ChildrenOfSession(&parent)).await,
        ["child-a", "child-b", "child-c"]
    );
    let elsewhere = dure_app::AgentSpawnParentV1 {
        workspace_id: "other-workspace".into(),
        ..parent.clone()
    };
    assert!(
        children(AgentSpawnListing::ChildrenOfSession(&elsewhere))
            .await
            .is_empty()
    );
    let coordinator = AgentIdV1::new("agent-coordinator").unwrap();
    assert_eq!(
        children(AgentSpawnListing::ChildrenOfAgent(&coordinator)).await,
        ["child-ab"]
    );
}

/// The upgrade to schema 59 seeds the Session history from a Run's planned
/// launch Session too, so a worker started from a lead that is itself a Run
/// names that lead after the lead moved on (#1054).
#[tokio::test]
async fn the_upgrade_records_a_runs_planned_launch_session_for_its_agent() {
    use dure_app::DomainStore as _;
    let root = tempfile::tempdir().unwrap();
    let path = database_path(&root);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = spawn_plan("lead-run", "lead-run", false);
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: plan.workspace_id.clone(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: plan.agent_id.clone(),
            workspace_id: plan.workspace_id.clone(),
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            display_name: "Lead".into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();
    for statement in [
        "DROP TABLE agent_runtime_session_history",
        "UPDATE store_metadata SET schema_version = 57",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    let (session_id, _) = native_launch(&plan);
    let launch = dure_app::AgentSpawnParentV1 {
        session_id: session_id.into(),
        workspace_id: plan.workspace_id.as_str().into(),
    };
    assert_eq!(
        migrated
            .recorded_session_agents(std::slice::from_ref(&launch))
            .await
            .unwrap(),
        [(launch, plan.agent_id.clone())]
    );
    assert!(
        migrated
            .recorded_session_agents(&[dure_app::AgentSpawnParentV1 {
                session_id: session_id.into(),
                workspace_id: "another-workspace".into(),
            }])
            .await
            .unwrap()
            .is_empty()
    );
}

/// A lookup by a Run's ID, Agent or name reads the Runs it names through
/// their indexes, however many others the store keeps.
#[tokio::test]
async fn a_selected_run_is_found_without_reading_the_others() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::agent_spawn::SELECTED_RECEIPTS
    )))
    .bind(None::<&str>)
    .bind("name")
    .bind("[\"name\"]")
    .bind("name")
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let plan: Vec<&str> = plan.iter().map(|row| row.3.as_str()).collect();
    assert!(
        !plan.iter().any(|step| step.starts_with("SCAN agent_spawn")),
        "{plan:?}"
    );
    for index in ["planned_agent_id", "planned_agent_name"] {
        let index = format!("agent_spawn_receipts_{index}");
        assert!(plan.iter().any(|step| step.contains(&index)), "{plan:?}");
    }
}

/// A store from the step before gains the columns and their indexes, and its
/// Runs are found through them.
#[tokio::test]
async fn schema_ninety_nine_indexes_the_agent_and_name_of_its_runs() {
    let root = tempfile::tempdir().unwrap();
    let path = database_path(&root);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = spawn_plan("kept", "kept", false);
    for event in successful_events(&plan) {
        store.append_agent_spawn_event(&event).await.unwrap();
    }
    for statement in [
        "DROP INDEX agent_spawn_receipts_planned_agent_id",
        "DROP INDEX agent_spawn_receipts_planned_agent_name",
        "DROP INDEX agent_spawn_receipts_state_agent_name_idx",
        "ALTER TABLE agent_spawn_receipts DROP COLUMN planned_agent_id",
        "ALTER TABLE agent_spawn_receipts DROP COLUMN planned_agent_name",
        "UPDATE store_metadata SET schema_version = 99, min_reader_version = 99, \
         min_writer_version = 99",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    for selector in ["kept", plan.agent_id.as_str(), "codex-agent"] {
        let found = migrated
            .list_agent_spawn_receipts(None, AgentSpawnListing::Selected(selector))
            .await
            .unwrap();
        assert_eq!(found.len(), 1, "{selector}");
    }
}
