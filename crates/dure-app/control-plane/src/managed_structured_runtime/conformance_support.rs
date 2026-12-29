use super::*;
use dure_app::*;
use tokio::time::{Duration, timeout};

pub(super) type Manager = ManagedStructuredRuntimeManager<SqliteDomainStore>;

pub(super) fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap())
        .canonicalize()
        .unwrap()
}

pub(super) fn open_request(
    agent_id: &AgentIdV1,
    conversation: Option<String>,
    settings: &ProviderTurnSettings,
) -> StructuredProviderOpenRequestV1 {
    StructuredProviderOpenRequestV1 {
        agent_id: agent_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: conversation,
        permission_mode: settings.permission_mode.clone(),
        model: settings.model.clone(),
        effort: settings.effort.clone(),
    }
}

/// Selects Chat on `provider` with `settings` for the fixture's Agent.
pub(super) async fn select_chat(
    store: &SqliteDomainStore,
    provider: ManagedProviderKind,
    agent_id: &AgentIdV1,
    settings: &ProviderTurnSettings,
) {
    store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new(provider.id()).unwrap(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: settings.permission_mode.clone(),
            model: settings.model.clone(),
            effort: settings.effort.clone(),
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 4,
        })
        .await
        .unwrap();
}

pub(super) fn turn_intent(
    binding: &AgentInteractionBindingV1,
    key: &str,
    input: &str,
) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{key}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{key}")).unwrap(),
        input: input.into(),
        requested_at_ms: now_ms().unwrap(),
    }
}

pub(super) async fn bridge(
    manager: &Manager,
    binding: &AgentInteractionBindingV1,
) -> Arc<dyn ManagedProviderConnection> {
    let slot = manager
        .slots
        .lock()
        .await
        .get(&binding.interaction_session_id)
        .unwrap()
        .clone();
    slot.lock().await.as_ref().unwrap().bridge.clone()
}

/// What keeps `binding`'s provider busy, as admission reads it: `None` when
/// the runtime can't say, `Some(None)` when it is idle.
pub(super) async fn busy_reason(
    manager: &Manager,
    binding: &AgentInteractionBindingV1,
) -> Option<Option<crate::hmux_session_inspection::AgentBusyReason>> {
    manager
        .source_activity(binding)
        .await
        .map(|activity| activity.busy_reason())
}

pub(super) async fn page(
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
) -> AgentTimelinePageV1 {
    let read = service
        .read(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 128,
        })
        .await
        .unwrap();
    let AgentTimelineReadV1::Page { page } = read else {
        panic!("timeline reset")
    };
    *page
}

pub(super) async fn wait_completed(
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
    turn: &AgentTurnIdV1,
) {
    wait_for_boundary(service, binding, turn, |state| {
        *state == AgentTimelineLifecycleStateV1::TurnCompleted
    })
    .await;
}

/// The timeline once it holds a boundary of `turn` that is `expected`. A turn
/// that reads a 52 MB file took 38 seconds on a hosted runner.
async fn wait_for_boundary(
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
    turn: &AgentTurnIdV1,
    expected: fn(&AgentTimelineLifecycleStateV1) -> bool,
) -> AgentTimelinePageV1 {
    timeout(Duration::from_secs(120), async {
        loop {
            let page = page(service, binding).await;
            if page.rows.iter().any(|row| {
                row.item.turn_id.as_ref() == Some(turn)
                    && matches!(
                        &row.item.body,
                        AgentTimelineItemBodyV1::Lifecycle { state, .. } if expected(state)
                    )
            }) {
                break page;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap()
}

/// Sends `prompt` in Chat, whose turn the provider fails, retries or never
/// answers by itself, and returns the timeline once the turn ended. With
/// `stop_after`, the turn is stopped once the provider has run it that long.
pub(super) async fn end_turn(
    manager: &Manager,
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
    prompt: &str,
    stop_after: Option<Duration>,
) -> AgentTimelinePageV1 {
    let bridge = bridge(manager, binding).await;
    let intent = turn_intent(binding, prompt, prompt);
    service
        .start_turn(bridge.as_ref(), &intent, None)
        .await
        .unwrap();
    if let Some(after) = stop_after {
        tokio::time::sleep(after).await;
        let request = AgentInterruptTurnRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
            interrupt_request_id: format!("stop-{prompt}"),
            requested_at_ms: now_ms().unwrap(),
        };
        timeout(Duration::from_secs(20), async {
            while bridge.interrupt_turn(binding, &request).await.is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the provider runs the turn until it is stopped");
    }
    wait_for_boundary(service, binding, &intent.turn_id, |state| {
        *state != AgentTimelineLifecycleStateV1::TurnStarted
    })
    .await
}

pub(super) async fn admit(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    next: &ProviderTurnSettings,
    index: usize,
) -> AgentRuntimeTransitionRecordV1 {
    store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new(format!(
                "{}-switch-{index}",
                binding.provider_id.as_str()
            ))
            .unwrap(),
            idempotency_key: format!("{}-switch-key-{index}", binding.provider_id.as_str()),
            source: store
                .agent_runtime_selection(&binding.agent_id)
                .await
                .unwrap()
                .unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: binding
                .provider_conversation_ref
                .as_deref()
                .map(|id| AgentProviderConversationPlanV1::resume(id).unwrap())
                .unwrap_or_default(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: binding.execution_profile.clone(),
            target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
                model: next.model.clone(),
                effort: next.effort.clone(),
                permission_mode: Some(next.permission_mode.clone()),
            }),
            workspace_move: None,
            requested_at_ms: now_ms().unwrap(),
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap()
}

pub(super) async fn advance(
    store: &SqliteDomainStore,
    transition: &AgentRuntimeTransitionRecordV1,
    advance: AgentRuntimeTransitionAdvanceV1,
) -> AgentRuntimeTransitionRecordV1 {
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            advance,
            advanced_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap()
}

pub(super) async fn fixture(
    root: &Path,
    reconnect: bool,
    provider: ManagedProviderKind,
    executable: PathBuf,
) -> (
    Arc<SqliteDomainStore>,
    Arc<AgentConversationService<SqliteDomainStore>>,
    Manager,
) {
    for directory in ["state", "discovery", "credentials"] {
        let path = root.join(directory);
        if !path.exists() {
            tests::owner_directory(&path);
        }
    }
    let store = Arc::new(
        SqliteDomainStore::open(root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    if !reconnect {
        tests::seed_provider(&store, root, 1, provider.id()).await;
    }
    let service = Arc::new(AgentConversationService::new(store.clone()));
    let manager = Manager::new(
        ManagedStructuredRuntimeConfiguration::new(
            if reconnect {
                "fixture-reconnected"
            } else {
                "fixture-initial"
            },
            ManagedProviderExecutable::new(provider, executable),
            env_path("DURE_QA_CONTROL_PLANE_BIN"),
            env_path("DURE_QA_HMUX_RUNTIME"),
            root.join("discovery"),
            root.join("state"),
            root.join("state"),
        )
        .unwrap(),
        Arc::new(ProviderCredentialProfileRegistry::new(
            root.join("credentials"),
            store.clone(),
        )),
        service.clone(),
        Arc::new(AgentConversationRuntimeRegistry::default()),
        store.clone(),
    );
    (store, service, manager)
}

/// The timeline's history boundaries and the leading words of its prompts,
/// oldest first.
pub(super) async fn conversation(
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
) -> Vec<String> {
    timeline_rows(service, binding)
        .await
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::HistoryBoundary { reason, .. } => {
                Some(format!("boundary:{reason}"))
            }
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            } => Some(prompt_words(markdown)),
            _ => None,
        })
        .collect()
}

/// A prompt's leading words: `Terminal prompt <index>` for the long prompts
/// a recorded Terminal conversation holds, else the whole prompt.
pub(super) fn prompt_words(markdown: &str) -> String {
    markdown
        .strip_prefix("Terminal prompt ")
        .and_then(|rest| rest.split(' ').next())
        .map(|index| format!("Terminal prompt {index}"))
        .unwrap_or_else(|| markdown.to_owned())
}

/// Every row of the timeline, oldest first.
pub(super) async fn timeline_rows(
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
) -> Vec<AgentTimelineRowV1> {
    let mut rows = Vec::new();
    let mut direction = AgentTimelineReadDirectionV1::Tail;
    let mut cursor = None;
    loop {
        let read = service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction,
                cursor,
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
            })
            .await
            .unwrap();
        let AgentTimelineReadV1::Page { page } = read else {
            panic!("timeline reset")
        };
        cursor = page.rows.first().map(|row| row.cursor.clone());
        let more = page.has_more;
        rows.splice(0..0, page.rows);
        if !more {
            break;
        }
        direction = AgentTimelineReadDirectionV1::Before;
    }
    rows
}

/// The other process of `timeline_bridge_test_support::abandon_inputs`; alone
/// it has nothing to do.
#[tokio::test]
async fn leaves_inputs_for_the_process_that_asked() {
    let Ok(path) = std::env::var("DURE_EFFECT_TEST_DATABASE") else {
        return;
    };
    let store = SqliteDomainStore::open(path).await.unwrap();
    let binding =
        serde_json::from_str(&std::env::var("DURE_EFFECT_TEST_BINDING").unwrap()).unwrap();
    let count = std::env::var("DURE_EFFECT_TEST_QUEUED_START")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    if count > 0 {
        for i in 1..=count {
            let input = turn_intent(&binding, &format!("delivery-{i}"), "Prompt 1");
            let route = if count > 1 && i == 1 {
                AgentQueuedInputRouteV1::Sent
            } else {
                AgentQueuedInputRouteV1::Backend(None)
            };
            store.queue_agent_input(&input, None, route).await.unwrap();
        }
        let prepared = store
            .prepare_queued_agent_turn(
                &binding.interaction_session_id,
                &binding.runtime,
                now_ms().unwrap(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared.intent.input.contains("queued messages arrived"),
            count > 1
        );
        return;
    }
    let start = turn_intent(&binding, "start", "Start");
    store.record_agent_turn_intent(&start, None).await.unwrap();
    let steer = |name| {
        let mut msg = turn_intent(&binding, name, name);
        msg.turn_id = start.turn_id.clone();
        msg
    };
    store
        .record_agent_background_steer_intent_from(&steer("background"), None)
        .await
        .unwrap();
    store
        .record_agent_steer_intent(&steer("sender"), None)
        .await
        .unwrap();
    store
        .record_agent_steer_intent(&steer("person"), Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let queued = turn_intent(&binding, "queued", "person");
    store
        .queue_agent_input(
            &queued,
            Some(AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
}
