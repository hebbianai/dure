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
        stop_processes: Vec::new(),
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
        stop_processes: Vec::new(),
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
        stop_processes: Vec::new(),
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
        stop_processes: Vec::new(),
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
    provider: &'static str,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    AgentRuntimeTransitionRecordV1,
    PathBuf,
) {
    let (root, state, launcher, source, worktree) = native_before_sleep(agent, provider).await;
    let agent_id = source.agent_id.clone();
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
    (root, state, launcher, woken, worktree)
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

async fn native_before_sleep(
    agent: &str,
    provider: &'static str,
) -> (
    TempDir,
    ServiceState,
    FakeLauncher,
    AgentRuntimeSelectionV1,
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
            source_provider_id: provider,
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
    (root, state, launcher, source, worktree)
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_refuses_a_terminal_switch_and_recovery_before_stopping_the_source() {
    let (root, mut state, launcher, source, _) =
        native_before_sleep("agy-move", "antigravity").await;
    make_fixture_mutation_authority(&mut state);
    let work = agy_login(&state, root.path(), "work", false).await;
    let agent = &source.agent_id;
    let body =
        || crate::agent_recovery::switch_body(agent, source.interaction_profile, 1, work.clone());
    let switch = agent_runtime_transition_apply::apply(&state, "switch", body())
        .await
        .unwrap_err();
    assert_eq!(switch.code, "antigravity_first_setup_open", "{switch:?}");
    assert!(
        switch.message.starts_with(
            "Nothing changed. Antigravity's first setup is still open for this account."
        ),
        "{switch:?}"
    );
    let _guard = state.agent_operations.acquire(agent).await;
    let recovery =
        agent_runtime_transition_apply::apply_recovery_locked(&state, "recover", body(), false)
            .await
            .unwrap_err();
    assert_eq!(recovery.code, switch.code);
    assert!(recovery.message.starts_with("Nothing changed."));
    assert!(launcher.requests().is_empty());
    assert_eq!(
        state.store.agent_runtime_selection(agent).await.unwrap(),
        Some(source.clone())
    );
}

#[tokio::test]
async fn first_setup_keeps_a_terminal_asleep_on_a_message_and_a_wake() {
    use agent_runtime_transition_apply::deferred::{WakeBodyV1, wake, wake_for_kept_message};
    let (_root, mut state, launcher, before, _) =
        hibernated_native("agy-rest", "antigravity").await;
    make_fixture_mutation_authority(&mut state);
    let agent = &before.intent.source.agent_id;
    let operation = &before.intent.operation_id;
    let kept = wake_for_kept_message(&state, agent, dure_app::AgentStartCauseV1::Schedule)
        .await
        .unwrap_err();
    assert_eq!(kept.code, "antigravity_first_setup_open");
    assert!(kept.message.starts_with("Nothing changed."), "{kept:?}");
    let refusal = wake(
        &state,
        "wake",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            operation_id: operation.clone(),
            expected_journal_revision: before.journal_revision,
            expected_provider_conversation_ref: None,
            message: None,
        },
    )
    .await
    .expect_err("wake must refuse setup");
    assert_eq!(refusal.code, kept.code);
    assert_eq!(
        state
            .store
            .agent_runtime_transition(operation)
            .await
            .unwrap()
            .unwrap(),
        before
    );
    assert!(launcher.requests().is_empty());
}

async fn agy_login(
    state: &ServiceState,
    home: &Path,
    login: &str,
    finished: bool,
) -> AgentExecutionProfileV1 {
    let profile = dure_provider_profile::create_account_profile_directory_at_app_root(
        "antigravity",
        home,
        home,
        login,
    )
    .unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "antigravity".into(),
                reference_id: format!("acc-{login}"),
                profile_directory_name: profile.file_name().unwrap().to_str().unwrap().into(),
            },
        )
        .await
        .unwrap();

    if finished {
        let [_, folder] = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.login_directories(&profile);
        let cache = folder.join("cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(
            cache.join("onboarding.json"),
            r#"{"onboardingComplete":true}"#,
        )
        .unwrap();
    }
    AgentExecutionProfileV1::CredentialReference {
        reference_id: registered.reference_id,
        credential_generation: Some(registered.credential_generation),
    }
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_terminal_replay_refuses_before_stop_and_allows_repair_after_stop() {
    replay_first_setup_move(AgentInteractionProfileV1::NativeCli, true).await;
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_chat_to_terminal_replay_can_be_repaired_after_stop() {
    replay_first_setup_move(AgentInteractionProfileV1::StructuredProtocol, true).await;
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_refused_terminal_replacement_leaves_the_repair_available() {
    replay_first_setup_move(AgentInteractionProfileV1::NativeCli, false).await;
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "only Codex and Claude can have several accounts yet (#1954)"
)]
async fn first_setup_refused_chat_to_terminal_replacement_leaves_the_repair_available() {
    replay_first_setup_move(AgentInteractionProfileV1::StructuredProtocol, false).await;
}

async fn replay_first_setup_move(mode: AgentInteractionProfileV1, replay: bool) {
    use agent_runtime_transition_apply::{TransitionDriveOutcome, apply, drive_locked};
    let (root, mut state, launcher, source, source_authority, conversation) =
        if mode == AgentInteractionProfileV1::StructuredProtocol {
            let (root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
            let agent_id = AgentIdV1::new("agy-chat").unwrap();
            let provider_id = ProviderIdV1::new("antigravity").unwrap();
            state
                .store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent_id.clone(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: provider_id.clone(),
                    display_name: "Chat".into(),
                    created_at_ms: 2,
                    updated_at_ms: 2,
                })
                .await
                .unwrap();
            let (source, binding) =
                initialize_structured_source_for_provider(&state, agent_id, provider_id).await;
            (
                root,
                state,
                launcher,
                source,
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
                "conversation-retained",
            )
        } else {
            let (root, state, launcher, source, _) =
                native_before_sleep("agy-terminal", "antigravity").await;
            let authority = state
                .store
                .agent_checkpoint_binding_authority(&source.agent_id)
                .await
                .unwrap()
                .unwrap();
            (
                root,
                state,
                launcher,
                source,
                AgentRuntimeBindingAuthorityV1::NativeCli { authority },
                "conversation-asleep",
            )
        };
    make_fixture_mutation_authority(&mut state);
    state.agent_providers = Arc::new(provider_extension::test_launcher_provider_registry(
        "antigravity",
        root.path().join("codex-fixture").to_str().unwrap(),
    ));
    let open = agy_login(&state, root.path(), "open", false).await;
    let ready = agy_login(&state, root.path(), "ready", true).await;
    let [_, default_login] =
        dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.login_directories(root.path());
    fs::write(
        default_login.join(format!("conversations/{conversation}.db")),
        "fixture",
    )
    .unwrap();
    let (successor, _) = dure_app::agent_runtime_transition_identity("try-ready").unwrap();
    project_move_tests::write_restart_inspection_for(
        &mut state,
        "antigravity",
        json!({}),
        false,
        Some(&successor),
        conversation,
    );
    let agent = source.agent_id.clone();
    let operation_id = OperationIdV1::new("agy-first-move").unwrap();
    let native = AgentInteractionProfileV1::NativeCli;
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "agy-first-move-key".into(),
            source,
            source_authority,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                conversation,
            )
            .unwrap(),
            target_interaction_profile: native,
            target_execution_profile: if replay { open.clone() } else { ready.clone() },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let journal = async || {
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .unwrap()
    };
    let advance = async |expected_journal_revision, advance| {
        state
            .store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: operation_id.clone(),
                expected_journal_revision,
                advance,
                advanced_at_ms: 30 + expected_journal_revision,
            })
            .await
            .unwrap()
    };
    if replay {
        let admitted = journal().await;
        assert_eq!(
            drive_locked(&state, admitted.clone(), None)
                .await
                .unwrap_err(),
            "antigravity_first_setup_open"
        );
        assert_eq!(journal().await, admitted);
    }
    let stopped = advance(1, AgentRuntimeTransitionAdvanceV1::SourceStopped).await;
    let body = |profile| crate::agent_recovery::switch_body(&agent, native, 1, profile);
    if replay {
        assert!(matches!(
            drive_locked(&state, stopped, None).await.unwrap(),
            TransitionDriveOutcome::RepairRequired
        ));
        let parked = journal().await;
        assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
        assert_eq!(
            parked.target_failure.unwrap().provider_code,
            "antigravity_first_setup_open"
        );
    } else {
        let parked = advance(
            2,
            AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                    "fixture_credential_unavailable",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
        )
        .await;
        let error = apply(&state, "try-open", body(open)).await.unwrap_err();
        assert_eq!(error.code, "antigravity_first_setup_open", "{error:?}");
        assert!(error.message.starts_with("Nothing changed."));
        assert_eq!(journal().await, parked);
    }
    assert!(launcher.requests().is_empty());
    apply(&state, "try-ready", body(ready.clone()))
        .await
        .unwrap();
    assert_eq!(journal().await.superseded_by_operation_id, Some(successor));
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        ready
    );
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn shutdown_allows_native_hibernation_but_refuses_wake() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, WakeBodyV1, hibernate, wake};
    let (_root, mut state, launcher, source, _) =
        native_before_sleep("closed-terminal", "codebuff").await;
    make_fixture_mutation_authority(&mut state);
    // Removing the dormant agent closes its already stopped Hmux create chain.
    use hmux_runtime_contract::{
        MANAGED_CREATE_CHAIN_STOP_BROKER_SUBCOMMAND_V2, ManagedCreateChainStopBrokerResponseV2,
        ManagedCreateChainStopReceiptV2, ManagedCreateReconcileRequest,
    };
    let root = ManagedCreateReconcileRequest::new(
        "coordinator-create",
        "coordinator-session",
        "coordinator-workspace",
    )
    .unwrap();
    let closed = ManagedCreateChainStopReceiptV2::closed(vec![root]).unwrap();
    let answer = serde_json::to_vec(&ManagedCreateChainStopBrokerResponseV2::Completed(
        Box::new(closed),
    ))
    .unwrap();
    let mut frame = (answer.len() as u32).to_be_bytes().to_vec();
    frame.extend(answer);
    let runtime = &state.hmux_identity.runtime_executable_path;
    fs::write(runtime.with_extension("closed"), frame).unwrap();
    write_fixture_executable(
        runtime,
        format!(
            "#!/bin/sh\n[ \"$2\" = {MANAGED_CREATE_CHAIN_STOP_BROKER_SUBCOMMAND_V2} ] || exit 0\ncat >/dev/null\nexec cat \"$0.closed\"\n"
        ),
    );
    project_move_tests::write_restart_inspection_for(
        &mut state,
        "codebuff",
        json!({}),
        false,
        None,
        "conversation-asleep",
    );
    let attempted = hibernate(
        &state,
        "sleep-closed",
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: source.agent_id.clone(),
            expected_source_revision: source.revision,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: None,
        },
    )
    .await;
    let admitted = state
        .store
        .active_agent_runtime_transition(&source.agent_id)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("hibernation was not admitted: {attempted:?}"));
    assert_eq!(
        admitted.deferred_target,
        Some(dure_app::AgentRuntimeDeferredTargetV1::Waiting)
    );
    // The inspection fixture reports a live session indefinitely. Record its
    // stop as in hibernated_native, using the actual admitted transition.
    let asleep = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: admitted.updated_at_ms + 1,
        })
        .await
        .unwrap();
    assert!(asleep.is_dormant());
    let failure = wake(
        &state,
        "wake-closed",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: source.agent_id.clone(),
            operation_id: asleep.intent.operation_id,
            expected_journal_revision: asleep.journal_revision,
            expected_provider_conversation_ref: Some("conversation-asleep".into()),
            message: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        failure.message,
        "Codebuff shut down on December 1, 2026. Choose another agent."
    );
    crate::agent_runtime_remove_apply::apply(
        &state,
        "remove-closed",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: source.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    let close = state
        .store
        .effective_agent_runtime_close(&source.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(close.state, dure_app::AgentRuntimeCloseStateV1::Stopped);
    assert!(launcher.requests().is_empty());
}

/// Resume after a plain stop: of a running Chat (the control), of a resting
/// one, and of one whose start gave up.
#[tokio::test]
async fn probe_resume_after_a_plain_stop() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let mut results = Vec::new();
    for case in ["running", "resting", "gave_up"] {
        let (_root, mut state, _, _) = fixture(Vec::new()).await;
        let agent_id = AgentIdV1::new("probe-structured-agent").unwrap();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        state
            .store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                provider_id: provider_id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                display_name: "Probe".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let (source, _) =
            initialize_structured_source_for_provider(&state, agent_id.clone(), provider_id).await;
        state.agent_providers =
            Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
        make_fixture_mutation_authority(&mut state);
        let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
        runtimes
            .register(
                source.provider_id.clone(),
                Arc::new(RepairableReplacementRuntime {
                    store: Arc::clone(&state.store),
                    stop_count: Arc::default(),
                    open_count: Arc::new(AtomicUsize::new(usize::from(case != "gave_up"))),
                    first_failure_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                    second_failure_kind: None,
                    succeed_on_retry: true,
                }),
            )
            .unwrap();
        state.structured_runtimes = Arc::new(runtimes);
        let active = async |at: &str| {
            let step = state
                .store
                .active_agent_runtime_transition(&agent_id)
                .await
                .unwrap();
            eprintln!(
                "PROBE {case} {at} active={:?} dormant={:?}",
                step.as_ref().map(|step| step.state),
                step.as_ref().map(|step| step.is_dormant())
            );
        };
        if case != "running" {
            let asleep = hibernate(
                &state,
                "probe-rest",
                HibernateBodyV1 {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    expected_source_revision: 1,
                    expected_idle: None,
                    wake_after_stop: case == "gave_up",
                    scheduled_work_holds: false,
                    stop_background_work: false,
                    stop_processes: Vec::new(),
                    ended_conversation: None,
                },
            )
            .await;
            eprintln!("PROBE {case} rest ok={} code={:?}", asleep.is_ok(), asleep.err().map(|e| e.code));
        }
        active("before_stop").await;
        let stopped = agent_runtime_close_apply::apply(
            &state,
            "probe-stop",
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: dure_app::AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                agent_id: agent_id.clone(),
            },
        )
        .await;
        eprintln!("PROBE {case} stop ok={} err={:?}", stopped.is_ok(), stopped.err());
        active("after_stop").await;
        let selection = state.store.agent_runtime_selection(&agent_id).await.unwrap().unwrap();
        let resumed = agent_runtime_transition_apply::apply(
            &state,
            "probe-resume",
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                agent_id: agent_id.clone(),
                expected_source_revision: Some(selection.revision),
                expected_operation_id: None,
                expected_journal_revision: None,
                source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
                only_if_ended: false,
                share_conversations: false,
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                target_execution_profile: Some(selection.execution_profile),
                target_launch_selection: None,
                target_provider_id: None,
            },
        )
        .await;
        active("after_resume").await;
        eprintln!("PROBE {case} resume ok={} err={:?}", resumed.is_ok(), resumed.as_ref().err());
        results.push((case, resumed.is_ok()));
    }
    assert_eq!(results, [("running", true), ("resting", true), ("gave_up", true)]);
}
