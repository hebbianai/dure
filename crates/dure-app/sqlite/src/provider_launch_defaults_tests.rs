use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1, AgentSpawnAuthorityV1,
    AgentSpawnJournalStore, AgentSpawnLaunchPlanV1, AgentSpawnPermissionModeV1,
    AgentSpawnPlanIntentDraftV1, AgentSpawnPreviewIntentV1, AgentSpawnRuntimePlanV1,
    AgentSpawnWorktreePolicyV1, CURRENT_STORE_SCHEMA_VERSION, CapabilityIdV1, DomainStore,
    DomainStoreErrorV1, OperationEventIdV1, OperationIdV1,
    PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1, PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
    ProjectIdV1, ProviderIdV1, ProviderLaunchDefaultV1, ProviderLaunchDefaultsPutDispositionV1,
    ProviderLaunchDefaultsPutRequestV1, ProviderLaunchDefaultsV1, ProviderLaunchFeatureIdV1,
    ProviderLaunchPermissionModeV1, RuntimeKindIdV1, WorkspaceIdV1,
};
use sqlx::Row;
use tokio::sync::Barrier;

use super::SqliteDomainStore;
use super::schema::downgrade_workflow_launch_fixture_to_v31;

fn defaults(
    permission_mode: ProviderLaunchPermissionModeV1,
) -> BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1> {
    BTreeMap::from([(
        ProviderIdV1::new("codex").unwrap(),
        ProviderLaunchDefaultV1::new(permission_mode),
    )])
}

fn put_request(
    idempotency_key: &str,
    expected_revision: u64,
    permission_mode: ProviderLaunchPermissionModeV1,
) -> ProviderLaunchDefaultsPutRequestV1 {
    ProviderLaunchDefaultsPutRequestV1 {
        schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
        idempotency_key: idempotency_key.into(),
        expected_revision,
        defaults: defaults(permission_mode),
    }
}

fn spawn_draft(idempotency_key: &str) -> AgentSpawnPlanIntentDraftV1 {
    AgentSpawnPlanIntentDraftV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new(format!("spawn-{idempotency_key}")).unwrap(),
        authority: AgentSpawnAuthorityV1 {
            backend_id: "dure-local".into(),
            backend_generation: "generation-1".into(),
            project_id: ProjectIdV1::new("dure").unwrap(),
            root_id: "root_0123456789abcdef0123456789abcdef".into(),
            repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
        },
        request: AgentSpawnPreviewIntentV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            idempotency_key: idempotency_key.into(),
            project_id: ProjectIdV1::new("dure").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            agent_name: format!("codex-{idempotency_key}"),
            worktree: AgentSpawnWorktreePolicyV1::ProjectRoot,
            provider_conversation_fork: None,
            provider_conversation_ref: Default::default(),
            permission_override: None,
            prompt_digest: None,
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
        agent_id: AgentIdV1::new(format!("agent-{idempotency_key}")).unwrap(),
        workspace_id: WorkspaceIdV1::new(format!("workspace-{idempotency_key}")).unwrap(),
        launch: AgentSpawnLaunchPlanV1::NativeCli {
            session_id: format!("session-{idempotency_key}"),
            runtime: AgentSpawnRuntimePlanV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                required_capabilities: vec![CapabilityIdV1::new("provider-launch").unwrap()],
            },
        },
    }
}

#[tokio::test]
async fn cas_put_if_absent_converges_across_windows_and_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("application-state.sqlite3");
    let first_store = SqliteDomainStore::open(&path).await.unwrap();
    let second_store = SqliteDomainStore::open(&path).await.unwrap();
    let barrier = Arc::new(Barrier::new(3));

    let first_barrier = Arc::clone(&barrier);
    let first_task = tokio::spawn(async move {
        first_barrier.wait().await;
        let result = first_store
            .put_provider_launch_defaults(
                &put_request(
                    "legacy-window-a",
                    0,
                    ProviderLaunchPermissionModeV1::BypassApprovals,
                ),
                10,
            )
            .await;
        first_store.close().await;
        result
    });
    let second_barrier = Arc::clone(&barrier);
    let second_task = tokio::spawn(async move {
        second_barrier.wait().await;
        let result = second_store
            .put_provider_launch_defaults(
                &put_request(
                    "legacy-window-b",
                    0,
                    ProviderLaunchPermissionModeV1::RequireApprovals,
                ),
                11,
            )
            .await;
        second_store.close().await;
        result
    });
    barrier.wait().await;
    let receipts = [
        first_task.await.unwrap().unwrap(),
        second_task.await.unwrap().unwrap(),
    ];
    assert_eq!(
        receipts
            .iter()
            .filter(|receipt| receipt.disposition == ProviderLaunchDefaultsPutDispositionV1::Created)
            .count(),
        1
    );
    assert_eq!(
        receipts
            .iter()
            .filter(|receipt| {
                receipt.disposition == ProviderLaunchDefaultsPutDispositionV1::PreservedExisting
            })
            .count(),
        1
    );
    assert_eq!(receipts[0].document, receipts[1].document);

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened.provider_launch_defaults().await.unwrap(),
        receipts[0].document
    );
}

#[tokio::test]
async fn an_older_writer_keeps_the_launch_features_a_newer_one_turned_on() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("application-state.sqlite3");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let codex = ProviderIdV1::new("codex").unwrap();
    let code_mode = ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap();
    let featured = BTreeMap::from([(
        codex.clone(),
        ProviderLaunchDefaultV1 {
            permission_mode: ProviderLaunchPermissionModeV1::RequireApprovals,
            features: BTreeSet::from([code_mode.clone()]),
        },
    )]);
    let turned_on = store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
                idempotency_key: "newer-window".into(),
                expected_revision: 0,
                defaults: featured.clone(),
            },
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        turned_on.schema_version,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2
    );
    assert_eq!(turned_on.document.defaults, featured);

    // An older app or CLI writes the permission it knows, and reads back
    // the document of its own version.
    let older = put_request(
        "older-window",
        1,
        ProviderLaunchPermissionModeV1::BypassApprovals,
    );
    let kept = store
        .put_provider_launch_defaults(&older, 20)
        .await
        .unwrap();
    assert_eq!(
        kept.schema_version,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
    );
    assert_eq!(
        kept.document.schema_version,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
    );
    assert_eq!(
        kept.document.defaults,
        defaults(ProviderLaunchPermissionModeV1::BypassApprovals)
    );
    assert_eq!(
        store
            .put_provider_launch_defaults(&older, 30)
            .await
            .unwrap(),
        kept
    );

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let stored = reopened.provider_launch_defaults().await.unwrap();
    assert_eq!(stored.revision, 2);
    assert_eq!(
        stored.schema_version,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2
    );
    assert_eq!(stored.launch_features(&codex), &BTreeSet::from([code_mode]));
    assert_eq!(
        stored.defaults[&codex].permission_mode,
        ProviderLaunchPermissionModeV1::BypassApprovals
    );
    assert_eq!(
        stored
            .for_reader(PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1)
            .unwrap(),
        kept.document
    );

    // What a build that predates launch features reads: version 1 columns,
    // bound by their own fingerprint, with the feature kept beside them.
    let row = sqlx::query(
        "SELECT defaults_json, fingerprint, launch_features_json FROM provider_launch_defaults",
    )
    .fetch_one(&reopened.pool)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(row.get::<String, _>("defaults_json").as_str())
            .unwrap(),
        serde_json::json!({ "codex": { "permissionMode": "bypass_approvals" } })
    );
    assert_eq!(
        row.get::<String, _>("fingerprint"),
        kept.document.fingerprint.as_str()
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            row.get::<String, _>("launch_features_json").as_str()
        )
        .unwrap(),
        serde_json::json!({ "codex": ["experimental_code_mode"] })
    );

    // Turning the feature off again is a newer writer's exact write.
    let turned_off = store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
                idempotency_key: "newer-window-off".into(),
                expected_revision: 2,
                defaults: defaults(ProviderLaunchPermissionModeV1::BypassApprovals),
            },
            40,
        )
        .await
        .unwrap();
    assert!(turned_off.document.launch_features(&codex).is_empty());
    assert_eq!(
        turned_off.document.schema_version,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
    );
}

#[tokio::test]
async fn schema_sixty_nine_keeps_its_defaults_and_gains_launch_features() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("application-state.sqlite3");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let before = store
        .put_provider_launch_defaults(
            &put_request(
                "before-v70",
                0,
                ProviderLaunchPermissionModeV1::BypassApprovals,
            ),
            10,
        )
        .await
        .unwrap();
    // The step runs cleanly on a store that already has its columns, and on
    // one that has neither.
    let wind_back = |statements: &'static [&'static str]| {
        let path = path.clone();
        async move {
            let store = SqliteDomainStore::open(&path).await.unwrap();
            for statement in statements {
                sqlx::query(*statement).execute(&store.pool).await.unwrap();
            }
            store.close().await;
            SqliteDomainStore::open(&path).await.unwrap()
        }
    };
    store.close().await;
    let again = wind_back(&["UPDATE store_metadata SET schema_version = 69"]).await;
    assert_eq!(
        again.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    again.close().await;
    let migrated = wind_back(&[
        "ALTER TABLE provider_launch_defaults DROP COLUMN launch_features_json",
        "ALTER TABLE agent_spawn_events DROP COLUMN launch_features_json",
        "UPDATE store_metadata SET schema_version = 69",
    ])
    .await;
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated.provider_launch_defaults().await.unwrap(),
        before.document
    );
    let codex = ProviderIdV1::new("codex").unwrap();
    let turned_on = migrated
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
                idempotency_key: "after-v70".into(),
                expected_revision: 1,
                defaults: BTreeMap::from([(
                    codex.clone(),
                    ProviderLaunchDefaultV1 {
                        permission_mode: ProviderLaunchPermissionModeV1::BypassApprovals,
                        features: BTreeSet::from([ProviderLaunchFeatureIdV1::new(
                            "experimental_code_mode",
                        )
                        .unwrap()]),
                    },
                )]),
            },
            20,
        )
        .await
        .unwrap();
    assert_eq!(
        migrated.provider_launch_defaults().await.unwrap(),
        turned_on.document
    );
}

#[tokio::test]
async fn strict_updates_replay_exact_receipts_and_report_typed_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let request = put_request(
        "defaults-create",
        0,
        ProviderLaunchPermissionModeV1::BypassApprovals,
    );
    let created = store
        .put_provider_launch_defaults(&request, 10)
        .await
        .unwrap();
    assert_eq!(
        store
            .put_provider_launch_defaults(&request, 999)
            .await
            .unwrap(),
        created
    );
    assert!(matches!(
        store
            .put_provider_launch_defaults(
                &put_request(
                    "stale-update",
                    9,
                    ProviderLaunchPermissionModeV1::RequireApprovals,
                ),
                20,
            )
            .await,
        Err(DomainStoreErrorV1::ProviderLaunchDefaultsRevisionConflict {
            expected_revision: 9,
            actual_revision: 1,
        })
    ));
    let mut divergent = request.clone();
    divergent.defaults = defaults(ProviderLaunchPermissionModeV1::RequireApprovals);
    assert!(matches!(
        store.put_provider_launch_defaults(&divergent, 20).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));

    let mut forged = created.clone();
    forged.document = ProviderLaunchDefaultsV1::new(
        created.document.revision,
        defaults(ProviderLaunchPermissionModeV1::RequireApprovals),
    )
    .unwrap();
    sqlx::query(
        "UPDATE provider_launch_defaults_put_receipts SET receipt_json = ?1 WHERE idempotency_key = ?2",
    )
    .bind(serde_json::to_string(&forged).unwrap())
    .bind(&request.idempotency_key)
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(matches!(
        store.put_provider_launch_defaults(&request, 30).await,
        Err(DomainStoreErrorV1::Storage {
            code: "corrupt_provider_launch_defaults",
            ..
        })
    ));
}

#[tokio::test]
async fn omitted_permission_is_resolved_and_frozen_in_the_atomic_spawn_plan() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let bypass = store
        .put_provider_launch_defaults(
            &put_request(
                "defaults-bypass",
                0,
                ProviderLaunchPermissionModeV1::BypassApprovals,
            ),
            10,
        )
        .await
        .unwrap();
    let first = store
        .append_agent_spawn_plan_resolving_provider_defaults(
            spawn_draft("inherit-a"),
            OperationEventIdV1::new("event-inherit-a").unwrap(),
            11,
            false,
            Ok,
        )
        .await
        .unwrap();
    assert_eq!(
        first.plan.request.permission_mode,
        AgentSpawnPermissionModeV1::SkipPermissions
    );
    let proof = first.plan.provider_launch_defaults.as_ref().unwrap();
    assert_eq!(proof.revision, bypass.document.revision);
    assert_eq!(proof.fingerprint, bypass.document.fingerprint);
    assert_eq!(proof.permission_override, None);

    store
        .put_provider_launch_defaults(
            &put_request(
                "defaults-require",
                bypass.document.revision,
                ProviderLaunchPermissionModeV1::RequireApprovals,
            ),
            12,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_spawn_receipt(&first.operation_id)
            .await
            .unwrap()
            .unwrap(),
        first
    );
    let second = store
        .append_agent_spawn_plan_resolving_provider_defaults(
            spawn_draft("inherit-b"),
            OperationEventIdV1::new("event-inherit-b").unwrap(),
            13,
            false,
            Ok,
        )
        .await
        .unwrap();
    assert_eq!(
        second.plan.request.permission_mode,
        AgentSpawnPermissionModeV1::Default
    );
    assert_eq!(
        second.plan.provider_launch_defaults.unwrap().revision,
        bypass.document.revision + 1
    );
}

#[tokio::test]
async fn the_planned_event_keeps_agent_origin_outside_the_version_one_plan() {
    let root = tempfile::tempdir().unwrap();
    let mut events = Vec::new();
    for marked in [false, true] {
        let path = root.path().join(format!("origin-{marked}.sqlite3"));
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let receipt = store
            .append_agent_spawn_plan_resolving_provider_defaults(
                spawn_draft("same"),
                OperationEventIdV1::new("event-same").unwrap(),
                9,
                marked,
                Ok,
            )
            .await
            .unwrap();
        // A plan written before the store knew the origin.
        if !marked {
            for statement in [
                "ALTER TABLE agent_spawn_events DROP COLUMN started_by_agent",
                "UPDATE store_metadata SET schema_version = 114",
            ] {
                sqlx::query(statement).execute(&store.pool).await.unwrap();
            }
        }
        store.close().await;
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let row = sqlx::query(
            "SELECT started_by_agent, body_json FROM agent_spawn_events WHERE operation_id = ?1 AND sequence = 1",
        )
        .bind(receipt.operation_id.as_str())
        .fetch_one(&reopened.pool)
        .await
        .unwrap();
        assert_eq!(
            row.get::<Option<i64>, _>("started_by_agent"),
            marked.then_some(1)
        );
        assert_eq!(
            reopened
                .agent_spawn_started_by_agent(&receipt.operation_id)
                .await
                .unwrap(),
            marked
        );
        events.push(row.get::<String, _>("body_json"));
        let body: dure_app::AgentSpawnJournalEventBodyV1 =
            serde_json::from_str(row.get("body_json")).unwrap();
        assert_eq!(
            body,
            dure_app::AgentSpawnJournalEventBodyV1::Planned {
                plan: Box::new(receipt.plan.clone())
            }
        );
        assert_eq!(
            reopened
                .agent_spawn_receipt(&receipt.operation_id)
                .await
                .unwrap(),
            Some(receipt)
        );
    }
    // The old strict reader verifies both the field set and the plan token.
    assert_eq!(events[0], events[1]);
}

#[tokio::test]
async fn work_level_stays_with_the_first_event_across_receipt_repair() {
    use super::AgentSpawnOptions;
    use dure_app::WorkLevelStartV1;
    use serde_json::json;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("plans.sqlite3");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let choice: WorkLevelStartV1 = serde_json::from_value(json!({
        "request":{"kind":"medium", "levelRevision":0, "providerId":"codex",
            "executionProfile":{"kind":"provider_default"}},
        "explicitEffort":"high", "levelRevision":0, "effortReason":"override"
    }))
    .unwrap();
    let edit = |level, rev| {
        serde_json::from_value(json!({
            "schemaVersion":1, "level":level, "expectedRevision":rev,
            "change":{"kind":"set","choices":[]}
        }))
        .unwrap()
    };
    store.edit_work_level(&edit("easy", 0)).await.unwrap();
    let draft = |key: &str| {
        let mut draft = spawn_draft(key);
        draft.request.model = Some(serde_json::from_value(json!("example-model")).unwrap());
        draft.request.effort = choice.explicit_effort.clone();
        draft
    };
    let plan = |key: &str| {
        store.append_agent_spawn_plan_with_options(
            draft(key),
            OperationEventIdV1::new(format!("event-{key}")).unwrap(),
            9,
            false,
            AgentSpawnOptions {
                start_folder: None,
                work_level: Some(&choice),
            },
            Ok,
        )
    };
    // An edit to another level must not block admission.
    let receipt = plan("first").await.unwrap();
    let id = &receipt.operation_id;
    assert_eq!(
        store.recorded_work_level(id).await.unwrap().as_ref(),
        Some(&choice)
    );
    let before = serde_json::to_value(&receipt).unwrap();
    assert!(before["plan"]["request"].get("workLevel").is_none());

    store.edit_work_level(&edit("medium", 1)).await.unwrap();
    assert!(matches!(
        plan("stale").await,
        Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
            code: "agent_spawn_revision_conflict"
        })
    ));
    assert!(
        store
            .agent_spawn_receipt_by_idempotency_key("stale")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .recorded_work_level(&draft("stale").operation_id)
            .await
            .unwrap()
            .is_none()
    );

    sqlx::query("DELETE FROM agent_spawn_receipts")
        .execute(&store.pool)
        .await
        .unwrap();
    assert_eq!(store.rebuild_agent_spawn_receipts().await.unwrap(), 1);
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let rebuilt = reopened.agent_spawn_receipt(id).await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(rebuilt).unwrap(), before);
    assert_eq!(
        reopened.recorded_work_level(id).await.unwrap(),
        Some(choice)
    );
}

/// A Run launches with the features its plan resolved, however often its
/// apply retries and whatever a person turned on or off since.
#[tokio::test]
async fn launch_features_are_frozen_beside_the_spawn_plan() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    let code_mode = ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap();
    let with_features = |features: BTreeSet<ProviderLaunchFeatureIdV1>| {
        BTreeMap::from([(
            ProviderIdV1::new("codex").unwrap(),
            ProviderLaunchDefaultV1 {
                permission_mode: ProviderLaunchPermissionModeV1::RequireApprovals,
                features,
            },
        )])
    };
    let put = |key: &str, revision: u64, features| ProviderLaunchDefaultsPutRequestV1 {
        schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
        idempotency_key: key.into(),
        expected_revision: revision,
        defaults: with_features(features),
    };
    let before = store
        .append_agent_spawn_plan_resolving_provider_defaults(
            spawn_draft("before-on"),
            OperationEventIdV1::new("event-before-on").unwrap(),
            9,
            false,
            Ok,
        )
        .await
        .unwrap();
    store
        .put_provider_launch_defaults(&put("turn-on", 0, BTreeSet::from([code_mode.clone()])), 10)
        .await
        .unwrap();
    let planned = store
        .append_agent_spawn_plan_resolving_provider_defaults(
            spawn_draft("while-on"),
            OperationEventIdV1::new("event-while-on").unwrap(),
            11,
            false,
            Ok,
        )
        .await
        .unwrap();
    store
        .put_provider_launch_defaults(&put("turn-off", 1, BTreeSet::new()), 12)
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_spawn_launch_features(&planned.operation_id)
            .await
            .unwrap(),
        BTreeSet::from([code_mode])
    );
    assert!(
        store
            .agent_spawn_launch_features(&before.operation_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn provider_admission_failure_rolls_back_the_atomic_spawn_plan() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();

    let error = store
        .append_agent_spawn_plan_resolving_provider_defaults(
            spawn_draft("rejected"),
            OperationEventIdV1::new("event-rejected").unwrap(),
            10,
            true,
            |_| {
                Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
                    code: "agent_spawn_provider_unavailable",
                })
            },
        )
        .await
        .unwrap_err();

    assert_eq!(
        error,
        DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
            code: "agent_spawn_provider_unavailable",
        }
    );
    assert!(
        store
            .agent_spawn_receipt_by_idempotency_key("rejected")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_busy_spawn_plan_waits_for_the_writer_and_admits_once() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
        .await
        .unwrap();
    // Short waits over a long window, so the release below lands inside it.
    const RETRY_UNTIL_RELEASED: &[Duration] = &[Duration::from_millis(25); 400];
    let other = store.contending_writer(RETRY_UNTIL_RELEASED).await;
    let lock = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let mut admissions = 0;
    let mut preview = Box::pin(other.append_agent_spawn_plan_resolving_provider_defaults(
        spawn_draft("busy"),
        OperationEventIdV1::new("event-busy").unwrap(),
        10,
        false,
        |plan| {
            admissions += 1;
            Ok(plan)
        },
    ));

    // With a zero busy timeout, a plan write that does not retry fails well
    // within this wait.
    assert!(
        tokio::time::timeout(Duration::from_millis(250), preview.as_mut())
            .await
            .is_err(),
        "a plan that finds the write lock held must wait, not fail"
    );
    lock.rollback().await.unwrap();
    let planned = preview.await.unwrap();
    assert_eq!(planned.last_sequence, 1);
    assert_eq!(admissions, 1);
    assert_eq!(
        store
            .agent_spawn_receipt_by_idempotency_key("busy")
            .await
            .unwrap(),
        Some(planned)
    );
    other.close().await;
    store.close().await;
}

#[tokio::test]
async fn malformed_authority_and_schema_nineteen_migration_fail_or_recover_typed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("application-state.sqlite3");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    store
        .put_provider_launch_defaults(
            &put_request(
                "defaults-create",
                0,
                ProviderLaunchPermissionModeV1::BypassApprovals,
            ),
            10,
        )
        .await
        .unwrap();
    sqlx::query("UPDATE provider_launch_defaults SET fingerprint = 'sha256:bad'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(matches!(
        store.provider_launch_defaults().await,
        Err(DomainStoreErrorV1::Storage {
            code: "corrupt_provider_launch_defaults",
            ..
        })
    ));

    sqlx::query("DELETE FROM provider_launch_defaults")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_launch_defaults_put_receipts")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_launch_defaults")
        .execute(&store.pool)
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&store.pool)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&store.pool).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 19, min_reader_version = 19, min_writer_version = 19 WHERE singleton = 1",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated.provider_launch_defaults().await.unwrap().revision,
        0
    );
}
