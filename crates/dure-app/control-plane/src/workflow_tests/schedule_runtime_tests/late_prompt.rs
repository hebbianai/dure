use super::*;
use crate::agent_conversation::{AgentProviderCommandFuture, AgentProviderCommands, TurnReplies};
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use dure_app::{AgentSpawnJournalStateV1, AgentStartTurnIntentV1};

#[derive(Default)]
pub(in crate::workflow_tests) struct Starts {
    pub(in crate::workflow_tests) accept: AtomicBool,
    pub(in crate::workflow_tests) lost: AtomicBool,
    replies: TurnReplies,
    count: AtomicUsize,
    pub(in crate::workflow_tests) closed: Notify,
    pub(in crate::workflow_tests) first: Notify,
}

impl AgentProviderCommands for Starts {
    fn turn_replies(&self) -> Option<(&TurnReplies, Duration)> {
        Some((&self.replies, Duration::from_secs(30)))
    }

    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            if self.count.fetch_add(1, Ordering::SeqCst) == 0 {
                self.first.notify_one();
                self.closed.notified().await;
                if self.accept.load(Ordering::SeqCst) {
                    return Ok(json!({}));
                }
                return Err(crate::agent_conversation::AgentProviderCommandErrorV1::new(
                    if self.lost.load(Ordering::SeqCst) {
                        dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
                    } else {
                        "connection_closed"
                    },
                    "closed",
                ));
            }
            Ok(json!({}))
        })
    }
    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!() })
    }
    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!() })
    }
}

struct ScheduledChat {
    provider: ProviderIdV1,
    store: Arc<SqliteDomainStore>,
    registry: Arc<AgentConversationRuntimeRegistry>,
    commands: Arc<Starts>,
}

impl structured_provider_runtime::StructuredProviderRuntime for ScheduledChat {
    fn open(
        &self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async move {
            let id = request.agent_id.as_str();
            let binding = AgentInteractionBindingV1 {
                schema_version: 1,
                interaction_session_id: AgentInteractionSessionIdV1::new(format!("chat-{id}"))
                    .unwrap(),
                timeline_epoch: AgentTimelineEpochV1::new(format!("timeline-{id}")).unwrap(),
                agent_id: request.agent_id.clone(),
                provider_id: self.provider.clone(),
                execution_profile: request.execution_profile,
                provider_conversation_ref: None,
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "chat-runtime".into(),
                    provider_epoch: "chat-provider".into(),
                },
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 30,
                updated_at_ms: 30,
            };
            self.store.create_agent_interaction(&binding).await.unwrap();
            self.registry
                .register(binding.clone(), self.commands.clone())
                .unwrap();
            Ok(binding)
        })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a AgentRuntimeTransitionRecordV1,
        _environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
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
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredStopFuture<'a> {
        self.commands.closed.notify_one();
        Box::pin(async { Ok(structured_provider_runtime::StructuredStop::fixture()) })
    }
}

pub(in crate::workflow_tests) fn install(state: &mut ServiceState) -> Arc<Starts> {
    install_on(state, "codex")
}

fn install_on(state: &mut ServiceState, provider: &str) -> Arc<Starts> {
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&[provider]));
    let commands = Arc::new(Starts::default());
    commands.replies.attach(commands.clone());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new(provider).unwrap(),
            Arc::new(ScheduledChat {
                provider: ProviderIdV1::new(provider).unwrap(),
                store: state.store.clone(),
                registry: state.agent_conversation_runtimes.clone(),
                commands: commands.clone(),
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    commands
}

#[tokio::test]
async fn an_unanswered_first_prompt_frees_the_schedule_loop_and_close() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    prepare_project(&root, &state).await;
    let commands = install(&mut state);
    for id in ["first", "second"] {
        let request: SchedulePutRequestV1 = serde_json::from_value(json!({
            "schemaVersion": 1, "scheduleId": id, "expectedRevision": 0,
            "idempotencyKey": id, "name": id, "enabled": true,
            "expression": "* * * * *", "timezone": "UTC",
            "runTemplate": {"projectId": "project-1", "providerId": "codex", "prompt": "Run the task"},
        }))
        .unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
    }
    let state = Arc::new(state);
    let tick = tokio::spawn({
        let state = state.clone();
        async move { schedule_runtime::tick(&state, 120_000).await }
    });
    tokio::time::timeout(HANG_DEADLINE, commands.first.notified())
        .await
        .unwrap();
    clock_advances(Duration::from_secs(31)).await;
    // Git worktree creation and SQLite use real time, outside the simulated wait.
    tokio::time::timeout(HANG_DEADLINE, tick)
        .await
        .expect("second schedule blocked")
        .unwrap()
        .unwrap();
    let occurrences = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(occurrences.len(), 2);
    let mut open = None;
    for occurrence in &occurrences {
        let spawn = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&occurrence.idempotency_key)
            .await
            .unwrap()
            .unwrap();
        if spawn.state == AgentSpawnJournalStateV1::PromptDeliveryUncertain {
            assert_eq!(
                occurrence.error_code.as_deref(),
                Some(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            );
            assert!(open.replace(spawn.plan.agent_id).is_none());
        } else {
            assert_eq!(
                spawn.state,
                AgentSpawnJournalStateV1::Succeeded,
                "{occurrence:?}"
            );
        }
    }
    let agent_id = open.unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1)
            .await
            .unwrap()
            .unwrap()
            .active_turn
            .is_some()
    );
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    assert_eq!(commands.count.load(Ordering::SeqCst), 2);
    let closed = tokio::time::timeout(
        HANG_DEADLINE,
        agent_runtime_close_apply::apply(
            &state,
            "close",
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id,
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(closed["stopped"], true);
}

#[tokio::test]
async fn first_setup_allows_a_chat_to_start_and_receive_its_task() {
    let (root, mut state, launcher, _) =
        crate::workflow_tests::new_agent_tests::backend_launching(Vec::new()).await;
    prepare_project(&root, &state).await;
    crate::workflow_tests::worktree_trust::agy_trusting(&mut state, root.path(), root.path());
    let commands = install_on(&mut state, "antigravity");
    commands.accept.store(true, Ordering::SeqCst);
    commands.closed.notify_one();
    assert!(
        state
            .credential_profiles
            .first_setup_open(
                &ProviderIdV1::new("antigravity").unwrap(),
                &AgentExecutionProfileV1::ProviderDefault,
            )
            .await
    );
    let mut wire = orchestration_backend_request(&state, "chat", "", Value::Null);
    wire.operation = crate::agent_start::OPERATION.into();
    wire.expected.required_capabilities = vec![crate::agent_start::CAPABILITY.into()];
    wire.body = json!({"schemaVersion":1,"idempotencyKey":"chat","note":"Hello",
        "providerId":"antigravity","place":{"kind":"project","projectId":"project-1"},
        "worktree":{"kind":"project_root"}});
    let sent = dispatch(&state, &wire).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    assert!(launcher.requests().is_empty());
    assert_eq!(commands.count.load(Ordering::SeqCst), 1);
}
