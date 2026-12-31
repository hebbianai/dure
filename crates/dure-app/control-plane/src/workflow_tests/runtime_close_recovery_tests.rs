use super::*;

#[tokio::test]
async fn source_busy_close_recovery_durably_retains_and_reopens_source() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (agent_id, provider_id, operation_id) = admit_structured_close(&state).await;
    let stop_count = Arc::new(AtomicUsize::new(0));
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count: Arc::clone(&attach_count),
                stop_error: Some(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy,
                ),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    eventually(async || {
        let close = state
            .store
            .agent_runtime_close(&operation_id)
            .await
            .unwrap()
            .unwrap();
        close.state == AgentRuntimeCloseStateV1::SourceRetained
            && attach_count.load(Ordering::SeqCst) == 1
    })
    .await
    .expect("recovery must durably retain and restore the selected source");
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        stop_count.load(Ordering::SeqCst),
        1,
        "recovery must not retry a close attempt that retained its source"
    );
    assert_eq!(
        attach_count.load(Ordering::SeqCst),
        1,
        "recovery must reattach the retained structured source exactly once"
    );
    assert!(
        state
            .store
            .effective_agent_runtime_close(&agent_id)
            .await
            .unwrap()
            .is_none(),
        "a retained close is history, not an active close tombstone"
    );
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .is_empty()
    );
    let observation = agent_runtime_transition_apply::inspect(
        &state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(observation).unwrap()["state"],
        "stable",
        "the original source must become the authoritative stable runtime again"
    );
    recovery.abort();
    let _ = recovery.await;
}

#[tokio::test]
async fn repair_required_close_is_zero_effect_and_projects_closed() {
    let (_root, mut state, launcher, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (agent_id, provider_id, parked) = park_structured_credential_transition(&state).await;
    let binding_before = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let stop_count = Arc::new(AtomicUsize::new(0));
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count: Arc::clone(&attach_count),
                stop_error: Some(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy,
                ),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let receipt = agent_runtime_close_apply::apply(
        &state,
        "close-repair-required",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    assert_eq!(stop_count.load(Ordering::SeqCst), 0);
    assert_eq!(attach_count.load(Ordering::SeqCst), 0);
    assert!(launcher.requests().is_empty());
    assert_eq!(
        state
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap(),
        Some(binding_before),
        "closing a quiescent failed transition must not rotate its dormant binding"
    );
    let close = state
        .store
        .effective_agent_runtime_close(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(close.state, AgentRuntimeCloseStateV1::Stopped);
    assert_eq!(
        close.intent.stopped_transition,
        Some(AgentRuntimeCloseStoppedTransitionV1 {
            operation_id: parked.intent.operation_id,
            journal_revision: parked.journal_revision,
        })
    );
    let observation = agent_runtime_transition_apply::inspect(
        &state,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(observation).unwrap()["state"],
        "closed"
    );
}

#[tokio::test]
async fn repair_required_close_stops_the_exact_failed_structured_target_before_projecting_closed() {
    let (_root, mut state, launcher, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (agent_id, provider_id, operation_id) =
        admit_structured_credential_transition(&state).await;
    let admitted = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } =
        &stopped.intent.source_authority
    else {
        unreachable!()
    };
    let mut failed = source.clone();
    failed.execution_profile = stopped.intent.target_execution_profile.clone();
    failed.runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: "runtime-failed-close-target".into(),
        provider_epoch: "provider-failed-close-target".into(),
    };
    failed.binding_revision += 1;
    failed.updated_at_ms = 35;
    let parked = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    "fixture_failed_target_quiescent",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                            binding: failed.clone(),
                        },
                    ))),
                },
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();
    let stop_count = Arc::new(AtomicUsize::new(0));
    let attach_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count,
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let receipt = agent_runtime_close_apply::apply(
        &state,
        "close-repair-required-failed-target",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    assert_eq!(stop_count.load(Ordering::SeqCst), 1);
    assert!(launcher.requests().is_empty());
    assert_eq!(
        state
            .store
            .effective_agent_runtime_close(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeCloseStateV1::Stopped,
    );
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
}

#[tokio::test]
async fn admitted_repair_required_close_recovers_after_db_and_service_restart() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (agent_id, _, parked) = park_structured_credential_transition(&state).await;
    let binding_before = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap();
    let close_operation = OperationIdV1::new("close-repair-required-restart").unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: close_operation.clone(),
            idempotency_key: "close-repair-required-restart".into(),
            source: parked.intent.source.clone(),
            source_authority: parked.intent.source_authority.clone(),
            stopped_transition: Some(AgentRuntimeCloseStoppedTransitionV1 {
                operation_id: parked.intent.operation_id,
                journal_revision: parked.journal_revision,
            }),
            requested_at_ms: 50,
        })
        .await
        .unwrap();
    let (restarted, launcher) =
        reopen_fixture_service_state(&state, &root.path().join("domain.sqlite")).await;
    drop(state);
    let restarted = Arc::new(restarted);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&restarted)));
    eventually(async || {
        restarted
            .store
            .agent_runtime_close(&close_operation)
            .await
            .unwrap()
            .unwrap()
            .state
            == AgentRuntimeCloseStateV1::Stopped
    })
    .await
    .expect("fresh recovery service must commit the admitted close");

    assert!(launcher.requests().is_empty());
    assert_eq!(
        restarted
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap(),
        binding_before,
    );
    let observation = agent_runtime_transition_apply::inspect(
        &restarted,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(observation).unwrap()["state"],
        "closed"
    );
    recovery.abort();
    let _ = recovery.await;
}

#[tokio::test]
async fn later_stop_request_resumes_the_authoritative_admitted_close() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (agent_id, provider_id, operation_id) = admit_structured_close(&state).await;
    let stop_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let receipt = agent_runtime_close_apply::apply(
        &state,
        "different-transport-request",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    assert_eq!(stop_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        state
            .store
            .agent_runtime_close(&operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeCloseStateV1::Stopped,
        "the admitted close remains the one durable authority across retries"
    );
    assert_eq!(
        state
            .store
            .effective_agent_runtime_close(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .intent
            .operation_id,
        operation_id,
        "a retry must drive the existing close instead of admitting another one"
    );
}

/// A provider whose commands are never asked for: the test only resolves them.
struct UnusedCommands;

impl crate::agent_conversation::AgentProviderCommands for UnusedCommands {
    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentStartTurnIntentV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("no turn is started") })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("no request is pending") })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("no turn is interrupted") })
    }
}

/// A stop blocks commands for the runtime it closes, and for no other in the
/// same conversation (#2558). `dure stop --keep` then `dure runs resume`
/// binds a new runtime there, and before, every message to it was refused
/// with `agent_conversation_not_found` until the backend restarted.
#[tokio::test]
async fn a_stop_blocks_commands_for_the_runtime_it_closes_only() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (source, binding) = initialize_structured_source(&state).await;
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id.clone(),
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::new(AtomicUsize::new(0)),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    state
        .agent_conversation_runtimes
        .register(binding.clone(), Arc::new(UnusedCommands))
        .unwrap();

    let receipt = agent_runtime_close_apply::apply(
        &state,
        "stop-and-keep",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: source.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    assert!(
        matches!(
            state.agent_conversation_runtimes.resolve(&binding),
            Err(crate::agent_conversation_api::AgentConversationApiErrorV1::NotFound)
        ),
        "the stopped runtime takes no command"
    );

    // A resume retires what is left of the stopped runtime and binds the next.
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    let resumed = AgentInteractionBindingV1 {
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-resumed".into(),
            provider_epoch: "provider-resumed".into(),
        },
        binding_revision: binding.binding_revision + 1,
        ..binding.clone()
    };
    state
        .agent_conversation_runtimes
        .register(resumed.clone(), Arc::new(UnusedCommands))
        .unwrap();

    assert!(
        state.agent_conversation_runtimes.resolve(&resumed).is_ok(),
        "the resumed runtime takes commands"
    );
    assert!(matches!(
        state.agent_conversation_runtimes.resolve(&binding),
        Err(crate::agent_conversation_api::AgentConversationApiErrorV1::NotFound)
    ));
}

/// A stop ends what the conversation waited on a person for: nothing of a
/// stopped conversation waits any more (#2662).
#[tokio::test]
async fn a_stop_ends_a_wait_on_a_person() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (source, binding) = initialize_structured_source(&state).await;
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id.clone(),
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::new(AtomicUsize::new(0)),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    assert!(state.agent_conversation_runtimes.keep_park(
        &binding,
        "managed_provider_stop_failed",
        crate::runtime_login_failures::WaitsFor::Resume,
    ));

    let receipt = agent_runtime_close_apply::apply(
        &state,
        "stop-and-keep",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: source.agent_id.clone(),
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt, json!({ "schemaVersion": 1, "stopped": true }));
    assert_eq!(
        state.agent_conversation_runtimes.reattach_failure(&binding),
        None
    );
}

/// A close whose stop kept the source answers a replay of the same request
/// as it answered the first time, with the same code, words and reason, and
/// stops nothing again (#2662). Before store version 104 a replay said only
/// that the source was kept.
#[tokio::test]
async fn a_kept_close_answers_its_replay_with_the_same_reason() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (source, _) = initialize_structured_source(&state).await;
    let stop_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id.clone(),
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stop_count),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: Some(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy,
                ),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let body = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: source.agent_id.clone(),
    };

    let first = agent_runtime_close_apply::apply(&state, "close-kept", body.clone())
        .await
        .unwrap_err();
    assert_eq!(first.code, "agent_runtime_source_retained", "{first:?}");
    assert_eq!(
        first.details,
        Some(json!({ "reasonCode": "busy_structured_runtime_source_busy" }))
    );
    let replay = agent_runtime_close_apply::apply(&state, "close-kept", body)
        .await
        .unwrap_err();
    assert_eq!(format!("{replay:?}"), format!("{first:?}"));
    assert_eq!(stop_count.load(Ordering::SeqCst), 1);
}

struct PausingBusyStopRuntime {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl structured_provider_runtime::StructuredProviderRuntime for PausingBusyStopRuntime {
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
        Box::pin(async move { Ok(binding.clone()) })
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
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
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
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            Err(
                structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy,
                    "pausing_busy_stop_runtime_source_busy",
                ),
            )
        })
    }
}

/// A close that retains its structured source must release the hot-path
/// command block before announcing the runtime change, so subscribers and the
/// continuation loop observe an unblocked runtime and start any turn queued
/// while the close was in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retained_close_unblocks_commands_before_announcing_and_wakes_queued_turn() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (source, binding) = initialize_structured_source(&state).await;
    let mut chat = super::child_result_delivery_tests::ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    let provider = Arc::new(super::child_result_delivery_tests::RecordingCommands::default());
    provider.lack_steering();
    state
        .agent_conversation_runtimes
        .register(binding.clone(), provider.clone())
        .unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id.clone(),
            Arc::new(PausingBusyStopRuntime {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    // Start an active turn and queue the next input before the close begins.
    let active_rows = vec![
        chat.message(
            "turn-before-close-user",
            dure_app::AgentTimelineMessageRoleV1::User,
            "first turn",
        ),
        chat.lifecycle(
            "turn-before-close-started",
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
        ),
    ];
    chat.commit(&state, active_rows).await;
    state
        .agent_conversations
        .service()
        .enqueue_turn(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-queued-while-closing").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new(
                    "msg-queued-while-closing",
                )
                .unwrap(),
                input: "queued while closing".into(),
                requested_at_ms: 20,
            },
            None,
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();

    let state = Arc::new(state);
    let continuation = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    let mut changes = state
        .agent_runtime_changes
        .feed_with_coalesce(std::time::Duration::ZERO);
    let check_state = Arc::clone(&state);
    let check_binding = binding.clone();
    let unblocked_at_announce = tokio::spawn(async move {
        let event = changes.next().await.unwrap();
        assert_eq!(
            event,
            crate::agent_change_feed::AgentChangeEvent::Changed(vec![
                check_binding.agent_id.clone()
            ])
        );
        check_state
            .agent_conversation_runtimes
            .resolve(&check_binding)
            .is_ok()
    });

    let close_state = Arc::clone(&state);
    let close_agent = source.agent_id.clone();
    let closing = tokio::spawn(async move {
        agent_runtime_close_apply::apply(
            &close_state,
            "close-retained-unblock-order",
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: close_agent,
            },
        )
        .await
    });

    entered.notified().await;
    assert!(matches!(
        state.agent_conversation_runtimes.resolve(&binding),
        Err(crate::agent_conversation_api::AgentConversationApiErrorV1::NotFound)
    ));

    // Finish the active turn while commands are blocked for close so
    // continuation wakes on Timeline, observes NotFound, and settles.
    let done_rows = vec![chat.lifecycle(
        "turn-before-close-done",
        dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
    )];
    chat.commit(&state, done_rows).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        provider.inputs().is_empty(),
        "continuation must not start a queued turn while commands are blocked for close"
    );

    release.notify_one();
    let error = closing.await.unwrap().unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_retained", "{error:?}");
    assert!(
        unblocked_at_announce.await.unwrap(),
        "commands must already be unblocked before the retained close announces"
    );
    eventually(async || provider.inputs() == vec!["queued while closing".to_owned()])
        .await
        .expect("continuation must wake after retained close and start the queued turn");

    continuation.abort();
    let _ = continuation.await;
}
