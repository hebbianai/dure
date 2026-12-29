use super::*;

#[derive(Clone, Copy, Debug)]
enum ObservationFault {
    Timeout,
    Unavailable,
    RuntimeChanged,
    Malformed,
    StaleSession,
    Exited,
}

async fn assert_context_observation(fault: ObservationFault) {
    for method in ["dispatch.context.get", "dispatch.context.get.exact-session"] {
        let (_root, mut state, launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
        let body = existing_session_run_body();
        let session = serde_json::from_value(body["session"].clone()).unwrap();
        verify_exact_orchestration_session(&state, &session)
            .await
            .unwrap();
        let executable = state.hmux_identity.executable_path.clone();
        let original = crate::fixture_programs::script_at(&executable);
        let descriptor = state
            .hmux_identity
            .discovery_root
            .join("current-session.json");
        let (code, reason, disposition) = match fault {
            ObservationFault::Timeout => {
                write_fixture_executable(
                    &executable,
                    format!(
                        "#!/bin/sh\nexec /bin/sleep {}\n",
                        HMUX_QUERY_TIMEOUT.as_secs() + 30
                    ),
                );
                (
                    "orchestration_session_unavailable",
                    "hmux_descriptor_timeout",
                    BackendFailureDispositionV1::RetrySame,
                )
            }
            ObservationFault::Unavailable => {
                write_fixture_executable(&executable, "#!/bin/sh\nexit 1\n");
                (
                    "orchestration_session_unavailable",
                    "hmux_descriptor_unavailable",
                    BackendFailureDispositionV1::RetrySame,
                )
            }
            ObservationFault::RuntimeChanged => {
                write_fixture_executable(
                    &executable,
                    format!("{original}\n# runtime replaced after backend startup\n"),
                );
                (
                    "orchestration_session_unavailable",
                    "hmux_runtime_identity_changed",
                    BackendFailureDispositionV1::RetrySame,
                )
            }
            ObservationFault::Malformed => {
                fs::write(&descriptor, b"{").unwrap();
                (
                    "orchestration_session_unavailable",
                    "hmux_descriptor_malformed",
                    BackendFailureDispositionV1::RetrySame,
                )
            }
            ObservationFault::Exited => {
                // The exact generation's retained tombstone: a process started
                // before a restart or account switch still carries this fence.
                let session = &body["session"];
                fs::write(
                    &descriptor,
                    serde_json::to_vec(&json!({
                        "schema_version": 1,
                        "session_id": session["sessionId"],
                        "workspace_id": session["workspaceId"],
                        "session_class": "managed",
                        "lifecycle": "exited",
                        "provider_id": session["providerId"],
                        "runner_principal": session["runnerPrincipal"],
                        "runner_instance": session["runnerInstance"],
                        "channel_epoch": session["channelEpoch"],
                        "host_instance_id": session["hostInstanceId"],
                        "terminal_epoch": session["terminalEpoch"],
                        "output_seq": "7",
                        "health": "exited",
                    }))
                    .unwrap(),
                )
                .unwrap();
                (
                    "orchestration_generation_conflict",
                    "hmux_session_exited",
                    if method.ends_with("exact-session") {
                        BackendFailureDispositionV1::Terminal
                    } else {
                        BackendFailureDispositionV1::StaleGeneration
                    },
                )
            }
            ObservationFault::StaleSession => {
                let mut stale = body["session"].clone();
                stale["terminalEpoch"] = json!("old-terminal");
                // The live descriptor stays healthy while the caller is stale.
                let error = dispatch(
                    &state,
                    &orchestration_backend_request(
                        &state,
                        "stale-context",
                        method,
                        json!({"schemaVersion": 1, "session": stale}),
                    ),
                )
                .await
                .unwrap_err();
                assert_eq!(error.code, "orchestration_generation_conflict");
                assert_eq!(
                    error.details.as_ref().unwrap()["reasonCode"],
                    "hmux_descriptor_mismatch"
                );
                assert_eq!(
                    error.disposition,
                    if method.ends_with("exact-session") {
                        BackendFailureDispositionV1::Terminal
                    } else {
                        BackendFailureDispositionV1::StaleGeneration
                    }
                );
                continue;
            }
        };
        if !matches!(fault, ObservationFault::RuntimeChanged) {
            state.hmux_identity = resolve_hmux_toolchain_identity(
                &executable,
                &state.hmux_identity.runtime_executable_path,
                &state.hmux_identity.discovery_root,
            )
            .unwrap();
        }
        let request = orchestration_backend_request(
            &state,
            "context-observation",
            method,
            json!({"schemaVersion": 1, "session": session}),
        );
        let error = dispatch(&state, &request).await.unwrap_err();
        assert_eq!(error.code, code, "{fault:?}: {method}");
        assert_eq!(error.disposition, disposition, "{fault:?}: {method}");
        assert_eq!(error.details.as_ref().unwrap()["reasonCode"], reason);
        assert!(!error.message.contains("service rejected"));
        assert!(launcher.requests().is_empty());
        assert!(
            state
                .store
                .inspect_orchestration_dispatch_session(&session)
                .await
                .unwrap()
                .target
                .is_none()
        );

        write_fixture_executable(&executable, original);
        if descriptor.exists() {
            fs::remove_file(&descriptor).unwrap();
        }
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &executable,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
        verify_exact_orchestration_session(&state, &session)
            .await
            .unwrap();
        let created = invoke_orchestration(
            &state,
            "enroll-after-observation-recovers",
            "run.create",
            body,
        )
        .await;
        let context = dispatch(&state, &request).await.unwrap();
        assert_eq!(
            context["receipt"]["target"],
            created["receipt"]["context"]["target"]
        );
        assert!(launcher.requests().is_empty());
    }
}

#[tokio::test]
async fn orchestration_observation_timeout_is_retryable() {
    assert_context_observation(ObservationFault::Timeout).await;
}

#[tokio::test]
async fn orchestration_observation_unavailable_is_retryable() {
    assert_context_observation(ObservationFault::Unavailable).await;
}

#[tokio::test]
async fn orchestration_observation_runtime_change_is_not_a_stale_session() {
    assert_context_observation(ObservationFault::RuntimeChanged).await;
}

#[tokio::test]
async fn orchestration_observation_malformed_is_not_a_stale_session() {
    assert_context_observation(ObservationFault::Malformed).await;
}

#[tokio::test]
async fn orchestration_observation_of_an_exited_generation_is_stale_not_retryable() {
    assert_context_observation(ObservationFault::Exited).await;
}

#[tokio::test]
async fn orchestration_observation_stale_session_remains_fenced() {
    assert_context_observation(ObservationFault::StaleSession).await;
}

/// The enrollment body for a Session that Hmux observes live and no Agent
/// binds as its current Session.
async fn live_unbound_session(state: &ServiceState) -> (Value, WorkflowSessionGenerationV1) {
    let mut body = existing_session_run_body();
    body["session"]["sessionId"] = json!("unbound-session");
    body["session"]["runnerInstance"] = json!("unbound-instance");
    body["session"]["terminalEpoch"] = json!("unbound-terminal");
    let session: WorkflowSessionGenerationV1 =
        serde_json::from_value(body["session"].clone()).unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("session-unbound-session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": session.session_id,
            "workspace_id": session.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": session.provider_id,
            "runner_principal": session.runner_principal,
            "runner_instance": session.runner_instance,
            "channel_epoch": session.channel_epoch,
            "host_instance_id": session.host_instance_id,
            "terminal_epoch": session.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    verify_exact_orchestration_session(state, &session)
        .await
        .unwrap();
    (body, session)
}

/// Hmux observes this Session generation as live, but no Agent binds it as
/// its current Session: for example the new Session of a restart whose
/// binding is not published yet. Resending the same enrollment cannot help.
#[tokio::test]
async fn enrolling_a_live_session_no_agent_binds_is_stale_not_retryable() {
    let (_root, state, launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
    let (body, session) = live_unbound_session(&state).await;

    let unassigned = dispatch(
        &state,
        &orchestration_backend_request(
            &state,
            "unbound-context",
            "dispatch.context.get",
            json!({"schemaVersion": 1, "session": session}),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        unassigned.disposition,
        BackendFailureDispositionV1::Unassigned
    );

    for attempt in 0..2 {
        let error = dispatch(
            &state,
            &orchestration_backend_request(
                &state,
                &format!("unbound-enroll-{attempt}"),
                "run.create",
                body.clone(),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_generation_conflict");
        assert_eq!(
            error.details.as_ref().unwrap()["reasonCode"],
            "session_agent_binding_missing"
        );
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::StaleGeneration
        );
        let wire = backend_error_body(error);
        assert_eq!(wire["details"]["disposition"], "stale_generation");
    }
    assert!(launcher.requests().is_empty());
    assert!(
        state
            .store
            .inspect_orchestration_dispatch_session(&session)
            .await
            .unwrap()
            .target
            .is_none()
    );
}

/// A Chat (structured) runtime runs its provider inside an Hmux Session that no
/// Agent binds as a terminal Session, so its orchestration tools cannot
/// enroll. The refusal names the Chat runtime and is terminal: resending, a
/// restart or another Run cannot give a Chat runtime an orchestration inbox.
#[tokio::test]
async fn enrolling_a_chat_runtime_session_is_refused_as_terminal() {
    let (_root, mut state, launcher, _) = fixture_with_delivery(Vec::new(), Vec::new()).await;
    let (body, session) = live_unbound_session(&state).await;
    let hosting = |hosted: WorkflowSessionGenerationV1| {
        let mut runtimes =
            structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
        runtimes
            .register(
                hosted.provider_id.clone(),
                Arc::new(HostingChatRuntime::new(hosted)),
            )
            .unwrap();
        Arc::new(runtimes)
    };

    // A Chat runtime that hosts another generation leaves this Session's
    // missing-binding refusal unchanged.
    let mut elsewhere = session.clone();
    elsewhere.runner_instance = "elsewhere-instance".into();
    state.structured_runtimes = hosting(elsewhere);
    let error = dispatch(
        &state,
        &orchestration_backend_request(&state, "chat-enroll-elsewhere", "run.create", body.clone()),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.details.as_ref().unwrap()["reasonCode"],
        "session_agent_binding_missing"
    );

    state.structured_runtimes = hosting(session.clone());
    for attempt in 0..2 {
        let error = dispatch(
            &state,
            &orchestration_backend_request(
                &state,
                &format!("chat-enroll-{attempt}"),
                "run.create",
                body.clone(),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_interaction_profile_unsupported");
        assert_eq!(
            error.details.as_ref().unwrap()["reasonCode"],
            "structured_protocol"
        );
        assert_eq!(error.disposition, BackendFailureDispositionV1::Terminal);
        let wire = backend_error_body(error);
        assert_eq!(wire["details"]["disposition"], "terminal");
    }
    assert!(launcher.requests().is_empty());
    assert!(
        state
            .store
            .inspect_orchestration_dispatch_session(&session)
            .await
            .unwrap()
            .target
            .is_none()
    );
}

/// Hmux observes this Session generation as live, but no Dispatch binds it, so
/// it has no durable inbox yet. A sender's tracked message (`dure send
/// --track`) has nowhere to go; every context path names that reason instead
/// of a bare generation conflict, and only the Session's own lookup may enroll.
#[tokio::test]
async fn a_live_session_without_a_dispatch_names_its_missing_inbox() {
    let (_root, state, launcher, prompt_deliverer) =
        fixture_with_delivery(Vec::new(), Vec::new()).await;
    let session: WorkflowSessionGenerationV1 =
        serde_json::from_value(existing_session_run_body()["session"].clone()).unwrap();
    verify_exact_orchestration_session(&state, &session)
        .await
        .unwrap();
    let context = json!({"schemaVersion": 1, "session": session});
    let message = json!({
        "schemaVersion": 1,
        "session": session,
        "expectedEndpointRef": "endpoint-never-opened",
        "idempotencyKey": "message-to-unassigned-session",
        "interactionId": "message-to-unassigned-session",
        "title": "[dure send · from lead]",
        "descriptionMarkdown": "A tracked message.",
        "openedAtMs": 1_100
    });
    for (label, method, body, disposition) in [
        (
            "unassigned-context",
            "dispatch.context.get",
            context.clone(),
            BackendFailureDispositionV1::Unassigned,
        ),
        (
            "unassigned-exact-context",
            "dispatch.context.get.exact-session",
            context,
            BackendFailureDispositionV1::Terminal,
        ),
        (
            "unassigned-exact-message",
            "interaction.message.open.exact-session",
            message,
            BackendFailureDispositionV1::Terminal,
        ),
    ] {
        let error = dispatch(
            &state,
            &orchestration_backend_request(&state, label, method, body),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "orchestration_generation_conflict", "{method}");
        assert_eq!(
            error.details.as_ref().unwrap()["reasonCode"],
            "session_dispatch_unassigned",
            "{method}"
        );
        assert_eq!(error.disposition, disposition, "{method}");
    }
    let batch = invoke_orchestration(
        &state,
        "unassigned-batch",
        "dispatch.context.get.batch",
        json!({"schemaVersion": 1, "sessions": [session]}),
    )
    .await;
    let error = &batch["receipt"]["results"][0]["error"];
    assert_eq!(error["code"], "orchestration_generation_conflict");
    assert_eq!(
        error["details"]["reasonCode"],
        "session_dispatch_unassigned"
    );
    assert_eq!(error["details"]["disposition"], "unassigned");
    assert!(launcher.requests().is_empty());
    assert!(prompt_deliverer.requests().is_empty());
    assert!(
        state
            .store
            .inspect_orchestration_dispatch_session(&session)
            .await
            .unwrap()
            .target
            .is_none()
    );
}

/// Admits a native restart for `coordinator-1`, advances it to `SourceStopped`,
/// and writes a live Hmux descriptor for its deterministic target Session
/// before its binding authority is published.
async fn pending_native_restart_in_source_stopped(
    state: &ServiceState,
    operation_id: &str,
) -> (
    OperationIdV1,
    AgentCheckpointBindingAuthorityV1,
    Value,
    WorkflowSessionGenerationV1,
) {
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source_selection = state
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
    let operation_id = OperationIdV1::new(operation_id).unwrap();
    let target_identity = dure_app::agent_runtime_native_launch_identity_v1(&operation_id);
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: format!("idem-{}", operation_id.as_str()),
        source: source_selection,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: source_authority.clone(),
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
            source_authority.binding.provider_conversation_id.clone(),
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        target_execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-b".into(),
            credential_generation: Some("account-b-gen".into()),
        },
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 1_000,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    state
        .store
        .admit_agent_runtime_transition(&intent)
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 1_010,
        })
        .await
        .unwrap();

    let mut run_body = existing_session_run_body();
    run_body["idempotencyKey"] = json!(format!("run-create-{}", operation_id.as_str()));
    run_body["session"]["sessionId"] = json!(target_identity.session_id.clone());
    run_body["session"]["workspaceId"] = json!(source_authority.runtime_workspace_id.clone());
    run_body["session"]["runnerPrincipal"] = json!("target-runner");
    run_body["session"]["runnerInstance"] = json!("target-instance");
    run_body["session"]["channelEpoch"] = json!("2");
    run_body["session"]["hostInstanceId"] = json!("target-host");
    run_body["session"]["terminalEpoch"] = json!("target-terminal");
    let target_session: WorkflowSessionGenerationV1 =
        serde_json::from_value(run_body["session"].clone()).unwrap();

    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", target_session.session_id)),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": target_session.session_id,
            "workspace_id": target_session.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": target_session.provider_id,
            "runner_principal": target_session.runner_principal,
            "runner_instance": target_session.runner_instance,
            "channel_epoch": target_session.channel_epoch,
            "host_instance_id": target_session.host_instance_id,
            "terminal_epoch": target_session.terminal_epoch,
            "health": "healthy",
        }))
        .unwrap(),
    )
    .unwrap();
    verify_exact_orchestration_session(state, &target_session)
        .await
        .unwrap();

    let target_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id,
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: target_session.session_id.clone(),
            provider_conversation_id: source_authority.binding.provider_conversation_id.clone(),
            credential_reference_id: Some("account-b".into()),
            binding_generation: source_authority.binding.binding_generation + 1,
            bound_at_ms: 1_020,
        },
        runtime_workspace_id: target_session.workspace_id.clone(),
        runner_principal: target_session.runner_principal.clone(),
        runner_instance: target_session.runner_instance.clone(),
        channel_epoch: target_session.channel_epoch.clone(),
        host_instance_id: target_session.host_instance_id.clone(),
        terminal_epoch: target_session.terminal_epoch.clone(),
        updated_at_ms: 1_020,
    };

    (operation_id, target_authority, run_body, target_session)
}

async fn publish_and_commit_restart(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    target_authority: &AgentCheckpointBindingAuthorityV1,
) {
    publish_restart_target(state, operation_id, target_authority).await;
    commit_restart(state, operation_id, target_authority).await;
}

/// The target runs under its published binding; the inbox is still the source's.
async fn publish_restart_target(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    target_authority: &AgentCheckpointBindingAuthorityV1,
) {
    let target_identity = dure_app::agent_runtime_native_launch_identity_v1(operation_id);
    state
        .store
        .upsert_agent_checkpoint_binding_authority(target_authority)
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 2,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: Some(target_identity.launch_idempotency_key),
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target_authority.clone(),
                }),
            },
            advanced_at_ms: 1_020,
        })
        .await
        .unwrap();
    crate::agent_runtime_changes::announce(state, &target_authority.binding.agent_id).await;
}

async fn commit_restart(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    target_authority: &AgentCheckpointBindingAuthorityV1,
) {
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 3,
            advance: AgentRuntimeTransitionAdvanceV1::Committed,
            advanced_at_ms: 1_030,
        })
        .await
        .unwrap();
    crate::agent_runtime_changes::announce(state, &target_authority.binding.agent_id).await;
}

/// Fixture whose coordinator Agent uses the canonical `"codex"` provider ID,
/// matching real runtime transitions and orchestration session fences.
async fn restart_observation_fixture() -> (TempDir, Arc<ServiceState>) {
    let (root, state, _, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    (root, Arc::new(state))
}

/// During a native restart, the new Session's `SessionStart` hook can call
/// `run.create` before `finish_target_start` publishes the target binding.
/// Waiting for the active transition to publish and commit lets enrollment
/// succeed instead of failing with `session_agent_binding_missing` (#1371).
#[tokio::test]
async fn session_start_enrollment_waits_for_pending_restart_binding() {
    let (_root, state) = restart_observation_fixture().await;
    let (operation_id, target_authority, run_body, target_session) =
        pending_native_restart_in_source_stopped(&state, "restart-enroll-race-1").await;

    assert!(
        state
            .store
            .orchestration_run_authority_for_exact_session(&target_session)
            .await
            .is_err(),
        "target binding must not be published yet when the hook arrives"
    );
    assert!(
        state
            .store
            .has_pending_native_transition_for_session(&target_session)
            .await
            .unwrap()
    );

    let hook_state = Arc::clone(&state);
    let hook = tokio::spawn(async move {
        dispatch(
            &hook_state,
            &orchestration_backend_request(
                &hook_state,
                "session-start-enroll-during-restart",
                "run.create",
                run_body,
            ),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !hook.is_finished(),
        "enrollment should still be waiting for the pending restart to publish its binding"
    );

    publish_and_commit_restart(&state, &operation_id, &target_authority).await;

    let receipt = hook
        .await
        .unwrap()
        .expect("enrollment should succeed once restart publishes");
    assert_eq!(receipt["method"], "run.create");
    assert!(receipt["receipt"]["context"]["target"]["dispatchId"].is_string());
    assert!(
        state
            .store
            .inspect_orchestration_dispatch_session(&target_session)
            .await
            .unwrap()
            .target
            .is_some()
    );
}

/// When the restarting Agent already had an active inbox on its source
/// Session, a `SessionStart` hook's `dispatch.context.get` arriving before the
/// restart commits waits for the commit's rebind and receives the rebound
/// inbox directly instead of creating a conflicting Run (#1371).
#[tokio::test]
async fn session_start_context_lookup_waits_for_pending_restart_rebind() {
    let (_root, state) = restart_observation_fixture().await;
    let created = invoke_orchestration(
        &state,
        "enroll-source-before-restart",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let original_target = created["receipt"]["context"]["target"].clone();

    let (operation_id, target_authority, _run_body, target_session) =
        pending_native_restart_in_source_stopped(&state, "restart-context-race-1").await;

    let hook_state = Arc::clone(&state);
    let hook_session = target_session.clone();
    let hook = tokio::spawn(async move {
        dispatch(
            &hook_state,
            &orchestration_backend_request(
                &hook_state,
                "session-start-context-during-restart",
                "dispatch.context.get",
                json!({"schemaVersion": 1, "session": hook_session}),
            ),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !hook.is_finished(),
        "context lookup should wait for the pending restart to commit and rebind"
    );

    // The published target has no inbox until the commit rebinds it.
    publish_restart_target(&state, &operation_id, &target_authority).await;
    assert!(
        state
            .store
            .has_pending_native_transition_for_session(&target_session)
            .await
            .unwrap(),
        "a started target is pending until its restart commits"
    );
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !hook.is_finished(),
        "context lookup should wait between the target's start and the commit"
    );
    commit_restart(&state, &operation_id, &target_authority).await;
    assert!(
        !state
            .store
            .has_pending_native_transition_for_session(&target_session)
            .await
            .unwrap()
    );

    let context = hook
        .await
        .unwrap()
        .expect("context lookup should resolve the rebound inbox once committed");
    assert_eq!(
        context["receipt"]["target"]["dispatchId"],
        original_target["dispatchId"]
    );
}

/// A truly unbound Session fails promptly without waiting; a restart that
/// stops in `RepairRequired` wakes and fails promptly; and a stalled
/// `SourceStopped` transition stops waiting once the bounded cap expires (#1371).
#[tokio::test]
async fn session_start_wait_returns_promptly_when_unbound_failed_or_capped() {
    let (_root, state) = restart_observation_fixture().await;

    let (unbound_body, unbound_session) = live_unbound_session(&state).await;
    assert!(
        !wait_for_pending_native_transition_publish(
            &state,
            &unbound_session,
            PENDING_TRANSITION_BINDING_WAIT,
        )
        .await,
        "a truly unbound session must not enter the transition wait loop"
    );
    let error = dispatch(
        &state,
        &orchestration_backend_request(&state, "unbound-prompt", "run.create", unbound_body),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.details.as_ref().unwrap()["reasonCode"],
        "session_agent_binding_missing"
    );

    let (operation_id, target_authority, run_body, target_session) =
        pending_native_restart_in_source_stopped(&state, "restart-repair-race-1").await;

    // A stalled SourceStopped transition still respects a strict bounded cap.
    let cap_started = std::time::Instant::now();
    assert!(
        wait_for_pending_native_transition_publish(
            &state,
            &target_session,
            Duration::from_millis(80),
        )
        .await
    );
    assert!(
        cap_started.elapsed() >= Duration::from_millis(70)
            && cap_started.elapsed() < PENDING_TRANSITION_BINDING_WAIT,
        "bounded wait cap should expire without hanging, elapsed {:?}",
        cap_started.elapsed()
    );

    // If the restart fails to RepairRequired before publishing, a waiting
    // `run.create` wakes on the runtime change and returns missing binding.
    let hook_state = Arc::clone(&state);
    let hook = tokio::spawn(async move {
        dispatch(
            &hook_state,
            &orchestration_backend_request(
                &hook_state,
                "session-start-enroll-repair-required",
                "run.create",
                run_body,
            ),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 2,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                replacement_authority:
                    dure_app::AgentRuntimeReplacementAuthorityUpdateV1::Replace { authority: None },
                failure: dure_app::AgentRuntimeTargetFailureV1 {
                    kind: dure_app::AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    provider_code: "fixture_target_failed".into(),
                    check: None,
                },
            },
            advanced_at_ms: 1_020,
        })
        .await
        .unwrap();
    let repair_announced = std::time::Instant::now();
    crate::agent_runtime_changes::announce(&state, &target_authority.binding.agent_id).await;

    let error = hook.await.unwrap().unwrap_err();
    assert_eq!(error.code, "orchestration_generation_conflict");
    assert_eq!(
        error.details.as_ref().unwrap()["reasonCode"],
        "session_agent_binding_missing"
    );
    assert!(
        repair_announced.elapsed() < PENDING_TRANSITION_BINDING_WAIT,
        "failed restart should wake waiting hook before full timeout, elapsed {:?}",
        repair_announced.elapsed()
    );
}
