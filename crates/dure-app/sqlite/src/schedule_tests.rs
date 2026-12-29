use dure_app::{
    DomainStoreErrorV1, ProjectIdV1, ProviderIdV1, ProviderPermissionModeV1,
    SCHEDULE_SCHEMA_VERSION_V1, ScheduleDeleteRequestV1, ScheduleIdV1, ScheduleLaunchStateV1,
    SchedulePutRequestV1, ScheduleRunTemplateV1, ScheduleTargetV1,
};
use sqlx::Connection;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use tempfile::TempDir;

use super::SqliteDomainStore;
use super::schema::downgrade_workflow_launch_fixture_to_v31;

fn template() -> ScheduleRunTemplateV1 {
    ScheduleRunTemplateV1 {
        project_id: ProjectIdV1::new("dure").unwrap(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        prompt: "triage ready work".into(),
        model: None,
        effort: None,
        permission_mode: Some(ProviderPermissionModeV1::Default),
        execution_profile: dure_app::AgentExecutionProfileV1::ProviderDefault,
        worktree: dure_app::ScheduleWorkspacePolicyV1::default(),
        interaction_preference: None,
    }
}

fn put_request() -> SchedulePutRequestV1 {
    SchedulePutRequestV1 {
        schema_version: SCHEDULE_SCHEMA_VERSION_V1,
        schedule_id: ScheduleIdV1::new("morning-triage").unwrap(),
        expected_revision: 0,
        idempotency_key: "schedule-put-1".into(),
        name: "Morning triage".into(),
        enabled: true,
        paused_by_removal: false,
        expression: "0 9 * * 1-5".into(),
        timezone: "Asia/Seoul".into(),
        target: ScheduleTargetV1::RunTemplate(template()),
    }
}

#[tokio::test]
async fn schedule_progress_only_reviews_the_last_three_mature_runs_and_every_newer_one() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let schedule = store.put_schedule(&put_request(), 0).await.unwrap();
    for minute in 1..=14 {
        let at = minute * 60_000;
        let key = format!("run-{minute}");
        store
            .claim_schedule_occurrence(&schedule.schedule_id, 1, at, &key, at)
            .await
            .unwrap()
            .unwrap();
        store
            .finish_schedule_launch(&key, Some(&key), None, at)
            .await
            .unwrap();
    }
    let window = store
        .schedule_progress_window(&schedule.schedule_id, 240_000)
        .await
        .unwrap();
    let keys: std::collections::BTreeSet<_> = window
        .iter()
        .map(|(run, _)| run.idempotency_key.clone())
        .collect();
    assert_eq!(
        keys,
        (2..=14).map(|minute| format!("run-{minute}")).collect()
    );
}

#[tokio::test]
async fn schedule_progress_checks_new_launches_without_starving_older_blocked_runs() {
    use dure_app::{ScheduleBlockReasonV1, ScheduleProgressV1};
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let schedule = store.put_schedule(&put_request(), 0).await.unwrap();
    for minute in 1..=3 {
        let key = format!("launch-{minute}");
        let at = minute * 60_000;
        store
            .claim_schedule_occurrence(&schedule.schedule_id, 1, at, &key, at)
            .await
            .unwrap()
            .unwrap();
        let run = store
            .finish_schedule_launch(&key, Some(&key), None, at)
            .await
            .unwrap();
        if minute == 1 {
            store
                .record_schedule_progress(
                    &run,
                    ScheduleProgressV1::Blocked {
                        reason: ScheduleBlockReasonV1::NoTurn,
                        turn: 0,
                    },
                )
                .await
                .unwrap();
        }
    }
    let due = store
        .schedule_progress_window(&schedule.schedule_id, 180_000)
        .await
        .unwrap();
    let keys: Vec<_> = due
        .iter()
        .map(|(run, _)| run.idempotency_key.as_str())
        .collect();
    assert_eq!(keys, ["launch-3", "launch-2", "launch-1"]);
    assert!(matches!(
        due[2].0.progress,
        Some(ScheduleProgressV1::Blocked { .. })
    ));
}

#[tokio::test]
async fn an_unreadable_schedule_leaves_a_partial_list_of_readable_schedules() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let healthy = store.put_schedule(&put_request(), 0).await.unwrap();
    let mut other = put_request();
    other.schedule_id = ScheduleIdV1::new("earlier").unwrap();
    other.idempotency_key = "schedule-put-2".into();
    store.put_schedule(&other, 0).await.unwrap();
    sqlx::query("UPDATE schedules SET run_template_json = '{' WHERE schedule_id = ?1")
        .bind(other.schedule_id.as_str())
        .execute(&store.pool)
        .await
        .unwrap();

    let (schedules, complete) = store.schedules(10).await.unwrap();
    assert_eq!(schedules, [healthy]);
    assert!(!complete);
    assert_eq!(store.schedules(1).await.unwrap(), (schedules, false));
    assert!(store.schedule(&other.schedule_id).await.is_err());

    // With none readable it must not look as if there were no schedules.
    sqlx::query("UPDATE schedules SET run_template_json = '{'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(store.schedules(10).await.is_err());
}

/// The target as its column holds it.
async fn stored_target(store: &SqliteDomainStore, schedule: &ScheduleIdV1) -> String {
    sqlx::query_scalar("SELECT run_template_json FROM schedules WHERE schedule_id = ?1")
        .bind(schedule.as_str())
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

/// A schedule that sends to an existing agent is stored under its target's
/// name beside the others, whose rows hold what they always held. It has no
/// occurrences until it can send.
#[tokio::test]
async fn a_schedule_for_an_existing_agent_is_stored_beside_those_that_start_one() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let starts = store.put_schedule(&put_request(), 60_000).await.unwrap();
    let mut request = put_request();
    request.schedule_id = ScheduleIdV1::new("check-in").unwrap();
    request.idempotency_key = "schedule-put-2".into();
    request.target = ScheduleTargetV1::AgentPrompt(dure_app::ScheduleAgentPromptV1 {
        agent_id: dure_app::AgentIdV1::new("agent-1").unwrap(),
        prompt: "How is it going?".into(),
    });
    let sends = store.put_schedule(&request, 60_000).await.unwrap();
    assert_eq!(sends.target, request.target);
    assert_eq!(
        store.put_schedule(&request, 60_001).await.unwrap(),
        sends,
        "the same request again answers what it stored"
    );

    assert_eq!(
        stored_target(&store, &starts.schedule_id).await,
        serde_json::to_string(&template()).unwrap()
    );
    assert_eq!(
        stored_target(&store, &sends.schedule_id).await,
        r#"{"agentPrompt":{"agentId":"agent-1","prompt":"How is it going?"}}"#
    );

    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let (schedules, complete) = store.schedules(10).await.unwrap();
    assert!(complete);
    assert_eq!(schedules, [sends.clone(), starts.clone()]);
    assert_eq!(
        store.schedule(&sends.schedule_id).await.unwrap(),
        Some(sends.clone())
    );

    // Each occurrence keeps the target it was admitted with and names the
    // agent its prompt goes to.
    let agent = Some(dure_app::AgentIdV1::new("agent-1").unwrap());
    let (due, target) = store
        .claim_schedule_occurrence(&sends.schedule_id, 1, 120_000, "due-check-in-1", 120_123)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(target, sends.target);
    assert_eq!(due.agent_id, agent);
    let asked_for = store
        .run_schedule_once(&sends.schedule_id, 1, "manual-check-in-1", 120_124)
        .await
        .unwrap();
    assert_eq!(asked_for.agent_id, agent);
    let stored: String = sqlx::query_scalar(
        "SELECT run_template_json FROM schedule_occurrences WHERE idempotency_key = ?1",
    )
    .bind("due-check-in-1")
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        r#"{"agentPrompt":{"agentId":"agent-1","prompt":"How is it going?"}}"#
    );

    // A prompt its agent took ends the occurrence under the prompt's ID.
    let sent = store
        .finish_schedule_launch("due-check-in-1", Some("schedule-prompt-1"), None, 120_125)
        .await
        .unwrap();
    assert_eq!(sent.launch_state, ScheduleLaunchStateV1::Started);
    assert_eq!(sent.operation_id.as_deref(), Some("schedule-prompt-1"));
    assert_eq!(sent.agent_id, agent);
    let waiting = store.pending_schedule_occurrences(10).await.unwrap();
    assert_eq!(waiting, [(asked_for, sends.target.clone())]);

    // One of a schedule that starts an agent names none.
    let started = store
        .run_schedule_once(&starts.schedule_id, 1, "manual-review-1", 120_126)
        .await
        .unwrap();
    assert_eq!(started.agent_id, None);
}

#[tokio::test]
async fn a_damaged_spawn_receipt_does_not_block_scheduled_checkout_pages() {
    use crate::agent_spawn_tests::{planned, spawn_draft};
    use dure_app::{
        AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1, create_agent_spawn_plan_v1,
    };

    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let mut request = put_request();
    request.target = ScheduleTargetV1::RunTemplate(ScheduleRunTemplateV1 {
        project_id: ProjectIdV1::new("project-1").unwrap(),
        provider_id: ProviderIdV1::new("provider.codex").unwrap(),
        prompt: "super-secret-prompt".into(),
        ..template()
    });
    let schedule = store.put_schedule(&request, 0).await.unwrap();
    let mut starts = Vec::new();
    for key in ["first", "middle", "third"] {
        store
            .run_schedule_once(&schedule.schedule_id, 1, key, 100)
            .await
            .unwrap();
        let checkout = AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: "a".repeat(40),
            branch: format!("automation-{key}"),
            branch_mode: Default::default(),
            checkout_path: None,
        };
        let draft = spawn_draft(key, key, true, key, checkout);
        let plan = create_agent_spawn_plan_v1(draft).unwrap();
        store
            .append_agent_spawn_event(&planned(&plan))
            .await
            .unwrap();
        store.bind_schedule_spawn(key, key).await.unwrap();
        starts.push((plan.operation_id, plan.agent_id));
    }
    sqlx::query("UPDATE agent_spawn_receipts SET receipt_json = '{' WHERE operation_id = 'middle'")
        .execute(&store.pool)
        .await
        .unwrap();

    let page = store.scheduled_agent_spawns(None, 1).await.unwrap();
    assert_eq!(page, starts[..1]);
    let next = store
        .scheduled_agent_spawns(Some(&page[0].0), 1)
        .await
        .unwrap();
    assert_eq!(next, starts[2..]);
    let (operation, agent) = &starts[2];
    let found = store.scheduled_spawn_for_agent(agent).await.unwrap();
    assert_eq!(found.as_ref(), Some(operation));
}

#[tokio::test]
async fn run_names_require_the_exact_operation_and_schedule_revision() {
    let temp = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let mut request = put_request();
    let schedule = store.put_schedule(&request, 60_000).await.unwrap();
    store
        .run_schedule_once(&schedule.schedule_id, 1, "manual-review-1", 120_123)
        .await
        .unwrap();
    store
        .finish_schedule_launch("manual-review-1", Some("spawn-1"), None, 120_124)
        .await
        .unwrap();
    let operations = ["spawn-2", "spawn-1"].map(|id| dure_app::OperationIdV1::new(id).unwrap());
    let names = store.schedule_run_names(&operations).await.unwrap();
    assert_eq!(names.len(), 1);
    assert_eq!(names["spawn-1"], "Morning triage");

    request.expected_revision = 1;
    request.idempotency_key = "edit-review-template".into();
    request.name = "Evening triage".into();
    store.put_schedule(&request, 120_125).await.unwrap();
    assert!(
        store
            .schedule_run_names(&operations)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn manual_run_preserves_cron_admission_and_its_original_template_after_restart() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let mut request = put_request();
    request.target = ScheduleTargetV1::RunTemplate(ScheduleRunTemplateV1 {
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap()),
        effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse("xhigh").unwrap()),
        ..template()
    });
    let schedule = store.put_schedule(&request, 60_000).await.unwrap();
    let manual = store
        .run_schedule_once(&schedule.schedule_id, 1, "manual-review-1", 120_123)
        .await
        .unwrap();
    assert_eq!(manual.trigger, dure_app::ScheduleTriggerV1::Manual);
    assert_eq!(
        store
            .schedule(&schedule.schedule_id)
            .await
            .unwrap()
            .unwrap(),
        schedule
    );
    let due = store
        .claim_schedule_occurrence(&schedule.schedule_id, 1, 120_000, "due-review-1", 120_123)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        due.0.trigger,
        dure_app::ScheduleTriggerV1::Scheduled {
            scheduled_for_ms: 120_000
        }
    );
    assert_ne!(due.0.idempotency_key, manual.idempotency_key);

    request.expected_revision = 1;
    request.idempotency_key = "edit-review-template".into();
    request.target = ScheduleTargetV1::RunTemplate(ScheduleRunTemplateV1 {
        prompt: "Edited for the next run".into(),
        ..template()
    });
    store.put_schedule(&request, 120_124).await.unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store
            .run_schedule_once(&schedule.schedule_id, 1, "manual-review-1", 180_000)
            .await
            .unwrap(),
        manual
    );
    let pending = store.pending_schedule_occurrences(10).await.unwrap();
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().all(|(_, target)| *target == schedule.target));
    assert!(
        store
            .run_schedule_once(&schedule.schedule_id, 2, "manual-review-1", 180_001)
            .await
            .is_err()
    );
    assert!(
        store
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                2,
                120_000,
                "duplicate-minute",
                180_001
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn manual_run_can_test_a_disabled_schedule_without_enabling_it() {
    let temp = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let mut request = put_request();
    request.enabled = false;
    let schedule = store.put_schedule(&request, 60_000).await.unwrap();
    store
        .run_schedule_once(&schedule.schedule_id, 1, "test-disabled", 120_000)
        .await
        .unwrap();
    assert_eq!(
        store
            .schedule(&schedule.schedule_id)
            .await
            .unwrap()
            .unwrap(),
        schedule
    );
    assert!(
        store
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                1,
                120_000,
                "disabled-minute",
                120_000
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn schedule_mutations_are_revision_and_idempotency_fenced() {
    let temp = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let request = put_request();
    let first = store
        .put_schedule(&request, 1_700_000_000_000)
        .await
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(
        store
            .put_schedule(&request, 1_700_000_000_001)
            .await
            .unwrap(),
        first
    );

    let mut changed_replay = request.clone();
    changed_replay.name = "Changed".into();
    assert!(matches!(
        store.put_schedule(&changed_replay, 1_700_000_000_002).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));

    let mut stale_update = request.clone();
    stale_update.idempotency_key = "schedule-put-2".into();
    assert!(matches!(
        store.put_schedule(&stale_update, 1_700_000_000_003).await,
        Err(DomainStoreErrorV1::IdentityConflict {
            entity: "schedule",
            ..
        })
    ));
}

#[tokio::test]
async fn occurrence_claim_survives_reopen_and_converges_on_one_terminal_receipt() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let schedule = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    let scheduled_for_ms = 1_700_000_040_000;
    let key = "schedule:morning-triage:1700000040000";
    let first = store
        .claim_schedule_occurrence(
            &schedule.schedule_id,
            schedule.revision,
            scheduled_for_ms,
            key,
            scheduled_for_ms,
        )
        .await
        .unwrap()
        .unwrap();
    let replay = store
        .claim_schedule_occurrence(
            &schedule.schedule_id,
            schedule.revision,
            scheduled_for_ms,
            key,
            scheduled_for_ms + 1,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay, first);
    store.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let pending = reopened.pending_schedule_occurrences(16).await.unwrap();
    assert_eq!(pending, vec![first]);
    let completed = reopened
        .finish_schedule_launch(key, Some("spawn-operation-1"), None, scheduled_for_ms + 2)
        .await
        .unwrap();
    assert_eq!(completed.launch_state, ScheduleLaunchStateV1::Started);
    assert_eq!(
        reopened
            .finish_schedule_launch(key, Some("spawn-operation-1"), None, scheduled_for_ms + 3,)
            .await
            .unwrap(),
        completed
    );
    assert!(
        reopened
            .pending_schedule_occurrences(16)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened.schedule_occurrences(None, 16).await.unwrap(),
        vec![completed]
    );
}

/// A minute is admitted once, whatever its schedule was saved as since: the
/// next claim of that minute answers the occurrence as it was while it is
/// pending, and none once it is over.
#[tokio::test]
async fn a_minute_is_claimed_as_it_was_after_its_schedule_is_saved_again() {
    let temp = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let schedule = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    let scheduled_for_ms = 1_700_000_040_000;
    let key = "schedule:morning-triage:1700000040000";
    let claim = async |revision: u64, at_ms: i64| {
        let id = &schedule.schedule_id;
        let claimed = store.claim_schedule_occurrence(id, revision, scheduled_for_ms, key, at_ms);
        claimed.await.unwrap()
    };
    let first = claim(schedule.revision, scheduled_for_ms).await;
    assert!(first.is_some());
    let mut renamed = put_request();
    renamed.expected_revision = schedule.revision;
    renamed.idempotency_key = "schedule-put-renamed".into();
    renamed.name = "Renamed".into();
    let saved = store
        .put_schedule(&renamed, scheduled_for_ms + 1)
        .await
        .unwrap();
    assert_eq!(saved.revision, schedule.revision + 1);

    assert_eq!(claim(saved.revision, scheduled_for_ms + 2).await, first);
    store
        .finish_schedule_launch(key, Some("spawn-operation-1"), None, scheduled_for_ms + 3)
        .await
        .unwrap();
    assert_eq!(claim(saved.revision, scheduled_for_ms + 4).await, None);
}

#[tokio::test]
async fn deleted_schedule_cannot_admit_a_new_occurrence() {
    let temp = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp.path().join("state.sqlite"))
        .await
        .unwrap();
    let schedule = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    store
        .run_schedule_once(
            &schedule.schedule_id,
            1,
            "manual-before-delete",
            schedule.updated_at_ms,
        )
        .await
        .unwrap();
    store
        .finish_schedule_launch(
            "manual-before-delete",
            Some("spawn-before-delete"),
            None,
            schedule.updated_at_ms,
        )
        .await
        .unwrap();
    let operations = [dure_app::OperationIdV1::new("spawn-before-delete").unwrap()];
    assert_eq!(
        store.schedule_run_names(&operations).await.unwrap()["spawn-before-delete"],
        "Morning triage"
    );
    let deleted = store
        .delete_schedule(
            &ScheduleDeleteRequestV1 {
                schema_version: 1,
                schedule_id: schedule.schedule_id.clone(),
                expected_revision: schedule.revision,
                idempotency_key: "schedule-delete-1".into(),
            },
            schedule.updated_at_ms + 1,
        )
        .await
        .unwrap();
    assert_eq!(deleted.revision, 2);
    assert!(
        store
            .schedule_run_names(&operations)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .schedule(&schedule.schedule_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                deleted.revision,
                1_700_000_040_000,
                "schedule:morning-triage:1700000040000",
                1_700_000_040_000,
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_damaged_past_launch_does_not_keep_the_next_launch_pending() {
    let root = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    let mut request = put_request();
    request.expression = "* * * * *".into();
    let id = store.put_schedule(&request, 0).await.unwrap().schedule_id;
    store
        .claim_schedule_occurrence(&id, 1, 60_000, "first", 60_000)
        .await
        .unwrap()
        .unwrap();
    store
        .finish_schedule_launch("first", Some("start-1"), None, 60_001)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE schedule_occurrences SET run_template_json = '{' WHERE idempotency_key = 'first'",
    )
    .execute(&store.pool)
    .await
    .unwrap();

    store
        .claim_schedule_occurrence(&id, 1, 120_000, "next", 120_000)
        .await
        .unwrap()
        .unwrap();
    let next = store
        .finish_schedule_launch("next", Some("start-2"), None, 120_001)
        .await
        .unwrap();
    assert_eq!(next.launch_state, ScheduleLaunchStateV1::Started);
    assert!(
        store
            .pending_schedule_occurrences(10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(occurrences_kept(&store, &id).await, 2);
    let history = store.schedule_occurrences(Some(&id), 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].idempotency_key, "next");
}

#[tokio::test]
async fn failed_occurrences_compact_without_reopening_old_admission() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let schedule = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    let first_minute = 1_700_000_040_000;
    let pending_key = "schedule-run-pending";
    store
        .claim_schedule_occurrence(
            &schedule.schedule_id,
            schedule.revision,
            first_minute,
            pending_key,
            first_minute,
        )
        .await
        .unwrap()
        .unwrap();

    for index in 1..=258_i64 {
        let scheduled_for_ms = first_minute + index * 60_000;
        let idempotency_key = format!("schedule-run-{index}");
        store
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                schedule.revision,
                scheduled_for_ms,
                &idempotency_key,
                scheduled_for_ms,
            )
            .await
            .unwrap()
            .unwrap();
        store
            .finish_schedule_launch(
                &idempotency_key,
                None,
                Some("provider-exited"),
                scheduled_for_ms + 1,
            )
            .await
            .unwrap();
    }

    let counts: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), SUM(state = 'pending') FROM schedule_occurrences WHERE schedule_id = ?1",
    )
    .bind(schedule.schedule_id.as_str())
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(counts, (257, 1));
    store.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let pending = reopened.pending_schedule_occurrences(16).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0.trigger.scheduled_for_ms(), Some(first_minute));

    let pruned_minute = first_minute + 60_000;
    assert!(
        reopened
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                schedule.revision,
                pruned_minute,
                "schedule-run-1",
                first_minute + 259 * 60_000,
            )
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query(
        r#"
        CREATE TRIGGER fail_schedule_occurrence_compaction
        BEFORE DELETE ON schedule_occurrences
        BEGIN
            SELECT RAISE(ABORT, 'injected schedule compaction failure');
        END
        "#,
    )
    .execute(&reopened.pool)
    .await
    .unwrap();
    assert!(
        reopened
            .finish_schedule_launch(
                pending_key,
                None,
                Some("provider-exited"),
                first_minute + 259 * 60_000,
            )
            .await
            .is_err()
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM schedule_occurrences WHERE schedule_id = ?1 AND scheduled_for_ms = ?2",
    )
    .bind(schedule.schedule_id.as_str())
    .bind(first_minute)
    .fetch_one(&reopened.pool)
    .await
    .unwrap();
    assert_eq!(state, "pending");
    sqlx::query("DROP TRIGGER fail_schedule_occurrence_compaction")
        .execute(&reopened.pool)
        .await
        .unwrap();
    reopened
        .finish_schedule_launch(
            pending_key,
            None,
            Some("provider-exited"),
            first_minute + 259 * 60_000,
        )
        .await
        .unwrap();

    let recent = reopened
        .schedule_occurrences(Some(&schedule.schedule_id), 256)
        .await
        .unwrap();
    assert_eq!(recent.len(), 256);
    assert_eq!(recent[0].launch_state, ScheduleLaunchStateV1::Failed);
    assert_eq!(recent[0].error_code.as_deref(), Some("provider-exited"));
    assert_eq!(recent[1].launch_state, ScheduleLaunchStateV1::Failed);
    assert!(
        reopened
            .pending_schedule_occurrences(16)
            .await
            .unwrap()
            .is_empty()
    );
}

/// How many occurrences the schedule keeps.
async fn occurrences_kept(store: &SqliteDomainStore, schedule: &ScheduleIdV1) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM schedule_occurrences WHERE schedule_id = ?1")
        .bind(schedule.as_str())
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

/// A prompt that was sent starts no Run and has no report to come: its
/// occurrence is over, and compacts as a failed one does. A started Run
/// whose report is missing is kept, as before.
#[tokio::test]
async fn sent_prompts_compact_while_started_runs_wait_for_their_reports() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let starts = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    let mut request = put_request();
    request.schedule_id = ScheduleIdV1::new("check-in").unwrap();
    request.idempotency_key = "schedule-put-2".into();
    request.target = ScheduleTargetV1::AgentPrompt(dure_app::ScheduleAgentPromptV1 {
        agent_id: dure_app::AgentIdV1::new("agent-1").unwrap(),
        prompt: "How is it going?".into(),
    });
    let sends = store
        .put_schedule(&request, 1_700_000_000_000)
        .await
        .unwrap();

    let first_minute = 1_700_000_040_000;
    for schedule in [&starts, &sends] {
        for index in 0..258_i64 {
            let scheduled_for_ms = first_minute + index * 60_000;
            let key = format!("{}-{index}", schedule.schedule_id.as_str());
            store
                .claim_schedule_occurrence(
                    &schedule.schedule_id,
                    schedule.revision,
                    scheduled_for_ms,
                    &key,
                    scheduled_for_ms,
                )
                .await
                .unwrap()
                .unwrap();
            let started = format!("started-{key}");
            store
                .finish_schedule_launch(&key, Some(&started), None, scheduled_for_ms + 1)
                .await
                .unwrap();
        }
    }

    assert_eq!(occurrences_kept(&store, &sends.schedule_id).await, 256);
    assert_eq!(occurrences_kept(&store, &starts.schedule_id).await, 258);
    let newest = store
        .schedule_occurrences(Some(&sends.schedule_id), 1)
        .await
        .unwrap();
    assert_eq!(
        newest[0].trigger.scheduled_for_ms(),
        Some(first_minute + 257 * 60_000)
    );
}

#[tokio::test]
async fn schema_twenty_backfills_admission_before_compacting_terminal_rows() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("state.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let schedule = store
        .put_schedule(&put_request(), 1_700_000_000_000)
        .await
        .unwrap();
    store.close().await;

    let options = SqliteConnectOptions::new().filename(&path);
    let mut legacy = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::query("DROP INDEX schedule_occurrences_pending_idx")
        .execute(&mut legacy)
        .await
        .unwrap();
    sqlx::query("DROP TABLE schedule_occurrences")
        .execute(&mut legacy)
        .await
        .unwrap();
    sqlx::query(crate::schedule_schema::CREATE_SCHEDULE_OCCURRENCES)
        .execute(&mut legacy)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE schedules DROP COLUMN admitted_through_ms")
        .execute(&mut legacy)
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&mut legacy)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&mut legacy).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 20, min_reader_version = 20, min_writer_version = 20 WHERE singleton = 1",
    )
    .execute(&mut legacy)
    .await
    .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut legacy)
        .await
        .unwrap();
    let template = serde_json::to_string(&template()).unwrap();
    let first_minute = 1_700_000_040_000;
    for index in 1..=258_i64 {
        let scheduled_for_ms = first_minute + index * 60_000;
        sqlx::query(
            r#"
            INSERT INTO schedule_occurrences (
                schedule_id, scheduled_for_ms, schema_version, schedule_revision,
                idempotency_key, run_template_json, state, operation_id, error_code,
                created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, 1, ?3, ?4, ?5, 'succeeded', ?6, NULL, ?2, ?7)
            "#,
        )
        .bind(schedule.schedule_id.as_str())
        .bind(scheduled_for_ms)
        .bind(i64::try_from(schedule.revision).unwrap())
        .bind(format!("legacy-run-{index}"))
        .bind(&template)
        .bind(format!("legacy-spawn-{index}"))
        .bind(scheduled_for_ms + 1)
        .execute(&mut legacy)
        .await
        .unwrap();
    }
    sqlx::query("COMMIT").execute(&mut legacy).await.unwrap();
    legacy.close().await.unwrap();

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM schedule_occurrences WHERE schedule_id = ?1")
            .bind(schedule.schedule_id.as_str())
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
    assert_eq!(count, 256);
    let admitted_through_ms: i64 =
        sqlx::query_scalar("SELECT admitted_through_ms FROM schedules WHERE schedule_id = ?1")
            .bind(schedule.schedule_id.as_str())
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
    assert_eq!(admitted_through_ms, first_minute + 258 * 60_000);
    let index_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'schedule_occurrences_pending_idx'",
    )
    .fetch_one(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(index_count, 1);
    assert!(
        migrated
            .claim_schedule_occurrence(
                &schedule.schedule_id,
                schedule.revision,
                first_minute + 60_000,
                "legacy-run-1",
                first_minute + 259 * 60_000,
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn only_a_removal_pause_marks_the_schedule_until_enabled_again() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let mut request = serde_json::to_value(put_request()).unwrap();
    for (revision, enabled, removal) in [
        (0, true, false),
        (1, false, false),
        (2, true, false),
        (3, false, true),
        (4, true, false),
        (5, false, false),
        (6, true, false),
        (7, false, true),
    ] {
        request["expectedRevision"] = revision.into();
        request["idempotencyKey"] = format!("change-{revision}").into();
        request["enabled"] = enabled.into();
        if removal {
            request["pausedByRemoval"] = true.into();
        } else {
            request.as_object_mut().unwrap().remove("pausedByRemoval");
        }
        let change = serde_json::from_value(request.clone()).unwrap();
        let saved = store.put_schedule(&change, revision).await.unwrap();
        assert_eq!(store.put_schedule(&change, revision).await.unwrap(), saved);
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let (list, complete) = reopened.schedules(1).await.unwrap();
        assert!(complete);
        assert_eq!(list, [saved]);
        let listed = serde_json::to_value(&list[0]).unwrap();
        assert_eq!(
            listed.get("pausedByRemoval"),
            removal.then_some(&serde_json::Value::Bool(true))
        );
        assert!(listed.get("autoPause").is_none());
    }
    // An older writer doesn't know to clear the marker, but every put advances the revision.
    for enabled in [true, false] {
        sqlx::query("UPDATE schedules SET revision = revision + 1, enabled = ?")
            .bind(enabled)
            .execute(&store.pool)
            .await
            .unwrap();
        let (list, _) = store.schedules(1).await.unwrap();
        let listed = serde_json::to_value(&list[0]).unwrap();
        assert!(listed.get("pausedByRemoval").is_none());
    }
}
