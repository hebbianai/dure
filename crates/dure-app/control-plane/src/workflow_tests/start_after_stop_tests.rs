//! #5738: an Agent that rested, or whose last start gave up, starts again
//! after its stop when a person asks, and not before.
use super::child_result_delivery_tests::RecordingCommands;
use super::runtime_transition_deferred_tests::hibernated_native;
use super::*;
use crate::agent_runtime_transition_apply::deferred::{
    HibernateBodyV1, hibernate, wake_for_kept_message,
};
use crate::agent_runtime_transition_apply::{TransitionDriveOutcome, drive_locked};
use crate::service_fixture::held_chat::*;
use crate::structured_provider_runtime::{
    StructuredProviderRuntime, StructuredProviderRuntimeErrorKindV1,
    StructuredProviderRuntimeRegistry,
};
use dure_app::AgentQueuedTurnStore;
use hmux_client::recovery_journal::managed_create_ledger::{
    checkpoint_retirement_exact, finalize_retirement_exact,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Running,
    Resting,
    GaveUp,
    /// It gave up once its replacement had started.
    Held,
}

struct Chat {
    root: TempDir,
    state: ServiceState,
    agent: AgentIdV1,
    runtime: Arc<dyn StructuredProviderRuntime>,
    opened: Arc<AtomicUsize>,
    step: Option<AgentRuntimeTransitionRecordV1>,
}

/// Serves `chat` from `state`, as the backend that it runs in does.
fn serve(state: &mut ServiceState, runtime: &Arc<dyn StructuredProviderRuntime>) {
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new("codex").unwrap(), Arc::clone(runtime))
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(state);
}

async fn active(state: &ServiceState, agent: &AgentIdV1) -> Option<AgentRuntimeTransitionRecordV1> {
    state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
}

impl Chat {
    async fn new(step: Step) -> Self {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        let opened = Arc::new(AtomicUsize::new(usize::from(matches!(
            step,
            Step::Running | Step::Resting
        ))));
        let store = Arc::clone(&state.store);
        let runtime: Arc<dyn StructuredProviderRuntime> = if step == Step::Held {
            Arc::new(ReplacementLineageRuntime {
                store,
                open_count: Arc::clone(&opened),
                retire_count: Arc::default(),
                observed_replacement_authorities: Arc::default(),
            })
        } else {
            Arc::new(RepairableReplacementRuntime {
                store,
                stop_count: Arc::default(),
                open_count: Arc::clone(&opened),
                first_failure_kind: StructuredProviderRuntimeErrorKindV1::CredentialUnavailable,
                second_failure_kind: None,
                succeed_on_retry: true,
            })
        };
        serve(&mut state, &runtime);
        let agent = if step == Step::Held {
            let (agent, _, _) = admit_structured_credential_transition(&state).await;
            queue_message(&state, &agent).await;
            let outcome = drive_locked(&state, active(&state, &agent).await.unwrap(), None).await;
            assert!(matches!(
                outcome,
                Ok(TransitionDriveOutcome::RepairRequired)
            ));
            agent
        } else {
            let agent = AgentIdV1::new("chat").unwrap();
            let provider = ProviderIdV1::new("codex").unwrap();
            state
                .store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent.clone(),
                    provider_id: provider.clone(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    display_name: "Chat".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            initialize_structured_source_for_provider(&state, agent.clone(), provider).await;
            if step == Step::Resting {
                put_to_rest(&state, &agent, "rest").await;
            }
            if step == Step::GaveUp {
                let gave_up = hibernate(
                    &state,
                    "restart",
                    HibernateBodyV1 {
                        schema_version: 1,
                        agent_id: agent.clone(),
                        expected_source_revision: 1,
                        expected_idle: None,
                        wake_after_stop: true,
                        scheduled_work_holds: false,
                        stop_background_work: false,
                        stop_processes: Vec::new(),
                        ended_conversation: None,
                    },
                )
                .await;
                assert!(gave_up.is_err());
            }
            queue_message(&state, &agent).await;
            agent
        };
        let step_record = active(&state, &agent).await;
        assert_eq!(
            step_record
                .as_ref()
                .map(|step| (step.is_dormant(), step.replacement_authority.is_some())),
            match step {
                Step::Running => None,
                Step::Resting => Some((true, false)),
                Step::GaveUp => Some((false, false)),
                Step::Held => Some((false, true)),
            },
            "{step_record:?}"
        );
        Self {
            root,
            state,
            agent,
            runtime,
            opened,
            step: step_record,
        }
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    async fn restart(&mut self) {
        let database = self.root.path().join("domain.sqlite");
        self.state = reopen_goal_runtime_fixture(&self.state, &database).await;
        serve(&mut self.state, &self.runtime);
    }

    async fn binding(&self) -> AgentInteractionBindingV1 {
        self.state
            .store
            .agent_interaction_for_agent(&self.agent)
            .await
            .unwrap()
            .unwrap()
    }
}

/// Recovery and delivery of queued messages, for as long as `settled` needs,
/// or a moment when there is nothing to wait for.
async fn run_backend(
    state: ServiceState,
    settled: Option<impl AsyncFn() -> bool>,
) -> Arc<ServiceState> {
    let state = Arc::new(state);
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
    let delivery = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    if let Some(settled) = settled {
        eventually(settled).await.expect("the backend settles");
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    for task in [recovery, delivery] {
        task.abort();
        let _ = task.await;
    }
    state
}

async fn chat_starts_again(step: Step) {
    let mut chat = Chat::new(step).await;
    let source = chat.binding().await;
    let before = chat.opened();
    let queued = stop_wait(&chat.state, &chat.agent).await;
    let stopped = active(&chat.state, &chat.agent).await;
    assert_eq!(stopped, chat.step, "the stop keeps the step");

    // Nothing of its own starts it: a backend restart, recovery, a message.
    chat.restart().await;
    let agent = chat.agent.clone();
    let state = run_backend(chat.state, None::<fn() -> std::future::Ready<bool>>).await;
    assert!(
        !wake_for_kept_message(&state, &agent, AgentStartCauseV1::Schedule)
            .await
            .unwrap()
    );
    assert_quiet(&state, &agent, &queued).await;
    chat.state = Arc::into_inner(state).expect("the backend's tasks ended");
    assert_eq!(chat.opened(), before);
    assert_eq!(active(&chat.state, &agent).await, stopped);

    // A request about the step it saw before the stop is out of date.
    if let Some(step) = &chat.step {
        let stale = start(&chat.state, "stale", &agent, |body| {
            body.expected_operation_id = Some(step.intent.operation_id.clone());
        })
        .await;
        assert_eq!(stale.unwrap_err().code, "agent_runtime_transition_conflict");
        assert_eq!(active(&chat.state, &agent).await, stopped);
    }

    let (left, right) = tokio::join!(
        start(&chat.state, "left", &agent, |_| {}),
        start(&chat.state, "right", &agent, |_| {})
    );
    assert!(left.is_ok() != right.is_ok(), "{left:?} {right:?}");
    let (won, receipt, lost) = match (left, right) {
        (Ok(won), Err(lost)) => ("left", won, lost),
        (Err(lost), Ok(won)) => ("right", won, lost),
        _ => unreachable!(),
    };
    assert_eq!(lost.code, "agent_runtime_transition_conflict");
    let replayed = start(&chat.state, won, &agent, |body| {
        body.expected_source_revision = Some(1);
    })
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(replayed).unwrap(),
        serde_json::to_value(receipt).unwrap()
    );
    assert_eq!(chat.opened(), before + 1, "one start");
    let started = chat.binding().await;
    assert_eq!(
        started.provider_conversation_ref.as_deref(),
        Some("conversation-retained")
    );
    assert_eq!(
        started.interaction_session_id,
        source.interaction_session_id
    );
    assert_eq!(
        started.execution_profile,
        AgentExecutionProfileV1::ProviderDefault,
        "on the account the request named"
    );
    assert_eq!(active(&chat.state, &agent).await, None);

    let provider = Arc::new(RecordingCommands::default());
    chat.state
        .agent_conversation_runtimes
        .register(started, provider.clone())
        .unwrap();
    let typed = Arc::clone(&provider);
    let state = run_backend(chat.state, Some(async || !typed.inputs().is_empty())).await;
    assert_eq!(provider.inputs(), ["Still unsent"], "delivered once");
    let left = state
        .store
        .read_queued_agent_turns(&queued.interaction_session_id, 0)
        .await
        .unwrap();
    assert!(left.inputs.is_empty(), "{left:?}");
}

#[tokio::test]
async fn a_running_chat_starts_again_after_its_stop() {
    Box::pin(chat_starts_again(Step::Running)).await;
}

#[tokio::test]
async fn a_resting_chat_starts_again_after_its_stop() {
    Box::pin(chat_starts_again(Step::Resting)).await;
}

#[tokio::test]
async fn a_chat_whose_start_gave_up_starts_again_after_its_stop() {
    Box::pin(chat_starts_again(Step::GaveUp)).await;
}

#[tokio::test]
async fn a_chat_that_gave_up_with_a_started_replacement_starts_again_after_its_stop() {
    Box::pin(chat_starts_again(Step::Held)).await;
}

#[tokio::test]
async fn a_removed_agent_stays_ended_whatever_step_it_left() {
    for step in [Step::Resting, Step::GaveUp, Step::Held] {
        let chat = Box::pin(Chat::new(step)).await;
        let before = chat.opened();
        stop_wait(&chat.state, &chat.agent).await;
        let close = chat
            .state
            .store
            .effective_agent_runtime_close(&chat.agent)
            .await
            .unwrap()
            .unwrap();
        chat.state
            .store
            .admit_agent_runtime_removal(
                &close.intent,
                &dure_app::AgentRuntimeRemovalPlanV1 {
                    checkout: None,
                    managed_roots: Vec::new(),
                },
            )
            .await
            .unwrap();
        let refused = start(&chat.state, "start", &chat.agent, |_| {}).await;
        assert_eq!(refused.unwrap_err().code, "agent_runtime_source_removed");
        assert_eq!(chat.opened(), before);
        assert_eq!(active(&chat.state, &chat.agent).await, chat.step);
    }
}

/// A started terminal that the step holds, whose process ended.
async fn hold_ended_terminal(state: &ServiceState, woken: &AgentRuntimeTransitionRecordV1) {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority: source } =
        &woken.intent.source_authority
    else {
        unreachable!()
    };
    let session = WorkflowSessionGenerationV1 {
        session_id: "session-given-up".into(),
        workspace_id: "workspace-1".into(),
        provider_id: woken.intent.source.provider_id.clone(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    complete_fixture_managed_create(state, &session, "given-up");
    let mut held = rehost::runtime_transition_target_authority(
        &source.binding.agent_id,
        &session,
        source.binding.binding_generation + 1,
        "unused",
        woken.updated_at_ms,
    );
    held.binding.credential_reference_id = None;
    held.binding.provider_conversation_id = source.binding.provider_conversation_id.clone();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&held)
        .await
        .unwrap();
    let request = ManagedStopRequest::new("ended", &session.session_id, &session.workspace_id)
        .unwrap()
        .with_expected_fence(
            &session.runner_principal,
            &session.runner_instance,
            2,
            &session.host_instance_id,
            &session.terminal_epoch,
        )
        .unwrap();
    let ended =
        ManagedStopReceipt::from_request(&request, ManagedStopOutcome::AlreadyExited, "ended")
            .unwrap();
    let discovery = &state.hmux_identity.discovery_root;
    checkpoint_retirement_exact(discovery, &ended).unwrap();
    finalize_retirement_exact(discovery, &ended).unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: woken.intent.operation_id.clone(),
            expected_journal_revision: woken.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::AuthorityPublishFailed,
                    "fixture_commit_refused",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::NativeCli { authority: held },
                    ))),
                },
            },
            advanced_at_ms: woken.updated_at_ms + 1,
        })
        .await
        .unwrap();
}

async fn terminal_session(state: &ServiceState, agent: &AgentIdV1) -> WorkflowSessionGenerationV1 {
    let authority = state.store.agent_checkpoint_binding_authority(agent).await;
    WorkflowSessionGenerationV1::from_checkpoint_authority(
        &authority.unwrap().unwrap(),
        &ProviderIdV1::new("codex").unwrap(),
    )
}

async fn terminal_starts_again(step: Step) {
    let (_root, mut state, launcher, asleep, worktree) =
        hibernated_native("terminal", "codex").await;
    make_fixture_mutation_authority(&mut state);
    // The person's unsent text holds the message's wake once.
    let prompts = FakePromptDeliverer::new(vec![
        DeliveryOutcome::Fail("hmux_input_draft_pending", false),
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    // The fixture's Hmux completes no stop: one asked of it here would fail.
    let agent = asleep.intent.source.agent_id.clone();
    let source = terminal_session(&state, &agent).await;
    rehost::write_ready_hmux_session(&state, &source, "conversation-asleep");
    let mut run = existing_session_run_body();
    run["session"] = json!(source);
    let created = invoke_orchestration(&state, "inbox", "run.create", run).await;
    let endpoint = created["receipt"]["context"]["endpointFence"]["endpointRef"].clone();
    let sent_at = now_ms().unwrap();
    let message = |id: &str| {
        json!({
            "schemaVersion": 1, "session": source, "expectedEndpointRef": endpoint,
            "idempotencyKey": id, "interactionId": id, "title": "Go on",
            "descriptionMarkdown": "Please go on.", "openedAtMs": sent_at,
        })
    };
    let open = "interaction.message.open.exact-session";
    invoke_orchestration(&state, "queued", open, message("queued")).await;
    assert_eq!(prompts.requests().len(), 1, "its wake is held");
    let shown = state
        .hmux_identity
        .discovery_root
        .join("current-session.json");
    let mut ended: Value = serde_json::from_slice(&fs::read(&shown).unwrap()).unwrap();
    ended["lifecycle"] = json!("exited");
    ended["health"] = json!("exited");
    fs::write(&shown, ended.to_string()).unwrap();
    if step != Step::Resting {
        let dure_app::AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken) = state
            .store
            .authorize_agent_runtime_transition_wake(
                &dure_app::AgentRuntimeTransitionWakeRequestV1 {
                    schema_version: 1,
                    operation_id: asleep.intent.operation_id.clone(),
                    expected_journal_revision: asleep.journal_revision,
                    wake_operation_id: OperationIdV1::new("wake").unwrap(),
                    woken_at_ms: asleep.updated_at_ms + 1,
                },
            )
            .await
            .unwrap()
        else {
            panic!("a first wake is authorized")
        };
        if step == Step::Held {
            hold_ended_terminal(&state, &woken).await;
        } else {
            launcher
                .outcomes
                .lock()
                .unwrap()
                .push_front(LaunchOutcome::Reject("fixture_start_refused"));
            let outcome = drive_locked(&state, woken, None).await;
            assert!(matches!(
                outcome,
                Ok(TransitionDriveOutcome::RepairRequired)
            ));
        }
    }
    let parked = active(&state, &agent).await.unwrap();
    let launched = launcher.requests().len();
    let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    };
    agent_runtime_close_apply::apply(&state, "stop", stop)
        .await
        .unwrap();
    assert_eq!(active(&state, &agent).await.as_ref(), Some(&parked));

    let state = run_backend(state, None::<fn() -> std::future::Ready<bool>>).await;
    let later = sent_at + 60 * 60 * 1000;
    interaction_wake::retry_queued_wakes(&state, later, &mut Default::default()).await;
    let new = orchestration_backend_request(&state, "new", open, message("new"));
    let refused = dispatch(&state, &new).await.unwrap_err();
    assert_eq!(
        refused.details,
        Some(json!({ "reasonCode": "hmux_session_exited" }))
    );
    assert!(
        !wake_for_kept_message(&state, &agent, AgentStartCauseV1::Schedule)
            .await
            .unwrap()
    );
    assert_eq!(active(&state, &agent).await, Some(parked));
    assert_eq!(launcher.requests().len(), launched, "nothing starts it");
    assert_eq!(prompts.requests().len(), 1, "still queued");

    let (operation, _) =
        agent_runtime_transition_apply::runtime_transition_identity("start").unwrap();
    let identity = dure_app::agent_runtime_native_launch_identity_v1(&operation);
    let session = WorkflowSessionGenerationV1 {
        session_id: identity.session_id,
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    rehost::write_ready_hmux_session(&state, &session, "conversation-asleep");
    for _ in 0..2 {
        start(&state, "start", &agent, |body| {
            body.expected_source_revision = Some(1);
        })
        .await
        .unwrap();
    }
    let requests = launcher.requests();
    assert_eq!(requests.len(), launched + 1, "one start");
    let started = requests.last().unwrap();
    assert_eq!(
        started.provider_conversation_ref.as_deref(),
        Some("conversation-asleep")
    );
    assert_eq!(Path::new(&started.working_directory), worktree);
    assert_eq!(active(&state, &agent).await, None);

    assert_eq!(terminal_session(&state, &agent).await, session);
    for at in [later, 2 * later] {
        interaction_wake::retry_queued_wakes(&state, at, &mut Default::default()).await;
    }
    let delivered = prompts.requests();
    assert_eq!(delivered.len(), 2, "delivered once");
    assert_eq!(delivered[1].session, session);
}

#[tokio::test]
async fn a_resting_terminal_starts_again_after_its_stop() {
    Box::pin(terminal_starts_again(Step::Resting)).await;
}

#[tokio::test]
async fn a_terminal_whose_start_gave_up_starts_again_after_its_stop() {
    Box::pin(terminal_starts_again(Step::GaveUp)).await;
}

#[tokio::test]
async fn a_terminal_that_gave_up_with_a_started_replacement_starts_again_after_its_stop() {
    Box::pin(terminal_starts_again(Step::Held)).await;
}
