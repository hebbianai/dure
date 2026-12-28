use super::*;

struct FreshAllocatingReplacementRuntime {
    store: Arc<SqliteDomainStore>,
    open_count: Arc<AtomicUsize>,
}

impl structured_provider_runtime::StructuredProviderRuntime for FreshAllocatingReplacementRuntime {
    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async {
            Err(structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                "fresh_fixture_open_unavailable",
            ))
        })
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
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        let attempt = self.open_count.fetch_add(1, Ordering::SeqCst);
        let store = Arc::clone(&self.store);
        let replacement_source = transition.replacement_authority.clone();
        let provider_id = transition.intent.source.provider_id.clone();
        Box::pin(async move {
            if attempt == 0 {
                assert!(request.provider_conversation_ref.is_none());
                assert!(replacement_source.is_none());
                let binding = AgentInteractionBindingV1 {
                    schema_version: 1,
                    interaction_session_id: AgentInteractionSessionIdV1::new(
                        "fresh-allocated-interaction",
                    )
                    .unwrap(),
                    agent_id: request.agent_id,
                    provider_id,
                    execution_profile: request.execution_profile,
                    provider_conversation_ref: Some("fresh-allocated-conversation".into()),
                    runtime: AgentProviderRuntimeFenceV1 {
                        runtime_generation: "fresh-failed-runtime".into(),
                        provider_epoch: "fresh-failed-provider".into(),
                    },
                    timeline_epoch: AgentTimelineEpochV1::new("fresh-allocated-timeline").unwrap(),
                    binding_revision: 1,
                    history_complete: true,
                    created_at_ms: 30,
                    updated_at_ms: 30,
                };
                store.create_agent_interaction(&binding).await.map_err(|_| {
                    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                        "fresh_fixture_binding_create_failed",
                    )
                })?;
                return Err(
                    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                        "fresh_fixture_target_recovery_required",
                    )
                    .with_failed_binding(binding),
                );
            }

            let Some(dure_app::AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source },
            )) = replacement_source
            else {
                panic!("the corrected successor must own the exact failed Fresh target")
            };
            assert_eq!(
                source.provider_conversation_ref.as_deref(),
                Some("fresh-allocated-conversation")
            );
            store
                .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                    schema_version: 1,
                    interaction_session_id: source.interaction_session_id.clone(),
                    expected_binding_revision: source.binding_revision,
                    source: source.runtime.clone(),
                    source_execution_profile: source.execution_profile.clone(),
                    target: AgentProviderRuntimeFenceV1 {
                        runtime_generation: "fresh-corrected-runtime".into(),
                        provider_epoch: "fresh-corrected-provider".into(),
                    },
                    target_execution_profile: request.execution_profile,
                    provider_conversation_ref: source.provider_conversation_ref,
                    replaced_at_ms: 40,
                    target_provider_id: None,
                })
                .await
                .map_err(|_| {
                    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
                        "fresh_fixture_binding_replace_failed",
                    )
                })
        })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async {
            Err(structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                "fresh_fixture_retire_unavailable",
            ))
        })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Ok(crate::structured_provider_runtime::StructuredStop::fixture()) })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MissingIdentityScenario {
    Fresh,
    CompletedBeforeAdmission,
    CompletedAfterAdmission,
    WorkingBeforeAdmission,
    ExitedBeforeAdmission,
}

async fn exercise_no_recipe_native_source(
    scenario: MissingIdentityScenario,
    source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1,
) {
    let initial_turn_completed_count = match scenario {
        MissingIdentityScenario::CompletedBeforeAdmission => "1",
        MissingIdentityScenario::Fresh
        | MissingIdentityScenario::CompletedAfterAdmission
        | MissingIdentityScenario::WorkingBeforeAdmission
        | MissingIdentityScenario::ExitedBeforeAdmission => "0",
    };
    let initial_activity = match scenario {
        MissingIdentityScenario::WorkingBeforeAdmission => "working",
        _ => "waiting",
    };
    let agent_id = AgentIdV1::new("fresh-agent-1").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            agent_provider_id: provider_id.clone(),
            include_rehost_recipe: false,
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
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
        })
        .await
        .unwrap();

    let source_exited = scenario == MissingIdentityScenario::ExitedBeforeAdmission;
    let runtime_state = json!({
        "terminal_epoch": "coordinator-terminal",
        "revision": "1",
        "observed_through_output_seq": "0",
        "lifecycle": if source_exited { "exited" } else { "running" },
        "activity": initial_activity,
        "attention": "none",
        "attention_id": null,
        "turn_completed_count": initial_turn_completed_count
    });
    let inspection = json!({
        "schema_version": 1,
        "session_id": "coordinator-session",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": if source_exited { "exited" } else { "ready" },
        "provider_id": "codex",
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "output_seq": "0",
        "health": if source_exited { "exited" } else { "healthy" },
        "agentRuntimeState": runtime_state,
        "providerConversationIdentity": null
    });
    let hmux = state.hmux_identity.executable_path.clone();
    let inspection_script = if scenario == MissingIdentityScenario::CompletedAfterAdmission {
        let inspection_calls = root.path().join("fresh-inspection-called");
        let mut completed = inspection.clone();
        completed["agentRuntimeState"]["turn_completed_count"] = json!("1");
        format!(
            "#!/bin/sh\nif [ -f '{}' ]; then printf '%s' '{}'; else : > '{}'; printf '%s' '{}'; fi\n",
            inspection_calls.display(),
            completed,
            inspection_calls.display(),
            inspection,
        )
    } else {
        format!("#!/bin/sh\nprintf '%s' '{}'\n", inspection)
    };
    write_fixture_executable(&hmux, inspection_script);

    let attempt_id = "fresh-native-to-structured";
    let (operation_id, _) =
        agent_runtime_transition_apply::runtime_transition_identity(attempt_id).unwrap();
    let stop_request = ManagedStopRequest::new(
        agent_runtime_transition_apply::quiescent_stop_identity(&operation_id, 1, 0),
        "coordinator-session",
        "coordinator-workspace",
    )
    .unwrap()
    .with_expected_fence(
        "coordinator-runner",
        "coordinator-instance",
        1,
        "coordinator-host",
        "coordinator-terminal",
    )
    .unwrap()
    .with_expected_conversation(ManagedStopConversationFence::new("codex", None).unwrap())
    .unwrap()
    .with_expected_quiescence(
        ManagedStopQuiescenceFence::new("coordinator-terminal", 1, 0).unwrap(),
    )
    .unwrap();
    let reconcile_path = root.path().join("fresh-stop-reconcile.bin");
    fs::write(
        &reconcile_path,
        framed(&ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_intent_not_found",
            "fresh fixture has no prior stop",
        )),
    )
    .unwrap();
    let stopped_path = root.path().join("fresh-stop-completed.bin");
    fs::write(
        &stopped_path,
        framed(&ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(
                &stop_request,
                ManagedStopOutcome::Stopped,
                "fresh fixture exact source stopped",
            )
            .unwrap(),
        ))),
    )
    .unwrap();
    let stop_calls = root.path().join("fresh-stop-calls");
    let hmux_runtime = state.hmux_identity.runtime_executable_path.clone();
    write_fixture_executable(
        &hmux_runtime,
        fake_stop_runtime_script(&reconcile_path, &stop_calls, &stopped_path),
    );
    state.hmux_identity =
        resolve_hmux_toolchain_identity(&hmux, &hmux_runtime, &state.hmux_identity.discovery_root)
            .unwrap();
    make_fixture_mutation_authority(&mut state);
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let open_count = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id.clone(),
            Arc::new(FreshAllocatingReplacementRuntime {
                store: Arc::clone(&state.store),
                open_count: Arc::clone(&open_count),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    let selection_before = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority_before = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let discard_requested = source_stop_policy == dure_app::AgentRuntimeSourceStopPolicyV1::Discard;
    let result = agent_runtime_transition_apply::apply(
        &state,
        attempt_id,
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            expected_source_revision: discard_requested.then_some(1),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await;
    let rejected_before_admission = matches!(
        scenario,
        MissingIdentityScenario::CompletedBeforeAdmission
            | MissingIdentityScenario::WorkingBeforeAdmission
            | MissingIdentityScenario::ExitedBeforeAdmission
    ) || (scenario == MissingIdentityScenario::Fresh
        && discard_requested);
    if rejected_before_admission {
        let error = result.as_ref().unwrap_err();
        assert_eq!(
            error.code,
            "agent_runtime_provider_conversation_unavailable"
        );
        assert_eq!(
            error.disposition,
            if source_exited {
                BackendFailureDispositionV1::Terminal
            } else {
                BackendFailureDispositionV1::RetrySame
            }
        );
        assert!(
            state
                .store
                .agent_runtime_transition(&operation_id)
                .await
                .unwrap()
                .is_none()
        );
    } else if scenario == MissingIdentityScenario::CompletedAfterAdmission {
        let error = result.as_ref().unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_retained");
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
        assert_eq!(
            state
                .store
                .agent_runtime_transition(&operation_id)
                .await
                .unwrap()
                .unwrap()
                .state,
            AgentRuntimeTransitionStateV1::SourceRetained
        );
    }
    if rejected_before_admission || scenario == MissingIdentityScenario::CompletedAfterAdmission {
        assert!(!stop_calls.exists());
        assert_eq!(open_count.load(Ordering::SeqCst), 0);
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap(),
            selection_before
        );
        assert_eq!(
            state
                .store
                .agent_checkpoint_binding_authority(&agent_id)
                .await
                .unwrap()
                .unwrap(),
            authority_before
        );
        return;
    }

    let error = result.unwrap_err();
    assert_eq!(error.code, "agent_runtime_repair_required");
    assert_eq!(fs::read(&stop_calls).unwrap(), b"x");
    assert_eq!(open_count.load(Ordering::SeqCst), 1);
    let parked = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
    assert!(
        parked
            .intent
            .provider_conversation_ref
            .as_option()
            .is_none()
    );
    let failed_binding = match &parked
        .replacement_authority
        .as_ref()
        .expect("the failed Fresh target must publish its allocated identity")
        .0
    {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => binding,
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } => panic!("expected structured target"),
    };
    assert_eq!(
        failed_binding.provider_conversation_ref.as_deref(),
        Some("fresh-allocated-conversation")
    );

    let database = root.path().join("domain.sqlite");
    let (mut restarted, launcher) = reopen_fixture_service_state(&state, &database).await;
    drop(state);
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider_id,
            Arc::new(FreshAllocatingReplacementRuntime {
                store: Arc::clone(&restarted.store),
                open_count: Arc::clone(&open_count),
            }),
        )
        .unwrap();
    restarted.structured_runtimes = Arc::new(runtimes);
    let restarted = Arc::new(restarted);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&restarted)));
    restarted.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(
        open_count.load(Ordering::SeqCst),
        1,
        "a fresh ServiceState must leave RepairRequired quiescent"
    );
    assert!(launcher.requests().is_empty());
    recovery.abort();
    let _ = recovery.await;

    agent_runtime_transition_apply::apply(
        &restarted,
        "fresh-corrected-supersede",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            expected_source_revision: None,
            expected_operation_id: Some(operation_id),
            expected_journal_revision: None,
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: false,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            target_provider_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(open_count.load(Ordering::SeqCst), 2);
    let current = restarted
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current.runtime.runtime_generation,
        "fresh-corrected-runtime"
    );
    assert_eq!(
        current.provider_conversation_ref.as_deref(),
        Some("fresh-allocated-conversation"),
        "the corrected successor must resume, not fork, the allocated identity"
    );
    assert_eq!(
        restarted
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .interaction_profile,
        AgentInteractionProfileV1::StructuredProtocol
    );
}

#[tokio::test]
async fn fresh_no_recipe_native_source_keeps_an_allocated_failed_target_across_a_real_restart() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::Fresh,
        dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
    )
    .await;
}

#[tokio::test]
async fn completed_no_recipe_native_source_waits_for_provider_conversation_identity() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::CompletedBeforeAdmission,
        dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
    )
    .await;
}

#[tokio::test]
async fn completion_after_fresh_admission_retains_the_native_source() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::CompletedAfterAdmission,
        dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
    )
    .await;
}

#[tokio::test]
async fn identity_unknown_working_source_cannot_be_discarded_as_fresh() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::WorkingBeforeAdmission,
        dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
    )
    .await;
}

#[tokio::test]
async fn identity_unknown_idle_source_requires_the_fenced_preserve_path() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::Fresh,
        dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
    )
    .await;
}

#[tokio::test]
async fn exited_identity_unknown_source_is_terminal_without_mutating_the_selection() {
    exercise_no_recipe_native_source(
        MissingIdentityScenario::ExitedBeforeAdmission,
        dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
    )
    .await;
}

/// What the Host shows of a native Agent never given a message while Update
/// agents restarts it fresh (#2821), at admission and at the stop's look.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FreshRestartScenario {
    /// An older Host that can't say whether text waits unsent.
    InputUnknown,
    /// A provider that never reported from its process, so its turns aren't
    /// counted.
    NotReported,
    /// The Host shows no state: an agent a launcher started on Windows that
    /// reports nothing, perhaps in the middle of its first task (#4921).
    NoState,
    /// Text typed between admission and the stop.
    TypedAfterAdmission,
    /// A first message sent between admission and the stop.
    MessageAfterAdmission,
}

async fn exercise_fresh_restart(scenario: FreshRestartScenario) {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let agent_id = AgentIdV1::new("fresh-restart-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let (root, mut state, launcher, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            agent_provider_id: provider_id.clone(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id,
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    // Idle, no turn, no conversation, and nothing typed: never given a message.
    let mut inspection = json!({
        "schema_version": 1,
        "session_id": "coordinator-session",
        "workspace_id": "coordinator-workspace",
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": "codex",
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "output_seq": "0",
        "health": "healthy",
        "agentRuntimeState": {
            "terminal_epoch": "coordinator-terminal",
            "revision": "1",
            "observed_through_output_seq": "0",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "source": "provider_event",
            "turn_completed_count": "0"
        },
        "controllerInputPending": false,
        "providerConversationIdentity": null
    });
    let mut later = inspection.clone();
    match scenario {
        FreshRestartScenario::InputUnknown => {
            inspection
                .as_object_mut()
                .unwrap()
                .remove("controllerInputPending");
            later = inspection.clone();
        }
        FreshRestartScenario::NotReported => {
            inspection["agentRuntimeState"]["source"] = json!("process_lifecycle");
            later = inspection.clone();
        }
        FreshRestartScenario::NoState => {
            inspection["agentRuntimeState"] = Value::Null;
            later = inspection.clone();
        }
        FreshRestartScenario::TypedAfterAdmission => {
            later["controllerInputPending"] = json!(true);
        }
        FreshRestartScenario::MessageAfterAdmission => {
            later["agentRuntimeState"]["turn_completed_count"] = json!("1");
            later["agentRuntimeState"]["revision"] = json!("2");
        }
    }
    let looked = root.path().join("fresh-restart-looked");
    write_fixture_executable(
        &state.hmux_identity.executable_path,
        format!(
            "#!/bin/sh\nif [ -f '{looked}' ]; then printf '%s' '{later}'; else : > '{looked}'; printf '%s' '{inspection}'; fi\n",
            looked = looked.display(),
        ),
    );
    // A stop, had one been sent, is recorded here.
    let reconcile_path = root.path().join("fresh-restart-reconcile.bin");
    fs::write(
        &reconcile_path,
        framed(&ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_intent_not_found",
            "fresh restart fixture has no prior stop",
        )),
    )
    .unwrap();
    let stop_calls = root.path().join("fresh-restart-stop-calls");
    let hmux_runtime = state.hmux_identity.runtime_executable_path.clone();
    write_fixture_executable(
        &hmux_runtime,
        fake_stop_runtime_script(&reconcile_path, &stop_calls, &reconcile_path),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &hmux_runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);
    let authority_before = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();

    // The restart Update agents asks for.
    let body = HibernateBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        expected_source_revision: 1,
        wake_after_stop: true,
        scheduled_work_holds: false,
        stop_background_work: false,
        stop_processes: Vec::new(),
        ended_conversation: None,
        expected_idle: None,
    };
    let refused = hibernate(&state, "fresh-restart", body.clone())
        .await
        .unwrap_err();
    let reason = refused
        .details
        .as_ref()
        .and_then(|details| details["reasonCode"].as_str());
    match scenario {
        FreshRestartScenario::InputUnknown | FreshRestartScenario::NotReported => {
            assert_eq!(
                (refused.code.as_str(), reason),
                ("agent_runtime_source_busy", Some("agent_state_unavailable"))
            );
            assert_eq!(refused.disposition, BackendFailureDispositionV1::RetrySame);
            assert_eq!(
                state
                    .store
                    .active_agent_runtime_transition(&agent_id)
                    .await
                    .unwrap(),
                None,
                "nothing was admitted"
            );
        }
        FreshRestartScenario::NoState => {
            let mut codes = vec![refused.code];
            let rest = HibernateBodyV1 {
                wake_after_stop: false,
                ..body
            };
            codes.push(
                hibernate(&state, "no-state-rest", rest)
                    .await
                    .unwrap_err()
                    .code,
            );
            let model = dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap()),
                effort: None,
                permission_mode: None,
            };
            let accounts = root.path().join("accounts");
            let login = accounts.join("codex-another-account");
            for folder in [&accounts, &login] {
                dure_private_files::create_private_directory(folder).unwrap();
            }
            let account = state
                .credential_profiles
                .register(
                    provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                        schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                        provider_id: "codex".into(),
                        reference_id: "another-account".into(),
                        profile_directory_name: "codex-another-account".into(),
                    },
                )
                .await
                .unwrap();
            let account = AgentExecutionProfileV1::CredentialReference {
                reference_id: "another-account".into(),
                credential_generation: Some(account.credential_generation),
            };
            for (name, target, account, model) in [
                (
                    "no-state-model",
                    AgentInteractionProfileV1::NativeCli,
                    None,
                    Some(model),
                ),
                (
                    "no-state-account",
                    AgentInteractionProfileV1::NativeCli,
                    Some(account),
                    None,
                ),
                (
                    "no-state-chat",
                    AgentInteractionProfileV1::StructuredProtocol,
                    None,
                    None,
                ),
            ] {
                let change = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    target_interaction_profile: target,
                    expected_source_revision: Some(1),
                    expected_operation_id: None,
                    expected_journal_revision: None,
                    source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
                    only_if_ended: false,
                    share_conversations: false,
                    target_execution_profile: account,
                    target_launch_selection: model,
                    target_provider_id: None,
                };
                let refused = Box::pin(agent_runtime_transition_apply::apply(&state, name, change))
                    .await
                    .unwrap_err();
                codes.push(refused.code);
            }
            assert_eq!(
                codes,
                ["agent_runtime_provider_conversation_unavailable"; 5]
            );
            assert_eq!(
                state
                    .store
                    .active_agent_runtime_transition(&agent_id)
                    .await
                    .unwrap(),
                None,
                "nothing was admitted"
            );
        }
        FreshRestartScenario::TypedAfterAdmission | FreshRestartScenario::MessageAfterAdmission => {
            // Admitted on the first look; the stop's own look kept it.
            assert_eq!(refused.code, "agent_runtime_source_retained");
            assert_eq!(
                reason,
                (scenario == FreshRestartScenario::TypedAfterAdmission)
                    .then_some("controller_input_pending")
            );
            // Its journal answers a retry the same way, with the same
            // reason, and stops nothing (#2662).
            let replayed = hibernate(&state, "fresh-restart", body).await.unwrap_err();
            assert_eq!(
                (
                    replayed.code.as_str(),
                    replayed.message.as_str(),
                    replayed.details.as_ref(),
                    replayed.disposition,
                ),
                (
                    refused.code.as_str(),
                    refused.message.as_str(),
                    refused.details.as_ref(),
                    refused.disposition,
                )
            );
        }
    }
    assert!(looked.exists());
    assert!(!stop_calls.exists(), "nothing was stopped");
    assert!(matches!(
        crate::agent_runtime_projection::read_locked(&state, &agent_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
    assert!(launcher.requests().is_empty(), "nothing was started");
    assert_eq!(
        state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap(),
        authority_before
    );
}

#[tokio::test]
async fn a_fresh_restart_waits_for_a_host_that_can_say_nothing_is_typed() {
    exercise_fresh_restart(FreshRestartScenario::InputUnknown).await;
}

#[tokio::test]
async fn a_fresh_restart_waits_for_the_providers_own_report() {
    exercise_fresh_restart(FreshRestartScenario::NotReported).await;
}

#[tokio::test]
async fn an_agent_without_a_state_is_neither_restarted_rested_nor_changed() {
    exercise_fresh_restart(FreshRestartScenario::NoState).await;
}

#[tokio::test]
async fn a_fresh_restart_keeps_an_agent_whose_text_was_typed_after_admission() {
    exercise_fresh_restart(FreshRestartScenario::TypedAfterAdmission).await;
}

#[tokio::test]
async fn a_fresh_restart_keeps_an_agent_given_its_first_message_after_admission() {
    exercise_fresh_restart(FreshRestartScenario::MessageAfterAdmission).await;
}
