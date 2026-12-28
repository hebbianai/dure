use super::*;
use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::agent_conversation_api::{AgentConversationApi, AgentConversationRuntimeRegistry};
use crate::agent_inbox::Hearing;
use dure_app::{
    AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL, AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore,
    AgentGoalWriter, AgentProviderEventCommitV1, AgentProviderEventIdentityV1,
    AgentQueuedTurnStore, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMutationV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineStore,
};

struct GoalCommands {
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    store: Arc<SqliteDomainStore>,
    calls: StdMutex<BTreeMap<String, Vec<String>>>,
    observed: Notify,
    hold: Notify,
    held_agent: Option<String>,
    fail: bool,
}

impl AgentProviderCommands for GoalCommands {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let count = {
                let mut calls = self.calls.lock().unwrap();
                let agent = calls.entry(binding.agent_id.to_string()).or_default();
                agent.push(intent.input.clone());
                agent.len()
            };
            self.observed.notify_one();
            if self.fail {
                return Err(crate::agent_conversation::AgentProviderCommandErrorV1::new(
                    "fixture_start_failed",
                    "fixture failure",
                ));
            }
            if self.held_agent.as_deref() == Some(binding.agent_id.as_str()) {
                self.hold.notified().await;
            }
            // After any event a test committed in the conversation itself.
            let sequence = self
                .service
                .provider_cursor(&binding.interaction_session_id, &binding.runtime)
                .await
                .unwrap()
                .committed_through_sequence
                + 1;
            if count >= 2
                && let Some(goal) = self.store.agent_goal(&binding.agent_id).await.unwrap()
            {
                self.store
                    .put_agent_goal(
                        &AgentGoalPutRequestV1 {
                            schema_version: 1,
                            agent_id: binding.agent_id.clone(),
                            expected_revision: goal.revision,
                            idempotency_key: format!("provider-complete-goal-{count}"),
                            objective: goal.objective,
                            status: AgentGoalStatusV1::Complete,
                            detail: Some("Both segments are complete".into()),
                        },
                        AgentGoalWriter::Agent,
                        now_ms().unwrap(),
                    )
                    .await
                    .unwrap();
            }
            self.service
                .commit_provider_event(&AgentProviderEventCommitV1 {
                    schema_version: 1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    event: AgentProviderEventIdentityV1 {
                        runtime: binding.runtime.clone(),
                        sequence,
                    },
                    source_fingerprint: format!("goal-event-{count}"),
                    recorded_at_ms: now_ms().unwrap(),
                    mutations: vec![AgentTimelineMutationV1::Append {
                        item: AgentTimelineItemDraftV1 {
                            item_id: AgentTimelineItemIdV1::new(format!("goal-segment-{count}"))
                                .unwrap(),
                            turn_id: Some(intent.turn_id.clone()),
                            client_message_id: Some(intent.client_message_id.clone()),
                            provider_message_id: None,
                            created_at_ms: now_ms().unwrap(),
                            body: AgentTimelineItemBodyV1::Lifecycle {
                                state: AgentTimelineLifecycleStateV1::TurnCompleted,
                                detail: None,
                            },
                        },
                    }],
                })
                .await
                .unwrap();
            Ok(json!({ "accepted": true }))
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("this fixture does not answer questions") })
    }
    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { unreachable!("this fixture does not interrupt") })
    }
}

async fn goal_fixture(
    held_agent: Option<&str>,
    fail: bool,
) -> (TempDir, Arc<ServiceState>, Arc<GoalCommands>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let service = Arc::new(AgentConversationService::new(Arc::clone(&state.store)));
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    let commands = Arc::new(GoalCommands {
        service: Arc::clone(&service),
        store: Arc::clone(&state.store),
        calls: StdMutex::new(BTreeMap::new()),
        observed: Notify::new(),
        hold: Notify::new(),
        held_agent: held_agent.map(Into::into),
        fail,
    });
    for id in ["goal-a", "goal-b"] {
        let agent_id = AgentIdV1::new(id).unwrap();
        let provider_id = ProviderIdV1::new("provider.goal-fixture").unwrap();
        state
            .store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: id.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let binding = AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new(format!("conversation-{id}"))
                .unwrap(),
            agent_id,
            provider_id,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some(format!("provider-{id}")),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: format!("runtime-{id}"),
                provider_epoch: "epoch-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new(format!("timeline-{id}")).unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        service.create(&binding).await.unwrap();
        registry.register(binding, commands.clone()).unwrap();
    }
    state.agent_conversation_runtimes = Arc::clone(&registry);
    state.agent_conversations = Arc::new(AgentConversationApi::new(service, registry));
    (root, Arc::new(state), commands)
}

async fn put_response(state: &Arc<ServiceState>, id: &str, revision: u64, status: &str) -> Value {
    request_over_test_connection(Arc::clone(state), "agent_goal.put", "agent_goal.v1",
        json!({ "schemaVersion": 1, "agentId": id, "expectedRevision": revision,
            "idempotencyKey": format!("{id}-{revision}-{status}"), "objective": "Finish both segments and check the result",
            "status": status, "detail": null })).await
}

pub(super) async fn put(state: &Arc<ServiceState>, id: &str, revision: u64, status: &str) -> Value {
    let response = put_response(state, id, revision, status).await;
    assert_eq!(response["kind"], BACKEND_RESPONSE_KIND, "{response}");
    response["result"]["goal"].clone()
}

async fn get_response(state: &Arc<ServiceState>, id: &str) -> Value {
    request_over_test_connection(
        Arc::clone(state),
        "agent_goal.get",
        "agent_goal.v1",
        json!({ "schemaVersion": 1, "agentId": id }),
    )
    .await
}

/// An Agent registered the way a native CLI launch (for example `dure run`)
/// registers it: a durable Agent record and a `native_cli` runtime selection,
/// with no interaction binding in the common conversation API.
async fn agent_without_conversation(
    id: &str,
    selection: Option<AgentInteractionProfileV1>,
) -> (TempDir, Arc<ServiceState>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new(id).unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: id.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    if let Some(interaction_profile) = selection {
        state
            .store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id,
                provider_id,
                interaction_profile,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
    }
    (root, Arc::new(state))
}

async fn wait_for_idle(state: &ServiceState, id: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let binding = state
                .store
                .agent_interaction_for_agent(&AgentIdV1::new(id).unwrap())
                .await
                .unwrap()
                .unwrap();
            let read = state
                .store
                .read_agent_timeline(&AgentTimelineReadRequestV1 {
                    schema_version: 1,
                    interaction_session_id: binding.interaction_session_id,
                    direction: AgentTimelineReadDirectionV1::Tail,
                    cursor: None,
                    limit: 1,
                })
                .await
                .unwrap();
            if matches!(read, AgentTimelineReadV1::Page { page } if page.active_turn.is_none()) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn wait_for_status(state: &ServiceState, id: &str, status: AgentGoalStatusV1) {
    let outcome = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if state
                .store
                .agent_goal(&AgentIdV1::new(id).unwrap())
                .await
                .unwrap()
                .is_some_and(|goal| goal.status == status)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        outcome.is_ok(),
        "goal {id} did not reach {status:?}: {:?}",
        state
            .store
            .agent_goal(&AgentIdV1::new(id).unwrap())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn unsupported_steering_reaches_the_client_without_private_provider_details() {
    use dure_app::AgentQueuedTurnStore;
    let (_root, state, commands) = goal_fixture(None, false).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&AgentIdV1::new("goal-a").unwrap())
        .await
        .unwrap()
        .unwrap();
    let active = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("active-turn").unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new("active-input").unwrap(),
        input: "Original work".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .store
        .record_agent_turn_intent(&active, None)
        .await
        .unwrap();
    let steer = AgentStartTurnIntentV1 {
        client_message_id: dure_app::AgentClientMessageIdV1::new("steering-input").unwrap(),
        input: "Next direction".into(),
        ..active.clone()
    };
    for _ in 0..2 {
        let response = request_over_test_connection(
            Arc::clone(&state),
            "agent_conversation.steer_turn",
            "agent_conversation.steer_turn",
            serde_json::to_value(&steer).unwrap(),
        )
        .await;
        assert_eq!(
            response["error"]["code"], "agent_conversation_steer_unsupported",
            "{response}"
        );
        assert_eq!(response["error"]["details"]["disposition"], "terminal");
        assert!(!response.to_string().contains("this provider cannot accept"));
    }
    assert!(commands.calls.lock().unwrap().is_empty());
    // Refused before it was recorded: no row says it reached the turn.
    assert!(
        state
            .store
            .inspect_agent_input(&steer.interaction_session_id, &steer.client_message_id)
            .await
            .unwrap()
            .is_none()
    );
    let queued = AgentStartTurnIntentV1 {
        client_message_id: dure_app::AgentClientMessageIdV1::new("queued-direction").unwrap(),
        turn_id: dure_app::AgentTurnIdV1::new("next-turn").unwrap(),
        ..steer
    };
    let admission = request_over_test_connection(
        Arc::clone(&state),
        "agent_conversation.enqueue_turn",
        "agent_conversation.enqueue_turn",
        serde_json::to_value(&queued).unwrap(),
    )
    .await;
    assert_eq!(admission["result"]["receipt"]["state"], "queued");
    assert!(commands.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn queued_input_runs_without_a_view_and_recovers_from_a_missed_notification() {
    use dure_app::AgentQueuedTurnStore;
    let (_root, state, commands) = goal_fixture(None, false).await;
    let binding = state
        .store
        .agent_interaction_for_agent(&AgentIdV1::new("goal-a").unwrap())
        .await
        .unwrap()
        .unwrap();
    let intent = |index| AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new(format!("queued-{index}")).unwrap(),
        client_message_id: dure_app::AgentClientMessageIdV1::new(format!("queued-input-{index}"))
            .unwrap(),
        input: format!("Human queued instruction {index}"),
        requested_at_ms: now_ms().unwrap(),
    };
    let first = intent(1);
    let second = intent(2);
    // Admission predates the execution loop. No view or subscriber owns it.
    for input in [&first, &second] {
        let response = request_over_test_connection(
            Arc::clone(&state),
            "agent_conversation.enqueue_turn",
            "agent_conversation.enqueue_turn",
            serde_json::to_value(input).unwrap(),
        )
        .await;
        assert_eq!(response["kind"], BACKEND_RESPONSE_KIND, "{response}");
        assert_eq!(response["result"]["receipt"]["state"], "queued");
    }
    let read_queue = request_over_test_connection(Arc::clone(&state), "agent_conversation.read_queue", "agent_conversation.read_queue",
        json!({"schemaVersion": 1, "interactionSessionId": binding.interaction_session_id, "afterSequence": 0})).await;
    assert_eq!(read_queue["kind"], BACKEND_RESPONSE_KIND, "{read_queue}");
    assert_eq!(
        read_queue["result"]["page"]["inputs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let inspect_input = request_over_test_connection(Arc::clone(&state), "agent_conversation.inspect_input", "agent_conversation.inspect_input",
        json!({"schemaVersion": 1, "interactionSessionId": binding.interaction_session_id, "clientMessageId": first.client_message_id})).await;
    assert_eq!(
        inspect_input["kind"], BACKEND_RESPONSE_KIND,
        "{inspect_input}"
    );
    assert_eq!(inspect_input["result"]["input"]["kind"], "queued");
    assert_eq!(
        inspect_input["result"]["input"]["receipt"]["intent"],
        serde_json::to_value(&first).unwrap()
    );
    assert!(commands.calls.lock().unwrap().is_empty());
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if commands
                .calls
                .lock()
                .unwrap()
                .get("goal-a")
                .is_some_and(|calls| calls.len() == 2)
            {
                break;
            }
            commands.observed.notified().await;
        }
    })
    .await
    .unwrap();
    wait_for_idle(&state, "goal-a").await;
    runtime.abort();
    let _ = runtime.await;
    assert_eq!(
        commands.calls.lock().unwrap()["goal-a"],
        vec![first.input.clone(), second.input.clone()]
    );
    assert!(
        state
            .store
            .agent_goal(&binding.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state
            .store
            .read_queued_agent_turns(&binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .is_empty()
    );
    let replay = request_over_test_connection(
        Arc::clone(&state),
        "agent_conversation.enqueue_turn",
        "agent_conversation.enqueue_turn",
        serde_json::to_value(&first).unwrap(),
    )
    .await;
    assert_eq!(replay["kind"], BACKEND_RESPONSE_KIND, "{replay}");
    assert_eq!(
        replay["result"]["receipt"]["state"], "dispatched",
        "{replay}"
    );
    assert_eq!(commands.calls.lock().unwrap()["goal-a"].len(), 2);
}

/// Where the continuation loop meets the store failure.
#[derive(Clone, Copy, Debug)]
enum QueueDrainFault {
    /// The worker's claim of the queued input cannot commit.
    Dispatch,
    /// The loop itself cannot read the work it was woken for.
    Coordinator,
}

/// The turn's end is the only wake-up for input queued behind it. A store
/// failure at that moment, such as contention under load, must delay the
/// input, not strand it as `queued` until some unrelated event.
#[tokio::test]
async fn queued_input_runs_after_a_store_failure_when_the_active_turn_ends() {
    for fault in [QueueDrainFault::Dispatch, QueueDrainFault::Coordinator] {
        let (root, state, commands) = goal_fixture(Some("goal-a"), false).await;
        let binding = state
            .store
            .agent_interaction_for_agent(&AgentIdV1::new("goal-a").unwrap())
            .await
            .unwrap()
            .unwrap();
        let intent = |id: &str, input: &str| AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: dure_app::AgentTurnIdV1::new(id).unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new(id).unwrap(),
            input: input.into(),
            requested_at_ms: now_ms().unwrap(),
        };
        let active = intent("turn-running", "Work that is still running");
        let queued = intent("turn-queued", "Input queued behind the running turn");
        let provider_calls = |state: &GoalCommands| {
            state
                .calls
                .lock()
                .unwrap()
                .get("goal-a")
                .cloned()
                .unwrap_or_default()
        };

        // Armed before the loop starts, so no worker can pass the failing step.
        let fault_pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
        )
        .await
        .unwrap();
        let (arm, clear) = match fault {
            QueueDrainFault::Dispatch => (
                "CREATE TRIGGER fail_queued_dispatch BEFORE INSERT ON agent_timeline_rows \
                 WHEN json_extract(NEW.body_json, '$.type') = 'queued_input' \
                 AND json_extract(NEW.body_json, '$.state') = 'dispatched' \
                 BEGIN SELECT RAISE(ABORT, 'fault-injected queued dispatch'); END",
                "DROP TRIGGER fail_queued_dispatch",
            ),
            QueueDrainFault::Coordinator => (
                "ALTER TABLE agent_goals RENAME TO agent_goals_unavailable",
                "ALTER TABLE agent_goals_unavailable RENAME TO agent_goals",
            ),
        };
        sqlx::query(arm).execute(&fault_pool).await.unwrap();
        let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
            &state,
        )));
        // Held in the provider, outside the fixture's single request slot.
        let start = tokio::spawn({
            let state = Arc::clone(&state);
            let active = active.clone();
            async move {
                state
                    .agent_conversations
                    .start_turn_intent(&active, None)
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while provider_calls(&commands).is_empty() {
                commands.observed.notified().await;
            }
        })
        .await
        .unwrap();
        let admission = request_over_test_connection(
            Arc::clone(&state),
            "agent_conversation.enqueue_turn",
            "agent_conversation.enqueue_turn",
            serde_json::to_value(&queued).unwrap(),
        )
        .await;
        assert_eq!(
            admission["result"]["receipt"]["state"], "queued",
            "{admission}"
        );
        // The running turn ends while the store refuses the drain.
        commands.hold.notify_one();
        start.await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            provider_calls(&commands),
            vec![active.input.clone()],
            "{fault:?}"
        );

        sqlx::query(clear).execute(&fault_pool).await.unwrap();
        fault_pool.close().await;
        commands.hold.notify_one();
        tokio::time::timeout(Duration::from_secs(10), async {
            while provider_calls(&commands).len() < 2 {
                commands.observed.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{fault:?}: the queued input was stranded"));
        assert_eq!(
            provider_calls(&commands),
            vec![active.input.clone(), queued.input.clone()],
            "{fault:?}"
        );
        assert!(
            !runtime.is_finished(),
            "{fault:?}: the continuation loop stopped"
        );
        runtime.abort();
        let _ = runtime.await;
    }
}

#[tokio::test]
async fn explicit_goal_continues_after_a_successful_segment_without_another_human_request() {
    let (_root, state, commands) = goal_fixture(None, false).await;
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    put(&state, "goal-a", 0, "active").await;
    wait_for_status(&state, "goal-a", AgentGoalStatusV1::Complete).await;
    wait_for_idle(&state, "goal-a").await;
    runtime.abort();
    let _ = runtime.await;
    {
        let calls = commands.calls.lock().unwrap();
        assert_eq!(calls["goal-a"].len(), 2);
        assert!(
            !calls.contains_key("goal-b"),
            "ordinary conversations do not become goals"
        );
        assert!(
            calls["goal-a"]
                .iter()
                .all(|input| input.contains("Finish both segments"))
        );
    }
    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_goal.get",
        "agent_goal.v1",
        json!({ "schemaVersion": 1, "agentId": "goal-a" }),
    )
    .await;
    assert_eq!(read["result"]["goal"]["status"], "complete");
    let mcp_read = request_over_test_connection(
        Arc::clone(&state), "orchestration.invoke", "orchestration.invoke",
        json!({"apiVersion": "dure.orchestration/v1", "method": "agent_goal.get", "body": {"schemaVersion": 1, "agentId": "goal-a"}}),
    ).await;
    assert_eq!(mcp_read["result"]["receipt"], read["result"]);
}

/// A person declines a request in the conversation of the agent `id`.
async fn person_declines(state: &ServiceState, id: &str) {
    let interaction_session_id =
        AgentInteractionSessionIdV1::new(format!("conversation-{id}")).unwrap();
    let runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: format!("runtime-{id}"),
        provider_epoch: "epoch-1".into(),
    };
    let request_id = dure_app::AgentInteractionRequestIdV1::new("permission-1").unwrap();
    let client_message_id = dure_app::AgentClientMessageIdV1::new("input-declined").unwrap();
    state
        .store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "declined-request".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![AgentTimelineMutationV1::PutPending {
                request: dure_app::AgentPendingRequestDraftV1 {
                    request_id: request_id.clone(),
                    kind: dure_app::AgentPendingRequestKindV1::Permission,
                    turn_id: None,
                    client_message_id: client_message_id.clone(),
                    payload: json!({ "toolName": "Bash" }),
                    created_at_ms: now_ms().unwrap(),
                },
            }],
        })
        .await
        .unwrap();
    person_answers_no(
        state,
        interaction_session_id,
        runtime,
        request_id,
        client_message_id,
    )
    .await;
}

/// Dure delivers the person's "no" to the request `request_id` that waits in
/// the conversation `interaction_session_id`.
pub(super) async fn person_answers_no(
    state: &ServiceState,
    interaction_session_id: AgentInteractionSessionIdV1,
    runtime: AgentProviderRuntimeFenceV1,
    request_id: dure_app::AgentInteractionRequestIdV1,
    client_message_id: dure_app::AgentClientMessageIdV1,
) {
    let intent = dure_app::AgentPendingAnswerIntentV1 {
        schema_version: 1,
        interaction_session_id,
        runtime,
        request_id,
        client_message_id,
        idempotency_key: "person-declines".into(),
        answer: json!({ "decision": "deny" }),
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .store
        .prepare_agent_pending_answer(&intent)
        .await
        .unwrap();
    state
        .store
        .complete_agent_pending_answer(&dure_app::AgentCompletePendingAnswerV1 {
            schema_version: 1,
            idempotency_key: intent.idempotency_key,
            state: dure_app::AgentPendingAnswerStateV1::Succeeded,
            provider_receipt: Some(json!({ "delivered": true })),
            updated_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_agents_goal_tool_keeps_a_persons_decline_and_the_apps_resume_lifts_it() {
    let (_root, state, _) = goal_fixture(None, false).await;
    put(&state, "goal-b", 0, "active").await;
    person_declines(&state, "goal-b").await;
    let kept = agent_puts(&state, "goal-b", 1, "active").await;
    assert_eq!(kept["status"], "paused", "{kept}");
    assert_eq!(kept["detail"], "permission_declined");
    let resumed = put(&state, "goal-b", 2, "active").await;
    assert_eq!(resumed["status"], "active");
    assert_eq!(resumed["detail"], Value::Null);
}

/// The agent `id` sets its goal `status` at `revision` through its goal tool.
pub(super) async fn agent_puts(
    state: &Arc<ServiceState>,
    id: &str,
    revision: u64,
    status: &str,
) -> Value {
    let response = request_over_test_connection(
        Arc::clone(state),
        "orchestration.invoke",
        "orchestration.invoke",
        json!({
            "apiVersion": "dure.orchestration/v1", "method": "agent_goal.put",
            "body": {
                "schemaVersion": 1, "agentId": id, "expectedRevision": revision,
                "idempotencyKey": format!("agent-{id}-{revision}-{status}"),
                "objective": "Finish both segments and check the result",
                "status": status, "detail": null,
            },
        }),
    )
    .await;
    response["result"]["receipt"]["goal"].clone()
}

/// A message to the agent `id` from the app's backend operation: the
/// person's own from the composer (`origin` "person"), or another sender's
/// the app carries, such as `dure send`, which goes the same way unmarked.
/// `deliver` sends it as the backend's choice of turn, which names no runtime.
async fn app_message(
    state: &Arc<ServiceState>,
    id: &str,
    origin: Option<&str>,
    deliver: bool,
) -> Value {
    let (operation, capability) = match deliver {
        false => (
            "agent_conversation.start_turn",
            "agent_conversation.start_turn",
        ),
        true => (DELIVER_INPUT, "agent_conversation.deliver_input.v1"),
    };
    let mut capabilities = vec![capability];
    capabilities.extend(origin.map(|_| dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1));
    let mut body = json!({
        "schemaVersion": 1, "interactionSessionId": format!("conversation-{id}"),
        "turnId": "message-turn", "clientMessageId": "message",
        "input": "Write it to the other folder instead.", "requestedAtMs": now_ms().unwrap(),
    });
    if !deliver {
        body["runtime"] =
            json!({ "runtimeGeneration": format!("runtime-{id}"), "providerEpoch": "epoch-1" });
    }
    let mut request = test_request(state, operation, &capabilities, body);
    if let Some(origin) = origin {
        request["inputOrigin"] = json!(origin);
    }
    let response: Value =
        serde_json::from_slice(&exchange_over_test_connection(Arc::clone(state), &request).await)
            .unwrap();
    let result = &response["result"];
    let receipt = if deliver {
        &result["input"]["receipt"]
    } else {
        &result["receipt"]
    };
    assert_eq!(receipt["state"], "accepted", "{response}");
    response
}

const DELIVER_INPUT: &str = "agent_conversation.deliver_input";

#[tokio::test]
async fn the_persons_own_message_from_the_app_lifts_their_pause_and_a_send_does_not() {
    // A pause the person caused: a request they declined, or their Pause.
    for (cause, origin, lifted, deliver) in [false, true].into_iter().flat_map(|deliver| {
        [
            ("decline", None, false, deliver),
            ("decline", Some("person"), true, deliver),
            ("pause", None, false, deliver),
            ("pause", Some("person"), true, deliver),
        ]
    }) {
        let (_root, state, _) = goal_fixture(None, false).await;
        put(&state, "goal-b", 0, "active").await;
        match cause {
            "decline" => person_declines(&state, "goal-b").await,
            _ => assert_eq!(put(&state, "goal-b", 1, "paused").await["status"], "paused"),
        }
        let kept = agent_puts(&state, "goal-b", 1 + u64::from(cause == "pause"), "active").await;
        assert_eq!(kept["status"], "paused", "{cause}");
        app_message(&state, "goal-b", origin, deliver).await;
        let revision = kept["revision"].as_u64().unwrap();
        let next = agent_puts(&state, "goal-b", revision, "active").await;
        let expected = if lifted { "active" } else { "paused" };
        assert_eq!(
            next["status"], expected,
            "{cause} {origin:?} {deliver}: {next}"
        );
    }
}

/// A message to the agent `id` as this backend's own phone hub carries it
/// (`phone_hub::chats::BackendChats`), with the origin the hub gives it.
async fn hub_message(
    state: &Arc<ServiceState>,
    id: &str,
    origin: Option<dure_app::AgentInputOriginV1>,
) {
    use dure_phone_hub::agent_chat::ChatBackend as _;
    let chats = crate::phone_hub::test_support::chat_backend(Arc::downgrade(state));
    let intent = json!({
        "schemaVersion": 1, "interactionSessionId": format!("conversation-{id}"),
        "runtime": { "runtimeGeneration": format!("runtime-{id}"), "providerEpoch": "epoch-1" },
        "turnId": "hub-turn", "clientMessageId": "hub-message",
        "input": "Write it to the other folder instead.", "requestedAtMs": now_ms().unwrap(),
    });
    let sent = tokio::task::spawn_blocking(move || {
        chats.request(
            "local",
            "agent_conversation.start_turn",
            intent,
            Duration::from_secs(10),
            origin.map(dure_phone_hub::agent_chat::ChatHint::Input),
            dure_phone_hub::permission::Asks::Reads,
        )
    })
    .await
    .unwrap();
    let receipt = sent.unwrap_or_else(|failure| panic!("{}", failure.code));
    assert_eq!(receipt["receipt"]["state"], "accepted", "{receipt}");
}

/// A channel message that mentions the agent `id`, heard as the personal
/// workspace's route hands it to the inbox (#2651): the person's own, or
/// another agent's.
async fn mention(state: &Arc<ServiceState>, id: &str, hearing: Hearing) {
    let session = AgentInteractionSessionIdV1::new(format!("conversation-{id}")).unwrap();
    let conversations = &state.agent_conversations;
    let binding = conversations.binding(&session).await.unwrap().unwrap();
    let inbox = crate::agent_inbox::AgentInbox::Conversation(binding.clone());
    let message = crate::agent_inbox::InboxMessage {
        ids: crate::agent_inbox::InboxMessageIds {
            interaction_id: "message.team-mention.goal".into(),
            input_id: "team-mention-goal".into(),
        },
        title: "The user wrote to you in #notes".into(),
        markdown: "Write it to the other folder instead.".into(),
        from: None,
        hearing,
        chat_notice: None,
    };
    inbox.deliver(state, message).await.unwrap();
    let started = conversations.start_queued_turn(&binding).await.unwrap();
    assert!(started.is_some());
}

/// An agent's or a scheduled run's message to the agent `id`, as the
/// backend's inbox gives it (`agent_inbox`): Dure's input, which starts the
/// next turn.
async fn inbox_message(state: &Arc<ServiceState>, id: &str) {
    let session = AgentInteractionSessionIdV1::new(format!("conversation-{id}")).unwrap();
    let conversations = &state.agent_conversations;
    let binding = conversations.binding(&session).await.unwrap().unwrap();
    let intent = crate::agent_inbox::input_intent(
        &binding,
        "inbox-message".into(),
        "Your scheduled run work-5 finished".into(),
    )
    .unwrap();
    conversations.deliver_input(&intent, None).await.unwrap();
    let started = conversations.start_queued_turn(&binding).await.unwrap();
    assert!(started.is_some());
}

/// What the backend's own hub carries reaches the goal rule with the mark it
/// was given. The whole way from a paired phone is
/// `phone_hub_chat_tests::the_persons_message_from_their_phone_lifts_their_pause_and_an_inbox_one_does_not`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backends_hub_carries_the_mark_it_is_given_to_the_goal_rule() {
    // A pause the person caused, by declining or by their Pause; then the
    // person's message the hub marks, the same request with no mark, or an
    // agent's or a scheduled run's message through the backend's inbox.
    for cause in ["decline", "pause"] {
        for (message, lifted) in [
            ("phone", true),
            ("unmarked", false),
            ("inbox", false),
            ("persons-mention", true),
            ("agents-mention", false),
        ] {
            let (_root, state, _) = goal_fixture(None, false).await;
            put(&state, "goal-b", 0, "active").await;
            match cause {
                "decline" => person_declines(&state, "goal-b").await,
                _ => assert_eq!(put(&state, "goal-b", 1, "paused").await["status"], "paused"),
            }
            let revision = 1 + u64::from(cause == "pause");
            let kept = agent_puts(&state, "goal-b", revision, "active").await;
            assert_eq!(kept["status"], "paused", "{cause}");
            match message {
                "phone" => {
                    let person = Some(dure_app::AgentInputOriginV1::Person);
                    hub_message(&state, "goal-b", person).await;
                }
                "unmarked" => hub_message(&state, "goal-b", None).await,
                "persons-mention" => mention(&state, "goal-b", Hearing::PersonsTurn).await,
                "agents-mention" => mention(&state, "goal-b", Hearing::OwnTurn).await,
                _ => inbox_message(&state, "goal-b").await,
            }
            let revision = kept["revision"].as_u64().unwrap();
            let next = agent_puts(&state, "goal-b", revision, "active").await;
            let expected = if lifted { "active" } else { "paused" };
            assert_eq!(next["status"], expected, "{cause} {message}: {next}");
        }
    }
}

#[tokio::test]
async fn a_request_off_the_persons_route_that_carries_the_mark_is_refused() {
    let (_root, state, commands) = goal_fixture(None, false).await;
    put(&state, "goal-b", 0, "active").await;
    person_declines(&state, "goal-b").await;
    let refused = |response: &Value| {
        response["kind"] == BACKEND_ERROR_KIND
            && response["error"]["code"] == "backend_request_invalid"
    };
    // The agents' goal tool, a linked computer's relay, and any operation that
    // takes no turn input; with the capability named, or a turn input without it.
    let capability = dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1;
    for (operation, capabilities) in [
        (
            "orchestration.invoke",
            vec!["orchestration.invoke", capability],
        ),
        (crate::client_link::RELAY_DELIVER, vec![capability]),
        ("agent_goal.put", vec!["agent_goal.v1", capability]),
        (
            "agent_conversation.continue_turn",
            vec!["agent_conversation.continue_turn", capability],
        ),
        (
            "agent_conversation.start_turn",
            vec!["agent_conversation.start_turn"],
        ),
        (DELIVER_INPUT, vec!["agent_conversation.deliver_input.v1"]),
    ] {
        let mut request = test_request(&state, operation, &capabilities, json!({}));
        request["inputOrigin"] = json!("person");
        let response: Value = serde_json::from_slice(
            &exchange_over_test_connection(Arc::clone(&state), &request).await,
        )
        .unwrap();
        assert!(refused(&response), "{operation}: {response}");
    }
    // A route the backend doesn't know isn't read as no mark.
    let mut request = test_request(
        &state,
        "agent_conversation.start_turn",
        &["agent_conversation.start_turn", capability],
        json!({}),
    );
    request["inputOrigin"] = json!("agent");
    assert!(
        exchange_over_test_connection(Arc::clone(&state), &request)
            .await
            .is_empty()
    );
    assert!(commands.calls.lock().unwrap().is_empty());
    let kept = agent_puts(&state, "goal-b", 1, "active").await;
    assert_eq!(kept["status"], "paused");
}

#[tokio::test]
async fn the_agents_goal_tool_cannot_resume_the_apps_pause_but_its_own() {
    let (_root, state, _) = goal_fixture(None, false).await;
    put(&state, "goal-b", 0, "active").await;
    put(&state, "goal-b", 1, "paused").await;
    let kept = agent_puts(&state, "goal-b", 2, "active").await;
    assert_eq!(kept["status"], "paused", "{kept}");
    assert_eq!(kept["revision"], 3);
    let resumed = put(&state, "goal-b", 3, "active").await;
    assert_eq!(resumed["status"], "active");
    let own = agent_puts(&state, "goal-b", 4, "paused").await;
    assert_eq!(own["status"], "paused");
    let own_resume = agent_puts(&state, "goal-b", 5, "active").await;
    assert_eq!(own_resume["status"], "active", "{own_resume}");
}

#[tokio::test]
async fn goal_conflicts_are_terminal_without_replacing_current_state_or_accepted_receipts() {
    let (_root, state, _) = goal_fixture(None, false).await;
    let initial = put(&state, "goal-a", 0, "active").await;
    let current = put(&state, "goal-a", 1, "paused").await;
    let mut dispositions = Vec::new();
    for (revision, key) in [(1, "stale-completion"), (0, "goal-a-0-active")] {
        let body = json!({
            "schemaVersion": 1, "agentId": "goal-a", "expectedRevision": revision,
            "idempotencyKey": key, "objective": "Finish only the original work",
            "status": "complete", "detail": null,
        });
        for (operation, capability, request) in [
            ("agent_goal.put", "agent_goal.v1", body.clone()),
            (
                "orchestration.invoke",
                "orchestration.invoke",
                json!({
                    "apiVersion": "dure.orchestration/v1", "method": "agent_goal.put", "body": body,
                }),
            ),
        ] {
            let response =
                request_over_test_connection(Arc::clone(&state), operation, capability, request)
                    .await;
            assert_eq!(
                response["error"]["code"], "agent_goal_conflict",
                "{response}"
            );
            dispositions.push(response["error"]["details"]["disposition"].clone());
            let read = request_over_test_connection(
                Arc::clone(&state),
                "agent_goal.get",
                "agent_goal.v1",
                json!({"schemaVersion": 1, "agentId": "goal-a"}),
            )
            .await;
            assert_eq!(read["result"]["goal"], current);
        }
    }
    let completed = put(&state, "goal-a", 2, "complete").await;
    assert_eq!(completed["revision"], 3);
    assert_eq!(put(&state, "goal-a", 0, "active").await, initial);
    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_goal.get",
        "agent_goal.v1",
        json!({"schemaVersion": 1, "agentId": "goal-a"}),
    )
    .await;
    assert_eq!(
        read["result"]["goal"], completed,
        "replaying an accepted request must not restore its old state"
    );
    assert_eq!(dispositions, vec![json!("terminal"); 4]);
}

#[tokio::test]
async fn one_slow_goal_does_not_block_another_and_pause_stops_its_next_segment() {
    let (_root, state, commands) = goal_fixture(Some("goal-a"), false).await;
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    put(&state, "goal-a", 0, "active").await;
    tokio::time::timeout(Duration::from_secs(3), commands.observed.notified())
        .await
        .unwrap();
    put(&state, "goal-b", 0, "active").await;
    wait_for_status(&state, "goal-b", AgentGoalStatusV1::Complete).await;
    put(&state, "goal-a", 1, "paused").await;
    commands.hold.notify_one();
    wait_for_idle(&state, "goal-a").await;
    wait_for_idle(&state, "goal-b").await;
    // A later independent goal event drains the queue after the paused turn completes.
    put(&state, "goal-b", 2, "active").await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if commands
                .calls
                .lock()
                .unwrap()
                .get("goal-b")
                .is_some_and(|calls| calls.len() >= 3)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    wait_for_status(&state, "goal-a", AgentGoalStatusV1::Paused).await;
    runtime.abort();
    let _ = runtime.await;
    let calls = commands.calls.lock().unwrap();
    assert_eq!(calls["goal-a"].len(), 1);
    assert_eq!(calls["goal-b"].len(), 3);
}

#[tokio::test]
async fn an_actual_provider_command_failure_stays_failed_across_runtime_restart() {
    let (_root, state, commands) = goal_fixture(None, true).await;
    put(&state, "goal-a", 0, "active").await;
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    wait_for_status(&state, "goal-a", AgentGoalStatusV1::Failed).await;
    runtime.abort();
    let _ = runtime.await;
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    put(&state, "goal-b", 0, "active").await;
    wait_for_status(&state, "goal-b", AgentGoalStatusV1::Failed).await;
    runtime.abort();
    let _ = runtime.await;
    let second = state
        .store
        .agent_goal(&AgentIdV1::new("goal-b").unwrap())
        .await
        .unwrap();
    let calls = commands.calls.lock().unwrap();
    assert_eq!(calls.get("goal-a").map(Vec::len), Some(1), "{second:?}");
    assert_eq!(calls.get("goal-b").map(Vec::len), Some(1), "{second:?}");
}

#[tokio::test]
async fn goal_observation_survives_backend_handoff_and_closed_readers_negotiate_v7() {
    let (_root, state, _) = goal_fixture(None, false).await;
    put(&state, "goal-a", 0, "paused").await;
    let body = json!({"schemaVersion": 1, "interactionSessionId": "conversation-goal-a", "direction": "tail", "cursor": null, "limit": 1});
    for (operation, capability) in [
        ("agent_conversation.read", "agent_conversation.read.v4"),
        ("agent_conversation.read", "agent_conversation.read.v6"),
        (
            "agent_conversation.subscribe",
            "agent_conversation.subscribe.v6",
        ),
        ("agent_conversation.read", "agent_conversation.read.v5"),
        (
            "agent_conversation.subscribe",
            "agent_conversation.subscribe.v5",
        ),
    ] {
        let old =
            request_over_test_connection(Arc::clone(&state), operation, capability, body.clone())
                .await;
        assert_eq!(
            old["error"]["code"], "backend_expectation_mismatch",
            "{capability}: {old}"
        );
    }
    let current = request_over_test_connection(
        Arc::clone(&state),
        "agent_conversation.read",
        "agent_conversation.read.v7",
        body,
    )
    .await;
    assert_eq!(current["result"]["read"]["type"], "page");
    assert_eq!(
        current["result"]["read"]["page"].get("latestFailure"),
        Some(&Value::Null)
    );
    let mut replacement = state.descriptor.clone();
    replacement.generation = "local-v1-11111111111111111111111111111111".into();
    write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    assert!(!state.is_mutation_authority());
    let read = request_over_test_connection(
        Arc::clone(&state),
        "agent_goal.get",
        "agent_goal.v1",
        json!({"schemaVersion": 1, "agentId": "goal-a"}),
    )
    .await;
    assert_eq!(read["result"]["goal"]["status"], "paused");
    let mutation = request_over_test_connection(Arc::clone(&state), "agent_goal.put", "agent_goal.v1", json!({"schemaVersion": 1, "agentId": "goal-a", "expectedRevision": 1, "idempotencyKey": "stale-process", "objective": "Finish both segments", "status": "active"})).await;
    assert_eq!(mutation["error"]["code"], "recovering");
    assert_eq!(
        state
            .store
            .agent_goal(&AgentIdV1::new("goal-a").unwrap())
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}

#[tokio::test]
async fn startup_readiness_does_not_fail_or_admit_a_goal_before_its_runtime_is_registered() {
    let (_root, state, commands) = goal_fixture(None, false).await;
    let id = AgentIdV1::new("goal-a").unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&id)
        .await
        .unwrap()
        .unwrap();
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    put(&state, "goal-a", 0, "active").await;
    let goal = state.store.agent_goal(&id).await.unwrap().unwrap();
    crate::agent_goal::advance(&state, &goal).await.unwrap();
    assert_eq!(state.store.agent_goal(&id).await.unwrap().unwrap(), goal);
    assert!(commands.calls.lock().unwrap().is_empty());
    wait_for_idle(&state, "goal-a").await;
    state
        .agent_conversation_runtimes
        .register(binding, commands.clone())
        .unwrap();
    let runtime = tokio::spawn(crate::agent_conversation::continuation::run(Arc::clone(
        &state,
    )));
    state.goal_wakeup.notify_one();
    wait_for_status(&state, "goal-a", AgentGoalStatusV1::Complete).await;
    wait_for_idle(&state, "goal-a").await;
    runtime.abort();
    let _ = runtime.await;
    assert_eq!(commands.calls.lock().unwrap()["goal-a"].len(), 2);
}

/// A provider that exits on every start never takes the goal's next turn,
/// and only the preparation of that turn read the stop its conversation
/// recorded, so the goal asked for a relaunch for as long as it stayed active
/// (#3306). Without a provider it reads the stop itself: here the end row of a
/// conversation whose new runtimes stopped starting.
#[tokio::test]
async fn a_goal_without_a_provider_stops_on_its_conversations_stop_and_asks_for_no_relaunch() {
    let (_root, state, commands) = goal_fixture(None, false).await;
    let id = AgentIdV1::new("goal-a").unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&id)
        .await
        .unwrap()
        .unwrap();
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    put(&state, "goal-a", 0, "active").await;
    let sequence = commands
        .service
        .provider_cursor(&binding.interaction_session_id, &binding.runtime)
        .await
        .unwrap()
        .committed_through_sequence
        + 1;
    commands
        .service
        .commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence,
            },
            source_fingerprint: "starts-failed".into(),
            recorded_at_ms: now_ms().unwrap(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("starts-failed").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    created_at_ms: now_ms().unwrap(),
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(json!({ "reason": "runtime_start_failed" }).to_string()),
                    },
                },
            }],
        })
        .await
        .unwrap();
    let relaunch_asked = async || {
        tokio::time::timeout(
            Duration::from_millis(200),
            state.agent_runtime_recovery_wake.notified(),
        )
        .await
        .is_ok()
    };
    // Whatever the setup asked for is answered before the goal's step.
    relaunch_asked().await;

    let goal = state.store.agent_goal(&id).await.unwrap().unwrap();
    crate::agent_goal::advance(&state, &goal).await.unwrap();

    let stopped = state.store.agent_goal(&id).await.unwrap().unwrap();
    assert_eq!(stopped.status, AgentGoalStatusV1::Failed);
    assert_eq!(stopped.detail.as_deref(), Some("session_exited"));
    assert_eq!(stopped.revision, goal.revision + 1);
    assert!(
        !relaunch_asked().await,
        "a goal its conversation stopped asked for a relaunch"
    );
    assert!(commands.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn goal_changes_invalidate_the_existing_conversation_without_a_new_timeline_row() {
    use crate::agent_conversation::AgentConversationNotificationKindV1;
    let (_root, state, _) = goal_fixture(None, false).await;
    let body = json!({"schemaVersion": 1, "interactionSessionId": "conversation-goal-a", "direction": "tail", "cursor": null, "limit": 1});
    let mut subscription = state.agent_conversations.subscribe(&body).await.unwrap();
    let AgentTimelineReadV1::Page { page: initial } = subscription.initial else {
        panic!("expected page")
    };
    assert!(initial.goal.is_none());
    let goal = put(&state, "goal-a", 0, "paused").await;
    let notification =
        tokio::time::timeout(Duration::from_secs(3), subscription.notifications.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        notification.kinds,
        vec![AgentConversationNotificationKindV1::Goal]
    );
    assert_eq!(notification.timeline_cursor, initial.final_cursor);
    assert_eq!(
        notification.interaction_session_id,
        initial.binding.interaction_session_id
    );
    let response = request_over_test_connection(Arc::clone(&state), "agent_conversation.read", "agent_conversation.read.v7", json!({"direction": "after", "cursor": initial.final_cursor, "schemaVersion": 1, "interactionSessionId": "conversation-goal-a", "limit": 1})).await;
    assert_eq!(response["result"]["read"]["page"]["goal"], goal);
    assert_eq!(response["result"]["read"]["page"]["rows"], json!([]));
    let updated = put(&state, "goal-a", 1, "complete").await;
    let notification = subscription.notifications.recv().await.unwrap();
    assert_eq!(
        notification.kinds,
        vec![AgentConversationNotificationKindV1::Goal]
    );
    let reopened = state.agent_conversations.subscribe(&body).await.unwrap();
    let AgentTimelineReadV1::Page { page } = reopened.initial else {
        panic!("expected page")
    };
    assert_eq!(serde_json::to_value(page.goal).unwrap(), updated);
}

#[tokio::test]
async fn a_native_cli_agent_is_refused_terminally_instead_of_being_told_to_retry() {
    let (_root, state) =
        agent_without_conversation("goal-native", Some(AgentInteractionProfileV1::NativeCli)).await;
    let read = get_response(&state, "goal-native").await;
    assert_eq!(read["kind"], BACKEND_RESPONSE_KIND, "{read}");
    assert_eq!(read["result"]["goal"], Value::Null);
    for status in ["active", "paused", "complete"] {
        for _ in 0..2 {
            let response = put_response(&state, "goal-native", 0, status).await;
            assert_eq!(
                response["error"]["code"], "agent_goal_interaction_profile_unsupported",
                "{response}"
            );
            assert_eq!(response["error"]["details"]["disposition"], "terminal");
            assert_eq!(response["error"]["details"]["reasonCode"], "native_cli");
        }
    }
    assert_eq!(
        state
            .store
            .agent_goal(&AgentIdV1::new("goal-native").unwrap())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn an_agent_without_any_conversation_is_refused_terminally() {
    let (_root, state) = agent_without_conversation("goal-unbound", None).await;
    let response = put_response(&state, "goal-unbound", 0, "active").await;
    assert_eq!(
        response["error"]["code"], "agent_goal_conversation_not_found",
        "{response}"
    );
    assert_eq!(response["error"]["details"]["disposition"], "terminal");
    assert_eq!(
        state
            .store
            .agent_goal(&AgentIdV1::new("goal-unbound").unwrap())
            .await
            .unwrap(),
        None
    );
}

async fn agent_puts_response(
    state: &Arc<ServiceState>,
    id: &str,
    revision: u64,
    status: &str,
) -> Value {
    request_over_test_connection(
        Arc::clone(state),
        "orchestration.invoke",
        "orchestration.invoke",
        json!({
            "apiVersion": "dure.orchestration/v1", "method": "agent_goal.put",
            "body": {
                "schemaVersion": 1, "agentId": id, "expectedRevision": revision,
                "idempotencyKey": format!("agent-{id}-{revision}-{status}"),
                "objective": "Finish both segments and check the result",
                "status": status, "detail": null,
            },
        }),
    )
    .await
}

async fn set_selection(
    root: &TempDir,
    state: &ServiceState,
    id: &str,
    interaction_profile: AgentInteractionProfileV1,
    initialize: bool,
) {
    let agent_id = AgentIdV1::new(id).unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("provider.goal-fixture").unwrap(),
        interaction_profile,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    if initialize {
        state
            .store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
    } else {
        let profile = match interaction_profile {
            AgentInteractionProfileV1::NativeCli => "native_cli",
            AgentInteractionProfileV1::StructuredProtocol => "structured_protocol",
        };
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE agent_runtime_selections SET interaction_profile = ?2, selection_json = ?3 WHERE agent_id = ?1",
        )
        .bind(agent_id.as_str())
        .bind(profile)
        .bind(serde_json::to_string(&selection).unwrap())
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }
}

#[tokio::test]
async fn a_terminal_agent_with_an_existing_goal_can_complete_or_pause_and_refuses_active() {
    let (root, state, _commands) = goal_fixture(None, false).await;
    set_selection(
        &root,
        &state,
        "goal-a",
        AgentInteractionProfileV1::StructuredProtocol,
        true,
    )
    .await;
    let started = put(&state, "goal-a", 0, "active").await;
    assert_eq!(started["revision"], 1);

    // Move selection to terminal and pause as the switch commit does.
    set_selection(
        &root,
        &state,
        "goal-a",
        AgentInteractionProfileV1::NativeCli,
        false,
    )
    .await;
    let settled = state
        .store
        .settle_stopped_agent_goal(&AgentIdV1::new("goal-a").unwrap(), 1, 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.revision, 2);
    assert_eq!(settled.status, AgentGoalStatusV1::Paused);
    assert_eq!(
        settled.detail.as_deref(),
        Some(AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL)
    );

    // Setting active in a terminal is refused terminally (both routes).
    for response in [
        agent_puts_response(&state, "goal-a", 2, "active").await,
        put_response(&state, "goal-a", 2, "active").await,
    ] {
        assert_eq!(
            response["error"]["code"], "agent_goal_interaction_profile_unsupported",
            "{response}"
        );
        assert_eq!(response["error"]["details"]["disposition"], "terminal");
        assert_eq!(response["error"]["details"]["reasonCode"], "native_cli");
    }

    // Marking the existing goal paused or complete in a terminal succeeds.
    let paused = agent_puts(&state, "goal-a", 2, "paused").await;
    assert_eq!(paused["revision"], 3);
    assert_eq!(paused["status"], "paused");

    let completed = agent_puts(&state, "goal-a", 3, "complete").await;
    assert_eq!(completed["revision"], 4);
    assert_eq!(completed["status"], "complete");

    // Once switched back to Chat, the agent can set its goal active again.
    set_selection(
        &root,
        &state,
        "goal-a",
        AgentInteractionProfileV1::StructuredProtocol,
        false,
    )
    .await;
    let reactivated = agent_puts(&state, "goal-a", 4, "active").await;
    assert_eq!(reactivated["revision"], 5);
    assert_eq!(reactivated["status"], "active");
}

#[tokio::test]
async fn continuation_loop_does_nothing_in_old_chat_of_terminal_agent_and_pauses_active_goal() {
    let (root, state, commands) = goal_fixture(None, false).await;
    let agent_id = AgentIdV1::new("goal-a").unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&agent_id)
        .await
        .unwrap()
        .unwrap();
    set_selection(
        &root,
        &state,
        "goal-a",
        AgentInteractionProfileV1::StructuredProtocol,
        true,
    )
    .await;
    let active_goal = state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "active-before-switch".into(),
                objective: "Keep working".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            100,
        )
        .await
        .unwrap();

    // Queue an input and leave an active turn on the old Chat timeline before
    // detaching its structured provider and moving the selection to terminal
    // (as a pre-fix switch could leave behind).
    state
        .store
        .enqueue_agent_turn(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("queued-turn-1").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("queued-msg-1").unwrap(),
                input: "queued before terminal".into(),
                requested_at_ms: 110,
            },
            None,
        )
        .await
        .unwrap();
    state
        .store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: binding.runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "turn-started-before-switch".into(),
            recorded_at_ms: 120,
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("item-turn-started").unwrap(),
                    turn_id: Some(dure_app::AgentTurnIdV1::new("live-turn-1").unwrap()),
                    client_message_id: Some(
                        dure_app::AgentClientMessageIdV1::new("live-msg-1").unwrap(),
                    ),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnStarted,
                        detail: None,
                    },
                    created_at_ms: 120,
                },
            }],
        })
        .await
        .unwrap();
    assert!(
        state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    set_selection(
        &root,
        &state,
        "goal-a",
        AgentInteractionProfileV1::NativeCli,
        false,
    )
    .await;

    let wake =
        crate::agent_conversation::continuation::advance(&state, &agent_id, Some(&active_goal))
            .await
            .unwrap();
    assert_eq!(wake, None);

    // Leftover active goal is paused (not failed), with no Chat turn or
    // structured runtime recovery requested.
    let paused = state.store.agent_goal(&agent_id).await.unwrap().unwrap();
    assert_eq!(paused.revision, 2);
    assert_eq!(paused.status, AgentGoalStatusV1::Paused);
    assert_eq!(
        paused.detail.as_deref(),
        Some(AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL)
    );
    assert!(state.store.active_agent_goals().await.unwrap().is_empty());
    assert!(commands.calls.lock().unwrap().is_empty());
    assert!(!state.stable_runtime_requests.has_pending(&agent_id));

    // A second pass with no active goal still starts nothing and asks for no
    // Chat runtime despite the queued input and open turn in the old timeline.
    let wake_again = crate::agent_conversation::continuation::advance(&state, &agent_id, None)
        .await
        .unwrap();
    assert_eq!(wake_again, None);
    assert!(commands.calls.lock().unwrap().is_empty());
    assert!(!state.stable_runtime_requests.has_pending(&agent_id));
}
