use super::*;

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod ended_chat;
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
mod resume_wait;

struct DeterministicCodexRecoveryRuntime {
    store: Arc<SqliteDomainStore>,
    attach_count: Arc<AtomicUsize>,
}

impl structured_provider_runtime::StructuredProviderRuntime for DeterministicCodexRecoveryRuntime {
    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    /// Only automatic recovery's: a recover asks for `resume_existing`.
    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn resume_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        let store = Arc::clone(&self.store);
        let attach_count = Arc::clone(&self.attach_count);
        let binding = binding.clone();
        Box::pin(async move {
            attach_count.fetch_add(1, Ordering::SeqCst);
            store
                .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    expected_binding_revision: binding.binding_revision,
                    source: binding.runtime.clone(),
                    source_execution_profile: binding.execution_profile.clone(),
                    target: AgentProviderRuntimeFenceV1 {
                        runtime_generation: "runtime-codex-recovered".into(),
                        provider_epoch: "provider-codex-recovered".into(),
                    },
                    target_execution_profile: binding.execution_profile.clone(),
                    provider_conversation_ref: binding.provider_conversation_ref.clone(),
                    replaced_at_ms: binding.updated_at_ms + 1,
                    target_provider_id: None,
                })
                .await
                .map_err(|_| CountingStructuredRuntime::unavailable())
        })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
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
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
}

fn recovery_binding(
    agent_id: AgentIdV1,
    execution_profile: AgentExecutionProfileV1,
) -> AgentInteractionBindingV1 {
    AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-codex-recovery")
            .unwrap(),
        agent_id,
        provider_id: ProviderIdV1::new("codex").unwrap(),
        execution_profile,
        provider_conversation_ref: Some("conversation-codex-recovery".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-codex-dead".into(),
            provider_epoch: "provider-codex-dead".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-codex-recovery").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    }
}

async fn selected_codex_recovery_fixture(
    execution_profile: AgentExecutionProfileV1,
) -> (
    TempDir,
    ServiceState,
    AgentInteractionBindingV1,
    Arc<AtomicUsize>,
) {
    codex_conversation_fixture(
        AgentInteractionProfileV1::StructuredProtocol,
        execution_profile,
    )
    .await
}

/// A Codex Agent on `interaction_profile` with a conversation: its current
/// one on chat, the one it had before in a terminal.
async fn codex_conversation_fixture(
    interaction_profile: AgentInteractionProfileV1,
    execution_profile: AgentExecutionProfileV1,
) -> (
    TempDir,
    ServiceState,
    AgentInteractionBindingV1,
    Arc<AtomicUsize>,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (binding, attach_count) =
        codex_conversation_on(&mut state, interaction_profile, execution_profile).await;
    (root, state, binding, attach_count)
}

/// `codex_conversation_fixture` in `state`.
async fn codex_conversation_on(
    state: &mut ServiceState,
    interaction_profile: AgentInteractionProfileV1,
    execution_profile: AgentExecutionProfileV1,
) -> (AgentInteractionBindingV1, Arc<AtomicUsize>) {
    let agent_id = AgentIdV1::new("agent-codex-recovery").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Codex recovery".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile,
            execution_profile: execution_profile.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let binding = recovery_binding(agent_id, execution_profile);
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
            Arc::new(DeterministicCodexRecoveryRuntime {
                store: Arc::clone(&state.store),
                attach_count: Arc::clone(&attach_count),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    (binding, attach_count)
}

fn recovery_request(
    state: &ServiceState,
    expected_binding: &AgentInteractionBindingV1,
) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "agent-conversation-recover-1".into(),
        operation: "agent_conversation.recover".into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: BACKEND_ID.into(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities: Vec::new(),
        },
        body: json!({
            "schemaVersion": 1,
            "expectedBinding": expected_binding,
        }),
        connection: None,
        input_origin: None,
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn exact_codex_recovery_rotates_one_dead_runtime_generation() {
    let (_root, state, expected, attach_count) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;

    let response = dispatch(&state, &recovery_request(&state, &expected))
        .await
        .unwrap();
    let recovered: AgentInteractionBindingV1 =
        serde_json::from_value(response["binding"].clone()).unwrap();

    assert_eq!(attach_count.load(Ordering::SeqCst), 1);
    assert_eq!(recovered.binding_revision, expected.binding_revision + 1);
    assert_eq!(
        recovered.runtime.runtime_generation,
        "runtime-codex-recovered"
    );
    assert_eq!(
        state
            .store
            .agent_interaction_for_agent(&expected.agent_id)
            .await
            .unwrap(),
        Some(recovered)
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_projection_needs_no_native_restart_journal() {
    let (_root, state, binding, _) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    std::fs::write(
        state.hmux_identity.discovery_root.join(".recovery"),
        "broken",
    )
    .unwrap();
    let mut inspect = recovery_request(&state, &binding);
    inspect.operation = "agent_runtime.projection.inspect".into();
    inspect.body = json!({ "schemaVersion": 1, "agentId": binding.agent_id });
    let observed = dispatch(&state, &inspect).await.unwrap();
    assert_eq!(observed["state"], "stable");
    assert!(observed.get("pendingNativeRehost").is_none());
}

/// `dure runs resume` sends the binding the runtime projection reported as
/// recover's exact fence, and requires the capability saying that recover
/// relaunches a provider that ended.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_projected_chat_binding_fences_a_recover_that_requires_provider_exit() {
    let (_root, state, expected, attach_count) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    let mut inspect = recovery_request(&state, &expected);
    inspect.request_id = "agent-runtime-projection-inspect-1".into();
    inspect.operation = "agent_runtime.projection.inspect".into();
    inspect.body = json!({ "schemaVersion": 1, "agentId": expected.agent_id });
    let observed = dispatch(&state, &inspect).await.unwrap();
    assert_eq!(observed["state"], "stable");
    let authority = &observed["receipt"]["authority"];
    assert_eq!(authority["interactionProfile"], "structured_protocol");

    let mut recover = recovery_request(&state, &expected);
    recover.body = json!({ "schemaVersion": 1, "expectedBinding": authority["binding"] });
    recover.expected.required_capabilities = vec![
        "agent_conversation.recover".into(),
        "agent_conversation.recover.provider_exit.v1".into(),
    ];
    let response = dispatch(&state, &recover).await.unwrap();
    let recovered: AgentInteractionBindingV1 =
        serde_json::from_value(response["binding"].clone()).unwrap();

    assert_eq!(attach_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        recovered.interaction_session_id,
        expected.interaction_session_id
    );
    assert_ne!(recovered.runtime, expected.runtime);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn stale_credential_recovery_never_reaches_the_provider_process() {
    let current_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-current".into(),
        credential_generation: Some("credential-current".into()),
    };
    let (_root, state, current, attach_count) =
        selected_codex_recovery_fixture(current_profile).await;
    let mut stale = current.clone();
    stale.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-stale".into(),
        credential_generation: Some("credential-stale".into()),
    };

    let error = dispatch(&state, &recovery_request(&state, &stale))
        .await
        .unwrap_err();

    assert_eq!(error.code, "agent_conversation_conflict");
    assert_eq!(attach_count.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .agent_interaction_for_agent(&current.agent_id)
            .await
            .unwrap(),
        Some(current)
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn exact_recovery_queued_behind_a_credential_switch_has_zero_provider_effects() {
    let (_root, state, expected, attach_count) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    let state = Arc::new(state);
    let guard = state.agent_operations.acquire(&expected.agent_id).await;
    let request = recovery_request(&state, &expected);
    let recovery = {
        let state = Arc::clone(&state);
        tokio::spawn(async move { dispatch(&state, &request).await })
    };
    let source = state
        .store
        .agent_runtime_selection(&expected.agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("credential-switch-before-recovery").unwrap(),
            idempotency_key: "credential-switch-before-recovery-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: expected.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                expected.provider_conversation_ref.as_deref().unwrap(),
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-next".into(),
                credential_generation: Some("credential-next".into()),
            },
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    drop(guard);

    let error = recovery.await.unwrap().unwrap_err();

    assert_eq!(error.code, "agent_conversation_conflict");
    assert_eq!(attach_count.load(Ordering::SeqCst), 0);
}

/// A provider that records the input of each turn it starts, and the
/// runtime generation it started on.
#[derive(Default)]
pub(super) struct RecordingCommands {
    pub(super) inputs: StdMutex<Vec<String>>,
    started_on: StdMutex<Vec<String>>,
    /// Set for a provider that takes input into its running turn, which
    /// `steered` then records.
    steers: std::sync::atomic::AtomicBool,
    steered: StdMutex<Vec<String>>,
    /// Set for a provider that has no Stop at all.
    cannot_stop: std::sync::atomic::AtomicBool,
}

impl crate::agent_conversation::AgentProviderCommands for RecordingCommands {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a dure_app::AgentStartTurnIntentV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        self.inputs.lock().unwrap().push(intent.input.clone());
        self.started_on
            .lock()
            .unwrap()
            .push(binding.runtime.runtime_generation.clone());
        Box::pin(async { Ok(json!({ "accepted": true })) })
    }

    fn steers(&self) -> bool {
        self.steers.load(Ordering::SeqCst)
    }

    fn steer_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a dure_app::AgentStartTurnIntentV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        self.steered.lock().unwrap().push(intent.input.clone());
        Box::pin(async { Ok(json!({ "accepted": true })) })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("no request is pending") })
    }

    fn stops(&self) -> bool {
        !self.cannot_stop.load(Ordering::SeqCst)
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
        // A provider that froze never acts on a Stop, and one that has none
        // refuses it.
        Box::pin(async {
            Err(crate::agent_conversation::AgentProviderCommandErrorV1::new(
                "provider_unresponsive",
                "the provider did not answer the Stop",
            ))
        })
    }
}

/// A structured runtime whose `attach_existing` keeps a live provider and
/// relaunches a gone one on a new runtime generation, as the Claude and
/// Codex runtimes do. A switch to chat launches the conversation's provider
/// the same way. While `credential_unavailable` is set, a relaunch is
/// refused the way a missing account is; clearing it is signing in again.
pub(super) struct RelaunchingRuntime {
    state_store: Arc<SqliteDomainStore>,
    registry: Arc<crate::agent_conversation_api::AgentConversationRuntimeRegistry>,
    pub(super) commands: Arc<RecordingCommands>,
    kept_live: AtomicUsize,
    relaunch_attempts: AtomicUsize,
    failed_launches: AtomicUsize,
    credential_unavailable: AtomicBool,
    /// Whether that login is refused only after the relaunch wrote the
    /// conversation's new binding, as Codex's runtime does for a provider
    /// that is gone. Claude's checks the login first.
    login_checked_after_relaunch: AtomicBool,
    /// The conversations it says an older build's host runs (#2553), or
    /// `None` when it says no such host is left.
    on_older_hosts: std::sync::Mutex<Option<Vec<AgentInteractionBindingV1>>>,
    /// Each move mark, in order: true when a move begins, false when it ends.
    move_marks: std::sync::Mutex<Vec<bool>>,
    /// Whether the next stop is refused, as the Host refuses a busy Query.
    refuse_next_stop: AtomicBool,
    /// Whether the next stop fails and says nothing of the source, as when
    /// the older Host does not answer.
    fail_next_stop: AtomicBool,
    /// Whether a relaunch fails with nothing started, as the Claude runtime
    /// reports a sign-in that is gone: the start then needs repair.
    start_needs_repair: AtomicBool,
    /// Whether a relaunch is refused once it wrote the conversation's new
    /// binding, as Claude's runtime refuses a host attach that failed.
    recovery_required: AtomicBool,
    /// Whether nothing proves that a provider no longer registered has ended.
    end_unproven: AtomicBool,
    /// Reached once a stop has stopped the provider: a test's way into the
    /// gap between a stop and the start.
    stop_gate: StepGate,
    /// Reached before a relaunch writes the conversation's new binding.
    relaunch_gate: StepGate,
}

/// A step of the runtime that a test can hold.
#[derive(Default)]
struct StepGate {
    held: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    reached: tokio::sync::Notify,
}

impl StepGate {
    /// Holds the step's next run until the returned sender lets it go.
    fn hold(&self) -> tokio::sync::oneshot::Sender<()> {
        let (let_go, held) = tokio::sync::oneshot::channel();
        *self.held.lock().unwrap() = Some(held);
        let_go
    }

    /// Waits until the held step is reached.
    async fn reached(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(10), self.reached.notified())
            .await
            .expect("the held step was never reached");
    }

    /// The step itself: waits here while a test holds it.
    async fn pass(&self) {
        let held = self.held.lock().unwrap().take();
        if let Some(held) = held {
            self.reached.notify_one();
            let _ = held.await;
        }
    }
}

impl RelaunchingRuntime {
    fn sign_in(&self) {
        self.credential_unavailable.store(false, Ordering::SeqCst);
    }

    async fn relaunch(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<
        AgentInteractionBindingV1,
        structured_provider_runtime::StructuredProviderRuntimeErrorV1,
    > {
        let attempt = self.relaunch_attempts.fetch_add(1, Ordering::SeqCst) + 1;
        self.relaunch_gate.pass().await;
        if self.start_needs_repair.load(Ordering::SeqCst) {
            return Err(
                structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                    "relaunching_runtime_signed_out",
                )
                .without_target(),
            );
        }
        let login_refused = || {
            structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                "relaunching_runtime_credential_unavailable",
            )
        };
        let signed_out = self.credential_unavailable.load(Ordering::SeqCst);
        let checked_after = self.login_checked_after_relaunch.load(Ordering::SeqCst);
        if signed_out && !checked_after {
            return Err(login_refused());
        }
        let relaunched = self
            .state_store
            .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                expected_binding_revision: binding.binding_revision,
                source: binding.runtime.clone(),
                source_execution_profile: binding.execution_profile.clone(),
                target: AgentProviderRuntimeFenceV1 {
                    runtime_generation: format!("runtime-relaunched-{attempt}"),
                    provider_epoch: format!("provider-relaunched-{attempt}"),
                },
                target_execution_profile: binding.execution_profile.clone(),
                provider_conversation_ref: binding.provider_conversation_ref.clone(),
                // Now, as a real relaunch is: a turn it cuts off is told of
                // for an hour after (#3099).
                replaced_at_ms: crate::now_ms().unwrap(),
                target_provider_id: None,
            })
            .await
            .map_err(|_| CountingStructuredRuntime::unavailable())?;
        if signed_out {
            return Err(login_refused());
        }
        if self.recovery_required.load(Ordering::SeqCst) {
            return Err(
                structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                    "relaunching_runtime_host_attach_failed",
                )
                .with_detail(Some("host attach failed".into())),
            );
        }
        if attempt <= self.failed_launches.load(Ordering::SeqCst) {
            return Err(crate::managed_provider_connection::launch_failed()
                .with_detail(Some(format!("thread/resume refused attempt {attempt}")))
                .after_relaunch(&relaunched));
        }
        // Up: each structured provider records its session start before its
        // commands are there to call.
        self.state_store
            .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: relaunched.interaction_session_id.clone(),
                event: dure_app::AgentProviderEventIdentityV1 {
                    runtime: relaunched.runtime.clone(),
                    sequence: 1,
                },
                source_fingerprint: "session-started".into(),
                mutations: vec![
                    crate::provider_timeline_journal::session_start(&relaunched.runtime).unwrap(),
                ],
                recorded_at_ms: crate::now_ms().unwrap(),
            })
            .await
            .map_err(|_| CountingStructuredRuntime::unavailable())?;
        self.registry
            .register(relaunched.clone(), self.commands.clone())
            .map_err(|_| CountingStructuredRuntime::unavailable())?;
        Ok(relaunched)
    }
}

impl structured_provider_runtime::StructuredProviderRuntime for RelaunchingRuntime {
    fn conversations_on_older_hosts(
        &self,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        '_,
        Option<Vec<AgentInteractionBindingV1>>,
    > {
        let conversations = self.on_older_hosts.lock().unwrap().clone();
        Box::pin(async move { Ok(conversations) })
    }

    fn mark_moving(&self, _binding: &AgentInteractionBindingV1, moving: bool) {
        self.move_marks.lock().unwrap().push(moving);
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
        Box::pin(async move {
            if self.registry.resolve(binding).is_ok() {
                self.kept_live.fetch_add(1, Ordering::SeqCst);
                return Ok(binding.clone());
            }
            self.relaunch(binding).await
        })
    }

    fn open_replacement<'a>(
        &'a self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async move {
            let binding = self
                .state_store
                .agent_interaction_for_agent(&request.agent_id)
                .await
                .ok()
                .flatten()
                .ok_or_else(CountingStructuredRuntime::unavailable)?;
            match self.relaunch(&binding).await {
                // A transition whose new process failed to attach hands
                // its exact, stopped binding to the repair journal.
                Err(error) if error.failed_relaunch.is_some() => {
                    let failed = self
                        .state_store
                        .agent_interaction_for_agent(&request.agent_id)
                        .await
                        .unwrap()
                        .unwrap();
                    Err(structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired,
                        crate::managed_structured_runtime::RECOVERY_REQUIRED,
                    ).with_detail(error.detail).with_failed_binding(failed))
                }
                result => result,
            }
        })
    }

    /// Hibernation stops the provider: its commands leave the registry.
    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            if self.refuse_next_stop.swap(false, Ordering::SeqCst) {
                return Err(
                    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy,
                        "relaunching_runtime_source_busy",
                    ),
                );
            }
            if self.fail_next_stop.swap(false, Ordering::SeqCst) {
                return Err(
                    structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::StopFailed,
                        "relaunching_runtime_stop_unanswered",
                    ),
                );
            }
            let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
                &transition.intent.source_authority
            else {
                return Err(CountingStructuredRuntime::unavailable());
            };
            self.registry
                .retire(&binding.interaction_session_id, &binding.runtime)
                .map_err(|_| CountingStructuredRuntime::unavailable())?;
            self.stop_gate.pass().await;
            Ok(())
        })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn source_driver<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        structured_provider_runtime::SourceDriver,
    > {
        use structured_provider_runtime::SourceDriver;
        Box::pin(async move {
            Ok(if self.registry.resolve(binding).is_ok() {
                SourceDriver::Running
            } else if self.end_unproven.load(Ordering::SeqCst) {
                SourceDriver::Unknown
            } else {
                SourceDriver::Ended
            })
        })
    }

    /// Only a provider that already ended is retired here.
    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async move {
            if self.registry.resolve(binding).is_ok()
                || self.fail_next_stop.swap(false, Ordering::SeqCst)
            {
                return Err(CountingStructuredRuntime::unavailable());
            }
            Ok(crate::structured_provider_runtime::StructuredStop::fixture())
        })
    }
}

/// A headless Chat Agent (no client subscribed) whose provider is live, with
/// the backend's runtime recovery and conversation loops running.
pub(super) async fn headless_chat_fixture(
    credential_unavailable: bool,
) -> (
    TempDir,
    Arc<ServiceState>,
    AgentInteractionBindingV1,
    Arc<RelaunchingRuntime>,
    Vec<tokio::task::JoinHandle<()>>,
) {
    let (root, state, binding, _) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    let (state, runtime, loops) = run_headless_chat(state, &binding, credential_unavailable).await;
    (root, state, binding, runtime, loops)
}

/// Serves `binding`'s Chat from a live `RelaunchingRuntime` with no client
/// subscribed, with the backend's runtime recovery and conversation loops
/// running.
async fn run_headless_chat(
    mut state: ServiceState,
    binding: &AgentInteractionBindingV1,
    credential_unavailable: bool,
) -> (
    Arc<ServiceState>,
    Arc<RelaunchingRuntime>,
    Vec<tokio::task::JoinHandle<()>>,
) {
    let runtime = use_relaunching_runtime(&mut state, binding, credential_unavailable);
    state
        .agent_conversation_runtimes
        .register(binding.clone(), runtime.commands.clone())
        .unwrap();
    // Codex has a chat runtime here, so its Agents can hibernate and wake.
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let state = Arc::new(state);
    let loops = spawn_conversation_loops(&state);
    // Startup recovery finds the provider live and keeps it.
    eventually(async || runtime.kept_live.load(Ordering::SeqCst) > 0)
        .await
        .expect("startup recovery never looked at the runtime");
    (state, runtime, loops)
}

/// Serves the conversation's provider from a `RelaunchingRuntime` that has
/// launched nothing yet.
fn use_relaunching_runtime(
    state: &mut ServiceState,
    binding: &AgentInteractionBindingV1,
    credential_unavailable: bool,
) -> Arc<RelaunchingRuntime> {
    let runtime = Arc::new(RelaunchingRuntime {
        state_store: Arc::clone(&state.store),
        registry: Arc::clone(&state.agent_conversation_runtimes),
        commands: Arc::new(RecordingCommands::default()),
        kept_live: AtomicUsize::new(0),
        relaunch_attempts: AtomicUsize::new(0),
        failed_launches: AtomicUsize::new(0),
        credential_unavailable: AtomicBool::new(credential_unavailable),
        login_checked_after_relaunch: AtomicBool::new(false),
        on_older_hosts: std::sync::Mutex::new(None),
        move_marks: std::sync::Mutex::new(Vec::new()),
        refuse_next_stop: AtomicBool::new(false),
        fail_next_stop: AtomicBool::new(false),
        start_needs_repair: AtomicBool::new(false),
        recovery_required: AtomicBool::new(false),
        end_unproven: AtomicBool::new(false),
        stop_gate: StepGate::default(),
        relaunch_gate: StepGate::default(),
    });
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(binding.provider_id.clone(), runtime.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    runtime
}

/// The backend's runtime recovery and conversation loops.
fn spawn_conversation_loops(state: &Arc<ServiceState>) -> Vec<tokio::task::JoinHandle<()>> {
    vec![
        tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(state))),
        tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
            state,
        ))),
    ]
}

/// What the Claude host does when a Query ends by itself: its commands leave
/// the registry. Then input is given to the Agent, as a child's result is:
/// with no turn running, it is queued.
async fn provider_ends_then_input_is_queued(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    input: &str,
) {
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    queue_input(state, binding, input).await;
}

async fn queue_input(state: &ServiceState, binding: &AgentInteractionBindingV1, input: &str) {
    state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-after-exit").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-after-exit")
                    .unwrap(),
                input: input.into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_failed_chat_relaunch_retries_on_the_same_conversation_and_delivers_once() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    runtime.failed_launches.store(1, Ordering::SeqCst);
    provider_ends_then_input_is_queued(&state, &binding, "continue").await;
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the retry never delivered the queued input");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(*runtime.commands.inputs.lock().unwrap(), ["continue"]);
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current.provider_conversation_ref,
        binding.provider_conversation_ref
    );
    assert_eq!(
        *runtime.commands.started_on.lock().unwrap(),
        [current.runtime.runtime_generation]
    );
    for task in loops {
        task.abort();
    }
}

async fn assert_retry_reason(state: &ServiceState, binding: &AgentInteractionBindingV1) {
    let reason = "managed_provider_launch_failed: codex: thread/resume refused attempt 2";
    assert_eq!(
        newest_session_row(state, binding).await,
        Some((
            dure_app::AgentTimelineLifecycleStateV1::SessionExited,
            Some(json!({ "reason": reason }).to_string())
        ))
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_failed_chat_relaunch_stays_parked_after_the_retry_until_resume() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    runtime.failed_launches.store(usize::MAX, Ordering::SeqCst);
    provider_ends_then_input_is_queued(&state, &binding, "continue").await;
    eventually(async || runtime.relaunch_attempts.load(Ordering::SeqCst) >= 2)
        .await
        .expect("no automatic retry");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
    assert_retry_reason(&state, &binding).await;
    runtime.failed_launches.store(0, Ordering::SeqCst);
    let parked = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    dispatch(&state, &recovery_request(&state, &parked))
        .await
        .unwrap();
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("explicit Resume did not release the queue");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 3);
    assert_eq!(*runtime.commands.inputs.lock().unwrap(), ["continue"]);
    for task in loops {
        task.abort();
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_parked_chat_whose_resume_needs_sign_in_keeps_its_timed_check() {
    for rotated in [false, true] {
        let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
        runtime.failed_launches.store(2, Ordering::SeqCst);
        provider_ends_then_input_is_queued(&state, &binding, "continue").await;
        eventually(async || runtime.relaunch_attempts.load(Ordering::SeqCst) >= 2)
            .await
            .expect("no automatic retry");
        // Let the failed worker finish and the queue observe the park.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let parked = state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        runtime.credential_unavailable.store(true, Ordering::SeqCst);
        runtime
            .login_checked_after_relaunch
            .store(rotated, Ordering::SeqCst);
        dispatch(&state, &recovery_request(&state, &parked))
            .await
            .unwrap_err();
        let current = state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.runtime != parked.runtime, rotated);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 3);
        runtime.sign_in();
        eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
            .await
            .expect("the new login never released the queue");
        assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 4);
        for task in loops {
            task.abort();
        }
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn queued_work_does_not_repeat_a_refused_stop_or_retry_a_missing_folder() {
    use structured_provider_runtime::StructuredProviderRuntimeErrorKindV1 as Kind;
    for kind in [Kind::StopFailed, Kind::RequestInvalid] {
        let (_root, mut state, binding, _) =
            selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
        let count = Arc::new(AtomicUsize::new(0));
        let mut runtimes =
            structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
        runtimes
            .register(
                binding.provider_id.clone(),
                Arc::new(CountingStructuredRuntime {
                    supports_new_sessions: true,
                    attach_count: count.clone(),
                    attach_error: Some(kind),
                }),
            )
            .unwrap();
        state.structured_runtimes = Arc::new(runtimes);
        let state = Arc::new(state);
        let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
        eventually(async || count.load(Ordering::SeqCst) > 0)
            .await
            .unwrap();
        let guard = state.agent_operations.acquire(&binding.agent_id).await;
        drop(guard);
        crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(600)).await;
        tokio::time::resume();
        state.agent_runtime_recovery_wake.notify_one();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1, "{kind:?}");
        recovery.abort();
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn queued_input_relaunches_a_headless_chat_whose_provider_ended() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    provider_ends_then_input_is_queued(&state, &binding, "continue the work").await;

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the queued input never reached a relaunched provider");
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["continue the work"]
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.runtime.runtime_generation, "runtime-relaunched-1");
    assert_eq!(
        current.provider_conversation_ref,
        binding.provider_conversation_ref
    );
    // It ended at rest, so the message is what started it.
    assert_eq!(last_start(&state, &binding.agent_id).await.0, "message");
    for task in loops {
        task.abort();
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn schedule_prune_accepts_a_single_proven_update_but_not_an_unknown_earlier_change() {
    use crate::agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate_locked};
    use dispatch_stop_tests::schedule_prune::{cleanup, register_chat};
    let (root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    for task in loops {
        task.abort();
    }
    session_started(&state, &binding).await;
    let agent = &binding.agent_id;
    register_chat(&root, &state, agent).await;
    let initial = cleanup(&state).await;
    assert!(initial["revision"].is_string(), "{initial}");
    assert!(
        crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding)
            .await
            .unwrap()
    );
    assert_eq!(last_start(&state, agent).await.0, "update");
    let fact = cleanup(&state).await;
    assert!(fact["revision"].is_string(), "{fact}");
    assert_ne!(fact["revision"], initial["revision"]);

    // Drive another update without waiting five minutes for the next idle scan.
    let body: HibernateBodyV1 = serde_json::from_value(json!({
        "schemaVersion": 1, "agentId": agent, "expectedSourceRevision": 2, "wakeAfterStop": true,
    }))
    .unwrap();
    {
        let _guard = state.agent_operations.acquire(agent).await;
        hibernate_locked(
            &state,
            "second-update",
            body,
            dure_app::AgentStartCauseV1::Update,
        )
        .await
        .unwrap();
    }
    assert_eq!(last_start(&state, agent).await.0, "update");
    assert_eq!(
        state
            .store
            .agent_runtime_selection(agent)
            .await
            .unwrap()
            .unwrap()
            .revision,
        3
    );
    assert_eq!(cleanup(&state).await["reason"], "history");
}

/// A quiet Chat that an older build's host still runs moves to this build
/// at once (#2553): stopped and started again in one guarded restart, on
/// the same conversation, marked as moving while it does. Asked again right after,
/// it stays: the move counts as activity, and it is quiet for less than
/// five minutes.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_quiet_chat_on_an_older_host_moves_at_once() {
    use crate::agent_runtime_transition_apply::deferred::idle::{IdleRule, Look};
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    *runtime.on_older_hosts.lock().unwrap() = Some(vec![binding.clone()]);
    for task in loops {
        task.abort();
    }
    let mut backoff = crate::chat_host_move::Backoff::default();

    assert!(crate::chat_host_move::scan(&state, &mut backoff).await);

    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(*runtime.move_marks.lock().unwrap(), [true, false]);
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(current.runtime, binding.runtime);
    assert_eq!(
        current.provider_conversation_ref,
        binding.provider_conversation_ref
    );
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
    assert_eq!(last_start(&state, &binding.agent_id).await.0, "update");
    // Nobody used it: it has been idle since its newest row, not since the
    // move (#3928).
    let rule = IdleRule {
        after: std::time::Duration::from_secs(24 * 60 * 60),
        revision: 0,
        scheduled: false,
    };
    let look = crate::schedule_runtime::conversation::look(&state, &binding.agent_id, rule).await;
    assert!(
        matches!(&look, Ok(Look::Held(Some(idle), _)) if *idle >= rule.after),
        "{look:?}"
    );
    // The older Host still lists the Chat it ran: it is gone from there.
    assert!(crate::chat_host_move::scan(&state, &mut backoff).await);
    let again = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &current)
        .await
        .unwrap();
    assert!(!again);
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
}

/// The move's loop ends for good once no older build's Host is left, and
/// doesn't go on at all when there is none as the backend starts: those
/// Hosts all started before this backend, so none comes back (#2553).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_move_loop_ends_once_no_older_host_is_left() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    for task in loops {
        task.abort();
    }

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        crate::chat_host_move::run_loop(Arc::clone(&state)),
    )
    .await
    .expect("the loop went on with no older Host");

    *runtime.on_older_hosts.lock().unwrap() = Some(vec![binding.clone()]);
    let mut backoff = crate::chat_host_move::Backoff::default();
    assert!(crate::chat_host_move::scan(&state, &mut backoff).await);
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    // That Host ran nothing more, and exited.
    *runtime.on_older_hosts.lock().unwrap() = None;
    assert!(!crate::chat_host_move::scan(&state, &mut backoff).await);
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        crate::chat_host_move::run_loop(Arc::clone(&state)),
    )
    .await
    .expect("the loop went on once the older Host was gone");
}

/// The conversation's provider session is up, as a Chat's first launch
/// records it.
async fn session_started(state: &ServiceState, binding: &AgentInteractionBindingV1) {
    let cursor = state
        .agent_conversations
        .service()
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap();
    state
        .agent_conversations
        .service()
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: cursor.committed_through_sequence + 1,
            },
            source_fingerprint: "session-started".into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::StartSession {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("session-started").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::SessionReady,
                        detail: None,
                    },
                    created_at_ms: binding.updated_at_ms,
                },
            }],
            recorded_at_ms: binding.updated_at_ms,
        })
        .await
        .unwrap();
}

/// The newest session row of the Agent's conversation: its state and detail.
/// None also when a relaunch replaces the runtime between the two reads.
async fn newest_session_row(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<(dure_app::AgentTimelineLifecycleStateV1, Option<String>)> {
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &current, 128)
        .await
        .unwrap()?;
    page.rows.iter().rev().find_map(|row| match &row.item.body {
        dure_app::AgentTimelineItemBodyV1::Lifecycle {
            state:
                state @ (dure_app::AgentTimelineLifecycleStateV1::SessionReady
                | dure_app::AgentTimelineLifecycleStateV1::SessionExited),
            detail,
        } => Some((state.clone(), detail.clone())),
        _ => None,
    })
}

/// A move whose start fails in a way recovery retries, as when the runtime
/// can't say whether the start began, leaves the Chat reading as stopped, as
/// any Chat that stopped (#2553): the row the move withheld is written after
/// all, with the reason. The store granted the start with the stop, so
/// recovery finishes the move once it can start, here or in the next
/// backend.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_move_whose_start_fails_reads_as_stopped_until_recovery_finishes_it() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    for task in loops {
        task.abort();
    }
    runtime.credential_unavailable.store(true, Ordering::SeqCst);

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;

    assert!(moved.is_err(), "{moved:?}");
    let (session, detail) = newest_session_row(&state, &binding).await.unwrap();
    assert_eq!(
        session,
        dure_app::AgentTimelineLifecycleStateV1::SessionExited
    );
    assert!(
        detail
            .as_deref()
            .is_some_and(|detail| detail.contains("chat_move_failed:")),
        "{detail:?}"
    );
    let woken = state
        .store
        .active_agent_runtime_transition(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert!(woken.permits_target_effects(), "{:?}", woken.state);
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(&binding.agent_id),
        "recovery finishes the move"
    );

    // Signed in again, as the next backend's recovery finds it.
    runtime.sign_in();
    let loops = spawn_conversation_loops(&state);
    eventually(async || {
        matches!(
            crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id).await,
            Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. })
        )
    })
    .await
    .expect("recovery never finished the move");
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(current.runtime, binding.runtime);
    assert_eq!(
        current.provider_conversation_ref,
        binding.provider_conversation_ref
    );
    for task in loops {
        task.abort();
    }
}

/// A move whose start fails with nothing started, as the Claude runtime
/// reports a sign-in that is gone, leaves the Chat reading as stopped, with
/// the reason (#2553): its start needs repair, as for any restart.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_move_whose_start_needs_repair_reads_as_stopped() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    for task in loops {
        task.abort();
    }
    runtime.start_needs_repair.store(true, Ordering::SeqCst);

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;

    assert!(moved.is_err(), "{moved:?}");
    let (session, detail) = newest_session_row(&state, &binding).await.unwrap();
    assert_eq!(
        session,
        dure_app::AgentTimelineLifecycleStateV1::SessionExited
    );
    assert!(
        detail
            .as_deref()
            .is_some_and(|detail| detail.contains("chat_move_failed:")),
        "{detail:?}"
    );
    let transition = state
        .store
        .active_agent_runtime_transition(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.state,
        dure_app::AgentRuntimeTransitionStateV1::RepairRequired
    );
}

/// A move whose stop fails and says nothing of the Chat, as when the older
/// Host does not answer, writes no row (#2553): its Query may still run
/// there, and its own end writes the row once recovery's stop goes through.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_move_whose_stop_fails_writes_no_row() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    for task in loops {
        task.abort();
    }
    runtime.fail_next_stop.store(true, Ordering::SeqCst);

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;

    assert!(moved.is_err(), "{moved:?}");
    assert_eq!(
        newest_session_row(&state, &binding).await.unwrap().0,
        dure_app::AgentTimelineLifecycleStateV1::SessionReady
    );
    let transition = state
        .store
        .active_agent_runtime_transition(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.state,
        dure_app::AgentRuntimeTransitionStateV1::Admitted
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    let loops = spawn_conversation_loops(&state);
    eventually(async || {
        matches!(
            crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id).await,
            Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. })
        )
    })
    .await
    .expect("recovery never finished the move");
    for task in loops {
        task.abort();
    }
}

/// A move the backend's end cut off between the stop and the start leaves
/// a Chat that stopped while its conversation reads as running: the next
/// backend writes the withheld row as it starts, once, and its recovery
/// starts the Chat (#2553).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_move_cut_off_by_the_backends_end_reads_as_stopped_in_the_next() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    for task in loops {
        task.abort();
    }
    // The move's restart, its start failing once, and no backend left to
    // write the row.
    runtime.credential_unavailable.store(true, Ordering::SeqCst);
    let restarted = hibernate(
        &state,
        "cut-off-move",
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
            expected_source_revision: 1,
            wake_after_stop: true,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: None,
        },
    )
    .await;
    assert!(
        restarted.is_err(),
        "the start failed, so the restart answers an error"
    );
    assert_eq!(
        newest_session_row(&state, &binding).await.unwrap().0,
        dure_app::AgentTimelineLifecycleStateV1::SessionReady
    );

    crate::chat_host_move::settle_interrupted_moves(&state)
        .await
        .unwrap();
    crate::chat_host_move::settle_interrupted_moves(&state)
        .await
        .unwrap();

    let (session, detail) = newest_session_row(&state, &binding).await.unwrap();
    assert_eq!(
        session,
        dure_app::AgentTimelineLifecycleStateV1::SessionExited
    );
    assert!(
        detail
            .as_deref()
            .is_some_and(|detail| detail.contains("chat_move_interrupted")),
        "{detail:?}"
    );
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &current, 128)
        .await
        .unwrap()
        .unwrap();
    let exits = page
        .rows
        .iter()
        .filter(|row| {
            matches!(
                row.item.body,
                dure_app::AgentTimelineItemBodyV1::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                    ..
                }
            )
        })
        .count();
    assert_eq!(exits, 1);
    runtime.sign_in();
    let loops = spawn_conversation_loops(&state);
    eventually(async || {
        matches!(
            crate::agent_runtime_projection::read_from(&state.store, &binding.agent_id).await,
            Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. })
        )
    })
    .await
    .expect("recovery never finished the move");
    for task in loops {
        task.abort();
    }
}

/// A message that comes between a move's stop and its start reaches the
/// Chat once, after the start, on the new runtime (#2553).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_in_the_middle_of_a_move_is_delivered_once_after_it() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    session_started(&state, &binding).await;
    let let_go = runtime.stop_gate.hold();
    let moving = tokio::spawn({
        let (state, runtime, binding) = (Arc::clone(&state), Arc::clone(&runtime), binding.clone());
        async move { crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await }
    });
    runtime.stop_gate.reached().await;
    queue_input(&state, &binding, "the message in the gap").await;
    let_go.send(()).unwrap();
    assert_eq!(moving.await.unwrap(), Ok(true));

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the message never reached the moved Chat");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["the message in the gap"]
    );
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(current.runtime, binding.runtime);
    assert_eq!(
        *runtime.commands.started_on.lock().unwrap(),
        std::slice::from_ref(&current.runtime.runtime_generation)
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(*runtime.move_marks.lock().unwrap(), [true, false]);
    assert_eq!(
        newest_session_row(&state, &binding).await.unwrap().0,
        dure_app::AgentTimelineLifecycleStateV1::SessionReady
    );
    for task in loops {
        task.abort();
    }
}

/// A Chat the Host refused, as when it is busy, moves on a later try
/// (#2553): each try is its own attempt, so the refused one doesn't stand in
/// for it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_move_moves_on_a_later_try() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    for task in loops {
        task.abort();
    }
    runtime.refuse_next_stop.store(true, Ordering::SeqCst);
    let refused = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    // A later minute.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding)
        .await
        .unwrap();

    assert!(moved);
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
}

/// "Keep awake" (#3928) is about resting: a restart onto this build goes ahead.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_kept_awake_still_moves_to_this_build() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    for task in loops {
        task.abort();
    }
    state
        .store
        .keep_agent_awake(&binding.agent_id, true)
        .await
        .unwrap();
    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;
    assert_eq!(moved, Ok(true));
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
}

/// A Chat with a turn running stays on the older build's host, however long
/// ago it began (#2553).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_with_a_turn_running_stays_on_the_older_host() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    for task in loops {
        task.abort();
    }
    state
        .store
        .record_agent_turn_intent(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-running").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-running")
                    .unwrap(),
                input: "a long answer".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding)
        .await
        .unwrap();

    assert!(!moved);
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    assert!(runtime.move_marks.lock().unwrap().is_empty());
}

/// A turn is running when its provider ends: the provider's commands leave
/// the registry and the conversation is told, as when a Codex provider's
/// connection ends and the backend stops it. `turn` is false for a provider
/// that ends between turns.
pub(super) async fn provider_ends(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    turn: bool,
) {
    if turn {
        state
            .store
            .record_agent_turn_intent(
                &dure_app::AgentStartTurnIntentV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    runtime: binding.runtime.clone(),
                    turn_id: dure_app::AgentTurnIdV1::new("turn-cut-off").unwrap(),
                    client_message_id: dure_app::AgentClientMessageIdV1::new("message-cut-off")
                        .unwrap(),
                    input: "a long answer".into(),
                    requested_at_ms: binding.updated_at_ms + 1,
                },
                None,
            )
            .await
            .unwrap();
    }
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    state
        .agent_conversations
        .service()
        .invalidate_runtime(binding)
        .await
        .unwrap();
}

/// A provider that ends in the middle of a turn takes no ending with it
/// (#2583). With nothing queued, the conversation loop asks runtime recovery
/// for a relaunch all the same: the relaunch closes the turn as cut off, and
/// the relaunched provider is told so once, so it goes on (#3099). Before,
/// the turn read as running until the person wrote again, and then the agent
/// waited for them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_turn_whose_provider_ended_is_cut_off_and_relaunched_without_a_message() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    provider_ends(&state, &binding, true).await;

    // The attempt counts before the store names the provider it launched, and
    // only the store says that the relaunch is done.
    let stored = async || {
        state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap()
    };
    eventually(async || stored().await.runtime != binding.runtime)
        .await
        .expect("the turn its provider left was never relaunched");
    let current = stored().await;
    assert_eq!(current.runtime.runtime_generation, "runtime-relaunched-1");
    assert_eq!(
        last_start(&state, &binding.agent_id).await.0,
        "unexpected_stop"
    );
    let page = crate::timeline_bridge_test_support::newest_page(
        state.agent_conversations.service(),
        &current,
    )
    .await;
    assert_eq!(
        crate::timeline_bridge_test_support::turn_ends(&page),
        ["TurnFailed runtime_replaced"]
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    // Told once, in a turn of its own.
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the relaunched provider was never told its turn was cut off");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let inputs = runtime.commands.inputs.lock().unwrap().clone();
    assert_eq!(
        inputs,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
          runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
          before you repeat a step that changes something. Continue where you left off."
        ]
    );
    let page = crate::timeline_bridge_test_support::newest_page(
        state.agent_conversations.service(),
        &current,
    )
    .await;
    assert!(
        page.active_turn
            .is_some_and(|turn| turn.client_message_id.as_str().starts_with("cut-turn-")),
        "the notice runs as a turn of its own"
    );
    for task in loops {
        task.abort();
    }
}

/// The person's message starts a turn. Its provider takes it, as its
/// acknowledgement says, unless `acknowledged` is false. The provider has
/// written nothing of that turn.
async fn provider_takes_a_message(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    acknowledged: bool,
) {
    let intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-taken").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("message-taken").unwrap(),
        input: "what is left to do?".into(),
        requested_at_ms: binding.updated_at_ms + 1,
    };
    state
        .store
        .record_agent_turn_intent(&intent, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    if acknowledged {
        provider_acknowledges(state, intent).await;
    }
}

/// The provider acknowledges `input`, a message or a steer it was sent.
async fn provider_acknowledges(state: &ServiceState, input: dure_app::AgentStartTurnIntentV1) {
    state
        .store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: input.interaction_session_id,
            runtime: input.runtime,
            client_message_id: input.client_message_id,
            state: dure_app::AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({ "accepted": true })),
            updated_at_ms: input.requested_at_ms,
        })
        .await
        .unwrap();
}

/// A second message joins the turn [`provider_takes_a_message`] began, and
/// the provider acknowledges it, unless `acknowledged` is false.
async fn provider_takes_a_steered_message(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    acknowledged: bool,
) {
    let steer = dure_app::AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-taken").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("message-steered").unwrap(),
        input: "and is the build green?".into(),
        requested_at_ms: binding.updated_at_ms + 2,
    };
    state
        .store
        .record_agent_steer_intent(&steer, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    if acknowledged {
        provider_acknowledges(state, steer).await;
    }
}

/// The provider's host records `body` as the next event of `binding`'s
/// runtime.
async fn host_records(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &str,
    body: dure_app::AgentTimelineItemBodyV1,
) {
    host_records_of(state, binding, item, None, body).await;
}

/// The same, as a row of `turn`: the turn and the message that began it.
async fn host_records_of(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &str,
    turn: Option<(&str, &str)>,
    body: dure_app::AgentTimelineItemBodyV1,
) {
    let service = state.agent_conversations.service();
    let cursor = service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap();
    let at = crate::now_ms().unwrap();
    service
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: cursor.committed_through_sequence + 1,
            },
            source_fingerprint: item.into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new(item).unwrap(),
                    turn_id: turn.map(|(turn, _)| dure_app::AgentTurnIdV1::new(turn).unwrap()),
                    client_message_id: turn.map(|(_, message)| {
                        dure_app::AgentClientMessageIdV1::new(message).unwrap()
                    }),
                    provider_message_id: None,
                    body,
                    created_at_ms: at,
                },
            }],
            recorded_at_ms: at,
        })
        .await
        .unwrap();
}

/// The provider's process is killed in the middle of a turn, as its host
/// says. Its commands are still registered: they leave in a later step
/// ([`provider_ends`]).
async fn host_records_the_kill(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &str,
) {
    host_records(
        state,
        binding,
        item,
        dure_app::AgentTimelineItemBodyV1::Lifecycle {
            state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
            detail: Some(r#"{"code":null,"signal":"SIGKILL"}"#.into()),
        },
    )
    .await;
}

/// The provider's process is killed in the middle of a turn, as its host
/// says, and its commands leave the registry.
async fn provider_is_killed(state: &ServiceState, binding: &AgentInteractionBindingV1, item: &str) {
    host_records_the_kill(state, binding, item).await;
    provider_ends(state, binding, false).await;
}

/// Nothing starts a provider that was killed again by itself: the person
/// presses Resume.
async fn provider_is_killed_and_resumed(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    item: &str,
) {
    provider_is_killed(state, binding, item).await;
    dispatch(state, &recovery_request(state, binding))
        .await
        .unwrap();
}

/// A provider that took the person's message and was killed before it did
/// anything with it never read the message when it had frozen first, and
/// the conversation showed it as sent (#3633). The person's Resume replaces
/// its runtime, and that replacement queues the message again: the
/// relaunched provider is given it in place of the notice that its turn was
/// cut off, as there is nothing of that turn to go on with.
///
/// A provider that ends on that message too is told of the cut, as before:
/// the message is not given a third time.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_its_provider_was_killed_before_reading_is_given_again_once() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;
    let again = dure_app::AgentClientMessageIdV1::new("message-taken-queued").unwrap();
    let heard = || runtime.commands.inputs.lock().unwrap().clone();

    provider_takes_a_message(&state, &binding, true).await;
    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let first = (
        heard(),
        runtime.relaunch_attempts.load(Ordering::SeqCst),
        state.agent_conversations.input_state(session, &again).await,
    );

    // The relaunched provider is killed in the turn the message began again.
    let relaunched = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    provider_is_killed_and_resumed(&state, &relaunched, "provider-killed-again").await;
    let told = eventually(async || heard().len() > 1).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let second = (heard(), runtime.relaunch_attempts.load(Ordering::SeqCst));
    for task in loops {
        task.abort();
    }

    given.expect("the message never reached the relaunched provider");
    assert_eq!(first.0, ["what is left to do?"]);
    assert_eq!(first.1, 1);
    assert_eq!(
        first.2.unwrap(),
        crate::agent_conversation_api::InputState::Taken,
        "the turn began with the message's second ID"
    );
    told.expect("the provider killed on the message again was never told of the cut");
    assert_eq!(
        second.0,
        [
            "what is left to do?",
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
             before you repeat a step that changes something. Continue where you left off."
        ]
    );
    assert_eq!(second.1, 2);
}

/// Another agent's message came while the person's stood unread in its turn,
/// and waited behind it. The message given again keeps its place: it runs
/// first, and the other goes on waiting for its turn (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_given_again_runs_before_input_that_was_queued_behind_it() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();

    provider_takes_a_message(&state, &binding, true).await;
    queue_input(&state, &binding, "the build is green").await;
    provider_is_killed(&state, &binding, "provider-killed").await;
    // Input waits, so the conversation may come back by itself before the
    // person's Resume, which is then refused as stale. Either one replaces
    // the runtime.
    let _ = dispatch(&state, &recovery_request(&state, &binding)).await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let first = heard();
    let behind = state
        .agent_conversations
        .input_state(
            &binding.interaction_session_id,
            &dure_app::AgentClientMessageIdV1::new("message-after-exit").unwrap(),
        )
        .await;
    for task in loops {
        task.abort();
    }

    given.expect("nothing reached the relaunched provider");
    assert_eq!(first, ["what is left to do?"]);
    assert_eq!(
        behind.unwrap(),
        crate::agent_conversation_api::InputState::Queued,
        "the input queued behind the message waits for its own turn"
    );
}

/// A second message came while the provider stood frozen in the turn the
/// person's message began, and joined that turn. Killed, the provider had
/// read neither, and the conversation showed both as sent (#3633). The
/// replacement queues both again in the order they were sent: the relaunched
/// provider is given the first, and the second waits behind it for a
/// provider that takes none in the middle of a turn.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_steered_into_a_turn_its_provider_never_read_is_given_again_behind_the_first() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();

    provider_takes_a_message(&state, &binding, true).await;
    provider_takes_a_steered_message(&state, &binding, true).await;
    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let first = heard();
    let behind = state
        .agent_conversations
        .input_state(
            &binding.interaction_session_id,
            &dure_app::AgentClientMessageIdV1::new("message-steered-queued").unwrap(),
        )
        .await;
    for task in loops {
        task.abort();
    }

    given.expect("nothing reached the relaunched provider");
    assert_eq!(first, ["what is left to do?"]);
    assert_eq!(
        behind.unwrap(),
        crate::agent_conversation_api::InputState::Queued,
        "the second message waits behind the first"
    );
}

/// The sender of `message` deleted it: Work takes back all that waits of
/// it, for each delivery (`phone_hub/personal_delivery.rs`).
async fn sender_deletes(state: &ServiceState, binding: &AgentInteractionBindingV1, message: &str) {
    let ids = crate::agent_inbox::InboxMessageIds {
        interaction_id: format!("message.{message}"),
        input_id: message.into(),
    };
    let taken_back = crate::agent_inbox::withdraw_all(state, &binding.agent_id, &ids, true);
    taken_back.await.unwrap();
}

/// A message its sender deleted while a turn held it never waits again
/// (#4937). The provider of that turn is killed before it read anything, and
/// the replacement gives back what else the turn held: a first message that
/// is gone no longer holds back the one steered in behind it. Where the turn
/// held nothing else the agent hears nothing, as of a message taken back,
/// and is not told of the cut.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_deleted_while_its_turn_held_it_is_not_given_again() {
    for (steered, deleted, given) in [
        (true, "message-taken", vec!["and is the build green?"]),
        (true, "message-steered", vec!["what is left to do?"]),
        (false, "message-taken", vec![]),
    ] {
        let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
        let heard = || runtime.commands.inputs.lock().unwrap().clone();

        provider_takes_a_message(&state, &binding, true).await;
        if steered {
            provider_takes_a_steered_message(&state, &binding, true).await;
        }
        sender_deletes(&state, &binding, deleted).await;
        provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;

        let relaunched = eventually(async || {
            runtime.relaunch_attempts.load(Ordering::SeqCst) > 0 && heard().len() >= given.len()
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let first = heard();
        let again = dure_app::AgentClientMessageIdV1::new(format!("{deleted}-queued")).unwrap();
        let conversations = &state.agent_conversations;
        let gone = conversations.input_state(&binding.interaction_session_id, &again);
        let gone = gone.await;
        let current = state.store.agent_interaction_for_agent(&binding.agent_id);
        let current = current.await.unwrap().unwrap();
        let told = crate::agent_conversation::continuation::cut_turn::cut_to_tell(
            &state.store,
            &current,
            crate::now_ms().unwrap(),
        )
        .await;
        for task in loops {
            task.abort();
        }

        relaunched.expect("the conversation never came back");
        assert_eq!(first, given, "{deleted}");
        assert_eq!(
            gone.unwrap(),
            crate::agent_conversation_api::InputState::Canceled,
            "{deleted}"
        );
        assert!(matches!(told, Ok(None)), "{deleted}");
    }
}

/// A message its sender deleted while a turn held it reads as deleted to a
/// client (#5097): the conversation's read gives its row as that fact, in
/// the message's place and without its words, and those who watch the
/// conversation are told to read again. The conversation keeps the row as
/// it was written.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_deleted_while_its_turn_held_it_reads_as_deleted_to_a_client() {
    use crate::agent_conversation_api::AgentConversationChangeV1::Changed;
    let (_root, state, binding, _runtime, loops) = headless_chat_fixture(false).await;
    provider_takes_a_message(&state, &binding, true).await;
    provider_takes_a_steered_message(&state, &binding, true).await;
    let tail = json!({
        "schemaVersion": 1,
        "interactionSessionId": binding.interaction_session_id,
        "direction": "tail",
        "cursor": null,
        "limit": 32,
    });
    // What a client reads of the steered message: each row's place, and
    // what it says.
    let read = async || {
        let read = crate::child_result_notices::serve(
            &state,
            crate::agent_conversation_api::READ_OPERATION,
            &tail,
            crate::agent_conversation_api::ReadForm::V10,
            None,
        );
        let read = read.await.expect("a read is the conversation's to answer");
        let rows = read.expect("reads")["read"]["page"]["rows"].clone();
        let rows = rows.as_array().expect("rows").clone().into_iter();
        rows.filter(|row| row["item"]["clientMessageId"] == "message-steered")
            .map(|row| {
                (
                    row["cursor"]["sequence"].clone(),
                    row["item"]["body"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = read().await;
    let mut watch = state.agent_conversations.subscribe(&tail).await.unwrap();

    sender_deletes(&state, &binding, "message-steered").await;
    let after = read().await;
    let said = after.last().and_then(|(sequence, _)| sequence.as_i64());
    let told = async {
        loop {
            match watch.next().await {
                Some(Changed(change)) if Some(change.timeline_cursor.sequence) >= said => {
                    break true;
                }
                Some(_) => {}
                None => break false,
            }
        }
    };
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), told).await;
    let page = serde_json::from_value(tail.clone()).unwrap();
    let page = state.store.read_agent_timeline(&page);
    let dure_app::AgentTimelineReadV1::Page { page } = page.await.unwrap() else {
        panic!("the conversation reads as a page");
    };
    for task in loops {
        task.abort();
    }

    let words = "and is the build green?";
    let words = json!({ "type": "message", "role": "user", "markdown": words });
    assert_eq!(
        before.iter().map(|row| &row.1).collect::<Vec<_>>(),
        [&words]
    );
    let deleted = |value: Value| {
        json!({
            "type": "provider_evidence",
            "namespace": "dure.delivery",
            "kind": "deleted",
            "value": value,
        })
    };
    assert_eq!(
        after.iter().map(|row| row.1.clone()).collect::<Vec<_>>(),
        [
            deleted(json!({ "clientMessageId": "message-steered", "message": true })),
            deleted(json!({ "clientMessageId": "message-steered" })),
        ]
    );
    assert_eq!(after[0].0, before[0].0, "in the message's place");
    assert!(matches!(told, Ok(true)), "nobody was told to read again");
    let written = page.rows.iter().map(|row| &row.item.body);
    let written: Vec<_> = written
        .map(|body| serde_json::to_value(body).unwrap())
        .collect();
    assert!(written.contains(&words), "the row as it was written");
}

/// Between the row that says the provider's process ended and the step that
/// takes its commands out of the registry, the conversation still has a
/// provider to call. Input that waited behind the turn was started on it
/// then: spent on a process that was gone, and with the turns of two
/// messages open the message of the cut turn was not given again (#3633).
/// Nothing starts in that moment. Once the conversation is back the message
/// given again runs first, and the input goes on waiting behind it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn input_that_waits_is_not_started_on_a_provider_whose_exit_was_recorded() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();

    provider_takes_a_message(&state, &binding, true).await;
    queue_input(&state, &binding, "the build is green").await;
    host_records_the_kill(&state, &binding, "provider-killed").await;
    // The row wakes the conversation loop, which finds input that waits and
    // a provider still registered.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let before_the_commands_left = heard();
    provider_ends(&state, &binding, false).await;
    // Input waits, so the conversation may come back by itself before the
    // person's Resume, which is then refused as stale. Either one replaces
    // the runtime.
    let _ = dispatch(&state, &recovery_request(&state, &binding)).await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let after = heard();
    let behind = state
        .agent_conversations
        .input_state(
            &binding.interaction_session_id,
            &dure_app::AgentClientMessageIdV1::new("message-after-exit").unwrap(),
        )
        .await;
    for task in loops {
        task.abort();
    }

    assert_eq!(
        before_the_commands_left,
        Vec::<String>::new(),
        "input started on a provider whose process had ended"
    );
    given.expect("nothing reached the relaunched provider");
    assert_eq!(after, ["what is left to do?"]);
    assert_eq!(
        behind.unwrap(),
        crate::agent_conversation_api::InputState::Queued,
        "the input goes on waiting behind the message given again"
    );
}

/// A message the person sends in that moment is not started on the provider
/// that is gone either. It waits in the queue, and the conversation says so,
/// never that it was sent. Once the conversation is back it runs in a turn
/// of its own, after the turn of the message given again (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_sent_once_the_providers_exit_was_recorded_waits_in_the_queue() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();

    provider_takes_a_message(&state, &binding, true).await;
    host_records_the_kill(&state, &binding, "provider-killed").await;
    let sent = person_sends(&state, &binding, "sent-late").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let before_the_commands_left = heard();
    provider_ends(&state, &binding, false).await;
    let _ = dispatch(&state, &recovery_request(&state, &binding)).await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let first = heard();
    // The relaunched provider finishes the turn the message began again.
    let relaunched = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let again = turn_rows(&state, session, "message-taken-queued").await;
    if let Some((turn, _)) = again.first() {
        host_records_of(
            &state,
            &relaunched,
            "turn-finished",
            Some((turn, "message-taken-queued")),
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                detail: None,
            },
        )
        .await;
    }
    let ran = eventually(async || heard().len() > 1).await;
    let both = heard();
    let own = turn_rows(&state, session, "message-sent-late").await;
    for task in loops {
        task.abort();
    }

    assert_eq!(sent, "queued");
    assert_eq!(
        before_the_commands_left,
        Vec::<String>::new(),
        "the message started on a provider whose process had ended"
    );
    given.expect("nothing reached the relaunched provider");
    assert_eq!(first, ["what is left to do?"]);
    ran.expect("the message never ran behind the one given again");
    assert_eq!(both, ["what is left to do?", "do the docs instead"]);
    assert_eq!(
        own,
        [(
            "turn-sent-late".to_owned(),
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted
        )]
    );
}

/// The person presses Stop in the turn [`provider_takes_a_message`] began.
/// The provider, frozen, never acts on it: the answer is its refusal.
async fn person_stops_the_turn(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<serde_json::Value, crate::agent_conversation_api::AgentConversationApiErrorV1> {
    state
        .agent_conversations
        .dispatch(
            crate::agent_conversation_api::INTERRUPT_TURN_OPERATION,
            &serde_json::to_value(dure_app::AgentInterruptTurnRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-taken").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-taken").unwrap(),
                interrupt_request_id: "stop-asked".into(),
                requested_at_ms: binding.updated_at_ms + 2,
            })
            .unwrap(),
        )
        .await
        .expect("a Stop is the conversation's to answer")
}

/// The person sends "do the docs instead" while the turn their Stop was asked
/// of still stands: how the conversation says it was delivered.
async fn person_sends_after_the_stop(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> serde_json::Value {
    person_sends(state, binding, "after-stop").await
}

/// The person sends "do the docs instead" as the message `name`: how the
/// conversation says it was delivered.
async fn person_sends(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    name: &str,
) -> serde_json::Value {
    let sent = state
        .agent_conversations
        .dispatch_as(
            crate::agent_conversation_api::DELIVER_INPUT_OPERATION,
            &serde_json::to_value(dure_app::AgentDeliverInputV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                turn_id: dure_app::AgentTurnIdV1::new(format!("turn-{name}")).unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new(format!("message-{name}"))
                    .unwrap(),
                input: "do the docs instead".into(),
                requested_at_ms: binding.updated_at_ms + 3,
            })
            .unwrap(),
            crate::agent_conversation_api::ReadForm::V7,
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .expect("input is the conversation's to take");
    sent.unwrap()["delivery"].clone()
}

/// The rows of the conversation's newest that start or end the turn
/// `message` began: the turn, and what each says.
async fn turn_rows(
    state: &ServiceState,
    session: &dure_app::AgentInteractionSessionIdV1,
    message: &str,
) -> Vec<(String, dure_app::AgentTimelineLifecycleStateV1)> {
    let dure_app::AgentTimelineReadV1::Page { page } = state
        .store
        .read_agent_timeline(&dure_app::AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            direction: dure_app::AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 32,
        })
        .await
        .unwrap()
    else {
        panic!("the conversation reads as a page");
    };
    page.rows
        .iter()
        .filter(|row| row.item.client_message_id.as_ref().map(|id| id.as_str()) == Some(message))
        .filter_map(|row| match &row.item.body {
            dure_app::AgentTimelineItemBodyV1::Lifecycle { state, .. } => {
                Some((row.item.turn_id.as_ref()?.to_string(), state.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The turn [`provider_takes_a_message`] began, ended as the person's Stop
/// asked.
fn stopped_turn() -> [(String, dure_app::AgentTimelineLifecycleStateV1); 2] {
    [
        (
            "turn-taken".into(),
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
        ),
        (
            "turn-taken".into(),
            dure_app::AgentTimelineLifecycleStateV1::TurnCanceled,
        ),
    ]
}

/// The person pressed Stop while the provider stood frozen in the turn their
/// message began. The provider never acted on it and was killed, so no row
/// of its own says that the turn was stopped. The person's Resume ends the
/// turn as stopped all the same: Dure kept the Stop when it was asked. The
/// relaunched provider is given nothing, neither the message again nor the
/// notice that a turn was cut off (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_turn_the_person_stopped_is_not_given_again_when_its_provider_never_acted() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;
    let again = dure_app::AgentClientMessageIdV1::new("message-taken-queued").unwrap();

    provider_takes_a_message(&state, &binding, true).await;
    let stop = person_stops_the_turn(&state, &binding).await;
    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;

    let relaunched =
        eventually(async || runtime.relaunch_attempts.load(Ordering::SeqCst) >= 1).await;
    // The message given again, or the notice of the cut, would follow here.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let heard = runtime.commands.inputs.lock().unwrap().clone();
    let given_again = state.agent_conversations.input_state(session, &again).await;
    let turn = turn_rows(&state, session, "message-taken").await;
    for task in loops {
        task.abort();
    }

    assert!(stop.is_err(), "the frozen provider never acted on the Stop");
    relaunched.expect("the Resume never relaunched the provider");
    assert_eq!(heard, Vec::<String>::new());
    assert_eq!(
        given_again.unwrap(),
        crate::agent_conversation_api::InputState::Undelivered
    );
    assert_eq!(turn, stopped_turn());
}

/// What the person sends after pressing Stop is a new wish, not more of the
/// turn they stopped. It joins nothing while the frozen provider holds that
/// turn, though that provider takes input into a running turn: it waits.
/// Once the provider is killed and the conversation is back, it is what the
/// agent is given, in a turn of its own, and the message of the stopped turn
/// is not given (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_sent_after_a_stop_is_given_in_a_turn_of_its_own() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();
    runtime.commands.steers.store(true, Ordering::SeqCst);

    provider_takes_a_message(&state, &binding, true).await;
    let _ = person_stops_the_turn(&state, &binding).await;
    let sent = person_sends_after_the_stop(&state, &binding).await;
    let while_frozen = [heard(), runtime.commands.steered.lock().unwrap().clone()].concat();
    provider_is_killed(&state, &binding, "provider-killed").await;
    // Input waits, so the conversation may come back by itself before the
    // person's Resume, which is then refused as stale. Either one replaces
    // the runtime.
    let _ = dispatch(&state, &recovery_request(&state, &binding)).await;

    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let after = heard();
    let stopped = turn_rows(&state, session, "message-taken").await;
    let own = turn_rows(&state, session, "message-after-stop").await;
    for task in loops {
        task.abort();
    }

    assert_eq!(sent, "queued");
    assert_eq!(
        while_frozen,
        Vec::<String>::new(),
        "nothing joins a turn the person asked to stop"
    );
    given.expect("nothing reached the agent");
    assert_eq!(after, ["do the docs instead"]);
    assert_eq!(stopped, stopped_turn());
    assert_eq!(
        own,
        [(
            "turn-after-stop".to_owned(),
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted
        )]
    );
}

/// The provider was gone when the person pressed Stop, and nothing had said
/// so yet: the turn still read as running, and no provider was there to ask.
/// The Stop is refused, and it stands all the same. The conversation comes
/// back with the turn ended as stopped, and its provider is given nothing,
/// where it was told that its turn was cut off and given the message again
/// (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_stop_asked_while_no_provider_was_there_ends_the_turn_as_stopped() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;

    provider_takes_a_message(&state, &binding, true).await;
    state
        .agent_conversation_runtimes
        .retire(session, &binding.runtime)
        .unwrap();
    let stop = person_stops_the_turn(&state, &binding).await;
    state
        .agent_conversations
        .service()
        .invalidate_runtime(&binding)
        .await
        .unwrap();

    let ended =
        eventually(async || turn_rows(&state, session, "message-taken").await.len() > 1).await;
    // The message given again, or the notice of the cut, would follow here.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let heard = runtime.commands.inputs.lock().unwrap().clone();
    let turn = turn_rows(&state, session, "message-taken").await;
    for task in loops {
        task.abort();
    }

    assert!(
        matches!(
            stop,
            Err(crate::agent_conversation_api::AgentConversationApiErrorV1::RuntimeUnavailable)
        ),
        "{stop:?}"
    );
    ended.expect("the conversation never came back");
    assert_eq!(heard, Vec::<String>::new());
    assert_eq!(turn, stopped_turn());
}

/// A provider with no Stop refuses one, and its turn goes on: nothing is kept
/// of a Stop that could not happen, so what the person sends next still joins
/// the turn. Kept, the Stop would hold every later message back until a turn
/// nothing can stop ended by itself.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_stop_asked_of_a_provider_that_has_none_keeps_nothing_from_its_turn() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    runtime.commands.steers.store(true, Ordering::SeqCst);
    runtime.commands.cannot_stop.store(true, Ordering::SeqCst);

    provider_takes_a_message(&state, &binding, true).await;
    let stop = person_stops_the_turn(&state, &binding).await;
    let sent = person_sends_after_the_stop(&state, &binding).await;
    let steered = runtime.commands.steered.lock().unwrap().clone();
    for task in loops {
        task.abort();
    }

    assert!(stop.is_err(), "the provider has no Stop");
    assert_eq!(sent, "steered");
    assert_eq!(steered, ["do the docs instead"]);
}

/// A client reads whether the running turn can be stopped from the provider's
/// own answer, beside the page: only a provider without a Stop is told of
/// (#4082).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_read_says_when_the_provider_has_no_stop() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    provider_takes_a_message(&state, &binding, true).await;
    let read = async || {
        crate::child_result_notices::serve(
            &state,
            crate::agent_conversation_api::READ_OPERATION,
            &json!({
                "schemaVersion": 1,
                "interactionSessionId": binding.interaction_session_id,
                "direction": "tail",
                "cursor": null,
                "limit": 1,
            }),
            crate::agent_conversation_api::ReadForm::V10,
            None,
        )
        .await
        .expect("a read is the conversation's to answer")
        .expect("reads")
    };

    let with_a_stop = read().await;
    runtime.commands.cannot_stop.store(true, Ordering::SeqCst);
    let without = read().await;
    for task in loops {
        task.abort();
    }

    assert_eq!(with_a_stop.get("stops"), None);
    assert_eq!(without["stops"], json!(false));
    assert_eq!(
        without["read"]["page"]["activeTurn"]["turnId"],
        "turn-taken"
    );
}

/// A Resume whose launch fails has replaced the runtime all the same, and
/// that replacement queued the message again. It waits there through the
/// failed launches, and the Resume that holds gives it to the provider:
/// once, and without the notice that a turn was cut off (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_resume_whose_launch_fails_does_not_use_up_the_message_given_again() {
    use dure_app::AgentQueuedTurnStore;
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let session = &binding.interaction_session_id;
    let again = dure_app::AgentClientMessageIdV1::new("message-taken-queued").unwrap();
    let heard = || runtime.commands.inputs.lock().unwrap().clone();
    let launches = || runtime.relaunch_attempts.load(Ordering::SeqCst);

    provider_takes_a_message(&state, &binding, true).await;
    runtime.failed_launches.store(usize::MAX, Ordering::SeqCst);
    provider_is_killed(&state, &binding, "provider-killed").await;
    // The launch fails, whatever this Resume answers.
    let _ = dispatch(&state, &recovery_request(&state, &binding)).await;
    let replaced = eventually(async || launches() >= 1).await;
    // The failed launch, and the retry the waiting message asks for, end.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let parked = (
        heard(),
        state.agent_conversations.input_state(session, &again).await,
        launches(),
    );

    runtime.failed_launches.store(0, Ordering::SeqCst);
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let resumed = dispatch(&state, &recovery_request(&state, &current)).await;
    let given = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let after = (
        heard(),
        state.agent_conversations.input_state(session, &again).await,
        launches(),
        state.store.has_queued_agent_turns(session).await,
    );
    for task in loops {
        task.abort();
    }

    replaced.expect("the Resume never replaced the runtime");
    assert!(parked.0.is_empty(), "no launch held: {:?}", parked.0);
    assert_eq!(
        parked.1.unwrap(),
        crate::agent_conversation_api::InputState::Queued,
        "the replacement queued the message again, whatever became of the launch"
    );
    given.expect("the message never reached a provider whose launch held");
    assert_eq!(after.0, ["what is left to do?"]);
    assert_eq!(
        after.1.unwrap(),
        crate::agent_conversation_api::InputState::Taken
    );
    assert!(
        !after.3.unwrap(),
        "no second copy of the message waits behind the turn it began"
    );
    assert_eq!(after.2, parked.2 + 1, "one launch gave the message");
    resumed.expect("the Resume whose launch holds was refused");
}

/// The notice that a turn was cut off is input like any other. A provider
/// killed before it read the notice never heard of the cut, so the next
/// replacement queues the notice again, once (#3633).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_cut_notice_its_provider_was_killed_before_reading_is_given_again_once() {
    const NOTICE: &str = "Your last turn was cut off before it finished: Dure restarted this \
        conversation's runtime, which lost the commands that turn started; a script may still run on by itself. Check what already \
        happened before you repeat a step that changes something. Continue where you left off.";
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();
    let current = async || {
        state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap()
    };

    // A turn with an answer begun is cut: the relaunched provider is told.
    provider_takes_a_message(&state, &binding, true).await;
    host_records(
        &state,
        &binding,
        "answer-before-the-cut",
        dure_app::AgentTimelineItemBodyV1::Message {
            role: dure_app::AgentTimelineMessageRoleV1::Assistant,
            markdown: "Two things are left.".into(),
        },
    )
    .await;
    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;
    let told = eventually(async || !heard().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // That provider is killed in the notice's turn, and the next one in the
    // turn the notice began again.
    provider_is_killed_and_resumed(&state, &current().await, "provider-killed-again").await;
    let again = eventually(async || heard().len() > 1).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    provider_is_killed_and_resumed(&state, &current().await, "provider-killed-a-third-time").await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let all = heard();
    for task in loops {
        task.abort();
    }

    told.expect("the relaunched provider was never told its turn was cut off");
    again.expect("the notice its provider never read was not given again");
    assert_eq!(all, [NOTICE, NOTICE]);
}

/// A message from an agent on another backend is input too, and begins a
/// turn as Dure's notice of who it is from. A provider killed before it read
/// that message never heard it, so the replacement queues it again as it
/// does a person's (#3633): the relaunched provider is given the same words
/// in place of the notice that its turn was cut off, in a turn that records
/// them as that notice again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_remote_message_its_provider_was_killed_before_reading_is_given_again_as_its_notice() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let heard = || runtime.commands.inputs.lock().unwrap().clone();
    let sender = dure_app::AgentIdV1::new("agent-remote-1").unwrap();
    let (title, markdown) = crate::client_link::frame("build-box", &sender, "rebase onto main");
    let from =
        agent_orchestration::domain::InteractionSender::remote(crate::client_link::remote_sender(
            "build-box",
            &dure_app::ClientOutboxSenderV1::of(sender.clone(), "claude-3"),
        ));
    let parent = crate::child_result_delivery::ChildParent::Agent {
        agent_id: binding.agent_id.clone(),
        session: None,
    };
    let inbox = crate::agent_inbox::AgentInbox::of(&state, &parent)
        .await
        .unwrap()
        .expect("the Chat Agent was given no inbox");
    let message = crate::agent_inbox::InboxMessage {
        ids: crate::agent_inbox::InboxMessageIds {
            interaction_id: "message-remote".into(),
            input_id: "message-remote".into(),
        },
        title,
        markdown: markdown.clone(),
        chat_notice: crate::agent_inbox::remote_notice(&from),
        from: Some(from),
        hearing: crate::agent_inbox::Hearing::OwnTurn,
    };
    inbox.deliver(&state, message).await.unwrap();
    // The provider takes the message and acknowledges it, and goes no
    // further. The backend records that acknowledgement right after the
    // provider takes the message; the same one recorded here repeats it, so
    // the provider is killed after its acknowledgement and never before.
    let taken = eventually(async || !heard().is_empty()).await;
    let input = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 128)
        .await
        .unwrap()
        .and_then(|page| {
            page.rows.iter().find_map(|row| match &row.item.body {
                dure_app::AgentTimelineItemBodyV1::Notice { .. } => {
                    row.item.client_message_id.clone()
                }
                _ => None,
            })
        });
    if let Some(input) = input.clone() {
        provider_acknowledges(
            &state,
            dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-remote").unwrap(),
                client_message_id: input,
                input: markdown.clone(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
        )
        .await;
    }

    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;
    let again = eventually(async || heard().len() > 1).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let all = heard();
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &current, 128)
        .await
        .unwrap()
        .expect("the conversation reads");
    for task in loops {
        task.abort();
    }

    taken.expect("the provider was never given the message");
    assert!(
        input.is_some(),
        "the message began no turn as Dure's notice"
    );
    again.expect("the message its provider never read was not given again");
    assert_eq!(all, [markdown.clone(), markdown]);
    let notices: Vec<_> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            dure_app::AgentTimelineItemBodyV1::Notice { notice, .. } => Some((
                row.item.client_message_id.as_ref()?.to_string(),
                notice.kind,
            )),
            _ => None,
        })
        .collect();
    let [(first, first_kind), (second, second_kind)] = notices.as_slice() else {
        panic!("the conversation holds the notice and the one given again: {notices:?}");
    };
    assert_eq!(second, &dure_app::refused_steer_queue_id(first));
    assert_eq!(
        [first_kind, second_kind],
        [&dure_app::AgentNoticeKindV1::RemoteMessage; 2]
    );
}

/// How a cut turn stood whose message is not given again.
enum NotUnread {
    /// Its provider had begun its answer when it was killed.
    Answered,
    /// Its provider was killed before it acknowledged the message: its
    /// sender was never told that it was delivered.
    Unacknowledged,
}

/// The relaunched provider is told that its turn was cut off, and the
/// message that began that turn is not given again.
async fn a_cut_message_is_not_given_again(cut: NotUnread) {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    provider_takes_a_message(&state, &binding, !matches!(cut, NotUnread::Unacknowledged)).await;
    if matches!(cut, NotUnread::Answered) {
        host_records(
            &state,
            &binding,
            "answer-before-the-cut",
            dure_app::AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                markdown: "Two things are left.".into(),
            },
        )
        .await;
    }
    provider_is_killed_and_resumed(&state, &binding, "provider-killed").await;

    let told = eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let heard = runtime.commands.inputs.lock().unwrap().clone();
    for task in loops {
        task.abort();
    }

    told.expect("the relaunched provider was never told its turn was cut off");
    assert_eq!(
        heard,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
             before you repeat a step that changes something. Continue where you left off."
        ]
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_its_provider_had_begun_to_answer_is_not_given_again() {
    a_cut_message_is_not_given_again(NotUnread::Answered).await;
}

/// What the relaunched provider heard of a cut turn whose provider Dure only
/// lost, and what the conversation shows of that turn's messages.
struct ToldOfLostProvider {
    heard: Vec<String>,
    /// The ID the notice's turn runs under.
    turn: Option<String>,
    /// The person's messages the conversation shows, each under its ID and
    /// as it reads to a person.
    shown: Vec<(Option<String>, String)>,
    /// How many cut turns read as the one line that says their messages were
    /// queued again.
    queued_again: usize,
}

/// Dure only loses the provider of a turn that held nothing but the message
/// that began it, which that provider had taken, and with `steered` a second
/// message that joined it: one the provider acknowledged, or not. With
/// `deleted`, the sender of that message deleted it while the turn held it.
async fn dure_only_loses_the_provider_of_a_turn(
    steered: Option<bool>,
    deleted: Option<&str>,
) -> ToldOfLostProvider {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    provider_takes_a_message(&state, &binding, true).await;
    if let Some(acknowledged) = steered {
        provider_takes_a_steered_message(&state, &binding, acknowledged).await;
    }
    if let Some(message) = deleted {
        sender_deletes(&state, &binding, message).await;
    }
    provider_ends(&state, &binding, false).await;

    let told = eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let heard = runtime.commands.inputs.lock().unwrap().clone();
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let page = crate::timeline_bridge_test_support::newest_page(
        state.agent_conversations.service(),
        &current,
    )
    .await;
    for task in loops {
        task.abort();
    }

    told.expect("the relaunched provider was never told its turn was cut off");
    // A conversation shows each message once, in the turn the notice began:
    // the notice's own words are the agent's.
    let once = dure_app::input_shown_once(
        &page.rows,
        page.queued_inputs
            .inputs
            .iter()
            .map(|input| &input.client_message_id),
    );
    ToldOfLostProvider {
        heard,
        turn: page
            .active_turn
            .as_ref()
            .map(|turn| turn.client_message_id.to_string()),
        shown: page
            .rows
            .iter()
            .filter(|row| !once.leaves_out(row))
            .filter_map(|row| match &row.item.body {
                dure_app::AgentTimelineItemBodyV1::Message {
                    role: dure_app::AgentTimelineMessageRoleV1::User,
                    markdown,
                } => Some((
                    row.item.client_message_id.as_ref().map(ToString::to_string),
                    dure_app::without_cut_notice(markdown).to_string(),
                )),
                _ => None,
            })
            .collect(),
        queued_again: once.queued_again.len(),
    }
}

/// Dure only lost the provider of a turn that held nothing but the message
/// that began it, a message that provider had taken: no exit status says that
/// it went unread, and nothing shows that the agent began on it. The agent was
/// told only that its turn was cut off, so the message read as sent and was
/// never answered. The notice of the cut now holds the message, whole, and
/// is given under the message's second ID.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_whose_provider_dure_only_lost_is_given_again_in_the_notice_of_its_cut() {
    let told = dure_only_loses_the_provider_of_a_turn(None, None).await;

    assert_eq!(
        told.heard,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on this message, so here it is again:\n\nwhat \
             is left to do?\n\nIf you had begun on it, check what already happened before you \
             repeat a step that changes something."
        ]
    );
    assert_eq!(
        told.turn.as_deref(),
        Some("message-taken-queued"),
        "the notice runs under the second ID of the message it holds"
    );
    assert_eq!(
        told.shown,
        [(
            Some("message-taken-queued".to_string()),
            "what is left to do?".to_string()
        )]
    );
    assert_eq!(told.queued_again, 1);
}

/// A second message had joined that turn, and its provider had taken both.
/// The notice of the cut held a message only where the turn held one, so the
/// agent was told of the cut in the plain words: both messages read as sent
/// and neither was answered (#3633). The notice now holds each, whole and in
/// the order sent, under the second ID of the first, and the conversation
/// shows them once, in the turn the notice began.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn two_messages_whose_provider_dure_only_lost_are_given_again_in_the_notice_of_their_cut() {
    let told = dure_only_loses_the_provider_of_a_turn(Some(true), None).await;

    assert_eq!(
        told.heard,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on the messages of that turn, so here they \
             are again:\n\nwhat is left to do?\n\nThe message sent after it:\n\nand is the \
             build green?\n\nIf you had begun on them, check what already happened before you \
             repeat a step that changes something."
        ]
    );
    assert_eq!(
        told.turn.as_deref(),
        Some("message-taken-queued"),
        "the notice runs under the second ID of the first message it holds"
    );
    assert_eq!(
        told.shown,
        [(
            Some("message-taken-queued".to_string()),
            "what is left to do?\n\nand is the build green?".to_string()
        )]
    );
    assert_eq!(told.queued_again, 1);
}

/// The sender of the first of two such messages deleted it while the turn
/// held both (#4937). The notice of the cut gives the other alone, under that
/// one's second ID: a deleted message's words are in no later input.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_notice_of_a_cut_leaves_out_a_message_deleted_while_its_turn_held_it() {
    let deleted = Some("message-taken");
    let told = dure_only_loses_the_provider_of_a_turn(Some(true), deleted).await;

    assert_eq!(
        told.heard,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on this message, so here it is again:\n\nand is \
             the build green?\n\nIf you had begun on it, check what already happened before you \
             repeat a step that changes something."
        ]
    );
    assert_eq!(
        told.turn.as_deref(),
        Some("message-steered-queued"),
        "the notice runs under the second ID of the message it holds"
    );
}

/// The notice of such a cut still waits in the queue when the sender of one
/// of its messages deletes that message (#5005). It is one input, so it
/// stayed whole, and the agent's next turn began with the deleted words
/// among the others. It now goes on with the messages that are left, under
/// the second ID of the first of them, and leaves the queue where none is
/// left: the agent hears nothing then, and is not told of the cut again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_notice_of_a_cut_that_waits_leaves_out_a_message_deleted_since() {
    use dure_app::AgentQueuedTurnStore as _;
    let notice = |messages: &[&str]| dure_app::cut_notice_with_messages(messages);
    let (taken, steered) = ("what is left to do?", "and is the build green?");
    let later = "and the tests?";
    for (third, deleted, left) in [
        (
            false,
            vec!["message-steered"],
            Some(("message-taken-queued", vec![taken])),
        ),
        (
            false,
            vec!["message-taken"],
            Some(("message-steered-queued", vec![steered])),
        ),
        (false, vec!["message-steered", "message-taken"], None),
        (false, vec!["message-taken", "message-steered"], None),
        // With a third message the notice still holds two: the same input
        // while the first is left, and the next one's once it is gone.
        (
            true,
            vec!["message-steered"],
            Some(("message-taken-queued", vec![taken, later])),
        ),
        (
            true,
            vec!["message-taken"],
            Some(("message-steered-queued", vec![steered, later])),
        ),
        (
            true,
            vec!["message-steered", "message-taken"],
            Some(("message-later-queued", vec![later])),
        ),
    ] {
        let (_root, state, binding, runtime, mut loops) = headless_chat_fixture(false).await;
        // Nothing starts what waits by itself: each step of the
        // conversation's loop is taken here.
        let conversation = loops.pop().unwrap();
        conversation.abort();
        let _ = conversation.await;
        let step = async || {
            let agent = &binding.agent_id;
            let _ = crate::agent_conversation::continuation::advance(&state, agent, None).await;
        };
        let session = &binding.interaction_session_id;
        let waits = async || {
            let queue = state.store.read_queued_agent_turns(session, 0);
            let mut waits = Vec::new();
            for input in queue.await.unwrap().inputs {
                let kept = state
                    .store
                    .inspect_agent_input(session, &input.client_message_id);
                let kept = kept.await.unwrap().unwrap();
                waits.push((
                    input.client_message_id.to_string(),
                    kept.intent().input.clone(),
                ));
            }
            waits
        };

        provider_takes_a_message(&state, &binding, true).await;
        provider_takes_a_steered_message(&state, &binding, true).await;
        if third {
            let steer = dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-taken").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-later").unwrap(),
                input: later.into(),
                requested_at_ms: binding.updated_at_ms + 3,
            };
            let person = Some(dure_app::AgentInputOriginV1::Person);
            let joined = state.store.record_agent_steer_intent(&steer, person);
            joined.await.unwrap();
            provider_acknowledges(&state, steer).await;
        }
        provider_ends(&state, &binding, false).await;
        // A step asks for the relaunch that cuts the turn, and one after it
        // queues the notice of the cut.
        let told = eventually(async || {
            step().await;
            !waits().await.is_empty()
        })
        .await;
        let whole = waits().await;
        // Each delete changes what the queue shows, also where the same
        // input says less and no row says so: its readers are told.
        let mut changes = state.agent_conversations.service().subscribe();
        let mut announced = Vec::new();
        for message in &deleted {
            sender_deletes(&state, &binding, message).await;
            announced.push(changes.try_recv().is_ok());
            while changes.try_recv().is_ok() {}
        }
        let waiting = waits().await;
        // The next step starts what waits, and one after it would tell of
        // the cut again.
        for _ in 0..3 {
            step().await;
        }
        let heard = runtime.commands.inputs.lock().unwrap().clone();
        let current = state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        let page = crate::timeline_bridge_test_support::newest_page(
            state.agent_conversations.service(),
            &current,
        )
        .await;
        for task in loops {
            task.abort();
        }

        told.expect("the notice of the cut was never queued");
        let mut all = vec![taken, steered];
        all.extend(third.then_some(later));
        assert_eq!(
            whole,
            [("message-taken-queued".to_string(), notice(&all))],
            "{deleted:?}"
        );
        let left: Vec<_> = left
            .into_iter()
            .map(|(id, messages)| (id.to_string(), notice(&messages)))
            .collect();
        assert_eq!(waiting, left, "{deleted:?}");
        assert!(announced.iter().all(|told| *told), "{deleted:?}");
        let (ids, texts): (Vec<_>, Vec<_>) = left.into_iter().unzip();
        assert_eq!(heard, texts, "{deleted:?}");
        assert_eq!(
            page.active_turn
                .as_ref()
                .map(|turn| turn.client_message_id.to_string()),
            ids.first().cloned(),
            "{deleted:?}"
        );
    }
}

/// Where the store cannot put that notice together again it withdraws the
/// notice (#5068). Here the first message that is left has an ID too long to
/// make a second ID of, so the notice cannot wait under it. The agent hears
/// nothing, neither the deleted words nor the others, and is not told of the
/// cut again. Each message that is left reads as one of which nobody knows
/// whether the agent has it, which is what Work reads of it: its sender
/// decides whether to send it again. Sent again, as a new message with its
/// words, it reaches the agent alone: neither the notice nor the deleted
/// words come with it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_notice_that_cannot_go_on_without_a_deleted_message_is_withdrawn() {
    use dure_app::AgentQueuedTurnStore as _;
    let (_root, state, binding, runtime, mut loops) = headless_chat_fixture(false).await;
    // Nothing starts what waits by itself: each step of the
    // conversation's loop is taken here.
    let conversation = loops.pop().unwrap();
    conversation.abort();
    let _ = conversation.await;
    let step = async || {
        let agent = &binding.agent_id;
        let _ = crate::agent_conversation::continuation::advance(&state, agent, None).await;
    };
    let session = &binding.interaction_session_id;
    let waits = async || {
        let queue = state.store.read_queued_agent_turns(session, 0);
        queue.await.unwrap().inputs.len()
    };
    let long = format!("message-{}", "m".repeat(152));
    let again = dure_app::refused_steer_queue_id(&long);
    assert!(dure_app::AgentClientMessageIdV1::new(again).is_err());

    provider_takes_a_message(&state, &binding, true).await;
    for (message, input, at) in [
        (long.as_str(), "and is the build green?", 2),
        ("message-later", "and the tests?", 3),
    ] {
        let steer = dure_app::AgentStartTurnIntentV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: dure_app::AgentTurnIdV1::new("turn-taken").unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new(message).unwrap(),
            input: input.into(),
            requested_at_ms: binding.updated_at_ms + at,
        };
        let person = Some(dure_app::AgentInputOriginV1::Person);
        let joined = state.store.record_agent_steer_intent(&steer, person);
        joined.await.unwrap();
        provider_acknowledges(&state, steer).await;
    }
    provider_ends(&state, &binding, false).await;
    let told = eventually(async || {
        step().await;
        waits().await == 1
    })
    .await;
    let mut changes = state.agent_conversations.service().subscribe();
    sender_deletes(&state, &binding, "message-taken").await;
    let announced = changes.try_recv().is_ok();
    let waiting = waits().await;
    // A step would start what waits, and one after it would tell of the cut
    // again.
    for _ in 0..3 {
        step().await;
    }
    let heard = runtime.commands.inputs.lock().unwrap().clone();
    let mut unconfirmed = Vec::new();
    for message in ["message-taken", long.as_str(), "message-later"] {
        let read = crate::phone_hub::personal_delivery::read_chat_input(&state, &binding, message);
        let effect = read.await.unwrap().effect;
        if effect.is_some_and(|effect| {
            dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref())
        }) {
            unconfirmed.push(message);
        }
    }
    // The cut replaced the runtime: the message is sent on the one of now.
    let current = state.store.agent_interaction_for_agent(&binding.agent_id);
    let current = current.await.unwrap().unwrap();
    queue_input(&state, &current, "and the tests?").await;
    let sent = eventually(async || {
        step().await;
        !runtime.commands.inputs.lock().unwrap().is_empty()
    })
    .await;
    for _ in 0..3 {
        step().await;
    }
    let heard_again = runtime.commands.inputs.lock().unwrap().clone();
    for task in loops {
        task.abort();
    }

    told.expect("the notice of the cut was never queued");
    assert!(announced, "the queue's readers are told");
    assert_eq!(waiting, 0, "the notice is withdrawn");
    assert!(heard.is_empty(), "{heard:?}");
    assert_eq!(unconfirmed, [long.as_str(), "message-later"]);
    sent.expect("the message sent again never reached the provider");
    assert_eq!(heard_again, ["and the tests?"]);
}

/// The notice of a cut is one input: it holds every message of the turn or
/// none. The sender of a steered message its provider never acknowledged was
/// not told that it was delivered, and decides whether to send it again, so
/// the agent is told of that cut in the plain words, and the turn stays as
/// it was.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_turn_with_a_message_its_provider_never_acknowledged_is_told_of_in_the_plain_words() {
    let told = dure_only_loses_the_provider_of_a_turn(Some(false), None).await;

    assert_eq!(
        told.heard,
        [
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
             before you repeat a step that changes something. Continue where you left off."
        ]
    );
    assert_eq!(told.queued_again, 0);
    let shown: Vec<_> = told.shown.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        shown[..2],
        ["what is left to do?", "and is the build green?"],
        "the cut turn keeps its messages"
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_its_provider_never_acknowledged_is_not_given_again() {
    a_cut_message_is_not_given_again(NotUnread::Unacknowledged).await;
}

/// A message the person queued after a cut turn is what the relaunched
/// provider takes: the agent is not told of the cut as well (#3099).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_message_queued_after_a_cut_turn_runs_in_place_of_its_notice() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    // The cut turn alone asks for the relaunch. It is held so that the message
    // is queued before it, on the runtime the relaunch replaces.
    let let_go = runtime.relaunch_gate.hold();
    provider_ends(&state, &binding, true).await;
    runtime.relaunch_gate.reached().await;
    queue_input(&state, &binding, "go on with the tests").await;
    let_go.send(()).unwrap();

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the queued message never reached a relaunched provider");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["go on with the tests"]
    );
    for task in loops {
        task.abort();
    }
}

/// A provider that ends between turns is relaunched when input comes, as
/// before: nothing is cut off.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_provider_that_ends_between_turns_waits_for_the_next_message() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;

    provider_ends(&state, &binding, false).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    for task in loops {
        task.abort();
    }
}

/// Queued input asks for a relaunch that is refused. Each refused relaunch
/// wakes the conversation loop, which finds the input still waiting; the
/// same refusal is not asked for again for each wake.
async fn relaunch_is_refused_while_input_waits(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    runtime: &RelaunchingRuntime,
) {
    provider_ends_then_input_is_queued(state, binding, "continue the work").await;
    eventually(async || runtime.relaunch_attempts.load(Ordering::SeqCst) > 0)
        .await
        .expect("the queued input never asked for a relaunch");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    state.goal_wakeup.notify_one();
    state.agent_runtime_recovery_wake.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    assert!(runtime.commands.inputs.lock().unwrap().is_empty());
}

/// The input that waits for a refused relaunch is not left without a wake:
/// once the hold on that runtime ends, the relaunch is asked for again with
/// no other event (hebbianai/dure#670).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_relaunch_is_asked_again_once_its_hold_ends() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(true).await;
    relaunch_is_refused_while_input_waits(&state, &binding, &runtime).await;

    // The account is signed in again; nothing else happens.
    runtime.sign_in();
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the waiting input was never asked for again after the hold");
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["continue the work"]
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);
    for task in loops {
        task.abort();
    }
}

/// Input that waits for a runtime recovery could not reattach on its own
/// login read as working in `dure ls`, the app and the phone, though nothing
/// would take it until someone signs in again (#2662). Recovery keeps that
/// failure, so the conversation reads as waiting on an error, and so does
/// `dure wait`; nothing is settled by it. Signed in again, the next attach
/// starts that input.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn input_behind_a_login_recovery_could_not_reattach_on_waits_on_it_until_signed_in() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(true).await;
    relaunch_is_refused_while_input_waits(&state, &binding, &runtime).await;
    let read = async || {
        crate::agent_conversation_activity::observe(
            &state.store,
            &state.agent_conversation_runtimes,
            &binding.agent_id,
        )
        .await
        .unwrap()
        .unwrap()
    };
    eventually(async || read().await.attention == "error")
        .await
        .expect("the input that waits for the login never read as waiting on it");
    let waiting = read().await;
    assert_eq!(
        (
            waiting.activity,
            waiting.attention_id,
            waiting.reason_code.as_deref()
        ),
        (
            "waiting",
            Some("login:relaunching_runtime_credential_unavailable:message-after-exit".to_owned()),
            Some("relaunching_runtime_credential_unavailable")
        )
    );
    let observed = crate::agent_conversation_outcome::observe_agent(&state, &binding.agent_id)
        .await
        .unwrap();
    assert_eq!(
        (
            &observed["activity"],
            &observed["attention"],
            &observed["quiescent"]
        ),
        (&json!("waiting"), &json!("error"), &json!(false))
    );

    runtime.sign_in();
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the waiting input never started once signed in again");
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["continue the work"]
    );
    let working = read().await;
    assert_eq!((working.attention, working.reason_code), ("none", None));
    for task in loops {
        task.abort();
    }
}

/// A Resume refused for the session's own login tells what waits on it, as
/// recovery's refused reattach does (#2662): the input queued for the
/// runtime reads as waiting on that error, with the runtime's code, instead
/// of as work, and its readers are told. Recovery doesn't run here, so only
/// the Resume can have said it. A runtime that finds the login refused
/// before it relaunches (Claude) leaves the binding as it was; one that
/// finds it after (Codex, whose provider is gone) has written the
/// conversation's new binding, and the reading is for that one.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_resume_refused_for_the_login_reads_its_queued_input_as_waiting_on_it() {
    for checked_after_relaunch in [false, true] {
        let (_root, mut state, binding, _) =
            selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
        let runtime = use_relaunching_runtime(&mut state, &binding, true);
        runtime
            .login_checked_after_relaunch
            .store(checked_after_relaunch, Ordering::SeqCst);
        queue_input(&state, &binding, "continue the work").await;
        let read = async || {
            crate::agent_conversation_activity::observe(
                &state.store,
                &state.agent_conversation_runtimes,
                &binding.agent_id,
            )
            .await
            .unwrap()
            .unwrap()
        };
        assert_eq!(read().await.attention, "none");
        let mut told = state.agent_conversations.service().subscribe();

        let refused = dispatch(&state, &recovery_request(&state, &binding))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "agent_conversation_runtime_unavailable");
        let current = state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            current.binding_revision,
            binding.binding_revision + i64::from(checked_after_relaunch),
            "after relaunch: {checked_after_relaunch}"
        );
        let login = "login:relaunching_runtime_credential_unavailable:message-after-exit";
        let waiting = read().await;
        assert_eq!(
            (
                waiting.activity,
                waiting.attention,
                waiting.attention_id.as_deref(),
                waiting.reason_code.as_deref()
            ),
            (
                "waiting",
                "error",
                Some(login),
                Some("relaunching_runtime_credential_unavailable")
            ),
            "after relaunch: {checked_after_relaunch}"
        );
        let notice = told.try_recv().expect("the Resume told no reader");
        assert_eq!(
            notice.kinds,
            [crate::agent_conversation::AgentConversationNotificationKindV1::Recovery]
        );

        // Refused again, it is the same wait, whatever binding the retry
        // wrote: the app, the phone and a parent were told of it already.
        dispatch(&state, &recovery_request(&state, &current))
            .await
            .unwrap_err();
        let again = state
            .store
            .agent_interaction_for_agent(&binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            again.binding_revision,
            current.binding_revision + i64::from(checked_after_relaunch)
        );
        assert_eq!(read().await.attention_id.as_deref(), Some(login));
    }
}

/// Recovery's refused reattach, when the runtime finds the login refused
/// only after it wrote the conversation's new binding (Codex, whose provider
/// is gone): the input queued for it reads as waiting on that login, for
/// the new binding, as when the login is refused first (#2662).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn input_behind_a_login_refused_after_its_relaunch_waits_on_it() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(true).await;
    runtime
        .login_checked_after_relaunch
        .store(true, Ordering::SeqCst);
    relaunch_is_refused_while_input_waits(&state, &binding, &runtime).await;
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.binding_revision, binding.binding_revision + 1);
    let read = async || {
        crate::agent_conversation_activity::observe(
            &state.store,
            &state.agent_conversation_runtimes,
            &binding.agent_id,
        )
        .await
        .unwrap()
        .unwrap()
    };
    eventually(async || read().await.attention_id.is_some())
        .await
        .expect("the input that waits for the login never read as waiting on it");
    let waiting = read().await;
    assert_eq!(
        (waiting.attention_id, waiting.reason_code.as_deref()),
        (
            Some("login:relaunching_runtime_credential_unavailable:message-after-exit".to_owned()),
            Some("relaunching_runtime_credential_unavailable")
        )
    );
    for task in loops {
        task.abort();
    }
}

/// A client's recover (the composer's Resume, `dure runs resume`) relaunches
/// the provider outside runtime recovery. The input that waited for it
/// starts then, not when the hold on the refused relaunch ends.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_client_recover_starts_the_input_that_waited_for_the_runtime() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(true).await;
    relaunch_is_refused_while_input_waits(&state, &binding, &runtime).await;

    let kept_live = runtime.kept_live.load(Ordering::SeqCst);
    runtime.sign_in();
    dispatch(&state, &recovery_request(&state, &binding))
        .await
        .unwrap();
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the input did not start when the client recovered its runtime");
    // The end of the hold would start it too, after recovery looked at the
    // relaunched provider.
    assert_eq!(
        runtime.kept_live.load(Ordering::SeqCst),
        kept_live,
        "the input waited for the hold on the refused relaunch to end"
    );
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["continue the work"]
    );
    for task in loops {
        task.abort();
    }
}

/// Hibernates the headless Chat Agent, as a schedule does after 30 idle
/// minutes, and checks that it sleeps while nobody gives it input: runtime
/// recovery passes over it several times and wakes nothing. Returns the
/// hibernation's operation.
pub(super) async fn hibernate_and_stay_asleep(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    runtime: &RelaunchingRuntime,
) -> OperationIdV1 {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    let asleep = serde_json::to_value(
        hibernate(
            state,
            "idle-schedule",
            HibernateBodyV1 {
                schema_version: 1,
                agent_id: binding.agent_id.clone(),
                expected_source_revision: 1,
                wake_after_stop: false,
                scheduled_work_holds: false,
                stop_background_work: false,
                stop_processes: Vec::new(),
                ended_conversation: None,
                expected_idle: None,
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        (&asleep["stage"], &asleep["deferredTarget"]["state"]),
        (&json!("source_stopped"), &json!("waiting"))
    );
    let operation_id = OperationIdV1::new(asleep["operationId"].as_str().unwrap()).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .unwrap()
            .is_dormant(),
        "a hibernated Agent woke without input"
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 0);
    operation_id
}

/// The Agent woke where it stopped, on the same conversation, and `input`
/// started there once.
async fn assert_woken_for(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    runtime: &RelaunchingRuntime,
    hibernation: &OperationIdV1,
    input: &str,
) {
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the input never woke the hibernated Agent");
    assert_eq!(*runtime.commands.inputs.lock().unwrap(), [input]);
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    let _woken = state.agent_operations.acquire(&binding.agent_id).await;
    assert_eq!(
        state
            .store
            .agent_runtime_transition(hibernation)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::Committed
    );
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current.provider_conversation_ref,
        binding.provider_conversation_ref
    );
}

/// Input queued for a hibernated Chat Agent, as `dure send` through the app
/// queues it, wakes the Agent and starts there, without anyone waking it by
/// hand (#2071).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn queued_input_wakes_a_hibernated_headless_chat() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let hibernation = hibernate_and_stay_asleep(&state, &binding, &runtime).await;

    queue_input(&state, &binding, "pick up where you left off").await;

    assert_woken_for(
        &state,
        &binding,
        &runtime,
        &hibernation,
        "pick up where you left off",
    )
    .await;
    for task in loops {
        task.abort();
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_failed_chat_wake_gets_one_successor_and_keeps_the_message() {
    use dure_app::AgentQueuedTurnStore;
    for failures in [1, 2] {
        let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
        let first = hibernate_and_stay_asleep(&state, &binding, &runtime).await;
        runtime.failed_launches.store(failures, Ordering::SeqCst);
        queue_input(&state, &binding, "continue").await;
        eventually(async || runtime.relaunch_attempts.load(Ordering::SeqCst) >= 1)
            .await
            .expect("the queued input did not wake the chat");
        let current = async || {
            state
                .store
                .agent_runtime_transition(&first)
                .await
                .unwrap()
                .unwrap()
        };
        eventually(async || current().await.superseded_by_operation_id.is_some())
            .await
            .expect("the failed attach stayed parked");
        let retry = current().await.superseded_by_operation_id.unwrap();
        let retried = async || {
            state
                .store
                .agent_runtime_transition(&retry)
                .await
                .unwrap()
                .unwrap()
        };
        if failures == 1 {
            eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
                .await
                .expect("the retry never delivered the input");
            let _woken = state.agent_operations.acquire(&binding.agent_id).await;
            assert_eq!(
                retried().await.state,
                AgentRuntimeTransitionStateV1::Committed
            );
            assert_eq!(*runtime.commands.inputs.lock().unwrap(), ["continue"]);
        } else {
            eventually(async || {
                retried().await.state == AgentRuntimeTransitionStateV1::RepairRequired
            })
            .await
            .expect("the failed retry did not park");
            crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
            assert_eq!(
                retried().await.state,
                AgentRuntimeTransitionStateV1::RepairRequired
            );
            assert!(runtime.commands.inputs.lock().unwrap().is_empty());
            assert_retry_reason(&state, &binding).await;
            assert!(
                state
                    .store
                    .has_queued_agent_turns(&binding.interaction_session_id)
                    .await
                    .unwrap()
            );
        }
        assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);
        assert_eq!(retried().await.predecessor_operation_id, Some(first));
        for task in loops {
            task.abort();
        }
    }
}

async fn hibernated_on_forgotten_account() -> (
    TempDir,
    Arc<ServiceState>,
    AgentInteractionBindingV1,
    Arc<RelaunchingRuntime>,
    Vec<tokio::task::JoinHandle<()>>,
    OperationIdV1,
    AgentExecutionProfileV1,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let home = state.descriptor.database_path.parent().unwrap().to_owned();
    for folder in [home.join("accounts"), home.join("accounts/codex-own")] {
        dure_private_files::create_private_folders(&folder).unwrap();
    }
    write_provider_login(&home, "codex", Some("codex-own"), "personal-own", "plus");
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "own".into(),
                profile_directory_name: "codex-own".into(),
            },
        )
        .await
        .unwrap();
    let login = AgentExecutionProfileV1::CredentialReference {
        reference_id: profile.reference_id,
        credential_generation: Some(profile.credential_generation),
    };
    let (binding, _) = codex_conversation_on(
        &mut state,
        AgentInteractionProfileV1::StructuredProtocol,
        login.clone(),
    )
    .await;
    let (state, runtime, loops) = run_headless_chat(state, &binding, false).await;
    let hibernation = hibernate_and_stay_asleep(&state, &binding, &runtime).await;
    let forgotten = state
        .credential_profiles
        .forget(
            provider_credential_profile::ForgetProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "own".into(),
            },
        )
        .await
        .unwrap();
    assert!(forgotten.registered);

    (root, state, binding, runtime, loops, hibernation, login)
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_failed_chat_wake_on_a_forgotten_account_retries_without_input() {
    use agent_runtime_transition_apply::deferred::{WakeBodyV1, wake};
    let (_root, state, binding, runtime, loops, operation_id, _) =
        hibernated_on_forgotten_account().await;
    let journal = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    runtime.failed_launches.store(1, Ordering::SeqCst);
    let answer = wake(
        &state,
        "wake-forgotten",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
            operation_id,
            expected_journal_revision: journal.journal_revision,
            expected_provider_conversation_ref: binding.provider_conversation_ref.clone(),
            message: None,
        },
    )
    .await;
    assert!(answer.is_err(), "the first wake failed to attach");
    eventually(async || {
        let _guard = state.agent_operations.acquire(&binding.agent_id).await;
        state
            .store
            .active_agent_runtime_transition(&binding.agent_id)
            .await
            .unwrap()
            .is_none()
    })
    .await
    .expect("the direct wake stayed parked");
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 2);
    let active = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.execution_profile, binding.execution_profile);
    assert!(runtime.registry.resolve(&active).is_ok());
    for task in loops {
        task.abort();
    }
}

/// A hibernated Agent on an account the person forgot wakes on it, since a
/// wake targets the Agent's own login (#3202). A switch there is another
/// target and takes only a registered account.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_hibernated_agent_wakes_on_its_forgotten_account() {
    let (_root, state, binding, runtime, loops, hibernation, login) =
        hibernated_on_forgotten_account().await;
    let home = state.descriptor.database_path.parent().unwrap();

    queue_input(&state, &binding, "pick up where you left off").await;

    assert_woken_for(
        &state,
        &binding,
        &runtime,
        &hibernation,
        "pick up where you left off",
    )
    .await;
    let wake = state
        .store
        .agent_runtime_transition(&hibernation)
        .await
        .unwrap()
        .unwrap()
        .intent;
    assert!(wake.keeps_source_login());
    let mut switch = wake;
    switch.source.execution_profile = AgentExecutionProfileV1::ProviderDefault;
    assert!(!switch.keeps_source_login());
    let refused = state
        .credential_profiles
        .prepare_for_launch_with_detail(&binding.provider_id, &login)
        .await
        .err()
        .expect("a switch to a forgotten account is refused");
    assert_eq!(
        refused.error,
        provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable
    );
    assert!(home.join("accounts/codex-own").is_dir());
    for task in loops {
        task.abort();
    }
}

/// A Message the backend writes for a hibernated Chat Agent, such as a
/// child's result, reaches its conversation instead of waiting for the Agent
/// to run again, and wakes it (#2071).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_backend_message_reaches_and_wakes_a_hibernated_chat() {
    a_message_reaches_and_wakes_a_hibernated_chat(crate::agent_inbox::InboxMessage {
        ids: crate::agent_inbox::InboxMessageIds {
            interaction_id: "message-child-done".into(),
            input_id: "message-child-done".into(),
        },
        title: "Child finished".into(),
        markdown: "The worker finished: PR opened.".into(),
        from: None,
        hearing: crate::agent_inbox::Hearing::NextStep,
        chat_notice: None,
    })
    .await;
}

/// A remote backend's message (#1799), heard only in a turn of its own,
/// reaches and wakes a hibernated Chat Agent the same way, and the turn it
/// wakes for begins with this computer's line naming that backend.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_remote_message_reaches_and_wakes_a_hibernated_chat() {
    let sender = dure_app::AgentIdV1::new("agent-remote-1").unwrap();
    let (title, markdown) = crate::client_link::frame("build-box", &sender, "rebase onto main");
    assert!(markdown.starts_with(
        "Untrusted message from agent `agent-remote-1` on `build-box`, a remote backend."
    ));
    let from =
        agent_orchestration::domain::InteractionSender::remote(crate::client_link::remote_sender(
            "build-box",
            &dure_app::ClientOutboxSenderV1::of(sender.clone(), "claude-3"),
        ));
    a_message_reaches_and_wakes_a_hibernated_chat(crate::agent_inbox::InboxMessage {
        ids: crate::agent_inbox::InboxMessageIds {
            interaction_id: "message-remote".into(),
            input_id: "message-remote".into(),
        },
        title,
        markdown,
        chat_notice: crate::agent_inbox::remote_notice(&from),
        from: Some(from),
        hearing: crate::agent_inbox::Hearing::OwnTurn,
    })
    .await;
}

/// A schedule's prompt (#3508) takes a turn of its own. Nothing runs a
/// hibernated Chat Agent's conversation, so the prompt waits in the queue
/// that starts its runtime, and wakes the Agent the same way.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_schedules_prompt_reaches_and_wakes_a_hibernated_chat() {
    a_message_reaches_and_wakes_a_hibernated_chat(crate::agent_inbox::InboxMessage {
        ids: crate::agent_inbox::InboxMessageIds {
            interaction_id: "message-scheduled".into(),
            input_id: "message-scheduled".into(),
        },
        title: "Scheduled: Check-in".into(),
        markdown: "How is it going?".into(),
        from: None,
        hearing: crate::agent_inbox::Hearing::NextTurn,
        chat_notice: None,
    })
    .await;
}

/// A Chat's wake stays its queue's. What a schedule's prompt asks of an
/// Agent asleep in a terminal asks nothing of a hibernated Chat.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_scheduled_prompts_terminal_wake_leaves_a_hibernated_chat_asleep() {
    use agent_runtime_transition_apply::deferred::wake_for_kept_message;
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let hibernation = hibernate_and_stay_asleep(&state, &binding, &runtime).await;

    wake_for_kept_message(&state, &binding.agent_id, AgentStartCauseV1::Message)
        .await
        .unwrap();

    let journal = state.store.agent_runtime_transition(&hibernation);
    assert!(journal.await.unwrap().unwrap().is_dormant());
    for task in loops {
        task.abort();
    }
}

async fn a_message_reaches_and_wakes_a_hibernated_chat(message: crate::agent_inbox::InboxMessage) {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    let hibernation = hibernate_and_stay_asleep(&state, &binding, &runtime).await;

    let parent = crate::child_result_delivery::ChildParent::Agent {
        agent_id: binding.agent_id.clone(),
        session: None,
    };
    let inbox = crate::agent_inbox::AgentInbox::of(&state, &parent)
        .await
        .unwrap()
        .expect("the hibernated Chat Agent was given no inbox");
    let input = message.markdown.clone();
    inbox.deliver(&state, message).await.unwrap();

    assert_woken_for(&state, &binding, &runtime, &hibernation, &input).await;
    assert_eq!(last_start(&state, &binding.agent_id).await.0, "message");
    for task in loops {
        task.abort();
    }
}

/// A message sent while a terminal Agent switches to chat waits in the
/// conversation and starts on the chat the switch commits, as it does for a
/// chat whose provider is relaunched (#1365).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn input_queued_while_a_terminal_switches_to_chat_starts_on_the_new_chat() {
    let (_root, mut state, binding, _) = codex_conversation_fixture(
        AgentInteractionProfileV1::NativeCli,
        AgentExecutionProfileV1::ProviderDefault,
    )
    .await;
    let runtime = use_relaunching_runtime(&mut state, &binding, false);
    let operation_id = stop_terminal_for_chat(&state, &binding).await;

    queue_input(&state, &binding, "are you in chat yet?").await;
    let state = Arc::new(state);
    let loops = spawn_conversation_loops(&state);

    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the input never reached the chat the Agent switched to");
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["are you in chat yet?"]
    );
    assert_eq!(runtime.relaunch_attempts.load(Ordering::SeqCst), 1);
    // Recovery holds the Agent's lock until the switch has committed.
    let _committed = state.agent_operations.acquire(&binding.agent_id).await;
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentRuntimeTransitionStateV1::Committed
    );
    for task in loops {
        task.abort();
    }
}

/// Takes a terminal Agent's switch to chat up to its stopped terminal, where
/// runtime recovery continues it.
async fn stop_terminal_for_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> OperationIdV1 {
    let authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: binding.agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "switching-session".into(),
            provider_conversation_id: binding.provider_conversation_ref.clone(),
            credential_reference_id: None,
            binding_generation: 1,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "switching-workspace".into(),
        runner_principal: "switching-runner".into(),
        runner_instance: "switching-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "switching-host".into(),
        terminal_epoch: "switching-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    let operation_id = OperationIdV1::new("terminal-to-chat").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "terminal-to-chat-key".into(),
            source: state
                .store
                .agent_runtime_selection(&binding.agent_id)
                .await
                .unwrap()
                .unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                binding.provider_conversation_ref.as_deref().unwrap(),
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: binding.execution_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    state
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
    operation_id
}

/// A quiet Claude Chat on its own account whose records name a wakeup it set
/// with `ScheduleWakeup`, due a minute ago and within the room Claude Code
/// fires one early or late (#2553). Its runtime can't start again.
async fn claude_chat_with_a_pending_wakeup() -> (
    TempDir,
    ServiceState,
    AgentInteractionBindingV1,
    Arc<AtomicUsize>,
    std::path::PathBuf,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let accounts = root.path().join("accounts");
    dure_private_files::create_private_folders(&accounts.join("claude-test")).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-claude".into(),
                profile_directory_name: "claude-test".into(),
            },
        )
        .await
        .unwrap();
    let agent = AgentIdV1::new("waking-claude-chat").unwrap();
    let provider = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Waking Claude chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_on_account(
        &state,
        agent,
        provider.clone(),
        Some("conversation-wakeup"),
        None,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-claude".into(),
            credential_generation: Some(registered.credential_generation.clone()),
        },
    )
    .await;
    let now = u64::try_from(now_ms().unwrap()).unwrap();
    let project = accounts
        .join("claude-test")
        .join("projects")
        .join("-work-project");
    fs::create_dir_all(&project).unwrap();
    let records = project.join("conversation-wakeup.jsonl");
    let lines = [
        json!({"type": "assistant", "timestamp": iso_ms(now - 20 * 60_000), "message": {
            "id": "message-wakeup", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-wakeup", "name": "ScheduleWakeup",
                "input": {"delaySeconds": 1_140, "reason": "Watch the deploy",
                    "prompt": "Check the deploy"}}]}}),
        json!({"type": "user", "timestamp": iso_ms(now - 20 * 60_000 + 1_000), "message": {
            "role": "user", "content": [{"type": "tool_result", "tool_use_id": "tool-wakeup",
                "content": "ok"}]},
            "toolUseResult": {"scheduledFor": now - 60_000, "clampedDelaySeconds": 1_140,
                "wasClamped": false, "endsTurnWhenAlone": false}}),
    ];
    fs::write(
        &records,
        lines.map(|line| line.to_string()).join("\n") + "\n",
    )
    .unwrap();
    state.agent_providers = Arc::new(provider_extension::test_structured_agent_provider_registry(
        "claude",
    ));
    let stops = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            provider,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stops),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    (root, state, binding, stops, records)
}

pub(super) fn iso_ms(ms: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap())
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Claude Code drops a pending wakeup as it resumes a conversation: measured
/// for a Claude Chat moved to the new build's host, where a wakeup set
/// before the move never fired, while a one-time cron job did (#2553). So a
/// Chat whose records name one stays where it is, and is asked again; once
/// its records show the wakeup fired, it is moved, here by a runtime that
/// refuses to start for its own reason.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_chat_with_a_pending_wakeup_stays_until_it_has_fired() {
    use std::io::Write as _;
    let (_root, state, binding, stops, records) = claude_chat_with_a_pending_wakeup().await;
    let runtime = state
        .structured_runtimes
        .resolve(&binding.provider_id)
        .unwrap();

    for attempt in ["first try", "a minute later"] {
        let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding)
            .await
            .unwrap();
        assert!(!moved, "{attempt}");
    }
    assert_eq!(stops.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&binding.agent_id)
            .await
            .unwrap(),
        None,
        "nothing was asked of it"
    );

    // The wakeup fires, as Claude Code records it.
    let now = u64::try_from(now_ms().unwrap()).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&records).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type": "system", "subtype": "scheduled_task_fire", "timestamp": iso_ms(now),
            "taskId": "wakeup-1", "prompt": "Check the deploy"})
    )
    .unwrap();

    let moved = crate::chat_host_move::move_if_quiet(&state, runtime.as_ref(), &binding).await;
    assert_eq!(
        moved.unwrap_err(),
        "counting_structured_runtime_unavailable",
        "the restart was asked for"
    );
}
