use super::*;

mod backoff_tests;
mod panic_tests;

// Keep virtual time still while the real SQLite executor completes a query.
// A wall-clock deadline bounds a broken fixture without auto-advancing retry timers.
async fn wait_for_attempt(predicate: impl Fn() -> bool) -> Result<(), &'static str> {
    let deadline = std::time::Instant::now() + HANG_DEADLINE;
    while !predicate() {
        if std::time::Instant::now() >= deadline {
            return Err("recovery did not reach the expected observation");
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

/// Yield with virtual time held still for a wall-clock window, so the real
/// SQLite reads an attempt or a wake starts can finish without firing any
/// retry timer. An attempt is counted only after those reads.
async fn settle_without_advancing_time(window_ms: u64) {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(window_ms);
    while std::time::Instant::now() < until {
        tokio::task::yield_now().await;
    }
}

struct LostWakeBarrierRuntime {
    startup_agent_id: AgentIdV1,
    wake_scan_agent_id: AgentIdV1,
    startup_attach_entered: Arc<tokio::sync::Barrier>,
    startup_attach_release: Arc<tokio::sync::Barrier>,
    wake_scan_stop_entered: Arc<tokio::sync::Barrier>,
    wake_scan_stop_release: Arc<tokio::sync::Barrier>,
    skipped_agent_stop_entered: Arc<tokio::sync::Barrier>,
    attach_count: Arc<AtomicUsize>,
    startup_stop_count: Arc<AtomicUsize>,
    wake_scan_stop_count: Arc<AtomicUsize>,
}

struct TransientAttachRuntime {
    attach_count: Arc<AtomicUsize>,
}

impl structured_provider_runtime::StructuredProviderRuntime for TransientAttachRuntime {
    fn new_session_availability(
        &self,
    ) -> Result<(), structured_provider_runtime::StructuredProviderRuntimeErrorV1> {
        Err(CountingStructuredRuntime::unavailable())
    }

    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        let attempt = self.attach_count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if attempt == 0 {
                Err(CountingStructuredRuntime::unavailable())
            } else {
                Ok(binding.clone())
            }
        })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Ok(crate::structured_provider_runtime::StructuredStop::fixture()) })
    }
}

impl structured_provider_runtime::StructuredProviderRuntime for LostWakeBarrierRuntime {
    fn new_session_availability(
        &self,
    ) -> Result<(), structured_provider_runtime::StructuredProviderRuntimeErrorV1> {
        Err(CountingStructuredRuntime::unavailable())
    }

    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        let is_startup_agent = selection.agent_id == self.startup_agent_id;
        let entered = Arc::clone(&self.startup_attach_entered);
        let release = Arc::clone(&self.startup_attach_release);
        let attach_count = Arc::clone(&self.attach_count);
        let binding = binding.clone();
        Box::pin(async move {
            attach_count.fetch_add(1, Ordering::SeqCst);
            if is_startup_agent {
                entered.wait().await;
                release.wait().await;
            }
            Ok(binding)
        })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        let is_startup_agent = binding.agent_id == self.startup_agent_id;
        let is_wake_scan_agent = binding.agent_id == self.wake_scan_agent_id;
        let startup_entered = Arc::clone(&self.skipped_agent_stop_entered);
        let wake_scan_entered = Arc::clone(&self.wake_scan_stop_entered);
        let wake_scan_release = Arc::clone(&self.wake_scan_stop_release);
        let startup_stop_count = Arc::clone(&self.startup_stop_count);
        let wake_scan_stop_count = Arc::clone(&self.wake_scan_stop_count);
        Box::pin(async move {
            if is_startup_agent {
                startup_stop_count.fetch_add(1, Ordering::SeqCst);
                startup_entered.wait().await;
            } else if is_wake_scan_agent {
                wake_scan_stop_count.fetch_add(1, Ordering::SeqCst);
                wake_scan_entered.wait().await;
                wake_scan_release.wait().await;
            }
            Ok(crate::structured_provider_runtime::StructuredStop::fixture())
        })
    }
}

async fn initialize_recovery_runtime(
    state: &ServiceState,
    agent_id: AgentIdV1,
    provider_id: ProviderIdV1,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: format!("Recovery {}", agent_id.as_str()),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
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
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new(format!(
            "interaction-{}",
            agent_id.as_str()
        ))
        .unwrap(),
        agent_id,
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some(format!("conversation-{}", selection.agent_id.as_str())),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: format!("runtime-{}", selection.agent_id.as_str()),
            provider_epoch: format!("provider-{}", selection.agent_id.as_str()),
        },
        timeline_epoch: AgentTimelineEpochV1::new(format!(
            "timeline-{}",
            selection.agent_id.as_str()
        ))
        .unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    };
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    (selection, binding)
}

async fn admit_recovery_close(
    state: &ServiceState,
    source: AgentRuntimeSelectionV1,
    binding: AgentInteractionBindingV1,
) -> OperationIdV1 {
    let operation_id = OperationIdV1::new(format!("close-{}", source.agent_id.as_str())).unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: format!("close-{}-key", source.agent_id.as_str()),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            stopped_transition: None,
            requested_at_ms: 20,
        })
        .await
        .unwrap();
    operation_id
}

#[tokio::test]
async fn completed_worker_rescans_durable_work_skipped_while_agent_was_active() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
    let startup_agent_id = AgentIdV1::new("recovery-startup-agent").unwrap();
    let wake_scan_agent_id = AgentIdV1::new("recovery-wake-agent").unwrap();
    let (startup_selection, startup_binding) =
        initialize_recovery_runtime(&state, startup_agent_id.clone(), provider_id.clone()).await;

    let startup_attach_entered = Arc::new(tokio::sync::Barrier::new(2));
    let startup_attach_release = Arc::new(tokio::sync::Barrier::new(2));
    let wake_scan_stop_entered = Arc::new(tokio::sync::Barrier::new(2));
    let wake_scan_stop_release = Arc::new(tokio::sync::Barrier::new(2));
    let skipped_agent_stop_entered = Arc::new(tokio::sync::Barrier::new(2));
    let attach_count = Arc::new(AtomicUsize::new(0));
    let startup_stop_count = Arc::new(AtomicUsize::new(0));
    let wake_scan_stop_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id.clone(),
            Arc::new(LostWakeBarrierRuntime {
                startup_agent_id: startup_agent_id.clone(),
                wake_scan_agent_id: wake_scan_agent_id.clone(),
                startup_attach_entered: Arc::clone(&startup_attach_entered),
                startup_attach_release: Arc::clone(&startup_attach_release),
                wake_scan_stop_entered: Arc::clone(&wake_scan_stop_entered),
                wake_scan_stop_release: Arc::clone(&wake_scan_stop_release),
                skipped_agent_stop_entered: Arc::clone(&skipped_agent_stop_entered),
                attach_count: Arc::clone(&attach_count),
                startup_stop_count: Arc::clone(&startup_stop_count),
                wake_scan_stop_count: Arc::clone(&wake_scan_stop_count),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));

    tokio::time::timeout(HANG_DEADLINE, startup_attach_entered.wait())
        .await
        .expect("startup recovery worker must be active");

    let (wake_selection, wake_binding) =
        initialize_recovery_runtime(&state, wake_scan_agent_id, provider_id).await;
    let startup_close_id = admit_recovery_close(&state, startup_selection, startup_binding).await;
    let wake_close_id = admit_recovery_close(&state, wake_selection, wake_binding).await;
    state.agent_runtime_recovery_wake.notify_one();

    // The second Agent blocks inside its close effect, proving that the wake
    // scan ran while the startup Agent was still active and skipped it.
    tokio::time::timeout(HANG_DEADLINE, wake_scan_stop_entered.wait())
        .await
        .expect("the wake scan must run while the startup Agent remains active");
    startup_attach_release.wait().await;

    // No notification follows the startup worker's completion. Its durable
    // close can converge only if completion itself performs the rescan.
    tokio::time::timeout(HANG_DEADLINE, skipped_agent_stop_entered.wait())
        .await
        .expect("worker completion must rescan and recover the previously skipped Agent");
    wake_scan_stop_release.wait().await;

    eventually(async || {
        let startup = state
            .store
            .agent_runtime_close(&startup_close_id)
            .await
            .unwrap()
            .unwrap();
        let wake = state
            .store
            .agent_runtime_close(&wake_close_id)
            .await
            .unwrap()
            .unwrap();
        startup.state == AgentRuntimeCloseStateV1::Stopped
            && wake.state == AgentRuntimeCloseStateV1::Stopped
    })
    .await
    .expect("both durable closes must converge");
    assert_eq!(attach_count.load(Ordering::SeqCst), 1);
    assert_eq!(startup_stop_count.load(Ordering::SeqCst), 1);
    assert_eq!(wake_scan_stop_count.load(Ordering::SeqCst), 1);

    recovery.abort();
    let _ = recovery.await;
}

#[tokio::test]
async fn durable_provider_failure_quiesces_recovery_after_one_attempt() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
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
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-stable").unwrap(),
        agent_id,
        provider_id: provider_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-stable".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-stable".into(),
            provider_epoch: "provider-stable".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-stable").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    };
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::clone(&attach_count),
                attach_error: Some(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                ),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));

    eventually(async || attach_count.load(Ordering::SeqCst) > 0)
        .await
        .expect("startup recovery must observe the durable provider failure");
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        1,
        "a durable provider failure must not create effects on coordinator backoff ticks"
    );
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(attach_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        state
            .store
            .agent_interaction(&binding.interaction_session_id)
            .await
            .unwrap(),
        Some(binding.clone()),
    );

    recovery.abort();
    let _ = recovery.await;

    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    eventually(async || attach_count.load(Ordering::SeqCst) >= 2)
        .await
        .expect("a restarted coordinator must reread the durable provider failure once");
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        2,
        "a coordinator restart may reread, but must not retry, a durable provider failure"
    );
    assert_eq!(
        state
            .store
            .agent_interaction(&binding.interaction_session_id)
            .await
            .unwrap(),
        Some(binding),
    );

    recovery.abort();
    let _ = recovery.await;
}

async fn assert_credential_authority_failure_parks(
    error_kind: structured_provider_runtime::StructuredProviderRuntimeErrorKindV1,
    case: &str,
) {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new(format!("credential-recovery-{case}")).unwrap();
    let provider_id = ProviderIdV1::new(format!("provider.{case}")).unwrap();
    let (_, binding) = initialize_recovery_runtime(&state, agent_id, provider_id.clone()).await;
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::clone(&attach_count),
                attach_error: Some(error_kind),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));

    eventually(async || attach_count.load(Ordering::SeqCst) > 0)
        .await
        .expect("startup recovery must observe the credential authority failure");

    tokio::time::sleep(std::time::Duration::from_millis(220)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        1,
        "credential authority failure {case} must park without timer retries"
    );

    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        1,
        "an unrelated recovery wake must not retry parked credential authority {case}"
    );
    assert_eq!(
        state
            .store
            .agent_interaction(&binding.interaction_session_id)
            .await
            .unwrap(),
        Some(binding),
        "parking must preserve the exact structured binding"
    );

    recovery.abort();
    let _ = recovery.await;
}

#[tokio::test]
async fn credential_authority_failures_do_not_poll_or_follow_unrelated_wakes() {
    for (error_kind, case) in [
        (
            structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
            "local-unavailable",
        ),
        (
            structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialStale,
            "ssh-stale",
        ),
    ] {
        assert_credential_authority_failure_parks(error_kind, case).await;
    }
}

#[tokio::test]
async fn transient_runtime_unavailability_still_retries_and_converges() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("transient-runtime-recovery").unwrap();
    let provider_id = ProviderIdV1::new("provider.transient").unwrap();
    initialize_recovery_runtime(&state, agent_id, provider_id.clone()).await;
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(TransientAttachRuntime {
                attach_count: Arc::clone(&attach_count),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::new(state)));

    eventually(async || attach_count.load(Ordering::SeqCst) >= 2)
        .await
        .expect("transient runtime unavailability must retain automatic recovery");
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        2,
        "a successful retry must converge instead of becoming a recurring candidate"
    );

    recovery.abort();
    let _ = recovery.await;
}

/// A staged backend attaches a running Chat runtime only once the backend it
/// replaces can no longer commit (#2467): while that backend's replacement
/// intent remains, the new one has no mutation authority and its recovery
/// leaves the runtime alone, however free the runtime is to accept it. The
/// replaced backend can therefore store what it received before it ends.
#[tokio::test]
async fn a_staged_backend_attaches_a_chat_runtime_only_once_its_source_is_gone() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let source = "local-v1-22222222222222222222222222222222";
    let root = state.canonical_descriptor_path.parent().unwrap();
    let source_runs = generation_lock::acquire(root, source).unwrap();
    state.descriptor.activation_source_generation = Some(source.into());
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    assert!(!state.is_mutation_authority());
    let agent_id = AgentIdV1::new("staged-recovery").unwrap();
    let provider_id = ProviderIdV1::new("provider.staged").unwrap();
    initialize_recovery_runtime(&state, agent_id, provider_id.clone()).await;
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(TransientAttachRuntime {
                attach_count: Arc::clone(&attach_count),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::new(state)));

    // Several rescans pass while the replaced backend may still commit.
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        0,
        "a staged backend must not attach while the one it replaced runs"
    );

    drop(source_runs);
    eventually(async || attach_count.load(Ordering::SeqCst) >= 1)
        .await
        .expect("once the replaced backend is gone, recovery attaches the runtime");

    recovery.abort();
    let _ = recovery.await;
}

/// Red-first contract for the interval rescan: a transition admitted after
/// the startup scan, whose wake never arrives (or whose first drive fails),
/// must still converge. Before the rescan existed the loop parked on
/// `notified()` forever and an 'admitted' switch had no API able to move it.
#[tokio::test]
async fn interval_rescan_converges_an_admitted_transition_without_a_wake() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let stop_count = Arc::new(AtomicUsize::new(0));
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(RepairableReplacementRuntime {
                store: Arc::clone(&state.store),
                stop_count: Arc::clone(&stop_count),
                open_count: Arc::clone(&open_count),
                first_failure_kind:
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                second_failure_kind: None,
                succeed_on_retry: true,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    // Let the startup scan finish over an empty store, so the transition
    // below is visible only to a later rescan - never to startup.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (_agent_id, _provider_id, operation_id) =
        admit_structured_credential_transition(&state).await;

    // Deliberately no agent_runtime_recovery_wake notification.
    eventually(async || {
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::Committed)
    })
    .await
    .expect("the interval rescan must drive an admitted transition to commit without a wake");
    assert!(open_count.load(Ordering::SeqCst) >= 1);
    recovery.abort();
    let _ = recovery.await;
}

async fn seed_native_target_started_with_dispatches(
    store: &SqliteDomainStore,
    agent_name: &str,
    operation_name: &str,
    target_dispatch_created_at_ms: Option<i64>,
) -> (
    AgentIdV1,
    OperationIdV1,
    AgentCheckpointBindingAuthorityV1,
    WorkflowSessionGenerationV1,
) {
    let workspace_id = WorkspaceIdV1::new("workspace-1").unwrap();
    let agent_id = AgentIdV1::new(agent_name).unwrap();
    let provider_id = ProviderIdV1::new("provider.claude").unwrap();
    let runtime_kind_id = RuntimeKindIdV1::new("hmux.native").unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: workspace_id.clone(),
            provider_id: provider_id.clone(),
            display_name: agent_name.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let source_session = WorkflowSessionGenerationV1 {
        session_id: format!("managed_rehost_src_{agent_name}"),
        workspace_id: workspace_id.as_str().into(),
        provider_id: provider_id.clone(),
        runner_principal: "principal-1".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "channel-1".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
    };
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id,
            session_id: source_session.session_id.clone(),
            provider_conversation_id: Some(format!("conv-{agent_name}")),
            credential_reference_id: None,
            binding_generation: 1,
            bound_at_ms: 10,
        },
        runtime_workspace_id: workspace_id.as_str().into(),
        runner_principal: source_session.runner_principal.clone(),
        runner_instance: source_session.runner_instance.clone(),
        channel_epoch: source_session.channel_epoch.clone(),
        host_instance_id: source_session.host_instance_id.clone(),
        terminal_epoch: source_session.terminal_epoch.clone(),
        updated_at_ms: 10,
    };
    store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();

    let insert_dispatch = |suffix: String,
                           binding_generation: i64,
                           session: WorkflowSessionGenerationV1,
                           created_at_ms: i64| {
        let path = store.database_path().to_path_buf();
        let agent = agent_id.as_str().to_owned();
        async move {
            let pool = sqlx::SqlitePool::connect_with(
                sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
            )
            .await
            .unwrap();
            let run_id = format!("run-{suffix}");
            let task_id = format!("task-{suffix}");
            let dispatch_id = format!("dispatch-{suffix}");
            sqlx::query(
                "INSERT INTO workflow_runs (run_id, contribution_id, coordinator_agent_id, coordinator_session_id, coordinator_binding_generation, created_at_ms) \
                 VALUES (?1, 'contrib-1', ?2, ?3, ?4, ?5)",
            )
            .bind(&run_id)
            .bind(&agent)
            .bind(&session.session_id)
            .bind(binding_generation)
            .bind(created_at_ms)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_tasks (task_id, run_id, schema_version, summary, instructions, state, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 1, 'summary', 'instructions', 'dispatched', ?3, ?3)",
            )
            .bind(&task_id)
            .bind(&run_id)
            .bind(created_at_ms)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, completion_result, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 'provider.claude', 'hmux.native', 'target-ref', 1, 'starting', NULL, ?3, ?3)",
            )
            .bind(&dispatch_id)
            .bind(&task_id)
            .bind(created_at_ms)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_dispatch_launches (dispatch_id, launch_idempotency_key, delivery_mode, state, session_id, workspace_id, provider_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, start_error_code, prompt_delivery_idempotency_key, prompt_delivery_state, prompt_delivery_evidence_json, prompt_delivery_error_code, updated_at_ms) \
                 VALUES (?1, ?2, 'durable_inbox', 'active', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, NULL, NULL, NULL, ?11)",
            )
            .bind(&dispatch_id)
            .bind(format!("run:{dispatch_id}"))
            .bind(&session.session_id)
            .bind(&session.workspace_id)
            .bind(session.provider_id.as_str())
            .bind(&session.runner_principal)
            .bind(&session.runner_instance)
            .bind(&session.channel_epoch)
            .bind(&session.host_instance_id)
            .bind(&session.terminal_epoch)
            .bind(created_at_ms)
            .execute(&pool)
            .await
            .unwrap();
            pool.close().await;
        }
    };

    insert_dispatch(format!("{agent_name}-src"), 1, source_session, 50).await;

    let operation_id = OperationIdV1::new(operation_name).unwrap();
    let identity = dure_app::agent_runtime_native_launch_identity_v1(&operation_id);
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        operation_id: operation_id.clone(),
        idempotency_key: format!("key-{operation_name}"),
        source: selection,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: source_authority.clone(),
        },
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        target_provider_id: None,
        target_execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-b".into(),
            credential_generation: Some("gen-b".into()),
        },
        target_launch_selection: None,
        provider_conversation_ref: AgentProviderConversationPlanV1::resume(format!(
            "conv-{agent_name}"
        ))
        .unwrap(),
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        workspace_move: None,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        requested_at_ms: 100,
    };
    store.admit_agent_runtime_transition(&intent).await.unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 150,
        })
        .await
        .unwrap();

    let target_session = WorkflowSessionGenerationV1 {
        session_id: identity.session_id.clone(),
        workspace_id: workspace_id.as_str().into(),
        provider_id,
        runner_principal: "principal-1".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "channel-1".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
    };
    let target_authority = AgentCheckpointBindingAuthorityV1 {
        binding: SessionBindingRecordV1 {
            session_id: target_session.session_id.clone(),
            credential_reference_id: Some("account-b".into()),
            binding_generation: 2,
            bound_at_ms: 200,
            ..source_authority.binding.clone()
        },
        updated_at_ms: 200,
        ..source_authority
    };
    store
        .upsert_agent_checkpoint_binding_authority(&target_authority)
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 2,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target_authority.clone(),
                }),
                launch_idempotency_key: Some(identity.launch_idempotency_key),
                workspace: None,
            },
            advanced_at_ms: 200,
        })
        .await
        .unwrap();

    if let Some(created_at_ms) = target_dispatch_created_at_ms {
        insert_dispatch(
            format!("{agent_name}-dst"),
            2,
            target_session.clone(),
            created_at_ms,
        )
        .await;
    }

    (agent_id, operation_id, target_authority, target_session)
}

/// An uncommittable `target_started` transition advances to `repair_required`
/// with a named reason and never stops its running target (#3243).
#[tokio::test]
async fn uncommittable_target_started_advances_to_repair_required_without_stopping_target() {
    let (_root, state, launcher, _) = fixture(Vec::new()).await;
    let (_agent_id, operation_id, target_authority, _target_session) =
        seed_native_target_started_with_dispatches(
            &state.store,
            "uncommit-3243",
            "op-uncommit-3243",
            Some(150),
        )
        .await;
    let stuck = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stuck.state, AgentRuntimeTransitionStateV1::TargetStarted);

    let outcome = agent_runtime_transition_apply::drive_locked(&state, stuck)
        .await
        .expect("deterministic commit refusal advances to repair_required");
    assert!(matches!(
        outcome,
        agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired
    ));
    let repaired = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        repaired.state,
        AgentRuntimeTransitionStateV1::RepairRequired
    );
    let failure = repaired.target_failure.expect("named failure reason");
    assert_eq!(
        failure.kind,
        dure_app::AgentRuntimeTargetFailureKindV1::TargetInvalid
    );
    assert_eq!(failure.provider_code, "agent_runtime_transition_conflict");
    assert_eq!(
        repaired.replacement_authority.unwrap().0,
        AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: target_authority,
        }
    );
    // Running target was never stopped or relaunched.
    assert!(launcher.requests().is_empty());
}

/// Recovery re-drives a `target_started` transition on its bounded rescan
/// timer without any explicit wake or backend restart (#3243).
#[tokio::test]
async fn recovery_interval_rescan_commits_target_started_without_a_wake() {
    let (_root, mut state, _launcher, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (_agent_id, operation_id, _target_authority, _target_session) =
        seed_native_target_started_with_dispatches(
            &state.store,
            "timer-3243",
            "op-timer-3243",
            Some(231),
        )
        .await;

    // Deliberately no agent_runtime_recovery_wake notification.
    eventually(async || {
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::Committed)
    })
    .await
    .expect("bounded timer rescan must drive target_started to commit without a wake");
    recovery.abort();
    let _ = recovery.await;
}

/// A move left stuck at `target_started` after the target registered its own
/// fresh empty dispatch commits on the next backend start (#3243).
#[tokio::test]
async fn stuck_target_started_with_fresh_target_dispatch_commits_on_next_backend_start() {
    let (_root, state, _launcher, _) = fixture(Vec::new()).await;
    let (_agent_id, operation_id, _target_authority, target_session) =
        seed_native_target_started_with_dispatches(
            &state.store,
            "restart-3243",
            "op-restart-3243",
            Some(231),
        )
        .await;
    let db_path = state.store.database_path().to_path_buf();
    let (mut reopened, _reopened_launcher) = reopen_fixture_service_state(&state, &db_path).await;
    drop(state);
    make_fixture_mutation_authority(&mut reopened);
    let reopened = Arc::new(reopened);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&reopened)));
    eventually(async || {
        reopened
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::Committed)
    })
    .await
    .expect("startup recovery must fold the fresh target dispatch and commit");

    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(reopened.store.database_path()),
    )
    .await
    .unwrap();
    let rebound_session: String = sqlx::query_scalar(
        "SELECT session_id FROM workflow_dispatch_launches WHERE dispatch_id = 'dispatch-restart-3243-src'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rebound_session, target_session.session_id);
    pool.close().await;
    recovery.abort();
    let _ = recovery.await;
}
