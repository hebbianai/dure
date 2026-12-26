use super::*;

#[tokio::test]
async fn deferred_api_reuses_stop_recovery_and_observation_only_replay() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, WakeBodyV1, hibernate, wake};
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("deferred-structured-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Deferred fixture".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, _) =
        initialize_structured_source_for_provider(&state, agent_id, provider_id).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(source.provider_id.clone(), Arc::new(RepairableReplacementRuntime {
        store: Arc::clone(&state.store),
        stop_count: Arc::clone(&stop_count),
        open_count: Arc::clone(&open_count),
        first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        second_failure_kind: None,
        succeed_on_retry: true,
    })).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
        expected_source_revision: 1,
        wake_after_stop: false,
        scheduled_work_holds: false,
        stop_background_work: false,
        ended_conversation: None,
        expected_idle: None,
    };
    let mut stale = body.clone();
    stale.expected_source_revision = 2;
    assert_eq!(
        hibernate(&state, "stale-hibernate", stale)
            .await
            .unwrap_err()
            .code,
        "agent_runtime_transition_conflict"
    );
    assert_eq!(stop_count.load(Ordering::SeqCst), 0);
    {
        // Admission was queued while this backend was current. A replacement
        // published before the Agent lock became available must prevent stop.
        let guard = state.agent_operations.acquire(&source.agent_id).await;
        let mut pending = std::pin::pin!(hibernate(&state, "queued-old-backend", body.clone()));
        assert!(futures_util::FutureExt::now_or_never(pending.as_mut()).is_none());
        let mut replacement = state.descriptor.clone();
        replacement.generation = random_generation().unwrap();
        write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
        assert!(!state.is_mutation_authority());
        drop(guard);
        let refused = pending.await;
        assert_eq!(
            stop_count.load(Ordering::SeqCst),
            0,
            "a superseded backend must not stop the queued source"
        );
        assert_eq!(refused.unwrap_err().code, "recovering");
    }
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    let asleep = hibernate(&state, "sleep-once", body.clone()).await.unwrap();
    let observed = serde_json::to_value(&asleep).unwrap();
    assert_eq!(observed["stage"], "source_stopped");
    assert_eq!(observed["deferredTarget"]["state"], "waiting");
    assert_eq!(stop_count.load(Ordering::SeqCst), 1);
    assert_eq!(open_count.load(Ordering::SeqCst), 0);
    state.store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap(),
    );
    assert_eq!(
        hibernate(&state, "sleep-once", body.clone()).await.unwrap(),
        asleep
    );
    let wake_body = WakeBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
        operation_id: OperationIdV1::new(observed["operationId"].as_str().unwrap()).unwrap(),
        expected_journal_revision: observed["journalRevision"].as_i64().unwrap(),
        expected_provider_conversation_ref: Some("conversation-retained".into()),
        message: None,
    };
    {
        let guard = state.agent_operations.acquire(&source.agent_id).await;
        let mut pending = std::pin::pin!(wake(&state, "queued-old-backend", wake_body.clone()));
        assert!(futures_util::FutureExt::now_or_never(pending.as_mut()).is_none());
        let mut replacement = state.descriptor.clone();
        replacement.generation = random_generation().unwrap();
        write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
        assert!(!state.is_mutation_authority());
        drop(guard);
        let refused = pending.await;
        assert_eq!(
            open_count.load(Ordering::SeqCst),
            0,
            "a superseded backend must not wake the queued source"
        );
        assert_eq!(refused.unwrap_err().code, "recovering");
    }
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    let mut wrong_conversation = wake_body.clone();
    wrong_conversation.expected_provider_conversation_ref = Some("historical-conversation".into());
    assert_eq!(
        wake(&state, "historical-pane", wrong_conversation)
            .await
            .unwrap_err()
            .code,
        "agent_runtime_transition_conflict"
    );
    assert_eq!(open_count.load(Ordering::SeqCst), 0);
    assert_eq!(
        serde_json::to_value(hibernate(&state, "sleep-once", body.clone()).await.unwrap()).unwrap(),
        observed
    );
    // Without its provider's program the Chat stays asleep, as it was.
    let mut without_program =
        structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    without_program
        .register(
            source.provider_id.clone(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::default(),
                attach_error: None,
            }),
        )
        .unwrap();
    let installed = std::mem::replace(&mut state.structured_runtimes, Arc::new(without_program));
    assert_eq!(
        wake(&state, "wake-without-program", wake_body.clone())
            .await
            .unwrap_err()
            .code,
        "counting_structured_runtime_unavailable"
    );
    state.structured_runtimes = installed;
    assert_eq!(
        serde_json::to_value(hibernate(&state, "sleep-once", body.clone()).await.unwrap()).unwrap(),
        observed
    );
    // An actual adapter failure leaves the authorized target in the existing
    // journal. Replaying the request cannot become a second launch attempt.
    assert_eq!(
        wake(&state, "wake-once", wake_body.clone())
            .await
            .unwrap_err()
            .code,
        "fixture_target_start_failed"
    );
    wake(&state, "wake-once", wake_body.clone()).await.unwrap();
    assert_eq!(open_count.load(Ordering::SeqCst), 1);
    let pending = state
        .store
        .agent_runtime_transition(&wake_body.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, pending, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    let awake = wake(&state, "wake-once", wake_body).await.unwrap();
    let observed = serde_json::to_value(&awake).unwrap();
    assert_eq!(observed["state"], "stable");
    assert_eq!(
        observed["receipt"]["providerConversationRef"],
        "conversation-retained"
    );
    assert_eq!(observed["receipt"]["selectionRevision"], 2);
    assert_eq!(hibernate(&state, "sleep-once", body).await.unwrap(), awake);
    assert_eq!(stop_count.load(Ordering::SeqCst), 1);
    assert_eq!(open_count.load(Ordering::SeqCst), 2);
}

/// One hibernate request that wakes after its stop restarts a Chat on the
/// same conversation (#2694). A provider that could not start again is
/// refused before anything stops. A target that fails to start after the
/// stop keeps its granted wake in the journal for recovery, so a retry of
/// the same request moves nothing again, and the same attempt asked the
/// other way is a conflict.
#[tokio::test]
async fn a_hibernation_that_wakes_after_its_stop_restarts_the_same_conversation_once() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("updated-structured-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Update fixture".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, _) =
        initialize_structured_source_for_provider(&state, agent_id, provider_id).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    make_fixture_mutation_authority(&mut state);
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
        expected_source_revision: 1,
        expected_idle: None,
        wake_after_stop: true,
        scheduled_work_holds: false,
        stop_background_work: false,
        ended_conversation: None,
    };

    let mut without_program =
        structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    without_program
        .register(
            source.provider_id.clone(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::default(),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(without_program);
    assert_eq!(
        hibernate(&state, "update-without-program", body.clone())
            .await
            .unwrap_err()
            .code,
        "counting_structured_runtime_unavailable"
    );
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap(),
        None,
        "nothing was admitted, so nothing stopped"
    );

    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(source.provider_id.clone(), Arc::new(RepairableReplacementRuntime {
        store: Arc::clone(&state.store),
        stop_count: Arc::clone(&stop_count),
        open_count: Arc::clone(&open_count),
        first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        second_failure_kind: None,
        succeed_on_retry: true,
    })).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    assert_eq!(
        hibernate(&state, "update-once", body.clone())
            .await
            .unwrap_err()
            .code,
        "fixture_target_start_failed"
    );
    assert_eq!(
        (
            stop_count.load(Ordering::SeqCst),
            open_count.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
    let woken = state
        .store
        .active_agent_runtime_transition(&source.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(woken.journal_revision, 3, "stopped at 2, woken at 3");
    assert!(woken.permits_target_effects());
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(&source.agent_id),
        "recovery finishes a woken target"
    );

    let observed = serde_json::to_value(
        hibernate(&state, "update-once", body.clone())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(observed["stage"], "source_stopped");
    let mut other_way = body.clone();
    other_way.wake_after_stop = false;
    assert_eq!(
        hibernate(&state, "update-once", other_way)
            .await
            .unwrap_err()
            .code,
        "agent_runtime_transition_idempotency_conflict"
    );
    assert_eq!(
        (
            stop_count.load(Ordering::SeqCst),
            open_count.load(Ordering::SeqCst)
        ),
        (1, 1),
        "a retry only observes"
    );

    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, woken, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    let moved =
        serde_json::to_value(hibernate(&state, "update-once", body).await.unwrap()).unwrap();
    assert_eq!(moved["state"], "stable");
    assert_eq!(
        moved["receipt"]["providerConversationRef"],
        "conversation-retained"
    );
    assert_eq!(moved["receipt"]["selectionRevision"], 2);
    assert_eq!(
        (
            stop_count.load(Ordering::SeqCst),
            open_count.load(Ordering::SeqCst)
        ),
        (1, 2)
    );
}

/// A restart whose wake the store refuses after the stop leaves the agent
/// asleep, and the request is told so (#2694): the first time, and on a
/// replay after that answer was lost, which reads it back from the journal
/// and stops nothing again.
#[tokio::test]
async fn a_restart_whose_wake_is_refused_says_so_again_on_a_replay() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("refused-update-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Refused update fixture".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, _) =
        initialize_structured_source_for_provider(&state, agent_id, provider_id).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    make_fixture_mutation_authority(&mut state);
    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(source.provider_id.clone(), Arc::new(RepairableReplacementRuntime {
        store: Arc::clone(&state.store),
        stop_count: Arc::clone(&stop_count),
        open_count: Arc::clone(&open_count),
        first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        second_failure_kind: None,
        succeed_on_retry: true,
    })).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    // The selection changes as the stop is recorded, which nothing in a
    // backend does, so the store refuses the wake that the stop grants.
    sqlx::query(
        "CREATE TRIGGER fixture_selection_moves_at_stop AFTER UPDATE ON agent_runtime_transitions \
         WHEN OLD.state = 'admitted' AND NEW.state = 'source_stopped' BEGIN \
         UPDATE agent_runtime_selections SET updated_at_ms = updated_at_ms + 1, \
         selection_json = json_set(selection_json, '$.updatedAtMs', \
         json_extract(selection_json, '$.updatedAtMs') + 1) WHERE agent_id = NEW.agent_id; END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
        expected_source_revision: 1,
        expected_idle: None,
        wake_after_stop: true,
        scheduled_work_holds: false,
        stop_background_work: false,
        ended_conversation: None,
    };
    for attempt in ["first answer", "replay"] {
        assert_eq!(
            hibernate(&state, "update-refused", body.clone())
                .await
                .unwrap_err()
                .code,
            "agent_runtime_target_deferred",
            "{attempt}"
        );
    }
    let asleep = state
        .store
        .active_agent_runtime_transition(&source.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(asleep.journal_revision, 2, "stopped, never woken");
    assert!(asleep.is_dormant(), "{:?}", asleep.deferred_target);
    assert_eq!(
        (
            stop_count.load(Ordering::SeqCst),
            open_count.load(Ordering::SeqCst)
        ),
        (1, 0),
        "the replay stops nothing again"
    );
}

/// A Run whose first turn never started has no provider conversation to wake.
/// Hibernate names that reason as terminal instead of an invalid journal
/// record that asks the caller to retry, and leaves the source running.
#[tokio::test]
async fn hibernate_names_a_source_without_a_resumable_conversation() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("fresh-structured-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Fresh fixture".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, _) =
        initialize_structured_source_with_conversation(&state, agent_id, provider_id, None).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(source.provider_id.clone(), Arc::new(RepairableReplacementRuntime {
        store: Arc::clone(&state.store),
        stop_count: Arc::clone(&stop_count),
        open_count: Arc::clone(&open_count),
        first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
        second_failure_kind: None,
        succeed_on_retry: true,
    })).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
        expected_source_revision: 1,
        wake_after_stop: false,
        scheduled_work_holds: false,
        stop_background_work: false,
        ended_conversation: None,
        expected_idle: None,
    };
    // A Chat restarts only the conversation it has (#2821 starts only a
    // terminal Agent fresh).
    for (attempt, wake_after_stop) in [
        ("fresh-hibernate", false),
        ("fresh-hibernate-retry", false),
        ("fresh-chat-restart", true),
    ] {
        let body = HibernateBodyV1 {
            wake_after_stop,
            ..body.clone()
        };
        let refused = hibernate(&state, attempt, body).await.unwrap_err();
        assert_eq!(
            refused.code,
            "agent_runtime_provider_conversation_unavailable"
        );
        assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
    }
    assert_eq!(stop_count.load(Ordering::SeqCst), 0);
    assert_eq!(open_count.load(Ordering::SeqCst), 0);
    assert!(matches!(
        crate::agent_runtime_projection::read_locked(&state, &source.agent_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
}

#[tokio::test]
async fn deferred_driver_does_not_launch_on_repeated_drive_or_reopened_store() {
    let (root, mut state, launcher, _) = fixture(Vec::new()).await;
    let (source, binding) = initialize_structured_source(&state).await;
    let plan = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new("deferred-runtime").unwrap(),
        idempotency_key: "deferred-runtime-key".into(),
        source: source.clone(),
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
            "conversation-retained",
        )
        .unwrap(),
        target_interaction_profile: source.interaction_profile,
        target_execution_profile: source.execution_profile.clone(),
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 20,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    state
        .store
        .admit_deferred_agent_runtime_transition(&plan)
        .await
        .unwrap();
    // This fixture proves journal/drive behavior, not an actual process stop.
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    for _ in 0..2 {
        state.store = Arc::new(
            SqliteDomainStore::open(root.path().join("domain.sqlite"))
                .await
                .unwrap(),
        );
        let retained = state
            .store
            .agent_runtime_transition(&plan.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            agent_runtime_transition_apply::drive_locked(&state, retained, None)
                .await
                .unwrap(),
            agent_runtime_transition_apply::TransitionDriveOutcome::Deferred
        ));
        assert_eq!(
            state
                .store
                .agent_runtime_transition(&plan.operation_id)
                .await
                .unwrap(),
            Some(stopped.clone())
        );
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&source.agent_id)
                .await
                .unwrap(),
            Some(source.clone())
        );
        assert!(launcher.requests().is_empty());
    }
}

/// Seeds a native Agent of `provider` that ran in its own worktree of a
/// project checkout and hibernated. No schedule started it, so nothing owns
/// restoring the worktree. Returns the dormant transition, the recovery fixture and the
/// worktree folder.
pub(super) async fn hibernated_native(
    agent: &str,
    provider: &str,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    AgentRuntimeTransitionRecordV1,
    PathBuf,
) {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let (root, state, launcher, _, _) = fixture_with_source_launch_authority(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-asleep".into()),
            agent_provider_id: ProviderIdV1::new(provider).unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let checkout = root.path().join("project-checkout");
    let worktree = checkout.join(".worktrees").join(agent);
    fs::create_dir_all(&worktree).unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: checkout.to_string_lossy().into_owned(),
            display_name: "Fixture project".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: worktree.to_string_lossy().into_owned(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new(provider).unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let operation_id = OperationIdV1::new(format!("{agent}-hibernate")).unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: format!("{agent}-hibernate-key"),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
            "conversation-asleep",
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 20,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    state
        .store
        .admit_deferred_agent_runtime_transition(&intent)
        .await
        .unwrap();
    // This journal stands in for an actual stop, as the issue's Agents were.
    let asleep = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: intent.requested_at_ms + 1,
        })
        .await
        .unwrap();
    (root, state, launcher, asleep, worktree)
}

/// Seeds what #653 found on a real Mac: [`hibernated_native`], whose wake was
/// requested. Returns the woken transition in place of the dormant one.
async fn requested_native_wake(
    agent: &str,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    AgentRuntimeTransitionRecordV1,
    PathBuf,
) {
    let (root, state, launcher, asleep, worktree) = hibernated_native(agent, "codex").await;
    let woken = wake(&state, &asleep).await;
    (root, state, launcher, woken, worktree)
}

/// Requests the wake of a dormant transition.
async fn wake(
    state: &ServiceState,
    asleep: &AgentRuntimeTransitionRecordV1,
) -> AgentRuntimeTransitionRecordV1 {
    let agent = &asleep.intent.source.agent_id;
    let dure_app::AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken) = state
        .store
        .authorize_agent_runtime_transition_wake(&dure_app::AgentRuntimeTransitionWakeRequestV1 {
            schema_version: 1,
            operation_id: asleep.intent.operation_id.clone(),
            expected_journal_revision: asleep.journal_revision,
            wake_operation_id: OperationIdV1::new(format!("{agent}-wake")).unwrap(),
            woken_at_ms: asleep.updated_at_ms + 1,
        })
        .await
        .unwrap()
    else {
        panic!("a first wake is authorized")
    };
    assert_eq!(woken.state, AgentRuntimeTransitionStateV1::SourceStopped);
    assert_eq!(woken.journal_revision, 3, "as recorded in #653");
    woken
}

/// Claude resumes a conversation only in the folder it started in, so a wake
/// starts there and not at the root of the Agent's workspace (#2062).
#[tokio::test]
async fn a_woken_claude_agent_goes_on_in_the_subfolder_its_conversation_started_in() {
    use super::conversation_resume_tests::{claude_providers, record_claude_conversation};
    let (root, _destination, mut state, launcher) = super::project_move_tests::setup_provider_mode(
        vec![LaunchOutcome::Succeed],
        "claude",
        AgentInteractionProfileV1::NativeCli,
    )
    .await;
    state.agent_providers = claude_providers(root.path());
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let source = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let (_, workspace) = agent_runtime_transition_apply::runtime_workspace(&state, &source)
        .await
        .unwrap();
    let started = workspace.canonicalize().unwrap().join("packages/app");
    fs::create_dir_all(&started).unwrap();
    let conversation = authority.binding.provider_conversation_id.clone().unwrap();
    let projects = root.path().join(".claude/projects");
    fs::remove_dir_all(projects.join("original-project")).unwrap();
    record_claude_conversation(&projects, &conversation, &started);
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new("subfolder-hibernate").unwrap(),
        idempotency_key: "subfolder-hibernate-key".into(),
        target_execution_profile: source.execution_profile.clone(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(conversation)
            .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 20,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    state
        .store
        .admit_deferred_agent_runtime_transition(&intent)
        .await
        .unwrap();
    let asleep = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: intent.operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 21,
        })
        .await
        .unwrap();
    let woken = wake(&state, &asleep).await;
    // This launcher starts no Host, so only the launch it was asked for counts.
    let driven = agent_runtime_transition_apply::drive_locked(&state, woken, None).await;
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1, "{driven:?}");
    assert_eq!(Path::new(&launches[0].working_directory), started);
}

async fn is_recovery_candidate(state: &ServiceState, agent_id: &AgentIdV1) -> bool {
    state
        .store
        .agent_runtime_incomplete_recovery_candidates()
        .await
        .unwrap()
        .contains(agent_id)
}

/// #653: the worktree was removed while the Agent slept, and the project
/// checkout is still there. One start attempt records the typed failure, so
/// the Agent shows its repair path and recovery stops retrying it.
#[tokio::test]
async fn a_woken_native_agent_whose_worktree_was_removed_needs_repair() {
    let (_root, state, launcher, woken, worktree) =
        requested_native_wake("native-wake-removed-worktree").await;
    let agent_id = woken.intent.source.agent_id.clone();
    fs::remove_dir(&worktree).unwrap();
    assert!(is_recovery_candidate(&state, &agent_id).await);

    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, woken.clone(), None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired
    ));
    let needs_repair = state
        .store
        .agent_runtime_transition(&woken.intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        needs_repair.state,
        AgentRuntimeTransitionStateV1::RepairRequired
    );
    assert_eq!(
        needs_repair.target_failure,
        Some(AgentRuntimeTargetFailureV1 {
            kind: AgentRuntimeTargetFailureKindV1::TargetInvalid,
            provider_code: "agent_runtime_workspace_unavailable".into(),
            check: None,
        })
    );
    assert!(launcher.requests().is_empty(), "nothing was launched");
    assert!(!is_recovery_candidate(&state, &agent_id).await);
}

/// A folder that may come back keeps the wake retrying: when the project
/// checkout is gone too, as on an unmounted volume, nothing proves the
/// worktree was removed.
#[tokio::test]
async fn a_woken_native_agent_retries_while_its_project_checkout_is_out_of_reach() {
    let (_root, state, launcher, woken, worktree) =
        requested_native_wake("native-wake-unmounted-project").await;
    let agent_id = woken.intent.source.agent_id.clone();
    let checkout = worktree.parent().unwrap().parent().unwrap();
    fs::remove_dir_all(checkout).unwrap();

    let refused = agent_runtime_transition_apply::drive_locked(&state, woken.clone(), None)
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        format!(
            "agent_runtime_workspace_unavailable: the Agent's folder {} no longer exists",
            worktree.display()
        )
    );
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&woken.intent.operation_id)
            .await
            .unwrap(),
        Some(woken),
        "the journal waits for the folder"
    );
    assert!(launcher.requests().is_empty());
    assert!(is_recovery_candidate(&state, &agent_id).await);
}
